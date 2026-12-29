//! Functions of the C library that both systems have under one name but not with the same
//! numbers or structures. Left as they are, `madvise(…, MADV_FREE_REUSE)`, which on a Mac has
//! memory kept, would let Linux throw it away.

use crate::sysctl::linux_to_darwin_errno;
use crate::xnu_syscall::darwin_to_linux_open_flags;
use std::collections::HashMap;
use std::ffi::{c_char, c_int, c_void, CStr};

mod sys {
    use super::*;
    extern "C" {
        pub fn madvise(p: *mut c_void, n: usize, advice: c_int) -> c_int;
        pub fn msync(p: *mut c_void, n: usize, flags: c_int) -> c_int;
        pub fn mincore(p: *mut c_void, n: usize, out: *mut u8) -> c_int;
        pub fn faccessat(d: c_int, p: *const c_char, mode: c_int, flags: c_int) -> c_int;
        pub fn fchmodat(d: c_int, p: *const c_char, mode: u32, flags: c_int) -> c_int;
        pub fn fnmatch(pattern: *const c_char, s: *const c_char, flags: c_int) -> c_int;
        pub fn futimes(fd: c_int, t: *const [i64; 2]) -> c_int;
        pub fn getrusage(who: c_int, out: *mut [u64; 18]) -> c_int;
        pub fn nl_langinfo(item: c_int) -> *mut c_char;
        pub fn regcomp(r: *mut c_void, pattern: *const c_char, flags: c_int) -> c_int;
        pub fn regexec(r: *const c_void, s: *const c_char, n: usize, m: *mut [i32; 2], flags: c_int) -> c_int;
        pub fn regerror(code: c_int, r: *const c_void, out: *mut c_char, n: usize) -> usize;
        pub fn regfree(r: *mut c_void);
        pub fn shm_open(name: *const c_char, flags: c_int, mode: u32) -> c_int;
        pub fn sigaltstack(new: *const LinuxStack, old: *mut LinuxStack) -> c_int;
        pub fn tcgetattr(fd: c_int, t: *mut LinuxTerm) -> c_int;
        pub fn tcsetattr(fd: c_int, how: c_int, t: *const LinuxTerm) -> c_int;
        pub fn glob(pattern: *const c_char, flags: c_int, error: *const c_void, g: *mut LinuxGlob) -> c_int;
        pub fn globfree(g: *mut LinuxGlob);
        pub fn malloc(n: usize) -> *mut c_void;
        pub fn free(p: *mut c_void);
        pub fn strdup(s: *const c_char) -> *mut c_char;
        pub fn __errno_location() -> *mut c_int;
    }
}

fn fail(code: c_int) -> c_int {
    unsafe { *sys::__errno_location() = code };
    -1
}
/// The error of a call, as it is numbered on a Mac.
fn done(r: c_int) -> c_int {
    if r == -1 {
        unsafe { *sys::__errno_location() = linux_to_darwin_errno(*sys::__errno_location()) };
    }
    r
}

// ---------------------------------------------------------------- Memory

pub extern "C" fn madvise(p: *mut c_void, n: usize, advice: c_int) -> c_int {
    const FREE: c_int = 8;
    const PAGEOUT: c_int = 21;
    let advice = match advice {
        0..=3 => advice,
        // Not needed soon, but it stays as it is; to be used again; whether it could be.
        4 | 6 | 8 | 9 => return 0,
        // Free: what is in it may go.
        5 | 7 => FREE,
        10 => PAGEOUT,
        11 => {
            unsafe { std::ptr::write_bytes(p as *mut u8, 0, n) };
            return 0;
        }
        _ => return fail(22),
    };
    done(unsafe { sys::madvise(p, n, advice) })
}
extern "C" fn msync(p: *mut c_void, n: usize, flags: c_int) -> c_int {
    const SYNC: c_int = 0x10;
    // Without either of the two that say when, it is at once.
    let when = if flags & SYNC != 0 || flags & 1 == 0 { 4 } else { 1 };
    done(unsafe { sys::msync(p, n, when | flags & 2) })
}
extern "C" fn mincore(p: *mut c_void, n: usize, out: *mut u8) -> c_int {
    let r = done(unsafe { sys::mincore(p, n, out) });
    if r == 0 {
        // The other bits of a Mac's answer say what is done with the page; it is in memory or not.
        (0..n.div_ceil(4096)).for_each(|i| unsafe { *out.add(i) &= 1 });
    }
    r
}

