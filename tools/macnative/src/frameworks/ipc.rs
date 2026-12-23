//! Cross-process Mach IPC.
//!
//! `obuntu-mac bootstrapd` is a per-user broker. It owns port rights and message
//! queues. Every receive right is paired with a unix socket the holder can poll
//! (dispatch sources, CFMachPort). Out-of-line memory crosses as a memfd, and
//! every file descriptor moves with `SCM_RIGHTS`. The socket directory is
//! `$XDG_RUNTIME_DIR/obuntu-mac`, mode 0700, and the listener is mode 0600.
//! A connecting process whose uid is not ours is rejected.

use std::collections::{HashMap, VecDeque};
use std::ffi::CString;
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{LazyLock, Mutex, RwLock};
use std::time::{Duration, Instant};

const AF_UNIX: i32 = 1;
const SOCK_STREAM: i32 = 1;
const SOCK_CLOEXEC: i32 = 0x80000;
const SOL_SOCKET: i32 = 1;
const SO_PEERCRED: i32 = 17;
const SO_SNDBUF: i32 = 7;
const SO_RCVBUF: i32 = 8;
const SCM_RIGHTS: i32 = 1;
const MSG_NOSIGNAL: i32 = 0x4000;
const MSG_CMSG_CLOEXEC: i32 = 0x4000_0000;
const O_RDONLY: i32 = 0;
const O_RDWR: i32 = 2;
const O_CREAT: i32 = 0x40;
const O_CLOEXEC: i32 = 0x80000;
const O_DIRECTORY: i32 = 0x10000;
const O_NOFOLLOW: i32 = 0x20000;
const LOCK_EX: i32 = 2;
const LOCK_NB: i32 = 4;
const F_GETFD: i32 = 1;
const F_SETFD: i32 = 2;
const F_DUPFD_CLOEXEC: i32 = 1030;
const FD_CLOEXEC: i32 = 1;
const POLLIN: i16 = 0x1;
const POLLHUP: i16 = 0x10;
const POLLERR: i16 = 0x8;
const PROT_RW: i32 = 1 | 2;
const MAP_PRIVATE: i32 = 0x02;
const SEEK_SET: i32 = 0;

pub const KERN_SUCCESS: i32 = 0;
pub const KERN_INVALID_ARGUMENT: i32 = 4;
pub const KERN_FAILURE: i32 = 5;
pub const KERN_NO_SPACE: i32 = 3;
pub const KERN_INVALID_NAME: i32 = 15;
pub const KERN_INVALID_TASK: i32 = 16;
pub const KERN_INVALID_RIGHT: i32 = 17;
pub const KERN_INVALID_VALUE: i32 = 18;
pub const KERN_UREFS_OVERFLOW: i32 = 19;
pub const KERN_RIGHT_EXISTS: i32 = 21;
pub const KERN_NAME_EXISTS: i32 = 13;
pub const KERN_ALREADY_IN_SET: i32 = 11;
pub const KERN_NOT_IN_SET: i32 = 12;

pub const MACH_PORT_NULL: u32 = 0;
pub const MACH_PORT_DEAD: u32 = u32::MAX;
pub const MACH_PORT_RIGHT_SEND: i32 = 0;
pub const MACH_PORT_RIGHT_RECEIVE: i32 = 1;
pub const MACH_PORT_RIGHT_SEND_ONCE: i32 = 2;
pub const MACH_PORT_RIGHT_PORT_SET: i32 = 3;
pub const MACH_PORT_RIGHT_DEAD_NAME: i32 = 4;

pub const MACH_MSG_TYPE_MOVE_RECEIVE: u32 = 16;
pub const MACH_MSG_TYPE_MOVE_SEND: u32 = 17;
pub const MACH_MSG_TYPE_MOVE_SEND_ONCE: u32 = 18;
pub const MACH_MSG_TYPE_COPY_SEND: u32 = 19;
pub const MACH_MSG_TYPE_MAKE_SEND: u32 = 20;
pub const MACH_MSG_TYPE_MAKE_SEND_ONCE: u32 = 21;

pub const MACH_MSGH_BITS_COMPLEX: u32 = 0x8000_0000;
pub const MACH_SEND_MSG: i32 = 0x1;
pub const MACH_RCV_MSG: i32 = 0x2;
pub const MACH_RCV_LARGE: i32 = 0x4;
pub const MACH_SEND_TIMEOUT: i32 = 0x10;
pub const MACH_RCV_TIMEOUT: i32 = 0x100;

pub const MACH_MSG_SUCCESS: i32 = 0;
pub const MACH_SEND_INVALID_DATA: i32 = 0x1000_0002;
pub const MACH_SEND_INVALID_DEST: i32 = 0x1000_0003;
pub const MACH_SEND_TIMED_OUT: i32 = 0x1000_0004;
pub const MACH_SEND_MSG_TOO_SMALL: i32 = 0x1000_0008;
pub const MACH_SEND_INVALID_RIGHT: i32 = 0x1000_000a;
pub const MACH_SEND_INVALID_MEMORY: i32 = 0x1000_000c;
pub const MACH_SEND_TOO_LARGE: i32 = 0x1000_000e;
pub const MACH_SEND_INVALID_HEADER: i32 = 0x1000_0010;
pub const MACH_RCV_INVALID_NAME: i32 = 0x1000_4002;
pub const MACH_RCV_TIMED_OUT: i32 = 0x1000_4003;
pub const MACH_RCV_TOO_LARGE: i32 = 0x1000_4004;
pub const MACH_RCV_PORT_DIED: i32 = 0x1000_4006;

pub const BOOTSTRAP_NOT_PRIVILEGED: i32 = 1100;
pub const BOOTSTRAP_NAME_IN_USE: i32 = 1101;
pub const BOOTSTRAP_UNKNOWN_SERVICE: i32 = 1102;
pub const BOOTSTRAP_SERVICE_ACTIVE: i32 = 1103;
pub const BOOTSTRAP_NO_MEMORY: i32 = 1105;

pub const MACH_NOTIFY_NO_SENDERS: i32 = 70;
pub const MACH_NOTIFY_SEND_ONCE: i32 = 71;
pub const MACH_NOTIFY_DEAD_NAME: i32 = 72;

pub const TASK_BOOTSTRAP_PORT: i32 = 4;
const NAME_BASE: u32 = 0x4000_0000;

pub fn is_ipc_name(name: u32) -> bool {
    name >= NAME_BASE && name != MACH_PORT_DEAD
}
const MAX_INLINE: usize = 8 << 20;
const MAX_OOL: u32 = 16 << 20;
const QUEUE_LIMIT: usize = 1024;
/// What a queue set to the largest limit really holds. Such an app wants no limit in
/// practice, and one that finds the queue full keeps resending until there is room.
const QUEUE_LIMIT_ROOMY: usize = 16 << 10;

const OP_HELLO: u16 = 1;
const OP_ALLOC: u16 = 2;
const OP_INSERT: u16 = 3;
const OP_DEALLOC: u16 = 4;
const OP_MOD_REFS: u16 = 5;
const OP_GET_REFS: u16 = 6;
const OP_EXTRACT: u16 = 7;
const OP_INSERT_MEMBER: u16 = 8;
const OP_EXTRACT_MEMBER: u16 = 9;
const OP_NOTIFY: u16 = 10;
const OP_SEND: u16 = 11;
const OP_RECV: u16 = 12;
const OP_CHECK_IN: u16 = 13;
const OP_LOOK_UP: u16 = 14;
const OP_REGISTER: u16 = 15;
const OP_CREATE_SVC: u16 = 16;
const OP_GET_SPECIAL: u16 = 17;
const OP_SET_SPECIAL: u16 = 18;
const OP_ATTACH_FD: u16 = 19;
const OP_TAKE_FD: u16 = 20;
const OP_PEEK: u16 = 21;
const OP_ADOPT: u16 = 22;
const OP_MAKE_MEM_PORT: u16 = 23;
const OP_GET_MEM_PORT: u16 = 24;
const OP_READY_MEMBER: u16 = 25;
const OP_SET_QLIMIT: u16 = 26;
const OP_GET_TASK_PID: u16 = 27;
/// `OP_SEND` without a reply. See `may_post`.
const OP_POST: u16 = 28;
/// What a process needs to know to queue its own messages: see `Local`.
const OP_OWN_QUEUE: u16 = 29;
/// Every this many messages to a port, one waits for the broker's answer.
const POST_CHECK: u32 = 16;
/// Largest message that is posted; bigger ones wait, so they cannot pile up.
const POST_MAX: usize = 16 << 10;
/// Frame header: payload length, number of descriptors passed with it.
const FRAME_HEAD: usize = 8;

extern "C" {
    fn socket(dom: i32, ty: i32, proto: i32) -> i32;
    fn socketpair(dom: i32, ty: i32, proto: i32, sv: *mut i32) -> i32;
    fn bind(fd: i32, addr: *const u8, len: u32) -> i32;
    fn listen(fd: i32, n: i32) -> i32;
    fn accept4(fd: i32, addr: *mut u8, len: *mut u32, flags: i32) -> i32;
    fn connect(fd: i32, addr: *const u8, len: u32) -> i32;
    fn close(fd: i32) -> i32;
    fn unlink(p: *const i8) -> i32;
    fn mkdir(p: *const i8, mode: u32) -> i32;
    fn chmod(p: *const i8, mode: u32) -> i32;
    fn flock(fd: i32, op: i32) -> i32;
    fn fcntl(fd: i32, cmd: i32, ...) -> i32;
    fn read(fd: i32, buf: *mut u8, n: usize) -> isize;
    fn write(fd: i32, buf: *const u8, n: usize) -> isize;
    fn lseek(fd: i32, off: i64, whence: i32) -> i64;
    fn dup(fd: i32) -> i32;
    fn getuid() -> u32;
    fn getpid() -> i32;
    fn setsid() -> i32;
    fn getsockopt(fd: i32, level: i32, opt: i32, val: *mut u8, len: *mut u32) -> i32;
    fn setsockopt(fd: i32, level: i32, opt: i32, val: *const u8, len: u32) -> i32;
    fn sendmsg(fd: i32, msg: *const u8, flags: i32) -> isize;
    fn recvmsg(fd: i32, msg: *mut u8, flags: i32) -> isize;
    fn poll(fds: *mut PollFd, n: u64, timeout: i32) -> i32;
    fn mmap(addr: *mut u8, len: usize, prot: i32, flags: i32, fd: i32, off: i64) -> *mut u8;
    fn munmap(addr: *mut u8, len: usize) -> i32;
    fn memfd_create(name: *const i8, flags: u32) -> i32;
    fn eventfd(initval: u32, flags: i32) -> i32;
    fn fstat(fd: i32, st: *mut StatBuf) -> i32;
}

#[repr(C)]
struct PollFd {
    fd: i32,
    events: i16,
    revents: i16,
}

#[repr(C)]
struct StatBuf {
    dev: u64,
    ino: u64,
    nlink: u64,
    mode: u32,
    uid: u32,
    gid: u32,
    _pad: u32,
    rdev: u64,
    size: i64,
    _rest: [u8; 144],
}

#[repr(C)]
struct Ucred {
    pid: i32,
    uid: u32,
    gid: u32,
}

fn trace(msg: &str) {
    if std::env::var_os("OBUNTU_MAC_IPC").is_some() {
        eprintln!("obuntu-mac ipc: {msg}");
    }
}

fn c_open(path: *const i8, flags: i32, mode: u32) -> i32 {
    let r: i64;
    unsafe {
        std::arch::asm!(
            "syscall",
            in("rax") 2i64,
            in("rdi") path,
            in("rsi") flags,
            in("rdx") mode,
            lateout("rax") r,
            lateout("rcx") _,
            lateout("r11") _,
        );
    }
    if r < 0 { -1 } else { r as i32 }
}

fn set_cloexec(fd: i32, on: bool) {
    let cur = unsafe { fcntl(fd, F_GETFD) };
    if cur < 0 {
        return;
    }
    let fl = if on { cur | FD_CLOEXEC } else { cur & !FD_CLOEXEC };
    unsafe { fcntl(fd, F_SETFD, fl) };
}

fn enlarge(fd: i32) {
    let n: i32 = 8 << 20;
    unsafe {
        setsockopt(fd, SOL_SOCKET, SO_SNDBUF, &n as *const i32 as *const u8, 4);
        setsockopt(fd, SOL_SOCKET, SO_RCVBUF, &n as *const i32 as *const u8, 4);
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

fn connect_unix(path: &str) -> Option<i32> {
    let (addr, len) = unix_addr(path)?;
    let fd = unsafe { socket(AF_UNIX, SOCK_STREAM | SOCK_CLOEXEC, 0) };
    if fd < 0 {
        return None;
    }
    enlarge(fd);
    if unsafe { connect(fd, addr.as_ptr(), len) } < 0 {
        unsafe { close(fd) };
        return None;
    }
    Some(fd)
}

fn socketpair_nb() -> Option<(i32, i32)> {
    let mut sv = [0i32; 2];
    if unsafe { socketpair(AF_UNIX, SOCK_STREAM | SOCK_CLOEXEC, 0, sv.as_mut_ptr()) } < 0 {
        return None;
    }
    for fd in sv {
        let fl = unsafe { fcntl(fd, 3) }; // F_GETFL
        if fl >= 0 {
            unsafe { fcntl(fd, 4, fl | 0x800) }; // O_NONBLOCK
        }
    }
    Some((sv[0], sv[1]))
}

/// Allocate a shared non-blocking `eventfd` pair `(client_fd, broker_fd)` for Mach port
/// readiness notifications. Unlike an `AF_UNIX` stream socketpair (which allocates a
/// 768-byte kernel `sk_buff` per 1-byte poke and hits `EAGAIN` at `net.core.wmem_default`
/// ~278 pokes, stranding queued Mojo messages when `ChannelMac` drains one message per
/// `kevent64` wakeup), `eventfd` uses a single kernel `u64` counter that never drops
/// wakeups and lets `bootstrapd` atomically assert/de-assert `EPOLLIN` with queue state.
fn notify_pair() -> Option<(i32, i32)> {
    let w = unsafe { eventfd(0, 0x80800) }; // EFD_CLOEXEC | EFD_NONBLOCK
    if w < 0 {
        return None;
    }
    let r = unsafe { fcntl(w, F_DUPFD_CLOEXEC, 0) };
    if r < 0 {
        unsafe { close(w) };
        return None;
    }
    Some((r, w))
}

fn poke(fd: i32) {
    if fd < 0 {
        return;
    }
    let one: u64 = 1;
    unsafe { write(fd, &one as *const u64 as *const u8, 8) };
}

fn clear_notify(fd: i32) {
    if fd < 0 {
        return;
    }
    let mut val: u64 = 0;
    unsafe { read(fd, &mut val as *mut u64 as *mut u8, 8) };
}

fn write_full(fd: i32, mut buf: &[u8]) -> bool {
    while !buf.is_empty() {
        let n = unsafe { write(fd, buf.as_ptr(), buf.len()) };
        if n < 0 {
            return false;
        }
        if n == 0 {
            return false;
        }
        buf = &buf[n as usize..];
    }
    true
}

fn copy_memfd(addr: u64, size: u32) -> Result<i32, i32> {
    if size > MAX_OOL {
        return Err(MACH_SEND_TOO_LARGE);
    }
    let name = CString::new("obuntu-mac-ool").unwrap_or_else(|_| CString::new("ool").unwrap());
    let fd = unsafe { memfd_create(name.as_ptr(), 1) };
    if fd < 0 {
        return Err(MACH_SEND_NO_BUFFER());
    }
    if size > 0 {
        if addr == 0 {
            unsafe { close(fd) };
            return Err(MACH_SEND_INVALID_MEMORY);
        }
        let bytes = unsafe { std::slice::from_raw_parts(addr as *const u8, size as usize) };
        if !write_full(fd, bytes) {
            unsafe { close(fd) };
            return Err(MACH_SEND_INVALID_MEMORY);
        }
        unsafe { lseek(fd, 0, SEEK_SET) };
    }
    Ok(fd)
}

fn MACH_SEND_NO_BUFFER() -> i32 {
    0x1000_000d
}

struct Sock {
    fd: i32,
    leftover: Vec<u8>,
    pending_fds: Vec<i32>,
    /// Receive buffer, kept for the life of the connection.
    scratch: Vec<u8>,
}

impl Sock {
    fn new(fd: i32) -> Self {
        Self { fd, leftover: Vec::new(), pending_fds: Vec::new(), scratch: vec![0u8; 64 * 1024] }
    }

    fn send_frame(&mut self, payload: &[u8], fds: &[i32]) -> bool {
        let nfds = fds.iter().filter(|f| **f >= 0).count() as u32;
        let mut frame = Vec::with_capacity(FRAME_HEAD + payload.len());
        frame.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        frame.extend_from_slice(&nfds.to_le_bytes());
        frame.extend_from_slice(payload);
        send_all(self.fd, &frame, fds)
    }

    /// A frame that has already arrived. Several can come in one read, and each takes
    /// only the descriptors that were sent with it.
    fn next_frame(&mut self) -> Option<(Vec<u8>, Vec<i32>)> {
        let (payload, nfds) = split_frame(&self.leftover)?;
        self.leftover.drain(..FRAME_HEAD + payload.len());
        let nfds = nfds.min(self.pending_fds.len());
        Some((payload, self.pending_fds.drain(..nfds).collect()))
    }

    fn recv_frame(&mut self) -> Option<(Vec<u8>, Vec<i32>)> {
        loop {
            if let Some(frame) = self.next_frame() {
                return Some(frame);
            }
            let (n, fds) = recv_some(self.fd, &mut self.scratch)?;
            if n == 0 && fds.is_empty() {
                return None;
            }
            self.pending_fds.extend(fds);
            self.leftover.extend_from_slice(&self.scratch[..n]);
        }
    }
}

fn split_frame(buf: &[u8]) -> Option<(Vec<u8>, usize)> {
    if buf.len() < FRAME_HEAD {
        return None;
    }
    let n = u32::from_le_bytes(buf[0..4].try_into().ok()?) as usize;
    if n > MAX_INLINE + 64 * 1024 {
        return None;
    }
    if buf.len() < FRAME_HEAD + n {
        return None;
    }
    let nfds = u32::from_le_bytes(buf[4..8].try_into().ok()?) as usize;
    Some((buf[FRAME_HEAD..FRAME_HEAD + n].to_vec(), nfds))
}

fn send_all(fd: i32, buf: &[u8], fds: &[i32]) -> bool {
    let real: Vec<i32> = fds.iter().copied().filter(|f| *f >= 0).collect();
    let mut sent_fds = false;
    let mut off = 0;
    while off < buf.len() {
        let pass_fds = if !sent_fds { real.as_slice() } else { &[] };
        match send_once(fd, &buf[off..], pass_fds) {
            Some(0) => return false,
            Some(n) => {
                sent_fds = true;
                off += n;
            }
            None => return false,
        }
    }
    true
}

fn send_once(fd: i32, buf: &[u8], fds: &[i32]) -> Option<usize> {
    let iov_base = buf.as_ptr() as u64;
    let iov_len = buf.len() as u64;
    let mut iov = [iov_base, iov_len];
    let mut control = vec![0u8; cmsg_space(fds.len() * 4)];
    let controllen = if fds.is_empty() {
        0u64
    } else {
        write_rights(&mut control, fds);
        cmsg_space(fds.len() * 4) as u64
    };
    // msghdr: name, namelen+pad, iov, iovlen, control, controllen, flags+pad
    let mut hdr = [0u8; 56];
    hdr[16..24].copy_from_slice(&(iov.as_mut_ptr() as u64).to_le_bytes());
    hdr[24..32].copy_from_slice(&1u64.to_le_bytes());
    if controllen > 0 {
        hdr[32..40].copy_from_slice(&(control.as_ptr() as u64).to_le_bytes());
        hdr[40..48].copy_from_slice(&controllen.to_le_bytes());
    }
    loop {
        let n = unsafe { sendmsg(fd, hdr.as_ptr(), MSG_NOSIGNAL) };
        if n < 0 {
            if std::io::Error::last_os_error().raw_os_error() == Some(4) {
                continue; // EINTR
            }
            return None;
        }
        return Some(n as usize);
    }
}

fn recv_some(fd: i32, buf: &mut [u8]) -> Option<(usize, Vec<i32>)> {
    let mut control = vec![0u8; cmsg_space(64 * 4)];
    let iov_base = buf.as_mut_ptr() as u64;
    let iov_len = buf.len() as u64;
    let mut iov = [iov_base, iov_len];
    let mut hdr = [0u8; 56];
    hdr[16..24].copy_from_slice(&(iov.as_mut_ptr() as u64).to_le_bytes());
    hdr[24..32].copy_from_slice(&1u64.to_le_bytes());
    hdr[32..40].copy_from_slice(&(control.as_mut_ptr() as u64).to_le_bytes());
    hdr[40..48].copy_from_slice(&(control.len() as u64).to_le_bytes());
    let n = loop {
        let r = unsafe { recvmsg(fd, hdr.as_mut_ptr(), MSG_CMSG_CLOEXEC | MSG_NOSIGNAL) };
        if r < 0 {
            if std::io::Error::last_os_error().raw_os_error() == Some(4) {
                continue; // EINTR
            }
            return None;
        }
        break r;
    };
    if n == 0 {
        return Some((0, Vec::new()));
    }
    let clen = u64::from_le_bytes(hdr[40..48].try_into().unwrap()) as usize;
    let flags = u32::from_le_bytes(hdr[48..52].try_into().unwrap());
    if flags & 0x8 != 0 {
        // MSG_CTRUNC: the kernel dropped passed descriptors (usually the open-file
        // limit is reached); the port rights in this message are lost.
        eprintln!("obuntu-mac ipc: incoming port rights were dropped (MSG_CTRUNC; open-file limit reached?)");
    }
    let fds = if clen > 0 { read_rights(&control[..clen.min(control.len())]) } else { Vec::new() };
    Some((n as usize, fds))
}

fn cmsg_align(n: usize) -> usize {
    (n + 7) & !7
}
fn cmsg_space(datalen: usize) -> usize {
    cmsg_align(16) + cmsg_align(datalen)
}
fn write_rights(buf: &mut [u8], fds: &[i32]) {
    let datalen = fds.len() * 4;
    let clen = cmsg_align(16) + datalen;
    buf[..8].copy_from_slice(&(clen as u64).to_le_bytes());
    buf[8..12].copy_from_slice(&SOL_SOCKET.to_le_bytes());
    buf[12..16].copy_from_slice(&SCM_RIGHTS.to_le_bytes());
    for (i, fd) in fds.iter().enumerate() {
        buf[16 + i * 4..20 + i * 4].copy_from_slice(&fd.to_le_bytes());
    }
}
fn read_rights(buf: &[u8]) -> Vec<i32> {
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
            let end = off + clen;
            while p + 4 <= end && p + 4 <= buf.len() {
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

fn rd_u32(b: &[u8], i: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(i..i + 4)?.try_into().ok()?))
}
fn rd_u64(b: &[u8], i: usize) -> Option<u64> {
    Some(u64::from_le_bytes(b.get(i..i + 8)?.try_into().ok()?))
}
fn put_u32(b: &mut Vec<u8>, v: u32) {
    b.extend_from_slice(&v.to_le_bytes());
}
fn put_u64(b: &mut Vec<u8>, v: u64) {
    b.extend_from_slice(&v.to_le_bytes());
}
fn put_i32(b: &mut Vec<u8>, v: i32) {
    b.extend_from_slice(&v.to_le_bytes());
}

struct R<'a> {
    b: &'a [u8],
    i: usize,
}
impl<'a> R<'a> {
    fn new(b: &'a [u8]) -> Self {
        Self { b, i: 0 }
    }
    fn u32(&mut self) -> Option<u32> {
        let v = rd_u32(self.b, self.i)?;
        self.i += 4;
        Some(v)
    }
    fn u64(&mut self) -> Option<u64> {
        let v = rd_u64(self.b, self.i)?;
        self.i += 8;
        Some(v)
    }
    fn i32(&mut self) -> Option<i32> {
        Some(self.u32()? as i32)
    }
    fn bytes(&mut self) -> Option<&'a [u8]> {
        let n = self.u32()? as usize;
        if self.i + n > self.b.len() || n > MAX_INLINE {
            return None;
        }
        let s = &self.b[self.i..self.i + n];
        self.i += n;
        Some(s)
    }
    fn str(&mut self) -> Option<String> {
        let s = self.bytes()?;
        Some(String::from_utf8_lossy(s).into_owned())
    }
}

