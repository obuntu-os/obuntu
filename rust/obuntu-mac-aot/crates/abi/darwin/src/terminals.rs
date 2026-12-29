//! Terminals: what a program asks of one with `ioctl`, whose numbers are a Mac's own, and the
//! functions that make one for another program to run in.

use crate::libc_differs::{tcgetattr, tcsetattr, DarwinTerm};
use crate::sysctl::linux_to_darwin_errno;
use std::collections::HashMap;
use std::ffi::{c_char, c_int, c_void};

mod host {
    use super::*;
    extern "C" {
        pub fn ioctl(fd: c_int, request: u64, ...) -> c_int;
        pub fn openpty(master: *mut c_int, slave: *mut c_int, name: *mut c_char, settings: *const c_void, size: *const c_void) -> c_int;
        pub fn forkpty(master: *mut c_int, name: *mut c_char, settings: *const c_void, size: *const c_void) -> c_int;
        pub fn grantpt(fd: c_int) -> c_int;
        pub fn unlockpt(fd: c_int) -> c_int;
        pub fn ptsname_r(fd: c_int, to: *mut c_char, n: usize) -> c_int;
        pub fn tcflush(fd: c_int, which: c_int) -> c_int;
        pub fn tcdrain(fd: c_int) -> c_int;
        pub fn __errno_location() -> *mut c_int;
    }
}
fn done(r: c_int) -> c_int {
    if r == -1 {
        // SAFETY: this thread's own.
        unsafe { *host::__errno_location() = linux_to_darwin_errno(*host::__errno_location()) };
    }
    r
}

/// Requests that are the same but for their numbers.
const SAME: [(u32, u64); 24] = [
    (0x2000_7461, 0x540e), // TIOCSCTTY
    (0x2000_7471, 0x5422), // TIOCNOTTY
    (0x2000_740d, 0x540c), // TIOCEXCL
    (0x2000_740e, 0x540d), // TIOCNXCL
    (0x4004_7463, 0x5429), // TIOCGSID
    (0x4004_7473, 0x5411), // TIOCOUTQ
    (0x8001_7472, 0x5412), // TIOCSTI
    (0x8004_7470, 0x5420), // TIOCPKT
    (0x8004_7462, 0x541d), // TIOCCONS
    (0x4004_746a, 0x5415), // TIOCMGET
    (0x8004_746c, 0x5416), // TIOCMBIS
    (0x8004_746b, 0x5417), // TIOCMBIC
    (0x8004_746d, 0x5418), // TIOCMSET
    (0x2000_747b, 0x5427), // TIOCSBRK
    (0x2000_747a, 0x5428), // TIOCCBRK
    (0x4008_7468, 0x5413), // TIOCGWINSZ
    (0x8008_7467, 0x5414), // TIOCSWINSZ
    (0x4004_7477, 0x540f), // TIOCGPGRP
    (0x8004_7476, 0x5410), // TIOCSPGRP
    (0x8004_667d, 0x5452), // FIOASYNC
    (0x4004_667b, 0x8903), // FIOGETOWN
    (0x8004_667c, 0x8901), // FIOSETOWN
    (0x4004_7307, 0x8905), // SIOCATMARK
    (0x4004_667f, 0x541b), // FIONREAD
];
/// Answers a terminal's request; `None` when it is not one.
pub(crate) fn request(fd: c_int, request: u32, arg: usize) -> Option<c_int> {
    const GRANT: u32 = 0x2000_7454;
    const UNLOCK: u32 = 0x2000_7452;
    const NAME: u32 = 0x4080_7453;
    const GET: u32 = 0x4048_7413;
    const SET: [u32; 3] = [0x8048_7414, 0x8048_7415, 0x8048_7416];
    const FLUSH: u32 = 0x8004_7410;
    const DRAIN: u32 = 0x2000_745e;
    if let Some(s) = SAME.iter().find(|s| s.0 == request) {
        // SAFETY: the same request with the same argument.
        return Some(done(unsafe { host::ioctl(fd, s.1, arg) }));
    }
    // SAFETY: each is given what it is documented to get.
    unsafe {
        Some(match request {
            GRANT => done(host::grantpt(fd)),
            UNLOCK => done(host::unlockpt(fd)),
            NAME => {
                const ROOM: usize = 128;
                match host::ptsname_r(fd, arg as *mut c_char, ROOM) {
                    0 => 0,
                    e => {
                        *host::__errno_location() = e;
                        done(-1)
                    }
                }
            }
            GET => tcgetattr(fd, arg as *mut DarwinTerm),
            r if SET.contains(&r) => tcsetattr(fd, (r - SET[0]) as c_int, arg as *const DarwinTerm),
            FLUSH => {
                // What was typed, what is to be shown, or both.
                let which = if arg == 0 { 3 } else { *(arg as *const c_int) };
                done(host::tcflush(fd, match which { 1 => 0, 2 => 1, _ => 2 }))
            }
            DRAIN => done(host::tcdrain(fd)),
            _ => return None,
        })
    }
}

