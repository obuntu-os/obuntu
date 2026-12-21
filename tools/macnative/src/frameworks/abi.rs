//! Translations between the macOS x86_64 ABI and the host glibc ABI.
//! Numbers and struct layouts are the Darwin ones; Linux values come from this machine's headers.

use std::cell::Cell;
use std::ffi::{c_char, c_void, CString};

extern "C" {
    fn dlsym(handle: *mut c_void, name: *const c_char) -> *mut c_void;
    fn __errno_location() -> *mut i32;
}

thread_local! {
    static MAC_ERRNO: Cell<i32> = const { Cell::new(0) };
}

/// Pointer macOS `___error` returns. The int stores a Darwin errno.
pub fn errno_slot() -> *mut i32 {
    MAC_ERRNO.with(|c| c.as_ptr())
}

pub fn set_mac_errno(mac: i32) {
    MAC_ERRNO.with(|c| c.set(mac));
}

pub fn mac_errno() -> i32 {
    MAC_ERRNO.with(|c| c.get())
}

pub fn linux_errno() -> i32 {
    unsafe { *__errno_location() }
}
pub fn clear_linux_errno() {
    unsafe { *__errno_location() = 0 };
}

/// After a Linux call failed, copy its errno across as a Darwin value.
pub fn capture_errno() {
    set_mac_errno(linux_to_mac_errno(linux_errno()));
}

pub fn dlsym_c(name: &str) -> u64 {
    let c = CString::new(name).unwrap_or_default();
    unsafe { dlsym(std::ptr::null_mut(), c.as_ptr()) as u64 }
}

pub fn fp(p: *const ()) -> u64 {
    p as u64
}

// ---------------------------------------------------------------- errno

/// Linux errno -> Darwin errno. Identical values pass through.
pub fn linux_to_mac_errno(e: i32) -> i32 {
    match e {
        11 => 35,  // EAGAIN
        35 => 11,  // EDEADLK
        36 => 63,  // ENAMETOOLONG
        37 => 77,  // ENOLCK
        38 => 78,  // ENOSYS
        39 => 66,  // ENOTEMPTY
        40 => 62,  // ELOOP
        42 => 91,  // ENOMSG
        43 => 90,  // EIDRM
        67 => 97,  // ENOLINK
        71 => 100, // EPROTO
        72 => 95,  // EMULTIHOP
        74 => 94,  // EBADMSG
        75 => 84,  // EOVERFLOW
        84 => 92,  // EILSEQ
        88 => 38,  // ENOTSOCK
        89 => 39,  // EDESTADDRREQ
        90 => 40,  // EMSGSIZE
        91 => 41,  // EPROTOTYPE
        92 => 42,  // ENOPROTOOPT
        93 => 43,  // EPROTONOSUPPORT
        94 => 44,  // ESOCKTNOSUPPORT
        95 => 102, // EOPNOTSUPP
        96 => 46,  // EPFNOSUPPORT
        97 => 47,  // EAFNOSUPPORT
        98 => 48,  // EADDRINUSE
        99 => 49,  // EADDRNOTAVAIL
        100 => 50, // ENETDOWN
        101 => 51, // ENETUNREACH
        102 => 52, // ENETRESET
        103 => 53, // ECONNABORTED
        104 => 54, // ECONNRESET
        105 => 55, // ENOBUFS
        106 => 56, // EISCONN
        107 => 57, // ENOTCONN
        108 => 58, // ESHUTDOWN
        109 => 59, // ETOOMANYREFS
        110 => 60, // ETIMEDOUT
        111 => 61, // ECONNREFUSED
        112 => 64, // EHOSTDOWN
        113 => 65, // EHOSTUNREACH
        114 => 37, // EALREADY
        115 => 36, // EINPROGRESS
        116 => 70, // ESTALE
        122 => 69, // EDQUOT
        125 => 89, // ECANCELED
        130 => 105, // EOWNERDEAD
        131 => 104, // ENOTRECOVERABLE
        x => x,
    }
}

/// Darwin errno -> Linux errno.
pub fn mac_to_linux_errno(e: i32) -> i32 {
    match e {
        35 => 11,  // EAGAIN
        11 => 35,  // EDEADLK
        63 => 36,  // ENAMETOOLONG
        77 => 37,  // ENOLCK
        78 => 38,  // ENOSYS
        66 => 39,  // ENOTEMPTY
        62 => 40,  // ELOOP
        91 => 42,  // ENOMSG
        90 => 43,  // EIDRM
        97 => 67,  // ENOLINK
        100 => 71, // EPROTO
        95 => 72,  // EMULTIHOP
        94 => 74,  // EBADMSG
        84 => 75,  // EOVERFLOW
        92 => 84,  // EILSEQ
        38 => 88,  // ENOTSOCK
        39 => 89,
        40 => 90,
        41 => 91,
        42 => 92,
        43 => 93,
        44 => 94,
        45 | 102 => 95, // ENOTSUP / EOPNOTSUPP
        46 => 96,
        47 => 97,
        48 => 98,
        49 => 99,
        50 => 100,
        51 => 101,
        52 => 102,
        53 => 103,
        54 => 104,
        55 => 105,
        56 => 106,
        57 => 107,
        58 => 108,
        59 => 109,
        60 => 110,
        61 => 111,
        64 => 112,
        65 => 113,
        37 => 114,
        36 => 115,
        70 => 116,
        69 => 122,
        89 => 125,
        105 => 130,
        104 => 131,
        x => x,
    }
}