enum RawDesc {
    Port { at: usize, name: u32, disp: u32 },
    Ool { at: usize, addr: u64, size: u32, dealloc: bool },
}

fn header_bits(msg: &[u8]) -> Option<u32> {
    rd_u32(msg, 0)
}

fn descriptors(msg: &[u8]) -> Result<Vec<RawDesc>, i32> {
    let bits = header_bits(msg).ok_or(MACH_SEND_MSG_TOO_SMALL)?;
    if bits & MACH_MSGH_BITS_COMPLEX == 0 {
        return Ok(Vec::new());
    }
    let count = rd_u32(msg, 24).ok_or(MACH_SEND_MSG_TOO_SMALL)? as usize;
    if count > 1024 {
        return Err(MACH_SEND_INVALID_HEADER);
    }
    let mut off = 28;
    let mut out = Vec::with_capacity(count);
    for _ in 0..count {
        if off + 12 > msg.len() {
            return Err(MACH_SEND_INVALID_HEADER);
        }
        let kind = msg[off + 11];
        match kind {
            0 => {
                let name = rd_u32(msg, off).unwrap_or(0);
                let disp = msg[off + 10] as u32;
                out.push(RawDesc::Port { at: off, name, disp });
                off += 12;
            }
            1 | 2 | 3 => {
                if off + 16 > msg.len() {
                    return Err(MACH_SEND_INVALID_HEADER);
                }
                let addr = rd_u64(msg, off).unwrap_or(0);
                let flags = rd_u32(msg, off + 8).unwrap_or(0);
                let size = rd_u32(msg, off + 12).unwrap_or(0);
                out.push(RawDesc::Ool { at: off, addr, size, dealloc: flags & 0xff != 0 });
                off += 16;
            }
            _ => return Err(MACH_SEND_INVALID_HEADER),
        }
    }
    Ok(out)
}

#[derive(Clone, Copy, Debug)]
enum HoldKind {
    Send,
    Once,
    Recv,
}
#[derive(Clone, Copy, Debug)]
struct Hold {
    port: u64,
    kind: HoldKind,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Owner {
    None,
    Broker,
    Task(u32, u32),
    Flight,
}

struct Port {
    dead: bool,
    send_total: u32,
    once_total: u32,
    broker_send: u32,
    mscount: u32,
    owner: Owner,
    notify_w: i32,
    queue: VecDeque<QMsg>,
    no_senders: Option<(u64, u32)>,
    set_task: u32,
    set_name: u32,
    file_fd: i32,
    mem_size: u64,
    mem_prot: i32,
    qlimit: usize,
    task_pid: u32,
}

struct QMsg {
    bytes: Vec<u8>,
    local: Option<Hold>,
    ports: Vec<(usize, Hold)>,
    ools: Vec<(usize, u32, i32)>,
    sender_pid: u32,
}

struct NameRight {
    port: u64,
    recv_urefs: u32,
    send_urefs: u32,
    once: bool,
    dead_urefs: u32,
    is_set: bool,
    members: Vec<u64>,
    notify_w: i32,
    dead_notify: Option<u64>,
}

/// A task's port names, with an index of the names each port has. Browsers hold
/// thousands of names, and every right that moves needs the name for its port.
#[derive(Default)]
struct Names {
    map: HashMap<u32, NameRight>,
    by_port: HashMap<u64, Vec<u32>>,
}

impl Names {
    fn get(&self, name: &u32) -> Option<&NameRight> {
        self.map.get(name)
    }
    /// `port` must not be changed through this; use `set_port`.
    fn get_mut(&mut self, name: &u32) -> Option<&mut NameRight> {
        self.map.get_mut(name)
    }
    fn keys(&self) -> impl Iterator<Item = &u32> {
        self.map.keys()
    }
    fn insert(&mut self, name: u32, right: NameRight) {
        let port = right.port;
        if let Some(old) = self.map.insert(name, right) {
            self.unindex(name, old.port);
        }
        self.index(name, port);
    }
    fn remove(&mut self, name: &u32) -> Option<NameRight> {
        let right = self.map.remove(name)?;
        self.unindex(*name, right.port);
        Some(right)
    }
    fn set_port(&mut self, name: u32, port: u64) {
        let Some(right) = self.map.get_mut(&name) else { return };
        let old = std::mem::replace(&mut right.port, port);
        if old != port {
            self.unindex(name, old);
            self.index(name, port);
        }
    }
    fn of_port(&self, port: u64) -> impl Iterator<Item = (u32, &NameRight)> {
        self.by_port.get(&port).into_iter().flatten().filter_map(|n| self.map.get(n).map(|r| (*n, r)))
    }
    /// Port 0 is "no port" (port sets, plain dead names) and is not indexed.
    fn index(&mut self, name: u32, port: u64) {
        if port != 0 {
            self.by_port.entry(port).or_default().push(name);
        }
    }
    fn unindex(&mut self, name: u32, port: u64) {
        if let Some(v) = self.by_port.get_mut(&port) {
            v.retain(|n| *n != name);
            if v.is_empty() {
                self.by_port.remove(&port);
            }
        }
    }
}

struct TaskRec {
    names: Names,
    next: u32,
    pid: u32,
}

#[derive(Clone)]
struct Service {
    port: u64,
    checked_in: bool,
    broker_holds_recv: bool,
}

struct State {
    ports: HashMap<u64, Port>,
    tasks: HashMap<u32, TaskRec>,
    services: HashMap<String, Service>,
    special: HashMap<(u32, i32), u64>,
    next_port: u64,
    next_task: u32,
    bootstrap: u64,
}

impl State {
    fn new() -> Self {
        let mut st = Self {
            ports: HashMap::new(),
            tasks: HashMap::new(),
            services: HashMap::new(),
            special: HashMap::new(),
            next_port: 1,
            next_task: 1,
            bootstrap: 0,
        };
        let bp = st.make_port(Owner::Broker);
        st.bootstrap = bp;
        if let Some(p) = st.ports.get_mut(&bp) {
            p.broker_send = 1;
            p.send_total = 1;
        }
        st
    }

    fn make_port(&mut self, owner: Owner) -> u64 {
        let id = self.next_port;
        self.next_port += 1;
        self.ports.insert(
            id,
            Port {
                dead: false,
                send_total: 0,
                once_total: 0,
                broker_send: 0,
                mscount: 0,
                owner,
                notify_w: -1,
                queue: VecDeque::new(),
                no_senders: None,
                set_task: 0,
                set_name: 0,
                file_fd: -1,
                mem_size: 0,
                mem_prot: 0,
                qlimit: QUEUE_LIMIT_ROOMY,
                task_pid: 0,
            },
        );
        id
    }

