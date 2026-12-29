//! Spec-accurate Darwin BSD socket & DNS ABI translation (`sockaddr`, `AF_INET6`, `SOL_SOCKET`,
//! `SO_NOSIGPIPE`, `setsockopt`/`getsockopt`, `socket`/`socketpair`/`bind`/`connect`/`accept`,
//! `sendto`/`recvfrom`/`send`/`recv`, and `getaddrinfo`/`freeaddrinfo`/`getnameinfo`/`gai_strerror`).

use std::collections::HashMap;
use std::ffi::{c_char, c_int, c_void, CStr};

/// Exact 64-bit Darwin `struct addrinfo` (48 bytes).
/// Note: `ai_canonname` (+0x18) and `ai_addr` (+0x20) are SWAPPED compared to Linux glibc!
#[repr(C)]
pub struct DarwinAddrInfo {
    pub ai_flags: c_int,
    pub ai_family: c_int,
    pub ai_socktype: c_int,
    pub ai_protocol: c_int,
    pub ai_addrlen: u32,
    pub ai_canonname: *mut c_char,
    pub ai_addr: *mut u8,
    pub ai_next: *mut DarwinAddrInfo,
}

const _: () = assert!(std::mem::size_of::<DarwinAddrInfo>() == 48);
const _: () = assert!(std::mem::offset_of!(DarwinAddrInfo, ai_canonname) == 0x18);
const _: () = assert!(std::mem::offset_of!(DarwinAddrInfo, ai_addr) == 0x20);
const _: () = assert!(std::mem::offset_of!(DarwinAddrInfo, ai_next) == 0x28);

/// Exact 64-bit Linux glibc `struct addrinfo` (48 bytes).
#[repr(C)]
struct LinuxAddrInfo {
    ai_flags: c_int,
    ai_family: c_int,
    ai_socktype: c_int,
    ai_protocol: c_int,
    ai_addrlen: u32,
    ai_addr: *mut u8,
    ai_canonname: *mut c_char,
    ai_next: *mut LinuxAddrInfo,
}

const _: () = assert!(std::mem::size_of::<LinuxAddrInfo>() == 48);
const _: () = assert!(std::mem::offset_of!(LinuxAddrInfo, ai_addr) == 0x18);
const _: () = assert!(std::mem::offset_of!(LinuxAddrInfo, ai_canonname) == 0x20);

unsafe extern "C" {
    fn socket(domain: c_int, ty: c_int, proto: c_int) -> c_int;
    fn socketpair(domain: c_int, ty: c_int, proto: c_int, sv: *mut c_int) -> c_int;
    fn setsockopt(fd: c_int, level: c_int, optname: c_int, optval: *const c_void, optlen: u32) -> c_int;
    fn getsockopt(fd: c_int, level: c_int, optname: c_int, optval: *mut c_void, optlen: *mut u32) -> c_int;
    fn bind(fd: c_int, addr: *const u8, len: u32) -> c_int;
    fn listen(fd: c_int, backlog: c_int) -> c_int;
    fn shutdown(fd: c_int, how: c_int) -> c_int;
    fn connect(fd: c_int, addr: *const u8, len: u32) -> c_int;
    fn accept(fd: c_int, addr: *mut u8, len: *mut u32) -> c_int;
    fn getsockname(fd: c_int, addr: *mut u8, len: *mut u32) -> c_int;
    fn getpeername(fd: c_int, addr: *mut u8, len: *mut u32) -> c_int;
    fn send(fd: c_int, buf: *const c_void, len: usize, flags: c_int) -> isize;
    fn recv(fd: c_int, buf: *mut c_void, len: usize, flags: c_int) -> isize;
    fn sendmsg(fd: c_int, msg: *const u8, flags: c_int) -> isize;
    fn recvmsg(fd: c_int, msg: *mut u8, flags: c_int) -> isize;
    fn sendto(
        fd: c_int,
        buf: *const c_void,
        len: usize,
        flags: c_int,
        dest_addr: *const u8,
        addrlen: u32,
    ) -> isize;
    fn recvfrom(
        fd: c_int,
        buf: *mut c_void,
        len: usize,
        flags: c_int,
        src_addr: *mut u8,
        addrlen: *mut u32,
    ) -> isize;
    fn getaddrinfo(
        node: *const c_char,
        service: *const c_char,
        hints: *const LinuxAddrInfo,
        res: *mut *mut LinuxAddrInfo,
    ) -> c_int;
    fn freeaddrinfo(res: *mut LinuxAddrInfo);
    fn getnameinfo(
        addr: *const u8,
        addrlen: u32,
        host: *mut c_char,
        hostlen: u32,
        serv: *mut c_char,
        servlen: u32,
        flags: c_int,
    ) -> c_int;
    fn malloc(size: usize) -> *mut c_void;
    fn free(ptr: *mut c_void);
}

#[inline]
fn translate_sock_errno() {
    unsafe {
        let ep = crate::darwin_error();
        *ep = crate::sysctl::linux_to_darwin_errno(*ep);
    }
}

fn darwin_af_to_linux(af: c_int) -> c_int {
    match af {
        30 => 10, // Darwin AF_INET6 (30) -> Linux AF_INET6 (10)
        other => other,
    }
}

fn linux_af_to_darwin(af: c_int) -> c_int {
    match af {
        10 => 30, // Linux AF_INET6 (10) -> Darwin AF_INET6 (30)
        other => other,
    }
}

fn darwin_msg_flags_to_linux(df: c_int, add_nosignal: bool) -> c_int {
    let mut lf = 0;
    if (df & 0x01) != 0 { lf |= 0x01; }   // MSG_OOB
    if (df & 0x02) != 0 { lf |= 0x02; }   // MSG_PEEK
    if (df & 0x04) != 0 { lf |= 0x04; }   // MSG_DONTROUTE
    if (df & 0x40) != 0 { lf |= 0x100; }  // Darwin MSG_WAITALL (0x40) -> Linux 0x100
    if (df & 0x80) != 0 { lf |= 0x40; }   // Darwin MSG_DONTWAIT (0x80) -> Linux 0x40
    if add_nosignal {
        lf |= 0x4000; // Linux MSG_NOSIGNAL
    }
    lf
}

fn darwin_to_linux_sockaddr(addr: *const u8, len: u32) -> Vec<u8> {
    if addr.is_null() || len < 2 {
        return Vec::new();
    }
    let src = unsafe { std::slice::from_raw_parts(addr, len as usize) };
    let mut dst = src.to_vec();
    let dfam = src[1] as c_int;
    let lfam = darwin_af_to_linux(dfam) as u16;
    dst[0..2].copy_from_slice(&lfam.to_ne_bytes());
    dst
}

fn linux_to_darwin_sockaddr(addr: *mut u8, len_inout: *mut u32, buf_cap: u32) {
    if addr.is_null() || len_inout.is_null() {
        return;
    }
    let len = unsafe { *len_inout };
    let usable = len.min(buf_cap);
    if usable < 2 {
        return;
    }
    let slice = unsafe { std::slice::from_raw_parts_mut(addr, usable as usize) };
    let lfam = u16::from_ne_bytes([slice[0], slice[1]]) as c_int;
    let dfam = linux_af_to_darwin(lfam) as u8;
    slice[0] = (len.min(255)) as u8;
    slice[1] = dfam;
}

