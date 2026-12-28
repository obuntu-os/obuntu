//! Zero-dependency Linux cross-process Mach IPC broker + client (`AF_UNIX` `SOCK_STREAM`
//! + `SCM_RIGHTS` + `eventfd` readiness + `memfd` OOL descriptors).
//!
//! Uses `OBUNTU_MAC_IPC_RUNTIME_DIR` (falling back to `$XDG_RUNTIME_DIR/obuntu-mac-aot-ipc`,
//! never colliding with `obuntu-mac-native`'s `bootstrapd`) with atomic `flock` leader election
//! so parent and child processes automatically share the same in-process background broker.

use crate::fast::HashMap;
use std::collections::{BTreeMap, VecDeque};
use std::ffi::{c_char, c_int, c_void, CString};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub const KERN_SUCCESS: i32 = 0;
pub const KERN_INVALID_ARGUMENT: i32 = 4;
pub const KERN_FAILURE: i32 = 5;
pub const KERN_NOT_IN_SET: i32 = 12;
pub const KERN_INVALID_NAME: i32 = 15;
pub const KERN_INVALID_RIGHT: i32 = 17;
pub const KERN_INVALID_VALUE: i32 = 18;
/// `<mach/notify.h>` message ids.
pub const MACH_NOTIFY_NO_SENDERS: i32 = 0o106;
pub const MACH_NOTIFY_SEND_ONCE: i32 = 0o107;
pub const MACH_NOTIFY_DEAD_NAME: i32 = 0o110;
pub const BOOTSTRAP_UNKNOWN_SERVICE: i32 = 1102;

pub const MACH_MSG_SUCCESS: i32 = 0;
pub const MACH_SEND_INVALID_DATA: i32 = 0x1000_0002;
pub const MACH_SEND_INVALID_DEST: i32 = 0x1000_0003;
pub const MACH_SEND_TIMED_OUT: i32 = 0x1000_0004;
pub const MACH_SEND_MSG_TOO_SMALL: i32 = 0x1000_0008;
pub const MACH_SEND_INVALID_MEMORY: i32 = 0x1000_000c;
pub const MACH_SEND_TOO_LARGE: i32 = 0x1000_000e;
pub const MACH_SEND_INVALID_HEADER: i32 = 0x1000_0010;
pub const MACH_RCV_INVALID_NAME: i32 = 0x1000_4002;
pub const MACH_RCV_TIMED_OUT: i32 = 0x1000_4003;
pub const MACH_RCV_TOO_LARGE: i32 = 0x1000_4004;
const MACH_RCV_EMPTY: i32 = 0x1000_40ff;

pub const MACH_SEND_MSG: u32 = 1;
pub const MACH_RCV_MSG: u32 = 2;
pub const MACH_RCV_LARGE: u32 = 4;
pub const MACH_SEND_TIMEOUT: u32 = 0x10;
pub const MACH_RCV_TIMEOUT: u32 = 0x100;
pub const MACH_MSGH_BITS_COMPLEX: u32 = 0x8000_0000;

pub const MACH_PORT_RIGHT_SEND: u32 = 0;
pub const MACH_PORT_RIGHT_RECEIVE: u32 = 1;
pub const MACH_PORT_RIGHT_SEND_ONCE: u32 = 2;
pub const MACH_PORT_RIGHT_PORT_SET: u32 = 3;
pub const MACH_PORT_RIGHT_DEAD_NAME: u32 = 4;

pub const MACH_PORT_TYPE_SEND: u32 = 0x0001_0000;
pub const MACH_PORT_TYPE_RECEIVE: u32 = 0x0002_0000;
pub const MACH_PORT_TYPE_SEND_ONCE: u32 = 0x0004_0000;
pub const MACH_PORT_TYPE_PORT_SET: u32 = 0x0008_0000;

pub const MPO_QLIMIT: u32 = 0x02;
pub const MPO_INSERT_SEND_RIGHT: u32 = 0x10;

pub const MACH_MSG_TYPE_MOVE_RECEIVE: u32 = 16;
pub const MACH_MSG_TYPE_MOVE_SEND: u32 = 17;
pub const MACH_MSG_TYPE_MOVE_SEND_ONCE: u32 = 18;
pub const MACH_MSG_TYPE_COPY_SEND: u32 = 19;
pub const MACH_MSG_TYPE_MAKE_SEND: u32 = 20;
pub const MACH_MSG_TYPE_MAKE_SEND_ONCE: u32 = 21;

pub const IPC_NAME_BASE: u32 = 0x4000_0000;

const MAX_INLINE: usize = 8 << 20;
const MAX_OOL: u32 = 16 << 20;
const QUEUE_LIMIT: usize = 1024;

const AF_UNIX: c_int = 1;
const SOCK_STREAM: c_int = 1;
const SOCK_CLOEXEC: c_int = 0o2000000;
const SOL_SOCKET: c_int = 1;
const SO_SNDBUF: c_int = 7;
const SO_RCVBUF: c_int = 8;
const SO_PEERCRED: c_int = 17;
const SCM_RIGHTS: c_int = 1;
const MSG_NOSIGNAL: c_int = 0x4000;
const MSG_CMSG_CLOEXEC: c_int = 0x4000_0000;
const EFD_NONBLOCK: c_int = 0o0004000;
const EFD_CLOEXEC: c_int = 0o2000000;
const F_DUPFD_CLOEXEC: c_int = 1030;
const LOCK_EX: c_int = 2;
const POLLIN: i16 = 0x0001;
const O_RDWR_CREAT_CLOEXEC: c_int = 2 | 0o100 | 0o2000000;

const OP_ALLOC: u16 = 1;
const OP_DEALLOC: u16 = 2;
const OP_MOD_REFS: u16 = 3;
const OP_INSERT_RIGHT: u16 = 4;
const OP_EXTRACT_RIGHT: u16 = 5;
const OP_GET_REFS: u16 = 6;
const OP_PORT_TYPE: u16 = 7;
const OP_PEEK: u16 = 8;
const OP_REGISTER: u16 = 9;
const OP_CHECK_IN: u16 = 10;
const OP_LOOK_UP: u16 = 11;
const OP_SEND: u16 = 12;
const OP_RECV: u16 = 13;
const OP_CONSTRUCT: u16 = 14;
const OP_DESTRUCT: u16 = 15;
const OP_DESTROY: u16 = 16;
const OP_SET_QLIMIT: u16 = 17;
const OP_INSERT_MEMBER: u16 = 18;
const OP_EXTRACT_MEMBER: u16 = 19;
const OP_MOVE_MEMBER: u16 = 20;
const OP_MAKE_MEMORY_ENTRY: u16 = 21;
const OP_GET_MEMORY_ENTRY: u16 = 22;
const OP_MAKE_FILEPORT: u16 = 23;
const OP_GET_FILEPORT: u16 = 24;
const OP_PEEK_READY: u16 = 25;
const OP_REQUEST_NOTIFICATION: u16 = 26;

#[repr(C)]
struct PollFd {
    fd: c_int,
    events: i16,
    revents: i16,
}

#[repr(C)]
struct Ucred {
    pid: i32,
    uid: u32,
    gid: u32,
}

extern "C" {
    fn socket(domain: c_int, ty: c_int, proto: c_int) -> c_int;
    fn bind(fd: c_int, addr: *const u8, len: u32) -> c_int;
    fn listen(fd: c_int, backlog: c_int) -> c_int;
    fn accept4(fd: c_int, addr: *mut u8, len: *mut u32, flags: c_int) -> c_int;
    fn connect(fd: c_int, addr: *const u8, len: u32) -> c_int;
    fn open(path: *const c_char, flags: c_int, ...) -> c_int;
    fn close(fd: c_int) -> c_int;
    fn unlink(path: *const c_char) -> c_int;
    fn chmod(path: *const c_char, mode: u32) -> c_int;
    fn flock(fd: c_int, op: c_int) -> c_int;
    fn fcntl(fd: c_int, cmd: c_int, ...) -> c_int;
    fn read(fd: c_int, buf: *mut c_void, count: usize) -> isize;
    fn write(fd: c_int, buf: *const c_void, count: usize) -> isize;
    fn lseek(fd: c_int, off: i64, whence: c_int) -> i64;
    fn getuid() -> u32;
    fn getsockopt(fd: c_int, level: c_int, opt: c_int, val: *mut c_void, len: *mut u32) -> c_int;
    fn setsockopt(fd: c_int, level: c_int, opt: c_int, val: *const c_void, len: u32) -> c_int;
    fn sendmsg(fd: c_int, msg: *const u8, flags: c_int) -> isize;
    fn recvmsg(fd: c_int, msg: *mut u8, flags: c_int) -> isize;
    fn poll(fds: *mut PollFd, nfds: usize, timeout: c_int) -> c_int;
    fn mmap(addr: *mut c_void, len: usize, prot: c_int, flags: c_int, fd: c_int, off: i64) -> *mut c_void;
    fn munmap(addr: *mut c_void, len: usize) -> c_int;
    fn memfd_create(name: *const c_char, flags: u32) -> c_int;
    fn eventfd(initval: u32, flags: c_int) -> c_int;
}

// --- Low-level AF_UNIX + SCM_RIGHTS + eventfd helpers ---

fn enlarge_sock(fd: c_int) {
    let sz: c_int = 4 << 20;
    unsafe {
        setsockopt(fd, SOL_SOCKET, SO_SNDBUF, &sz as *const c_int as *const c_void, 4);
        setsockopt(fd, SOL_SOCKET, SO_RCVBUF, &sz as *const c_int as *const c_void, 4);
    }
}

fn unix_addr(path: &str) -> Option<([u8; 110], u32)> {
    let b = path.as_bytes();
    if b.len() + 1 > 108 {
        return None;
    }
    let mut a = [0u8; 110];
    a[0] = AF_UNIX as u8;
    a[2..2 + b.len()].copy_from_slice(b);
    Some((a, (2 + b.len() + 1) as u32))
}

fn connect_unix(path: &str) -> Option<c_int> {
    let (addr, len) = unix_addr(path)?;
    let fd = unsafe { socket(AF_UNIX, SOCK_STREAM | SOCK_CLOEXEC, 0) };
    if fd < 0 {
        return None;
    }
    enlarge_sock(fd);
    if unsafe { connect(fd, addr.as_ptr(), len) } < 0 {
        unsafe { close(fd); }
        return None;
    }
    Some(fd)
}

fn make_eventfd() -> c_int {
    unsafe { eventfd(0, EFD_CLOEXEC | EFD_NONBLOCK) }
}

pub(crate) fn dup_cloexec(fd: c_int) -> c_int {
    if fd < 0 {
        return -1;
    }
    unsafe { fcntl(fd, F_DUPFD_CLOEXEC, 0) }
}

fn notify_poke(fd: c_int) {
    if fd >= 0 {
        let one: u64 = 1;
        unsafe { write(fd, &one as *const u64 as *const c_void, 8); }
    }
}

fn notify_clear(fd: c_int) {
    if fd >= 0 {
        let mut drain: u64 = 0;
        unsafe { read(fd, &mut drain as *mut u64 as *mut c_void, 8); }
    }
}

fn cmsg_align(n: usize) -> usize {
    (n + 7) & !7
}

fn cmsg_space(datalen: usize) -> usize {
    cmsg_align(16) + cmsg_align(datalen)
}

fn write_rights(buf: &mut [u8], fds: &[c_int]) {
    let datalen = fds.len() * 4;
    let clen = cmsg_align(16) + datalen;
    buf[..8].copy_from_slice(&(clen as u64).to_le_bytes());
    buf[8..12].copy_from_slice(&SOL_SOCKET.to_le_bytes());
    buf[12..16].copy_from_slice(&SCM_RIGHTS.to_le_bytes());
    for (i, fd) in fds.iter().enumerate() {
        buf[16 + i * 4..20 + i * 4].copy_from_slice(&fd.to_le_bytes());
    }
}

fn read_rights(buf: &[u8]) -> Vec<c_int> {
    let mut out = Vec::new();
    let mut off = 0;
    while off + 16 <= buf.len() {
        let clen = u64::from_le_bytes(buf[off..off + 8].try_into().unwrap()) as usize;
        if clen < 16 {
            break;
        }
        let level = i32::from_le_bytes(buf[off + 8..off + 12].try_into().unwrap());
        let ty = i32::from_le_bytes(buf[off + 12..off + 16].try_into().unwrap());
        if level == SOL_SOCKET && ty == SCM_RIGHTS {
            let mut p = off + 16;
            let end = (off + clen).min(buf.len());
            while p + 4 <= end {
                out.push(i32::from_le_bytes(buf[p..p + 4].try_into().unwrap()));
                p += 4;
            }
        }
        let step = cmsg_align(clen);
        if step == 0 {
            break;
        }
        off += step;
    }
    out
}

fn send_once(fd: c_int, buf: &[u8], fds: &[c_int]) -> Option<usize> {
    let iov = [buf.as_ptr() as u64, buf.len() as u64];
    let mut control = if fds.is_empty() {
        Vec::new()
    } else {
        let mut c = vec![0u8; cmsg_space(fds.len() * 4)];
        write_rights(&mut c, fds);
        c
    };
    let mut hdr = [0u8; 56];
    hdr[16..24].copy_from_slice(&(iov.as_ptr() as u64).to_le_bytes());
    hdr[24..32].copy_from_slice(&1u64.to_le_bytes());
    if !control.is_empty() {
        hdr[32..40].copy_from_slice(&(control.as_mut_ptr() as u64).to_le_bytes());
        hdr[40..48].copy_from_slice(&(control.len() as u64).to_le_bytes());
    }
    loop {
        let n = unsafe { sendmsg(fd, hdr.as_ptr(), MSG_NOSIGNAL) };
        if n < 0 {
            if std::io::Error::last_os_error().raw_os_error() == Some(4) {
                continue;
            }
            return None;
        }
        return Some(n as usize);
    }
}

fn send_all(fd: c_int, buf: &[u8], fds: &[c_int]) -> bool {
    let real: Vec<c_int> = fds.iter().copied().filter(|&f| f >= 0).collect();
    let mut sent_fds = false;
    let mut off = 0;
    while off < buf.len() {
        let pass = if !sent_fds { real.as_slice() } else { &[] };
        match send_once(fd, &buf[off..], pass) {
            Some(0) | None => return false,
            Some(n) => {
                sent_fds = true;
                off += n;
            }
        }
    }
    true
}

fn recv_some(fd: c_int) -> Option<(Vec<u8>, Vec<c_int>)> {
    let mut buf = vec![0u8; 64 * 1024];
    let mut control = vec![0u8; cmsg_space(64 * 4)];
    let iov = [buf.as_mut_ptr() as u64, buf.len() as u64];
    let mut hdr = [0u8; 56];
    hdr[16..24].copy_from_slice(&(iov.as_ptr() as u64).to_le_bytes());
    hdr[24..32].copy_from_slice(&1u64.to_le_bytes());
    hdr[32..40].copy_from_slice(&(control.as_mut_ptr() as u64).to_le_bytes());
    hdr[40..48].copy_from_slice(&(control.len() as u64).to_le_bytes());
    let n = loop {
        let r = unsafe { recvmsg(fd, hdr.as_mut_ptr(), MSG_CMSG_CLOEXEC | MSG_NOSIGNAL) };
        if r < 0 {
            if std::io::Error::last_os_error().raw_os_error() == Some(4) {
                continue;
            }
            return None;
        }
        break r;
    };
    if n == 0 {
        return Some((Vec::new(), Vec::new()));
    }
    let clen = u64::from_le_bytes(hdr[40..48].try_into().unwrap()) as usize;
    let fds = if clen > 0 { read_rights(&control[..clen.min(control.len())]) } else { Vec::new() };
    buf.truncate(n as usize);
    Some((buf, fds))
}

struct FrameSock {
    fd: c_int,
    leftover: Vec<u8>,
    pending_fds: Vec<c_int>,
}

impl FrameSock {
    fn new(fd: c_int) -> Self {
        Self {
            fd,
            leftover: Vec::new(),
            pending_fds: Vec::new(),
        }
    }

    fn send_frame(&mut self, payload: &[u8], fds: &[c_int]) -> bool {
        let mut frame = Vec::with_capacity(4 + payload.len());
        frame.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        frame.extend_from_slice(payload);
        send_all(self.fd, &frame, fds)
    }

    fn recv_frame(&mut self) -> Option<(Vec<u8>, Vec<c_int>)> {
        loop {
            if self.leftover.len() >= 4 {
                let n = u32::from_le_bytes(self.leftover[0..4].try_into().ok()?) as usize;
                if n > MAX_INLINE + 128 * 1024 {
                    return None;
                }
                if self.leftover.len() >= 4 + n {
                    let payload = self.leftover[4..4 + n].to_vec();
                    self.leftover.drain(..4 + n);
                    let fds = std::mem::take(&mut self.pending_fds);
                    return Some((payload, fds));
                }
            }
            let (bytes, fds) = recv_some(self.fd)?;
            if bytes.is_empty() && fds.is_empty() {
                return None;
            }
            self.pending_fds.extend(fds);
            self.leftover.extend_from_slice(&bytes);
        }
    }
}