// ---------------------------------------------------------------- Files

fn at(d: c_int) -> c_int {
    if d == -2 { -100 } else { d }
}
fn at_flags(f: c_int) -> c_int {
    (if f & 0x10 != 0 { 0x200 } else { 0 }) | if f & 0x20 != 0 { 0x100 } else { 0 }
}
extern "C" fn faccessat(d: c_int, p: *const c_char, mode: c_int, flags: c_int) -> c_int {
    done(unsafe { sys::faccessat(at(d), p, mode, at_flags(flags)) })
}
extern "C" fn fchmodat(d: c_int, p: *const c_char, mode: u32, flags: c_int) -> c_int {
    done(unsafe { sys::fchmodat(at(d), p, mode & 0xffff, at_flags(flags)) })
}
/// The part of a second is 4 bytes on a Mac, and the 4 after it may hold anything.
extern "C" fn futimes(fd: c_int, t: *const [i64; 2]) -> c_int {
    if t.is_null() {
        return done(unsafe { sys::futimes(fd, t) });
    }
    let whole = [0, 1].map(|i| unsafe { [(*t.add(i))[0], (*t.add(i))[1] as i32 as i64] });
    done(unsafe { sys::futimes(fd, whole.as_ptr()) })
}
extern "C" fn fnmatch(pattern: *const c_char, s: *const c_char, flags: c_int) -> c_int {
    let swapped = (flags & 1) << 1 | (flags & 2) >> 1;
    unsafe { sys::fnmatch(pattern, s, flags & !3 | swapped) }
}
extern "C" fn shm_open(name: *const c_char, flags: c_int, mode: u32) -> c_int {
    done(unsafe { sys::shm_open(name, darwin_to_linux_open_flags(flags), mode & 0xffff) })
}

#[repr(C)]
pub struct DarwinGlob {
    found: usize,
    matched: c_int,
    skipped: usize,
    flags: c_int,
    paths: *mut *mut c_char,
    others: [usize; 6],
}
#[repr(C)]
struct LinuxGlob {
    found: usize,
    paths: *mut *mut c_char,
    skipped: usize,
    flags: c_int,
    others: [usize; 5],
}
const GLOB_FLAGS: [(c_int, c_int); 8] = [(0x4, 1), (0x8, 2), (0x20, 4), (0x10, 0x10), (0x2000, 0x40), (0x80, 0x400), (0x800, 0x1000), (0x200, 0x200)];
extern "C" fn glob(pattern: *const c_char, flags: c_int, error: *const c_void, g: *mut DarwinGlob) -> c_int {
    const APPEND: c_int = 1;
    const SKIP: c_int = 2;
    let mut l: LinuxGlob = unsafe { std::mem::zeroed() };
    let r = unsafe { sys::glob(pattern, GLOB_FLAGS.iter().filter(|f| flags & f.0 != 0).map(|f| f.1).sum(), error, &mut l) };
    let g = unsafe { &mut *g };
    if flags & APPEND == 0 {
        (g.found, g.paths) = (0, std::ptr::null_mut());
    }
    if flags & SKIP == 0 {
        g.skipped = 0;
    }
    (g.matched, g.flags) = (l.found as c_int, flags);
    if r == 0 {
        let (before, all) = (g.skipped + g.found, g.skipped + g.found + l.found);
        let new = unsafe { sys::malloc((all + 1) * 8) } as *mut *mut c_char;
        for i in 0..before {
            unsafe { *new.add(i) = if g.paths.is_null() || i < g.skipped { std::ptr::null_mut() } else { *g.paths.add(i) } };
        }
        (0..l.found).for_each(|i| unsafe { *new.add(before + i) = sys::strdup(*l.paths.add(i)) });
        unsafe {
            *new.add(all) = std::ptr::null_mut();
            sys::free(g.paths as *mut c_void);
        }
        (g.paths, g.found) = (new, g.found + l.found);
    }
    unsafe { sys::globfree(&mut l) };
    match r {
        0 => 0,
        1 => -1,
        2 => -2,
        _ => -3,
    }
}
extern "C" fn globfree(g: *mut DarwinGlob) {
    let g = unsafe { &mut *g };
    if !g.paths.is_null() {
        (0..g.found).for_each(|i| unsafe { sys::free(*g.paths.add(g.skipped + i) as *mut c_void) });
        unsafe { sys::free(g.paths as *mut c_void) };
    }
    (g.found, g.paths) = (0, std::ptr::null_mut());
}