pub extern "C" fn darwin_socket(domain: c_int, ty: c_int, proto: c_int) -> c_int {
    let rc = unsafe { socket(darwin_af_to_linux(domain), ty, proto) };
    if rc < 0 { translate_sock_errno(); }
    rc
}

pub extern "C" fn darwin_socketpair(domain: c_int, ty: c_int, proto: c_int, sv: *mut c_int) -> c_int {
    let rc = unsafe { socketpair(darwin_af_to_linux(domain), ty, proto, sv) };
    if rc < 0 { translate_sock_errno(); }
    rc
}

fn map_sockopt(level: c_int, optname: c_int) -> Option<(c_int, c_int)> {
    if level == 0xffff {
        // Darwin SOL_SOCKET (0xffff) -> Linux SOL_SOCKET (1)
        let lopt = match optname {
            0x0001 => 1,  // SO_DEBUG
            0x0004 => 2,  // SO_REUSEADDR
            0x0008 => 9,  // SO_KEEPALIVE
            0x0010 => 5,  // SO_DONTROUTE
            0x0020 => 6,  // SO_BROADCAST
            0x0080 => 13, // SO_LINGER
            0x0100 => 10, // SO_OOBINLINE
            0x0200 => 15, // SO_REUSEPORT
            0x1001 => 7,  // SO_SNDBUF
            0x1002 => 8,  // SO_RCVBUF
            0x1005 => 21, // SO_SNDTIMEO
            0x1006 => 20, // SO_RCVTIMEO
            0x1007 => 4,  // SO_ERROR
            0x1008 => 3,  // SO_TYPE
            0x1022 => return None, // SO_NOSIGPIPE (Darwin-only, treat as succeeded)
            other => other,
        };
        return Some((1, lopt));
    }
    if level == 0 {
        // Darwin IPPROTO_IP (0) -> Linux IPPROTO_IP (0)
        let lopt = match optname {
            3 => 1,   // IP_TOS
            4 => 2,   // IP_TTL
            9 => 32,  // IP_MULTICAST_IF
            10 => 33, // IP_MULTICAST_TTL
            11 => 34, // IP_MULTICAST_LOOP
            12 => 35, // IP_ADD_MEMBERSHIP
            13 => 36, // IP_DROP_MEMBERSHIP
            26 => 8,  // IP_RECVPKTINFO -> IP_PKTINFO
            other => other,
        };
        return Some((0, lopt));
    }
    if level == 6 {
        // Darwin IPPROTO_TCP (6) -> Linux IPPROTO_TCP (6)
        let lopt = match optname {
            1 => 1,      // TCP_NODELAY
            0x10 => 4,   // TCP_KEEPALIVE -> TCP_KEEPIDLE
            0x101 => 5,  // TCP_KEEPINTVL
            0x102 => 6,  // TCP_KEEPCNT
            other => other,
        };
        return Some((6, lopt));
    }
    if level == 41 && optname == 27 {
        // Darwin IPPROTO_IPV6 (41) IPV6_V6ONLY (27) -> Linux IPV6_V6ONLY (26)
        return Some((41, 26));
    }
    Some((level, optname))
}

pub extern "C" fn darwin_setsockopt(
    fd: c_int,
    level: c_int,
    optname: c_int,
    optval: *const c_void,
    optlen: u32,
) -> c_int {
    match map_sockopt(level, optname) {
        None => 0, // Darwin-only benign option like SO_NOSIGPIPE
        Some((lvl, opt)) => {
            let rc = unsafe { setsockopt(fd, lvl, opt, optval, optlen) };
            if rc < 0 { translate_sock_errno(); }
            rc
        }
    }
}

pub extern "C" fn darwin_getsockopt(
    fd: c_int,
    level: c_int,
    optname: c_int,
    optval: *mut c_void,
    optlen: *mut u32,
) -> c_int {
    match map_sockopt(level, optname) {
        None => {
            if !optval.is_null() && !optlen.is_null() && unsafe { *optlen } >= 4 {
                unsafe { *(optval as *mut c_int) = 1; *optlen = 4; }
            }
            0
        }
        Some((lvl, opt)) => {
            let rc = unsafe { getsockopt(fd, lvl, opt, optval, optlen) };
            if rc < 0 {
                translate_sock_errno();
            } else if lvl == 1 && opt == 4 && !optval.is_null() && !optlen.is_null() && unsafe { *optlen } >= 4 {
                // SO_ERROR returns a Linux errno inside *optval; translate to Darwin errno!
                unsafe {
                    let p = optval as *mut c_int;
                    *p = crate::sysctl::linux_to_darwin_errno(*p);
                }
            }
            rc
        }
    }
}

pub extern "C" fn darwin_bind(fd: c_int, addr: *const u8, len: u32) -> c_int {
    let lbuf = darwin_to_linux_sockaddr(addr, len);
    if lbuf.is_empty() {
        unsafe { *crate::darwin_error() = 22; }
        return -1;
    }
    let rc = unsafe { bind(fd, lbuf.as_ptr(), lbuf.len() as u32) };
    if rc < 0 { translate_sock_errno(); }
    rc
}

pub extern "C" fn darwin_listen(fd: c_int, backlog: c_int) -> c_int {
    let rc = unsafe { listen(fd, backlog) };
    if rc < 0 { translate_sock_errno(); }
    rc
}

pub extern "C" fn darwin_shutdown(fd: c_int, how: c_int) -> c_int {
    let rc = unsafe { shutdown(fd, how) };
    if rc < 0 { translate_sock_errno(); }
    rc
}

pub extern "C" fn darwin_connect(fd: c_int, addr: *const u8, len: u32) -> c_int {
    let lbuf = darwin_to_linux_sockaddr(addr, len);
    if lbuf.is_empty() {
        unsafe { *crate::darwin_error() = 22; }
        return -1;
    }
    let rc = unsafe { connect(fd, lbuf.as_ptr(), lbuf.len() as u32) };
    if rc < 0 { translate_sock_errno(); }
    rc
}

pub extern "C" fn darwin_accept(fd: c_int, addr: *mut u8, len: *mut u32) -> c_int {
    let cap = if !len.is_null() { unsafe { *len } } else { 0 };
    let rc = unsafe { accept(fd, addr, len) };
    if rc >= 0 {
        linux_to_darwin_sockaddr(addr, len, cap);
    } else {
        translate_sock_errno();
    }
    rc
}

pub extern "C" fn darwin_getsockname(fd: c_int, addr: *mut u8, len: *mut u32) -> c_int {
    let cap = if !len.is_null() { unsafe { *len } } else { 0 };
    let rc = unsafe { getsockname(fd, addr, len) };
    if rc == 0 {
        linux_to_darwin_sockaddr(addr, len, cap);
    } else {
        translate_sock_errno();
    }
    rc
}