impl Drop for FrameSock {
    fn drop(&mut self) {
        for fd in self.pending_fds.drain(..) {
            if fd >= 0 {
                unsafe { close(fd); }
            }
        }
        if self.fd >= 0 {
            unsafe { close(self.fd); }
        }
    }
}

fn copy_to_memfd(addr: u64, size: u32) -> Result<c_int, i32> {
    if size > MAX_OOL {
        return Err(MACH_SEND_TOO_LARGE);
    }
    let fd = unsafe { memfd_create(b"obuntu-aot-ool\0".as_ptr() as *const c_char, 1) };
    if fd < 0 {
        return Err(MACH_SEND_INVALID_MEMORY);
    }
    if size > 0 {
        if addr < 0x1000 {
            unsafe { close(fd); }
            return Err(MACH_SEND_INVALID_MEMORY);
        }
        let mut slice = unsafe { std::slice::from_raw_parts(addr as *const u8, size as usize) };
        while !slice.is_empty() {
            let n = unsafe { write(fd, slice.as_ptr() as *const c_void, slice.len()) };
            if n <= 0 {
                unsafe { close(fd); }
                return Err(MACH_SEND_INVALID_MEMORY);
            }
            slice = &slice[n as usize..];
        }
        unsafe { lseek(fd, 0, 0); }
    }
    Ok(fd)
}

// --- Binary Wire Reader / Writer ---

struct WireR<'a> {
    b: &'a [u8],
    i: usize,
}

impl<'a> WireR<'a> {
    fn new(b: &'a [u8]) -> Self {
        Self { b, i: 0 }
    }
    fn u8(&mut self) -> Option<u8> {
        let v = *self.b.get(self.i)?;
        self.i += 1;
        Some(v)
    }
    fn u16(&mut self) -> Option<u16> {
        let v = u16::from_le_bytes(self.b.get(self.i..self.i + 2)?.try_into().ok()?);
        self.i += 2;
        Some(v)
    }
    fn u32(&mut self) -> Option<u32> {
        let v = u32::from_le_bytes(self.b.get(self.i..self.i + 4)?.try_into().ok()?);
        self.i += 4;
        Some(v)
    }
    fn i32(&mut self) -> Option<i32> {
        self.u32().map(|v| v as i32)
    }
    fn u64(&mut self) -> Option<u64> {
        let v = u64::from_le_bytes(self.b.get(self.i..self.i + 8)?.try_into().ok()?);
        self.i += 8;
        Some(v)
    }
    fn bytes(&mut self, len: usize) -> Option<&'a [u8]> {
        let s = self.b.get(self.i..self.i + len)?;
        self.i += len;
        Some(s)
    }
}

fn rd_u32(b: &[u8], off: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(off..off + 4)?.try_into().ok()?))
}
fn rd_u64(b: &[u8], off: usize) -> Option<u64> {
    Some(u64::from_le_bytes(b.get(off..off + 8)?.try_into().ok()?))
}
fn wr_u32(b: &mut [u8], off: usize, v: u32) {
    if off + 4 <= b.len() {
        b[off..off + 4].copy_from_slice(&v.to_le_bytes());
    }
}
fn wr_u64(b: &mut [u8], off: usize, v: u64) {
    if off + 8 <= b.len() {
        b[off..off + 8].copy_from_slice(&v.to_le_bytes());
    }
}

// --- Complex Mach Message Descriptor Parsing ---

enum RawDesc {
    Port { at: usize, name: u32, disp: u32 },
    Ool { at: usize, addr: u64, size: u32, dealloc: bool },
    OolPorts { at: usize, addr: u64, count: u32, disp: u8, dealloc: bool },
}

fn parse_descriptors(msg: &[u8]) -> Result<Vec<RawDesc>, i32> {
    let bits = rd_u32(msg, 0).ok_or(MACH_SEND_MSG_TOO_SMALL)?;
    if (bits & MACH_MSGH_BITS_COMPLEX) == 0 {
        return Ok(Vec::new());
    }
    let count = rd_u32(msg, 24).ok_or(MACH_SEND_MSG_TOO_SMALL)? as usize;
    if count > 1024 {
        return Err(MACH_SEND_INVALID_HEADER);
    }
    let mut off = 28usize;
    let mut out = Vec::with_capacity(count);
    for _ in 0..count {
        if off + 12 > msg.len() {
            return Err(MACH_SEND_INVALID_HEADER);
        }
        match msg[off + 11] {
            0 => {
                // MACH_MSG_PORT_DESCRIPTOR (12 bytes)
                let name = rd_u32(msg, off).unwrap_or(0);
                let disp = msg[off + 10] as u32;
                out.push(RawDesc::Port { at: off, name, disp });
                off += 12;
            }
            1 | 3 => {
                // MACH_MSG_OOL_DESCRIPTOR / VOLATILE (16 bytes on 64-bit)
                if off + 16 > msg.len() {
                    return Err(MACH_SEND_INVALID_HEADER);
                }
                let addr = rd_u64(msg, off).unwrap_or(0);
                let dealloc = msg[off + 8] != 0;
                let size = rd_u32(msg, off + 12).unwrap_or(0);
                out.push(RawDesc::Ool { at: off, addr, size, dealloc });
                off += 16;
            }
            2 => {
                // MACH_MSG_OOL_PORTS_DESCRIPTOR (16 bytes on 64-bit)
                if off + 16 > msg.len() {
                    return Err(MACH_SEND_INVALID_HEADER);
                }
                let addr = rd_u64(msg, off).unwrap_or(0);
                let dealloc = msg[off + 8] != 0;
                let disp = msg[off + 10];
                let cnt = rd_u32(msg, off + 12).unwrap_or(0);
                out.push(RawDesc::OolPorts { at: off, addr, count: cnt, disp, dealloc });
                off += 16;
            }
            _ => return Err(MACH_SEND_INVALID_HEADER),
        }
    }
    Ok(out)
}

// --- Broker Core State ---

#[derive(Clone, Copy, PartialEq, Eq)]
enum RightKind {
    Recv,
    Send,
    SendOnce,
}

#[derive(Clone, Copy)]
struct PortHold {
    port_id: u64,
    kind: RightKind,
}

struct QueuedMsg {
    bytes: Vec<u8>,
    local_reply: Option<PortHold>,
    port_descs: Vec<(usize, PortHold)>,
    ool_descs: Vec<(usize, u32, c_int)>,
    ool_port_descs: Vec<(usize, Vec<PortHold>)>,
    sender_pid: u32,
    sender_uid: u32,
    sender_gid: u32,
}

impl Drop for QueuedMsg {
    fn drop(&mut self) {
        for &(_, _, fd) in &self.ool_descs {
            if fd >= 0 {
                unsafe { close(fd); }
            }
        }
    }
}

/// A dead-name notification request: `task_id` named this port `name` and wants
/// `MACH_NOTIFY_DEAD_NAME` on `notify` when its receive right is destroyed.
#[derive(Clone, Copy)]
struct DeadNameReq {
    task_id: u32,
    name: u32,
    notify: u64,
}

struct BrokerPort {
    notify_fd: c_int,
    qlimit: usize,
    queue: VecDeque<QueuedMsg>,
    /// Make-send count (`mach_port_mscount_t`).
    mscount: u32,
    /// `MACH_NOTIFY_NO_SENDERS` request: notify port and the sync threshold.
    no_senders: Option<(u64, u32)>,
    dead_name_reqs: Vec<DeadNameReq>,
    /// The receive right was destroyed: sends fail with `MACH_SEND_INVALID_DEST`.
    dead: bool,
    mem_entry: Option<(c_int, u64, i32)>,
    file_fd: Option<c_int>,
}

impl Drop for BrokerPort {
    fn drop(&mut self) {
        if self.notify_fd >= 0 {
            unsafe { close(self.notify_fd); }
        }
        if let Some((fd, _, _)) = self.mem_entry {
            if fd >= 0 {
                unsafe { close(fd); }
            }
        }
        if let Some(fd) = self.file_fd {
            if fd >= 0 {
                unsafe { close(fd); }
            }
        }
    }
}

struct TaskEntry {
    port_id: u64,
    recv: bool,
    send_refs: u32,
    send_once_refs: u32,
}

struct BrokerPortSet {
    notify_fd: c_int,
    members: Vec<u32>,
}

impl Drop for BrokerPortSet {
    fn drop(&mut self) {
        if self.notify_fd >= 0 {
            unsafe { close(self.notify_fd); }
        }
    }
}

/// The names of a task, found by name or by the port they stand for: a task has one name for a port.
#[derive(Default)]
struct Names {
    all: HashMap<u32, TaskEntry>,
    of_port: HashMap<u64, u32>,
}
impl Names {
    fn insert(&mut self, name: u32, e: TaskEntry) {
        self.of_port.insert(e.port_id, name);
        self.all.insert(name, e);
    }
    fn remove(&mut self, name: &u32) -> Option<TaskEntry> {
        let e = self.all.remove(name)?;
        self.of_port.remove(&e.port_id);
        Some(e)
    }
    fn get_mut(&mut self, name: &u32) -> Option<&mut TaskEntry> {
        self.all.get_mut(name)
    }
    fn for_port(&self, port: u64) -> Option<(u32, &TaskEntry)> {
        let name = *self.of_port.get(&port)?;
        Some((name, self.all.get(&name)?))
    }
}
impl std::ops::Deref for Names {
    type Target = HashMap<u32, TaskEntry>;
    fn deref(&self) -> &Self::Target {
        &self.all
    }
}

struct BrokerTask {
    next_name: u32,
    names: Names,
    port_sets: HashMap<u32, BrokerPortSet>,
    pid: u32,
    uid: u32,
    gid: u32,
}

impl BrokerTask {
    fn new(pid: u32, uid: u32, gid: u32) -> Self {
        Self {
            next_name: IPC_NAME_BASE,
            names: Names::default(),
            port_sets: HashMap::default(),
            pid,
            uid,
            gid,
        }
    }

    fn remove_member_from_all_sets(&mut self, member: u32) {
        for pset in self.port_sets.values_mut() {
            pset.members.retain(|&m| m != member);
        }
    }

    fn alloc_name(&mut self) -> u32 {
        let n = self.next_name;
        self.next_name = self.next_name.wrapping_add(1).max(IPC_NAME_BASE);
        n
    }

    fn grant(&mut self, port_id: u64, kind: RightKind) -> u32 {
        if let Some((existing, _)) = self.names.for_port(port_id) {
            if let Some(e) = self.names.get_mut(&existing) {
                match kind {
                    RightKind::Recv => e.recv = true,
                    RightKind::Send => e.send_refs = e.send_refs.saturating_add(1),
                    RightKind::SendOnce => e.send_once_refs = e.send_once_refs.saturating_add(1),
                }
            }
            return existing;
        }
        let name = self.alloc_name();
        self.names.insert(
            name,
            TaskEntry {
                port_id,
                recv: kind == RightKind::Recv,
                send_refs: u32::from(kind == RightKind::Send),
                send_once_refs: u32::from(kind == RightKind::SendOnce),
            },
        );
        name
    }
}

struct BrokerState {
    next_port_id: u64,
    next_task_id: u32,
    ports: HashMap<u64, BrokerPort>,
    tasks: HashMap<u32, BrokerTask>,
    services: HashMap<String, u64>,
}

impl BrokerState {
    fn new() -> Self {
        Self {
            next_port_id: 1,
            next_task_id: 1,
            ports: HashMap::default(),
            tasks: HashMap::default(),
            services: HashMap::default(),
        }
    }

    fn create_task(&mut self, pid: u32, uid: u32, gid: u32) -> u32 {
        let id = self.next_task_id;
        self.next_task_id += 1;
        self.tasks.insert(id, BrokerTask::new(pid, uid, gid));
        id
    }

    fn remove_task(&mut self, task_id: u32) {
        if let Some(task) = self.tasks.remove(&task_id) {
            for p in self.ports.values_mut() {
                p.dead_name_reqs.retain(|q| q.task_id != task_id);
            }
            for e in task.names.values() {
                if e.send_once_refs > 0 {
                    self.notify_send_once_dropped(e.port_id, e.send_once_refs);
                }
            }
            // The exiting task's rights die with it: watched ports get their no-senders and
            // dead-name notifications.
            self.process_notifications(true);
            let mut pids: Vec<u64> = task.names.values().map(|e| e.port_id).collect();
            pids.sort_unstable();
            pids.dedup();
            for pid in pids {
                self.gc_port(pid);
            }
        }
    }

    fn is_port_referenced(&self, port_id: u64) -> bool {
        if self.services.values().any(|&pid| pid == port_id) {
            return true;
        }
        for task in self.tasks.values() {
            if task.names.for_port(port_id).is_some() {
                return true;
            }
        }
        for port in self.ports.values() {
            for msg in &port.queue {
                if msg.local_reply.as_ref().is_some_and(|h| h.port_id == port_id) {
                    return true;
                }
                if msg.port_descs.iter().any(|(_, h)| h.port_id == port_id) {
                    return true;
                }
                if msg
                    .ool_port_descs
                    .iter()
                    .any(|(_, hs)| hs.iter().any(|h| h.port_id == port_id))
                {
                    return true;
                }
            }
        }
        false
    }

    /// Reclaim `port_id` (and close its kernel `eventfd`/`memfd`/`file_fd`) once no task,
    /// bootstrap service, or in-flight message references it.
    fn gc_port(&mut self, port_id: u64) {
        if port_id == 0 || !self.ports.contains_key(&port_id) {
            return;
        }
        if !self.is_port_referenced(port_id) {
            if let Some(removed) = self.ports.remove(&port_id) {
                // Any messages sitting in the destroyed port's queue may have held the last
                // references to other ports; collect and GC them too.
                let mut nested = Vec::new();
                for msg in &removed.queue {
                    if let Some(ref h) = msg.local_reply {
                        nested.push(h.port_id);
                    }
                    for (_, h) in &msg.port_descs {
                        nested.push(h.port_id);
                    }
                    for (_, hs) in &msg.ool_port_descs {
                        for h in hs {
                            nested.push(h.port_id);
                        }
                    }
                }
                drop(removed);
                nested.sort_unstable();
                nested.dedup();
                for npid in nested {
                    if npid != port_id {
                        self.gc_port(npid);
                    }
                }
            }
        }
    }

    /// Queues `msg` on `dest` and wakes its receiver (and port sets containing it).
    fn deliver(&mut self, dest: u64, msg: QueuedMsg) -> bool {
        let Some(port) = self.ports.get_mut(&dest) else { return false };
        if port.dead {
            return false;
        }
        port.queue.push_back(msg);
        notify_poke(port.notify_fd);
        self.wake_sets_of(dest);
        true
    }

    /// Wakes the port sets the receiver of a port keeps it in.
    fn wake_sets_of(&self, port: u64) {
        for task in self.tasks.values() {
            let Some((name, _)) = task.names.for_port(port).filter(|(_, e)| e.recv) else { continue };
            for pset in task.port_sets.values().filter(|p| p.members.contains(&name)) {
                notify_poke(pset.notify_fd);
            }
        }
    }

    /// The send rights in queued messages, and whether the receive right is in one, for each port.
    fn on_the_way(&self) -> HashMap<u64, (u64, bool)> {
        let mut all: HashMap<u64, (u64, bool)> = HashMap::default();
        for m in self.ports.values().flat_map(|p| p.queue.iter()) {
            let holds = m.local_reply.iter().chain(m.port_descs.iter().map(|(_, h)| h)).chain(m.ool_port_descs.iter().flat_map(|(_, hs)| hs.iter()));
            for h in holds {
                let of = all.entry(h.port_id).or_default();
                match h.kind {
                    RightKind::Send => of.0 += 1,
                    RightKind::Recv => of.1 = true,
                    RightKind::SendOnce => {}
                }
            }
        }
        all
    }

    /// A right that is moved by sending to it is the sender's no more.
    fn use_up(&mut self, task_id: u32, name: u32, how: u32) {
        let Some(t) = self.tasks.get_mut(&task_id) else { return };
        let Some(e) = t.names.get_mut(&name) else { return };
        match how {
            MACH_MSG_TYPE_MOVE_SEND => e.send_refs = e.send_refs.saturating_sub(1),
            MACH_MSG_TYPE_MOVE_SEND_ONCE => e.send_once_refs = e.send_once_refs.saturating_sub(1),
            _ => return,
        }
        if !e.recv && e.send_refs == 0 && e.send_once_refs == 0 {
            let port = e.port_id;
            t.names.remove(&name);
            self.gc_port(port);
        }
    }