    fn alloc_task(&mut self) -> u32 {
        let id = self.next_task;
        self.next_task += 1;
        self.tasks.insert(id, TaskRec { names: Names::default(), next: NAME_BASE, pid: 0 });
        id
    }
}

fn fresh_name(st: &mut State, task: u32) -> Option<u32> {
    let t = st.tasks.get_mut(&task)?;
    let n = t.next;
    t.next = t.next.saturating_add(1);
    Some(n)
}

fn name_mut(st: &mut State, task: u32, name: u32) -> Option<&mut NameRight> {
    st.tasks.get_mut(&task)?.names.get_mut(&name)
}

fn insert_name(st: &mut State, task: u32, name: u32, right: NameRight) {
    if let Some(t) = st.tasks.get_mut(&task) {
        t.names.insert(name, right);
    }
}

fn set_name_port(st: &mut State, task: u32, name: u32, port: u64) {
    if let Some(t) = st.tasks.get_mut(&task) {
        t.names.set_port(name, port);
    }
}

fn empty_right(port: u64) -> NameRight {
    NameRight {
        port,
        recv_urefs: 0,
        send_urefs: 0,
        once: false,
        dead_urefs: 0,
        is_set: false,
        members: Vec::new(),
        notify_w: -1,
        dead_notify: None,
    }
}

fn drop_name_if_empty(st: &mut State, task: u32, name: u32) {
    let empty = name_mut(st, task, name).map(|n| {
        n.recv_urefs == 0 && n.send_urefs == 0 && !n.once && n.dead_urefs == 0 && !n.is_set
    }).unwrap_or(false);
    if empty {
        if let Some(t) = st.tasks.get_mut(&task) {
            if let Some(n) = t.names.remove(&name) {
                if n.notify_w >= 0 {
                    unsafe { close(n.notify_w) };
                }
            }
        }
    }
}

fn give_recv(st: &mut State, task: u32, port: u64) -> Result<(u32, i32), i32> {
    let owner = st.ports.get(&port).map(|p| p.owner).ok_or(KERN_FAILURE)?;
    let dead = st.ports.get(&port).map(|p| p.dead).unwrap_or(true);
    if dead {
        return Err(MACH_RCV_PORT_DIED);
    }
    match owner {
        Owner::None | Owner::Broker | Owner::Flight => {}
        Owner::Task(_, _) => return Err(KERN_RIGHT_EXISTS),
    }
    let (r, w) = notify_pair().ok_or(KERN_NO_SPACE)?;
    let name = fresh_name(st, task).ok_or(KERN_NO_SPACE)?;
    if let Some(p) = st.ports.get_mut(&port) {
        if p.notify_w >= 0 {
            unsafe { close(p.notify_w) };
        }
        p.notify_w = w;
        p.owner = Owner::Task(task, name);
    }
    let mut right = empty_right(port);
    right.recv_urefs = 1;
    insert_name(st, task, name, right);
    sync_port_notify(st, port);
    Ok((name, r))
}

fn set_write_fd(st: &State, task: u32, name: u32) -> i32 {
    if task == 0 || name == 0 {
        return -1;
    }
    st.tasks.get(&task).and_then(|t| t.names.get(&name)).map(|n| n.notify_w).unwrap_or(-1)
}

fn sync_set_notify(st: &State, task: u32, set_name: u32) {
    if task == 0 || set_name == 0 {
        return;
    }
    let Some(n) = st.tasks.get(&task).and_then(|t| t.names.get(&set_name)) else {
        return;
    };
    if !n.is_set || n.notify_w < 0 {
        return;
    }
    let any_ready = n.members.iter().any(|m| {
        st.ports.get(m).map(|p| !p.dead && !p.queue.is_empty()).unwrap_or(false)
    });
    if any_ready {
        poke(n.notify_w);
    } else {
        clear_notify(n.notify_w);
    }
}

fn sync_port_notify(st: &State, port: u64) {
    let Some(p) = st.ports.get(&port) else { return };
    if p.notify_w >= 0 {
        if !p.queue.is_empty() || p.dead {
            poke(p.notify_w);
        } else {
            clear_notify(p.notify_w);
        }
    }
    sync_set_notify(st, p.set_task, p.set_name);
}

fn give_send(st: &mut State, task: u32, port: u64, bump_make: bool) -> Result<u32, i32> {
    {
        let p = st.ports.get_mut(&port).ok_or(KERN_FAILURE)?;
        if p.dead {
            return Err(MACH_SEND_INVALID_DEST);
        }
        if bump_make {
            p.mscount = p.mscount.saturating_add(1);
        }
        p.send_total = p.send_total.saturating_add(1);
    }
    if bump_make {
        disarm_stale(st, port);
    }
    if let Some(existing) = find_send_name(st, task, port) {
        if let Some(n) = name_mut(st, task, existing) {
            n.send_urefs = n.send_urefs.saturating_add(1);
        }
        return Ok(existing);
    }
    let name = fresh_name(st, task).ok_or(KERN_NO_SPACE)?;
    let mut right = empty_right(port);
    right.send_urefs = 1;
    insert_name(st, task, name, right);
    Ok(name)
}

fn find_send_name(st: &State, task: u32, port: u64) -> Option<u32> {
    let t = st.tasks.get(&task)?;
    t.names.of_port(port).find(|(_, r)| r.send_urefs > 0 && !r.once && r.dead_urefs == 0).map(|(name, _)| name)
}

fn disarm_stale(st: &mut State, port: u64) {
    let drop_np = {
        let Some(p) = st.ports.get(&port) else { return };
        match p.no_senders {
            Some((np, sync)) if sync != 0 && sync != p.mscount => Some(np),
            _ => None,
        }
    };
    if let Some(np) = drop_np {
        if let Some(p) = st.ports.get_mut(&port) {
            p.no_senders = None;
        }
        if let Some(p) = st.ports.get_mut(&np) {
            p.once_total = p.once_total.saturating_sub(1);
        }
        maybe_no_senders(st, np);
    }
}

fn maybe_no_senders(st: &mut State, port: u64) {
    let (fire, reap_broker_fd) = {
        let Some(p) = st.ports.get(&port) else { return };
        if p.dead || p.send_total != 0 || p.once_total != 0 {
            return;
        }
        let reap = matches!(p.owner, Owner::Broker) && p.file_fd >= 0 && p.broker_send == 0;
        (p.no_senders, reap)
    };
    if reap_broker_fd {
        kill_port(st, port);
        st.ports.remove(&port);
        return;
    }
    let Some((np, sync)) = fire else { return };
    let msc = st.ports.get(&port).map(|p| p.mscount).unwrap_or(0);
    if let Some(p) = st.ports.get_mut(&port) {
        p.no_senders = None;
    }
    if sync != 0 && sync != msc {
        if let Some(p) = st.ports.get_mut(&np) {
            p.once_total = p.once_total.saturating_sub(1);
        }
        maybe_no_senders(st, np);
        return;
    }
    send_simple_notify(st, np, MACH_NOTIFY_NO_SENDERS, 0);
}

/// Uses up one send-once right to `notify_port`. A send-once right always produces one
/// message: when its holder drops it or exits without replying, that is
/// `MACH_NOTIFY_SEND_ONCE`, and whoever waits for the reply stops waiting.
fn send_simple_notify(st: &mut State, notify_port: u64, id: i32, extra: u32) {
    if let Some(p) = st.ports.get_mut(&notify_port) {
        if p.dead {
            return;
        }
        p.once_total = p.once_total.saturating_sub(1);
    }
    let mut bytes = vec![0u8; 36];
    bytes[4..8].copy_from_slice(&36u32.to_le_bytes());
    bytes[20..24].copy_from_slice(&id.to_le_bytes());
    bytes[24] = 0;
    bytes[28] = 1; // NDR int little-endian marker at the usual offset
    bytes[32..36].copy_from_slice(&extra.to_le_bytes());
    let msg = QMsg { bytes, local: None, ports: Vec::new(), ools: Vec::new(), sender_pid: 0 };
    if enqueue(st, notify_port, msg).is_err() {
        // already consumed the once count
    }
    maybe_no_senders(st, notify_port);
}

fn enqueue(st: &mut State, port: u64, msg: QMsg) -> Result<(), i32> {
    let info = st.ports.get(&port).map(|p| (p.dead, p.queue.len(), p.qlimit, p.notify_w, p.set_task, p.set_name));
    let Some((dead, len, qlim, w, set_t, set_n)) = info else {
        destroy_msg(st, msg);
        return Err(MACH_SEND_INVALID_DEST);
    };
    if dead || len >= qlim {
        let err = if dead { MACH_SEND_INVALID_DEST } else { MACH_SEND_TIMED_OUT };
        destroy_msg(st, msg);
        return Err(err);
    }
    let set_w = set_write_fd(st, set_t, set_n);
    st.ports.get_mut(&port).unwrap().queue.push_back(msg);
    poke(w);
    poke(set_w);
    Ok(())
}

fn destroy_msg(st: &mut State, msg: QMsg) {
    for fd in msg.ools.iter().map(|o| o.2) {
        if fd >= 0 {
            unsafe { close(fd) };
        }
    }
    if let Some(h) = msg.local {
        release_hold(st, h);
    }
    for (_, h) in msg.ports {
        release_hold(st, h);
    }
}

fn release_hold(st: &mut State, h: Hold) {
    match h.kind {
        HoldKind::Send => {
            if let Some(p) = st.ports.get_mut(&h.port) {
                p.send_total = p.send_total.saturating_sub(1);
            }
            maybe_no_senders(st, h.port);
        }
        HoldKind::Once => send_simple_notify(st, h.port, MACH_NOTIFY_SEND_ONCE, 0),
        HoldKind::Recv => kill_port(st, h.port),
    }
}

fn kill_port(st: &mut State, id: u64) {
    let (queue, no_senders, notify_w, file_fd, set_task, set_name) = {
        let Some(p) = st.ports.get_mut(&id) else { return };
        if p.dead {
            return;
        }
        p.dead = true;
        p.send_total = 0;
        p.once_total = 0;
        p.broker_send = 0;
        let w = p.notify_w;
        p.notify_w = -1;
        p.owner = Owner::None;
        let st_t = p.set_task;
        let st_n = p.set_name;
        p.set_task = 0;
        p.set_name = 0;
        let ff = p.file_fd;
        p.file_fd = -1;
        (std::mem::take(&mut p.queue), p.no_senders.take(), w, ff, st_t, st_n)
    };
    if notify_w >= 0 {
        // Wake any thread currently blocked in `poll_one` on this receive right so it
        // observes `MACH_RCV_PORT_DIED` on the next `OP_RECV`.
        poke(notify_w);
        unsafe { close(notify_w) };
    }
    if set_task != 0 && set_name != 0 {
        if let Some(n) = name_mut(st, set_task, set_name) {
            n.members.retain(|m| *m != id);
        }
        sync_set_notify(st, set_task, set_name);
    }
    if file_fd >= 0 {
        unsafe { close(file_fd) };
    }
    let mut dead_notes = Vec::new();
    let holders = names_of(st, id);
    for (task, name) in holders {
        let note = {
            let Some(n) = name_mut(st, task, name) else { continue };
            if n.port != id {
                continue;
            }
            n.recv_urefs = 0;
            if n.send_urefs > 0 || n.once {
                n.dead_urefs = n.dead_urefs.saturating_add(n.send_urefs + u32::from(n.once));
                n.send_urefs = 0;
                n.once = false;
                n.dead_notify.take()
            } else {
                None
            }
        };
        if let Some(np) = note {
            dead_notes.push((np, name));
        }
        drop_name_if_empty(st, task, name);
    }
    for m in queue {
        destroy_msg(st, m);
    }
    if let Some((np, _)) = no_senders {
        if np != id {
            if let Some(p) = st.ports.get_mut(&np) {
                p.once_total = p.once_total.saturating_sub(1);
            }
            maybe_no_senders(st, np);
        }
    }
    for (np, dead_name) in dead_notes {
        send_simple_notify(st, np, MACH_NOTIFY_DEAD_NAME, dead_name);
    }
}

fn names_of(st: &State, port: u64) -> Vec<(u32, u32)> {
    let mut v = Vec::new();
    for (tid, t) in &st.tasks {
        v.extend(t.names.of_port(port).map(|(name, _)| (*tid, name)));
    }
    v
}

fn destroy_name(st: &mut State, task: u32, name: u32) {
    let Some(n) = st.tasks.get_mut(&task).and_then(|t| t.names.remove(&name)) else { return };
    if n.notify_w >= 0 {
        unsafe { close(n.notify_w) };
    }
    if n.is_set {
        for m in &n.members {
            if let Some(p) = st.ports.get_mut(m) {
                if p.set_task == task && p.set_name == name {
                    p.set_task = 0;
                    p.set_name = 0;
                }
            }
        }
    }
    let port = n.port;
    if n.recv_urefs > 0 || name == super::mach::TASK_SELF {
        kill_port(st, port);
    }
    if n.send_urefs > 0 {
        let sub = n.send_urefs;
        if let Some(p) = st.ports.get_mut(&port) {
            p.send_total = p.send_total.saturating_sub(sub);
            if p.broker_send > 0 && task == 0 {
                p.broker_send = p.broker_send.saturating_sub(sub);
            }
        }
        maybe_no_senders(st, port);
    }
    if n.once {
        send_simple_notify(st, port, MACH_NOTIFY_SEND_ONCE, 0);
    }
    if let Some(np) = n.dead_notify {
        if let Some(p) = st.ports.get_mut(&np) {
            p.once_total = p.once_total.saturating_sub(1);
        }
        maybe_no_senders(st, np);
    }
}

fn drop_task(st: &mut State, task: u32) {
    let names: Vec<u32> = st.tasks.get(&task).map(|t| t.names.keys().copied().collect()).unwrap_or_default();
    for n in names {
        destroy_name(st, task, n);
    }
    st.tasks.remove(&task);
    st.special.retain(|&(t, _), _| t != task);
}

fn take_deliver(st: &mut State, task: u32, name: u32, disp: u32) -> Result<Option<Hold>, i32> {
    if name == 0 || disp == 0 {
        return Ok(None);
    }
    match disp {
        MACH_MSG_TYPE_COPY_SEND => {
            let port = {
                let n = name_mut(st, task, name).ok_or(MACH_SEND_INVALID_DEST)?;
                if n.dead_urefs > 0 || n.send_urefs == 0 {
                    return Err(MACH_SEND_INVALID_DEST);
                }
                n.port
            };
            if st.ports.get(&port).map(|p| p.dead).unwrap_or(true) {
                return Err(MACH_SEND_INVALID_DEST);
            }
            if let Some(p) = st.ports.get_mut(&port) {
                p.send_total = p.send_total.saturating_add(1);
            }
            Ok(Some(Hold { port, kind: HoldKind::Send }))
        }
        MACH_MSG_TYPE_MOVE_SEND => {
            if name == super::mach::TASK_SELF {
                let port = {
                    let n = name_mut(st, task, name).ok_or(MACH_SEND_INVALID_DEST)?;
                    n.port
                };
                if st.ports.get(&port).map(|p| p.dead).unwrap_or(true) {
                    return Err(MACH_SEND_INVALID_DEST);
                }
                if let Some(p) = st.ports.get_mut(&port) {
                    p.send_total = p.send_total.saturating_add(1);
                }
                return Ok(Some(Hold { port, kind: HoldKind::Send }));
            }
            let port = {
                let n = name_mut(st, task, name).ok_or(MACH_SEND_INVALID_DEST)?;
                if n.send_urefs == 0 {
                    return Err(MACH_SEND_INVALID_RIGHT);
                }
                n.send_urefs -= 1;
                n.port
            };
            drop_name_if_empty(st, task, name);
            if st.ports.get(&port).map(|p| p.dead).unwrap_or(true) {
                return Err(MACH_SEND_INVALID_DEST);
            }
            Ok(Some(Hold { port, kind: HoldKind::Send }))
        }
        MACH_MSG_TYPE_MAKE_SEND => {
            let port = {
                let n = name_mut(st, task, name).ok_or(MACH_SEND_INVALID_RIGHT)?;
                if n.recv_urefs == 0 {
                    return Err(MACH_SEND_INVALID_RIGHT);
                }
                n.port
            };
            if let Some(p) = st.ports.get_mut(&port) {
                if p.dead {
                    return Err(MACH_SEND_INVALID_DEST);
                }
                p.mscount = p.mscount.saturating_add(1);
                p.send_total = p.send_total.saturating_add(1);
            }
            disarm_stale(st, port);
            Ok(Some(Hold { port, kind: HoldKind::Send }))
        }
        MACH_MSG_TYPE_MOVE_SEND_ONCE => {
            let port = {
                let n = name_mut(st, task, name).ok_or(MACH_SEND_INVALID_RIGHT)?;
                if !n.once {
                    return Err(MACH_SEND_INVALID_RIGHT);
                }
                n.once = false;
                n.port
            };
            drop_name_if_empty(st, task, name);
            Ok(Some(Hold { port, kind: HoldKind::Once }))
        }
        MACH_MSG_TYPE_MAKE_SEND_ONCE => {
            let port = {
                let n = name_mut(st, task, name).ok_or(MACH_SEND_INVALID_RIGHT)?;
                if n.recv_urefs == 0 {
                    return Err(MACH_SEND_INVALID_RIGHT);
                }
                n.port
            };
            if let Some(p) = st.ports.get_mut(&port) {
                if p.dead {
                    return Err(MACH_SEND_INVALID_DEST);
                }
                p.once_total = p.once_total.saturating_add(1);
            }
            Ok(Some(Hold { port, kind: HoldKind::Once }))
        }
        MACH_MSG_TYPE_MOVE_RECEIVE => {
            let port = {
                let n = name_mut(st, task, name).ok_or(MACH_SEND_INVALID_RIGHT)?;
                if n.recv_urefs == 0 {
                    return Err(MACH_SEND_INVALID_RIGHT);
                }
                n.recv_urefs = 0;
                n.port
            };
            let mut old_set = (0u32, 0u32);
            if let Some(p) = st.ports.get_mut(&port) {
                if p.notify_w >= 0 {
                    unsafe { close(p.notify_w) };
                    p.notify_w = -1;
                }
                old_set = (p.set_task, p.set_name);
                p.set_task = 0;
                p.set_name = 0;
                p.owner = Owner::Flight;
            }
            if old_set.0 != 0 && old_set.1 != 0 {
                if let Some(sn) = name_mut(st, old_set.0, old_set.1) {
                    sn.members.retain(|m| *m != port);
                }
                sync_set_notify(st, old_set.0, old_set.1);
            }
            drop_name_if_empty(st, task, name);
            Ok(Some(Hold { port, kind: HoldKind::Recv }))
        }
        _ => Err(MACH_SEND_INVALID_HEADER),
    }
}

fn consume_dest(st: &mut State, task: u32, name: u32, disp: u32) -> Result<u64, i32> {
    match disp {
        MACH_MSG_TYPE_COPY_SEND | MACH_MSG_TYPE_MOVE_SEND | MACH_MSG_TYPE_MAKE_SEND
        | MACH_MSG_TYPE_MOVE_SEND_ONCE | MACH_MSG_TYPE_MAKE_SEND_ONCE => {}
        _ => return Err(MACH_SEND_INVALID_DEST),
    }
    // Validate before consuming.
    let port = {
        let n = name_mut(st, task, name).ok_or(MACH_SEND_INVALID_DEST)?;
        if n.dead_urefs > 0 && disp != MACH_MSG_TYPE_MOVE_SEND {
            return Err(MACH_SEND_INVALID_DEST);
        }
        n.port
    };
    let (dead, full) = st.ports.get(&port).map(|p| (p.dead, p.queue.len() >= p.qlimit)).unwrap_or((true, true));
    if dead {
        return Err(MACH_SEND_INVALID_DEST);
    }
    match disp {
        MACH_MSG_TYPE_COPY_SEND => {
            let ok = name_mut(st, task, name).map(|n| n.send_urefs > 0).unwrap_or(false);
            if !ok {
                return Err(MACH_SEND_INVALID_DEST);
            }
            if full {
                return Err(MACH_SEND_TIMED_OUT);
            }
            Ok(port)
        }
        MACH_MSG_TYPE_MAKE_SEND | MACH_MSG_TYPE_MAKE_SEND_ONCE => {
            let ok = name_mut(st, task, name).map(|n| n.recv_urefs > 0).unwrap_or(false);
            if !ok {
                return Err(MACH_SEND_INVALID_RIGHT);
            }
            if full {
                return Err(MACH_SEND_TIMED_OUT);
            }
            if disp == MACH_MSG_TYPE_MAKE_SEND {
                if let Some(p) = st.ports.get_mut(&port) {
                    p.mscount = p.mscount.saturating_add(1);
                }
                disarm_stale(st, port);
            }
            Ok(port)
        }
        MACH_MSG_TYPE_MOVE_SEND => {
            let has_send = name_mut(st, task, name).map(|n| n.send_urefs > 0).unwrap_or(false);
            if !has_send {
                return Err(MACH_SEND_INVALID_DEST);
            }
            if full {
                return Err(MACH_SEND_TIMED_OUT);
            }
            let n = name_mut(st, task, name).ok_or(MACH_SEND_INVALID_DEST)?;
            n.send_urefs -= 1;
            let p = n.port;
            if let Some(port) = st.ports.get_mut(&p) {
                port.send_total = port.send_total.saturating_sub(1);
            }
            drop_name_if_empty(st, task, name);
            maybe_no_senders(st, p);
            Ok(p)
        }
        MACH_MSG_TYPE_MOVE_SEND_ONCE => {
            let has_once = name_mut(st, task, name).map(|n| n.once).unwrap_or(false);
            if !has_once {
                return Err(MACH_SEND_INVALID_RIGHT);
            }
            if full {
                return Err(MACH_SEND_TIMED_OUT);
            }
            let n = name_mut(st, task, name).ok_or(MACH_SEND_INVALID_RIGHT)?;
            n.once = false;
            let p = n.port;
            if let Some(port) = st.ports.get_mut(&p) {
                port.once_total = port.once_total.saturating_sub(1);
            }
            drop_name_if_empty(st, task, name);
            maybe_no_senders(st, p);
            Ok(p)
        }
        _ => Err(MACH_SEND_INVALID_DEST),
    }
}

fn install_hold(st: &mut State, task: u32, h: Hold) -> Result<(u32, u32, i32), i32> {
    // returns (name, disposition, notify_fd or -1)
    match h.kind {
        HoldKind::Send => {
            let dead = st.ports.get(&h.port).map(|p| p.dead).unwrap_or(true);
            if dead {
                if let Some(p) = st.ports.get_mut(&h.port) {
                    p.send_total = p.send_total.saturating_sub(1);
                }
                let name = fresh_name(st, task).ok_or(KERN_NO_SPACE)?;
                let mut r = empty_right(h.port);
                r.dead_urefs = 1;
                insert_name(st, task, name, r);
                return Ok((name, MACH_MSG_TYPE_MOVE_SEND, -1));
            }
            if let Some(existing) = find_send_name(st, task, h.port) {
                if let Some(n) = name_mut(st, task, existing) {
                    n.send_urefs = n.send_urefs.saturating_add(1);
                }
                return Ok((existing, MACH_MSG_TYPE_MOVE_SEND, -1));
            }
            let name = fresh_name(st, task).ok_or(KERN_NO_SPACE)?;
            let mut r = empty_right(h.port);
            r.send_urefs = 1;
            insert_name(st, task, name, r);
            let ffd = st.ports.get(&h.port).map(|p| p.file_fd).unwrap_or(-1);
            let _ = ffd;
            Ok((name, MACH_MSG_TYPE_MOVE_SEND, -1))
        }
        HoldKind::Once => {
            let dead = st.ports.get(&h.port).map(|p| p.dead).unwrap_or(true);
            if dead {
                if let Some(p) = st.ports.get_mut(&h.port) {
                    p.once_total = p.once_total.saturating_sub(1);
                }
                let name = fresh_name(st, task).ok_or(KERN_NO_SPACE)?;
                let mut r = empty_right(h.port);
                r.dead_urefs = 1;
                insert_name(st, task, name, r);
                return Ok((name, MACH_MSG_TYPE_MOVE_SEND_ONCE, -1));
            }
            let name = fresh_name(st, task).ok_or(KERN_NO_SPACE)?;
            let mut r = empty_right(h.port);
            r.once = true;
            insert_name(st, task, name, r);
            Ok((name, MACH_MSG_TYPE_MOVE_SEND_ONCE, -1))
        }
        HoldKind::Recv => {
            let (name, fd) = give_recv(st, task, h.port)?;
            Ok((name, MACH_MSG_TYPE_MOVE_RECEIVE, fd))
        }
    }
}

fn handle_send(st: &mut State, task: u32, bytes: &[u8], ool_fds: Vec<i32>) -> i32 {
    if bytes.len() < 24 {
        close_fds(&ool_fds);
        return MACH_SEND_MSG_TOO_SMALL;
    }
    let size = rd_u32(bytes, 4).unwrap_or(0) as usize;
    if size < 24 || size > bytes.len() {
        close_fds(&ool_fds);
        return MACH_SEND_INVALID_HEADER;
    }
    let bytes = &bytes[..size];
    let bits = rd_u32(bytes, 0).unwrap_or(0);
    let remote = rd_u32(bytes, 8).unwrap_or(0);
    let local = rd_u32(bytes, 12).unwrap_or(0);
    let remote_disp = bits & 0xff;
    let local_disp = (bits >> 8) & 0xff;
    let descs = match descriptors(bytes) {
        Ok(d) => d,
        Err(e) => {
            close_fds(&ool_fds);
            return e;
        }
    };
    let ool_n = descs.iter().filter(|d| matches!(d, RawDesc::Ool { .. })).count();
    if ool_n != ool_fds.len() {
        if std::env::var_os("OBUNTU_MAC_IPC").is_some() {
            eprintln!("ipc ool count {ool_n} fds {}", ool_fds.len());
        }
        close_fds(&ool_fds);
        return MACH_SEND_INVALID_HEADER;
    }
    let dest = match consume_dest(st, task, remote, remote_disp) {
        Ok(p) => p,
        Err(e) => {
            close_fds(&ool_fds);
            return e;
        }
    };
    if st.ports.get(&dest).map(|p| p.queue.len() >= p.qlimit).unwrap_or(true) {
        close_fds(&ool_fds);
        return MACH_SEND_TIMED_OUT;
    }
    let local_hold = match take_deliver(st, task, local, local_disp) {
        Ok(h) => h,
        Err(e) => {
            close_fds(&ool_fds);
            return e;
        }
    };
    let mut ports = Vec::new();
    let mut ools = Vec::new();
    let mut fi = 0;
    for d in &descs {
        match d {
            RawDesc::Port { at, name, disp } => {
                if *name == 0 || *disp == 0 {
                    continue;
                }
                match take_deliver(st, task, *name, *disp) {
                    Ok(Some(h)) => ports.push((*at, h)),
                    Ok(None) => {}
                    Err(e) => {
                        if std::env::var_os("OBUNTU_MAC_IPC").is_some() {
                            eprintln!("ipc desc fail {e:#x} name={name} disp={disp}");
                        }
                        if let Some(h) = local_hold {
                            release_hold(st, h);
                        }
                        for (_, h) in ports {
                            release_hold(st, h);
                        }
                        close_fds(&ool_fds);
                        return e;
                    }
                }
            }
            RawDesc::Ool { at, size, .. } => {
                let fd = ool_fds.get(fi).copied().unwrap_or(-1);
                fi += 1;
                ools.push((*at, *size, fd));
            }
        }
    }
    let sender_pid = st.tasks.get(&task).map(|t| t.pid).unwrap_or(0);
    let msg = QMsg { bytes: bytes.to_vec(), local: local_hold, ports, ools, sender_pid };
    match enqueue(st, dest, msg) {
        Ok(()) => KERN_SUCCESS,
        Err(e) => e,
    }
}

fn close_fds(fds: &[i32]) {
    for f in fds {
        if *f >= 0 {
            unsafe { close(*f) };
        }
    }
}

fn dequeue_port(st: &mut State, port: u64) -> Option<QMsg> {
    let msg = st.ports.get_mut(&port)?.queue.pop_front();
    sync_port_notify(st, port);
    msg
}

fn recv_name_of(st: &State, task: u32, port: u64) -> Option<u32> {
    let t = st.tasks.get(&task)?;
    t.names.of_port(port).find(|(_, r)| r.recv_urefs > 0).map(|(name, _)| name)
}

fn pack_from_parts(bytes: Vec<u8>, ools: Vec<(u32, u32)>, ool_fds: Vec<i32>, recv_names: Vec<u32>, recv_fds: Vec<i32>, sender_pid: u32) -> (i32, Vec<u8>, Vec<i32>) {
    let mut body = Vec::new();
    put_u32(&mut body, bytes.len() as u32);
    body.extend_from_slice(&bytes);
    put_u32(&mut body, ools.len() as u32);
    for (off, size) in ools {
        put_u32(&mut body, off);
        put_u32(&mut body, size);
    }
    put_u32(&mut body, recv_names.len() as u32);
    for n in recv_names {
        put_u32(&mut body, n);
    }
    put_u32(&mut body, sender_pid);
    let mut fds = ool_fds;
    fds.extend(recv_fds);
    (KERN_SUCCESS, body, fds)
}

fn runtime_paths() -> Option<(String, String, String)> {
    let uid = unsafe { getuid() };
    // Unit tests never talk to the user's live broker (running Mac apps depend on it):
    // each test run gets its own private runtime dir, inherited by the child processes
    // that cross-process tests spawn.
    #[cfg(test)]
    {
        static TEST_DIR: std::sync::Once = std::sync::Once::new();
        TEST_DIR.call_once(|| {
            if std::env::var_os("OBUNTU_MAC_IPC_RUNTIME_DIR").is_none() {
                let d = std::env::temp_dir().join(format!("obuntu-mac-ipc-test-{}", std::process::id()));
                let _ = std::fs::create_dir_all(&d);
                std::env::set_var("OBUNTU_MAC_IPC_RUNTIME_DIR", &d);
            }
        });
    }
    let base = std::env::var("OBUNTU_MAC_IPC_RUNTIME_DIR")
        .ok()
        .filter(|s| !s.is_empty())
        .or_else(|| std::env::var("XDG_RUNTIME_DIR").ok().filter(|s| !s.is_empty()))
        .unwrap_or_else(|| {
        let run = format!("/run/user/{uid}");
        if std::path::Path::new(&run).is_dir() {
            run
        } else {
            format!("/tmp/obuntu-mac-{uid}")
        }
    });
    if !std::path::Path::new(&base).exists() {
        let c = CString::new(base.clone()).ok()?;
        unsafe { mkdir(c.as_ptr(), 0o700) };
    }
    let dir = format!("{base}/obuntu-mac");
    let c = CString::new(dir.clone()).ok()?;
    unsafe {
        mkdir(c.as_ptr(), 0o700);
        chmod(c.as_ptr(), 0o700);
    }
    if !dir_is_private(&dir) {
        trace("runtime dir is not a private 0700 directory");
        return None;
    }
    Some((format!("{dir}/bootstrap-v3"), format!("{dir}/bootstrap-v3.lock"), format!("{dir}/bootstrap-v3.pid")))
}

fn dir_is_private(path: &str) -> bool {
    let c = CString::new(path).ok();
    let Some(c) = c else { return false };
    let fd = unsafe { c_open(c.as_ptr(), O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC, 0) };
    if fd < 0 {
        return false;
    }
    let mut st = std::mem::MaybeUninit::<StatBuf>::zeroed();
    let ok = unsafe { fstat(fd, st.as_mut_ptr()) } == 0;
    unsafe { close(fd) };
    if !ok {
        return false;
    }
    let st = unsafe { st.assume_init() };
    st.uid == unsafe { getuid() } && (st.mode & 0o777) == 0o700
}

struct Client {
    sock: Sock,
    task: u32,
}

/// Every Mach receive right is a socket file descriptor, and Chromium/Electron apps
/// create thousands of ports, so each Mac process (and the broker) raises its soft
/// RLIMIT_NOFILE to the hard limit at start, as processes launched by launchd get.
/// Desktop sessions often start apps with a soft limit of 1024.
pub fn raise_nofile_limit() {
    #[repr(C)]
    struct Rlimit { cur: u64, max: u64 }
    extern "C" {
        fn getrlimit(res: i32, lim: *mut Rlimit) -> i32;
        fn setrlimit(res: i32, lim: *const Rlimit) -> i32;
    }
    let mut rl = Rlimit { cur: 0, max: 0 };
    unsafe {
        if getrlimit(7, &mut rl) == 0 && rl.max > rl.cur {
            rl.cur = rl.max;
            let _ = setrlimit(7, &rl);
        }
    }
}

/// Run the per-user broker. Does not return.
pub fn serve() -> ! {
    raise_nofile_limit();
    let Some((sock_path, lock_path, pid_path)) = runtime_paths() else {
        std::process::exit(1);
    };
    let lock_c = CString::new(lock_path).unwrap();
    let lockfd = unsafe { c_open(lock_c.as_ptr(), O_RDWR | O_CREAT | O_CLOEXEC, 0o600) };
    if lockfd < 0 || unsafe { flock(lockfd, LOCK_EX | LOCK_NB) } != 0 {
        trace("bootstrapd already running");
        std::process::exit(0);
    }
    let sock_c = CString::new(sock_path.clone()).unwrap();
    unsafe { unlink(sock_c.as_ptr()) };
    let fd = unsafe { socket(AF_UNIX, SOCK_STREAM | SOCK_CLOEXEC, 0) };
    if fd < 0 {
        std::process::exit(1);
    }
    let Some((addr, len)) = unix_addr(&sock_path) else { std::process::exit(1) };
    if unsafe { bind(fd, addr.as_ptr(), len) } < 0 || unsafe { listen(fd, 128) } < 0 {
        std::process::exit(1);
    }
    unsafe { chmod(sock_c.as_ptr(), 0o600) };
    if let Ok(mut f) = std::fs::File::create(&pid_path) {
        let _ = writeln!(f, "{}", unsafe { getpid() });
    }
    let _ = std::fs::set_permissions(&pid_path, std::fs::Permissions::from_mode(0o600));
    trace(&format!("bootstrapd listening on {sock_path}"));
    let mut st = State::new();
    let mut clients: HashMap<i32, Client> = HashMap::new();
    loop {
        let mut pf = Vec::new();
        pf.push(PollFd { fd, events: POLLIN, revents: 0 });
        let keys: Vec<i32> = clients.keys().copied().collect();
        for cfd in &keys {
            pf.push(PollFd { fd: *cfd, events: POLLIN, revents: 0 });
        }
        let n = unsafe { poll(pf.as_mut_ptr(), pf.len() as u64, -1) };
        if n < 0 {
            continue;
        }
        if pf[0].revents & POLLIN != 0 {
            let mut alen = 0u32;
            let cfd = unsafe { accept4(fd, std::ptr::null_mut(), &mut alen, SOCK_CLOEXEC) };
            if cfd >= 0 && peer_ok(cfd) {
                enlarge(cfd);
                clients.insert(cfd, Client { sock: Sock::new(cfd), task: 0 });
            } else if cfd >= 0 {
                unsafe { close(cfd) };
            }
        }
        let mut dead = Vec::new();
        for (i, p) in pf.iter().enumerate().skip(1) {
            if p.revents & (POLLIN | POLLHUP | POLLERR) == 0 {
                continue;
            }
            let cfd = p.fd;
            let hang = p.revents & (POLLHUP | POLLERR) != 0 && p.revents & POLLIN == 0;
            if hang {
                dead.push(cfd);
                continue;
            }
            let Some(client) = clients.get_mut(&cfd) else { continue };
            let mut next = client.sock.recv_frame();
            if next.is_none() {
                dead.push(cfd);
            }
            while let Some((payload, fds)) = next {
                let Some(task_now) = clients.get(&cfd).map(|c| c.task) else { break };
                let posted = payload.get(..2) == Some(&OP_POST.to_le_bytes()[..]);
                let (new_task, bytes, rfds, adopt) = dispatch(&mut st, task_now, &payload, fds, &mut clients);
                let Some(c) = clients.get_mut(&cfd) else { break };
                if new_task != 0 {
                    c.task = new_task;
                }
                let ok = posted || c.sock.send_frame(&bytes, &rfds);
                next = if ok { c.sock.next_frame() } else { None };
                close_fds(&rfds);
                if !ok {
                    dead.push(cfd);
                }
                if let Some(afd) = adopt {
                    if peer_ok(afd) {
                        enlarge(afd);
                        clients.insert(afd, Client { sock: Sock::new(afd), task: 0 });
                    } else {
                        unsafe { close(afd) };
                    }
                }
            }
            let _ = i;
        }
        for cfd in dead {
            if let Some(c) = clients.remove(&cfd) {
                if c.task != 0 {
                    drop_task(&mut st, c.task);
                }
                unsafe { close(c.sock.fd) };
                for f in c.sock.pending_fds {
                    if f >= 0 {
                        unsafe { close(f) };
                    }
                }
            }
        }
    }
}

fn peer_ok(fd: i32) -> bool {
    let mut u = Ucred { pid: 0, uid: 0, gid: 0 };
    let mut len = std::mem::size_of::<Ucred>() as u32;
    if unsafe { getsockopt(fd, SOL_SOCKET, SO_PEERCRED, &mut u as *mut Ucred as *mut u8, &mut len) } < 0 {
        return false;
    }
    u.uid == unsafe { getuid() }
}

fn dispatch(st: &mut State, task: u32, payload: &[u8], mut fds: Vec<i32>, _clients: &mut HashMap<i32, Client>) -> (u32, Vec<u8>, Vec<i32>, Option<i32>) {
    if payload.len() < 2 {
        close_fds(&fds);
        return (0, status_only(KERN_INVALID_ARGUMENT), Vec::new(), None);
    }
    let op = u16::from_le_bytes(payload[0..2].try_into().unwrap());
    let body = &payload[2..];
    if task == 0 && op != OP_HELLO {
        close_fds(&fds);
        return (0, status_only(KERN_INVALID_ARGUMENT), Vec::new(), None);
    }
    match op {
        OP_HELLO => {
            let mut r = R::new(body);
            let pid = r.u32().unwrap_or(0);
            let inherit = r.u64().unwrap_or(0);
            let task = st.alloc_task();
            if let Some(t) = st.tasks.get_mut(&task) {
                t.pid = pid;
            }
            let task_port = st.make_port(Owner::Broker);
            if let Some(p) = st.ports.get_mut(&task_port) {
                p.task_pid = pid;
                p.send_total = 1;
                p.broker_send = 1;
            }
            let mut tr = empty_right(task_port);
            tr.send_urefs = 1_000_000;
            insert_name(st, task, super::mach::TASK_SELF, tr);
            let port = if inherit != 0 && st.ports.get(&inherit).map(|p| !p.dead).unwrap_or(false) {
                inherit
            } else {
                st.bootstrap
            };
            let name = match give_send(st, task, port, false) {
                Ok(n) => n,
                Err(e) => return (0, status_only(e), Vec::new(), None),
            };
            st.special.insert((task, TASK_BOOTSTRAP_PORT), port);
            let mut b = status_only(0);
            put_u32(&mut b, name);
            put_u64(&mut b, port);
            close_fds(&fds);
            (task, b, Vec::new(), None)
        }
        OP_ADOPT => {
            let afd = fds.first().copied();
            // The rest of the fds are not expected. Keep the first.
            for f in fds.iter().skip(1) {
                if *f >= 0 {
                    unsafe { close(*f) };
                }
            }
            (0, status_only(0), Vec::new(), afd.filter(|f| *f >= 0))
        }
        OP_ALLOC => {
            let right = R::new(body).i32().unwrap_or(MACH_PORT_RIGHT_RECEIVE);
            match right {
                MACH_PORT_RIGHT_RECEIVE => match {
                    let port = st.make_port(Owner::None);
                    give_recv(st, task, port)
                } {
                    Ok((name, fd)) => {
                        let mut b = status_only(0);
                        put_u32(&mut b, name);
                        (0, b, vec![fd], None)
                    }
                    Err(e) => (0, status_only(e), Vec::new(), None),
                },
                MACH_PORT_RIGHT_PORT_SET => {
                    let Some((r, w)) = notify_pair() else {
                        return (0, status_only(KERN_NO_SPACE), Vec::new(), None);
                    };
                    let name = fresh_name(st, task).unwrap_or(0);
                    let mut right = empty_right(0);
                    right.is_set = true;
                    right.notify_w = w;
                    insert_name(st, task, name, right);
                    let mut b = status_only(0);
                    put_u32(&mut b, name);
                    (0, b, vec![r], None)
                }
                MACH_PORT_RIGHT_DEAD_NAME => {
                    let name = fresh_name(st, task).unwrap_or(0);
                    let mut right = empty_right(0);
                    right.dead_urefs = 1;
                    insert_name(st, task, name, right);
                    let mut b = status_only(0);
                    put_u32(&mut b, name);
                    (0, b, Vec::new(), None)
                }
                _ => (0, status_only(KERN_INVALID_VALUE), Vec::new(), None),
            }
        }
        OP_INSERT => {
            let mut r = R::new(body);
            let name = r.u32().unwrap_or(0);
            let poly = r.u32().unwrap_or(0);
            let disp = r.u32().unwrap_or(0);
            let rc = b_insert_right(st, task, name, poly, disp);
            close_fds(&fds);
            (0, status_only(rc), Vec::new(), None)
        }
        OP_DEALLOC => {
            let name = R::new(body).u32().unwrap_or(0);
            let rc = dealloc_one(st, task, name);
            let keep_notify = st
                .tasks
                .get(&task)
                .and_then(|t| t.names.get(&name))
                .map(|n| n.recv_urefs > 0 || n.is_set)
                .unwrap_or(false);
            close_fds(&fds);
            let mut b = status_only(rc);
            put_u32(&mut b, u32::from(keep_notify));
            (0, b, Vec::new(), None)
        }
        OP_MOD_REFS => {
            let mut r = R::new(body);
            let name = r.u32().unwrap_or(0);
            let right = r.i32().unwrap_or(0);
            let delta = r.i32().unwrap_or(0);
            let rc = b_mod_refs(st, task, name, right, delta);
            let keep_notify = st
                .tasks
                .get(&task)
                .and_then(|t| t.names.get(&name))
                .map(|n| n.recv_urefs > 0 || n.is_set)
                .unwrap_or(false);
            close_fds(&fds);
            let mut b = status_only(rc);
            put_u32(&mut b, u32::from(keep_notify));
            (0, b, Vec::new(), None)
        }
        OP_GET_REFS => {
            let mut r = R::new(body);
            let name = r.u32().unwrap_or(0);
            let right = r.i32().unwrap_or(0);
            match b_get_refs(st, task, name, right) {
                Ok(n) => {
                    let mut b = status_only(0);
                    put_u32(&mut b, n);
                    (0, b, Vec::new(), None)
                }
                Err(e) => (0, status_only(e), Vec::new(), None),
            }
        }
        OP_EXTRACT => {
            let mut r = R::new(body);
            let name = r.u32().unwrap_or(0);
            let disp = r.u32().unwrap_or(0);
            match b_extract_right(st, task, name, disp) {
                Ok((out, ty)) => {
                    let mut b = status_only(0);
                    put_u32(&mut b, out);
                    put_u32(&mut b, ty);
                    (0, b, Vec::new(), None)
                }
                Err(e) => (0, status_only(e), Vec::new(), None),
            }
        }
        OP_INSERT_MEMBER => {
            let mut r = R::new(body);
            let member = r.u32().unwrap_or(0);
            let set = r.u32().unwrap_or(0);
            (0, status_only(b_insert_member(st, task, member, set)), Vec::new(), None)
        }
        OP_EXTRACT_MEMBER => {
            let mut r = R::new(body);
            let member = r.u32().unwrap_or(0);
            let set = r.u32().unwrap_or(0);
            (0, status_only(b_extract_member(st, task, member, set)), Vec::new(), None)
        }
        OP_NOTIFY => {
            let mut r = R::new(body);
            let name = r.u32().unwrap_or(0);
            let id = r.i32().unwrap_or(0);
            let sync = r.u32().unwrap_or(0);
            let notify = r.u32().unwrap_or(0);
            let disp = r.u32().unwrap_or(0);
            (0, status_only(request_notify(st, task, name, id, sync, notify, disp)), Vec::new(), None)
        }
        OP_SEND => {
            let mut r = R::new(body);
            let _opt = r.u32().unwrap_or(0);
            let _to = r.u32().unwrap_or(0);
            let bytes = r.bytes().unwrap_or(&[]);
            // Tell the sender if it is also the receiver, and under which name.
            let dest = rd_u32(bytes, 8).and_then(|n| name_mut(st, task, n)).map(|n| n.port).unwrap_or(0);
            let own = recv_name_of(st, task, dest).unwrap_or(0);
            let rc = handle_send(st, task, bytes, fds);
            let mut b = status_only(rc);
            put_u32(&mut b, own);
            (0, b, Vec::new(), None)
        }
        OP_POST => {
            let bytes = R::new(body).bytes().unwrap_or(&[]);
            // The sender was not told to wait, so a full queue must still take it. The
            // sender's next checked message sees the limit.
            let dest = rd_u32(bytes, 8).and_then(|n| name_mut(st, task, n)).map(|n| n.port).unwrap_or(0);
            let limit = st.ports.get_mut(&dest).map(|p| std::mem::replace(&mut p.qlimit, usize::MAX));
            handle_send(st, task, bytes, fds);
            if let (Some(p), Some(limit)) = (st.ports.get_mut(&dest), limit) {
                p.qlimit = limit;
            }
            (0, Vec::new(), Vec::new(), None)
        }
        OP_OWN_QUEUE => {
            let name = R::new(body).u32().unwrap_or(0);
            let right = st.tasks.get(&task).and_then(|t| t.names.get(&name)).filter(|n| n.recv_urefs > 0);
            let port = right.and_then(|n| st.ports.get(&n.port).map(|p| (n, p)));
            match port.filter(|(_, p)| !p.dead && p.set_name == 0 && p.queue.is_empty()) {
                Some((n, p)) => {
                    let mut b = status_only(0);
                    put_u32(&mut b, u32::from(n.send_urefs > 0));
                    put_u32(&mut b, p.qlimit as u32);
                    (0, b, Vec::new(), None)
                }
                None => (0, status_only(KERN_INVALID_RIGHT), Vec::new(), None),
            }
        }
        OP_RECV => {
            let mut r = R::new(body);
            let name = r.u32().unwrap_or(0);
            let rcv = r.u32().unwrap_or(0);
            close_fds(&fds);
            let (rc, body, ofds) = handle_recv_v2(st, task, name, rcv);
            let mut b = status_only(rc);
            b.extend_from_slice(&body);
            (0, b, ofds, None)
        }
        OP_CHECK_IN => {
            let name = R::new(body).str().unwrap_or_default();
            match b_check_in(st, task, &name) {
                Ok((port, fd)) => {
                    let mut b = status_only(0);
                    put_u32(&mut b, port);
                    (0, b, vec![fd], None)
                }
                Err(e) => (0, status_only(e), Vec::new(), None),
            }
        }
        OP_LOOK_UP => {
            let name = R::new(body).str().unwrap_or_default();
            match b_look_up(st, task, &name) {
                Ok(port) => {
                    let mut b = status_only(0);
                    put_u32(&mut b, port);
                    (0, b, Vec::new(), None)
                }
                Err(e) => (0, status_only(e), Vec::new(), None),
            }
        }
        OP_REGISTER => {
            let mut r = R::new(body);
            let name = r.str().unwrap_or_default();
            let port = r.u32().unwrap_or(0);
            (0, status_only(register_svc(st, task, &name, port)), Vec::new(), None)
        }
        OP_CREATE_SVC => {
            let name = R::new(body).str().unwrap_or_default();
            match create_svc(st, task, &name) {
                Ok(port) => {
                    let mut b = status_only(0);
                    put_u32(&mut b, port);
                    (0, b, Vec::new(), None)
                }
                Err(e) => (0, status_only(e), Vec::new(), None),
            }
        }
        OP_GET_SPECIAL => {
            let which = R::new(body).i32().unwrap_or(0);
            match b_get_special(st, task, which) {
                Ok(port) => {
                    let mut b = status_only(0);
                    put_u32(&mut b, port);
                    (0, b, Vec::new(), None)
                }
                Err(e) => (0, status_only(e), Vec::new(), None),
            }
        }
        OP_SET_SPECIAL => {
            let mut r = R::new(body);
            let which = r.i32().unwrap_or(0);
            let port = r.u32().unwrap_or(0);
            match b_set_special(st, task, which, port) {
                Ok(global) => {
                    let mut b = status_only(0);
                    put_u64(&mut b, global);
                    (0, b, Vec::new(), None)
                }
                Err(e) => (0, status_only(e), Vec::new(), None),
            }
        }
        OP_ATTACH_FD => {
            let name = R::new(body).u32().unwrap_or(0);
            let rc = attach_fd(st, task, name, fds.first().copied().unwrap_or(-1));
            for f in fds.iter().skip(1) {
                if *f >= 0 {
                    unsafe { close(*f) };
                }
            }
            (0, status_only(rc), Vec::new(), None)
        }
        OP_TAKE_FD => {
            let name = R::new(body).u32().unwrap_or(0);
            match take_fd(st, task, name) {
                Ok(fd) => (0, status_only(0), vec![fd], None),
                Err(e) => (0, status_only(e), Vec::new(), None),
            }
        }
        OP_PEEK => {
            let name = R::new(body).u32().unwrap_or(0);
            match peek_queue(st, task, name) {
                Ok((count, id, sz)) => {
                    let mut b = status_only(0);
                    put_u32(&mut b, count);
                    put_i32(&mut b, id);
                    put_u32(&mut b, sz);
                    (0, b, Vec::new(), None)
                }
                Err(e) => (0, status_only(e), Vec::new(), None),
            }
        }
        OP_MAKE_MEM_PORT => {
            let mut r = R::new(body);
            let size = r.u64().unwrap_or(0);
            let max_prot = r.i32().unwrap_or(3);
            let fd = fds.first().copied().unwrap_or(-1);
            for f in fds.iter().skip(1) {
                if *f >= 0 { unsafe { close(*f) }; }
            }
            if fd < 0 {
                (0, status_only(KERN_INVALID_ARGUMENT), Vec::new(), None)
            } else {
                let port = st.make_port(Owner::Broker);
                if let Some(p) = st.ports.get_mut(&port) {
                    p.file_fd = fd;
                    p.mem_size = size;
                    p.mem_prot = max_prot;
                }
                match give_send(st, task, port, false) {
                    Ok(name) => {
                        let mut b = status_only(0);
                        put_u32(&mut b, name);
                        (0, b, Vec::new(), None)
                    }
                    Err(e) => {
                        if let Some(p) = st.ports.remove(&port) {
                            if p.file_fd >= 0 { unsafe { close(p.file_fd) }; }
                        }
                        (0, status_only(e), Vec::new(), None)
                    }
                }
            }
        }
        OP_GET_MEM_PORT => {
            let name = R::new(body).u32().unwrap_or(0);
            let res = (|| -> Result<(i32, u64, i32), i32> {
                let port = st.tasks.get(&task).and_then(|t| t.names.get(&name)).map(|n| n.port).ok_or(KERN_INVALID_NAME)?;
                let p = st.ports.get(&port).ok_or(KERN_INVALID_NAME)?;
                if p.file_fd < 0 || p.mem_size == 0 {
                    return Err(KERN_INVALID_RIGHT);
                }
                let nfd = unsafe { fcntl(p.file_fd, F_DUPFD_CLOEXEC, 0) };
                if nfd < 0 { return Err(KERN_FAILURE); }
                Ok((nfd, p.mem_size, p.mem_prot))
            })();
            match res {
                Ok((nfd, size, max_prot)) => {
                    let mut b = status_only(0);
                    put_u64(&mut b, size);
                    put_i32(&mut b, max_prot);
                    (0, b, vec![nfd], None)
                }
                Err(e) => (0, status_only(e), Vec::new(), None),
            }
        }
        OP_READY_MEMBER => {
            let mut r = R::new(body);
            let name = r.u32().unwrap_or(0);
            let _rearm = r.u32().unwrap_or(0) != 0;
            let mut ready = 0u32;
            let mut is_set = false;
            let mut notify_w = -1i32;
            if let Some(n) = st.tasks.get(&task).and_then(|t| t.names.get(&name)) {
                is_set = n.is_set;
                if n.is_set {
                    notify_w = n.notify_w;
                    for &port in &n.members {
                        if st.ports.get(&port).map(|p| !p.dead && !p.queue.is_empty()).unwrap_or(false) {
                            if let Some(mname) = recv_name_of(st, task, port) {
                                ready = mname;
                                break;
                            }
                        }
                    }
                } else if let Some(p) = st.ports.get(&n.port) {
                    notify_w = p.notify_w;
                    if !p.dead && !p.queue.is_empty() {
                        ready = name;
                    }
                }
            }
            if ready != 0 {
                poke(notify_w);
            } else {
                clear_notify(notify_w);
            }
            let mut b = status_only(0);
            put_u32(&mut b, ready);
            put_u32(&mut b, u32::from(is_set));
            (0, b, Vec::new(), None)
        }
        OP_SET_QLIMIT => {
            let mut r = R::new(body);
            let name = r.u32().unwrap_or(0);
            let qlim = queue_limit(r.u32().unwrap_or(QUEUE_LIMIT as u32));
            let rc = if let Some(port) = st.tasks.get(&task).and_then(|t| t.names.get(&name)).map(|n| n.port) {
                if let Some(p) = st.ports.get_mut(&port) {
                    p.qlimit = qlim;
                    KERN_SUCCESS
                } else {
                    KERN_INVALID_NAME
                }
            } else {
                KERN_INVALID_NAME
            };
            (0, status_only(rc), Vec::new(), None)
        }
        OP_GET_TASK_PID => {
            let name = R::new(body).u32().unwrap_or(0);
            let pid = st
                .tasks
                .get(&task)
                .and_then(|t| t.names.get(&name))
                .and_then(|n| st.ports.get(&n.port))
                .map(|p| p.task_pid)
                .unwrap_or(0);
            let mut b = status_only(if pid != 0 { KERN_SUCCESS } else { KERN_INVALID_NAME });
            put_u32(&mut b, pid);
            (0, b, Vec::new(), None)
        }
        _ => {
            close_fds(&fds);
            (0, status_only(KERN_INVALID_ARGUMENT), Vec::new(), None)
        }
    }
}

fn queue_limit(asked: u32) -> usize {
    match asked.clamp(1, QUEUE_LIMIT as u32) as usize {
        QUEUE_LIMIT => QUEUE_LIMIT_ROOMY,
        n => n,
    }
}

fn status_only(rc: i32) -> Vec<u8> {
    let mut b = Vec::new();
    put_i32(&mut b, rc);
    b
}

/// Receive path that collects notify fds separately from out-of-line memfds.
fn handle_recv_v2(st: &mut State, task: u32, name: u32, rcv_size: u32) -> (i32, Vec<u8>, Vec<i32>) {
    let info = match st.tasks.get(&task).and_then(|t| t.names.get(&name)) {
        Some(n) => (n.is_set, n.members.clone(), n.recv_urefs, n.port, n.dead_urefs),
        None => return (MACH_RCV_INVALID_NAME, Vec::new(), Vec::new()),
    };
    if info.4 > 0 {
        return (MACH_RCV_PORT_DIED, Vec::new(), Vec::new());
    }
    let (port, local_name) = if info.0 {
        let mut found = None;
        for m in &info.1 {
            if st.ports.get(m).map(|p| !p.dead && !p.queue.is_empty()).unwrap_or(false) {
                found = Some(*m);
                break;
            }
        }
        let Some(port) = found else {
            sync_set_notify(st, task, name);
            return (MACH_RCV_TIMED_OUT, Vec::new(), Vec::new());
        };
        (port, recv_name_of(st, task, port).unwrap_or(name))
    } else if info.2 > 0 {
        let port = info.3;
        if st.ports.get(&port).map(|p| p.dead).unwrap_or(true) {
            return (MACH_RCV_PORT_DIED, Vec::new(), Vec::new());
        }
        if st.ports.get(&port).map(|p| p.queue.is_empty()).unwrap_or(true) {
            sync_port_notify(st, port);
            return (MACH_RCV_TIMED_OUT, Vec::new(), Vec::new());
        }
        (port, name)
    } else {
        return (MACH_RCV_INVALID_NAME, Vec::new(), Vec::new());
    };
    let front_len = st.ports.get(&port).and_then(|p| p.queue.front()).map(|m| m.bytes.len()).unwrap_or(0);
    if front_len + 8 > rcv_size as usize {
        let mut body = Vec::new();
        put_u32(&mut body, (front_len + 8) as u32);
        return (MACH_RCV_TOO_LARGE, body, Vec::new());
    }
    let Some(msg) = dequeue_port(st, port) else {
        return (MACH_RCV_TIMED_OUT, Vec::new(), Vec::new());
    };
    let mut bytes = msg.bytes;
    let mut ool_fds = Vec::new();
    let mut ool_meta = Vec::new();
    let mut recv_fds = Vec::new();
    let mut recv_names = Vec::new();
    let (remote_name, remote_disp) = if let Some(h) = msg.local {
        match install_hold(st, task, h) {
            Ok((n, d, fd)) => {
                if fd >= 0 {
                    recv_fds.push(fd);
                    recv_names.push(n);
                }
                (n, d)
            }
            Err(e) => return (e, Vec::new(), Vec::new()),
        }
    } else {
        (0, 0)
    };
    for (at, h) in msg.ports {
        match install_hold(st, task, h) {
            Ok((n, d, fd)) => {
                if at + 12 <= bytes.len() {
                    bytes[at..at + 4].copy_from_slice(&n.to_le_bytes());
                    let word = d << 16;
                    bytes[at + 8..at + 12].copy_from_slice(&word.to_le_bytes());
                }
                if fd >= 0 {
                    recv_fds.push(fd);
                    recv_names.push(n);
                }
            }
            Err(e) => return (e, Vec::new(), Vec::new()),
        }
    }
    for (at, size, fd) in msg.ools {
        if at + 8 <= bytes.len() {
            bytes[at..at + 8].fill(0);
        }
        ool_meta.push((at as u32, size));
        ool_fds.push(fd);
    }
    let complex = header_bits(&bytes).unwrap_or(0) & MACH_MSGH_BITS_COMPLEX != 0;
    let mut bits = remote_disp & 0xff;
    if complex {
        bits |= MACH_MSGH_BITS_COMPLEX;
    }
    if bytes.len() >= 24 {
        bytes[0..4].copy_from_slice(&bits.to_le_bytes());
        bytes[8..12].copy_from_slice(&remote_name.to_le_bytes());
        bytes[12..16].copy_from_slice(&local_name.to_le_bytes());
        bytes[16..20].copy_from_slice(&0u32.to_le_bytes());
    }
    let (rc, body, fds) = pack_from_parts(bytes, ool_meta, ool_fds, recv_names, recv_fds, msg.sender_pid);
    (rc, body, fds)
}

fn b_insert_right(st: &mut State, task: u32, name: u32, poly: u32, disp: u32) -> i32 {
    match disp {
        MACH_MSG_TYPE_MAKE_SEND => {
            let port = match name_mut(st, task, poly).filter(|n| n.recv_urefs > 0).map(|n| n.port) {
                Some(p) => p,
                None => return KERN_INVALID_RIGHT,
            };
            if st.ports.get(&port).map(|p| p.dead).unwrap_or(true) {
                return KERN_INVALID_RIGHT;
            }
            if let Some(p) = st.ports.get_mut(&port) {
                p.mscount = p.mscount.saturating_add(1);
                p.send_total = p.send_total.saturating_add(1);
            }
            disarm_stale(st, port);
            add_send_uref(st, task, name, port)
        }
        MACH_MSG_TYPE_MAKE_SEND_ONCE => {
            let port = match name_mut(st, task, poly).filter(|n| n.recv_urefs > 0).map(|n| n.port) {
                Some(p) => p,
                None => return KERN_INVALID_RIGHT,
            };
            if let Some(n) = name_mut(st, task, name) {
                if n.once {
                    return KERN_RIGHT_EXISTS;
                }
            }
            if let Some(p) = st.ports.get_mut(&port) {
                p.once_total = p.once_total.saturating_add(1);
            }
            if name_mut(st, task, name).is_none() {
                insert_name(st, task, name, empty_right(port));
            }
            if let Some(n) = name_mut(st, task, name) {
                if n.port != port && n.port != 0 && (n.send_urefs > 0 || n.recv_urefs > 0) {
                    return KERN_RIGHT_EXISTS;
                }
                n.once = true;
            }
            set_name_port(st, task, name, port);
            KERN_SUCCESS
        }
        MACH_MSG_TYPE_COPY_SEND => {
            let port = match name_mut(st, task, poly).filter(|n| n.send_urefs > 0).map(|n| n.port) {
                Some(p) => p,
                None => return KERN_INVALID_RIGHT,
            };
            if let Some(p) = st.ports.get_mut(&port) {
                if p.dead {
                    return MACH_SEND_INVALID_DEST;
                }
                p.send_total = p.send_total.saturating_add(1);
            }
            add_send_uref(st, task, name, port)
        }
        MACH_MSG_TYPE_MOVE_SEND => {
            if name == poly {
                return KERN_SUCCESS;
            }
            let port = {
                let Some(n) = name_mut(st, task, poly) else { return KERN_INVALID_RIGHT };
                if n.send_urefs == 0 {
                    return KERN_INVALID_RIGHT;
                }
                n.send_urefs -= 1;
                n.port
            };
            drop_name_if_empty(st, task, poly);
            add_send_uref(st, task, name, port)
        }
        MACH_MSG_TYPE_MOVE_RECEIVE => match take_deliver(st, task, poly, disp) {
            Ok(Some(h)) => match install_hold(st, task, h) {
                Ok(_) => KERN_SUCCESS,
                Err(e) => e,
            },
            Ok(None) => KERN_INVALID_RIGHT,
            Err(e) => e,
        },
        _ => KERN_INVALID_VALUE,
    }
}

fn add_send_uref(st: &mut State, task: u32, name: u32, port: u64) -> i32 {
    if name == 0 {
        return KERN_INVALID_VALUE;
    }
    if name_mut(st, task, name).is_none() {
        insert_name(st, task, name, empty_right(port));
    }
    let Some(n) = name_mut(st, task, name) else { return KERN_FAILURE };
    if n.is_set {
        return KERN_INVALID_RIGHT;
    }
    if n.port != port && (n.send_urefs > 0 || n.recv_urefs > 0 || n.once) && n.port != 0 {
        return KERN_RIGHT_EXISTS;
    }
    n.send_urefs = n.send_urefs.saturating_add(1);
    let full = n.send_urefs == u32::MAX;
    set_name_port(st, task, name, port);
    if full {
        return KERN_UREFS_OVERFLOW;
    }
    KERN_SUCCESS
}

fn dealloc_one(st: &mut State, task: u32, name: u32) -> i32 {
    let kind = {
        let Some(n) = name_mut(st, task, name) else { return KERN_SUCCESS };
        if n.dead_urefs > 0 {
            n.dead_urefs -= 1;
            0
        } else if n.send_urefs > 0 {
            n.send_urefs -= 1;
            1
        } else if n.once {
            n.once = false;
            2
        } else {
            return KERN_INVALID_RIGHT;
        }
    };
    let port = name_mut(st, task, name).map(|n| n.port).unwrap_or(0);
    if kind == 1 {
        if let Some(p) = st.ports.get_mut(&port) {
            p.send_total = p.send_total.saturating_sub(1);
        }
        maybe_no_senders(st, port);
    } else if kind == 2 {
        send_simple_notify(st, port, MACH_NOTIFY_SEND_ONCE, 0);
    }
    drop_name_if_empty(st, task, name);
    KERN_SUCCESS
}

fn b_mod_refs(st: &mut State, task: u32, name: u32, right: i32, delta: i32) -> i32 {
    if delta == 0 {
        return KERN_SUCCESS;
    }
    match right {
        MACH_PORT_RIGHT_SEND => {
            if delta > 0 {
                let port = match name_mut(st, task, name).filter(|n| n.send_urefs > 0).map(|n| n.port) {
                    Some(p) => p,
                    None => return KERN_INVALID_RIGHT,
                };
                if let Some(p) = st.ports.get_mut(&port) {
                    p.send_total = p.send_total.saturating_add(delta as u32);
                }
                if let Some(n) = name_mut(st, task, name) {
                    n.send_urefs = n.send_urefs.saturating_add(delta as u32);
                }
                KERN_SUCCESS
            } else {
                for _ in 0..(-delta) {
                    let rc = dealloc_one(st, task, name);
                    if rc != 0 {
                        return rc;
                    }
                }
                KERN_SUCCESS
            }
        }
        MACH_PORT_RIGHT_RECEIVE => {
            let port = match name_mut(st, task, name).map(|n| (n.port, n.recv_urefs)) {
                Some((p, u)) if u > 0 => p,
                _ => return KERN_INVALID_RIGHT,
            };
            if delta < 0 {
                let left = name_mut(st, task, name).map(|n| n.recv_urefs).unwrap_or(0);
                if (-delta) as u32 >= left {
                    if let Some(n) = name_mut(st, task, name) {
                        n.recv_urefs = 0;
                    }
                    kill_port(st, port);
                    drop_name_if_empty(st, task, name);
                } else if let Some(n) = name_mut(st, task, name) {
                    n.recv_urefs -= (-delta) as u32;
                }
            } else if let Some(n) = name_mut(st, task, name) {
                n.recv_urefs = n.recv_urefs.saturating_add(delta as u32);
            }
            KERN_SUCCESS
        }
        MACH_PORT_RIGHT_SEND_ONCE => {
            if delta > 0 {
                return KERN_INVALID_VALUE;
            }
            dealloc_one(st, task, name)
        }
        MACH_PORT_RIGHT_PORT_SET => {
            if delta < 0 {
                destroy_name(st, task, name);
            }
            KERN_SUCCESS
        }
        MACH_PORT_RIGHT_DEAD_NAME => {
            if let Some(n) = name_mut(st, task, name) {
                if delta < 0 {
                    let d = (-delta) as u32;
                    if n.dead_urefs <= d {
                        n.dead_urefs = 0;
                    } else {
                        n.dead_urefs -= d;
                    }
                } else {
                    n.dead_urefs = n.dead_urefs.saturating_add(delta as u32);
                }
            } else {
                return KERN_INVALID_NAME;
            }
            drop_name_if_empty(st, task, name);
            KERN_SUCCESS
        }
        _ => KERN_INVALID_VALUE,
    }
}

fn b_get_refs(st: &State, task: u32, name: u32, right: i32) -> Result<u32, i32> {
    let n = st.tasks.get(&task).and_then(|t| t.names.get(&name)).ok_or(KERN_INVALID_NAME)?;
    Ok(match right {
        MACH_PORT_RIGHT_SEND => n.send_urefs,
        MACH_PORT_RIGHT_RECEIVE => n.recv_urefs,
        MACH_PORT_RIGHT_SEND_ONCE => u32::from(n.once),
        MACH_PORT_RIGHT_PORT_SET => u32::from(n.is_set),
        MACH_PORT_RIGHT_DEAD_NAME => n.dead_urefs,
        _ => return Err(KERN_INVALID_VALUE),
    })
}

fn b_extract_right(st: &mut State, task: u32, name: u32, disp: u32) -> Result<(u32, u32), i32> {
    match disp {
        MACH_MSG_TYPE_MAKE_SEND | MACH_MSG_TYPE_COPY_SEND => {
            let rc = b_insert_right(st, task, name, name, disp);
            if rc != 0 {
                return Err(rc);
            }
            let ty = if disp == MACH_MSG_TYPE_MAKE_SEND { MACH_MSG_TYPE_MAKE_SEND } else { MACH_MSG_TYPE_COPY_SEND };
            Ok((name, ty))
        }
        MACH_MSG_TYPE_MOVE_SEND | MACH_MSG_TYPE_MOVE_SEND_ONCE | MACH_MSG_TYPE_MOVE_RECEIVE | MACH_MSG_TYPE_MAKE_SEND_ONCE => {
            Ok((name, disp))
        }
        _ => Err(KERN_INVALID_VALUE),
    }
}

fn b_insert_member(st: &mut State, task: u32, member: u32, set: u32) -> i32 {
    let port = match name_mut(st, task, member).filter(|n| n.recv_urefs > 0).map(|n| n.port) {
        Some(p) => p,
        None => return KERN_INVALID_RIGHT,
    };
    let is_set = name_mut(st, task, set).map(|n| n.is_set).unwrap_or(false);
    if !is_set {
        return KERN_INVALID_RIGHT;
    }
    if let Some(p) = st.ports.get(&port) {
        if p.set_name != 0 {
            return KERN_ALREADY_IN_SET;
        }
    }
    if let Some(p) = st.ports.get_mut(&port) {
        p.set_task = task;
        p.set_name = set;
    }
    if let Some(n) = name_mut(st, task, set) {
        n.members.push(port);
    }
    sync_set_notify(st, task, set);
    KERN_SUCCESS
}

fn b_extract_member(st: &mut State, task: u32, member: u32, set: u32) -> i32 {
    let port = match st.tasks.get(&task).and_then(|t| t.names.get(&member)).map(|n| n.port) {
        Some(p) => p,
        None => return KERN_INVALID_RIGHT,
    };
    let has = name_mut(st, task, set).map(|n| n.is_set && n.members.contains(&port)).unwrap_or(false);
    if !has {
        return KERN_NOT_IN_SET;
    }
    if let Some(n) = name_mut(st, task, set) {
        n.members.retain(|m| *m != port);
    }
    if let Some(p) = st.ports.get_mut(&port) {
        if p.set_name == set {
            p.set_task = 0;
            p.set_name = 0;
        }
    }
    sync_set_notify(st, task, set);
    KERN_SUCCESS
}

fn request_notify(st: &mut State, task: u32, name: u32, id: i32, sync: u32, notify: u32, disp: u32) -> i32 {
    if notify == 0 {
        return KERN_SUCCESS;
    }
    let hold = match take_deliver(st, task, notify, disp) {
        Ok(Some(h)) => h,
        Ok(None) => return KERN_INVALID_RIGHT,
        Err(e) => return e,
    };
    if !matches!(hold.kind, HoldKind::Once | HoldKind::Send) {
        release_hold(st, hold);
        return KERN_INVALID_VALUE;
    }
    // Treat a moved send as a once-style kernel hold: count it as once on the notify port
    // only when it already is Once. A Send hold is also fine; we consume one send at fire time.
    match id {
        MACH_NOTIFY_NO_SENDERS => {
            let watched = match st.tasks.get(&task).and_then(|t| t.names.get(&name)).map(|n| n.port) {
                Some(p) if p != 0 => p,
                _ => {
                    release_hold(st, hold);
                    return KERN_INVALID_NAME;
                }
            };
            let ready = st.ports.get(&watched).map(|p| !p.dead && p.send_total == 0 && p.once_total == 0 && (sync == 0 || sync == p.mscount)).unwrap_or(false);
            if ready {
                // hold is consumed as the destination of the notification
                let np = hold.port;
                if matches!(hold.kind, HoldKind::Send) {
                    // send_simple_notify decrements once_total; adjust to send_total instead
                    if let Some(p) = st.ports.get_mut(&np) {
                        p.once_total = p.once_total.saturating_add(1);
                        p.send_total = p.send_total.saturating_sub(1);
                    }
                }
                send_simple_notify(st, np, MACH_NOTIFY_NO_SENDERS, 0);
            } else if let Some(p) = st.ports.get_mut(&watched) {
                if let Some((old, _)) = p.no_senders.take() {
                    if let Some(op) = st.ports.get_mut(&old) {
                        op.once_total = op.once_total.saturating_sub(1);
                    }
                }
                // Store as once-style. If the hold was Send, move the count.
                if matches!(hold.kind, HoldKind::Send) {
                    if let Some(np) = st.ports.get_mut(&hold.port) {
                        np.send_total = np.send_total.saturating_sub(1);
                        np.once_total = np.once_total.saturating_add(1);
                    }
                }
                if let Some(p) = st.ports.get_mut(&watched) {
                    p.no_senders = Some((hold.port, sync));
                }
            }
            KERN_SUCCESS
        }
        MACH_NOTIFY_DEAD_NAME => {
            let already = st.tasks.get(&task).and_then(|t| t.names.get(&name)).map(|n| n.dead_urefs > 0).unwrap_or(false);
            if already {
                let np = hold.port;
                if matches!(hold.kind, HoldKind::Send) {
                    if let Some(p) = st.ports.get_mut(&np) {
                        p.once_total = p.once_total.saturating_add(1);
                        p.send_total = p.send_total.saturating_sub(1);
                    }
                }
                send_simple_notify(st, np, MACH_NOTIFY_DEAD_NAME, name);
                return KERN_SUCCESS;
            }
            let armed = {
                let Some(n) = name_mut(st, task, name) else {
                    release_hold(st, hold);
                    return KERN_INVALID_NAME;
                };
                n.dead_notify.replace(hold.port)
            };
            if let Some(old) = armed {
                if let Some(p) = st.ports.get_mut(&old) {
                    p.once_total = p.once_total.saturating_sub(1);
                }
            }
            if matches!(hold.kind, HoldKind::Send) {
                let np = hold.port;
                if let Some(p) = st.ports.get_mut(&np) {
                    p.send_total = p.send_total.saturating_sub(1);
                    p.once_total = p.once_total.saturating_add(1);
                }
            }
            KERN_SUCCESS
        }
        _ => {
            // Unknown notification ids are ignored. The right was already copied in;
            // drop that kernel hold and report success so callers are not aborted.
            release_hold(st, hold);
            KERN_SUCCESS
        }
    }
}

fn b_check_in(st: &mut State, task: u32, name: &str) -> Result<(u32, i32), i32> {
    if name.is_empty() || name.len() > 256 {
        return Err(KERN_INVALID_ARGUMENT);
    }
    drop_if_dead(st, name);
    if let Some(svc) = st.services.get(name).cloned() {
        if svc.checked_in || !svc.broker_holds_recv {
            return Err(BOOTSTRAP_SERVICE_ACTIVE);
        }
        let (local, fd) = give_recv(st, task, svc.port)?;
        if let Some(s) = st.services.get_mut(name) {
            s.checked_in = true;
            s.broker_holds_recv = false;
        }
        // Keep one broker send right so look_up can copy it.
        if st.ports.get(&svc.port).map(|p| p.broker_send == 0).unwrap_or(false) {
            if let Some(p) = st.ports.get_mut(&svc.port) {
                p.broker_send = 1;
                p.send_total = p.send_total.saturating_add(1);
                p.mscount = p.mscount.saturating_add(1);
            }
        }
        return Ok((local, fd));
    }
    let port = st.make_port(Owner::None);
    if let Some(p) = st.ports.get_mut(&port) {
        p.broker_send = 1;
        p.send_total = 1;
        p.mscount = 1;
    }
    let (local, fd) = give_recv(st, task, port)?;
    st.services.insert(name.to_string(), Service { port, checked_in: true, broker_holds_recv: false });
    Ok((local, fd))
}

fn b_look_up(st: &mut State, task: u32, name: &str) -> Result<u32, i32> {
    let port = st.services.get(name).map(|s| s.port).ok_or(BOOTSTRAP_UNKNOWN_SERVICE)?;
    if st.ports.get(&port).map(|p| p.dead).unwrap_or(true) {
        return Err(BOOTSTRAP_UNKNOWN_SERVICE);
    }
    give_send(st, task, port, true)
}

fn register_svc(st: &mut State, task: u32, name: &str, local: u32) -> i32 {
    if name.is_empty() {
        return KERN_INVALID_ARGUMENT;
    }
    drop_if_dead(st, name);
    if st.services.contains_key(name) {
        return BOOTSTRAP_NAME_IN_USE;
    }
    let port = match st.tasks.get(&task).and_then(|t| t.names.get(&local)).map(|n| n.port) {
        Some(p) if p != 0 => p,
        _ => return KERN_INVALID_RIGHT,
    };
    let has_send = st.tasks.get(&task).and_then(|t| t.names.get(&local)).map(|n| n.send_urefs > 0).unwrap_or(false);
    let has_recv = st.tasks.get(&task).and_then(|t| t.names.get(&local)).map(|n| n.recv_urefs > 0).unwrap_or(false);
    if !has_send && has_recv {
        let rc = b_insert_right(st, task, local, local, MACH_MSG_TYPE_MAKE_SEND);
        if rc != 0 {
            return rc;
        }
    } else if !has_send {
        return KERN_INVALID_RIGHT;
    }
    if let Some(p) = st.ports.get_mut(&port) {
        p.broker_send = p.broker_send.saturating_add(1);
        p.send_total = p.send_total.saturating_add(1);
    }
    st.services.insert(name.to_string(), Service { port, checked_in: true, broker_holds_recv: false });
    KERN_SUCCESS
}

/// A service whose receive right died with its process is free again (launchd
/// forgets such registrations too), so a restarted app can check in under its name.
fn drop_if_dead(st: &mut State, name: &str) {
    let dead = st.services.get(name).map(|s| st.ports.get(&s.port).map(|p| p.dead).unwrap_or(true)).unwrap_or(false);
    if dead {
        st.services.remove(name);
    }
}

fn create_svc(st: &mut State, task: u32, name: &str) -> Result<u32, i32> {
    if name.is_empty() {
        return Err(KERN_INVALID_ARGUMENT);
    }
    drop_if_dead(st, name);
    if st.services.contains_key(name) {
        return Err(BOOTSTRAP_NAME_IN_USE);
    }
    let port = st.make_port(Owner::Broker);
    st.services.insert(name.to_string(), Service { port, checked_in: false, broker_holds_recv: true });
    give_send(st, task, port, true)
}

fn b_get_special(st: &mut State, task: u32, which: i32) -> Result<u32, i32> {
    let port = st.special.get(&(task, which)).copied().or_else(|| {
        if which == TASK_BOOTSTRAP_PORT {
            Some(st.bootstrap)
        } else {
            None
        }
    }).ok_or(KERN_FAILURE)?;
    if st.ports.get(&port).map(|p| p.dead).unwrap_or(true) {
        return Err(KERN_FAILURE);
    }
    if let Some(n) = find_send_name(st, task, port) {
        return Ok(n);
    }
    give_send(st, task, port, false)
}

fn b_set_special(st: &mut State, task: u32, which: i32, local: u32) -> Result<u64, i32> {
    if local == 0 {
        st.special.remove(&(task, which));
        return Ok(0);
    }
    let port = st.tasks.get(&task).and_then(|t| t.names.get(&local)).map(|n| n.port).ok_or(KERN_INVALID_NAME)?;
    if port == 0 {
        return Err(KERN_INVALID_RIGHT);
    }
    st.special.insert((task, which), port);
    Ok(port)
}

fn attach_fd(st: &mut State, task: u32, name: u32, fd: i32) -> i32 {
    if fd < 0 {
        return KERN_INVALID_ARGUMENT;
    }
    let port = match st.tasks.get(&task).and_then(|t| t.names.get(&name)).map(|n| n.port) {
        Some(p) if p != 0 => p,
        _ => {
            unsafe { close(fd) };
            return KERN_INVALID_NAME;
        }
    };
    if let Some(p) = st.ports.get_mut(&port) {
        if p.file_fd >= 0 {
            unsafe { close(p.file_fd) };
        }
        p.file_fd = fd;
        KERN_SUCCESS
    } else {
        unsafe { close(fd) };
        KERN_INVALID_NAME
    }
}

fn take_fd(st: &State, task: u32, name: u32) -> Result<i32, i32> {
    let port = st.tasks.get(&task).and_then(|t| t.names.get(&name)).map(|n| n.port).ok_or(KERN_INVALID_NAME)?;
    let fd = st.ports.get(&port).map(|p| p.file_fd).unwrap_or(-1);
    if fd < 0 {
        return Err(KERN_INVALID_RIGHT);
    }
    let n = unsafe { fcntl(fd, F_DUPFD_CLOEXEC, 0) };
    if n < 0 {
        Err(KERN_FAILURE)
    } else {
        Ok(n)
    }
}

fn peek_queue(st: &State, task: u32, name: u32) -> Result<(u32, i32, u32), i32> {
    let n = st.tasks.get(&task).and_then(|t| t.names.get(&name)).ok_or(KERN_INVALID_NAME)?;
    let port = if n.is_set {
        n.members.iter().copied().find(|m| st.ports.get(m).map(|p| !p.queue.is_empty()).unwrap_or(false))
    } else if n.recv_urefs > 0 {
        Some(n.port)
    } else {
        None
    };
    let Some(port) = port else { return Err(KERN_FAILURE) };
    let q = st.ports.get(&port).ok_or(KERN_FAILURE)?;
    let count = q.queue.len() as u32;
    if let Some(front) = q.queue.front() {
        let id = rd_u32(&front.bytes, 20).unwrap_or(0) as i32;
        let sz = front.bytes.len() as u32;
        Ok((count, id, sz))
    } else {
        Err(KERN_FAILURE)
    }
}

// ----- client -----

struct Session {
    sock: Sock,
    pid: i32,
}

/// Readiness of one receive right or port set. The broker keeps the eventfd readable
/// exactly while a message is queued.
#[derive(Clone, Copy)]
struct Notify {
    fd: i32,
    is_set: bool,
}

/// Kept apart from `SESSION`, which is held for whole round trips to the broker.
/// Belongs to the process in `NOTIFY_PID`: a forked child starts again with its own.
static NOTIFY_PID: AtomicU32 = AtomicU32::new(0);
static NOTIFY: LazyLock<RwLock<HashMap<u32, Notify>>> = LazyLock::new(Default::default);

static SESSION: Mutex<Option<Session>> = Mutex::new(None);
static BOOT_NAME: AtomicU32 = AtomicU32::new(0);
static SPECIAL_BOOT: AtomicU64 = AtomicU64::new(0);

/// The obuntu-mac program that serves `bootstrapd`. In tests the running binary is
/// the test harness, so look for the real `obuntu-mac` next to it or in a parent
/// directory (any cargo layout). Never re-spawn a binary that is not obuntu-mac.
fn broker_executable() -> Option<std::path::PathBuf> {
    if let Ok(p) = std::env::var("OBUNTU_MAC_BIN") {
        return Some(std::path::PathBuf::from(p));
    }
    let cur = std::env::current_exe().ok()?;
    if cur.file_name().and_then(|s| s.to_str()) == Some("obuntu-mac") {
        return Some(cur);
    }
    let mut dir = cur.parent();
    for _ in 0..8 {
        let d = dir?;
        let bin = d.join("obuntu-mac");
        if bin.is_file() {
            return Some(bin);
        }
        dir = d.parent();
    }
    // `cargo test` replaces main, so the harness is not named obuntu-mac and a
    // stale /usr/bin/obuntu-mac may not implement `bootstrapd`. The harness
    // re-executes itself; an .init_array hook sees the argument and serves.
    #[cfg(test)]
    {
        return Some(cur);
    }
    #[cfg(not(test))]
    {
        let sys = std::path::PathBuf::from("/usr/bin/obuntu-mac");
        sys.is_file().then_some(sys)
    }
}

/// The test harness has no `main` that understands `bootstrapd`. This runs before
/// the harness and becomes the broker when this process was re-executed for it.
#[cfg(test)]
#[used]
#[link_section = ".init_array"]
static BROKER_HOOK: extern "C" fn() = broker_hook;

#[cfg(test)]
extern "C" fn broker_hook() {
    let mut buf = [0u8; 8192];
    let fd = unsafe { c_open(c"/proc/self/cmdline".as_ptr(), O_RDONLY | O_CLOEXEC, 0) };
    if fd < 0 {
        return;
    }
    let n = unsafe { read(fd, buf.as_mut_ptr(), buf.len()) };
    unsafe { close(fd) };
    if n <= 0 {
        return;
    }
    let bytes = &buf[..n as usize];
    if !bytes.split(|b| *b == 0).any(|a| a == b"bootstrapd") {
        return;
    }
    serve();
}

fn spawn_broker() {
    let Some(bin) = broker_executable() else {
        trace("no obuntu-mac binary found to start the broker");
        return;
    };
    trace(&format!("starting broker {}", bin.display()));
    let mut cmd = std::process::Command::new(bin);
    cmd.arg("bootstrapd").stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null());
    if std::env::var_os("OBUNTU_MAC_IPC").is_some() {
        cmd.stderr(std::process::Stdio::inherit());
    } else {
        cmd.stderr(std::process::Stdio::null());
    }
    unsafe {
        cmd.pre_exec(|| {
            let _ = setsid();
            Ok(())
        });
    }
    let _ = cmd.spawn();
}