pub extern "C" fn darwin_getpeername(fd: c_int, addr: *mut u8, len: *mut u32) -> c_int {
    let cap = if !len.is_null() { unsafe { *len } } else { 0 };
    let rc = unsafe { getpeername(fd, addr, len) };
    if rc == 0 {
        linux_to_darwin_sockaddr(addr, len, cap);
    } else {
        translate_sock_errno();
    }
    rc
}

pub extern "C" fn darwin_send(fd: c_int, buf: *const c_void, len: usize, flags: c_int) -> isize {
    let rc = unsafe { send(fd, buf, len, darwin_msg_flags_to_linux(flags, true)) };
    if rc < 0 { translate_sock_errno(); }
    rc
}

pub extern "C" fn darwin_recv(fd: c_int, buf: *mut c_void, len: usize, flags: c_int) -> isize {
    let rc = unsafe { recv(fd, buf, len, darwin_msg_flags_to_linux(flags, false)) };
    if rc < 0 { translate_sock_errno(); }
    rc
}

#[no_mangle]
pub extern "C" fn darwin_sendto(
    fd: c_int,
    buf: *const c_void,
    len: usize,
    flags: c_int,
    dest_addr: *const u8,
    addrlen: u32,
) -> isize {
    let lflags = darwin_msg_flags_to_linux(flags, true);
    let rc = if !dest_addr.is_null() && addrlen >= 2 {
        let lbuf = darwin_to_linux_sockaddr(dest_addr, addrlen);
        unsafe { sendto(fd, buf, len, lflags, lbuf.as_ptr(), lbuf.len() as u32) }
    } else {
        unsafe { sendto(fd, buf, len, lflags, std::ptr::null(), 0) }
    };
    if rc < 0 { translate_sock_errno(); }
    rc
}

// Chromium on macOS (`CallSendtoWithMacOSWorkaround`, crbug.com/1428430) inspects `%rdx == 0`
// immediately after `_sendto` returns (XNU secondary syscall return contract); any non-zero
// garbage in `%rdx` left by Rust's epilogue causes Chromium to abort TLS/socket writes with
// `ERR_NETWORK_CHANGED (-21)`! Zero `%rdx` (x86_64) / `x1` (aarch64) before returning.
#[cfg(target_arch = "x86_64")]
std::arch::global_asm!(
    ".global obuntu_darwin_sendto",
    "obuntu_darwin_sendto:",
    "sub rsp, 8",
    "call darwin_sendto",
    "xor edx, edx",
    "add rsp, 8",
    "ret",
);

#[cfg(target_arch = "aarch64")]
std::arch::global_asm!(
    ".global obuntu_darwin_sendto",
    "obuntu_darwin_sendto:",
    "stp x29, x30, [sp, #-16]!",
    "bl darwin_sendto",
    "mov x1, #0",
    "ldp x29, x30, [sp], #16",
    "ret",
);

#[cfg(any(target_arch = "x86_64", target_arch = "aarch64"))]
unsafe extern "C" {
    fn obuntu_darwin_sendto(
        fd: c_int,
        buf: *const c_void,
        len: usize,
        flags: c_int,
        dest_addr: *const u8,
        addrlen: u32,
    ) -> isize;
}

fn darwin_sendto_entry() -> usize {
    #[cfg(any(target_arch = "x86_64", target_arch = "aarch64"))]
    {
        obuntu_darwin_sendto as *const () as usize
    }
    #[cfg(not(any(target_arch = "x86_64", target_arch = "aarch64")))]
    {
        darwin_sendto as *const () as usize
    }
}

pub extern "C" fn darwin_recvfrom(
    fd: c_int,
    buf: *mut c_void,
    len: usize,
    flags: c_int,
    src_addr: *mut u8,
    addrlen: *mut u32,
) -> isize {
    let cap = if !addrlen.is_null() { unsafe { *addrlen } } else { 0 };
    let lflags = darwin_msg_flags_to_linux(flags, false);
    let rc = unsafe { recvfrom(fd, buf, len, lflags, src_addr, addrlen) };
    if rc >= 0 {
        linux_to_darwin_sockaddr(src_addr, addrlen, cap);
    } else {
        translate_sock_errno();
    }
    rc
}

// --- Spec-accurate Darwin `sendmsg` / `recvmsg` (`msghdr` + `cmsghdr` ABI translation) ---

/// Exact 64-bit Darwin `struct msghdr` (48 bytes).
#[repr(C)]
pub struct DarwinMsgHdr {
    pub msg_name: *mut u8,
    pub msg_namelen: u32,
    pub _pad0: u32,
    pub msg_iov: *mut c_void,
    pub msg_iovlen: c_int,
    pub _pad1: u32,
    pub msg_control: *mut u8,
    pub msg_controllen: u32,
    pub msg_flags: c_int,
}

const _: () = assert!(std::mem::size_of::<DarwinMsgHdr>() == 48);
const _: () = assert!(std::mem::offset_of!(DarwinMsgHdr, msg_iovlen) == 0x18);
const _: () = assert!(std::mem::offset_of!(DarwinMsgHdr, msg_control) == 0x20);
const _: () = assert!(std::mem::offset_of!(DarwinMsgHdr, msg_controllen) == 0x28);
const _: () = assert!(std::mem::offset_of!(DarwinMsgHdr, msg_flags) == 0x2c);

/// Exact 64-bit Linux `struct msghdr` (56 bytes).
#[repr(C)]
struct LinuxMsgHdr {
    msg_name: *mut u8,
    msg_namelen: u32,
    _pad0: u32,
    msg_iov: *mut c_void,
    msg_iovlen: usize,
    msg_control: *mut u8,
    msg_controllen: usize,
    msg_flags: c_int,
    _pad1: c_int,
}

const _: () = assert!(std::mem::size_of::<LinuxMsgHdr>() == 56);
const _: () = assert!(std::mem::offset_of!(LinuxMsgHdr, msg_controllen) == 0x28);
const _: () = assert!(std::mem::offset_of!(LinuxMsgHdr, msg_flags) == 0x30);

#[inline]
fn align4(n: usize) -> usize {
    (n + 3) & !3
}

#[inline]
fn align8(n: usize) -> usize {
    (n + 7) & !7
}

fn darwin_cmsg_level_type_to_linux(level: c_int, ty: c_int) -> (c_int, c_int) {
    match level {
        0xffff => {
            // SOL_SOCKET
            let lty = match ty {
                1 => 1, // SCM_RIGHTS
                3 => 2, // SCM_CREDS -> SCM_CREDENTIALS
                other => other,
            };
            (1, lty)
        }
        0 => {
            // IPPROTO_IP
            let lty = match ty {
                26 => 8, // IP_RECVPKTINFO -> IP_PKTINFO
                24 => 2, // IP_RECVTTL -> IP_TTL
                27 => 1, // IP_RECVTOS -> IP_TOS
                other => other,
            };
            (0, lty)
        }
        41 => {
            // IPPROTO_IPV6
            let lty = match ty {
                46 => 50, // IPV6_PKTINFO
                47 => 52, // IPV6_HOPLIMIT
                36 => 67, // IPV6_TCLASS
                other => other,
            };
            (41, lty)
        }
        other => (other, ty),
    }
}