// ---------------------------------------------------------------- Patterns

/// A Mac's `regex_t` has room for a pointer to what is compiled, and none for Linux's own.
#[repr(C)]
pub struct DarwinRegex {
    magic: c_int,
    groups: usize,
    end: *const c_char,
    own: *mut [u64; 8],
}
const REGEX: c_int = 0xf265;
const NO_GROUPS: c_int = 4;
extern "C" fn regcomp(r: *mut DarwinRegex, pattern: *const c_char, flags: c_int) -> c_int {
    const NEW_LINES: c_int = 8;
    let l = flags & 3 | if flags & NO_GROUPS != 0 { 8 } else { 0 } | if flags & NEW_LINES != 0 { 4 } else { 0 };
    let mut own = Box::new([0u64; 8]);
    let e = unsafe { sys::regcomp(own.as_mut_ptr() as *mut c_void, pattern, l) };
    if e == 0 {
        // The count of groups is the seventh word of Linux's.
        unsafe { r.write(DarwinRegex { magic: REGEX, groups: own[6] as usize, end: std::ptr::null(), own: Box::into_raw(own) }) };
    }
    e
}
extern "C" fn regexec(r: *const DarwinRegex, s: *const c_char, n: usize, m: *mut [i64; 2], flags: c_int) -> c_int {
    const BAD: c_int = 2;
    const FROM_TO: c_int = 4;
    let r = unsafe { &*r };
    if r.magic != REGEX {
        return BAD;
    }
    let part = flags & FROM_TO != 0;
    let mut own = vec![[0i32; 2]; n.max(part as usize)];
    if part {
        own[0] = unsafe { [(*m)[0] as i32, (*m)[1] as i32] };
    }
    let e = unsafe { sys::regexec(r.own as *const c_void, s, n, own.as_mut_ptr(), flags & 7) };
    if e == 0 && !m.is_null() {
        own.iter().take(n).enumerate().for_each(|(i, o)| unsafe { *m.add(i) = o.map(i64::from) });
    }
    e
}
extern "C" fn regerror(code: c_int, r: *const DarwinRegex, out: *mut c_char, n: usize) -> usize {
    let own = if r.is_null() || unsafe { (*r).magic } != REGEX { std::ptr::null() } else { unsafe { (*r).own } };
    unsafe { sys::regerror(code, own as *const c_void, out, n) }
}
extern "C" fn regfree(r: *mut DarwinRegex) {
    let r = unsafe { &mut *r };
    if r.magic == REGEX && !r.own.is_null() {
        unsafe {
            sys::regfree(r.own as *mut c_void);
            drop(Box::from_raw(r.own));
        }
        (r.magic, r.own) = (0, std::ptr::null_mut());
    }
}

// ---------------------------------------------------------------- Processes