pub const MAC_ENOENT: i32 = 2;
pub const MAC_EINTR: i32 = 4;
pub const MAC_EBADF: i32 = 9;
pub const MAC_EAGAIN: i32 = 35;
pub const MAC_EINVAL: i32 = 22;
pub const MAC_ENOSYS: i32 = 78;
pub const MAC_ENOTSUP: i32 = 45;
pub const MAC_ENOMEM: i32 = 12;
pub const MAC_ERANGE: i32 = 34;
pub const MAC_EFAULT: i32 = 14;
pub const MAC_ENAMETOOLONG: i32 = 63;
pub const MAC_ENOATTR: i32 = 93;

// ---------------------------------------------------------------- signals

/// Darwin signal number -> Linux signal number. 0 stays 0 (used by kill to probe).
pub fn mac_to_linux_sig(sig: i32) -> i32 {
    match sig {
        0 => 0,
        1..=6 | 8 | 9 | 11 | 13..=15 | 21 | 22 | 24..=28 => sig,
        7 => 34,  // SIGEMT -> realtime, so it does not collide
        10 => 7,  // SIGBUS
        12 => 31, // SIGSYS
        16 => 23, // SIGURG
        17 => 19, // SIGSTOP
        18 => 20, // SIGTSTP
        19 => 18, // SIGCONT
        20 => 17, // SIGCHLD
        23 => 29, // SIGIO
        29 => 35, // SIGINFO
        30 => 10, // SIGUSR1
        31 => 12, // SIGUSR2
        x => x,
    }
}

pub fn linux_to_mac_sig(sig: i32) -> i32 {
    match sig {
        0 => 0,
        1..=6 | 8 | 9 | 11 | 13..=15 | 21 | 22 | 24..=28 => sig,
        7 => 10,  // SIGBUS
        10 => 30, // SIGUSR1
        12 => 31, // SIGUSR2
        16 => 7,  // SIGSTKFLT, only if the kernel raises it
        17 => 20, // SIGCHLD
        18 => 19, // SIGCONT
        19 => 17, // SIGSTOP
        20 => 18, // SIGTSTP
        23 => 16, // SIGURG
        29 => 23, // SIGIO
        30 => 29, // SIGPWR ~ SIGINFO
        31 => 12, // SIGSYS
        34 => 7,  // our SIGEMT
        35 => 29, // our SIGINFO
        x => x,
    }
}

pub fn mac_sa_flags_to_linux(f: i32) -> i32 {
    let mut l = 0;
    if f & 0x0001 != 0 { l |= 0x0800_0000; } // SA_ONSTACK
    if f & 0x0002 != 0 { l |= 0x1000_0000; } // SA_RESTART
    if f & 0x0004 != 0 { l |= i32::MIN; } // SA_RESETHAND
    if f & 0x0008 != 0 { l |= 0x1; } // SA_NOCLDSTOP
    if f & 0x0010 != 0 { l |= 0x4000_0000; } // SA_NODEFER
    if f & 0x0020 != 0 { l |= 0x2; } // SA_NOCLDWAIT
    if f & 0x0040 != 0 { l |= 0x4; } // SA_SIGINFO
    l
}

pub fn linux_sa_flags_to_mac(f: i32) -> i32 {
    let mut m = 0;
    if f & 0x0800_0000 != 0 { m |= 0x0001; }
    if f & 0x1000_0000 != 0 { m |= 0x0002; }
    if f & i32::MIN != 0 { m |= 0x0004; }
    if f & 0x1 != 0 { m |= 0x0008; }
    if f & 0x4000_0000 != 0 { m |= 0x0010; }
    if f & 0x2 != 0 { m |= 0x0020; }
    if f & 0x4 != 0 { m |= 0x0040; }
    m
}

/// Darwin sigset (one u32, bit 0 = signal 1) -> Linux sigset_t bytes.
pub fn mac_sigset_to_linux(mac: u32) -> [u8; 128] {
    let mut out = [0u8; 128];
    for s in 1..32 {
        if mac & (1 << (s - 1)) != 0 {
            let lin = mac_to_linux_sig(s);
            if lin > 0 {
                let bit = (lin - 1) as usize;
                if bit < 1024 {
                    out[bit / 8] |= 1 << (bit % 8);
                }
            }
        }
    }
    out
}

pub fn linux_sigset_to_mac(bytes: &[u8]) -> u32 {
    let mut mac = 0u32;
    for lin in 1..64 {
        let bit = (lin - 1) as usize;
        if bytes.get(bit / 8).copied().unwrap_or(0) & (1 << (bit % 8)) != 0 {
            let m = linux_to_mac_sig(lin);
            if (1..32).contains(&m) {
                mac |= 1 << (m - 1);
            }
        }
    }
    mac
}

// ---------------------------------------------------------------- open / mmap / socket flags

const OPEN_PAIRS: &[(i32, i32)] = &[
    (0x4, 2048),          // O_NONBLOCK
    (0x8, 1024),          // O_APPEND
    (0x40, 8192),         // O_ASYNC
    (0x80, 1_052_672),    // O_SYNC
    (0x100, 131_072),     // O_NOFOLLOW
    (0x200, 64),          // O_CREAT
    (0x400, 512),         // O_TRUNC
    (0x800, 128),         // O_EXCL
    (0x2_0000, 256),      // O_NOCTTY
    (0x10_0000, 65_536),  // O_DIRECTORY
    (0x40_0000, 4096),    // O_DSYNC
    (0x100_0000, 524_288), // O_CLOEXEC
];