    /// Holders of the receive right: a task, or a message carrying it.
    fn has_receiver(&self, port_id: u64, on_the_way: &HashMap<u64, (u64, bool)>) -> bool {
        // Kernel objects (memory entries, fileports) have no receive right and never die.
        self.ports.get(&port_id).is_some_and(|p| p.mem_entry.is_some() || p.file_fd.is_some())
            || self.tasks.values().any(|t| t.names.for_port(port_id).is_some_and(|(_, e)| e.recv))
            || on_the_way.get(&port_id).is_some_and(|w| w.1)
            || self.services.values().any(|&p| p == port_id)
    }

    /// Send rights to `port_id` held by tasks or carried by queued messages.
    fn sender_count(&self, port_id: u64, on_the_way: &HashMap<u64, (u64, bool)>) -> u64 {
        let held: u64 = self.tasks.values().filter_map(|t| t.names.for_port(port_id)).map(|(_, e)| u64::from(e.send_refs)).sum();
        held + on_the_way.get(&port_id).map_or(0, |w| w.0)
    }

    /// A kernel notification message (`mach_msg_header_t` + `NDR_record_t` + one 32-bit
    /// field), as received after the broker swaps header dispositions: local part
    /// `MACH_MSG_TYPE_PORT_SEND_ONCE`, no reply port.
    fn notification(id: i32, value: u32) -> QueuedMsg {
        let mut b = vec![0u8; 36];
        wr_u32(&mut b, 0, MACH_MSG_TYPE_MOVE_SEND_ONCE); // becomes the local disposition on receive
        wr_u32(&mut b, 4, 36);
        wr_u32(&mut b, 20, id as u32);
        b[24 + 4] = 1; // NDR int_rep: little endian
        wr_u32(&mut b, 32, value);
        QueuedMsg {
            bytes: b,
            local_reply: None,
            port_descs: Vec::new(),
            ool_descs: Vec::new(),
            ool_port_descs: Vec::new(),
            sender_pid: 0,
            sender_uid: 0,
            sender_gid: 0,
        }
    }

    /// Bare 24-byte `MACH_NOTIFY_SEND_ONCE` (`msgh_id = 71`) sent when a send-once right is
    /// destroyed unused or its holding task exits.
    fn send_once_notification() -> QueuedMsg {
        let mut b = vec![0u8; 24];
        wr_u32(&mut b, 0, MACH_MSG_TYPE_MOVE_SEND_ONCE);
        wr_u32(&mut b, 4, 24);
        wr_u32(&mut b, 20, MACH_NOTIFY_SEND_ONCE as u32);
        QueuedMsg {
            bytes: b,
            local_reply: None,
            port_descs: Vec::new(),
            ool_descs: Vec::new(),
            ool_port_descs: Vec::new(),
            sender_pid: 0,
            sender_uid: 0,
            sender_gid: 0,
        }
    }

    fn notify_send_once_dropped(&mut self, port_id: u64, count: u32) {
        if count == 0 || !self.has_receiver(port_id, &self.on_the_way()) {
            return;
        }
        for _ in 0..count {
            self.deliver(port_id, Self::send_once_notification());
        }
    }

    /// Fires due notifications: `MACH_NOTIFY_NO_SENDERS` for watched ports whose last send
    /// right went away, `MACH_NOTIFY_DEAD_NAME` (and dead-port semantics) for ports whose
    /// receive right was destroyed. Repeats until stable, since destroying queued messages
    /// can release further rights.
    /// `full`: also sweep ports without requests (after receive rights may have been
    /// destroyed), so sends to them fail instead of queueing forever.
    fn process_notifications(&mut self, full: bool) {
        loop {
            let mut changed = false;
            let ids: Vec<u64> = self
                .ports
                .iter()
                .filter(|(_, p)| !p.dead && (p.no_senders.is_some() || !p.dead_name_reqs.is_empty() || (full && !p.queue.is_empty())))
                .map(|(&id, _)| id)
                .collect();
            // Rights only go away below, and then all is looked at again.
            let on_the_way = if ids.is_empty() { HashMap::default() } else { self.on_the_way() };
            for id in ids {
                if !self.has_receiver(id, &on_the_way) {
                    changed = true;
                    let (reqs, queue) = {
                        let p = self.ports.get_mut(&id).unwrap();
                        p.dead = true;
                        p.no_senders = None;
                        (std::mem::take(&mut p.dead_name_reqs), std::mem::take(&mut p.queue))
                    };
                    let mut dropped_send_once = Vec::new();
                    for m in &queue {
                        if let Some(h) = &m.local_reply {
                            if h.kind == RightKind::SendOnce {
                                dropped_send_once.push(h.port_id);
                            }
                        }
                        for (_, h) in &m.port_descs {
                            if h.kind == RightKind::SendOnce {
                                dropped_send_once.push(h.port_id);
                            }
                        }
                        for (_, hs) in &m.ool_port_descs {
                            for h in hs {
                                if h.kind == RightKind::SendOnce {
                                    dropped_send_once.push(h.port_id);
                                }
                            }
                        }
                    }
                    drop(queue);
                    for pid in dropped_send_once {
                        self.notify_send_once_dropped(pid, 1);
                    }
                    for r in reqs {
                        if self.tasks.contains_key(&r.task_id) {
                            self.deliver(r.notify, Self::notification(MACH_NOTIFY_DEAD_NAME, r.name));
                        }
                    }
                    continue;
                }
                if let Some((notify, sync)) = self.ports.get(&id).and_then(|p| p.no_senders) {
                    let mscount = self.ports.get(&id).map_or(0, |p| p.mscount);
                    if self.sender_count(id, &on_the_way) == 0 && mscount >= sync {
                        if let Some(p) = self.ports.get_mut(&id) {
                            p.no_senders = None;
                        }
                        self.deliver(notify, Self::notification(MACH_NOTIFY_NO_SENDERS, mscount));
                        changed = true;
                    }
                }
            }
            let dead: Vec<u64> = self.ports.iter().filter(|(_, p)| p.dead).map(|(&id, _)| id).collect();
            for id in dead {
                self.gc_port(id);
            }
            if !changed {
                break;
            }
        }
    }

    fn create_port(&mut self) -> (u64, c_int) {
        self.create_port_with_qlimit(QUEUE_LIMIT)
    }

    fn create_port_with_qlimit(&mut self, qlimit: usize) -> (u64, c_int) {
        let id = self.next_port_id;
        self.next_port_id += 1;
        let evfd = make_eventfd();
        let dup = dup_cloexec(evfd);
        self.ports.insert(
            id,
            BrokerPort {
                notify_fd: evfd,
                qlimit: qlimit.clamp(1, QUEUE_LIMIT),
                queue: VecDeque::new(),
                mscount: 0,
                no_senders: None,
                dead_name_reqs: Vec::new(),
                dead: false,
                mem_entry: None,
                file_fd: None,
            },
        );
        (id, dup)
    }

    fn extract_right(&mut self, task_id: u32, local_name: u32, disp: u32) -> Option<PortHold> {
        if local_name == 0 {
            return None;
        }
        let task = self.tasks.get_mut(&task_id)?;
        let entry = task.names.get_mut(&local_name)?;
        let port_id = entry.port_id;
        let kind = match disp {
            MACH_MSG_TYPE_MOVE_RECEIVE => {
                entry.recv = false;
                RightKind::Recv
            }
            MACH_MSG_TYPE_MOVE_SEND => {
                entry.send_refs = entry.send_refs.saturating_sub(1);
                RightKind::Send
            }
            MACH_MSG_TYPE_MOVE_SEND_ONCE => {
                entry.send_once_refs = entry.send_once_refs.saturating_sub(1);
                RightKind::SendOnce
            }
            MACH_MSG_TYPE_MAKE_SEND_ONCE => RightKind::SendOnce,
            MACH_MSG_TYPE_MAKE_SEND => {
                if let Some(p) = self.ports.get_mut(&port_id) {
                    p.mscount = p.mscount.wrapping_add(1);
                }
                RightKind::Send
            }
            _ => RightKind::Send, // COPY_SEND
        };
        let task = self.tasks.get_mut(&task_id)?;
        let entry = task.names.get_mut(&local_name)?;
        if !entry.recv && entry.send_refs == 0 && entry.send_once_refs == 0 {
            task.names.remove(&local_name);
        }
        if kind == RightKind::Recv {
            task.remove_member_from_all_sets(local_name);
        }
        Some(PortHold { port_id, kind })
    }

    fn handle_rpc(&mut self, task_id: u32, req: &[u8], in_fds: Vec<c_int>) -> (Vec<u8>, Vec<c_int>) {
        let op = req.get(..2).map_or(0, |b| u16::from_le_bytes([b[0], b[1]]));
        let out = self.handle_rpc_op(task_id, req, in_fds);
        // Only what can take a right away is followed by a look at who waits for that.
        let status = rd_u32(&out.0, 0).unwrap_or(0) as i32;
        let look = match op {
            OP_SEND => status != MACH_MSG_SUCCESS || req.get(10..14).is_some_and(|b| u32::from(b[0] & 0x1f) == MACH_MSG_TYPE_MOVE_SEND),
            OP_RECV => status == MACH_RCV_TOO_LARGE,
            OP_ALLOC | OP_CONSTRUCT | OP_SET_QLIMIT | OP_INSERT_MEMBER | OP_EXTRACT_MEMBER | OP_MOVE_MEMBER | OP_INSERT_RIGHT | OP_GET_REFS | OP_PORT_TYPE | OP_PEEK
            | OP_PEEK_READY | OP_REGISTER | OP_CHECK_IN | OP_LOOK_UP | OP_MAKE_MEMORY_ENTRY | OP_GET_MEMORY_ENTRY | OP_MAKE_FILEPORT | OP_GET_FILEPORT => false,
            _ => true,
        };
        if look {
            self.process_notifications(matches!(op, OP_MOD_REFS | OP_DESTROY | OP_DESTRUCT | OP_DEALLOC));
        }
        out
    }

