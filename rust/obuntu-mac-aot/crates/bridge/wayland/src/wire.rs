//! Native Wayland Unix socket wire protocol codec and `SCM_RIGHTS` FD passing.

use std::ffi::{c_int, c_void};
use std::io;
use std::os::fd::RawFd;

const SOL_SOCKET: c_int = 1;
const SCM_RIGHTS: c_int = 1;
const POLLIN: i16 = 1;

// Wayland protocol opcodes & constants
pub const WL_DISPLAY_ID: u32 = 1;
pub const WL_DISPLAY_SYNC: u16 = 0;
pub const WL_DISPLAY_GET_REGISTRY: u16 = 1;
pub const WL_DISPLAY_EV_ERROR: u16 = 0;
pub const WL_DISPLAY_EV_DELETE_ID: u16 = 1;
pub const WL_REGISTRY_BIND: u16 = 0;
pub const WL_REGISTRY_EV_GLOBAL: u16 = 0;
pub const WL_CALLBACK_EV_DONE: u16 = 0;
pub const WL_COMPOSITOR_CREATE_SURFACE: u16 = 0;
pub const WL_SHM_CREATE_POOL: u16 = 0;
pub const WL_SHM_FORMAT_ARGB8888: u32 = 0;
pub const WL_SHM_POOL_CREATE_BUFFER: u16 = 0;
pub const WL_SHM_POOL_DESTROY: u16 = 1;
pub const WL_BUFFER_DESTROY: u16 = 0;
pub const WL_BUFFER_EV_RELEASE: u16 = 0;
pub const WL_SURFACE_DESTROY: u16 = 0;
pub const WL_SURFACE_ATTACH: u16 = 1;
pub const WL_SURFACE_DAMAGE: u16 = 2;
pub const WL_COMPOSITOR_CREATE_REGION: u16 = 1;
pub const WL_REGION_DESTROY: u16 = 0;
pub const WL_SURFACE_SET_INPUT_REGION: u16 = 5;
pub const WL_SURFACE_COMMIT: u16 = 6;
pub const WL_SURFACE_SET_BUFFER_SCALE: u16 = 8;
pub const WL_SURFACE_DAMAGE_BUFFER: u16 = 9;
pub const XDG_WM_BASE_DESTROY: u16 = 0;
pub const XDG_WM_BASE_GET_XDG_SURFACE: u16 = 2;
pub const XDG_WM_BASE_PONG: u16 = 3;
pub const XDG_WM_BASE_EV_PING: u16 = 0;
pub const XDG_SURFACE_DESTROY: u16 = 0;
pub const XDG_SURFACE_GET_TOPLEVEL: u16 = 1;
pub const XDG_SURFACE_ACK_CONFIGURE: u16 = 4;
pub const XDG_SURFACE_EV_CONFIGURE: u16 = 0;
pub const XDG_TOPLEVEL_DESTROY: u16 = 0;
pub const XDG_TOPLEVEL_SET_TITLE: u16 = 2;
pub const XDG_TOPLEVEL_SET_APP_ID: u16 = 3;
pub const XDG_TOPLEVEL_SET_MAX_SIZE: u16 = 7;
pub const XDG_TOPLEVEL_SET_MIN_SIZE: u16 = 8;
pub const XDG_TOPLEVEL_EV_CONFIGURE: u16 = 0;
pub const XDG_TOPLEVEL_EV_CLOSE: u16 = 1;
pub const WL_SEAT_GET_POINTER: u16 = 0;
pub const WL_SEAT_GET_KEYBOARD: u16 = 1;
pub const WL_SEAT_EV_CAPABILITIES: u16 = 0;
pub const WL_SEAT_CAP_POINTER: u32 = 1;
pub const WL_SEAT_CAP_KEYBOARD: u32 = 2;
pub const WL_POINTER_EV_ENTER: u16 = 0;
pub const WL_POINTER_EV_LEAVE: u16 = 1;
pub const WL_POINTER_EV_MOTION: u16 = 2;
pub const WL_POINTER_EV_BUTTON: u16 = 3;
pub const WL_POINTER_EV_AXIS: u16 = 4;
pub const WL_POINTER_EV_FRAME: u16 = 5;
pub const WL_POINTER_EV_AXIS_SOURCE: u16 = 6;
pub const WL_POINTER_EV_AXIS_DISCRETE: u16 = 8;
pub const WL_POINTER_SET_CURSOR: u16 = 0;
pub const WL_KEYBOARD_EV_KEYMAP: u16 = 0;
pub const WL_KEYBOARD_EV_ENTER: u16 = 1;
pub const WL_KEYBOARD_EV_LEAVE: u16 = 2;
pub const WL_KEYBOARD_EV_KEY: u16 = 3;
pub const WL_KEYBOARD_EV_MODIFIERS: u16 = 4;
pub const WL_KEYBOARD_EV_REPEAT_INFO: u16 = 5;

#[repr(C)]
struct IoVec {
    iov_base: *mut c_void,
    iov_len: usize,
}