pub fn mac_open_to_linux(m: i32) -> i32 {
    let mut l = m & 3;
    for &(mac, lin) in OPEN_PAIRS {
        if m & mac != 0 {
            l |= lin;
        }
    }
    if m & 0x20_0000 != 0 {
        // O_SYMLINK: open the link itself
        l |= 131_072 | 2_097_152; // O_NOFOLLOW | O_PATH
    }
    if m & 0x2000_0000 != 0 {
        l |= 131_072; // O_NOFOLLOW_ANY
    }
    if m & 0x8000 != 0 {
        l |= 2_097_152; // O_EVTONLY ~ O_PATH
    }
    l
}

pub fn linux_open_to_mac(l: i32) -> i32 {
    let mut m = l & 3;
    for &(mac, lin) in OPEN_PAIRS {
        if l & lin != 0 {
            m |= mac;
        }
    }
    m
}

pub fn mac_mmap_to_linux(f: i32) -> i32 {
    let mut l = 0;
    if f & 0x1 != 0 { l |= 0x1; } // SHARED
    if f & 0x2 != 0 { l |= 0x2; } // PRIVATE
    if f & 0x10 != 0 { l |= 0x10; } // FIXED
    if f & 0x1000 != 0 { l |= 0x20; } // ANON
    if f & 0x40 != 0 { l |= 0x4000; } // NORESERVE
    l
}

/// macOS `madvise` advice to Linux. `MADV_FREE` and `MADV_FREE_REUSABLE` (pages the app has
/// finished with) become Linux `MADV_FREE`. `MADV_FREE_REUSE` and `MADV_CAN_REUSE` announce that the
/// app is about to use pages again, which must keep their contents, so they become
/// `MADV_NORMAL`; mapping them to `MADV_FREE` let the kernel zero live heap pages under memory
/// pressure. `MADV_ZERO_WIRED_PAGES` is what Linux already does for anonymous memory.
pub fn mac_madvise_to_linux(a: i32) -> i32 {
    match a {
        5 | 7 => 8,     // MADV_FREE, MADV_FREE_REUSABLE -> MADV_FREE
        6 | 8 | 9 => 0, // MADV_ZERO_WIRED_PAGES, MADV_FREE_REUSE, MADV_CAN_REUSE -> MADV_NORMAL
        10 => 21,       // MADV_PAGEOUT
        x => x,
    }
}

pub fn mac_msync_to_linux(f: i32) -> i32 {
    let mut l = 0;
    if f & 1 != 0 { l |= 1; } // ASYNC
    if f & 2 != 0 { l |= 2; } // INVALIDATE
    if f & 0x10 != 0 { l |= 4; } // SYNC
    l
}

pub fn mac_af_to_linux(f: i32) -> i32 {
    match f {
        30 => 10, // AF_INET6
        x => x,
    }
}

pub fn linux_af_to_mac(f: i32) -> i32 {
    match f {
        10 => 30,
        x => x,
    }
}

pub fn mac_sock_type_to_linux(t: i32) -> i32 {
    let mut l = t & 0xff;
    if t & 0x2000_0000 != 0 { l |= 2048; } // SOCK_NONBLOCK
    if t & 0x1000_0000 != 0 { l |= 524_288; } // SOCK_CLOEXEC
    l
}

pub fn mac_msg_to_linux(f: i32) -> i32 {
    let mut l = 0;
    if f & 0x1 != 0 { l |= 1; } // OOB
    if f & 0x2 != 0 { l |= 2; } // PEEK
    if f & 0x4 != 0 { l |= 4; } // DONTROUTE
    if f & 0x8 != 0 { l |= 0x80; } // EOR
    if f & 0x10 != 0 { l |= 0x20; } // TRUNC
    if f & 0x20 != 0 { l |= 8; } // CTRUNC
    if f & 0x40 != 0 { l |= 0x100; } // WAITALL
    if f & 0x80 != 0 { l |= 0x40; } // DONTWAIT
    if f & 0x8_0000 != 0 { l |= 0x4000; } // NOSIGNAL if a caller sets the linux-like bit
    l
}

pub fn linux_msg_to_mac(f: i32) -> i32 {
    let mut m = 0;
    if f & 1 != 0 { m |= 0x1; }
    if f & 2 != 0 { m |= 0x2; }
    if f & 4 != 0 { m |= 0x4; }
    if f & 0x80 != 0 { m |= 0x8; }
    if f & 0x20 != 0 { m |= 0x10; }
    if f & 8 != 0 { m |= 0x20; }
    if f & 0x100 != 0 { m |= 0x40; }
    if f & 0x40 != 0 { m |= 0x80; }
    m
}

/// Darwin SOL_SOCKET is 0xffff. Option numbers differ too.
pub fn mac_socklevel_to_linux(level: i32) -> i32 {
    if level == 0xffff { 1 } else { level }
}

pub fn mac_so_to_linux(opt: i32) -> Option<i32> {
    Some(match opt {
        0x0001 => 1,    // DEBUG
        0x0002 => 30,   // ACCEPTCONN
        0x0004 => 2,    // REUSEADDR
        0x0008 => 9,    // KEEPALIVE
        0x0010 => 5,    // DONTROUTE
        0x0020 => 6,    // BROADCAST
        0x0080 => 13,   // LINGER
        0x0100 => 10,   // OOBINLINE
        0x0200 => 15,   // REUSEPORT
        0x0400 => 29,   // TIMESTAMP
        0x1001 => 7,    // SNDBUF
        0x1002 => 8,    // RCVBUF
        0x1005 => 21,   // SNDTIMEO
        0x1006 => 20,   // RCVTIMEO
        0x1007 => 4,    // ERROR
        0x1008 => 3,    // TYPE
        0x1022 => -1,   // NOSIGPIPE, handled by the caller
        _ => return None,
    })
}