fn linux_cmsg_level_type_to_darwin(level: c_int, ty: c_int) -> (c_int, c_int) {
    match level {
        1 => {
            // SOL_SOCKET
            let dty = match ty {
                1 => 1, // SCM_RIGHTS
                2 => 3, // SCM_CREDENTIALS -> SCM_CREDS
                other => other,
            };
            (0xffff, dty)
        }
        0 => {
            let dty = match ty {
                8 => 26, // IP_PKTINFO -> IP_RECVPKTINFO
                2 => 24, // IP_TTL -> IP_RECVTTL
                1 => 27, // IP_TOS -> IP_RECVTOS
                other => other,
            };
            (0, dty)
        }
        41 => {
            let dty = match ty {
                50 => 46, // IPV6_PKTINFO
                52 => 47, // IPV6_HOPLIMIT
                67 => 36, // IPV6_TCLASS
                other => other,
            };
            (41, dty)
        }
        other => (other, ty),
    }
}

fn linux_msg_flags_to_darwin(lf: c_int) -> c_int {
    let mut df = 0;
    if (lf & 0x01) != 0 { df |= 0x01; } // MSG_OOB
    if (lf & 0x02) != 0 { df |= 0x02; } // MSG_PEEK
    if (lf & 0x08) != 0 { df |= 0x20; } // Linux MSG_CTRUNC (0x08) -> Darwin MSG_CTRUNC (0x20)
    if (lf & 0x20) != 0 { df |= 0x10; } // Linux MSG_TRUNC (0x20) -> Darwin MSG_TRUNC (0x10)
    if (lf & 0x40) != 0 { df |= 0x80; } // Linux MSG_DONTWAIT (0x40) -> Darwin MSG_DONTWAIT (0x80)
    if (lf & 0x80) != 0 { df |= 0x08; } // Linux MSG_EOR (0x80) -> Darwin MSG_EOR (0x08)
    df
}

fn darwin_cmsgs_to_linux(src: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut off = 0usize;
    while off + 12 <= src.len() {
        let d_len = u32::from_ne_bytes(src[off..off + 4].try_into().unwrap()) as usize;
        if d_len < 12 || off + d_len > src.len() {
            break;
        }
        let d_level = i32::from_ne_bytes(src[off + 4..off + 8].try_into().unwrap());
        let d_type = i32::from_ne_bytes(src[off + 8..off + 12].try_into().unwrap());
        let payload = &src[off + 12..off + d_len];
        let (l_level, l_type) = darwin_cmsg_level_type_to_linux(d_level, d_type);
        let l_len = 16usize + payload.len();
        let start = out.len();
        out.resize(start + align8(l_len), 0);
        out[start..start + 8].copy_from_slice(&(l_len as u64).to_ne_bytes());
        out[start + 8..start + 12].copy_from_slice(&l_level.to_ne_bytes());
        out[start + 12..start + 16].copy_from_slice(&l_type.to_ne_bytes());
        out[start + 16..start + 16 + payload.len()].copy_from_slice(payload);
        off += align4(d_len);
    }
    out
}

fn linux_cmsgs_to_darwin(src: &[u8], dst: &mut [u8]) -> (usize, bool) {
    let mut off = 0usize;
    let mut written = 0usize;
    let mut truncated = false;
    while off + 16 <= src.len() {
        let l_len = u64::from_ne_bytes(src[off..off + 8].try_into().unwrap()) as usize;
        if l_len < 16 || off + l_len > src.len() {
            break;
        }
        let l_level = i32::from_ne_bytes(src[off + 8..off + 12].try_into().unwrap());
        let l_type = i32::from_ne_bytes(src[off + 12..off + 16].try_into().unwrap());
        let payload = &src[off + 16..off + l_len];
        let (d_level, d_type) = linux_cmsg_level_type_to_darwin(l_level, l_type);
        let d_len = 12usize + payload.len();
        let d_space = align4(d_len);
        if written + d_len > dst.len() {
            truncated = true;
            break;
        }
        let end = (written + d_space).min(dst.len());
        dst[written..end].fill(0);
        dst[written..written + 4].copy_from_slice(&(d_len as u32).to_ne_bytes());
        dst[written + 4..written + 8].copy_from_slice(&d_level.to_ne_bytes());
        dst[written + 8..written + 12].copy_from_slice(&d_type.to_ne_bytes());
        dst[written + 12..written + 12 + payload.len()].copy_from_slice(payload);
        written = end;
        off += align8(l_len);
    }
    (written, truncated)
}

pub extern "C" fn darwin_sendmsg(fd: c_int, msg: *const DarwinMsgHdr, flags: c_int) -> isize {
    if msg.is_null() {
        unsafe { *crate::darwin_error() = 22; } // EINVAL
        return -1;
    }
    let dm = unsafe { &*msg };
    let mut lname = if !dm.msg_name.is_null() && dm.msg_namelen >= 2 {
        darwin_to_linux_sockaddr(dm.msg_name, dm.msg_namelen)
    } else {
        Vec::new()
    };
    let mut lctrl = if !dm.msg_control.is_null() && dm.msg_controllen > 0 {
        let raw = unsafe { std::slice::from_raw_parts(dm.msg_control, dm.msg_controllen as usize) };
        darwin_cmsgs_to_linux(raw)
    } else {
        Vec::new()
    };

    let lmsg = LinuxMsgHdr {
        msg_name: if lname.is_empty() { std::ptr::null_mut() } else { lname.as_mut_ptr() },
        msg_namelen: lname.len() as u32,
        _pad0: 0,
        msg_iov: dm.msg_iov,
        msg_iovlen: dm.msg_iovlen.max(0) as usize,
        msg_control: if lctrl.is_empty() { std::ptr::null_mut() } else { lctrl.as_mut_ptr() },
        msg_controllen: lctrl.len(),
        msg_flags: 0,
        _pad1: 0,
    };
    let lflags = darwin_msg_flags_to_linux(flags, true);
    let rc = unsafe { sendmsg(fd, &lmsg as *const LinuxMsgHdr as *const u8, lflags) };
    if rc < 0 {
        translate_sock_errno();
    }
    rc
}