    fn handle_rpc_op(&mut self, task_id: u32, req: &[u8], in_fds: Vec<c_int>) -> (Vec<u8>, Vec<c_int>) {
        let mut r = WireR::new(req);
        let mut resp = Vec::new();
        let mut out_fds = Vec::new();
        let Some(op) = r.u16() else {
            for fd in in_fds {
            if fd >= 0 {
                unsafe { close(fd); }
            }
        }
            resp.extend_from_slice(&KERN_INVALID_ARGUMENT.to_le_bytes());
            return (resp, out_fds);
        };

        match op {
            OP_ALLOC => {
                for fd in in_fds {
            if fd >= 0 {
                unsafe { close(fd); }
            }
        }
                let right = r.u32().unwrap_or(MACH_PORT_RIGHT_RECEIVE);
                if right == MACH_PORT_RIGHT_PORT_SET {
                    let evfd = make_eventfd();
                    let client_evfd = dup_cloexec(evfd);
                    let task = self.tasks.get_mut(&task_id).unwrap();
                    let local_name = task.alloc_name();
                    task.port_sets.insert(
                        local_name,
                        BrokerPortSet { notify_fd: evfd, members: Vec::new() },
                    );
                    resp.extend_from_slice(&KERN_SUCCESS.to_le_bytes());
                    resp.extend_from_slice(&local_name.to_le_bytes());
                    if client_evfd >= 0 {
                        out_fds.push(client_evfd);
                    }
                } else {
                    let (port_id, client_evfd) = self.create_port();
                    let local_name = self.tasks.get_mut(&task_id).unwrap().grant(port_id, RightKind::Recv);
                    resp.extend_from_slice(&KERN_SUCCESS.to_le_bytes());
                    resp.extend_from_slice(&local_name.to_le_bytes());
                    if client_evfd >= 0 {
                        out_fds.push(client_evfd);
                    }
                }
            }
            OP_CONSTRUCT => {
                for fd in in_fds {
            if fd >= 0 {
                unsafe { close(fd); }
            }
        }
                let flags = r.u32().unwrap_or(0);
                let req_qlimit = r.u32().unwrap_or(0) as usize;
                let qlimit = if (flags & MPO_QLIMIT) != 0 && req_qlimit > 0 {
                    req_qlimit
                } else {
                    QUEUE_LIMIT
                };
                let (port_id, client_evfd) = self.create_port_with_qlimit(qlimit);
                let task = self.tasks.get_mut(&task_id).unwrap();
                let local_name = task.grant(port_id, RightKind::Recv);
                if (flags & MPO_INSERT_SEND_RIGHT) != 0 {
                    task.grant(port_id, RightKind::Send);
                }
                resp.extend_from_slice(&KERN_SUCCESS.to_le_bytes());
                resp.extend_from_slice(&local_name.to_le_bytes());
                if client_evfd >= 0 {
                    out_fds.push(client_evfd);
                }
            }
            OP_DEALLOC => {
                // Per Apple Mach spec, mach_port_deallocate ONLY decrements send/send-once/dead-name
                // user references and NEVER destroys a receive right!
                for fd in in_fds {
            if fd >= 0 {
                unsafe { close(fd); }
            }
        }
                let name = r.u32().unwrap_or(0);
                let mut dropped_pid = None;
                let mut dropped_send_once = None;
                if let Some(t) = self.tasks.get_mut(&task_id) {
                    if let Some(e) = t.names.get_mut(&name) {
                        if e.send_refs > 0 {
                            e.send_refs -= 1;
                        } else if e.send_once_refs > 0 {
                            e.send_once_refs -= 1;
                            dropped_send_once = Some(e.port_id);
                        }
                        if !e.recv && e.send_refs == 0 && e.send_once_refs == 0 {
                            dropped_pid = Some(e.port_id);
                            t.names.remove(&name);
                        }
                    }
                }
                if let Some(pid) = dropped_send_once {
                    self.notify_send_once_dropped(pid, 1);
                }
                if let Some(pid) = dropped_pid {
                    self.gc_port(pid);
                }
                resp.extend_from_slice(&KERN_SUCCESS.to_le_bytes());
            }
            OP_DESTRUCT => {
                // mach_port_destruct destroys the receive right and adjusts send refs by srdelta.
                for fd in in_fds {
            if fd >= 0 {
                unsafe { close(fd); }
            }
        }
                let name = r.u32().unwrap_or(0);
                let srdelta = r.i32().unwrap_or(0);
                let mut dropped_pid = None;
                if let Some(t) = self.tasks.get_mut(&task_id) {
                    if let Some(e) = t.names.get_mut(&name) {
                        e.recv = false;
                        e.send_refs = (e.send_refs as i64 + srdelta as i64).max(0) as u32;
                        if !e.recv && e.send_refs == 0 && e.send_once_refs == 0 {
                            dropped_pid = Some(e.port_id);
                            t.names.remove(&name);
                        }
                    }
                    t.remove_member_from_all_sets(name);
                }
                if let Some(pid) = dropped_pid {
                    self.gc_port(pid);
                }
                resp.extend_from_slice(&KERN_SUCCESS.to_le_bytes());
            }
            OP_DESTROY => {
                for fd in in_fds {
            if fd >= 0 {
                unsafe { close(fd); }
            }
        }
                let name = r.u32().unwrap_or(0);
                let mut dropped_pid = None;
                let mut dropped_send_once = None;
                if let Some(t) = self.tasks.get_mut(&task_id) {
                    if let Some(old) = t.names.remove(&name) {
                        if old.send_once_refs > 0 {
                            dropped_send_once = Some((old.port_id, old.send_once_refs));
                        }
                        dropped_pid = Some(old.port_id);
                    }
                    t.port_sets.remove(&name);
                    t.remove_member_from_all_sets(name);
                }
                if let Some((pid, count)) = dropped_send_once {
                    self.notify_send_once_dropped(pid, count);
                }
                if let Some(pid) = dropped_pid {
                    self.gc_port(pid);
                }
                resp.extend_from_slice(&KERN_SUCCESS.to_le_bytes());
            }
            OP_SET_QLIMIT => {
                for fd in in_fds {
            if fd >= 0 {
                unsafe { close(fd); }
            }
        }
                let name = r.u32().unwrap_or(0);
                let qlimit = r.u32().unwrap_or(1) as usize;
                let port_id = self.tasks.get(&task_id).and_then(|t| t.names.get(&name)).map(|e| e.port_id);
                if let Some(pid) = port_id {
                    if let Some(p) = self.ports.get_mut(&pid) {
                        p.qlimit = qlimit.clamp(1, QUEUE_LIMIT);
                    }
                }
                resp.extend_from_slice(&KERN_SUCCESS.to_le_bytes());
            }
            OP_MOD_REFS => {
                for fd in in_fds {
            if fd >= 0 {
                unsafe { close(fd); }
            }
        }
                let name = r.u32().unwrap_or(0);
                let right = r.u32().unwrap_or(0);
                let delta = r.i32().unwrap_or(0);
                let mut dropped_pid = None;
                let mut dropped_send_once = None;
                if let Some(t) = self.tasks.get_mut(&task_id) {
                    if right == MACH_PORT_RIGHT_PORT_SET && delta < 0 {
                        t.port_sets.remove(&name);
                    } else if let Some(e) = t.names.get_mut(&name) {
                        if right == MACH_PORT_RIGHT_RECEIVE && delta < 0 {
                            e.recv = false;
                        } else if right == MACH_PORT_RIGHT_SEND {
                            e.send_refs = (e.send_refs as i64 + delta as i64).max(0) as u32;
                        } else if right == MACH_PORT_RIGHT_SEND_ONCE {
                            let before = e.send_once_refs;
                            e.send_once_refs = (e.send_once_refs as i64 + delta as i64).max(0) as u32;
                            if before > e.send_once_refs {
                                dropped_send_once = Some((e.port_id, before - e.send_once_refs));
                            }
                        }
                        let removed_recv = right == MACH_PORT_RIGHT_RECEIVE && delta < 0;
                        if !e.recv && e.send_refs == 0 && e.send_once_refs == 0 {
                            dropped_pid = Some(e.port_id);
                            t.names.remove(&name);
                        }
                        if removed_recv {
                            t.remove_member_from_all_sets(name);
                        }
                    }
                }
                if let Some((pid, count)) = dropped_send_once {
                    self.notify_send_once_dropped(pid, count);
                }
                if let Some(pid) = dropped_pid {
                    self.gc_port(pid);
                }
                resp.extend_from_slice(&KERN_SUCCESS.to_le_bytes());
            }
            OP_INSERT_MEMBER => {
                for fd in in_fds {
            if fd >= 0 {
                unsafe { close(fd); }
            }
        }
                let member = r.u32().unwrap_or(0);
                let pset_name = r.u32().unwrap_or(0);
                let member_pid = self
                    .tasks
                    .get(&task_id)
                    .and_then(|t| t.names.get(&member))
                    .filter(|e| e.recv)
                    .map(|e| e.port_id);
                let Some(pid) = member_pid else {
                    resp.extend_from_slice(&KERN_INVALID_RIGHT.to_le_bytes());
                    return (resp, out_fds);
                };
                let has_queued = self.ports.get(&pid).is_some_and(|p| !p.queue.is_empty());
                if let Some(pset) = self.tasks.get_mut(&task_id).and_then(|t| t.port_sets.get_mut(&pset_name)) {
                    if !pset.members.contains(&member) {
                        pset.members.push(member);
                    }
                    if has_queued {
                        notify_poke(pset.notify_fd);
                    }
                    resp.extend_from_slice(&KERN_SUCCESS.to_le_bytes());
                } else {
                    resp.extend_from_slice(&KERN_INVALID_NAME.to_le_bytes());
                }
            }
            OP_EXTRACT_MEMBER => {
                for fd in in_fds {
            if fd >= 0 {
                unsafe { close(fd); }
            }
        }
                let member = r.u32().unwrap_or(0);
                let pset_name = r.u32().unwrap_or(0);
                if let Some(pset) = self.tasks.get_mut(&task_id).and_then(|t| t.port_sets.get_mut(&pset_name)) {
                    let before = pset.members.len();
                    pset.members.retain(|&m| m != member);
                    let rc = if pset.members.len() < before { KERN_SUCCESS } else { KERN_NOT_IN_SET };
                    resp.extend_from_slice(&rc.to_le_bytes());
                } else {
                    resp.extend_from_slice(&KERN_INVALID_NAME.to_le_bytes());
                }
            }
            OP_MOVE_MEMBER => {
                for fd in in_fds {
            if fd >= 0 {
                unsafe { close(fd); }
            }
        }
                let member = r.u32().unwrap_or(0);
                let pset_name = r.u32().unwrap_or(0);
                let member_pid = self
                    .tasks
                    .get(&task_id)
                    .and_then(|t| t.names.get(&member))
                    .filter(|e| e.recv)
                    .map(|e| e.port_id);
                let Some(pid) = member_pid else {
                    resp.extend_from_slice(&KERN_INVALID_RIGHT.to_le_bytes());
                    return (resp, out_fds);
                };
                if pset_name != 0
                    && !self.tasks.get(&task_id).is_some_and(|t| t.port_sets.contains_key(&pset_name))
                {
                    resp.extend_from_slice(&KERN_INVALID_NAME.to_le_bytes());
                    return (resp, out_fds);
                }
                let has_queued = self.ports.get(&pid).is_some_and(|p| !p.queue.is_empty());
                if let Some(t) = self.tasks.get_mut(&task_id) {
                    t.remove_member_from_all_sets(member);
                    if pset_name != 0 {
                        if let Some(pset) = t.port_sets.get_mut(&pset_name) {
                            pset.members.push(member);
                            if has_queued {
                                notify_poke(pset.notify_fd);
                            }
                        }
                    }
                }
                resp.extend_from_slice(&KERN_SUCCESS.to_le_bytes());
            }
            OP_INSERT_RIGHT => {
                for fd in in_fds {
            if fd >= 0 {
                unsafe { close(fd); }
            }
        }
                let name = r.u32().unwrap_or(0);
                let _poly = r.u32().unwrap_or(0);
                let poly_poly = r.u32().unwrap_or(MACH_MSG_TYPE_MAKE_SEND);
                if let Some(t) = self.tasks.get_mut(&task_id) {
                    if let Some(e) = t.names.get_mut(&name) {
                        match poly_poly {
                            MACH_MSG_TYPE_MAKE_SEND_ONCE | MACH_MSG_TYPE_MOVE_SEND_ONCE => {
                                e.send_once_refs = e.send_once_refs.saturating_add(1);
                            }
                            _ => {
                                e.send_refs = e.send_refs.saturating_add(1);
                                if poly_poly == MACH_MSG_TYPE_MAKE_SEND {
                                    if let Some(p) = self.ports.get_mut(&e.port_id) {
                                        p.mscount = p.mscount.wrapping_add(1);
                                    }
                                }
                            }
                        }
                    }
                }
                resp.extend_from_slice(&KERN_SUCCESS.to_le_bytes());
            }
            OP_EXTRACT_RIGHT => {
                for fd in in_fds {
            if fd >= 0 {
                unsafe { close(fd); }
            }
        }
                let name = r.u32().unwrap_or(0);
                let _msgt = r.u32().unwrap_or(MACH_MSG_TYPE_COPY_SEND);
                let exists = self.tasks.get(&task_id).is_some_and(|t| t.names.contains_key(&name));
                if exists {
                    resp.extend_from_slice(&KERN_SUCCESS.to_le_bytes());
                    resp.extend_from_slice(&name.to_le_bytes());
                    resp.extend_from_slice(&MACH_MSG_TYPE_MOVE_SEND.to_le_bytes());
                } else {
                    resp.extend_from_slice(&KERN_INVALID_NAME.to_le_bytes());
                }
            }
            OP_GET_REFS => {
                for fd in in_fds {
            if fd >= 0 {
                unsafe { close(fd); }
            }
        }
                let name = r.u32().unwrap_or(0);
                let right = r.u32().unwrap_or(0);
                let refs = self
                    .tasks
                    .get(&task_id)
                    .map(|t| {
                        if t.port_sets.contains_key(&name) {
                            u32::from(right == MACH_PORT_RIGHT_PORT_SET)
                        } else if let Some(e) = t.names.get(&name) {
                            match right {
                                MACH_PORT_RIGHT_RECEIVE => u32::from(e.recv),
                                MACH_PORT_RIGHT_SEND_ONCE => e.send_once_refs,
                                _ => e.send_refs.max(u32::from(e.recv)),
                            }
                        } else {
                            0
                        }
                    })
                    .unwrap_or(0);
                resp.extend_from_slice(&KERN_SUCCESS.to_le_bytes());
                resp.extend_from_slice(&refs.to_le_bytes());
            }
            OP_PORT_TYPE => {
                for fd in in_fds {
            if fd >= 0 {
                unsafe { close(fd); }
            }
        }
                let name = r.u32().unwrap_or(0);
                let ptype = self
                    .tasks
                    .get(&task_id)
                    .map(|t| {
                        if t.port_sets.contains_key(&name) {
                            MACH_PORT_TYPE_PORT_SET
                        } else if let Some(e) = t.names.get(&name) {
                            let mut m = 0u32;
                            if e.send_refs > 0 { m |= MACH_PORT_TYPE_SEND; }
                            if e.recv { m |= MACH_PORT_TYPE_RECEIVE; }
                            if e.send_once_refs > 0 { m |= MACH_PORT_TYPE_SEND_ONCE; }
                            m
                        } else {
                            0
                        }
                    })
                    .unwrap_or(0);
                resp.extend_from_slice(&KERN_SUCCESS.to_le_bytes());
                resp.extend_from_slice(&ptype.to_le_bytes());
            }
            OP_PEEK => {
                for fd in in_fds {
            if fd >= 0 {
                unsafe { close(fd); }
            }
        }
                let name = r.u32().unwrap_or(0);
                let port_id = self.tasks.get(&task_id).and_then(|t| t.names.get(&name)).map(|e| e.port_id);
                if let Some(front) = port_id.and_then(|pid| self.ports.get(&pid)?.queue.front()) {
                    let msg_id = rd_u32(&front.bytes, 20).unwrap_or(0) as i32;
                    resp.extend_from_slice(&KERN_SUCCESS.to_le_bytes());
                    resp.extend_from_slice(&(front.bytes.len() as u32).to_le_bytes());
                    resp.extend_from_slice(&msg_id.to_le_bytes());
                } else {
                    resp.extend_from_slice(&KERN_FAILURE.to_le_bytes());
                }
            }
            OP_REGISTER => {
                for fd in in_fds {
            if fd >= 0 {
                unsafe { close(fd); }
            }
        }
                let local_name = r.u32().unwrap_or(0);
                let nlen = r.u32().unwrap_or(0) as usize;
                let sname = r
                    .bytes(nlen)
                    .map(|b| String::from_utf8_lossy(b).into_owned())
                    .unwrap_or_default();
                let port_id = self
                    .tasks
                    .get(&task_id)
                    .and_then(|t| t.names.get(&local_name))
                    .map(|e| e.port_id);
                if let Some(pid) = port_id {
                    self.services.insert(sname, pid);
                    resp.extend_from_slice(&KERN_SUCCESS.to_le_bytes());
                } else {
                    resp.extend_from_slice(&KERN_INVALID_NAME.to_le_bytes());
                }
            }
            OP_CHECK_IN => {
                for fd in in_fds {
            if fd >= 0 {
                unsafe { close(fd); }
            }
        }
                let nlen = r.u32().unwrap_or(0) as usize;
                let sname = r
                    .bytes(nlen)
                    .map(|b| String::from_utf8_lossy(b).into_owned())
                    .unwrap_or_default();
                let (port_id, client_evfd) = if let Some(&existing_pid) = self.services.get(&sname) {
                    let dup = self
                        .ports
                        .get(&existing_pid)
                        .map(|p| dup_cloexec(p.notify_fd))
                        .unwrap_or(-1);
                    (existing_pid, dup)
                } else {
                    let (pid, dup) = self.create_port();
                    self.services.insert(sname, pid);
                    (pid, dup)
                };
                let task = self.tasks.get_mut(&task_id).unwrap();
                let local_name = task.grant(port_id, RightKind::Recv);
                task.grant(port_id, RightKind::Send);
                resp.extend_from_slice(&KERN_SUCCESS.to_le_bytes());
                resp.extend_from_slice(&local_name.to_le_bytes());
                if client_evfd >= 0 {
                    out_fds.push(client_evfd);
                }
            }
            OP_LOOK_UP => {
                for fd in in_fds {
            if fd >= 0 {
                unsafe { close(fd); }
            }
        }
                let nlen = r.u32().unwrap_or(0) as usize;
                let sname = r
                    .bytes(nlen)
                    .map(|b| String::from_utf8_lossy(b).into_owned())
                    .unwrap_or_default();
                if let Some(&port_id) = self.services.get(&sname) {
                    let local_name = self.tasks.get_mut(&task_id).unwrap().grant(port_id, RightKind::Send);
                    resp.extend_from_slice(&KERN_SUCCESS.to_le_bytes());
                    resp.extend_from_slice(&local_name.to_le_bytes());
                } else {
                    resp.extend_from_slice(&BOOTSTRAP_UNKNOWN_SERVICE.to_le_bytes());
                }
            }
            OP_SEND => {
                let send_option = r.u32().unwrap_or(0);
                let Some(mlen) = r.u32().map(|v| v as usize) else {
                    for fd in in_fds {
            if fd >= 0 {
                unsafe { close(fd); }
            }
        }
                    resp.extend_from_slice(&MACH_SEND_INVALID_DATA.to_le_bytes());
                    return (resp, out_fds);
                };
                let Some(mbytes) = r.bytes(mlen).map(|s| s.to_vec()) else {
                    for fd in in_fds {
            if fd >= 0 {
                unsafe { close(fd); }
            }
        }
                    resp.extend_from_slice(&MACH_SEND_INVALID_DATA.to_le_bytes());
                    return (resp, out_fds);
                };
                let num_ools = r.u32().unwrap_or(0) as usize;
                let mut ool_meta = Vec::with_capacity(num_ools);
                for _ in 0..num_ools {
                    let at = r.u32().unwrap_or(0) as usize;
                    let sz = r.u32().unwrap_or(0);
                    ool_meta.push((at, sz));
                }
                let num_ool_ports = r.u32().unwrap_or(0) as usize;
                let mut ool_port_meta = Vec::with_capacity(num_ool_ports);
                for _ in 0..num_ool_ports {
                    let at = r.u32().unwrap_or(0) as usize;
                    let disp = r.u8().unwrap_or(MACH_MSG_TYPE_COPY_SEND as u8) as u32;
                    let cnt = r.u32().unwrap_or(0) as usize;
                    let mut names = Vec::with_capacity(cnt);
                    for _ in 0..cnt {
                        names.push(r.u32().unwrap_or(0));
                    }
                    ool_port_meta.push((at, disp, names));
                }

                if mbytes.len() < 24 {
                    for fd in in_fds {
            if fd >= 0 {
                unsafe { close(fd); }
            }
        }
                    resp.extend_from_slice(&MACH_SEND_MSG_TOO_SMALL.to_le_bytes());
                    return (resp, out_fds);
                }
                let bits = rd_u32(&mbytes, 0).unwrap_or(0);
                let remote_name = rd_u32(&mbytes, 8).unwrap_or(0);
                let local_name = rd_u32(&mbytes, 12).unwrap_or(0);
                let dest_port_id = self
                    .tasks
                    .get(&task_id)
                    .and_then(|t| t.names.get(&remote_name))
                    .map(|e| e.port_id);
                let Some(dest_pid) = dest_port_id else {
                    for fd in in_fds {
            if fd >= 0 {
                unsafe { close(fd); }
            }
        }
                    resp.extend_from_slice(&MACH_SEND_INVALID_DEST.to_le_bytes());
                    return (resp, out_fds);
                };

                let local_disp = (bits >> 8) & 0x1f;
                let local_reply = if local_name != 0 && local_disp != 0 {
                    self.extract_right(task_id, local_name, local_disp)
                } else {
                    None
                };

                let mut port_descs = Vec::new();
                if let Ok(descs) = parse_descriptors(&mbytes) {
                    for d in descs {
                        if let RawDesc::Port { at, name, disp } = d {
                            if let Some(hold) = self.extract_right(task_id, name, disp) {
                                port_descs.push((at, hold));
                            }
                        }
                    }
                }

                let mut ool_descs = Vec::with_capacity(ool_meta.len());
                let mut fd_iter = in_fds.into_iter();
                for (at, sz) in ool_meta {
                    let fd = fd_iter.next().unwrap_or(-1);
                    ool_descs.push((at, sz, fd));
                }
                for leftover_fd in fd_iter {
                    if leftover_fd >= 0 {
                        unsafe { close(leftover_fd); }
                    }
                }

                let mut ool_port_descs = Vec::with_capacity(ool_port_meta.len());
                for (at, disp, names) in ool_port_meta {
                    let mut holds = Vec::with_capacity(names.len());
                    for nm in names {
                        if let Some(h) = self.extract_right(task_id, nm, disp) {
                            holds.push(h);
                        } else {
                            holds.push(PortHold { port_id: 0, kind: RightKind::Send });
                        }
                    }
                    ool_port_descs.push((at, holds));
                }

                let (sender_pid, sender_uid, sender_gid) = self
                    .tasks
                    .get(&task_id)
                    .map(|t| (t.pid, t.uid, t.gid))
                    .unwrap_or((0, 0, 0));

                if let Some(port) = self.ports.get_mut(&dest_pid).filter(|p| !p.dead) {
                    if port.queue.len() >= port.qlimit {
                        for (_, _, fd) in ool_descs {
                            if fd >= 0 { unsafe { close(fd); } }
                        }
                        let rc = if (send_option & MACH_SEND_TIMEOUT) != 0 {
                            MACH_SEND_TIMED_OUT
                        } else {
                            MACH_SEND_TOO_LARGE
                        };
                        resp.extend_from_slice(&rc.to_le_bytes());
                    } else {
                        port.queue.push_back(QueuedMsg {
                            bytes: mbytes,
                            local_reply,
                            port_descs,
                            ool_descs,
                            ool_port_descs,
                            sender_pid,
                            sender_uid,
                            sender_gid,
                        });
                        notify_poke(port.notify_fd);
                        self.wake_sets_of(dest_pid);
                        self.use_up(task_id, remote_name, bits & 0x1f);
                        resp.extend_from_slice(&MACH_MSG_SUCCESS.to_le_bytes());
                    }
                } else {
                    for (_, _, fd) in ool_descs {
                        if fd >= 0 { unsafe { close(fd); } }
                    }
                    resp.extend_from_slice(&MACH_SEND_INVALID_DEST.to_le_bytes());
                }
            }
            OP_REQUEST_NOTIFICATION => {
                for fd in in_fds {
                    if fd >= 0 {
                        unsafe { close(fd); }
                    }
                }
                let name = r.u32().unwrap_or(0);
                let msgid = r.i32().unwrap_or(0);
                let sync = r.u32().unwrap_or(0);
                let notify_name = r.u32().unwrap_or(0);
                let entry = self.tasks.get(&task_id).and_then(|t| t.names.get(&name)).map(|e| (e.port_id, e.recv));
                let notify = if notify_name == 0 {
                    None
                } else {
                    self.tasks.get(&task_id).and_then(|t| t.names.get(&notify_name)).map(|e| e.port_id)
                };
                let rc = match (entry, msgid) {
                    (None, _) => KERN_INVALID_NAME,
                    (Some(_), _) if notify_name != 0 && notify.is_none() => KERN_INVALID_ARGUMENT,
                    (Some((port_id, recv)), MACH_NOTIFY_NO_SENDERS) => {
                        if !recv {
                            KERN_INVALID_RIGHT
                        } else {
                            if let Some(p) = self.ports.get_mut(&port_id) {
                                p.no_senders = notify.map(|n| (n, sync));
                            }
                            KERN_SUCCESS
                        }
                    }
                    (Some((port_id, _)), MACH_NOTIFY_DEAD_NAME) => {
                        if let Some(p) = self.ports.get_mut(&port_id) {
                            p.dead_name_reqs.retain(|q| !(q.task_id == task_id && q.name == name));
                            match notify {
                                Some(n) if p.dead && sync != 0 => {
                                    // Already dead: XNU notifies at once when `sync` is set.
                                    let msg = Self::notification(MACH_NOTIFY_DEAD_NAME, name);
                                    self.deliver(n, msg);
                                }
                                Some(n) => p.dead_name_reqs.push(DeadNameReq { task_id, name, notify: n }),
                                None => {}
                            }
                        }
                        KERN_SUCCESS
                    }
                    // PORT_DESTROYED, SEND_ONCE and SEND_POSSIBLE requests are not supported.
                    _ => KERN_INVALID_VALUE,
                };
                resp.extend_from_slice(&rc.to_le_bytes());
                // `previous`: no previously registered send-once right is handed back.
                resp.extend_from_slice(&0u32.to_le_bytes());
            }
            OP_RECV => {
                for fd in in_fds {
            if fd >= 0 {
                unsafe { close(fd); }
            }
        }
                let rcv_name = r.u32().unwrap_or(0);
                let rcv_size = r.u32().unwrap_or(0) as usize;
                let rcv_large = r.u8().unwrap_or(0) != 0;

                // Resolve either a port set (picking the first member with a queued message)
                // or a direct receive right.
                let is_pset = self
                    .tasks
                    .get(&task_id)
                    .is_some_and(|t| t.port_sets.contains_key(&rcv_name));

                let (actual_local_name, pid) = if is_pset {
                    let task = self.tasks.get(&task_id).unwrap();
                    let pset = task.port_sets.get(&rcv_name).unwrap();
                    let found = pset.members.iter().find_map(|&m| {
                        let e = task.names.get(&m)?;
                        if !e.recv {
                            return None;
                        }
                        let p = self.ports.get(&e.port_id)?;
                        (!p.queue.is_empty()).then_some((m, e.port_id))
                    });
                    if let Some(pair) = found {
                        pair
                    } else {
                        notify_clear(pset.notify_fd);
                        resp.extend_from_slice(&MACH_RCV_EMPTY.to_le_bytes());
                        return (resp, out_fds);
                    }
                } else {
                    let port_id = self
                        .tasks
                        .get(&task_id)
                        .and_then(|t| t.names.get(&rcv_name))
                        .filter(|e| e.recv)
                        .map(|e| e.port_id);
                    let Some(pid) = port_id else {
                        resp.extend_from_slice(&MACH_RCV_INVALID_NAME.to_le_bytes());
                        return (resp, out_fds);
                    };
                    (rcv_name, pid)
                };

                let qmsg_opt = {
                    let Some(port) = self.ports.get_mut(&pid) else {
                        resp.extend_from_slice(&MACH_RCV_INVALID_NAME.to_le_bytes());
                        return (resp, out_fds);
                    };
                    if let Some(front) = port.queue.front() {
                        if rcv_size < front.bytes.len() {
                            let prefix_len = rcv_size.min(front.bytes.len());
                            let mut prefix = front.bytes[..prefix_len].to_vec();
                            if prefix.len() >= 16 {
                                wr_u32(&mut prefix, 12, actual_local_name);
                            }
                            if !rcv_large {
                                port.queue.pop_front();
                                if port.queue.is_empty() {
                                    notify_clear(port.notify_fd);
                                }
                            }
                            if is_pset {
                                if let Some(task) = self.tasks.get(&task_id) {
                                    if let Some(pset) = task.port_sets.get(&rcv_name) {
                                        let any_left = pset.members.iter().any(|&m| {
                                            task.names
                                                .get(&m)
                                                .filter(|e| e.recv)
                                                .and_then(|e| self.ports.get(&e.port_id))
                                                .is_some_and(|p| !p.queue.is_empty())
                                        });
                                        if !any_left {
                                            notify_clear(pset.notify_fd);
                                        }
                                    }
                                }
                            }
                            resp.extend_from_slice(&MACH_RCV_TOO_LARGE.to_le_bytes());
                            resp.extend_from_slice(&(prefix.len() as u32).to_le_bytes());
                            resp.extend_from_slice(&prefix);
                            return (resp, out_fds);
                        }
                    }
                    let msg = port.queue.pop_front();
                    if port.queue.is_empty() {
                        notify_clear(port.notify_fd);
                    }
                    msg
                };

                if is_pset {
                    if let Some(task) = self.tasks.get(&task_id) {
                        if let Some(pset) = task.port_sets.get(&rcv_name) {
                            let any_left = pset.members.iter().any(|&m| {
                                task.names
                                    .get(&m)
                                    .filter(|e| e.recv)
                                    .and_then(|e| self.ports.get(&e.port_id))
                                    .is_some_and(|p| !p.queue.is_empty())
                            });
                            if !any_left {
                                notify_clear(pset.notify_fd);
                            }
                        }
                    }
                }

                let Some(mut qmsg) = qmsg_opt else {
                    resp.extend_from_slice(&MACH_RCV_EMPTY.to_le_bytes());
                    return (resp, out_fds);
                };

                // Rewrite header bits and reply port into receiver's namespace.
                // For port sets, msgh_local_port MUST be the member port's local name!
                let old_bits = rd_u32(&qmsg.bytes, 0).unwrap_or(0);
                let old_remote = old_bits & 0x1f;
                let old_local = (old_bits >> 8) & 0x1f;
                let new_bits = (old_bits & !0x1f1f) | old_local | (old_remote << 8);
                wr_u32(&mut qmsg.bytes, 0, new_bits);
                wr_u32(&mut qmsg.bytes, 12, actual_local_name);

                let mut recv_ev_ports: Vec<(u32, c_int)> = Vec::new();
                let mut grant_hold = |st: &mut BrokerState, hold: PortHold| -> u32 {
                    if hold.port_id == 0 {
                        return 0;
                    }
                    let new_name = st.tasks.get_mut(&task_id).unwrap().grant(hold.port_id, hold.kind);
                    if hold.kind == RightKind::Recv {
                        if let Some(p) = st.ports.get(&hold.port_id) {
                            let d = dup_cloexec(p.notify_fd);
                            if d >= 0 {
                                recv_ev_ports.push((new_name, d));
                            }
                        }
                    }
                    new_name
                };

                let reply_name = match qmsg.local_reply {
                    Some(h) => grant_hold(self, h),
                    None => 0,
                };
                wr_u32(&mut qmsg.bytes, 8, reply_name);

                for &(at, hold) in &qmsg.port_descs {
                    let new_name = grant_hold(self, hold);
                    wr_u32(&mut qmsg.bytes, at, new_name);
                    if at + 11 < qmsg.bytes.len() {
                        qmsg.bytes[at + 10] = match hold.kind {
                            RightKind::Recv => MACH_MSG_TYPE_MOVE_RECEIVE as u8,
                            RightKind::Send => MACH_MSG_TYPE_MOVE_SEND as u8,
                            RightKind::SendOnce => MACH_MSG_TYPE_MOVE_SEND_ONCE as u8,
                        };
                    }
                }

                let mut out_ool_ports: Vec<(usize, Vec<u32>)> = Vec::with_capacity(qmsg.ool_port_descs.len());
                for (at, holds) in &qmsg.ool_port_descs {
                    let mut names = Vec::with_capacity(holds.len());
                    for &h in holds {
                        names.push(grant_hold(self, h));
                    }
                    out_ool_ports.push((*at, names));
                }

                // Pack response: [rc][msg_len][msg_bytes][num_recv_ports]{local_name}[num_ools]{at,size}[num_ool_ports]{at,cnt,names...}
                resp.extend_from_slice(&MACH_MSG_SUCCESS.to_le_bytes());
                resp.extend_from_slice(&(qmsg.bytes.len() as u32).to_le_bytes());
                resp.extend_from_slice(&qmsg.bytes);
                resp.extend_from_slice(&(recv_ev_ports.len() as u32).to_le_bytes());
                for (local_name, fd) in recv_ev_ports {
                    resp.extend_from_slice(&local_name.to_le_bytes());
                    out_fds.push(fd);
                }
                let ools = std::mem::take(&mut qmsg.ool_descs);
                resp.extend_from_slice(&(ools.len() as u32).to_le_bytes());
                for (at, sz, fd) in ools {
                    resp.extend_from_slice(&(at as u32).to_le_bytes());
                    resp.extend_from_slice(&sz.to_le_bytes());
                    out_fds.push(fd);
                }
                resp.extend_from_slice(&(out_ool_ports.len() as u32).to_le_bytes());
                for (at, names) in out_ool_ports {
                    resp.extend_from_slice(&(at as u32).to_le_bytes());
                    resp.extend_from_slice(&(names.len() as u32).to_le_bytes());
                    for nm in names {
                        resp.extend_from_slice(&nm.to_le_bytes());
                    }
                }
                resp.extend_from_slice(&qmsg.sender_pid.to_le_bytes());
                resp.extend_from_slice(&qmsg.sender_uid.to_le_bytes());
                resp.extend_from_slice(&qmsg.sender_gid.to_le_bytes());
            }
            OP_MAKE_MEMORY_ENTRY => {
                let size = r.u64().unwrap_or(0);
                let max_prot = r.i32().unwrap_or(3);
                let mut fd_iter = in_fds.into_iter();
                let memfd = fd_iter.next().unwrap_or(-1);
                for extra in fd_iter {
                    if extra >= 0 {
                        unsafe { close(extra); }
                    }
                }
                if memfd < 0 || size == 0 {
                    if memfd >= 0 {
                        unsafe { close(memfd); }
                    }
                    resp.extend_from_slice(&KERN_INVALID_ARGUMENT.to_le_bytes());
                    return (resp, out_fds);
                }
                let id = self.next_port_id;
                self.next_port_id += 1;
                self.ports.insert(
                    id,
                    BrokerPort {
                        notify_fd: -1,
                        qlimit: 1,
                        queue: VecDeque::new(),
                        mscount: 0,
                        no_senders: None,
                        dead_name_reqs: Vec::new(),
                        dead: false,
                        mem_entry: Some((memfd, size, max_prot)),
                        file_fd: None,
                    },
                );
                let local_name = self.tasks.get_mut(&task_id).unwrap().grant(id, RightKind::Send);
                resp.extend_from_slice(&KERN_SUCCESS.to_le_bytes());
                resp.extend_from_slice(&local_name.to_le_bytes());
            }
            OP_GET_MEMORY_ENTRY => {
                for fd in in_fds {
            if fd >= 0 {
                unsafe { close(fd); }
            }
        }
                let local_name = r.u32().unwrap_or(0);
                let found = self
                    .tasks
                    .get(&task_id)
                    .and_then(|t| t.names.get(&local_name))
                    .and_then(|e| self.ports.get(&e.port_id))
                    .and_then(|p| p.mem_entry);
                if let Some((memfd, size, max_prot)) = found {
                    let dup = dup_cloexec(memfd);
                    if dup >= 0 {
                        resp.extend_from_slice(&KERN_SUCCESS.to_le_bytes());
                        resp.extend_from_slice(&size.to_le_bytes());
                        resp.extend_from_slice(&max_prot.to_le_bytes());
                        out_fds.push(dup);
                    } else {
                        resp.extend_from_slice(&KERN_FAILURE.to_le_bytes());
                    }
                } else {
                    resp.extend_from_slice(&KERN_INVALID_NAME.to_le_bytes());
                }
            }
            OP_MAKE_FILEPORT => {
                let mut fd_iter = in_fds.into_iter();
                let file_fd = fd_iter.next().unwrap_or(-1);
                for extra in fd_iter {
                    if extra >= 0 {
                        unsafe { close(extra); }
                    }
                }
                if file_fd < 0 {
                    resp.extend_from_slice(&KERN_INVALID_ARGUMENT.to_le_bytes());
                    return (resp, out_fds);
                }
                let id = self.next_port_id;
                self.next_port_id += 1;
                self.ports.insert(
                    id,
                    BrokerPort {
                        notify_fd: -1,
                        qlimit: 1,
                        queue: VecDeque::new(),
                        mscount: 0,
                        no_senders: None,
                        dead_name_reqs: Vec::new(),
                        dead: false,
                        mem_entry: None,
                        file_fd: Some(file_fd),
                    },
                );
                let local_name = self.tasks.get_mut(&task_id).unwrap().grant(id, RightKind::Send);
                resp.extend_from_slice(&KERN_SUCCESS.to_le_bytes());
                resp.extend_from_slice(&local_name.to_le_bytes());
            }
            OP_GET_FILEPORT => {
                for fd in in_fds {
            if fd >= 0 {
                unsafe { close(fd); }
            }
        }
                let local_name = r.u32().unwrap_or(0);
                let found = self
                    .tasks
                    .get(&task_id)
                    .and_then(|t| t.names.get(&local_name))
                    .and_then(|e| self.ports.get(&e.port_id))
                    .and_then(|p| p.file_fd);
                if let Some(fd) = found.filter(|&f| f >= 0) {
                    let dup = dup_cloexec(fd);
                    if dup >= 0 {
                        resp.extend_from_slice(&KERN_SUCCESS.to_le_bytes());
                        out_fds.push(dup);
                    } else {
                        resp.extend_from_slice(&KERN_FAILURE.to_le_bytes());
                    }
                } else {
                    resp.extend_from_slice(&KERN_INVALID_NAME.to_le_bytes());
                }
            }
            OP_PEEK_READY => {
                for fd in in_fds {
            if fd >= 0 {
                unsafe { close(fd); }
            }
        }
                let rcv_name = r.u32().unwrap_or(0);
                let ready_name = if let Some(task) = self.tasks.get(&task_id) {
                    if let Some(pset) = task.port_sets.get(&rcv_name) {
                        if let Some(m) = pset.members.iter().copied().find(|&m| {
                            task.names
                                .get(&m)
                                .filter(|e| e.recv)
                                .and_then(|e| self.ports.get(&e.port_id))
                                .is_some_and(|p| !p.queue.is_empty())
                        }) {
                            m
                        } else {
                            notify_clear(pset.notify_fd);
                            0
                        }
                    } else if let Some(entry) = task.names.get(&rcv_name).filter(|e| e.recv) {
                        if let Some(port) = self.ports.get(&entry.port_id) {
                            if !port.queue.is_empty() {
                                rcv_name
                            } else {
                                notify_clear(port.notify_fd);
                                0
                            }
                        } else {
                            0
                        }
                    } else {
                        0
                    }
                } else {
                    0
                };
                resp.extend_from_slice(&ready_name.to_le_bytes());
            }
            _ => {
                for fd in in_fds {
            if fd >= 0 {
                unsafe { close(fd); }
            }
        }
                resp.extend_from_slice(&KERN_INVALID_ARGUMENT.to_le_bytes());
            }
        }
        (resp, out_fds)
    }
}