#[repr(C)]
struct MsgHdr {
    msg_name: *mut c_void,
    msg_namelen: u32,
    _pad0: u32,
    msg_iov: *mut IoVec,
    msg_iovlen: usize,
    msg_control: *mut c_void,
    msg_controllen: usize,
    msg_flags: c_int,
    _pad1: c_int,
}

#[repr(C)]
struct CMsgHdr {
    cmsg_len: usize,
    cmsg_level: c_int,
    cmsg_type: c_int,
}

#[repr(C)]
struct PollFd {
    fd: c_int,
    events: i16,
    revents: i16,
}

extern "C" {
    fn close(fd: c_int) -> c_int;
    fn sendmsg(fd: c_int, msg: *const MsgHdr, flags: c_int) -> isize;
    fn recvmsg(fd: c_int, msg: *mut MsgHdr, flags: c_int) -> isize;
    fn poll(fds: *mut PollFd, nfds: u64, timeout: c_int) -> c_int;
}

/// Builder for a single Wayland wire message.
#[derive(Debug, Clone)]
pub struct WireEncoder {
    buf: Vec<u8>,
    fd: Option<RawFd>,
}

impl WireEncoder {
    pub fn new(object_id: u32, opcode: u16) -> Self {
        let mut buf = Vec::with_capacity(32);
        buf.extend_from_slice(&object_id.to_ne_bytes());
        buf.extend_from_slice(&(opcode as u32).to_ne_bytes());
        Self { buf, fd: None }
    }

    pub fn push_u32(&mut self, v: u32) -> &mut Self {
        self.buf.extend_from_slice(&v.to_ne_bytes());
        self
    }

    pub fn push_i32(&mut self, v: i32) -> &mut Self {
        self.buf.extend_from_slice(&v.to_ne_bytes());
        self
    }

    pub fn push_string(&mut self, s: &str) -> &mut Self {
        let bytes = s.as_bytes();
        self.push_u32((bytes.len() + 1) as u32);
        self.buf.extend_from_slice(bytes);
        self.buf.push(0);
        while self.buf.len() % 4 != 0 {
            self.buf.push(0);
        }
        self
    }

    pub fn push_fd(&mut self, fd: RawFd) -> &mut Self {
        self.fd = Some(fd);
        self
    }

    pub fn finish(mut self) -> (Vec<u8>, Option<RawFd>) {
        let size = self.buf.len() as u32;
        let opcode = u32::from_ne_bytes([self.buf[4], self.buf[5], self.buf[6], self.buf[7]]) & 0xffff;
        self.buf[4..8].copy_from_slice(&((size << 16) | opcode).to_ne_bytes());
        (self.buf, self.fd)
    }
}

/// Decoded single Wayland wire message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WireMessage {
    pub object_id: u32,
    pub opcode: u16,
    pub payload: Vec<u8>,
}

impl WireMessage {
    pub fn parse_stream(stream_buf: &mut Vec<u8>) -> Vec<WireMessage> {
        let mut out = Vec::new();
        let mut off = 0usize;
        while stream_buf.len().saturating_sub(off) >= 8 {
            let object_id = u32::from_ne_bytes(stream_buf[off..off + 4].try_into().unwrap());
            let word1 = u32::from_ne_bytes(stream_buf[off + 4..off + 8].try_into().unwrap());
            let size = (word1 >> 16) as usize;
            let opcode = (word1 & 0xffff) as u16;
            if size < 8 || size > 65536 || stream_buf.len() - off < size {
                break;
            }
            out.push(WireMessage {
                object_id,
                opcode,
                payload: stream_buf[off + 8..off + size].to_vec(),
            });
            off += size;
        }
        if off > 0 {
            stream_buf.drain(..off);
        }
        out
    }

    pub fn reader(&self) -> PayloadReader<'_> {
        PayloadReader { data: &self.payload, pos: 0 }
    }
}

pub struct PayloadReader<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> PayloadReader<'a> {
    pub fn read_u32(&mut self) -> Option<u32> {
        if self.pos + 4 > self.data.len() { return None; }
        let v = u32::from_ne_bytes(self.data[self.pos..self.pos + 4].try_into().unwrap());
        self.pos += 4;
        Some(v)
    }

    pub fn read_i32(&mut self) -> Option<i32> {
        self.read_u32().map(|v| v as i32)
    }

    pub fn read_fixed(&mut self) -> Option<f64> {
        self.read_i32().map(|v| (v as f64) / 256.0)
    }

    /// A `wl_array`, as its bytes.
    pub fn read_array(&mut self) -> Option<&'a [u8]> {
        let len = self.read_u32()? as usize;
        let padded = (len + 3) & !3;
        if self.pos + padded > self.data.len() { return None; }
        let slice = &self.data[self.pos..self.pos + len];
        self.pos += padded;
        Some(slice)
    }

    pub fn read_string(&mut self) -> Option<String> {
        let len = self.read_u32()? as usize;
        if len == 0 { return Some(String::new()); }
        let padded = (len + 3) & !3;
        if self.pos + padded > self.data.len() { return None; }
        let slice = &self.data[self.pos..self.pos + len.saturating_sub(1)];
        self.pos += padded;
        Some(String::from_utf8_lossy(slice).into_owned())
    }
}