pub fn mac_sa_to_linux(src: &[u8]) -> Vec<u8> {
    if src.len() < 2 {
        return src.to_vec();
    }
    let fam = mac_af_to_linux(src[1] as i32);
    let mut o = src.to_vec();
    let min = match fam {
        2 => 16,
        10 => 28,
        _ => o.len(),
    };
    if o.len() < min {
        o.resize(min, 0);
    }
    o[0] = (fam & 0xff) as u8;
    o[1] = ((fam >> 8) & 0xff) as u8;
    o
}

pub fn linux_sa_to_mac(src: &[u8]) -> Vec<u8> {
    if src.len() < 2 {
        return src.to_vec();
    }
    let fam = linux_af_to_mac(i32::from(u16::from_le_bytes([src[0], src[1]])));
    let mut o = src.to_vec();
    let len = match fam {
        2 => 16,
        30 => 28,
        1 => {
            let n = src[2..].iter().position(|&c| c == 0).unwrap_or(src.len().saturating_sub(2));
            (2 + n).min(255)
        }
        _ => src.len().min(255),
    };
    if o.len() < len {
        o.resize(len, 0);
    }
    o[0] = len as u8;
    o[1] = fam as u8;
    o
}

// ---------------------------------------------------------------- fcntl / flock

pub fn mac_flock_to_linux(cmd: i32) -> Option<i32> {
    Some(match cmd {
        0 => 0,    // F_DUPFD
        1 => 1,    // F_GETFD
        2 => 2,    // F_SETFD
        3 => 3,    // F_GETFL
        4 => 4,    // F_SETFL
        5 => 9,    // F_GETOWN
        6 => 8,    // F_SETOWN
        7 => 5,    // F_GETLK
        8 => 6,    // F_SETLK
        9 => 7,    // F_SETLKW
        67 => 1030, // F_DUPFD_CLOEXEC
        90 => 37,  // F_OFD_SETLK
        91 => 38,  // F_OFD_SETLKW
        92 => 36,  // F_OFD_GETLK
        _ => return None,
    })
}

fn mac_ltype_to_linux(t: i16) -> i16 {
    match t {
        1 => 0, // RDLCK
        3 => 1, // WRLCK
        2 => 2, // UNLCK
        x => x,
    }
}

fn linux_ltype_to_mac(t: i16) -> i16 {
    match t {
        0 => 1,
        1 => 3,
        2 => 2,
        x => x,
    }
}

/// Darwin `struct flock` (24 bytes) -> Linux `struct flock` (32 bytes).
pub fn mac_flock_bytes_to_linux(m: &[u8]) -> [u8; 32] {
    let mut o = [0u8; 32];
    if m.len() < 24 {
        return o;
    }
    let start = &m[0..8];
    let len = &m[8..16];
    let pid = i32::from_le_bytes(m[16..20].try_into().unwrap());
    let typ = i16::from_le_bytes(m[20..22].try_into().unwrap());
    let whence = i16::from_le_bytes(m[22..24].try_into().unwrap());
    o[0..2].copy_from_slice(&mac_ltype_to_linux(typ).to_le_bytes());
    o[2..4].copy_from_slice(&whence.to_le_bytes());
    o[8..16].copy_from_slice(start);
    o[16..24].copy_from_slice(len);
    o[24..28].copy_from_slice(&pid.to_le_bytes());
    o
}

pub fn linux_flock_bytes_to_mac(l: &[u8]) -> [u8; 24] {
    let mut o = [0u8; 24];
    if l.len() < 28 {
        return o;
    }
    let typ = i16::from_le_bytes(l[0..2].try_into().unwrap());
    let whence = i16::from_le_bytes(l[2..4].try_into().unwrap());
    o[0..8].copy_from_slice(&l[8..16]);
    o[8..16].copy_from_slice(&l[16..24]);
    o[16..20].copy_from_slice(&l[24..28]);
    o[20..22].copy_from_slice(&linux_ltype_to_mac(typ).to_le_bytes());
    o[22..24].copy_from_slice(&whence.to_le_bytes());
    o
}

pub fn mac_ioctl_to_linux(req: u64) -> u64 {
    match req as u32 {
        0x4004_667f => 0x541B, // FIONREAD
        0x8004_667e => 0x5421, // FIONBIO
        0x4008_7468 => 0x5413, // TIOCGWINSZ
        0x8008_7467 => 0x5414, // TIOCSWINSZ
        x => x as u64,
    }
}

// ---------------------------------------------------------------- clock, rlimit, locale, fnmatch

pub fn mac_clock_to_linux(id: i32) -> i32 {
    match id {
        0 => 0,  // REALTIME
        4 | 5 | 6 | 8 | 9 => 1, // monotonic family
        12 => 2, // process cputime
        16 => 3, // thread cputime
        x => x,
    }
}

pub fn mac_rlimit_to_linux(r: i32) -> i32 {
    match r {
        0..=4 => r,
        5 => 9, // RLIMIT_AS
        6 => 8, // MEMLOCK
        7 => 6, // NPROC
        8 => 7, // NOFILE
        x => x,
    }
}