fn raise_nofile_limit() {
    #[repr(C)]
    struct Rlimit {
        rlim_cur: u64,
        rlim_max: u64,
    }
    unsafe extern "C" {
        fn getrlimit(resource: c_int, rlim: *mut Rlimit) -> c_int;
        fn setrlimit(resource: c_int, rlim: *const Rlimit) -> c_int;
    }
    let mut rl = Rlimit { rlim_cur: 0, rlim_max: 0 };
    if unsafe { getrlimit(7 /* RLIMIT_NOFILE */, &mut rl) } == 0 {
        let target = rl.rlim_max.min(65536);
        if rl.rlim_cur < target {
            rl.rlim_cur = target;
            unsafe { setrlimit(7, &rl); }
        }
    }
}

/// Connections the broker is serving and whether any client has connected yet.
static ACTIVE_CLIENTS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
static EVER_CONNECTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Executable that hosts the broker daemon (`<exe> __mach-broker`), set by the CLI.
static DAEMON_EXE: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();

/// Lets the broker run as its own process (`exe __mach-broker`) instead of a thread of the
/// first app, so Mach ports outlive any one app process as they outlive tasks on macOS.
pub fn enable_broker_daemon(exe: PathBuf) {
    let _ = DAEMON_EXE.set(exe);
}