fn dial() -> Option<i32> {
    if let Ok(s) = std::env::var("OBUNTU_MAC_BROKER_FD") {
        if let Ok(fd) = s.parse::<i32>() {
            if fd >= 0 && unsafe { fcntl(fd, F_GETFD) } >= 0 {
                enlarge(fd);
                return Some(fd);
            }
        }
    }
    let (path, _, _) = runtime_paths()?;
    if let Some(fd) = connect_unix(&path) {
        return Some(fd);
    }
    spawn_broker();
    for _ in 0..100 {
        if let Some(fd) = connect_unix(&path) {
            return Some(fd);
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    None
}

fn hello(sock: &mut Sock) -> Option<(u32, u64)> {
    let mut body = Vec::new();
    body.extend_from_slice(&OP_HELLO.to_le_bytes());
    put_u32(&mut body, unsafe { getpid() } as u32);
    put_u64(&mut body, SPECIAL_BOOT.load(Ordering::Relaxed));
    if !sock.send_frame(&body, &[]) {
        return None;
    }
    let (payload, fds) = sock.recv_frame()?;
    close_fds(&fds);
    if payload.len() < 4 {
        return None;
    }
    let rc = i32::from_le_bytes(payload[0..4].try_into().ok()?);
    if rc != 0 || payload.len() < 16 {
        return None;
    }
    let name = u32::from_le_bytes(payload[4..8].try_into().ok()?);
    let global = u64::from_le_bytes(payload[8..16].try_into().ok()?);
    Some((name, global))
}

fn connect_session() -> Option<Session> {
    note_inherited_bootstrap();
    let fd = dial()?;
    let mut sock = Sock::new(fd);
    let (name, _global) = hello(&mut sock)?;
    BOOT_NAME.store(name, Ordering::Release);
    NOTIFY_PID.store(unsafe { getpid() } as u32, Ordering::Release);
    Some(Session { sock, pid: unsafe { getpid() } })
}

fn with_session<T>(f: impl FnOnce(&mut Session) -> T) -> Option<T> {
    let mut g = SESSION.lock().unwrap_or_else(|e| e.into_inner());
    let pid = unsafe { getpid() };
    let stale = g.as_ref().map(|s| s.pid) != Some(pid);
    if stale {
        if let Some(old) = g.take() {
            for (_, n) in std::mem::take(&mut *NOTIFY.write().unwrap_or_else(|e| e.into_inner())) {
                unsafe { close(n.fd) };
            }
            for (_, l) in std::mem::take(&mut *LOCAL.lock().unwrap_or_else(|e| e.into_inner())) {
                unsafe { close(l.fd) };
            }
            unsafe { close(old.sock.fd) };
        }
        *g = connect_session();
    }
    Some(f(g.as_mut()?))
}

fn rpc(op: u16, payload: &[u8], fds: &[i32]) -> Result<(i32, Vec<u8>, Vec<i32>), i32> {
    with_session(|s| {
        let mut frame = Vec::new();
        frame.extend_from_slice(&op.to_le_bytes());
        frame.extend_from_slice(payload);
        if !s.sock.send_frame(&frame, fds) {
            return Err(KERN_FAILURE);
        }
        let (buf, rfds) = s.sock.recv_frame().ok_or(KERN_FAILURE)?;
        // The broker answers in order, and nothing is posted while the session is held,
        // so everything posted is queued by now.
        UNCONFIRMED.write().unwrap_or_else(|e| e.into_inner()).clear();
        if buf.len() < 4 {
            close_fds(&rfds);
            return Err(KERN_FAILURE);
        }
        let rc = i32::from_le_bytes(buf[0..4].try_into().unwrap());
        Ok((rc, buf[4..].to_vec(), rfds))
    })
    .ok_or(KERN_FAILURE)?
}

/// This process's own receive rights that it has posted to, where the broker may not
/// have queued the message yet.
static UNCONFIRMED: RwLock<Vec<u32>> = RwLock::new(Vec::new());
/// Plain messages sent to one port.
#[derive(Default)]
struct Posts {
    count: u32,
    /// This process's name for the receive right, if it has it; else 0.
    own: u32,
}
static POSTS: LazyLock<Mutex<HashMap<u32, Posts>>> = LazyLock::new(Default::default);

/// On a Mac, sending only queues the message. A plain message (a copied send right, no
/// reply port, rights or memory) is therefore posted without waiting for the broker. The
/// first to a port and every `POST_CHECK`th after it still wait, which is how a dead
/// port or a full queue is reported. Returns `Posts::own` if the message can be posted.
fn may_post(bytes: &[u8]) -> Option<u32> {
    let bits = rd_u32(bytes, 0).unwrap_or(0);
    if bits != MACH_MSG_TYPE_COPY_SEND || rd_u32(bytes, 12) != Some(0) || bytes.len() > POST_MAX {
        return None;
    }
    let remote = rd_u32(bytes, 8)?;
    let mut posts = POSTS.lock().unwrap_or_else(|e| e.into_inner());
    let p = posts.entry(remote).or_default();
    p.count = p.count.wrapping_add(1);
    (p.count % POST_CHECK != 1).then_some(p.own)
}

/// The next message to `name` waits for the broker's answer.
fn check_next_send(name: u32) {
    POSTS.lock().unwrap_or_else(|e| e.into_inner()).remove(&name);
}

fn post(body: &[u8], own: u32) -> i32 {
    let sent = with_session(|s| {
        let mut frame = OP_POST.to_le_bytes().to_vec();
        frame.extend_from_slice(body);
        if own != 0 {
            // Its own receiver may look before the broker has got to it.
            poke(notify_of(own).map(|n| n.fd).unwrap_or(-1));
            let mut u = UNCONFIRMED.write().unwrap_or_else(|e| e.into_inner());
            if !u.contains(&own) {
                u.push(own);
            }
        }
        s.sock.send_frame(&frame, &[])
    });
    if sent == Some(true) { KERN_SUCCESS } else { KERN_FAILURE }
}

/// Messages a process sends to a receive right it holds itself and watches with a
/// kqueue. Browser threads wake each other this way for nearly every task, so these
/// are queued here instead of going out to the broker and back.
///
/// Only plain messages qualify. As soon as this process sends the port anything else,
/// puts it in a port set, moves it or gives up its send right, what is queued goes to
/// the broker first and the port is ordinary from then on, so order is kept.
struct Local {
    /// Eventfd, readable exactly while `queue` is not empty.
    fd: i32,
    on: bool,
    has_send: bool,
    limit: usize,
    queue: VecDeque<Vec<u8>>,
}
/// Locked before `SESSION`, never while it is held.
static LOCAL: LazyLock<Mutex<HashMap<u32, Local>>> = LazyLock::new(Default::default);

fn locals() -> std::sync::MutexGuard<'static, HashMap<u32, Local>> {
    own_session();
    LOCAL.lock().unwrap_or_else(|e| e.into_inner())
}

/// The descriptor that is readable while `name` has local messages, set up on first
/// use; -1 for ports that cannot have any.
pub fn local_fd(name: u32) -> i32 {
    if notify_of(name).is_none_or(|n| n.is_set) {
        return -1;
    }
    let mut all = locals();
    if let Some(l) = all.get(&name) {
        return l.fd;
    }
    let mut body = Vec::new();
    put_u32(&mut body, name);
    let Ok((0, buf, _)) = rpc(OP_OWN_QUEUE, &body, &[]) else { return -1 };
    let fd = unsafe { eventfd(0, 0x80800) }; // EFD_CLOEXEC | EFD_NONBLOCK
    if fd >= 0 {
        let has_send = rd_u32(&buf, 0).unwrap_or(0) != 0;
        let limit = rd_u32(&buf, 4).unwrap_or(0) as usize;
        all.insert(name, Local { fd, on: true, has_send, limit, queue: VecDeque::new() });
    }
    fd
}

/// `None` if the message has to go to the broker.
fn send_local(bytes: &[u8]) -> Option<i32> {
    let name = rd_u32(bytes, 8)?;
    let mut all = locals();
    let l = all.get_mut(&name).filter(|l| l.on)?;
    let right_ok = match rd_u32(bytes, 0)? {
        MACH_MSG_TYPE_COPY_SEND => l.has_send,
        MACH_MSG_TYPE_MAKE_SEND_ONCE => true,
        _ => false,
    };
    if !right_ok || rd_u32(bytes, 12) != Some(0) || bytes.len() > POST_MAX {
        hand_over(l);
        return None;
    }
    if l.queue.len() >= l.limit {
        return Some(MACH_SEND_TIMED_OUT);
    }
    l.queue.push_back(bytes.to_vec());
    poke(l.fd);
    Some(KERN_SUCCESS)
}

/// Give the broker what is queued here, and use only the broker from now on.
fn hand_over(l: &mut Local) {
    l.on = false;
    for m in l.queue.drain(..) {
        let mut body = Vec::new();
        put_u32(&mut body, m.len() as u32);
        body.extend_from_slice(&m);
        post(&body, 0);
    }
    clear_notify(l.fd);
}

fn end_local(name: u32) {
    if let Some(l) = locals().get_mut(&name).filter(|l| l.on) {
        hand_over(l);
    }
}

fn take_local(name: u32, rcv_size: u32) -> Option<RecvOut> {
    let mut all = locals();
    let l = all.get_mut(&name)?;
    let need = l.queue.front()?.len() + 8;
    if need > rcv_size as usize {
        return Some(RecvOut::TooLarge(need as u32));
    }
    let mut bytes = l.queue.pop_front()?;
    if l.queue.is_empty() {
        clear_notify(l.fd);
    }
    // The header as the receiver sees it: no reply port, and its own name for the port.
    bytes[0..4].fill(0);
    bytes[8..12].fill(0);
    bytes[12..16].copy_from_slice(&name.to_le_bytes());
    bytes[16..20].fill(0);
    Some(RecvOut::Msg { bytes, ools: Vec::new(), recv: Vec::new(), sender_pid: unsafe { getpid() } as u32 })
}

fn remember_notify(name: u32, fd: i32, is_set: bool) {
    if fd < 0 {
        return;
    }
    let old = NOTIFY.write().unwrap_or_else(|e| e.into_inner()).insert(name, Notify { fd, is_set });
    if let Some(old) = old.filter(|o| o.fd != fd) {
        unsafe { close(old.fd) };
    }
}

fn forget_notify(name: u32) {
    let old = NOTIFY.write().unwrap_or_else(|e| e.into_inner()).remove(&name);
    if let Some(old) = old {
        unsafe { close(old.fd) };
    }
    if let Some(l) = locals().remove(&name) {
        unsafe { close(l.fd) };
    }
}

/// A forked child must not use what it inherited; this starts its own session.
fn own_session() {
    if NOTIFY_PID.load(Ordering::Acquire) != unsafe { getpid() } as u32 {
        ensure();
    }
}

fn notify_of(name: u32) -> Option<Notify> {
    own_session();
    NOTIFY.read().unwrap_or_else(|e| e.into_inner()).get(&name).copied()
}

pub fn ensure() -> bool {
    with_session(|_| ()).is_some()
}

pub fn bootstrap_port() -> u32 {
    let _ = ensure();
    BOOT_NAME.load(Ordering::Acquire)
}

pub fn set_qlimit(name: u32, qlimit: u32) -> i32 {
    if let Some(l) = locals().get_mut(&name) {
        l.limit = queue_limit(qlimit);
    }
    let mut body = Vec::new();
    put_u32(&mut body, name);
    put_u32(&mut body, qlimit);
    rpc(OP_SET_QLIMIT, &body, &[]).map(|(rc, _, _)| rc).unwrap_or(KERN_FAILURE)
}

pub fn task_pid(name: u32) -> Option<i32> {
    let mut body = Vec::new();
    put_u32(&mut body, name);
    match rpc(OP_GET_TASK_PID, &body, &[]) {
        Ok((0, buf, _)) => {
            let pid = rd_u32(&buf, 0).unwrap_or(0) as i32;
            if pid > 0 { Some(pid) } else { None }
        }
        _ => None,
    }
}

pub fn notify_fd(name: u32) -> i32 {
    notify_of(name).map(|n| n.fd).unwrap_or(-1)
}

/// For EVFILT_MACHPORT without MACH_RCV_MSG: returns the task-local receive
/// port name with a queued message (resolving port sets to the ready member
/// port, as Darwin `kevent64` reports in `event.data`), or `0` if empty.
/// When `rearm` is true and a message is queued, atomically re-pokes `notify_w`
/// inside `bootstrapd` so draining `notify_fd` can never lose concurrent wakeups.
pub fn ready_mach_port_opt(name: u32, rearm: bool) -> (u32, bool) {
    let mut body = Vec::new();
    put_u32(&mut body, name);
    put_u32(&mut body, u32::from(rearm));
    match rpc(OP_READY_MEMBER, &body, &[]) {
        Ok((0, buf, _)) => (rd_u32(&buf, 0).unwrap_or(0), rd_u32(&buf, 4).unwrap_or(0) != 0),
        _ => (name, false),
    }
}

pub fn ready_mach_port(name: u32) -> (u32, bool) {
    // A single port's own eventfd already says whether a message is queued. Only a
    // port set needs the broker, to say which member it is.
    if let Some(n) = notify_of(name).filter(|n| !n.is_set) {
        if poll_one(n.fd, 0) > 0 || locals().get(&name).is_some_and(|l| !l.queue.is_empty()) {
            return (name, false);
        }
        if surely_empty(name, n.fd) {
            return (0, false);
        }
    }
    ready_mach_port_opt(name, false)
}

/// Block until the receive right's socket is readable, or `timeout_ms` elapses.
/// `timeout_ms` < 0 waits forever. Does not consume the message.
pub fn wait_notify(name: u32, timeout_ms: i32) -> bool {
    let fd = notify_fd(name);
    if fd < 0 {
        if timeout_ms != 0 {
            let sleep_ms = if timeout_ms < 0 { 20 } else { timeout_ms.min(20) };
            std::thread::sleep(Duration::from_millis(sleep_ms as u64));
        }
        return false;
    }
    poll_either(fd, local_of(name), timeout_ms) > 0
}

/// The local descriptor if there is one already.
pub fn local_of(name: u32) -> i32 {
    locals().get(&name).map(|l| l.fd).unwrap_or(-1)
}

pub fn child_bootstrap_env() -> Option<String> {
    let g = SPECIAL_BOOT.load(Ordering::Relaxed);
    if g == 0 {
        None
    } else {
        Some(g.to_string())
    }
}

pub fn note_inherited_bootstrap() {
    if let Ok(s) = std::env::var("OBUNTU_MAC_SPECIAL_BOOTSTRAP") {
        if let Ok(v) = s.parse::<u64>() {
            SPECIAL_BOOT.store(v, Ordering::Relaxed);
        }
    }
}

pub fn prepare_child_fd() -> Option<i32> {
    note_inherited_bootstrap();
    let _ = ensure();
    let (a, b) = socketpair_nb()?;
    set_cloexec(a, false);
    // The broker adopts `b`. Clear nonblock on both so the child can do blocking RPCs.
    for fd in [a, b] {
        let fl = unsafe { fcntl(fd, 3) };
        if fl >= 0 {
            unsafe { fcntl(fd, 4, fl & !0x800) };
        }
    }
    match rpc(OP_ADOPT, &[], &[b]) {
        Ok((0, _, _)) => {
            unsafe { close(b) };
            Some(a)
        }
        _ => {
            unsafe {
                close(a);
                close(b);
            }
            None
        }
    }
}

pub fn allocate(right: i32) -> Result<u32, i32> {
    let mut body = Vec::new();
    put_i32(&mut body, right);
    let (rc, buf, fds) = rpc(OP_ALLOC, &body, &[])?;
    if rc != 0 {
        close_fds(&fds);
        return Err(rc);
    }
    let name = rd_u32(&buf, 0).ok_or(KERN_FAILURE)?;
    if let Some(fd) = fds.first().copied() {
        remember_notify(name, fd, right == MACH_PORT_RIGHT_PORT_SET);
        for f in fds.iter().skip(1) {
            if *f >= 0 {
                unsafe { close(*f) };
            }
        }
    }
    Ok(name)
}

pub fn insert_right(name: u32, poly: u32, disp: u32) -> i32 {
    let mut body = Vec::new();
    put_u32(&mut body, name);
    put_u32(&mut body, poly);
    put_u32(&mut body, disp);
    rpc(OP_INSERT, &body, &[]).map(|(rc, _, fds)| { close_fds(&fds); rc }).unwrap_or(KERN_FAILURE)
}

pub fn deallocate(name: u32) -> i32 {
    end_local(name);
    let mut body = Vec::new();
    put_u32(&mut body, name);
    let (rc, keep) = rpc(OP_DEALLOC, &body, &[])
        .map(|(rc, buf, _)| (rc, rd_u32(&buf, 0).unwrap_or(0) != 0))
        .unwrap_or((KERN_FAILURE, true));
    check_next_send(name);
    if rc == 0 && !keep {
        forget_notify(name);
    }
    rc
}

pub fn mod_refs(name: u32, right: i32, delta: i32) -> i32 {
    end_local(name);
    let mut body = Vec::new();
    put_u32(&mut body, name);
    put_i32(&mut body, right);
    put_i32(&mut body, delta);
    let (rc, keep) = rpc(OP_MOD_REFS, &body, &[])
        .map(|(rc, buf, _)| (rc, rd_u32(&buf, 0).unwrap_or(0) != 0))
        .unwrap_or((KERN_FAILURE, true));
    check_next_send(name);
    if rc == 0 && !keep {
        forget_notify(name);
    }
    rc
}

pub fn get_refs(name: u32, right: i32) -> Result<u32, i32> {
    let mut body = Vec::new();
    put_u32(&mut body, name);
    put_i32(&mut body, right);
    let (rc, buf, _) = rpc(OP_GET_REFS, &body, &[])?;
    if rc != 0 {
        return Err(rc);
    }
    rd_u32(&buf, 0).ok_or(KERN_FAILURE)
}

pub fn extract_right(name: u32, disp: u32) -> Result<(u32, u32), i32> {
    let mut body = Vec::new();
    put_u32(&mut body, name);
    put_u32(&mut body, disp);
    let (rc, buf, _) = rpc(OP_EXTRACT, &body, &[])?;
    if rc != 0 {
        return Err(rc);
    }
    Ok((rd_u32(&buf, 0).unwrap_or(name), rd_u32(&buf, 4).unwrap_or(disp)))
}

pub fn insert_member(member: u32, set: u32) -> i32 {
    end_local(member);
    let mut body = Vec::new();
    put_u32(&mut body, member);
    put_u32(&mut body, set);
    rpc(OP_INSERT_MEMBER, &body, &[]).map(|(rc, _, _)| rc).unwrap_or(KERN_FAILURE)
}

pub fn extract_member(member: u32, set: u32) -> i32 {
    let mut body = Vec::new();
    put_u32(&mut body, member);
    put_u32(&mut body, set);
    rpc(OP_EXTRACT_MEMBER, &body, &[]).map(|(rc, _, _)| rc).unwrap_or(KERN_FAILURE)
}

pub fn request_notification(name: u32, id: i32, sync: u32, notify: u32, disp: u32) -> i32 {
    let mut body = Vec::new();
    put_u32(&mut body, name);
    put_i32(&mut body, id);
    put_u32(&mut body, sync);
    put_u32(&mut body, notify);
    put_u32(&mut body, disp);
    rpc(OP_NOTIFY, &body, &[]).map(|(rc, _, _)| rc).unwrap_or(KERN_FAILURE)
}

pub fn check_in(service: &str) -> Result<u32, i32> {
    let mut body = Vec::new();
    put_u32(&mut body, service.len() as u32);
    body.extend_from_slice(service.as_bytes());
    let (rc, buf, fds) = rpc(OP_CHECK_IN, &body, &[])?;
    if rc != 0 {
        close_fds(&fds);
        trace(&format!("pid={} check_in({service:?}) -> err {rc}", unsafe { getpid() }));
        return Err(rc);
    }
    let name = rd_u32(&buf, 0).ok_or(KERN_FAILURE)?;
    if let Some(fd) = fds.first().copied() {
        remember_notify(name, fd, false);
    }
    trace(&format!("pid={} check_in({service:?}) -> port {name}", unsafe { getpid() }));
    Ok(name)
}

pub fn look_up(service: &str) -> Result<u32, i32> {
    let mut body = Vec::new();
    put_u32(&mut body, service.len() as u32);
    body.extend_from_slice(service.as_bytes());
    let (rc, buf, fds) = rpc(OP_LOOK_UP, &body, &[])?;
    close_fds(&fds);
    if rc != 0 {
        trace(&format!("pid={} look_up({service:?}) -> err {rc}", unsafe { getpid() }));
        return Err(rc);
    }
    let name = rd_u32(&buf, 0).ok_or(KERN_FAILURE)?;
    trace(&format!("pid={} look_up({service:?}) -> port {name}", unsafe { getpid() }));
    Ok(name)
}

pub fn register_service(service: &str, port: u32) -> i32 {
    let mut body = Vec::new();
    put_u32(&mut body, service.len() as u32);
    body.extend_from_slice(service.as_bytes());
    put_u32(&mut body, port);
    let rc = rpc(OP_REGISTER, &body, &[]).map(|(rc, _, _)| rc).unwrap_or(KERN_FAILURE);
    trace(&format!("pid={} register_service({service:?}, {port}) -> {rc}", unsafe { getpid() }));
    rc
}

pub fn create_service(service: &str) -> Result<u32, i32> {
    let mut body = Vec::new();
    put_u32(&mut body, service.len() as u32);
    body.extend_from_slice(service.as_bytes());
    let (rc, buf, _) = rpc(OP_CREATE_SVC, &body, &[])?;
    if rc != 0 {
        trace(&format!("pid={} create_service({service:?}) -> err {rc}", unsafe { getpid() }));
        return Err(rc);
    }
    let name = rd_u32(&buf, 0).ok_or(KERN_FAILURE)?;
    trace(&format!("pid={} create_service({service:?}) -> port {name}", unsafe { getpid() }));
    Ok(name)
}

pub fn get_special(which: i32) -> Result<u32, i32> {
    let mut body = Vec::new();
    put_i32(&mut body, which);
    let (rc, buf, _) = rpc(OP_GET_SPECIAL, &body, &[])?;
    if rc != 0 {
        return Err(rc);
    }
    rd_u32(&buf, 0).ok_or(KERN_FAILURE)
}

pub fn set_special(which: i32, port: u32) -> i32 {
    let mut body = Vec::new();
    put_i32(&mut body, which);
    put_u32(&mut body, port);
    match rpc(OP_SET_SPECIAL, &body, &[]) {
        Ok((0, buf, _)) => {
            if buf.len() >= 8 {
                let g = u64::from_le_bytes(buf[0..8].try_into().unwrap());
                if which == TASK_BOOTSTRAP_PORT {
                    SPECIAL_BOOT.store(g, Ordering::Relaxed);
                    if port != 0 {
                        BOOT_NAME.store(port, Ordering::Release);
                    }
                }
            }
            0
        }
        Ok((rc, _, _)) => rc,
        Err(e) => e,
    }
}

pub fn attach_file(port: u32, fd: i32) -> i32 {
    let mut body = Vec::new();
    put_u32(&mut body, port);
    let d = unsafe { dup(fd) };
    if d < 0 {
        return KERN_FAILURE;
    }
    let rc = rpc(OP_ATTACH_FD, &body, &[d]).map(|(rc, _, _)| rc).unwrap_or(KERN_FAILURE);
    unsafe { close(d) };
    rc
}

pub fn take_file(port: u32) -> i32 {
    let mut body = Vec::new();
    put_u32(&mut body, port);
    match rpc(OP_TAKE_FD, &body, &[]) {
        Ok((0, _, fds)) => fds.first().copied().unwrap_or(-1),
        _ => -1,
    }
}

pub fn peek(name: u32) -> Result<(u32, i32, u32), i32> {
    if let Some(l) = locals().get(&name) {
        if let Some(m) = l.queue.front() {
            return Ok((l.queue.len() as u32, rd_u32(m, 20).unwrap_or(0) as i32, m.len() as u32));
        }
    }
    let mut body = Vec::new();
    put_u32(&mut body, name);
    let (rc, buf, _) = rpc(OP_PEEK, &body, &[])?;
    if rc != 0 {
        return Err(rc);
    }
    Ok((rd_u32(&buf, 0).unwrap_or(0), rd_u32(&buf, 4).unwrap_or(0) as i32, rd_u32(&buf, 8).unwrap_or(0)))
}

pub fn strerror_bootstrap(err: i32) -> &'static [u8] {
    match err {
        0 => b"success\0",
        BOOTSTRAP_NOT_PRIVILEGED => b"permission denied\0",
        BOOTSTRAP_NAME_IN_USE => b"name in use\0",
        BOOTSTRAP_UNKNOWN_SERVICE => b"unknown service\0",
        BOOTSTRAP_SERVICE_ACTIVE => b"service active\0",
        BOOTSTRAP_NO_MEMORY => b"no memory\0",
        _ => b"bootstrap error\0",
    }
}