/// Darwin `LC_*` category -> Linux category. `LC_ALL` is 0 on Darwin and 6 on Linux.
pub fn mac_lc_to_linux(c: i32) -> i32 {
    match c {
        0 => 6, // ALL
        1 => 3, // COLLATE
        2 => 0, // CTYPE
        3 => 4, // MONETARY
        4 => 1, // NUMERIC
        5 => 2, // TIME
        6 => 5, // MESSAGES
        x => x,
    }
}

pub fn mac_lc_mask_to_linux(mask: i32) -> i32 {
    let mut l = 0;
    for bit in 0..7 {
        if mask & (1 << bit) != 0 {
            let cat = mac_lc_to_linux(bit);
            if (0..32).contains(&cat) {
                l |= 1 << cat;
            }
        }
    }
    l
}

pub fn mac_fnmatch_to_linux(f: i32) -> i32 {
    let mut l = 0;
    if f & 0x1 != 0 { l |= 2; } // NOESCAPE
    if f & 0x2 != 0 { l |= 1; } // PATHNAME
    if f & 0x4 != 0 { l |= 4; } // PERIOD
    if f & 0x8 != 0 { l |= 8; } // LEADING_DIR
    if f & 0x10 != 0 { l |= 16; } // CASEFOLD
    l
}

pub fn mac_ai_flags_to_linux(f: i32) -> i32 {
    let mut l = 0;
    if f & 0x1 != 0 { l |= 0x1; } // PASSIVE
    if f & 0x2 != 0 { l |= 0x2; } // CANONNAME
    if f & 0x4 != 0 { l |= 0x4; } // NUMERICHOST
    if f & 0x8 != 0 { l |= 0x400; } // NUMERICSERV
    if f & 0x100 != 0 { l |= 0x10; } // ALL
    if f & 0x400 != 0 { l |= 0x20; } // ADDRCONFIG
    if f & 0x800 != 0 { l |= 0x8; } // V4MAPPED
    if f & 0x200 != 0 { l |= 0x8; } // V4MAPPED_CFG ~ V4MAPPED
    l
}

pub fn linux_eai_to_mac(e: i32) -> i32 {
    match e {
        0 => 0,
        -1 => 3,
        -2 => 8,
        -3 => 2,
        -4 => 4,
        -6 => 5,
        -7 => 10,
        -8 => 9,
        -10 => 6,
        -11 => 11,
        -12 => 14,
        x if x < 0 => 4,
        x => x,
    }
}

pub fn mac_ni_flags_to_linux(f: i32) -> i32 {
    let mut l = 0;
    if f & 0x1 != 0 { l |= 4; } // NOFQDN
    if f & 0x2 != 0 { l |= 1; } // NUMERICHOST
    if f & 0x4 != 0 { l |= 8; } // NAMEREQD
    if f & 0x8 != 0 { l |= 2; } // NUMERICSERV
    if f & 0x10 != 0 { l |= 16; } // DGRAM
    l
}

pub fn mac_iff_to_from_linux(f: u32) -> u32 {
    let mut m = f & !(0x1000);
    if f & 0x1000 != 0 {
        m |= 0x8000; // IFF_MULTICAST
    }
    m
}

// ---------------------------------------------------------------- stat / dirent

#[derive(Clone, Copy, Debug)]
pub struct StatFields {
    pub dev: u64,
    pub ino: u64,
    pub mode: u32,
    pub nlink: u64,
    pub uid: u32,
    pub gid: u32,
    pub rdev: u64,
    pub size: i64,
    pub blksize: i64,
    pub blocks: i64,
    pub atime: i64,
    pub atime_nsec: i64,
    pub mtime: i64,
    pub mtime_nsec: i64,
    pub ctime: i64,
    pub ctime_nsec: i64,
}

fn put_u16(b: &mut [u8], o: usize, v: u16) { b[o..o + 2].copy_from_slice(&v.to_le_bytes()); }
fn put_u32(b: &mut [u8], o: usize, v: u32) { b[o..o + 4].copy_from_slice(&v.to_le_bytes()); }
fn put_u64(b: &mut [u8], o: usize, v: u64) { b[o..o + 8].copy_from_slice(&v.to_le_bytes()); }
fn put_i64(b: &mut [u8], o: usize, v: i64) { b[o..o + 8].copy_from_slice(&v.to_le_bytes()); }

/// Write a Darwin `stat` (64-bit inode, 144 bytes).
pub fn write_mac_stat(dst: &mut [u8], s: &StatFields) {
    if dst.len() < 144 {
        return;
    }
    dst[..144].fill(0);
    put_u32(dst, 0, s.dev as u32);
    put_u16(dst, 4, s.mode as u16);
    put_u16(dst, 6, s.nlink as u16);
    put_u64(dst, 8, s.ino);
    put_u32(dst, 16, s.uid);
    put_u32(dst, 20, s.gid);
    put_u32(dst, 24, s.rdev as u32);
    put_i64(dst, 32, s.atime);
    put_i64(dst, 40, s.atime_nsec);
    put_i64(dst, 48, s.mtime);
    put_i64(dst, 56, s.mtime_nsec);
    put_i64(dst, 64, s.ctime);
    put_i64(dst, 72, s.ctime_nsec);
    // birthtime left zero
    put_i64(dst, 96, s.size);
    put_i64(dst, 104, s.blocks);
    put_u32(dst, 112, s.blksize as u32);
}