/// Runs the broker on an already-listening socket in this process until no client has
/// been connected for `idle`, then returns. The `__mach-broker` daemon entry point.
pub fn run_broker_daemon(listen_fd: c_int, idle: Duration) {
    use std::sync::atomic::Ordering::Acquire;
    spawn_broker_listener(listen_fd);
    let started = std::time::Instant::now();
    let mut idle_since: Option<std::time::Instant> = None;
    loop {
        std::thread::sleep(Duration::from_millis(250));
        let busy = ACTIVE_CLIENTS.load(Acquire) > 0;
        if busy {
            idle_since = None;
            continue;
        }
        let since = *idle_since.get_or_insert_with(std::time::Instant::now);
        let grace = if EVER_CONNECTED.load(Acquire) { idle } else { idle.max(Duration::from_secs(30)) };
        if since.elapsed() >= grace && started.elapsed() >= grace {
            return;
        }
    }
}

/// Starts `exe __mach-broker` with the listening socket as fd 3. Returns false if the
/// daemon could not be started (the caller then serves in-process).
fn spawn_broker_daemon(listen_fd: c_int) -> bool {
    let Some(exe) = DAEMON_EXE.get() else { return false };
    use std::os::unix::process::CommandExt;
    let mut cmd = std::process::Command::new(exe);
    cmd.arg("__mach-broker")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null());
    unsafe {
        cmd.pre_exec(move || {
            extern "C" {
                fn dup2(old: c_int, new: c_int) -> c_int;
                fn setsid() -> c_int;
            }
            if dup2(listen_fd, 3) < 0 {
                return Err(std::io::Error::last_os_error());
            }
            setsid();
            Ok(())
        });
    }
    match cmd.spawn() {
        Ok(child) => {
            // The daemon is reparented when this process exits; reap it if it exits first.
            std::thread::spawn(move || {
                let mut child = child;
                let _ = child.wait();
            });
            true
        }
        Err(_) => false,
    }
}

fn spawn_broker_listener(listen_fd: c_int) {
    raise_nofile_limit();
    let state = Arc::new(Mutex::new(BrokerState::new()));
    let _ = crate::gs_tls::spawn_named("mach-ipc-broker", move || {
        let my_uid = unsafe { getuid() };
        loop {
            let cfd = unsafe { accept4(listen_fd, std::ptr::null_mut(), std::ptr::null_mut(), SOCK_CLOEXEC) };
            if cfd < 0 {
                let err = std::io::Error::last_os_error().raw_os_error().unwrap_or(0);
                // Never kill the broker listener on transient interrupts or temporary FD pressure!
                if matches!(err, 4 | 11 | 12 | 23 | 24 | 103) {
                    if err != 4 {
                        std::thread::sleep(Duration::from_millis(10));
                    }
                    continue;
                }
                break;
            }
            // Enforce same-UID peer credentials.
            let mut cred = Ucred { pid: 0, uid: u32::MAX, gid: u32::MAX };
            let mut clen = std::mem::size_of::<Ucred>() as u32;
            let ok = unsafe {
                getsockopt(cfd, SOL_SOCKET, SO_PEERCRED, &mut cred as *mut Ucred as *mut c_void, &mut clen) == 0
                    && cred.uid == my_uid
            };
            if !ok {
                unsafe { close(cfd); }
                continue;
            }
            enlarge_sock(cfd);
            let st = Arc::clone(&state);
            let peer_pid = cred.pid.max(0) as u32;
            let peer_uid = cred.uid;
            let peer_gid = cred.gid;
            ACTIVE_CLIENTS.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
            EVER_CONNECTED.store(true, std::sync::atomic::Ordering::Release);
            let _ = crate::gs_tls::spawn_named("mach-ipc-conn", move || {
                let task_id = st.lock().unwrap().create_task(peer_pid, peer_uid, peer_gid);
                let mut sock = FrameSock::new(cfd);
                while let Some((req, in_fds)) = sock.recv_frame() {
                    let (resp, out_fds) = st.lock().unwrap().handle_rpc(task_id, &req, in_fds);
                    let sent = sock.send_frame(&resp, &out_fds);
                    for fd in out_fds {
                        if fd >= 0 {
                            unsafe { close(fd); }
                        }
                    }
                    if !sent {
                        break;
                    }
                }
                st.lock().unwrap().remove_task(task_id);
                ACTIVE_CLIENTS.fetch_sub(1, std::sync::atomic::Ordering::AcqRel);
            });
        }
        unsafe { close(listen_fd); }
    });
}

/// The folder where the programs of this person find each other.
pub fn meeting_place() -> PathBuf {
    default_runtime_dir()
}

pub(crate) fn default_runtime_dir() -> PathBuf {
    if let Ok(d) = std::env::var("OBUNTU_MAC_IPC_RUNTIME_DIR") {
        if !d.is_empty() {
            return PathBuf::from(d);
        }
    }
    if let Ok(xdg) = std::env::var("XDG_RUNTIME_DIR") {
        if !xdg.is_empty() {
            return PathBuf::from(xdg).join("obuntu-mac-aot-ipc");
        }
    }
    PathBuf::from(format!("/tmp/obuntu-mac-aot-ipc-{}", unsafe { getuid() }))
}

fn connect_or_start_at(dir: &Path) -> Option<c_int> {
    let _ = std::fs::create_dir_all(dir);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700));
    }
    let sock_path = dir.join("mach-broker.sock");
    let sock_str = sock_path.to_string_lossy().into_owned();

    // Fast path: broker already running.
    if let Some(fd) = connect_unix(&sock_str) {
        return Some(fd);
    }

    // Atomic flock leader election.
    let lock_path = dir.join("mach-broker.lock");
    let lock_c = CString::new(lock_path.to_string_lossy().as_bytes()).ok()?;
    let lock_fd = unsafe { open(lock_c.as_ptr(), O_RDWR_CREAT_CLOEXEC, 0o600u32) };
    if lock_fd >= 0 {
        unsafe { flock(lock_fd, LOCK_EX); }
    }

    // Retry connect after acquiring lock in case another process just became leader.
    if let Some(fd) = connect_unix(&sock_str) {
        if lock_fd >= 0 {
            unsafe { close(lock_fd); }
        }
        return Some(fd);
    }

    // We are the broker leader: bind and spawn background listener thread.
    let sock_c = CString::new(sock_str.as_bytes()).ok()?;
    unsafe { unlink(sock_c.as_ptr()); }
    let lfd = unsafe { socket(AF_UNIX, SOCK_STREAM | SOCK_CLOEXEC, 0) };
    if lfd < 0 {
        if lock_fd >= 0 {
            unsafe { close(lock_fd); }
        }
        return None;
    }
    let Some((addr, len)) = unix_addr(&sock_str) else {
        unsafe { close(lfd); }
        if lock_fd >= 0 {
            unsafe { close(lock_fd); }
        }
        return None;
    };
    if unsafe { bind(lfd, addr.as_ptr(), len) } < 0 || unsafe { listen(lfd, 128) } < 0 {
        unsafe { close(lfd); }
        if lock_fd >= 0 {
            unsafe { close(lock_fd); }
        }
        return None;
    }
    unsafe { chmod(sock_c.as_ptr(), 0o600); }
    if spawn_broker_daemon(lfd) {
        unsafe { close(lfd); }
    } else {
        spawn_broker_listener(lfd);
    }
    let client_fd = connect_unix(&sock_str);
    if lock_fd >= 0 {
        unsafe { close(lock_fd); }
    }
    client_fd
}

/// Reports the first Mach IPC broker failure of this process (later ones repeat the cause).
fn report_broker_failure(why: &str) {
    static REPORTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if !REPORTED.swap(true, std::sync::atomic::Ordering::Relaxed) {
        eprintln!("[obuntu-mac-aot] Mach IPC broker unavailable in pid {}: {why}", std::process::id());
    }
}

/// `OBUNTU_MAC_TRACE_BROKER`: which thread asked the broker for what, every five seconds.
fn tally(req: &[u8]) {
    static ON: std::sync::LazyLock<bool> = std::sync::LazyLock::new(|| std::env::var_os("OBUNTU_MAC_TRACE_BROKER").is_some());
    if !*ON {
        return;
    }
    static SEEN: Mutex<(Option<Instant>, BTreeMap<(String, u16), u32>)> = Mutex::new((None, BTreeMap::new()));
    let op = req.get(..2).map_or(0, |b| u16::from_le_bytes([b[0], b[1]]));
    let mut name = [0u8; 16];
    extern "C" {
        fn prctl(option: c_int, value: u64, a3: u64, a4: u64, a5: u64) -> c_int;
    }
    unsafe { prctl(16, name.as_mut_ptr() as u64, 0, 0, 0) };
    let name = String::from_utf8_lossy(&name).trim_end_matches('\0').to_owned();
    let mut seen = SEEN.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    *seen.1.entry((name, op)).or_default() += 1;
    if seen.0.get_or_insert_with(Instant::now).elapsed() > Duration::from_secs(5) {
        let mut all: Vec<_> = std::mem::take(&mut seen.1).into_iter().collect();
        all.sort_by_key(|e| std::cmp::Reverse(e.1));
        let text: Vec<_> = all.iter().take(8).map(|((n, op), c)| format!("{n}:{op}={c}")).collect();
        eprintln!("[broker {}] {}", std::process::id(), text.join(" "));
        seen.0 = None;
    }
}

// --- Client Handle ---

struct ClientConn {
    pid: u32,
    sock: FrameSock,
}

pub struct BrokerClient {
    dir: PathBuf,
    conn: Mutex<ClientConn>,
    evfds: Mutex<HashMap<u32, c_int>>,
}

impl BrokerClient {
    pub fn connect_default() -> Option<Self> {
        Self::connect_at(&default_runtime_dir())
    }

    pub fn connect_at(dir: &Path) -> Option<Self> {
        raise_nofile_limit();
        let Some(fd) = connect_or_start_at(dir) else {
            report_broker_failure(&format!(
                "cannot reach or start the broker at {} ({})",
                dir.join("mach-broker.sock").display(),
                std::io::Error::last_os_error()
            ));
            return None;
        };
        Some(Self {
            dir: dir.to_path_buf(),
            conn: Mutex::new(ClientConn {
                pid: std::process::id(),
                sock: FrameSock::new(fd),
            }),
            evfds: Mutex::new(HashMap::default()),
        })
    }

    fn rpc(&self, req: &[u8], fds: &[c_int]) -> Option<(Vec<u8>, Vec<c_int>)> {
        tally(req);
        // Waiting sleeps in the kernel until the connection is free.
        let mut c = self.conn.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let cur_pid = std::process::id();
        if c.pid != cur_pid {
            // Process was forked: never interleave RPCs on the parent's broker socket!
            // Reconnect cleanly as a fresh broker task and drop inherited eventfd cache.
            if let Some(new_fd) = connect_or_start_at(&self.dir) {
                c.sock = FrameSock::new(new_fd);
                c.pid = cur_pid;
                if let Ok(mut map) = self.evfds.lock() {
                    for (_, fd) in map.drain() {
                        if fd >= 0 {
                            unsafe { close(fd); }
                        }
                    }
                }
            } else {
                report_broker_failure(&format!("reconnect after fork failed ({})", std::io::Error::last_os_error()));
                return None;
            }
        }
        if !c.sock.send_frame(req, fds) {
            report_broker_failure(&format!("send failed ({})", std::io::Error::last_os_error()));
            return None;
        }
        let reply = c.sock.recv_frame();
        if reply.is_none() {
            report_broker_failure(&format!("no reply ({})", std::io::Error::last_os_error()));
        }
        reply
    }

    fn store_evfd(&self, name: u32, fd: c_int) {
        if fd < 0 {
            return;
        }
        let mut map = self.evfds.lock().unwrap();
        if let Some(old) = map.insert(name, fd) {
            if old >= 0 && old != fd {
                unsafe { close(old); }
            }
        }
    }

    pub fn port_evfd(&self, name: u32) -> Option<c_int> {
        self.evfds.lock().ok()?.get(&name).copied().filter(|&fd| fd >= 0)
    }

    /// Return a `CLOEXEC`-duplicated `eventfd` for `local_name` (caller owns and must `close()` it).
    pub fn port_eventfd(&self, local_name: u32) -> Option<c_int> {
        let raw = self.port_evfd(local_name)?;
        let dup = dup_cloexec(raw);
        (dup >= 0).then_some(dup)
    }

    pub fn port_allocate(&self) -> Result<u32, i32> {
        self.port_allocate_right(MACH_PORT_RIGHT_RECEIVE)
    }

    pub fn port_allocate_right(&self, right: u32) -> Result<u32, i32> {
        let mut req = Vec::with_capacity(6);
        req.extend_from_slice(&OP_ALLOC.to_le_bytes());
        req.extend_from_slice(&right.to_le_bytes());
        let (resp, fds) = self.rpc(&req, &[]).ok_or(KERN_FAILURE)?;
        let mut r = WireR::new(&resp);
        let rc = r.i32().unwrap_or(KERN_FAILURE);
        if rc != KERN_SUCCESS {
            for fd in fds {
                if fd >= 0 { unsafe { close(fd); } }
            }
            return Err(rc);
        }
        let name = r.u32().unwrap_or(0);
        if let Some(&fd) = fds.first() {
            self.store_evfd(name, fd);
        }
        Ok(name)
    }

    pub fn port_construct(&self, flags: u32, qlimit: u32) -> Result<u32, i32> {
        let mut req = Vec::with_capacity(10);
        req.extend_from_slice(&OP_CONSTRUCT.to_le_bytes());
        req.extend_from_slice(&flags.to_le_bytes());
        req.extend_from_slice(&qlimit.to_le_bytes());
        let (resp, fds) = self.rpc(&req, &[]).ok_or(KERN_FAILURE)?;
        let mut r = WireR::new(&resp);
        let rc = r.i32().unwrap_or(KERN_FAILURE);
        if rc != KERN_SUCCESS {
            for fd in fds {
                if fd >= 0 { unsafe { close(fd); } }
            }
            return Err(rc);
        }
        let name = r.u32().unwrap_or(0);
        if let Some(&fd) = fds.first() {
            self.store_evfd(name, fd);
        }
        Ok(name)
    }

    pub fn port_deallocate(&self, name: u32) -> i32 {
        // mach_port_deallocate never destroys a receive right, so do NOT close self.evfds[name]!
        let mut req = Vec::with_capacity(6);
        req.extend_from_slice(&OP_DEALLOC.to_le_bytes());
        req.extend_from_slice(&name.to_le_bytes());
        self.rpc(&req, &[])
            .and_then(|(resp, _)| WireR::new(&resp).i32())
            .unwrap_or(KERN_SUCCESS)
    }

    pub fn port_destruct(&self, name: u32, srdelta: i32) -> i32 {
        let mut req = Vec::with_capacity(10);
        req.extend_from_slice(&OP_DESTRUCT.to_le_bytes());
        req.extend_from_slice(&name.to_le_bytes());
        req.extend_from_slice(&srdelta.to_le_bytes());
        if let Some(old) = self.evfds.lock().unwrap().remove(&name) {
            if old >= 0 { unsafe { close(old); } }
        }
        self.rpc(&req, &[])
            .and_then(|(resp, _)| WireR::new(&resp).i32())
            .unwrap_or(KERN_SUCCESS)
    }