/// Send raw Wayland bytes with an optional file descriptor via `SCM_RIGHTS`.
pub fn send_wire(sock_fd: RawFd, bytes: &[u8], fd: Option<RawFd>) -> io::Result<()> {
    let mut iov = IoVec { iov_base: bytes.as_ptr() as *mut c_void, iov_len: bytes.len() };
    let mut cmsg_buf = [0u64; 4];
    let mut hdr = MsgHdr {
        msg_name: std::ptr::null_mut(),
        msg_namelen: 0,
        _pad0: 0,
        msg_iov: &mut iov,
        msg_iovlen: 1,
        msg_control: std::ptr::null_mut(),
        msg_controllen: 0,
        msg_flags: 0,
        _pad1: 0,
    };
    if let Some(pass_fd) = fd {
        let cmsg_len = std::mem::size_of::<CMsgHdr>() + std::mem::size_of::<c_int>();
        hdr.msg_control = cmsg_buf.as_mut_ptr() as *mut c_void;
        hdr.msg_controllen = (cmsg_len + 7) & !7;
        unsafe {
            let cmsg = &mut *(cmsg_buf.as_mut_ptr() as *mut CMsgHdr);
            cmsg.cmsg_len = cmsg_len;
            cmsg.cmsg_level = SOL_SOCKET;
            cmsg.cmsg_type = SCM_RIGHTS;
            *((cmsg_buf.as_mut_ptr() as *mut u8).add(std::mem::size_of::<CMsgHdr>()) as *mut c_int) = pass_fd;
        }
    }
    let n = unsafe { sendmsg(sock_fd, &hdr, 0) };
    if n < 0 { Err(io::Error::last_os_error()) } else { Ok(()) }
}

/// Poll socket for readability (`timeout_ms < 0` blocks, `0` non-blocking).
pub fn poll_readable(sock_fd: RawFd, timeout_ms: i32) -> io::Result<bool> {
    let mut pfd = PollFd { fd: sock_fd, events: POLLIN, revents: 0 };
    let rc = unsafe { poll(&mut pfd, 1, timeout_ms) };
    if rc < 0 {
        let err = io::Error::last_os_error();
        if err.kind() == io::ErrorKind::Interrupted { return Ok(false); }
        return Err(err);
    }
    // That the other side closed is something to read too: the end.
    const POLLHUP: i16 = 0x10;
    Ok(rc > 0 && (pfd.revents & (POLLIN | POLLHUP)) != 0)
}

/// Receive available bytes (draining and closing any ancillary FDs such as keymap FDs).
pub fn recv_wire(sock_fd: RawFd, out: &mut Vec<u8>) -> io::Result<usize> {
    let mut fds = Vec::new();
    let n = recv_wire_fds(sock_fd, out, &mut fds)?;
    for fd in fds {
        unsafe { close(fd) };
    }
    Ok(n)
}

/// Receive available bytes, appending any file descriptors passed with them to `fds_out`
/// (in order; the caller owns them).
pub fn recv_wire_fds(sock_fd: RawFd, out: &mut Vec<u8>, fds_out: &mut Vec<RawFd>) -> io::Result<usize> {
    let mut tmp = [0u8; 4096];
    let mut iov = IoVec { iov_base: tmp.as_mut_ptr() as *mut c_void, iov_len: tmp.len() };
    let mut cmsg_buf = [0u64; 16];
    let mut hdr = MsgHdr {
        msg_name: std::ptr::null_mut(),
        msg_namelen: 0,
        _pad0: 0,
        msg_iov: &mut iov,
        msg_iovlen: 1,
        msg_control: cmsg_buf.as_mut_ptr() as *mut c_void,
        msg_controllen: std::mem::size_of_val(&cmsg_buf),
        msg_flags: 0,
        _pad1: 0,
    };
    let n = unsafe { recvmsg(sock_fd, &mut hdr, 0) };
    if n < 0 { return Err(io::Error::last_os_error()); }
    if hdr.msg_controllen >= std::mem::size_of::<CMsgHdr>() {
        let base = cmsg_buf.as_ptr() as *const u8;
        let mut off = 0usize;
        while off + std::mem::size_of::<CMsgHdr>() <= hdr.msg_controllen {
            let cmsg = unsafe { &*(base.add(off) as *const CMsgHdr) };
            if cmsg.cmsg_len < std::mem::size_of::<CMsgHdr>() { break; }
            if cmsg.cmsg_level == SOL_SOCKET && cmsg.cmsg_type == SCM_RIGHTS {
                let fd_count = (cmsg.cmsg_len - std::mem::size_of::<CMsgHdr>()) / std::mem::size_of::<c_int>();
                let fds = unsafe { base.add(off + std::mem::size_of::<CMsgHdr>()) as *const c_int };
                for i in 0..fd_count {
                    let rfd = unsafe { *fds.add(i) };
                    if rfd >= 0 { fds_out.push(rfd); }
                }
            }
            let step = (cmsg.cmsg_len + 7) & !7;
            if step == 0 { break; }
            off += step;
        }
    }
    let count = n as usize;
    out.extend_from_slice(&tmp[..count]);
    Ok(count)
}