extern "C" fn openpty(master: *mut c_int, slave: *mut c_int, name: *mut c_char, settings: *const DarwinTerm, size: *const c_void) -> c_int {
    // SAFETY: the caller's variables.
    unsafe {
        let r = done(host::openpty(master, slave, name, std::ptr::null(), size));
        if r == 0 && !settings.is_null() {
            tcsetattr(*slave, 0, settings);
        }
        r
    }
}
extern "C" fn forkpty(master: *mut c_int, name: *mut c_char, settings: *const DarwinTerm, size: *const c_void) -> c_int {
    // SAFETY: as above. In the new process the terminal is what it reads from.
    unsafe {
        let pid = done(host::forkpty(master, name, std::ptr::null(), size));
        if pid == 0 && !settings.is_null() {
            tcsetattr(0, 0, settings);
        }
        pid
    }
}
/// Has everything pass through as it is, in a Mac's own flags.
extern "C" fn cfmakeraw(t: *mut DarwinTerm) {
    // SAFETY: the caller's settings.
    let Some(t) = (unsafe { t.as_mut() }) else { return };
    const IGNBRK: u64 = 1;
    /// IMAXBEL, IXOFF, INPCK, BRKINT, PARMRK, ISTRIP, INLCR, IGNCR, ICRNL, IXON, IGNPAR.
    const INPUT: u64 = 0x2000 | 0x400 | 0x10 | 2 | 8 | 0x20 | 0x40 | 0x80 | 0x100 | 0x200 | 4;
    /// ECHO, ECHOE, ECHOK, ECHONL, ICANON, ISIG, IEXTEN, NOFLSH, TOSTOP, PENDIN.
    const USER: u64 = 8 | 2 | 4 | 0x10 | 0x100 | 0x80 | 0x400 | 0x8000_0000 | 0x40_0000 | 0x2000_0000;
    const OPOST: u64 = 1;
    /// CSIZE and PARENB; CS8 and CREAD.
    const LINE: (u64, u64) = (0x300 | 0x1000, 0x300 | 0x800);
    t.flags[0] = t.flags[0] & !INPUT | IGNBRK;
    t.flags[1] &= !OPOST;
    t.flags[2] = t.flags[2] & !LINE.0 | LINE.1;
    t.flags[3] &= !USER;
    const LEAST: usize = 16;
    const TIME: usize = 17;
    (t.keys[LEAST], t.keys[TIME]) = (1, 0);
}
extern "C" fn input_speed(t: *const DarwinTerm) -> u64 {
    // SAFETY: the caller's settings.
    unsafe { t.as_ref() }.map_or(0, |t| t.speeds[0])
}
extern "C" fn output_speed(t: *const DarwinTerm) -> u64 {
    // SAFETY: as above.
    unsafe { t.as_ref() }.map_or(0, |t| t.speeds[1])
}
extern "C" fn set_input_speed(t: *mut DarwinTerm, s: u64) -> c_int {
    // SAFETY: as above.
    unsafe { t.as_mut() }.map_or(-1, |t| {
        t.speeds[0] = s;
        0
    })
}
extern "C" fn set_output_speed(t: *mut DarwinTerm, s: u64) -> c_int {
    // SAFETY: as above.
    unsafe { t.as_mut() }.map_or(-1, |t| {
        t.speeds[1] = s;
        0
    })
}
extern "C" fn set_speed(t: *mut DarwinTerm, s: u64) -> c_int {
    set_input_speed(t, s) | set_output_speed(t, s)
}

pub fn register(syms: &mut HashMap<&'static str, usize>) {
    type P = *const c_void;
    let all: [(&'static str, P); 8] = [
        ("_openpty", openpty as P),
        ("_forkpty", forkpty as P),
        ("_cfmakeraw", cfmakeraw as P),
        ("_cfgetispeed", input_speed as P),
        ("_cfgetospeed", output_speed as P),
        ("_cfsetispeed", set_input_speed as P),
        ("_cfsetospeed", set_output_speed as P),
        ("_cfsetspeed", set_speed as P),
    ];
    syms.extend(all.map(|(n, f)| (n, f as usize)));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_terminal_is_made_and_set_in_a_macs_terms() {
        extern "C" {
            fn close(fd: c_int) -> c_int;
        }
        let (mut m, mut s) = (0, 0);
        let size = [40u16, 100, 0, 0];
        assert_eq!(openpty(&mut m, &mut s, std::ptr::null_mut(), std::ptr::null(), size.as_ptr().cast()), 0);
        let mut got = [0u16; 4];
        assert_eq!(request(s, 0x4008_7468, got.as_mut_ptr() as usize), Some(0));
        assert_eq!(got, size);
        // SAFETY: plain numbers.
        let mut t: DarwinTerm = unsafe { std::mem::zeroed() };
        assert_eq!(request(s, 0x4048_7413, &raw mut t as usize), Some(0));
        const ECHO: u64 = 8;
        assert!(t.flags[3] & ECHO != 0);
        cfmakeraw(&mut t);
        assert_eq!(request(s, 0x8048_7414, &raw const t as usize), Some(0));
        assert_eq!(request(s, 0x4048_7413, &raw mut t as usize), Some(0));
        assert!(t.flags[3] & ECHO == 0);
        let mut name = [0u8; 128];
        assert_eq!(request(m, 0x4080_7453, name.as_mut_ptr() as usize), Some(0));
        assert!(name.starts_with(b"/dev/pts/"));
        assert_eq!(request(m, 0x1234_5678, 0), None);
        unsafe { close(m); close(s) };
    }
}