pub fn mach_msg(header: *mut u8, option: i32, send_size: u32, rcv_size: u32, rcv_name: u32, timeout: u32, _notify: u32) -> i32 {
    if header.is_null() {
        return MACH_SEND_INVALID_DATA;
    }
    if option & MACH_SEND_MSG != 0 {
        let rc = do_send(header, send_size);
        if rc != 0 {
            return rc;
        }
    }
    if option & MACH_RCV_MSG != 0 {
        return do_recv(header, rcv_size, rcv_name, option, timeout);
    }
    MACH_MSG_SUCCESS
}

fn do_send(header: *mut u8, send_size: u32) -> i32 {
    crate::telemetry::inc_ipc_send();
    let hinted = if send_size > 0 {
        send_size as usize
    } else {
        unsafe { rd_u32(std::slice::from_raw_parts(header, 8), 4).unwrap_or(0) as usize }
    };
    if hinted < 24 || hinted > MAX_INLINE {
        return MACH_SEND_INVALID_HEADER;
    }
    // `send_size` is the number of bytes to send. msgh_size is sometimes the
    // receive-buffer capacity of a combined send/receive call, so trust send_size.
    let mut bytes = unsafe { std::slice::from_raw_parts(header, hinted) }.to_vec();
    bytes[4..8].copy_from_slice(&(hinted as u32).to_le_bytes());
    let descs = match descriptors(&bytes) {
        Ok(d) => d,
        Err(e) => {
            if std::env::var_os("OBUNTU_MAC_IPC").is_some() {
                let bits = rd_u32(&bytes, 0).unwrap_or(0);
                eprintln!("ipc send header rejected {e:#x} bits={bits:#x} len={}", bytes.len());
            }
            return e;
        }
    };
    let mut fds = Vec::new();
    let mut deallocs = Vec::new();
    let mut moved_recv = Vec::new();
    for d in &descs {
        match d {
            RawDesc::Ool { addr, size, dealloc, .. } => {
                match copy_memfd(*addr, *size) {
                    Ok(fd) => fds.push(fd),
                    Err(e) => {
                        close_fds(&fds);
                        return e;
                    }
                }
                if *dealloc && *size > 0 {
                    deallocs.push((*addr, *size));
                }
            }
            RawDesc::Port { name, disp, .. } => {
                if *disp == MACH_MSG_TYPE_MOVE_RECEIVE && *name != 0 {
                    moved_recv.push(*name);
                }
            }
        }
    }
    let bits = rd_u32(&bytes, 0).unwrap_or(0);
    let local_disp = (bits >> 8) & 0xff;
    let local_name = rd_u32(&bytes, 12).unwrap_or(0);
    if local_disp == MACH_MSG_TYPE_MOVE_RECEIVE && local_name != 0 {
        moved_recv.push(local_name);
    }
    let mut body = Vec::new();
    put_u32(&mut body, 0);
    put_u32(&mut body, 0);
    put_u32(&mut body, bytes.len() as u32);
    body.extend_from_slice(&bytes);
    for n in &moved_recv {
        end_local(*n);
    }
    if let Some(rc) = send_local(&bytes) {
        return rc;
    }
    let own = if fds.is_empty() { may_post(&bytes) } else { None };
    let rc = if let Some(own) = own {
        post(&body[8..], own)
    } else {
        match rpc(OP_SEND, &body, &fds) {
            Ok((rc, reply, extra)) => {
                close_fds(&extra);
                let own = rd_u32(&reply, 0).unwrap_or(0);
                if let Some(p) = POSTS.lock().unwrap_or_else(|e| e.into_inner()).get_mut(&rd_u32(&bytes, 8).unwrap_or(0)) {
                    p.own = own;
                }
                rc
            }
            Err(e) => e,
        }
    };
    close_fds(&fds);
    if rc != 0 {
        check_next_send(rd_u32(&bytes, 8).unwrap_or(0));
    }
    if crate::telemetry::trace_ipc() || std::env::var_os("OBUNTU_MAC_IPC_ALL").is_some() {
        let bits = rd_u32(&bytes, 0).unwrap_or(0);
        let remote = rd_u32(&bytes, 8).unwrap_or(0);
        let id = rd_u32(&bytes, 20).unwrap_or(0);
        eprintln!("ipc_send pid={} remote={remote} id={id:#x} bits={bits:#x} len={} rc={rc:#x}", unsafe { getpid() }, bytes.len());
    }
    if rc != 0 && std::env::var_os("OBUNTU_MAC_IPC").is_some() {
        let bits = rd_u32(&bytes, 0).unwrap_or(0);
        let remote = rd_u32(&bytes, 8).unwrap_or(0);
        let hex: String = bytes.iter().take(64).map(|b| format!("{b:02x}")).collect::<Vec<_>>().join(" ");
        eprintln!("ipc send pid={} rc={rc:#x} bits={bits:#x} remote={remote} len={} {hex}", unsafe { getpid() }, bytes.len());
    }
    if rc == 0 {
        for (addr, size) in deallocs {
            unsafe { munmap(addr as *mut u8, size as usize) };
        }
        for n in moved_recv {
            forget_notify(n);
        }
    }
    rc
}