    pub fn port_destroy(&self, name: u32) -> i32 {
        let mut req = Vec::with_capacity(6);
        req.extend_from_slice(&OP_DESTROY.to_le_bytes());
        req.extend_from_slice(&name.to_le_bytes());
        if let Some(old) = self.evfds.lock().unwrap().remove(&name) {
            if old >= 0 { unsafe { close(old); } }
        }
        self.rpc(&req, &[])
            .and_then(|(resp, _)| WireR::new(&resp).i32())
            .unwrap_or(KERN_SUCCESS)
    }

    pub fn port_set_qlimit(&self, name: u32, qlimit: u32) -> i32 {
        let mut req = Vec::with_capacity(10);
        req.extend_from_slice(&OP_SET_QLIMIT.to_le_bytes());
        req.extend_from_slice(&name.to_le_bytes());
        req.extend_from_slice(&qlimit.to_le_bytes());
        self.rpc(&req, &[])
            .and_then(|(resp, _)| WireR::new(&resp).i32())
            .unwrap_or(KERN_SUCCESS)
    }

    pub fn port_mod_refs(&self, name: u32, right: u32, delta: i32) -> i32 {
        if (right == MACH_PORT_RIGHT_RECEIVE || right == MACH_PORT_RIGHT_PORT_SET) && delta < 0 {
            if let Some(old) = self.evfds.lock().unwrap().remove(&name) {
                if old >= 0 { unsafe { close(old); } }
            }
        }
        let mut req = Vec::with_capacity(14);
        req.extend_from_slice(&OP_MOD_REFS.to_le_bytes());
        req.extend_from_slice(&name.to_le_bytes());
        req.extend_from_slice(&right.to_le_bytes());
        req.extend_from_slice(&delta.to_le_bytes());
        self.rpc(&req, &[])
            .and_then(|(resp, _)| WireR::new(&resp).i32())
            .unwrap_or(KERN_SUCCESS)
    }

    /// `mach_port_request_notification`: returns the kern status and the previous notify name.
    pub fn port_request_notification(&self, name: u32, msgid: i32, sync: u32, notify: u32) -> (i32, u32) {
        let mut req = Vec::with_capacity(18);
        req.extend_from_slice(&OP_REQUEST_NOTIFICATION.to_le_bytes());
        req.extend_from_slice(&name.to_le_bytes());
        req.extend_from_slice(&msgid.to_le_bytes());
        req.extend_from_slice(&sync.to_le_bytes());
        req.extend_from_slice(&notify.to_le_bytes());
        self.rpc(&req, &[])
            .and_then(|(resp, _)| {
                let mut r = WireR::new(&resp);
                Some((r.i32()?, r.u32().unwrap_or(0)))
            })
            .unwrap_or((KERN_FAILURE, 0))
    }

    pub fn port_insert_member(&self, member: u32, pset: u32) -> i32 {
        let mut req = Vec::with_capacity(10);
        req.extend_from_slice(&OP_INSERT_MEMBER.to_le_bytes());
        req.extend_from_slice(&member.to_le_bytes());
        req.extend_from_slice(&pset.to_le_bytes());
        self.rpc(&req, &[])
            .and_then(|(resp, _)| WireR::new(&resp).i32())
            .unwrap_or(KERN_FAILURE)
    }

    pub fn port_extract_member(&self, member: u32, pset: u32) -> i32 {
        let mut req = Vec::with_capacity(10);
        req.extend_from_slice(&OP_EXTRACT_MEMBER.to_le_bytes());
        req.extend_from_slice(&member.to_le_bytes());
        req.extend_from_slice(&pset.to_le_bytes());
        self.rpc(&req, &[])
            .and_then(|(resp, _)| WireR::new(&resp).i32())
            .unwrap_or(KERN_FAILURE)
    }

    pub fn port_move_member(&self, member: u32, pset: u32) -> i32 {
        let mut req = Vec::with_capacity(10);
        req.extend_from_slice(&OP_MOVE_MEMBER.to_le_bytes());
        req.extend_from_slice(&member.to_le_bytes());
        req.extend_from_slice(&pset.to_le_bytes());
        self.rpc(&req, &[])
            .and_then(|(resp, _)| WireR::new(&resp).i32())
            .unwrap_or(KERN_FAILURE)
    }

    pub fn make_memory_entry(&self, memfd: c_int, size: u64, max_prot: i32) -> Result<u32, i32> {
        if memfd < 0 || size == 0 {
            return Err(KERN_INVALID_ARGUMENT);
        }
        let mut req = Vec::with_capacity(14);
        req.extend_from_slice(&OP_MAKE_MEMORY_ENTRY.to_le_bytes());
        req.extend_from_slice(&size.to_le_bytes());
        req.extend_from_slice(&max_prot.to_le_bytes());
        let (resp, fds) = self.rpc(&req, &[memfd]).ok_or(KERN_FAILURE)?;
        for fd in fds {
            if fd >= 0 { unsafe { close(fd); } }
        }
        let mut r = WireR::new(&resp);
        let rc = r.i32().unwrap_or(KERN_FAILURE);
        if rc != KERN_SUCCESS {
            return Err(rc);
        }
        Ok(r.u32().unwrap_or(0))
    }

    /// Retrieve `(size, max_prot, owned_memfd)` for a Mach memory-entry port.
    /// Caller owns `owned_memfd` and must `close()` it.
    pub fn get_memory_entry(&self, local_name: u32) -> Result<(u64, i32, c_int), i32> {
        let mut req = Vec::with_capacity(6);
        req.extend_from_slice(&OP_GET_MEMORY_ENTRY.to_le_bytes());
        req.extend_from_slice(&local_name.to_le_bytes());
        let (resp, fds) = self.rpc(&req, &[]).ok_or(KERN_FAILURE)?;
        let mut r = WireR::new(&resp);
        let rc = r.i32().unwrap_or(KERN_FAILURE);
        if rc != KERN_SUCCESS {
            for fd in fds {
                if fd >= 0 { unsafe { close(fd); } }
            }
            return Err(rc);
        }
        let size = r.u64().unwrap_or(0);
        let max_prot = r.i32().unwrap_or(0);
        let mut fd_iter = fds.into_iter();
        let memfd = fd_iter.next().unwrap_or(-1);
        for extra in fd_iter {
            if extra >= 0 { unsafe { close(extra); } }
        }
        if memfd < 0 {
            return Err(KERN_FAILURE);
        }
        Ok((size, max_prot, memfd))
    }

    /// Wrap a POSIX file descriptor into a transferable Mach fileport send right.
    pub fn make_fileport(&self, fd: c_int) -> Result<u32, i32> {
        if fd < 0 {
            return Err(KERN_INVALID_ARGUMENT);
        }
        // Validate & duplicate before SCM_RIGHTS so an invalid fd never faults the broker socket.
        let dup = dup_cloexec(fd);
        if dup < 0 {
            return Err(KERN_INVALID_ARGUMENT);
        }
        let res = self.rpc(&OP_MAKE_FILEPORT.to_le_bytes(), &[dup]);
        unsafe { close(dup); }
        let (resp, fds) = res.ok_or(KERN_FAILURE)?;
        for f in fds {
            if f >= 0 { unsafe { close(f); } }
        }
        let mut r = WireR::new(&resp);
        let rc = r.i32().unwrap_or(KERN_FAILURE);
        if rc != KERN_SUCCESS {
            return Err(rc);
        }
        Ok(r.u32().unwrap_or(0))
    }

    /// Extract a new `CLOEXEC` POSIX file descriptor from a Mach fileport.
    pub fn get_fileport(&self, local_name: u32) -> Result<c_int, i32> {
        let mut req = Vec::with_capacity(6);
        req.extend_from_slice(&OP_GET_FILEPORT.to_le_bytes());
        req.extend_from_slice(&local_name.to_le_bytes());
        let (resp, fds) = self.rpc(&req, &[]).ok_or(KERN_FAILURE)?;
        let mut r = WireR::new(&resp);
        let rc = r.i32().unwrap_or(KERN_FAILURE);
        if rc != KERN_SUCCESS {
            for f in fds {
                if f >= 0 { unsafe { close(f); } }
            }
            return Err(rc);
        }
        let mut fd_iter = fds.into_iter();
        let fd = fd_iter.next().unwrap_or(-1);
        for extra in fd_iter {
            if extra >= 0 { unsafe { close(extra); } }
        }
        if fd < 0 {
            return Err(KERN_FAILURE);
        }
        Ok(fd)
    }

    pub fn port_insert_right(&self, name: u32, poly: u32, poly_poly: u32) -> i32 {
        let mut req = Vec::with_capacity(14);
        req.extend_from_slice(&OP_INSERT_RIGHT.to_le_bytes());
        req.extend_from_slice(&name.to_le_bytes());
        req.extend_from_slice(&poly.to_le_bytes());
        req.extend_from_slice(&poly_poly.to_le_bytes());
        self.rpc(&req, &[])
            .and_then(|(resp, _)| WireR::new(&resp).i32())
            .unwrap_or(KERN_SUCCESS)
    }

    pub fn port_extract_right(&self, name: u32, msgt_name: u32) -> Result<(u32, u32), i32> {
        let mut req = Vec::with_capacity(10);
        req.extend_from_slice(&OP_EXTRACT_RIGHT.to_le_bytes());
        req.extend_from_slice(&name.to_le_bytes());
        req.extend_from_slice(&msgt_name.to_le_bytes());
        let (resp, _) = self.rpc(&req, &[]).ok_or(KERN_FAILURE)?;
        let mut r = WireR::new(&resp);
        let rc = r.i32().unwrap_or(KERN_FAILURE);
        if rc != KERN_SUCCESS {
            return Err(rc);
        }
        Ok((r.u32().unwrap_or(name), r.u32().unwrap_or(MACH_MSG_TYPE_MOVE_SEND)))
    }

    pub fn port_get_refs(&self, name: u32, right: u32) -> u32 {
        let mut req = Vec::with_capacity(10);
        req.extend_from_slice(&OP_GET_REFS.to_le_bytes());
        req.extend_from_slice(&name.to_le_bytes());
        req.extend_from_slice(&right.to_le_bytes());
        self.rpc(&req, &[])
            .and_then(|(resp, _)| {
                let mut r = WireR::new(&resp);
                let _ = r.i32()?;
                r.u32()
            })
            .unwrap_or(0)
    }

    pub fn port_type(&self, name: u32) -> u32 {
        let mut req = Vec::with_capacity(6);
        req.extend_from_slice(&OP_PORT_TYPE.to_le_bytes());
        req.extend_from_slice(&name.to_le_bytes());
        self.rpc(&req, &[])
            .and_then(|(resp, _)| {
                let mut r = WireR::new(&resp);
                let _ = r.i32()?;
                r.u32()
            })
            .unwrap_or(0)
    }

    pub fn port_peek(&self, name: u32) -> Option<(u32, i32)> {
        let mut req = Vec::with_capacity(6);
        req.extend_from_slice(&OP_PEEK.to_le_bytes());
        req.extend_from_slice(&name.to_le_bytes());
        let (resp, _) = self.rpc(&req, &[])?;
        let mut r = WireR::new(&resp);
        if r.i32()? != KERN_SUCCESS {
            return None;
        }
        Some((r.u32()?, r.i32()?))
    }

    pub fn bootstrap_register(&self, service: &str, local_port: u32) -> i32 {
        let sb = service.as_bytes();
        let mut req = Vec::with_capacity(10 + sb.len());
        req.extend_from_slice(&OP_REGISTER.to_le_bytes());
        req.extend_from_slice(&local_port.to_le_bytes());
        req.extend_from_slice(&(sb.len() as u32).to_le_bytes());
        req.extend_from_slice(sb);
        self.rpc(&req, &[])
            .and_then(|(resp, _)| WireR::new(&resp).i32())
            .unwrap_or(KERN_FAILURE)
    }

    pub fn bootstrap_check_in(&self, service: &str) -> Result<u32, i32> {
        let sb = service.as_bytes();
        let mut req = Vec::with_capacity(6 + sb.len());
        req.extend_from_slice(&OP_CHECK_IN.to_le_bytes());
        req.extend_from_slice(&(sb.len() as u32).to_le_bytes());
        req.extend_from_slice(sb);
        let (resp, fds) = self.rpc(&req, &[]).ok_or(KERN_FAILURE)?;
        let mut r = WireR::new(&resp);
        let rc = r.i32().unwrap_or(KERN_FAILURE);
        if rc != KERN_SUCCESS {
            for fd in fds {
                if fd >= 0 { unsafe { close(fd); } }
            }
            return Err(rc);
        }
        let name = r.u32().unwrap_or(0);
        if let Some(&fd) = fds.first() {
            self.store_evfd(name, fd);
        }
        Ok(name)
    }

    pub fn bootstrap_look_up(&self, service: &str) -> Result<u32, i32> {
        let sb = service.as_bytes();
        let mut req = Vec::with_capacity(6 + sb.len());
        req.extend_from_slice(&OP_LOOK_UP.to_le_bytes());
        req.extend_from_slice(&(sb.len() as u32).to_le_bytes());
        req.extend_from_slice(sb);
        let (resp, _) = self.rpc(&req, &[]).ok_or(KERN_FAILURE)?;
        let mut r = WireR::new(&resp);
        let rc = r.i32().unwrap_or(KERN_FAILURE);
        if rc != KERN_SUCCESS {
            return Err(rc);
        }
        Ok(r.u32().unwrap_or(0))
    }

    pub fn mach_msg(
        &self,
        msg: *mut u8,
        option: u32,
        send_size: u32,
        rcv_size: u32,
        rcv_name: u32,
        timeout: u32,
    ) -> i32 {
        if (option & MACH_SEND_MSG) != 0 {
            if msg.is_null() || send_size < 24 {
                return MACH_SEND_MSG_TOO_SMALL;
            }
            let bytes = unsafe { std::slice::from_raw_parts(msg as *const u8, send_size as usize) };
            let rc = self.send_msg(bytes, option);
            if rc != MACH_MSG_SUCCESS {
                return rc;
            }
        }
        if (option & MACH_RCV_MSG) != 0 {
            return self.recv_msg(msg, rcv_size, rcv_name, option, timeout);
        }
        MACH_MSG_SUCCESS
    }

    fn send_msg(&self, bytes: &[u8], option: u32) -> i32 {
        let descs = match parse_descriptors(bytes) {
            Ok(d) => d,
            Err(e) => return e,
        };
        let mut ool_meta: Vec<(usize, u32)> = Vec::new();
        let mut ool_fds: Vec<c_int> = Vec::new();
        let mut ool_deallocs: Vec<(u64, u32)> = Vec::new();
        let mut ool_ports: Vec<(usize, u8, Vec<u32>)> = Vec::new();
        let mut given_away: Vec<u32> = Vec::new();

        for d in descs {
            match d {
                RawDesc::Port { name, disp, .. } if disp == MACH_MSG_TYPE_MOVE_RECEIVE => given_away.push(name),
                RawDesc::Port { .. } => {}
                RawDesc::Ool { at, addr, size, dealloc } => {
                    match copy_to_memfd(addr, size) {
                        Ok(fd) => {
                            ool_meta.push((at, size));
                            ool_fds.push(fd);
                            if dealloc && addr >= 0x1000 && size > 0 {
                                ool_deallocs.push((addr, size));
                            }
                        }
                        Err(e) => {
                            for fd in ool_fds {
                                unsafe { close(fd); }
                            }
                            return e;
                        }
                    }
                }
                RawDesc::OolPorts { at, addr, count, disp, dealloc } => {
                    let mut names = Vec::with_capacity(count as usize);
                    if count > 0 && addr >= 0x1000 {
                        let s = unsafe { std::slice::from_raw_parts(addr as *const u32, count as usize) };
                        names.extend_from_slice(s);
                        if dealloc {
                            ool_deallocs.push((addr, count * 4));
                        }
                    }
                    ool_ports.push((at, disp, names));
                }
            }
        }

        let mut req = Vec::with_capacity(20 + bytes.len() + ool_meta.len() * 8);
        req.extend_from_slice(&OP_SEND.to_le_bytes());
        req.extend_from_slice(&option.to_le_bytes());
        req.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
        req.extend_from_slice(bytes);
        req.extend_from_slice(&(ool_meta.len() as u32).to_le_bytes());
        for (at, sz) in &ool_meta {
            req.extend_from_slice(&(*at as u32).to_le_bytes());
            req.extend_from_slice(&sz.to_le_bytes());
        }
        req.extend_from_slice(&(ool_ports.len() as u32).to_le_bytes());
        for (at, disp, names) in &ool_ports {
            req.extend_from_slice(&(*at as u32).to_le_bytes());
            req.push(*disp);
            req.extend_from_slice(&(names.len() as u32).to_le_bytes());
            for &nm in names {
                req.extend_from_slice(&nm.to_le_bytes());
            }
        }

        let fallback_rc = if (option & MACH_SEND_TIMEOUT) != 0 {
            MACH_SEND_TIMED_OUT
        } else {
            MACH_SEND_INVALID_DEST
        };
        // What comes for a port that is given away is told to its new owner.
        let signs: Vec<(u32, c_int)> = {
            let mut all = self.evfds.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            given_away.into_iter().filter_map(|n| Some((n, all.remove(&n)?))).collect()
        };
        let rc = self
            .rpc(&req, &ool_fds)
            .and_then(|(resp, _)| WireR::new(&resp).i32())
            .unwrap_or(fallback_rc);
        for fd in ool_fds {
            if fd >= 0 {
                unsafe { close(fd); }
            }
        }
        for (name, fd) in signs {
            if rc == MACH_MSG_SUCCESS {
                unsafe { close(fd); }
            } else {
                self.store_evfd(name, fd);
            }
        }
        if rc == MACH_MSG_SUCCESS {
            for (addr, sz) in ool_deallocs {
                unsafe { munmap(addr as *mut c_void, sz as usize); }
            }
        }
        rc
    }