/// Parse the glibc x86_64 `struct stat` (144 bytes, offsets from this host).
pub fn parse_linux_stat(b: &[u8]) -> StatFields {
    let u64at = |o: usize| u64::from_le_bytes(b[o..o + 8].try_into().unwrap());
    let i64at = |o: usize| i64::from_le_bytes(b[o..o + 8].try_into().unwrap());
    let u32at = |o: usize| u32::from_le_bytes(b[o..o + 4].try_into().unwrap());
    StatFields {
        dev: u64at(0),
        ino: u64at(8),
        nlink: u64at(16),
        mode: u32at(24),
        uid: u32at(28),
        gid: u32at(32),
        rdev: u64at(40),
        size: i64at(48),
        blksize: i64at(56),
        blocks: i64at(64),
        atime: i64at(72),
        atime_nsec: i64at(80),
        mtime: i64at(88),
        mtime_nsec: i64at(96),
        ctime: i64at(104),
        ctime_nsec: i64at(112),
    }
}

/// Fill a Darwin `dirent` and return `d_reclen`.
pub fn write_mac_dirent(dst: &mut [u8], ino: u64, off: u64, typ: u8, name: &[u8]) -> u16 {
    let reclen = ((21 + name.len() + 1 + 3) & !3) as u16;
    if dst.len() < reclen as usize {
        return 0;
    }
    dst[..reclen as usize].fill(0);
    put_u64(dst, 0, ino);
    put_u64(dst, 8, off);
    put_u16(dst, 16, reclen);
    put_u16(dst, 18, name.len() as u16);
    dst[20] = typ;
    dst[21..21 + name.len()].copy_from_slice(name);
    reclen
}

pub const MAC_DIRENT_SIZE: usize = 1048;

// ---------------------------------------------------------------- termios

fn map_bits(v: u64, pairs: &[(u64, u64)]) -> u64 {
    let mut o = 0;
    for &(from, to) in pairs {
        if v & from != 0 {
            o |= to;
        }
    }
    o
}

const IFLAG_M2L: &[(u64, u64)] = &[
    (0x1, 0x1), (0x2, 0x2), (0x4, 0x4), (0x8, 0x8), (0x10, 0x10), (0x20, 0x20), (0x40, 0x40),
    (0x80, 0x80), (0x100, 0x100), (0x200, 0x400), (0x400, 0x1000), (0x800, 0x800), (0x2000, 0x2000),
    (0x4000, 0x4000),
];
const IFLAG_L2M: &[(u64, u64)] = &[
    (0x1, 0x1), (0x2, 0x2), (0x4, 0x4), (0x8, 0x8), (0x10, 0x10), (0x20, 0x20), (0x40, 0x40),
    (0x80, 0x80), (0x100, 0x100), (0x400, 0x200), (0x1000, 0x400), (0x800, 0x800), (0x2000, 0x2000),
    (0x4000, 0x4000),
];
const OFLAG_M2L: &[(u64, u64)] = &[(0x1, 0x1), (0x2, 0x4), (0x10, 0x8), (0x20, 0x10), (0x40, 0x20)];
const OFLAG_L2M: &[(u64, u64)] = &[(0x1, 0x1), (0x4, 0x2), (0x8, 0x10), (0x10, 0x20), (0x20, 0x40)];
const CFLAG_M2L: &[(u64, u64)] = &[
    (0x100, 0x10), (0x200, 0x20), (0x400, 0x40), (0x800, 0x80), (0x1000, 0x100), (0x2000, 0x200),
    (0x4000, 0x400), (0x8000, 0x800),
];
const CFLAG_L2M: &[(u64, u64)] = &[
    (0x10, 0x100), (0x20, 0x200), (0x40, 0x400), (0x80, 0x800), (0x100, 0x1000), (0x200, 0x2000),
    (0x400, 0x4000), (0x800, 0x8000),
];
const LFLAG_M2L: &[(u64, u64)] = &[
    (0x1, 0x800), (0x2, 0x10), (0x4, 0x20), (0x8, 0x8), (0x10, 0x40), (0x20, 0x400), (0x40, 0x200),
    (0x80, 0x1), (0x100, 0x2), (0x400, 0x8000),
];
const LFLAG_L2M: &[(u64, u64)] = &[
    (0x800, 0x1), (0x10, 0x2), (0x20, 0x4), (0x8, 0x8), (0x40, 0x10), (0x400, 0x20), (0x200, 0x40),
    (0x1, 0x80), (0x2, 0x100), (0x8000, 0x400),
];

/// Darwin c_cc index -> Linux c_cc index.
const CC_M2L: &[(usize, usize)] = &[
    (0, 4), (1, 11), (2, 16), (3, 2), (4, 14), (5, 3), (6, 12), (8, 0), (9, 1), (10, 10), (12, 8),
    (13, 9), (14, 15), (15, 13), (16, 6), (17, 5),
];

pub fn mac_termios_to_linux(mac: &[u8], lin: &mut [u8]) {
    if mac.len() < 72 || lin.len() < 60 {
        return;
    }
    lin[..60].fill(0);
    let ifl = u64::from_le_bytes(mac[0..8].try_into().unwrap());
    let ofl = u64::from_le_bytes(mac[8..16].try_into().unwrap());
    let cfl = u64::from_le_bytes(mac[16..24].try_into().unwrap());
    let lfl = u64::from_le_bytes(mac[24..32].try_into().unwrap());
    lin[0..4].copy_from_slice(&(map_bits(ifl, IFLAG_M2L) as u32).to_le_bytes());
    lin[4..8].copy_from_slice(&(map_bits(ofl, OFLAG_M2L) as u32).to_le_bytes());
    let mut c = map_bits(cfl, CFLAG_M2L) as u32;
    // CS8 is 0x300 on Darwin (both size bits). The pair table sets 0x30.
    if cfl & 0x300 == 0x300 {
        c = (c & !0x30) | 0x30;
    }
    lin[8..12].copy_from_slice(&c.to_le_bytes());
    lin[12..16].copy_from_slice(&(map_bits(lfl, LFLAG_M2L) as u32).to_le_bytes());
    for &(mi, li) in CC_M2L {
        if 17 + li < 60 {
            lin[17 + li] = mac[32 + mi];
        }
    }
}