extern "C" fn getrusage(who: c_int, out: *mut [u64; 18]) -> c_int {
    let r = done(unsafe { sys::getrusage(who, out) });
    if r == 0 {
        // The most memory it had is counted in bytes on a Mac.
        unsafe { (*out)[4] *= 1024 };
    }
    r
}
#[repr(C)]
pub struct DarwinStack {
    at: *mut c_void,
    size: usize,
    flags: c_int,
}
#[repr(C)]
struct LinuxStack {
    at: *mut c_void,
    flags: c_int,
    size: usize,
}
extern "C" fn sigaltstack(new: *const DarwinStack, old: *mut DarwinStack) -> c_int {
    const OFF: c_int = 4;
    const LINUX_OFF: c_int = 2;
    let asked = (!new.is_null()).then(|| {
        let n = unsafe { &*new };
        (n.at as u64, n.size, n.flags)
    });
    if let Some((at, size, flags)) = crate::signals::set_aside(asked) {
        if !old.is_null() {
            unsafe { old.write(DarwinStack { at: at as *mut c_void, size, flags }) };
        }
        return 0;
    }
    let given = (!new.is_null()).then(|| {
        let n = unsafe { &*new };
        LinuxStack { at: n.at, flags: if n.flags & OFF != 0 { LINUX_OFF } else { 0 }, size: n.size }
    });
    let mut before = LinuxStack { at: std::ptr::null_mut(), flags: 0, size: 0 };
    let r = done(unsafe { sys::sigaltstack(given.as_ref().map_or(std::ptr::null(), |g| g), &mut before) });
    if r == 0 && !old.is_null() {
        let flags = before.flags & 1 | if before.flags & LINUX_OFF != 0 { OFF } else { 0 };
        unsafe { old.write(DarwinStack { at: before.at, size: before.size, flags }) };
    }
    r
}

// ---------------------------------------------------------------- Words of the language

extern "C" fn nl_langinfo(item: c_int) -> *mut c_char {
    const EMPTY: &CStr = c"";
    let time = |from: c_int, i: c_int| 0x20000 + from + i;
    let item = match item {
        0 => 14,
        1..=3 => time(0x28, item - 1),
        4 => time(0x2b, 0),
        5 | 6 => time(0x26, item - 5),
        7..=13 => time(7, item - 7),
        14..=20 => time(0, item - 14),
        21..=32 => time(0x1a, item - 21),
        33..=44 => time(0xe, item - 33),
        45 => time(0x2c, 0),
        50 | 51 => 0x10000 + item - 50,
        52 | 53 => 0x50000 + item - 52,
        56 => 0x4000f,
        _ => return EMPTY.as_ptr() as *mut c_char,
    };
    unsafe { sys::nl_langinfo(item) }
}

// ---------------------------------------------------------------- Terminals

#[repr(C)]
#[derive(Clone, Copy)]
pub struct DarwinTerm {
    pub(crate) flags: [u64; 4],
    pub(crate) keys: [u8; 20],
    pub(crate) speeds: [u64; 2],
}
#[repr(C)]
#[derive(Clone, Copy)]
struct LinuxTerm {
    flags: [u32; 4],
    line: u8,
    keys: [u8; 32],
    speeds: [u32; 2],
}
/// What each flag is on a Mac and on Linux, for input, output, the line and the user.
const TERM: [&[(u64, u32)]; 4] = [
    &[(1, 1), (2, 2), (4, 4), (8, 8), (0x10, 0x10), (0x20, 0x20), (0x40, 0x40), (0x80, 0x80), (0x100, 0x100), (0x200, 0x400), (0x400, 0x1000), (0x800, 0x800), (0x2000, 0x2000), (0x4000, 0x4000)],
    &[(1, 1), (2, 4), (0x10, 8), (0x20, 0x10), (0x40, 0x20)],
    &[(0x100, 0x10), (0x200, 0x20), (0x400, 0x40), (0x800, 0x80), (0x1000, 0x100), (0x2000, 0x200), (0x4000, 0x400), (0x8000, 0x800)],
    &[(1, 0x800), (2, 0x10), (4, 0x20), (8, 8), (0x10, 0x40), (0x20, 0x400), (0x40, 0x200), (0x80, 1), (0x100, 2), (0x400, 0x8000), (0x40_0000, 0x100), (0x8000_0000, 0x80)],
];
const KEYS: [(usize, usize); 16] = [(0, 4), (1, 11), (2, 16), (3, 2), (4, 14), (5, 3), (6, 12), (8, 0), (9, 1), (10, 10), (12, 8), (13, 9), (14, 15), (15, 13), (16, 6), (17, 5)];
/// Linux numbers the speeds there are; a Mac has the speed itself.
const SPEEDS: [(u64, u32); 12] = [(0, 0), (300, 7), (1200, 9), (2400, 11), (4800, 12), (9600, 13), (19200, 14), (38400, 15), (57600, 0x1001), (115200, 0x1002), (230400, 0x1003), (460800, 0x1004)];