    fn recv_msg(&self, msg: *mut u8, rcv_size: u32, rcv_name: u32, option: u32, timeout: u32) -> i32 {
        let has_timeout = (option & MACH_RCV_TIMEOUT) != 0;
        let rcv_large = u8::from((option & MACH_RCV_LARGE) != 0);
        let deadline = if has_timeout {
            Some(Instant::now() + Duration::from_millis(timeout as u64))
        } else {
            None
        };

        let mut req = Vec::with_capacity(11);
        req.extend_from_slice(&OP_RECV.to_le_bytes());
        req.extend_from_slice(&rcv_name.to_le_bytes());
        req.extend_from_slice(&rcv_size.to_le_bytes());
        req.push(rcv_large);

        loop {
            // The port's own sign tells whether something waits; only then the broker is asked for it.
            if let Some(fd) = self.port_evfd(rcv_name) {
                let left = deadline.map_or(-1, |d| {
                    let left = d.saturating_duration_since(Instant::now()).as_micros().div_ceil(1000);
                    left.min(i32::MAX as u128) as c_int
                });
                let mut one = PollFd { fd, events: POLLIN, revents: 0 };
                if unsafe { poll(&mut one, 1, left) } == 0 {
                    return MACH_RCV_TIMED_OUT;
                }
            }
            let Some((resp, in_fds)) = self.rpc(&req, &[]) else {
                // Broker socket closed/EOF (e.g., parent shutting down): treat timed receive as
                // timed out rather than MACH_RCV_INVALID_NAME so Chromium WaitableEvent doesn't CHECK-abort.
                return if has_timeout { MACH_RCV_TIMED_OUT } else { MACH_RCV_INVALID_NAME };
            };
            let mut r = WireR::new(&resp);
            let rc = r.i32().unwrap_or(MACH_RCV_INVALID_NAME);
            if rc == MACH_RCV_EMPTY {
                for fd in in_fds {
                    if fd >= 0 { unsafe { close(fd); } }
                }
                if deadline.is_some_and(|d| Instant::now() >= d) {
                    return MACH_RCV_TIMED_OUT;
                }
                if self.port_evfd(rcv_name).is_none() {
                    std::thread::sleep(Duration::from_millis(1));
                }
                continue;
            }
            if rc == MACH_RCV_TOO_LARGE {
                for fd in in_fds {
                    if fd >= 0 { unsafe { close(fd); } }
                }
                if let Some(plen) = r.u32().map(|v| v as usize) {
                    if let Some(prefix) = r.bytes(plen) {
                        if !msg.is_null() && !prefix.is_empty() {
                            let n = prefix.len().min(rcv_size as usize);
                            unsafe { std::ptr::copy_nonoverlapping(prefix.as_ptr(), msg, n); }
                        }
                    }
                }
                return MACH_RCV_TOO_LARGE;
            }
            if rc != MACH_MSG_SUCCESS {
                for fd in in_fds {
                    if fd >= 0 { unsafe { close(fd); } }
                }
                return rc;
            }

            let mlen = r.u32().unwrap_or(0) as usize;
            let mut mbytes = r.bytes(mlen).unwrap_or(&[]).to_vec();
            let mut fd_iter = in_fds.into_iter();

            let num_recv_ports = r.u32().unwrap_or(0) as usize;
            for _ in 0..num_recv_ports {
                let local_name = r.u32().unwrap_or(0);
                if let Some(evfd) = fd_iter.next() {
                    self.store_evfd(local_name, evfd);
                }
            }

            let num_ools = r.u32().unwrap_or(0) as usize;
            for _ in 0..num_ools {
                let at = r.u32().unwrap_or(0) as usize;
                let sz = r.u32().unwrap_or(0);
                let memfd = fd_iter.next().unwrap_or(-1);
                let mapped_addr = if sz > 0 && memfd >= 0 {
                    let p = unsafe { mmap(std::ptr::null_mut(), sz as usize, 3, 0x02, memfd, 0) };
                    if p as isize == -1 { 0u64 } else { p as u64 }
                } else {
                    0u64
                };
                if memfd >= 0 {
                    unsafe { close(memfd); }
                }
                wr_u64(&mut mbytes, at, mapped_addr);
                wr_u32(&mut mbytes, at + 12, sz);
            }

            for leftover_fd in fd_iter {
                if leftover_fd >= 0 {
                    unsafe { close(leftover_fd); }
                }
            }

            let num_ool_ports = r.u32().unwrap_or(0) as usize;
            for _ in 0..num_ool_ports {
                let at = r.u32().unwrap_or(0) as usize;
                let cnt = r.u32().unwrap_or(0) as usize;
                let mut names = Vec::with_capacity(cnt);
                for _ in 0..cnt {
                    names.push(r.u32().unwrap_or(0));
                }
                let mapped_addr = if !names.is_empty() {
                    let byte_len = ((names.len() * 4) + 4095) & !4095;
                    let p = unsafe { mmap(std::ptr::null_mut(), byte_len, 3, 0x22, -1, 0) };
                    if p as isize == -1 {
                        0u64
                    } else {
                        unsafe {
                            std::ptr::copy_nonoverlapping(names.as_ptr(), p as *mut u32, names.len());
                        }
                        p as u64
                    }
                } else {
                    0u64
                };
                wr_u64(&mut mbytes, at, mapped_addr);
                wr_u32(&mut mbytes, at + 12, names.len() as u32);
            }

            let sender_pid = r.u32().unwrap_or(0);
            let sender_uid = r.u32().unwrap_or(0);
            let sender_gid = r.u32().unwrap_or(0);

            if !msg.is_null() && !mbytes.is_empty() {
                let copy_len = mbytes.len().min(rcv_size as usize);
                unsafe { std::ptr::copy_nonoverlapping(mbytes.as_ptr(), msg, copy_len); }

                // Write XNU mach_msg trailer (`MACH_RCV_TRAILER_ELEMENTS`) at 4-byte aligned end.
                let trailer_off = (mbytes.len() + 3) & !3;
                let elems = (option >> 24) & 0xf;
                let trailer_size: usize = match elems {
                    0 => 8,  // MACH_RCV_TRAILER_NULL (base trailer)
                    1 => 12, // MACH_RCV_TRAILER_SEQNO
                    2 => 20, // MACH_RCV_TRAILER_SENDER
                    _ => 52, // MACH_RCV_TRAILER_AUDIT (3+)
                };
                if trailer_off + trailer_size <= rcv_size as usize {
                    let mut tr = [0u8; 52];
                    wr_u32(&mut tr, 0, 0); // msgh_trailer_type = MACH_MSG_TRAILER_FORMAT_0
                    wr_u32(&mut tr, 4, trailer_size as u32);
                    if trailer_size >= 12 {
                        wr_u32(&mut tr, 8, 0); // msgh_seqno
                    }
                    if trailer_size >= 20 {
                        wr_u32(&mut tr, 12, sender_uid);
                        wr_u32(&mut tr, 16, sender_gid);
                    }
                    if trailer_size >= 52 {
                        let audit: [u32; 8] = [
                            sender_uid, // auid
                            sender_uid, // euid
                            sender_gid, // egid
                            sender_uid, // ruid
                            sender_gid, // rgid
                            sender_pid, // pid (audit_token_to_pid)
                            100001,     // asid
                            sender_pid, // pidversion
                        ];
                        for (i, &w) in audit.iter().enumerate() {
                            wr_u32(&mut tr, 20 + i * 4, w);
                        }
                    }
                    unsafe {
                        std::ptr::copy_nonoverlapping(tr.as_ptr(), msg.add(trailer_off), trailer_size);
                    }
                }
            }
            return MACH_MSG_SUCCESS;
        }
    }

    /// Peek whether `rcv_name` (receive port or port set) has a queued message without
    /// consuming it. Returns the ready local port name (`rcv_name` or member name), or `0`
    /// if empty (clearing stale eventfd state on the broker).
    pub fn peek_ready_port(&self, rcv_name: u32) -> u32 {
        if let Some(fd) = self.port_evfd(rcv_name) {
            let mut one = PollFd { fd, events: POLLIN, revents: 0 };
            if unsafe { poll(&mut one, 1, 0) } == 0 {
                return 0;
            }
        }
        let mut req = Vec::with_capacity(6);
        req.extend_from_slice(&OP_PEEK_READY.to_le_bytes());
        req.extend_from_slice(&rcv_name.to_le_bytes());
        let Some((resp, in_fds)) = self.rpc(&req, &[]) else {
            return 0;
        };
        for fd in in_fds {
            if fd >= 0 {
                unsafe { close(fd); }
            }
        }
        let mut r = WireR::new(&resp);
        r.u32().unwrap_or(0)
    }
}

impl Drop for BrokerClient {
    fn drop(&mut self) {
        if let Ok(mut map) = self.evfds.lock() {
            for (_, fd) in map.drain() {
                if fd >= 0 {
                    unsafe { close(fd); }
                }
            }
        }
    }
}

#[cfg(test)]
mod notification_tests {
    use super::*;

    fn request(st: &mut BrokerState, task: u32, name: u32, msgid: i32, notify: u32) -> i32 {
        let mut req = Vec::new();
        req.extend_from_slice(&OP_REQUEST_NOTIFICATION.to_le_bytes());
        for v in [name, msgid as u32, 0, notify] {
            req.extend_from_slice(&v.to_le_bytes());
        }
        let (resp, _) = st.handle_rpc(task, &req, Vec::new());
        WireR::new(&resp).i32().unwrap()
    }

    fn front_id(st: &BrokerState, port: u64) -> Option<(i32, u32)> {
        let m = st.ports.get(&port)?.queue.front()?;
        Some((rd_u32(&m.bytes, 20)? as i32, rd_u32(&m.bytes, 32)?))
    }

    #[test]
    fn task_exit_sends_no_senders_and_dead_name_notifications() {
        let mut st = BrokerState::new();
        let (a, b) = (st.create_task(1, 0, 0), st.create_task(2, 0, 0));

        // A receives on P; B holds the only send right (a Mojo channel's peer).
        let (p, _) = st.create_port();
        let a_p = st.tasks.get_mut(&a).unwrap().grant(p, RightKind::Recv);
        st.tasks.get_mut(&b).unwrap().grant(p, RightKind::Send);
        st.ports.get_mut(&p).unwrap().mscount = 1;
        assert_eq!(request(&mut st, a, a_p, MACH_NOTIFY_NO_SENDERS, a_p), KERN_SUCCESS);
        assert!(front_id(&st, p).is_none(), "B still holds a send right");

        // B receives on Q; A holds a send right and watches for its death.
        let (q, _) = st.create_port();
        st.tasks.get_mut(&b).unwrap().grant(q, RightKind::Recv);
        let a_q = st.tasks.get_mut(&a).unwrap().grant(q, RightKind::Send);
        let (n, _) = st.create_port();
        let a_n = st.tasks.get_mut(&a).unwrap().grant(n, RightKind::Recv);
        assert_eq!(request(&mut st, a, a_q, MACH_NOTIFY_DEAD_NAME, a_n), KERN_SUCCESS);

        // Requests on names A does not hold, or kinds we cannot deliver, are refused.
        assert_eq!(request(&mut st, a, 0x7777, MACH_NOTIFY_NO_SENDERS, a_p), KERN_INVALID_NAME);
        assert_eq!(request(&mut st, a, a_q, MACH_NOTIFY_NO_SENDERS, a_n), KERN_INVALID_RIGHT);
        assert_eq!(request(&mut st, a, a_p, 0o105, a_n), KERN_INVALID_VALUE);

        st.remove_task(b);
        assert_eq!(front_id(&st, p), Some((MACH_NOTIFY_NO_SENDERS, 1)));
        assert_eq!(front_id(&st, n), Some((MACH_NOTIFY_DEAD_NAME, a_q)));
        assert!(st.ports.get(&q).is_none_or(|port| port.dead), "Q lost its receiver");

        // Sending to the dead name fails like on XNU.
        let mut msg = vec![0u8; 24];
        wr_u32(&mut msg, 0, MACH_MSG_TYPE_COPY_SEND);
        wr_u32(&mut msg, 4, 24);
        wr_u32(&mut msg, 8, a_q);
        let mut req = Vec::new();
        req.extend_from_slice(&OP_SEND.to_le_bytes());
        req.extend_from_slice(&0u32.to_le_bytes());
        req.extend_from_slice(&(msg.len() as u32).to_le_bytes());
        req.extend_from_slice(&msg);
        req.extend_from_slice(&0u32.to_le_bytes());
        req.extend_from_slice(&0u32.to_le_bytes());
        let (resp, _) = st.handle_rpc(a, &req, Vec::new());
        assert_eq!(WireR::new(&resp).i32().unwrap(), MACH_SEND_INVALID_DEST);
    }

    #[test]
    fn a_right_that_is_moved_by_sending_is_used_up() {
        let mut st = BrokerState::new();
        let (waiter, holder) = (st.create_task(20, 0, 0), st.create_task(21, 0, 0));
        let (port, _) = st.create_port();
        st.tasks.get_mut(&waiter).unwrap().grant(port, RightKind::Recv);
        let once = st.tasks.get_mut(&holder).unwrap().grant(port, RightKind::SendOnce);
        let mut msg = vec![0u8; 24];
        wr_u32(&mut msg, 0, MACH_MSG_TYPE_MOVE_SEND_ONCE);
        wr_u32(&mut msg, 4, 24);
        wr_u32(&mut msg, 8, once);
        let mut req = Vec::new();
        req.extend_from_slice(&OP_SEND.to_le_bytes());
        req.extend_from_slice(&0u32.to_le_bytes());
        req.extend_from_slice(&24u32.to_le_bytes());
        req.extend_from_slice(&msg);
        req.extend_from_slice(&[0; 8]);
        let send = |st: &mut BrokerState| WireR::new(&st.handle_rpc(holder, &req, Vec::new()).0).i32().unwrap();
        assert_eq!(send(&mut st), MACH_MSG_SUCCESS);
        assert!(st.tasks[&holder].names.is_empty() && st.tasks[&holder].names.of_port.is_empty());
        assert_eq!(send(&mut st), MACH_SEND_INVALID_DEST, "it can answer only once");
        st.remove_task(holder);
        assert_eq!(st.ports[&port].queue.len(), 1, "a used right is not told of as dropped");
    }

    #[test]
    fn dropped_or_exited_send_once_right_delivers_notify_send_once() {
        let mut st = BrokerState::new();
        let (waiter, holder) = (st.create_task(10, 0, 0), st.create_task(11, 0, 0));
        let (reply, _) = st.create_port();
        st.tasks.get_mut(&waiter).unwrap().grant(reply, RightKind::Recv);

        // 1. Holder deallocates an unused send-once right -> MACH_NOTIFY_SEND_ONCE (71).
        let so1 = st.tasks.get_mut(&holder).unwrap().grant(reply, RightKind::SendOnce);
        let mut req = Vec::new();
        req.extend_from_slice(&OP_DEALLOC.to_le_bytes());
        req.extend_from_slice(&so1.to_le_bytes());
        let (resp, _) = st.handle_rpc(holder, &req, Vec::new());
        assert_eq!(WireR::new(&resp).i32().unwrap(), KERN_SUCCESS);
        let m1 = st.ports.get_mut(&reply).unwrap().queue.pop_front().expect("send-once notification");
        assert_eq!(m1.bytes.len(), 24);
        assert_eq!(rd_u32(&m1.bytes, 20), Some(MACH_NOTIFY_SEND_ONCE as u32));

        // 2. Holder exits while still holding a send-once right -> MACH_NOTIFY_SEND_ONCE (71).
        let _so2 = st.tasks.get_mut(&holder).unwrap().grant(reply, RightKind::SendOnce);
        st.remove_task(holder);
        let m2 = st.ports.get_mut(&reply).unwrap().queue.pop_front().expect("send-once notification on exit");
        assert_eq!(m2.bytes.len(), 24);
        assert_eq!(rd_u32(&m2.bytes, 20), Some(MACH_NOTIFY_SEND_ONCE as u32));
    }
}