/// One of many messages for `sendmsg_x` and `recvmsg_x`, with how long it is.
#[repr(C)]
pub struct DarwinMsgHdrX {
    head: DarwinMsgHdr,
    length: usize,
}
/// Goes through messages until one fails; how many did not. Only the first is waited for.
fn each_message(all: *mut DarwinMsgHdrX, count: u32, flags: c_int, mut one: impl FnMut(&mut DarwinMsgHdr, c_int) -> isize) -> isize {
    const DONT_WAIT: c_int = 0x80;
    if all.is_null() || count == 0 {
        unsafe { *crate::darwin_error() = 22 }; // EINVAL
        return -1;
    }
    let all = unsafe { std::slice::from_raw_parts_mut(all, count as usize) };
    for (i, m) in all.iter_mut().enumerate() {
        let n = one(&mut m.head, if i == 0 { flags } else { flags | DONT_WAIT });
        if n < 0 {
            return if i == 0 { -1 } else { i as isize };
        }
        m.length = n as usize;
    }
    count as isize
}
extern "C" fn darwin_sendmsg_x(fd: c_int, all: *mut DarwinMsgHdrX, count: u32, flags: c_int) -> isize {
    each_message(all, count, flags, |m, f| darwin_sendmsg(fd, m, f))
}
extern "C" fn darwin_recvmsg_x(fd: c_int, all: *mut DarwinMsgHdrX, count: u32, flags: c_int) -> isize {
    each_message(all, count, flags, |m, f| darwin_recvmsg(fd, m, f))
}

pub extern "C" fn darwin_recvmsg(fd: c_int, msg: *mut DarwinMsgHdr, flags: c_int) -> isize {
    if msg.is_null() {
        unsafe { *crate::darwin_error() = 22; } // EINVAL
        return -1;
    }
    let dm = unsafe { &mut *msg };
    let orig_name_cap = dm.msg_namelen;
    let want_ctrl = !dm.msg_control.is_null() && dm.msg_controllen > 0;
    let mut lctrl = if want_ctrl {
        vec![0u8; (dm.msg_controllen as usize).saturating_mul(2).max(256)]
    } else {
        Vec::new()
    };

    let mut lmsg = LinuxMsgHdr {
        msg_name: dm.msg_name,
        msg_namelen: orig_name_cap,
        _pad0: 0,
        msg_iov: dm.msg_iov,
        msg_iovlen: dm.msg_iovlen.max(0) as usize,
        msg_control: if want_ctrl { lctrl.as_mut_ptr() } else { std::ptr::null_mut() },
        msg_controllen: lctrl.len(),
        msg_flags: 0,
        _pad1: 0,
    };
    let lflags = darwin_msg_flags_to_linux(flags, false);
    let rc = unsafe { recvmsg(fd, &mut lmsg as *mut LinuxMsgHdr as *mut u8, lflags) };
    if rc < 0 {
        translate_sock_errno();
        return rc;
    }

    dm.msg_namelen = lmsg.msg_namelen;
    if !dm.msg_name.is_null() && lmsg.msg_namelen >= 2 {
        linux_to_darwin_sockaddr(dm.msg_name, &mut dm.msg_namelen, orig_name_cap);
    }

    let mut dflags = linux_msg_flags_to_darwin(lmsg.msg_flags);
    if want_ctrl {
        let cap = dm.msg_controllen as usize;
        let dst = unsafe { std::slice::from_raw_parts_mut(dm.msg_control, cap) };
        let lused = lmsg.msg_controllen.min(lctrl.len());
        let (written, trunc) = linux_cmsgs_to_darwin(&lctrl[..lused], dst);
        dm.msg_controllen = written as u32;
        if trunc {
            dflags |= 0x20; // Darwin MSG_CTRUNC
        }
    } else {
        dm.msg_controllen = 0;
    }
    dm.msg_flags = dflags;
    rc
}

// --- Darwin `getaddrinfo` / `freeaddrinfo` / `getnameinfo` / `gai_strerror` ---

fn darwin_ai_flags_to_linux(df: c_int) -> c_int {
    let mut lf = 0;
    if (df & 0x0001) != 0 { lf |= 0x0001; } // AI_PASSIVE
    if (df & 0x0002) != 0 { lf |= 0x0002; } // AI_CANONNAME
    if (df & 0x0004) != 0 { lf |= 0x0004; } // AI_NUMERICHOST
    if (df & 0x0100) != 0 { lf |= 0x0010; } // AI_ALL
    if (df & 0x0400) != 0 { lf |= 0x0020; } // AI_ADDRCONFIG
    if (df & 0x0800) != 0 { lf |= 0x0008; } // AI_V4MAPPED
    if (df & 0x1000) != 0 { lf |= 0x0400; } // AI_NUMERICSERV
    lf
}

fn linux_eai_to_darwin(rc: c_int) -> c_int {
    match rc {
        0 => 0,
        -1 => 3,  // EAI_BADFLAGS
        -2 => 8,  // EAI_NONAME
        -3 => 2,  // EAI_AGAIN
        -4 => 4,  // EAI_FAIL
        -5 => 7,  // EAI_NODATA
        -6 => 5,  // EAI_FAMILY
        -7 => 10, // EAI_SOCKTYPE
        -8 => 9,  // EAI_SERVICE
        -10 => 6, // EAI_MEMORY
        -11 => {
            translate_sock_errno();
            11 // EAI_SYSTEM
        }
        -12 => 14, // EAI_OVERFLOW
        _ => 4,    // EAI_FAIL
    }
}

pub extern "C" fn darwin_getaddrinfo(
    node: *const c_char,
    service: *const c_char,
    hints: *const DarwinAddrInfo,
    res_out: *mut *mut DarwinAddrInfo,
) -> c_int {
    if res_out.is_null() {
        return 3; // Darwin EAI_BADFLAGS
    }
    unsafe { *res_out = std::ptr::null_mut(); }

    let linux_hints = if !hints.is_null() {
        let h = unsafe { &*hints };
        Some(LinuxAddrInfo {
            ai_flags: darwin_ai_flags_to_linux(h.ai_flags),
            ai_family: darwin_af_to_linux(h.ai_family),
            ai_socktype: h.ai_socktype,
            ai_protocol: h.ai_protocol,
            ai_addrlen: 0,
            ai_addr: std::ptr::null_mut(),
            ai_canonname: std::ptr::null_mut(),
            ai_next: std::ptr::null_mut(),
        })
    } else {
        None
    };

    let hints_ptr = linux_hints
        .as_ref()
        .map(|h| h as *const LinuxAddrInfo)
        .unwrap_or(std::ptr::null());

    let mut linux_res: *mut LinuxAddrInfo = std::ptr::null_mut();
    let rc = unsafe { getaddrinfo(node, service, hints_ptr, &mut linux_res) };
    if rc != 0 {
        return linux_eai_to_darwin(rc);
    }

    let mut head: *mut DarwinAddrInfo = std::ptr::null_mut();
    let mut tail: *mut DarwinAddrInfo = std::ptr::null_mut();
    let mut cur = linux_res;

    while !cur.is_null() {
        let lnode = unsafe { &*cur };
        let dfam = linux_af_to_darwin(lnode.ai_family);

        let d_addr = if !lnode.ai_addr.is_null() && lnode.ai_addrlen >= 2 {
            let alen = lnode.ai_addrlen as usize;
            let buf = unsafe { malloc(alen) as *mut u8 };
            if !buf.is_null() {
                unsafe { std::ptr::copy_nonoverlapping(lnode.ai_addr, buf, alen); }
                let mut len_u32 = lnode.ai_addrlen;
                linux_to_darwin_sockaddr(buf, &mut len_u32, lnode.ai_addrlen);
            }
            buf
        } else {
            std::ptr::null_mut()
        };

        let d_canon = if !lnode.ai_canonname.is_null() {
            let bytes = unsafe { CStr::from_ptr(lnode.ai_canonname).to_bytes_with_nul() };
            let buf = unsafe { malloc(bytes.len()) as *mut c_char };
            if !buf.is_null() {
                unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), buf as *mut u8, bytes.len()); }
            }
            buf
        } else {
            std::ptr::null_mut()
        };

        let dnode = Box::into_raw(Box::new(DarwinAddrInfo {
            ai_flags: 0,
            ai_family: dfam,
            ai_socktype: lnode.ai_socktype,
            ai_protocol: lnode.ai_protocol,
            ai_addrlen: lnode.ai_addrlen,
            ai_canonname: d_canon,
            ai_addr: d_addr,
            ai_next: std::ptr::null_mut(),
        }));

        if head.is_null() {
            head = dnode;
        } else {
            unsafe { (*tail).ai_next = dnode; }
        }
        tail = dnode;
        cur = lnode.ai_next;
    }

    if !linux_res.is_null() {
        unsafe { freeaddrinfo(linux_res); }
    }
    unsafe { *res_out = head; }
    0
}