pub(crate) extern "C" fn tcgetattr(fd: c_int, out: *mut DarwinTerm) -> c_int {
    let mut l: LinuxTerm = unsafe { std::mem::zeroed() };
    let r = done(unsafe { sys::tcgetattr(fd, &mut l) });
    if r == 0 {
        let flags = std::array::from_fn(|i| TERM[i].iter().filter(|f| l.flags[i] & f.1 == f.1).map(|f| f.0).sum());
        let mut keys = [0xff; 20];
        KEYS.iter().for_each(|k| keys[k.0] = l.keys[k.1]);
        let speeds = l.speeds.map(|s| SPEEDS.iter().find(|x| x.1 == s).map_or(9600, |x| x.0));
        unsafe { out.write(DarwinTerm { flags, keys, speeds }) };
    }
    r
}
pub(crate) extern "C" fn tcsetattr(fd: c_int, how: c_int, t: *const DarwinTerm) -> c_int {
    // What a Mac has no flag for stays as it is.
    let mut l: LinuxTerm = unsafe { std::mem::zeroed() };
    if done(unsafe { sys::tcgetattr(fd, &mut l) }) != 0 {
        return -1;
    }
    let t = unsafe { &*t };
    for (i, all) in TERM.iter().enumerate() {
        for &(mac, linux) in *all {
            l.flags[i] = if t.flags[i] & mac == mac { l.flags[i] | linux } else { l.flags[i] & !linux };
        }
    }
    KEYS.iter().for_each(|k| l.keys[k.1] = t.keys[k.0]);
    for i in 0..2 {
        if let Some(s) = SPEEDS.iter().find(|x| x.0 == t.speeds[i]) {
            l.speeds[i] = s.1;
        }
    }
    done(unsafe { sys::tcsetattr(fd, how & 0xf, &l) })
}