fn do_recv(header: *mut u8, rcv_size: u32, rcv_name: u32, option: i32, timeout: u32) -> i32 {
    let nfd = notify_fd(rcv_name);
    let limited = option & MACH_RCV_TIMEOUT != 0;
    let deadline = if limited { Some(Instant::now() + Duration::from_millis(timeout as u64)) } else { None };
    let mut spurious = false;
    loop {
        // The eventfd is readable whenever a message is queued (or the port died), so an
        // empty queue needs no round trip to the broker.
        let got = if let Some(m) = take_local(rcv_name, rcv_size) {
            m
        } else if nfd >= 0 && surely_empty(rcv_name, nfd) { RecvOut::Empty } else { rpc_recv(rcv_name, rcv_size) };
        match got {
            RecvOut::Msg { bytes, ools, recv, sender_pid } => {
                if bytes.len() + 8 > rcv_size as usize {
                    return MACH_RCV_TOO_LARGE;
                }
                unsafe {
                    std::ptr::copy_nonoverlapping(bytes.as_ptr(), header, bytes.len());
                }
                for (off, size, fd) in ools {
                    if size > 0 && fd >= 0 {
                        let mapped = unsafe { mmap(std::ptr::null_mut(), size as usize, PROT_RW, MAP_PRIVATE, fd, 0) };
                        unsafe { close(fd) };
                        if mapped as isize != -1 && (off as usize) + 12 <= rcv_size as usize {
                            unsafe {
                                std::ptr::copy_nonoverlapping((mapped as u64).to_le_bytes().as_ptr(), header.add(off as usize), 8);
                                // XNU marks received OOL descriptors deallocate=1 so mach_msg_destroy unmaps them.
                                *header.add(off as usize + 8) = 1;
                            }
                        }
                    } else if fd >= 0 {
                        unsafe { close(fd) };
                    }
                }
                if !recv.is_empty() {
                    // A port posted to as someone else's may be this process's now.
                    POSTS.lock().unwrap_or_else(|e| e.into_inner()).clear();
                }
                for (name, fd) in recv {
                    remember_notify(name, fd, false);
                }
                // Write Mach message trailer honoring MACH_RCV_TRAILER_ELEMENTS(option):
                // 0=NULL(8), 1=SEQNO(12), 2=SENDER(20), >=3=AUDIT(52).
                let avail = (rcv_size as usize).saturating_sub(bytes.len());
                let elems = ((option as u32) >> 24) & 0x0f;
                let want: usize = match elems {
                    0 => 8,
                    1 => 12,
                    2 => 20,
                    _ => 52,
                };
                let tsz = want.min(avail);
                if tsz >= 8 {
                    let uid = unsafe { getuid() };
                    let pid = if sender_pid != 0 { sender_pid } else { unsafe { getpid() as u32 } };
                    let mut tr = [0u8; 52];
                    tr[0..4].copy_from_slice(&0u32.to_le_bytes());          // msgh_trailer_type = FORMAT_0
                    tr[4..8].copy_from_slice(&(tsz as u32).to_le_bytes()); // msgh_trailer_size
                    tr[8..12].copy_from_slice(&0u32.to_le_bytes());         // msgh_seqno
                    tr[12..16].copy_from_slice(&uid.to_le_bytes());         // msgh_sender[0] = euid
                    tr[16..20].copy_from_slice(&uid.to_le_bytes());         // msgh_sender[1] = egid
                    // audit_token_t: [auid, euid, egid, ruid, rgid, pid, asid, pidversion]
                    let audit: [u32; 8] = [uid, uid, uid, uid, uid, pid, pid, 1];
                    for (i, w) in audit.iter().enumerate() {
                        tr[20 + i * 4..24 + i * 4].copy_from_slice(&w.to_le_bytes());
                    }
                    unsafe { std::ptr::copy_nonoverlapping(tr.as_ptr(), header.add(bytes.len()), tsz) };
                }
                if elems >= 3 {
                    let hex: String = bytes.iter().take(48).map(|b| format!("{b:02x}")).collect::<Vec<_>>().join(" ");
                    if std::env::var_os("OBUNTU_MAC_IPC_DUMP").is_some() {
                        let ascii: String = bytes.iter().skip(24).map(|&b| if (0x20..0x7f).contains(&b) { b as char } else { '.' }).collect();
                        trace(&format!(
                            "pid={} recv port={rcv_name} len={} sender_pid={sender_pid} id={:#x} ascii=[{ascii}]",
                            unsafe { getpid() },
                            bytes.len(),
                            rd_u32(&bytes, 20).unwrap_or(0)
                        ));
                    } else {
                        trace(&format!(
                            "pid={} recv port={rcv_name} len={} avail={avail} tsz={tsz} sender_pid={sender_pid} id={:#x} bytes=[{hex}]",
                            unsafe { getpid() },
                            bytes.len(),
                            rd_u32(&bytes, 20).unwrap_or(0)
                        ));
                    }
                }
                return MACH_MSG_SUCCESS;
            }
            RecvOut::TooLarge(need) => {
                if option & MACH_RCV_LARGE != 0 && !header.is_null() && rcv_size >= 8 {
                    unsafe { std::ptr::copy_nonoverlapping(need.to_le_bytes().as_ptr(), header.add(4), 4) };
                }
                return MACH_RCV_TOO_LARGE;
            }
            RecvOut::Empty => {
                if nfd >= 0 && poll_one(nfd, 0) > 0 && !spurious {
                    // A new message (or port death) arrived right after OP_RECV checked the queue.
                    spurious = true;
                    continue;
                }
                spurious = false;
                let wait = match deadline {
                    None => -1,
                    Some(dl) => {
                        let now = Instant::now();
                        if now >= dl {
                            return MACH_RCV_TIMED_OUT;
                        }
                        (dl - now).as_millis().min(i32::MAX as u128) as i32
                    }
                };
                if nfd >= 0 {
                    if poll_either(nfd, local_of(rcv_name), wait) == 0 {
                        return MACH_RCV_TIMED_OUT;
                    }
                } else if wait == 0 {
                    return MACH_RCV_TIMED_OUT;
                } else {
                    let step = if wait < 0 { 20 } else { wait.min(20) };
                    std::thread::sleep(Duration::from_millis(step as u64));
                    if wait >= 0 && Instant::now() >= deadline.unwrap_or_else(Instant::now) {
                        return MACH_RCV_TIMED_OUT;
                    }
                }
            }
            RecvOut::Err(e) => return e,
        }
    }
}