pub extern "C" fn darwin_freeaddrinfo(mut res: *mut DarwinAddrInfo) {
    while !res.is_null() {
        let node = unsafe { Box::from_raw(res) };
        if !node.ai_canonname.is_null() {
            unsafe { free(node.ai_canonname as *mut c_void); }
        }
        if !node.ai_addr.is_null() {
            unsafe { free(node.ai_addr as *mut c_void); }
        }
        res = node.ai_next;
    }
}

pub extern "C" fn darwin_getnameinfo(
    addr: *const u8,
    addrlen: u32,
    host: *mut c_char,
    hostlen: u32,
    serv: *mut c_char,
    servlen: u32,
    flags: c_int,
) -> c_int {
    let lbuf = darwin_to_linux_sockaddr(addr, addrlen);
    if lbuf.is_empty() {
        return 5; // Darwin EAI_FAMILY
    }
    let mut lflags = 0;
    if (flags & 0x01) != 0 { lflags |= 0x04; } // Darwin NI_NOFQDN (1) -> Linux 4
    if (flags & 0x02) != 0 { lflags |= 0x01; } // Darwin NI_NUMERICHOST (2) -> Linux 1
    if (flags & 0x04) != 0 { lflags |= 0x08; } // Darwin NI_NAMEREQD (4) -> Linux 8
    if (flags & 0x08) != 0 { lflags |= 0x02; } // Darwin NI_NUMERICSERV (8) -> Linux 2
    if (flags & 0x10) != 0 { lflags |= 0x10; } // NI_DGRAM (16)
    let rc = unsafe {
        getnameinfo(lbuf.as_ptr(), lbuf.len() as u32, host, hostlen, serv, servlen, lflags)
    };
    linux_eai_to_darwin(rc)
}

pub extern "C" fn darwin_gai_strerror(ecode: c_int) -> *const c_char {
    let s: &'static [u8] = match ecode {
        0 => b"Success\0",
        2 => b"Temporary failure in name resolution\0",
        3 => b"Invalid value for ai_flags\0",
        4 => b"Non-recoverable failure in name resolution\0",
        5 => b"ai_family not supported\0",
        6 => b"Memory allocation failure\0",
        7 => b"No address associated with nodename\0",
        8 => b"nodename nor servname provided, or not known\0",
        9 => b"servname not supported for ai_socktype\0",
        10 => b"ai_socktype not supported\0",
        11 => b"System error\0",
        14 => b"Result too large\0",
        _ => b"Unknown error\0",
    };
    s.as_ptr() as *const c_char
}