pub fn linux_termios_to_mac(lin: &[u8], mac: &mut [u8], ispeed: u64, ospeed: u64) {
    if lin.len() < 49 || mac.len() < 72 {
        return;
    }
    mac[..72].fill(0);
    let ifl = u32::from_le_bytes(lin[0..4].try_into().unwrap()) as u64;
    let ofl = u32::from_le_bytes(lin[4..8].try_into().unwrap()) as u64;
    let cfl = u32::from_le_bytes(lin[8..12].try_into().unwrap()) as u64;
    let lfl = u32::from_le_bytes(lin[12..16].try_into().unwrap()) as u64;
    mac[0..8].copy_from_slice(&map_bits(ifl, IFLAG_L2M).to_le_bytes());
    mac[8..16].copy_from_slice(&map_bits(ofl, OFLAG_L2M).to_le_bytes());
    mac[16..24].copy_from_slice(&map_bits(cfl, CFLAG_L2M).to_le_bytes());
    mac[24..32].copy_from_slice(&map_bits(lfl, LFLAG_L2M).to_le_bytes());
    for &(mi, li) in CC_M2L {
        mac[32 + mi] = lin[17 + li];
    }
    mac[56..64].copy_from_slice(&ispeed.to_le_bytes());
    mac[64..72].copy_from_slice(&ospeed.to_le_bytes());
}

pub fn linux_baud_to_number(b: u32) -> u64 {
    match b & 0o10017 {
        0 => 0,
        1 => 50,
        2 => 75,
        3 => 110,
        4 => 134,
        5 => 150,
        6 => 200,
        7 => 300,
        8 => 600,
        9 => 1200,
        10 => 1800,
        11 => 2400,
        12 => 4800,
        13 => 9600,
        14 => 19200,
        15 => 38400,
        0o10001 => 57600,
        0o10002 => 115200,
        0o10003 => 230400,
        0o10004 => 460800,
        0o10005 => 500000,
        0o10006 => 576000,
        0o10007 => 921600,
        0o10010 => 1_000_000,
        0o10011 => 1_152_000,
        0o10012 => 1_500_000,
        0o10013 => 2_000_000,
        0o10014 => 2_500_000,
        0o10015 => 3_000_000,
        0o10016 => 3_500_000,
        0o10017 => 4_000_000,
        _ => 0,
    }
}

pub fn number_to_linux_baud(n: u64) -> u32 {
    match n {
        0 => 0,
        50 => 1,
        75 => 2,
        110 => 3,
        134 => 4,
        150 => 5,
        200 => 6,
        300 => 7,
        600 => 8,
        1200 => 9,
        1800 => 10,
        2400 => 11,
        4800 => 12,
        9600 => 13,
        19200 => 14,
        38400 => 15,
        57600 => 0o10001,
        115200 => 0o10002,
        230400 => 0o10003,
        460800 => 0o10004,
        _ => 15, // a safe default rather than a garbage encoding
    }
}