enum RecvOut {
    Msg { bytes: Vec<u8>, ools: Vec<(u32, u32, i32)>, recv: Vec<(u32, i32)>, sender_pid: u32 },
    TooLarge(u32),
    Empty,
    Err(i32),
}

pub fn create_mem_entry(fd: i32, size: u64, max_prot: i32) -> Result<u32, i32> {
    let mut body = Vec::new();
    put_u64(&mut body, size);
    put_i32(&mut body, max_prot);
    let (rc, buf, fds) = rpc(OP_MAKE_MEM_PORT, &body, &[fd])?;
    close_fds(&fds);
    if rc != 0 {
        return Err(rc);
    }
    rd_u32(&buf, 0).ok_or(KERN_FAILURE)
}

pub fn get_mem_entry(name: u32) -> Result<(i32, u64, i32), i32> {
    if !is_ipc_name(name) {
        return Err(KERN_INVALID_NAME);
    }
    let mut body = Vec::new();
    put_u32(&mut body, name);
    let (rc, buf, fds) = rpc(OP_GET_MEM_PORT, &body, &[])?;
    if rc != 0 {
        close_fds(&fds);
        return Err(rc);
    }
    let fd = fds.first().copied().unwrap_or(-1);
    for f in fds.iter().skip(1) {
        if *f >= 0 { unsafe { close(*f) }; }
    }
    if fd < 0 || buf.len() < 12 {
        if fd >= 0 { unsafe { close(fd) }; }
        return Err(KERN_FAILURE);
    }
    let size = u64::from_le_bytes(buf[0..8].try_into().unwrap());
    let max_prot = i32::from_le_bytes(buf[8..12].try_into().unwrap());
    Ok((fd, size, max_prot))
}

fn rpc_recv(name: u32, rcv_size: u32) -> RecvOut {
    let mut body = Vec::new();
    put_u32(&mut body, name);
    put_u32(&mut body, rcv_size);
    let (rc, buf, fds) = match rpc(OP_RECV, &body, &[]) {
        Ok(v) => v,
        Err(e) => return RecvOut::Err(e),
    };
    if rc == MACH_RCV_TIMED_OUT {
        close_fds(&fds);
        return RecvOut::Empty;
    }
    if rc == MACH_RCV_TOO_LARGE {
        close_fds(&fds);
        return RecvOut::TooLarge(rd_u32(&buf, 0).unwrap_or(rcv_size.saturating_add(64)));
    }
    if rc != 0 {
        close_fds(&fds);
        return RecvOut::Err(rc);
    }
    let mut r = R::new(&buf);
    let Some(msg) = r.bytes() else {
        close_fds(&fds);
        return RecvOut::Err(KERN_FAILURE);
    };
    let msg = msg.to_vec();
    let ool_n = r.u32().unwrap_or(0) as usize;
    let mut ools = Vec::new();
    for i in 0..ool_n {
        let off = r.u32().unwrap_or(0);
        let size = r.u32().unwrap_or(0);
        let fd = fds.get(i).copied().unwrap_or(-1);
        ools.push((off, size, fd));
    }
    let recv_n = r.u32().unwrap_or(0) as usize;
    let mut recvs = Vec::new();
    for i in 0..recv_n {
        let name = r.u32().unwrap_or(0);
        let fd = fds.get(ool_n + i).copied().unwrap_or(-1);
        recvs.push((name, fd));
    }
    let sender_pid = r.u32().unwrap_or(0);
    RecvOut::Msg { bytes: msg, ools, recv: recvs, sender_pid }
}

/// True only when the kernel says `fd` is open and not readable. A descriptor closed by
/// another thread (its port was destroyed) is not "empty": the broker has the real answer.
/// Nor is a queue this process itself has posted to, until that is confirmed; a port set
/// may hold any of those.
fn surely_empty(name: u32, fd: i32) -> bool {
    let own = UNCONFIRMED.read().unwrap_or_else(|e| e.into_inner());
    if own.contains(&name) || (!own.is_empty() && notify_of(name).is_some_and(|n| n.is_set)) {
        return false;
    }
    drop(own);
    let mut p = PollFd { fd, events: POLLIN, revents: 0 };
    unsafe { poll(&mut p, 1, 0) == 0 }
}

/// Wait for either descriptor; a negative one is ignored. 0 means the time is up, and
/// only that: a signal that cuts the wait short gives -1.
fn poll_either(a: i32, b: i32, timeout: i32) -> i32 {
    let mut p = [a, b].map(|fd| PollFd { fd, events: POLLIN, revents: 0 });
    let n = unsafe { poll(p.as_mut_ptr(), 2, timeout) };
    if n < 0 {
        return -1;
    }
    i32::from(n > 0 && p.iter().any(|p| p.revents & (POLLIN | POLLHUP | POLLERR) != 0))
}

fn poll_one(fd: i32, timeout: i32) -> i32 {
    let mut p = PollFd { fd, events: POLLIN, revents: 0 };
    let n = unsafe { poll(&mut p, 1, timeout) };
    if n > 0 && p.revents & (POLLIN | POLLHUP | POLLERR) != 0 {
        1
    } else {
        0
    }
}

pub fn mach_msg_destroy(header: *mut u8) {
    if header.is_null() {
        return;
    }
    let size = unsafe { rd_u32(std::slice::from_raw_parts(header, 8), 4).unwrap_or(0) } as usize;
    if size < 24 || size > MAX_INLINE {
        return;
    }
    let bytes = unsafe { std::slice::from_raw_parts(header, size) };
    let bits = rd_u32(bytes, 0).unwrap_or(0);
    let remote = rd_u32(bytes, 8).unwrap_or(0);
    let remote_disp = bits & 0xff;
    release_destroyed(remote, remote_disp);
    if let Ok(descs) = descriptors(bytes) {
        for d in descs {
            match d {
                RawDesc::Port { name, disp, .. } => release_destroyed(name, disp),
                RawDesc::Ool { addr, size, dealloc, .. } => {
                    if dealloc && addr != 0 && size > 0 {
                        unsafe { munmap(addr as *mut u8, size as usize) };
                    }
                }
            }
        }
    }
}