pub fn register(syms: &mut HashMap<&'static str, usize>) {
    let all: [(&'static str, *const ()); 22] = [
        ("_madvise", madvise as *const ()),
        ("_msync", msync as *const ()),
        ("_mincore", mincore as *const ()),
        ("_faccessat", faccessat as *const ()),
        ("_fchmodat", fchmodat as *const ()),
        ("_futimes", futimes as *const ()),
        ("_fnmatch", fnmatch as *const ()),
        ("_shm_open", shm_open as *const ()),
        ("_glob", glob as *const ()),
        ("_glob$INODE64", glob as *const ()),
        ("_globfree", globfree as *const ()),
        ("_regcomp", regcomp as *const ()),
        ("_regcomp$DARWIN_EXTSN", regcomp as *const ()),
        ("_regexec", regexec as *const ()),
        ("_regerror", regerror as *const ()),
        ("_regfree", regfree as *const ()),
        ("_getrusage", getrusage as *const ()),
        ("_sigaltstack", sigaltstack as *const ()),
        ("_nl_langinfo", nl_langinfo as *const ()),
        ("_tcgetattr", tcgetattr as *const ()),
        ("_tcsetattr", tcsetattr as *const ()),
        ("_msync$UNIX2003", msync as *const ()),
    ];
    for (name, f) in all {
        syms.insert(name, f as usize);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    extern "C" {
        fn mmap(p: *mut c_void, n: usize, prot: c_int, flags: c_int, fd: c_int, at: i64) -> *mut c_void;
        fn mprotect(p: *mut c_void, n: usize, prot: c_int) -> c_int;
        fn munmap(p: *mut c_void, n: usize) -> c_int;
        fn posix_openpt(flags: c_int) -> c_int;
        fn close(fd: c_int) -> c_int;
    }

    /// Memory that is said to be used again is there when the system runs out of it.
    #[test]
    fn memory_in_use_is_not_given_away() {
        const N: usize = 1 << 16;
        let p = unsafe { mmap(std::ptr::null_mut(), N, 3, 0x22, -1, 0) };
        unsafe { std::ptr::write_bytes(p as *mut u8, 7, N) };
        for advice in [4, 8, 9] {
            assert_eq!(madvise(p, N, advice), 0);
        }
        unsafe { mprotect(p, N, 1) };
        const PAGEOUT: c_int = 10;
        madvise(p, N, PAGEOUT);
        let all = unsafe { std::slice::from_raw_parts(p as *const u8, N) };
        assert!(all.iter().all(|b| *b == 7));
        unsafe { munmap(p, N) };
        assert_eq!(madvise(p, N, 99), -1);
    }

    /// Apps get these, and not what Linux has under the same names.
    #[test]
    fn apps_are_given_these() {
        let (mut all, mut own) = (HashMap::new(), HashMap::new());
        crate::register_symbols(&mut all);
        register(&mut own);
        for (name, f) in own {
            assert_eq!(all.get(name), Some(&f), "{name}");
        }
    }

    #[test]
    fn patterns_find_their_groups() {
        let mut r: DarwinRegex = unsafe { std::mem::zeroed() };
        assert_eq!(regcomp(&mut r, c"([a-z]+)=([0-9]+)".as_ptr(), 1), 0);
        assert_eq!(r.groups, 2);
        let mut m = [[-1i64; 2]; 3];
        assert_eq!(regexec(&r, c"  ab=42".as_ptr(), 3, m.as_mut_ptr(), 0), 0);
        assert_eq!(m, [[2, 7], [2, 4], [5, 7]]);
        assert_eq!(regexec(&r, c"none".as_ptr(), 0, std::ptr::null_mut(), 0), 1);
        regfree(&mut r);
        assert_eq!(regexec(&r, c"ab=1".as_ptr(), 0, std::ptr::null_mut(), 0), 2);
        assert_eq!(fnmatch(c"*.c".as_ptr(), c"a/b.c".as_ptr(), 2), 1);
        assert_eq!(fnmatch(c"*.c".as_ptr(), c"a/b.c".as_ptr(), 0), 0);
    }

    #[test]
    fn structures_are_a_macs() {
        std::thread::spawn(|| {
            let mut room = vec![0u8; 1 << 17];
            let new = DarwinStack { at: room.as_mut_ptr() as *mut c_void, size: room.len(), flags: 0 };
            let mut old: DarwinStack = unsafe { std::mem::zeroed() };
            let mut first: DarwinStack = unsafe { std::mem::zeroed() };
            assert_eq!((sigaltstack(&new, &mut first), sigaltstack(std::ptr::null(), &mut old)), (0, 0));
            assert_eq!((old.at, old.size, old.flags), (new.at, new.size, 0));
            assert_eq!(sigaltstack(&first, std::ptr::null_mut()), 0);
        })
        .join()
        .unwrap();
        let mut u = [0u64; 18];
        assert_eq!(getrusage(0, &mut u), 0);
        assert!(u[4] > 1 << 20, "in bytes");
        assert_eq!(unsafe { CStr::from_ptr(nl_langinfo(7)) }, c"Sunday");
        let fd = unsafe { posix_openpt(2) };
        let mut t: DarwinTerm = unsafe { std::mem::zeroed() };
        assert_eq!(tcgetattr(fd, &mut t), 0);
        const ICANON: u64 = 0x100;
        const ECHO: u64 = 8;
        assert_eq!((t.flags[3] & ICANON, t.keys[8]), (ICANON, 3));
        t.flags[3] &= !(ICANON | ECHO);
        assert_eq!((tcsetattr(fd, 0, &t), tcgetattr(fd, &mut t)), (0, 0));
        assert_eq!(t.flags[3] & (ICANON | ECHO), 0);
        unsafe { close(fd) };
        let mut g: DarwinGlob = unsafe { std::mem::zeroed() };
        assert_eq!(glob(c"/etc/host*".as_ptr(), 0, std::ptr::null(), &mut g), 0);
        assert!(g.found >= 1 && unsafe { CStr::from_ptr(*g.paths) }.to_bytes().starts_with(b"/etc/host"));
        globfree(&mut g);
        assert_eq!(glob(c"/none/*".as_ptr(), 0, std::ptr::null(), &mut g), -3);
    }
}