pub fn register_socket_symbols(syms: &mut HashMap<&'static str, usize>) {
    syms.insert("_socket", darwin_socket as *const () as usize);
    syms.insert("_socketpair", darwin_socketpair as *const () as usize);
    syms.insert("_setsockopt", darwin_setsockopt as *const () as usize);
    syms.insert("_getsockopt", darwin_getsockopt as *const () as usize);
    syms.insert("_bind", darwin_bind as *const () as usize);
    syms.insert("_listen", darwin_listen as *const () as usize);
    syms.insert("_shutdown", darwin_shutdown as *const () as usize);
    syms.insert("_connect", darwin_connect as *const () as usize);
    syms.insert("_connect$NOCANCEL", darwin_connect as *const () as usize);
    syms.insert("_accept", darwin_accept as *const () as usize);
    syms.insert("_accept$NOCANCEL", darwin_accept as *const () as usize);
    syms.insert("_getsockname", darwin_getsockname as *const () as usize);
    syms.insert("_getpeername", darwin_getpeername as *const () as usize);
    syms.insert("_send", darwin_send as *const () as usize);
    syms.insert("_send$NOCANCEL", darwin_send as *const () as usize);
    syms.insert("_recv", darwin_recv as *const () as usize);
    syms.insert("_recv$NOCANCEL", darwin_recv as *const () as usize);
    syms.insert("_sendto", darwin_sendto_entry());
    syms.insert("_sendto$NOCANCEL", darwin_sendto_entry());
    syms.insert("_recvfrom", darwin_recvfrom as *const () as usize);
    syms.insert("_recvfrom$NOCANCEL", darwin_recvfrom as *const () as usize);
    syms.insert("_sendmsg_x", darwin_sendmsg_x as *const () as usize);
    syms.insert("_recvmsg_x", darwin_recvmsg_x as *const () as usize);
    syms.insert("_sendmsg", darwin_sendmsg as *const () as usize);
    syms.insert("_sendmsg$NOCANCEL", darwin_sendmsg as *const () as usize);
    syms.insert("_recvmsg", darwin_recvmsg as *const () as usize);
    syms.insert("_recvmsg$NOCANCEL", darwin_recvmsg as *const () as usize);
    syms.insert("_getaddrinfo", darwin_getaddrinfo as *const () as usize);
    syms.insert("_freeaddrinfo", darwin_freeaddrinfo as *const () as usize);
    syms.insert("_getnameinfo", darwin_getnameinfo as *const () as usize);
    syms.insert("_gai_strerror", darwin_gai_strerror as *const () as usize);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[repr(C)]
    struct Iovec {
        iov_base: *mut c_void,
        iov_len: usize,
    }

    #[test]
    fn nonblocking_tcp_read_write_fcntl_and_darwin_eagain_35() {
        let mut syms = HashMap::new();
        crate::register_symbols(&mut syms);
        for sym in [
            "_read", "_read$NOCANCEL", "_write", "_write$NOCANCEL",
            "_pread", "_pread$NOCANCEL", "_pwrite", "_pwrite$NOCANCEL",
            "_readv", "_readv$NOCANCEL", "_writev", "_writev$NOCANCEL",
            "_poll", "_poll$NOCANCEL", "_select", "_select$1050",
            "_select$DARWIN_EXTSN", "_select$NOCANCEL", "_pipe",
            "_shutdown", "_listen", "_socketpair",
            "_connect", "_connect$NOCANCEL", "_accept", "_accept$NOCANCEL",
            "_send", "_send$NOCANCEL", "_recv", "_recv$NOCANCEL",
            "_sendto", "_sendto$NOCANCEL", "_recvfrom", "_recvfrom$NOCANCEL",
            "_sendmsg", "_sendmsg$NOCANCEL", "_recvmsg", "_recvmsg$NOCANCEL",
        ] {
            assert!(syms.contains_key(sym), "missing symbol {sym}");
        }

        // Create real loopback TCP pair
        let srv = darwin_socket(2 /* AF_INET */, 1 /* SOCK_STREAM */, 0);
        assert!(srv >= 0);
        let mut sin = [0u8; 16];
        sin[0] = 16;
        sin[1] = 2;
        sin[4..8].copy_from_slice(&[127, 0, 0, 1]);
        assert_eq!(darwin_bind(srv, sin.as_ptr(), 16), 0);
        assert_eq!(darwin_listen(srv, 4), 0);
        let mut bound = [0u8; 16];
        let mut blen = 16u32;
        assert_eq!(darwin_getsockname(srv, bound.as_mut_ptr(), &mut blen), 0);

        let cli = darwin_socket(2, 1, 0);
        assert!(cli >= 0);
        assert_eq!(darwin_connect(cli, bound.as_ptr(), 16), 0);
        let acc = darwin_accept(srv, std::ptr::null_mut(), std::ptr::null_mut());
        assert!(acc >= 0);

        // Set Darwin O_NONBLOCK (0x0004) via darwin_fcntl(F_SETFL=4) -> verify Linux 0x0800 & Darwin F_GETFL=0x0004!
        let old_fl = crate::posix::darwin_fcntl(cli, 3 /* F_GETFL */, 0);
        assert!(old_fl >= 0);
        assert_eq!(crate::posix::darwin_fcntl(cli, 4 /* F_SETFL */, (old_fl | 0x0004) as isize), 0);
        let new_fl = crate::posix::darwin_fcntl(cli, 3 /* F_GETFL */, 0);
        assert_ne!(new_fl & 0x0004, 0, "F_GETFL must report Darwin O_NONBLOCK (0x0004)");

        // Verify kernel actually received Linux O_NONBLOCK (0o4000 = 0x0800)
        unsafe extern "C" { fn syscall(num: i64, ...) -> i64; }
        let raw_linux_fl = unsafe { syscall(72 /* SYS_fcntl */, cli as i64, 3 /* F_GETFL */, 0i64) };
        assert_ne!(raw_linux_fl & 0o4000, 0, "Linux kernel must have O_NONBLOCK (0x0800) set");

        // Non-blocking darwin_read on empty TCP socket MUST return -1 with Darwin EAGAIN == 35 (NOT Linux 11!)
        let mut buf = [0u8; 16];
        assert_eq!(crate::posix::darwin_read(cli, buf.as_mut_ptr() as *mut c_void, buf.len()), -1);
        assert_eq!(unsafe { *crate::darwin_error() }, 35, "darwin_read EAGAIN must be Darwin 35");

        // Fill send buffer on non-blocking TCP socket until darwin_write returns -1 -> Darwin EAGAIN == 35!
        let chunk = [0x55u8; 65536];
        let mut hit_eagain = false;
        for _ in 0..512 {
            let w = crate::posix::darwin_write(cli, chunk.as_ptr() as *const c_void, chunk.len());
            if w < 0 {
                assert_eq!(unsafe { *crate::darwin_error() }, 35, "darwin_write EAGAIN must be Darwin 35");
                hit_eagain = true;
                break;
            }
        }
        assert!(hit_eagain, "non-blocking TCP write should hit Darwin EAGAIN (35)");

        assert_eq!(darwin_shutdown(acc, 2), 0);
        crate::posix::darwin_close(acc);
        crate::posix::darwin_close(cli);
        crate::posix::darwin_close(srv);
    }

    #[test]
    fn many_messages_go_and_come_at_once() {
        let mut sv = [-1 as c_int; 2];
        const DATAGRAMS: c_int = 2;
        assert_eq!(darwin_socketpair(1, DATAGRAMS, 0, sv.as_mut_ptr()), 0);
        let head = |iov: *mut Iovec| DarwinMsgHdrX {
            head: DarwinMsgHdr { msg_name: std::ptr::null_mut(), msg_namelen: 0, _pad0: 0, msg_iov: iov.cast(), msg_iovlen: 1, _pad1: 0, msg_control: std::ptr::null_mut(), msg_controllen: 0, msg_flags: 0 },
            length: 0,
        };
        let mut words = [*b"one--", *b"three"];
        let mut from = [3, 5].iter().zip(&mut words).map(|(&n, w)| Iovec { iov_base: w.as_mut_ptr().cast(), iov_len: n }).collect::<Vec<_>>();
        let mut out: Vec<_> = from.iter_mut().map(|v| head(v)).collect();
        assert_eq!(darwin_sendmsg_x(sv[0], out.as_mut_ptr(), 2, 0), 2);
        let mut room = [[0u8; 16]; 3];
        let mut to = room.iter_mut().map(|w| Iovec { iov_base: w.as_mut_ptr().cast(), iov_len: 16 }).collect::<Vec<_>>();
        let mut got: Vec<_> = to.iter_mut().map(|v| head(v)).collect();
        assert_eq!(darwin_recvmsg_x(sv[1], got.as_mut_ptr(), 3, 0), 2, "it does not wait for a third");
        assert_eq!((got[0].length, got[1].length, &room[0][..3], &room[1][..5]), (3, 5, &b"one"[..], &b"three"[..]));
        for f in sv {
            crate::posix::darwin_close(f);
        }
    }

    #[test]
    fn darwin_sendmsg_recvmsg_scm_rights_and_eagain() {
        let mut sv = [-1 as c_int; 2];
        assert_eq!(darwin_socketpair(1 /* AF_UNIX */, 1 /* SOCK_STREAM */, 0, sv.as_mut_ptr()), 0);
        assert_eq!(crate::posix::darwin_fcntl(sv[0], 4 /* F_SETFL */, 0x0004), 0);
        assert_eq!(crate::posix::darwin_fcntl(sv[1], 4 /* F_SETFL */, 0x0004), 0);

        // 1. Empty non-blocking recvmsg must return -1 with Darwin EAGAIN (35)
        let mut rx_byte = [0u8; 1];
        let mut rx_iov = Iovec { iov_base: rx_byte.as_mut_ptr() as *mut c_void, iov_len: 1 };
        let mut rx_hdr = DarwinMsgHdr {
            msg_name: std::ptr::null_mut(),
            msg_namelen: 0,
            _pad0: 0,
            msg_iov: &mut rx_iov as *mut Iovec as *mut c_void,
            msg_iovlen: 1,
            _pad1: 0,
            msg_control: std::ptr::null_mut(),
            msg_controllen: 0,
            msg_flags: 0,
        };
        assert_eq!(darwin_recvmsg(sv[0], &mut rx_hdr, 0), -1);
        assert_eq!(unsafe { *crate::darwin_error() }, 35);

        // 2. Pass a real pipe read fd over Unix socketpair using Darwin 12-byte cmsghdr + SOL_SOCKET=0xffff!
        let mut pfd = [-1 as c_int; 2];
        assert_eq!(crate::posix::darwin_pipe(pfd.as_mut_ptr()), 0);
        let payload = b"scm-ok!";
        assert_eq!(crate::posix::darwin_write(pfd[1], payload.as_ptr() as *const c_void, payload.len()), 7);

        let mut tx_byte = [0x42u8; 1];
        let mut tx_iov = Iovec { iov_base: tx_byte.as_mut_ptr() as *mut c_void, iov_len: 1 };
        // Darwin cmsghdr: cmsg_len(u32)=16, cmsg_level(i32)=0xffff (SOL_SOCKET), cmsg_type(i32)=1 (SCM_RIGHTS), fd(i32)
        let mut d_cmsg = [0u8; 16];
        d_cmsg[0..4].copy_from_slice(&16u32.to_ne_bytes());
        d_cmsg[4..8].copy_from_slice(&(0xffffi32).to_ne_bytes());
        d_cmsg[8..12].copy_from_slice(&(1i32).to_ne_bytes());
        d_cmsg[12..16].copy_from_slice(&pfd[0].to_ne_bytes());

        let tx_hdr = DarwinMsgHdr {
            msg_name: std::ptr::null_mut(),
            msg_namelen: 0,
            _pad0: 0,
            msg_iov: &mut tx_iov as *mut Iovec as *mut c_void,
            msg_iovlen: 1,
            _pad1: 0,
            msg_control: d_cmsg.as_mut_ptr(),
            msg_controllen: d_cmsg.len() as u32,
            msg_flags: 0,
        };
        assert_eq!(darwin_sendmsg(sv[1], &tx_hdr, 0), 1);

        let mut rx_ctrl = [0u8; 64];
        rx_hdr.msg_control = rx_ctrl.as_mut_ptr();
        rx_hdr.msg_controllen = rx_ctrl.len() as u32;
        assert_eq!(darwin_recvmsg(sv[0], &mut rx_hdr, 0), 1);
        assert_eq!(rx_byte[0], 0x42);
        assert_eq!(rx_hdr.msg_controllen, 16);
        assert_eq!(u32::from_ne_bytes(rx_ctrl[0..4].try_into().unwrap()), 16);
        assert_eq!(i32::from_ne_bytes(rx_ctrl[4..8].try_into().unwrap()), 0xffff);
        assert_eq!(i32::from_ne_bytes(rx_ctrl[8..12].try_into().unwrap()), 1);
        let got_fd = i32::from_ne_bytes(rx_ctrl[12..16].try_into().unwrap());
        assert!(got_fd >= 0);

        let mut out = [0u8; 16];
        assert_eq!(crate::posix::darwin_read(got_fd, out.as_mut_ptr() as *mut c_void, out.len()), 7);
        assert_eq!(&out[..7], payload);

        crate::posix::darwin_close(got_fd);
        crate::posix::darwin_close(pfd[0]);
        crate::posix::darwin_close(pfd[1]);
        crate::posix::darwin_close(sv[0]);
        crate::posix::darwin_close(sv[1]);
    }

    #[test]
    fn sendto_zeroes_rdx_siocgifaflag_in6_and_notify_register_fd() {
        // 1. Verify SIOCGIFAFLAG_IN6 (0xc120_6949) & SIOCGIFALIFETIME_IN6 (0xc120_6951) succeed
        let mut in6_ifreq = [0xFFu8; 288];
        assert_eq!(
            crate::posix::darwin_ioctl(-1, 0xc120_6949, in6_ifreq.as_mut_ptr() as usize),
            0
        );
        assert_eq!(i32::from_ne_bytes(in6_ifreq[16..20].try_into().unwrap()), 0);
        assert_eq!(
            crate::posix::darwin_ioctl(-1, 0xc120_6951, in6_ifreq.as_mut_ptr() as usize),
            0
        );
        assert_eq!(&in6_ifreq[16..48], &[0u8; 32]);

        // 2. Verify notify_register_file_descriptor + notify_cancel
        let mut nfd = -1 as c_int;
        let mut ntok = 0 as c_int;
        assert_eq!(
            crate::notify::notify_register_file_descriptor(
                b"com.apple.system.SystemConfiguration.DNSConfiguration\0".as_ptr() as *const c_char,
                &mut nfd,
                0,
                &mut ntok,
            ),
            0
        );
        assert!(nfd >= 0);
        assert!(ntok > 0);
        assert_eq!(crate::notify::notify_cancel(ntok), 0);

        // 3. Verify _sendto trampoline zeroes %rdx (crbug.com/1428430 -> prevents ERR_NETWORK_CHANGED -21!)
        let mut sv = [-1 as c_int; 2];
        assert_eq!(darwin_socketpair(1, 1, 0, sv.as_mut_ptr()), 0);
        let msg = b"tls-client-hello";
        #[cfg(target_arch = "x86_64")]
        {
            let ret: isize;
            let rdx_out: u64;
            unsafe {
                std::arch::asm!(
                    "call rax",
                    inout("rax") darwin_sendto_entry() => ret,
                    in("rdi") sv[0] as u64,
                    in("rsi") msg.as_ptr() as u64,
                    inout("rdx") msg.len() as u64 => rdx_out,
                    in("rcx") 0u64,
                    in("r8") 0u64,
                    in("r9") 0u64,
                    clobber_abi("C"),
                );
            }
            assert_eq!(ret, msg.len() as isize);
            assert_eq!(rdx_out, 0, "_sendto MUST return with %rdx == 0 for Chromium crbug.com/1428430");
        }
        crate::posix::darwin_close(sv[0]);
        crate::posix::darwin_close(sv[1]);

        // 4. Verify non-blocking connect to closed localhost port translates ECONNREFUSED (61) or EINPROGRESS (36)
        let s = darwin_socket(2, 1, 0);
        assert!(s >= 0);
        assert_eq!(crate::posix::darwin_fcntl(s, 4 /* F_SETFL */, 0x0004), 0);
        let mut dst = [0u8; 16];
        dst[0] = 16;
        dst[1] = 2;
        dst[2..4].copy_from_slice(&1u16.to_be_bytes()); // port 1 (closed)
        dst[4..8].copy_from_slice(&[127, 0, 0, 1]);
        let rc = darwin_connect(s, dst.as_ptr(), 16);
        assert_eq!(rc, -1);
        let err = unsafe { *crate::darwin_error() };
        assert!(
            err == 36 /* EINPROGRESS */ || err == 61 /* ECONNREFUSED */,
            "expected Darwin EINPROGRESS (36) or ECONNREFUSED (61), got {err}"
        );
        crate::posix::darwin_close(s);
    }
}