/// Darwin `tcflush` queue selector is one higher than Linux.
pub fn mac_tcflush_to_linux(q: i32) -> i32 {
    match q {
        1 => 0,
        2 => 1,
        3 => 2,
        x => x,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn errno_again_and_timeout() {
        assert_eq!(linux_to_mac_errno(11), 35);
        assert_eq!(linux_to_mac_errno(110), 60);
        assert_eq!(linux_to_mac_errno(35), 11);
        assert_eq!(linux_to_mac_errno(2), 2);
        assert_eq!(linux_to_mac_errno(22), 22);
        assert_eq!(mac_to_linux_errno(35), 11);
        assert_eq!(mac_to_linux_errno(60), 110);
        assert_eq!(mac_to_linux_errno(102), 95);
        assert_eq!(mac_to_linux_errno(45), 95);
    }

    #[test]
    fn signal_numbers() {
        assert_eq!(mac_to_linux_sig(20), 17); // SIGCHLD
        assert_eq!(linux_to_mac_sig(17), 20);
        assert_eq!(mac_to_linux_sig(30), 10); // SIGUSR1
        assert_eq!(linux_to_mac_sig(10), 30);
        assert_eq!(mac_to_linux_sig(10), 7); // SIGBUS
        assert_eq!(linux_to_mac_sig(7), 10);
        assert_eq!(mac_to_linux_sig(0), 0);
        assert_eq!(mac_to_linux_sig(2), 2);
        let mask = mac_sigset_to_linux(1 << 19); // bit of SIGCHLD (20)
        assert_ne!(mask[(17 - 1) / 8] & (1 << ((17 - 1) % 8)), 0);
    }

    #[test]
    fn open_and_mmap_flags() {
        let mac = 0x200 | 0x400 | 0x100_0000 | 2; // CREAT|TRUNC|CLOEXEC|RDWR
        let lin = mac_open_to_linux(mac);
        assert_eq!(lin & 3, 2);
        assert_ne!(lin & 64, 0);
        assert_ne!(lin & 512, 0);
        assert_ne!(lin & 524_288, 0);
        assert_eq!(linux_open_to_mac(lin) & (0x200 | 0x400 | 0x100_0000 | 3), mac);
        assert_eq!(mac_mmap_to_linux(0x1002), 0x22); // PRIVATE|ANON
        assert_eq!(mac_madvise_to_linux(5), 8);
        assert_eq!(mac_madvise_to_linux(7), 8); // FREE_REUSABLE: pages may go
        assert_eq!(mac_madvise_to_linux(8), 0); // FREE_REUSE: pages are live again
        assert_eq!(mac_madvise_to_linux(9), 0);
        assert_eq!(mac_madvise_to_linux(4), 4);
        assert_eq!(mac_msync_to_linux(0x10), 4);
    }

    #[test]
    fn sockaddr_inet6_family() {
        let mut mac = [0u8; 28];
        mac[0] = 28;
        mac[1] = 30;
        mac[2] = 0x1f;
        mac[3] = 0x90;
        mac[4] = 1;
        let lin = mac_sa_to_linux(&mac);
        assert_eq!(lin[0], 10);
        assert_eq!(lin[1], 0);
        assert_eq!(&lin[2..8], &mac[2..8]);
        let back = linux_sa_to_mac(&lin);
        assert_eq!(back[0], 28);
        assert_eq!(back[1], 30);
        assert_eq!(&back[2..8], &mac[2..8]);
    }

    #[test]
    fn flock_layout_and_type() {
        let mut mac = [0u8; 24];
        mac[0..8].copy_from_slice(&100i64.to_le_bytes());
        mac[8..16].copy_from_slice(&50i64.to_le_bytes());
        mac[16..20].copy_from_slice(&7i32.to_le_bytes());
        mac[20..22].copy_from_slice(&3i16.to_le_bytes()); // WRLCK
        mac[22..24].copy_from_slice(&1i16.to_le_bytes()); // SEEK_CUR
        let lin = mac_flock_bytes_to_linux(&mac);
        assert_eq!(i16::from_le_bytes(lin[0..2].try_into().unwrap()), 1);
        assert_eq!(i64::from_le_bytes(lin[8..16].try_into().unwrap()), 100);
        assert_eq!(i32::from_le_bytes(lin[24..28].try_into().unwrap()), 7);
        let back = linux_flock_bytes_to_mac(&lin);
        assert_eq!(i16::from_le_bytes(back[20..22].try_into().unwrap()), 3);
        assert_eq!(mac_flock_to_linux(9), Some(7));
        assert_eq!(mac_flock_to_linux(67), Some(1030));
    }

    #[test]
    fn stat_and_dirent_layouts() {
        let s = StatFields {
            dev: 1,
            ino: 0x1000_0000_0002,
            mode: 0o100644,
            nlink: 1,
            uid: 10,
            gid: 20,
            rdev: 0,
            size: 1234,
            blksize: 4096,
            blocks: 8,
            atime: 10,
            atime_nsec: 11,
            mtime: 20,
            mtime_nsec: 21,
            ctime: 30,
            ctime_nsec: 31,
        };
        let mut b = [0u8; 144];
        write_mac_stat(&mut b, &s);
        assert_eq!(u64::from_le_bytes(b[8..16].try_into().unwrap()), s.ino);
        assert_eq!(u16::from_le_bytes(b[4..6].try_into().unwrap()), 0o100644);
        assert_eq!(i64::from_le_bytes(b[96..104].try_into().unwrap()), 1234);
        assert_eq!(i64::from_le_bytes(b[48..56].try_into().unwrap()), 20);
        let mut d = [0u8; 64];
        let n = write_mac_dirent(&mut d, 9, 16, 8, b"hi");
        assert!(n >= 24);
        assert_eq!(d[20], 8);
        assert_eq!(u16::from_le_bytes(d[18..20].try_into().unwrap()), 2);
        assert_eq!(&d[21..23], b"hi");
    }

    #[test]
    fn clock_rlimit_locale_fnmatch() {
        assert_eq!(mac_clock_to_linux(6), 1);
        assert_eq!(mac_clock_to_linux(0), 0);
        assert_eq!(mac_rlimit_to_linux(8), 7);
        assert_eq!(mac_rlimit_to_linux(5), 9);
        assert_eq!(mac_lc_to_linux(0), 6);
        assert_eq!(mac_lc_to_linux(2), 0);
        assert_eq!(mac_fnmatch_to_linux(0x1), 2);
        assert_eq!(mac_fnmatch_to_linux(0x2), 1);
        assert_eq!(mac_sock_type_to_linux(1 | 0x1000_0000) & 524_288, 524_288);
        assert_eq!(mac_af_to_linux(30), 10);
        assert_eq!(linux_baud_to_number(13), 9600);
        assert_eq!(number_to_linux_baud(115200), 0o10002);
        assert_eq!(mac_tcflush_to_linux(1), 0);
    }

    #[test]
    fn linux_stat_parse_round_trip_fields() {
        let mut raw = [0u8; 144];
        raw[8..16].copy_from_slice(&99u64.to_le_bytes());
        raw[24..28].copy_from_slice(&0o100755u32.to_le_bytes());
        raw[48..56].copy_from_slice(&77i64.to_le_bytes());
        let s = parse_linux_stat(&raw);
        assert_eq!(s.ino, 99);
        assert_eq!(s.mode, 0o100755);
        assert_eq!(s.size, 77);
    }
}