fn release_destroyed(name: u32, disp: u32) {
    if name == 0 || name < NAME_BASE {
        return;
    }
    match disp {
        MACH_MSG_TYPE_MOVE_RECEIVE => {
            mod_refs(name, MACH_PORT_RIGHT_RECEIVE, -1);
        }
        MACH_MSG_TYPE_MOVE_SEND | MACH_MSG_TYPE_MOVE_SEND_ONCE => {
            let _ = deallocate(name);
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn svc_name(tag: &str) -> String {
        let mut b = [0u8; 4];
        if let Ok(mut f) = std::fs::File::open("/dev/urandom") {
            use std::io::Read;
            let _ = f.read_exact(&mut b);
        }
        format!("obuntu.mac.{tag}.{}.{}", unsafe { getpid() }, u32::from_le_bytes(b))
    }

    /// Every name is found through the index exactly where a full search finds it.
    fn check_index(st: &State) {
        for t in st.tasks.values() {
            let mut want: HashMap<u64, Vec<u32>> = HashMap::new();
            for (name, r) in &t.names.map {
                if r.port != 0 {
                    want.entry(r.port).or_default().push(*name);
                }
            }
            let mut have = t.names.by_port.clone();
            want.values_mut().chain(have.values_mut()).for_each(|v| v.sort());
            assert_eq!(want, have);
        }
    }

    #[test]
    fn names_stay_indexed_by_port() {
        let mut st = State::new();
        let (a, b) = (st.alloc_task(), st.alloc_task());
        let mut seed = 7u32;
        let mut rnd = |n: u32| {
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12345);
            (seed >> 16) % n
        };
        for i in 0..4000 {
            let (from, to) = if rnd(2) == 0 { (a, b) } else { (b, a) };
            let mut names: Vec<u32> = st.tasks[&from].names.keys().copied().collect();
            names.sort();
            let pick = if names.is_empty() { 0 } else { names[rnd(names.len() as u32) as usize] };
            match rnd(7) {
                0 | 1 => {
                    let port = st.make_port(Owner::None);
                    let (_, fd) = give_recv(&mut st, from, port).expect("receive right");
                    unsafe { close(fd) };
                }
                2 => {
                    b_insert_right(&mut st, from, pick, pick, MACH_MSG_TYPE_MAKE_SEND);
                }
                3 => {
                    // A right under a name the task chose itself.
                    b_insert_right(&mut st, from, 0x7000_0000 + rnd(40), pick, MACH_MSG_TYPE_MAKE_SEND_ONCE);
                }
                4 | 5 => {
                    let disp = [MACH_MSG_TYPE_COPY_SEND, MACH_MSG_TYPE_MOVE_SEND, MACH_MSG_TYPE_MAKE_SEND_ONCE, MACH_MSG_TYPE_MOVE_RECEIVE][rnd(4) as usize];
                    if let Ok(Some(h)) = take_deliver(&mut st, from, pick, disp) {
                        if let Ok((_, _, fd)) = install_hold(&mut st, to, h) {
                            close_fds(&[fd]);
                        }
                    }
                }
                _ => destroy_name(&mut st, from, pick),
            }
            if i % 50 == 0 {
                check_index(&st);
            }
        }
        check_index(&st);
        drop_task(&mut st, a);
        drop_task(&mut st, b);
        assert!(st.tasks.is_empty());
    }

    #[test]
    fn a_receive_sees_messages_queues_and_dead_ports() {
        let recv = allocate(MACH_PORT_RIGHT_RECEIVE).expect("receive right");
        assert_eq!(insert_right(recv, recv, MACH_MSG_TYPE_MAKE_SEND), 0);
        let set = allocate(MACH_PORT_RIGHT_PORT_SET).expect("port set");
        assert_eq!(insert_member(recv, set), 0);
        let mut buf = vec![0u8; 256];
        let mut get = |from: u32, ms: u32| {
            let rc = mach_msg(buf.as_mut_ptr(), MACH_RCV_MSG | MACH_RCV_TIMEOUT, 0, 256, from, ms, 0);
            (rc, i32::from_le_bytes(buf[20..24].try_into().unwrap()))
        };
        let put = |id: i32| {
            let mut m = [0u8; 28];
            m[0..4].copy_from_slice(&MACH_MSG_TYPE_COPY_SEND.to_le_bytes());
            m[4..8].copy_from_slice(&28u32.to_le_bytes());
            m[8..12].copy_from_slice(&recv.to_le_bytes());
            m[20..24].copy_from_slice(&id.to_le_bytes());
            assert_eq!(mach_msg(m.as_mut_ptr(), MACH_SEND_MSG, 28, 0, 0, 0, 0), 0);
        };
        assert_eq!(get(recv, 0).0, MACH_RCV_TIMED_OUT);
        assert_eq!((ready_mach_port(recv), ready_mach_port(set)), ((0, false), (0, true)));
        for id in 1..=3 {
            put(id);
        }
        assert_eq!((ready_mach_port(recv), ready_mach_port(set)), ((recv, false), (recv, true)));
        assert_eq!((get(recv, 0), get(set, 0), get(recv, 0)), ((0, 1), (0, 2), (0, 3)));
        assert_eq!((get(recv, 0).0, get(set, 0).0), (MACH_RCV_TIMED_OUT, MACH_RCV_TIMED_OUT));
        assert_eq!((ready_mach_port(recv), ready_mach_port(set)), ((0, false), (0, true)));
        // One that is already waiting wakes for a message from another thread.
        std::thread::scope(|s| {
            s.spawn(|| {
                std::thread::sleep(Duration::from_millis(50));
                put(4);
            });
            assert_eq!(get(recv, 5000), (0, 4));
        });
        assert_eq!(mod_refs(recv, MACH_PORT_RIGHT_RECEIVE, -1), 0);
        let rc = get(recv, 1000).0;
        assert!(rc != 0 && rc != MACH_RCV_TIMED_OUT, "a destroyed port is an error, not a timeout: {rc:#x}");
    }

    #[test]
    fn posted_messages_keep_order_and_report_dead_and_full_ports() {
        let recv = allocate(MACH_PORT_RIGHT_RECEIVE).expect("receive right");
        assert_eq!(insert_right(recv, recv, MACH_MSG_TYPE_MAKE_SEND), 0);
        let send = |id: i32, len: usize| {
            let mut m = vec![id as u8; len];
            m[..24].fill(0);
            m[0..4].copy_from_slice(&MACH_MSG_TYPE_COPY_SEND.to_le_bytes());
            m[4..8].copy_from_slice(&(len as u32).to_le_bytes());
            m[8..12].copy_from_slice(&recv.to_le_bytes());
            m[20..24].copy_from_slice(&id.to_le_bytes());
            mach_msg(m.as_mut_ptr(), MACH_SEND_MSG, len as u32, 0, 0, 0, 0)
        };
        let mut buf = vec![0u8; 64 << 10];
        let mut get = || {
            let rc = mach_msg(buf.as_mut_ptr(), MACH_RCV_MSG | MACH_RCV_TIMEOUT, 0, 64 << 10, recv, 0, 0);
            let len = rd_u32(&buf, 4).unwrap() as usize;
            (rc, rd_u32(&buf, 20).unwrap() as i32, len, buf[len - 1])
        };
        // Small and large, so posted and waited-for messages mix.
        let len = |i: i32| if i % 5 == 0 { 20_000 } else { 28 + i as usize };
        for i in 1..=200 {
            assert_eq!(send(i, len(i)), 0);
        }
        for i in 1..=200 {
            assert_eq!(get(), (0, i, len(i), i as u8));
        }
        assert_eq!(get().0, MACH_RCV_TIMED_OUT);
        // A full queue is reported soon after the limit, and nothing accepted is lost.
        assert_eq!(set_qlimit(recv, 5), 0);
        let accepted = (0..1000).take_while(|i| send(*i, 28) == 0).count();
        assert!((5..5 + POST_CHECK as usize).contains(&accepted), "{accepted}");
        assert_ne!(send(0, 28), 0, "and it stays reported");
        assert_eq!((0..1000).take_while(|_| get().0 == 0).count(), accepted);
        assert_eq!(send(1, 28), 0);
        // So is a port whose receiver has gone.
        assert_eq!(mod_refs(recv, MACH_PORT_RIGHT_RECEIVE, -1), 0);
        assert_eq!(send(1, 28), MACH_SEND_INVALID_DEST);
    }

    #[test]
    fn messages_to_itself_keep_order_when_the_port_stops_being_local() {
        let recv = allocate(MACH_PORT_RIGHT_RECEIVE).expect("receive right");
        assert_eq!(insert_right(recv, recv, MACH_MSG_TYPE_MAKE_SEND), 0);
        assert!(local_fd(recv) >= 0);
        let send = |id: i32, reply: u32| {
            let mut m = [0u8; 28];
            let bits = MACH_MSG_TYPE_COPY_SEND | if reply != 0 { MACH_MSG_TYPE_MAKE_SEND_ONCE << 8 } else { 0 };
            m[0..4].copy_from_slice(&bits.to_le_bytes());
            m[4..8].copy_from_slice(&28u32.to_le_bytes());
            m[8..12].copy_from_slice(&recv.to_le_bytes());
            m[12..16].copy_from_slice(&reply.to_le_bytes());
            m[20..24].copy_from_slice(&id.to_le_bytes());
            mach_msg(m.as_mut_ptr(), MACH_SEND_MSG, 28, 0, 0, 0, 0)
        };
        let queued = || locals().get(&recv).map(|l| l.queue.len());
        let mut buf = [0u8; 256];
        let mut get = |ms: u32| {
            let rc = mach_msg(buf.as_mut_ptr(), MACH_RCV_MSG | MACH_RCV_TIMEOUT, 0, 256, recv, ms, 0);
            (rc, rd_u32(&buf, 20).unwrap() as i32, rd_u32(&buf, 12).unwrap())
        };
        assert_eq!((send(1, 0), queued(), peek(recv)), (0, Some(1), Ok((1, 1, 28))));
        assert_eq!((ready_mach_port(recv), wait_notify(recv, 0)), ((recv, false), true));
        assert_eq!((get(0), queued()), ((0, 1, recv), Some(0)));
        assert_eq!((ready_mach_port(recv), get(0).0), ((0, false), MACH_RCV_TIMED_OUT));
        // A receiver that is already waiting wakes.
        std::thread::scope(|s| {
            s.spawn(|| {
                std::thread::sleep(Duration::from_millis(50));
                assert_eq!(send(2, 0), 0);
            });
            assert_eq!(get(5000), (0, 2, recv));
        });
        // The limit the app sets holds here too.
        assert_eq!(set_qlimit(recv, 1), 0);
        assert_eq!((send(3, 0), send(4, 0)), (0, MACH_SEND_TIMED_OUT));
        assert_eq!(set_qlimit(recv, 100), 0);
        // One with a reply port needs the broker: it must not overtake what is queued.
        assert_eq!((send(5, 0), send(6, recv), queued(), send(7, 0), queued()), (0, 0, Some(0), 0, Some(0)));
        for id in [3, 5, 6, 7] {
            assert_eq!(get(1000), (0, id, recv));
        }
        assert_eq!(mod_refs(recv, MACH_PORT_RIGHT_RECEIVE, -1), 0);
        assert_eq!(local_of(recv), -1);
    }

    #[test]
    fn a_signal_does_not_end_a_receive_early() {
        extern "C" {
            fn signal(sig: i32, f: extern "C" fn(i32)) -> usize;
            fn siginterrupt(sig: i32, on: i32) -> i32;
            fn pthread_kill(t: u64, sig: i32) -> i32;
            fn pthread_self() -> u64;
        }
        extern "C" fn nothing(_: i32) {}
        let recv = allocate(MACH_PORT_RIGHT_RECEIVE).expect("receive right");
        assert_eq!(insert_right(recv, recv, MACH_MSG_TYPE_MAKE_SEND), 0);
        const SIGWINCH: i32 = 28;
        unsafe {
            signal(SIGWINCH, nothing);
            siginterrupt(SIGWINCH, 1);
        }
        let me = unsafe { pthread_self() };
        std::thread::scope(|s| {
            s.spawn(move || {
                for _ in 0..3 {
                    std::thread::sleep(Duration::from_millis(40));
                    unsafe { pthread_kill(me, SIGWINCH) };
                }
                std::thread::sleep(Duration::from_millis(40));
                let mut m = [0u8; 28];
                m[0..4].copy_from_slice(&MACH_MSG_TYPE_COPY_SEND.to_le_bytes());
                m[4..8].copy_from_slice(&28u32.to_le_bytes());
                m[8..12].copy_from_slice(&recv.to_le_bytes());
                assert_eq!(mach_msg(m.as_mut_ptr(), MACH_SEND_MSG, 28, 0, 0, 0, 0), 0);
            });
            let mut buf = [0u8; 256];
            assert_eq!(mach_msg(buf.as_mut_ptr(), MACH_RCV_MSG, 0, 256, recv, 0, 0), 0);
        });
        assert_eq!(mod_refs(recv, MACH_PORT_RIGHT_RECEIVE, -1), 0);
    }

    #[test]
    fn whoever_waits_for_a_reply_hears_when_it_will_never_come() {
        let mut st = State::new();
        let (asks, answers) = (st.alloc_task(), st.alloc_task());
        let reply = st.make_port(Owner::None);
        let (name, fd) = give_recv(&mut st, asks, reply).expect("receive right");
        let mut give = |st: &mut State| {
            let h = take_deliver(st, asks, name, MACH_MSG_TYPE_MAKE_SEND_ONCE).unwrap().expect("send-once right");
            install_hold(st, answers, h).expect("name").0
        };
        let ids = |st: &mut State| -> Vec<u32> {
            std::iter::from_fn(|| dequeue_port(st, reply)).map(|m| rd_u32(&m.bytes, 20).unwrap()).collect()
        };
        let once = give(&mut st);
        assert_eq!((dealloc_one(&mut st, answers, once), ids(&mut st)), (0, vec![71]));
        // Handed on, then thrown away with the message it was in.
        let once = give(&mut st);
        let h = take_deliver(&mut st, answers, once, MACH_MSG_TYPE_MOVE_SEND_ONCE).unwrap().expect("hold");
        assert_eq!(ids(&mut st), []);
        release_hold(&mut st, h);
        assert_eq!(ids(&mut st), [71]);
        // The process that should have answered exits.
        give(&mut st);
        give(&mut st);
        drop_task(&mut st, answers);
        assert_eq!((ids(&mut st), st.ports[&reply].once_total), (vec![71, 71], 0));
        unsafe { close(fd) };
    }

    #[test]
    fn frames_in_one_read_keep_their_own_descriptors() {
        let (a, b) = socketpair_nb().expect("socketpair");
        let (mut tx, mut rx) = (Sock::new(a), Sock::new(b));
        let (r, w) = notify_pair().expect("eventfd");
        assert!(tx.send_frame(b"plain", &[]) && tx.send_frame(b"one", &[r]) && tx.send_frame(b"two", &[r, w]) && tx.send_frame(b"end", &[]));
        let got: Vec<(Vec<u8>, usize)> = (0..4)
            .map(|_| {
                let (p, fds) = rx.recv_frame().expect("frame");
                close_fds(&fds);
                (p, fds.len())
            })
            .collect();
        assert_eq!(got, [(b"plain".to_vec(), 0), (b"one".to_vec(), 1), (b"two".to_vec(), 2), (b"end".to_vec(), 0)]);
        close_fds(&[a, b, r, w]);
    }

    #[test]
    fn bootstrap_and_same_task_message() {
        let name = svc_name("same");
        let send = create_service(&name).expect("create_service");
        let recv = check_in(&name).expect("check_in");
        let mut msg = vec![0u8; 32];
        let bits = MACH_MSG_TYPE_COPY_SEND;
        msg[0..4].copy_from_slice(&bits.to_le_bytes());
        msg[4..8].copy_from_slice(&32u32.to_le_bytes());
        msg[8..12].copy_from_slice(&send.to_le_bytes());
        msg[20..24].copy_from_slice(&42i32.to_le_bytes());
        msg[24..28].copy_from_slice(&0x1122_3344u32.to_le_bytes());
        let rc = mach_msg(msg.as_mut_ptr(), MACH_SEND_MSG, 32, 0, 0, 0, 0);
        assert_eq!(rc, 0, "send");
        let mut buf = vec![0u8; 256];
        let rc = mach_msg(buf.as_mut_ptr(), MACH_RCV_MSG | MACH_RCV_TIMEOUT, 0, buf.len() as u32, recv, 1000, 0);
        assert_eq!(rc, 0, "recv");
        let id = i32::from_le_bytes(buf[20..24].try_into().unwrap());
        let mark = u32::from_le_bytes(buf[24..28].try_into().unwrap());
        assert_eq!(id, 42);
        assert_eq!(mark, 0x1122_3344);
    }

    #[test]
    fn cross_process_mach() {
        if std::env::var("OBUNTU_MAC_IPC_ROLE").ok().as_deref() == Some("child") {
            let svc = std::env::var("OBUNTU_MAC_IPC_SVC").expect("svc");
            if let Err(e) = std::panic::catch_unwind(|| child_exchange(&svc)) {
                eprintln!("child panic: {e:?}");
                std::process::exit(2);
            }
            std::process::exit(0);
        }
        parent_exchange();
    }

    fn child_exchange(svc: &str) {
        let recv = check_in(svc).expect("child check_in");
        let mut buf = vec![0u8; 4096];
        let rc = mach_msg(buf.as_mut_ptr(), MACH_RCV_MSG | MACH_RCV_TIMEOUT, 0, buf.len() as u32, recv, 5000, 0);
        assert_eq!(rc, 0, "child recv {rc:#x}");
        let reply = u32::from_le_bytes(buf[8..12].try_into().unwrap());
        let descs = descriptors(&buf).expect("descs");
        let mut saw_ool = false;
        let mut side = 0u32;
        for d in descs {
            match d {
                RawDesc::Ool { addr, size, .. } => {
                    assert!(size >= 5);
                    let s = unsafe { std::slice::from_raw_parts(addr as *const u8, size as usize) };
                    assert_eq!(&s[..5], b"hello");
                    saw_ool = true;
                }
                RawDesc::Port { name, .. } => side = name,
            }
        }
        assert!(saw_ool, "ool missing");
        assert_ne!(side, 0, "port right missing");
        let mut back = vec![0u8; 28];
        let bits = MACH_MSG_TYPE_MOVE_SEND_ONCE;
        back[0..4].copy_from_slice(&bits.to_le_bytes());
        back[4..8].copy_from_slice(&28u32.to_le_bytes());
        back[8..12].copy_from_slice(&reply.to_le_bytes());
        back[20..24].copy_from_slice(&7i32.to_le_bytes());
        back[24..28].copy_from_slice(b"pong");
        assert_eq!(mach_msg(back.as_mut_ptr(), MACH_SEND_MSG, 28, 0, 0, 0, 0), 0);
        let mut side_msg = vec![0u8; 28];
        let bits = MACH_MSG_TYPE_COPY_SEND;
        side_msg[0..4].copy_from_slice(&bits.to_le_bytes());
        side_msg[4..8].copy_from_slice(&28u32.to_le_bytes());
        side_msg[8..12].copy_from_slice(&side.to_le_bytes());
        side_msg[20..24].copy_from_slice(&9i32.to_le_bytes());
        side_msg[24..28].copy_from_slice(b"side");
        assert_eq!(mach_msg(side_msg.as_mut_ptr(), MACH_SEND_MSG, 28, 0, 0, 0, 0), 0);
    }

    fn parent_exchange() {
        let _ = bootstrap_port();
        let svc = svc_name("xproc");
        let exe = std::env::current_exe().expect("exe");
        let mut child = std::process::Command::new(&exe)
            .args(["--exact", "frameworks::ipc::tests::cross_process_mach", "--nocapture"])
            .env("OBUNTU_MAC_IPC_ROLE", "child")
            .env("OBUNTU_MAC_IPC_SVC", &svc)
            .spawn()
            .expect("spawn child");
        let mut remote = 0u32;
        for _ in 0..150 {
            if let Ok(p) = look_up(&svc) {
                remote = p;
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        if remote == 0 {
            let _ = child.kill();
            panic!("look_up never saw {svc}");
        }
        let side = allocate(MACH_PORT_RIGHT_RECEIVE).expect("side");
        assert_eq!(insert_right(side, side, MACH_MSG_TYPE_MAKE_SEND), 0);
        let reply = allocate(MACH_PORT_RIGHT_RECEIVE).expect("reply");
        let payload = b"hello-ool";
        // header 24 + body count 4 + port 12 + ool 16 = 56
        let mut msg = vec![0u8; 56];
        let bits = MACH_MSG_TYPE_COPY_SEND | (MACH_MSG_TYPE_MAKE_SEND_ONCE << 8) | MACH_MSGH_BITS_COMPLEX;
        msg[0..4].copy_from_slice(&bits.to_le_bytes());
        msg[4..8].copy_from_slice(&56u32.to_le_bytes());
        msg[8..12].copy_from_slice(&remote.to_le_bytes());
        msg[12..16].copy_from_slice(&reply.to_le_bytes());
        msg[20..24].copy_from_slice(&3i32.to_le_bytes());
        msg[24..28].copy_from_slice(&2u32.to_le_bytes());
        msg[28..32].copy_from_slice(&side.to_le_bytes());
        let port_word = (MACH_MSG_TYPE_MOVE_SEND << 16) | (0u32 << 24);
        msg[36..40].copy_from_slice(&port_word.to_le_bytes());
        let addr = payload.as_ptr() as u64;
        msg[40..48].copy_from_slice(&addr.to_le_bytes());
        let ool_flags = (1u32 << 8) | (1u32 << 24); // copy = virtual, type = OOL
        msg[48..52].copy_from_slice(&ool_flags.to_le_bytes());
        msg[52..56].copy_from_slice(&(payload.len() as u32).to_le_bytes());
        let rc = mach_msg(msg.as_mut_ptr(), MACH_SEND_MSG | MACH_SEND_TIMEOUT, 56, 0, 0, 2000, 0);
        assert_eq!(rc, 0, "parent send {rc:#x}");
        let mut rbuf = vec![0u8; 256];
        let rc = mach_msg(rbuf.as_mut_ptr(), MACH_RCV_MSG | MACH_RCV_TIMEOUT, 0, rbuf.len() as u32, reply, 5000, 0);
        assert_eq!(rc, 0, "parent reply {rc:#x}");
        assert_eq!(i32::from_le_bytes(rbuf[20..24].try_into().unwrap()), 7);
        assert_eq!(&rbuf[24..28], b"pong");
        let mut sbuf = vec![0u8; 256];
        let rc = mach_msg(sbuf.as_mut_ptr(), MACH_RCV_MSG | MACH_RCV_TIMEOUT, 0, sbuf.len() as u32, side, 5000, 0);
        assert_eq!(rc, 0, "parent side {rc:#x}");
        assert_eq!(i32::from_le_bytes(sbuf[20..24].try_into().unwrap()), 9);
        assert_eq!(&sbuf[24..28], b"side");
        let st = child.wait().expect("wait");
        assert!(st.success(), "child status {st:?}");
    }
}
