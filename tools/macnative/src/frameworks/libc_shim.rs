//! libc, libpthread, and the other libSystem calls whose ABI is not the Linux one.
//! Errno seen by the guest is always a Darwin value (`___error`).

use super::abi::{self, fp};
use std::collections::HashMap;
use std::ffi::{c_char, c_void, CStr, CString, VaList};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};

#[link(name = "m")]
extern "C" {}

mod lin {
    use std::ffi::{c_char, c_void, VaList};
    extern "C" {
        pub fn close(fd: i32) -> i32;
        pub fn read(fd: i32, b: *mut u8, n: usize) -> isize;
        pub fn write(fd: i32, b: *const u8, n: usize) -> isize;
        pub fn pread(fd: i32, b: *mut u8, n: usize, o: i64) -> isize;
        pub fn pwrite(fd: i32, b: *const u8, n: usize, o: i64) -> isize;
        pub fn readv(fd: i32, iov: *const c_void, n: i32) -> isize;
        pub fn writev(fd: i32, iov: *const c_void, n: i32) -> isize;
        pub fn lseek(fd: i32, o: i64, w: i32) -> i64;
        pub fn dup(fd: i32) -> i32;
        pub fn dup2(a: i32, b: i32) -> i32;
        pub fn pipe(p: *mut i32) -> i32;
        pub fn fsync(fd: i32) -> i32;
        pub fn ftruncate(fd: i32, n: i64) -> i32;
        pub fn access(p: *const c_char, m: i32) -> i32;
        pub fn unlink(p: *const c_char) -> i32;
        pub fn unlinkat(d: i32, p: *const c_char, f: i32) -> i32;
        pub fn rmdir(p: *const c_char) -> i32;
        pub fn mkdir(p: *const c_char, m: u32) -> i32;
        pub fn mkdirat(d: i32, p: *const c_char, m: u32) -> i32;
        pub fn rename(a: *const c_char, b: *const c_char) -> i32;
        pub fn chdir(p: *const c_char) -> i32;
        pub fn getcwd(b: *mut c_char, n: usize) -> *mut c_char;
        pub fn chmod(p: *const c_char, m: u32) -> i32;
        pub fn fchmod(fd: i32, m: u32) -> i32;
        pub fn fchown(fd: i32, u: u32, g: u32) -> i32;
        pub fn readlink(p: *const c_char, b: *mut c_char, n: usize) -> isize;
        pub fn umask(m: u32) -> u32;
        pub fn fcntl(fd: i32, cmd: i32, arg: usize) -> i32;
        pub fn ioctl(fd: i32, req: u64, arg: usize) -> i32;
        pub fn flock(fd: i32, op: i32) -> i32;
        pub fn mmap(a: *mut c_void, n: usize, prot: i32, fl: i32, fd: i32, off: i64) -> *mut c_void;
        pub fn munmap(a: *mut c_void, n: usize) -> i32;
        pub fn mprotect(a: *mut c_void, n: usize, prot: i32) -> i32;
        pub fn madvise(a: *mut c_void, n: usize, adv: i32) -> i32;
        pub fn msync(a: *mut c_void, n: usize, fl: i32) -> i32;
        pub fn mlock(a: *const c_void, n: usize) -> i32;
        pub fn mincore(a: *mut c_void, n: usize, v: *mut u8) -> i32;
        pub fn stat(p: *const c_char, b: *mut u8) -> i32;
        pub fn lstat(p: *const c_char, b: *mut u8) -> i32;
        pub fn fstat(fd: i32, b: *mut u8) -> i32;
        pub fn fstatat(d: i32, p: *const c_char, b: *mut u8, f: i32) -> i32;
        pub fn statfs(p: *const c_char, b: *mut u8) -> i32;
        pub fn fstatfs(fd: i32, b: *mut u8) -> i32;
        pub fn statvfs(p: *const c_char, b: *mut u8) -> i32;
        pub fn fstatvfs(fd: i32, b: *mut u8) -> i32;
        pub fn opendir(p: *const c_char) -> *mut c_void;
        pub fn fdopendir(fd: i32) -> *mut c_void;
        pub fn readdir(d: *mut c_void) -> *mut u8;
        pub fn closedir(d: *mut c_void) -> i32;
        pub fn socket(dom: i32, ty: i32, proto: i32) -> i32;
        pub fn socketpair(dom: i32, ty: i32, proto: i32, sv: *mut i32) -> i32;
        pub fn bind(fd: i32, a: *const u8, n: u32) -> i32;
        pub fn connect(fd: i32, a: *const u8, n: u32) -> i32;
        pub fn listen(fd: i32, b: i32) -> i32;
        pub fn accept(fd: i32, a: *mut u8, n: *mut u32) -> i32;
        pub fn shutdown(fd: i32, how: i32) -> i32;
        pub fn getsockname(fd: i32, a: *mut u8, n: *mut u32) -> i32;
        pub fn getpeername(fd: i32, a: *mut u8, n: *mut u32) -> i32;
        pub fn send(fd: i32, b: *const u8, n: usize, f: i32) -> isize;
        pub fn recv(fd: i32, b: *mut u8, n: usize, f: i32) -> isize;
        pub fn sendto(fd: i32, b: *const u8, n: usize, f: i32, a: *const u8, al: u32) -> isize;
        pub fn recvfrom(fd: i32, b: *mut u8, n: usize, f: i32, a: *mut u8, al: *mut u32) -> isize;
        pub fn sendmsg(fd: i32, m: *const u8, f: i32) -> isize;
        pub fn recvmsg(fd: i32, m: *mut u8, f: i32) -> isize;
        pub fn getsockopt(fd: i32, lvl: i32, opt: i32, v: *mut u8, n: *mut u32) -> i32;
        pub fn setsockopt(fd: i32, lvl: i32, opt: i32, v: *const u8, n: u32) -> i32;
        pub fn kill(pid: i32, sig: i32) -> i32;
        pub fn raise(sig: i32) -> i32;
        pub fn sigaction(sig: i32, new: *const u8, old: *mut u8) -> i32;
        pub fn pthread_kill(t: u64, sig: i32) -> i32;
        pub fn pthread_sigmask(how: i32, set: *const u8, old: *mut u8) -> i32;
        pub fn pthread_setname_np(t: u64, name: *const c_char) -> i32;
        pub fn pthread_getname_np(t: u64, name: *mut c_char, n: usize) -> i32;
        pub fn clock_gettime(id: i32, ts: *mut i64) -> i32;
        pub fn nanosleep(req: *const i64, rem: *mut i64) -> i32;
        pub fn gettimeofday(tv: *mut i64, tz: *mut c_void) -> i32;
        pub fn getrlimit(r: i32, l: *mut u64) -> i32;
        pub fn setrlimit(r: i32, l: *const u64) -> i32;
        pub fn setlocale(c: i32, l: *const c_char) -> *mut c_char;
        pub fn newlocale(mask: i32, name: *const c_char, base: *mut c_void) -> *mut c_void;
        pub fn uselocale(l: *mut c_void) -> *mut c_void;
        pub fn freelocale(l: *mut c_void);
        pub fn fnmatch(pat: *const c_char, s: *const c_char, flags: i32) -> i32;
        pub fn pathconf(p: *const c_char, name: i32) -> i64;
        pub fn sysconf(name: i32) -> i64;
        pub fn getaddrinfo(n: *const c_char, s: *const c_char, h: *const u8, r: *mut *mut u8) -> i32;
        pub fn freeaddrinfo(ai: *mut u8);
        pub fn getnameinfo(a: *const u8, al: u32, h: *mut c_char, hl: u32, s: *mut c_char, sl: u32, f: i32) -> i32;
        pub fn getifaddrs(out: *mut *mut u8) -> i32;
        pub fn freeifaddrs(p: *mut u8);
        pub fn if_indextoname(i: u32, b: *mut c_char) -> *mut c_char;
        pub fn if_nametoindex(n: *const c_char) -> u32;
        pub fn if_nameindex() -> *mut c_void;
        pub fn if_freenameindex(ptr: *mut c_void);
        pub fn inet_ntop(af: i32, src: *const c_void, dst: *mut c_char, size: u32) -> *const c_char;
        pub fn inet_pton(af: i32, src: *const c_char, dst: *mut c_void) -> i32;
        pub fn inet_addr(cp: *const c_char) -> u32;
        pub fn inet_ntoa(in_addr: u32) -> *mut c_char;
        pub fn gethostbyname(name: *const c_char) -> *mut c_void;
        pub fn gethostbyaddr(addr: *const c_void, len: u32, typ: i32) -> *mut c_void;
        pub fn getprotobyname(name: *const c_char) -> *mut c_void;
        pub fn getservbyname(name: *const c_char, proto: *const c_char) -> *mut c_void;
        pub fn getservbyport(port: i32, proto: *const c_char) -> *mut c_void;
        pub fn hstrerror(err: i32) -> *const c_char;
        pub fn __h_errno_location() -> *mut i32;
        pub fn sethostname(name: *const c_char, len: usize) -> i32;
        pub fn tcgetattr(fd: i32, t: *mut u8) -> i32;
        pub fn tcsetattr(fd: i32, act: i32, t: *const u8) -> i32;
        pub fn tcflush(fd: i32, q: i32) -> i32;
        pub fn tcdrain(fd: i32) -> i32;
        pub fn cfsetspeed(t: *mut u8, speed: u32) -> i32;
        pub fn poll(fds: *mut u8, n: u64, timeout: i32) -> i32;
        pub fn select(n: i32, r: *mut c_void, w: *mut c_void, e: *mut c_void, t: *mut c_void) -> i32;
        pub fn semget(key: i32, n: i32, fl: i32) -> i32;
        pub fn semop(id: i32, ops: *mut c_void, n: usize) -> i32;
        pub fn semctl(id: i32, num: i32, cmd: i32, arg: usize) -> i32;
        pub fn fork() -> i32;
        pub fn waitpid(pid: i32, st: *mut i32, opt: i32) -> i32;
        pub fn setsid() -> i32;
        pub fn getpid() -> i32;
        pub fn getppid() -> i32;
        pub fn getuid() -> u32;
        pub fn getgid() -> u32;
        pub fn pthread_self() -> u64;
        pub fn malloc(n: usize) -> *mut u8;
        pub fn free(p: *mut u8);
        pub fn realpath(p: *const c_char, r: *mut c_char) -> *mut c_char;
        pub fn mkstemp(t: *mut c_char) -> i32;
        pub fn mkdtemp(t: *mut c_char) -> *mut c_char;
        pub fn popen(c: *const c_char, m: *const c_char) -> *mut c_void;
        pub fn pclose(f: *mut c_void) -> i32;
        pub fn dladdr(addr: *const c_void, info: *mut c_void) -> i32;
        pub fn pthread_cond_timedwait(c: *mut c_void, m: *mut c_void, t: *const c_void) -> i32;
        pub fn vasprintf(s: *mut *mut c_char, fmt: *const c_char, ap: VaList) -> i32;
        pub fn vsnprintf(s: *mut c_char, n: usize, fmt: *const c_char, ap: VaList) -> i32;
        pub fn getxattr(p: *const c_char, n: *const c_char, v: *mut u8, s: usize) -> isize;
        pub fn lgetxattr(p: *const c_char, n: *const c_char, v: *mut u8, s: usize) -> isize;
        pub fn fgetxattr(fd: i32, n: *const c_char, v: *mut u8, s: usize) -> isize;
        pub fn setxattr(p: *const c_char, n: *const c_char, v: *const u8, s: usize, f: i32) -> i32;
        pub fn lsetxattr(p: *const c_char, n: *const c_char, v: *const u8, s: usize, f: i32) -> i32;
        pub fn fsetxattr(fd: i32, n: *const c_char, v: *const u8, s: usize, f: i32) -> i32;
        pub fn removexattr(p: *const c_char, n: *const c_char) -> i32;
        pub fn lremovexattr(p: *const c_char, n: *const c_char) -> i32;
        pub fn fremovexattr(fd: i32, n: *const c_char) -> i32;
        pub fn listxattr(p: *const c_char, list: *mut u8, s: usize) -> isize;
        pub fn llistxattr(p: *const c_char, list: *mut u8, s: usize) -> isize;
        pub fn flistxattr(fd: i32, list: *mut u8, s: usize) -> isize;
        pub fn utimes(p: *const c_char, t: *const c_void) -> i32;
        pub fn futimes(fd: i32, t: *const c_void) -> i32;
        pub fn gethostname(b: *mut c_char, n: usize) -> i32;
        pub fn uname(b: *mut c_void) -> i32;
        pub fn pause() -> i32;
        pub fn isatty(fd: i32) -> i32;
        pub fn fdatasync(fd: i32) -> i32;
        pub fn posix_spawn(pid: *mut i32, path: *const c_char, fa: *const u8, at: *const u8, argv: *const *const c_char, envp: *const *const c_char) -> i32;
        pub fn posix_spawn_file_actions_init(a: *mut u8) -> i32;
        pub fn posix_spawn_file_actions_destroy(a: *mut u8) -> i32;
        pub fn posix_spawn_file_actions_addopen(a: *mut u8, fd: i32, p: *const c_char, f: i32, m: u32) -> i32;
        pub fn posix_spawn_file_actions_addclose(a: *mut u8, fd: i32) -> i32;
        pub fn posix_spawn_file_actions_adddup2(a: *mut u8, o: i32, n: i32) -> i32;
        pub fn posix_spawn_file_actions_addchdir_np(a: *mut u8, p: *const c_char) -> i32;
        pub fn posix_spawnattr_init(a: *mut u8) -> i32;
        pub fn posix_spawnattr_destroy(a: *mut u8) -> i32;
        pub fn posix_spawnattr_setflags(a: *mut u8, f: i16) -> i32;
        pub fn posix_spawnattr_setpgroup(a: *mut u8, pg: i32) -> i32;
        pub fn posix_spawnattr_setsigmask(a: *mut u8, s: *const u8) -> i32;
        pub fn posix_spawnattr_setsigdefault(a: *mut u8, s: *const u8) -> i32;
        pub fn sigemptyset(s: *mut u8) -> i32;
        pub fn sigaddset(s: *mut u8, sig: i32) -> i32;
        pub fn sigprocmask(how: i32, set: *const u8, old: *mut u8) -> i32;
        pub fn execve(p: *const c_char, a: *const *const c_char, e: *const *const c_char) -> i32;
        pub fn confstr(name: i32, buf: *mut c_char, len: usize) -> usize;
    }
}

unsafe fn sys_openat(dirfd: i32, path: *const c_char, flags: i32, mode: u32) -> i32 {
    let r: i64;
    std::arch::asm!(
        "syscall",
        in("rax") 257i64, // openat
        in("rdi") dirfd,
        in("rsi") path,
        in("rdx") flags,
        in("r10") mode,
        lateout("rax") r,
        lateout("rcx") _,
        lateout("r11") _,
    );
    if r < 0 {
        extern "C" { fn __errno_location() -> *mut i32; }
        *__errno_location() = (-r) as i32;
        -1
    } else {
        r as i32
    }
}
fn neg_i32(r: i32) -> i32 {
    if r < 0 {
        abi::capture_errno();
    }
    r
}
fn neg_is(r: isize) -> isize {
    if r < 0 {
        abi::capture_errno();
    }
    r
}

static NOSIGPIPE: Mutex<Vec<i32>> = Mutex::new(Vec::new());
fn nosig(fd: i32) -> bool {
    NOSIGPIPE.lock().unwrap_or_else(|e| e.into_inner()).contains(&fd)
}
fn set_nosig(fd: i32, on: bool) {
    let mut v = NOSIGPIPE.lock().unwrap_or_else(|e| e.into_inner());
    v.retain(|&x| x != fd);
    if on {
        v.push(fd);
    }
}

fn msg_flags(fd: i32, f: i32) -> i32 {
    let mut l = abi::mac_msg_to_linux(f);
    if nosig(fd) {
        l |= 0x4000;
    }
    l
}

#[inline]
unsafe fn maybe_sys_plist_cstr(p: *const c_char) -> Option<std::ffi::CString> {
    if p.is_null() || *p != b'/' as c_char {
        return None;
    }
    let s = std::ffi::CStr::from_ptr(p).to_bytes();
    if s == b"/System/Library/CoreServices/SystemVersion.plist"
        || s == b"/System/Library/CoreServices/ServerVersion.plist"
    {
        return std::ffi::CString::new(crate::frameworks::foundation::support::ensure_system_version_plist()).ok();
    }
    None
}

/// Mac disks ignore case in file names, and apps rely on it for their own files (Teams
/// opens `en-gb/desktop.json`, which it ships as `en-GB`). For a path inside an app
/// bundle that does not exist as written, the one that differs only in case.
pub(crate) fn bundle_case(p: *const c_char) -> Option<CString> {
    use std::os::unix::ffi::{OsStrExt, OsStringExt};
    if p.is_null() {
        return None;
    }
    let path = unsafe { std::ffi::CStr::from_ptr(p) }.to_bytes();
    let mark = b".app/Contents/";
    let start = path.windows(mark.len()).position(|w| w == mark)? + mark.len();
    let mut at = std::path::PathBuf::from(std::ffi::OsStr::from_bytes(&path[..start]));
    let mut changed = false;
    for part in path[start..].split(|b| *b == b'/').filter(|c| !c.is_empty() && *c != b".") {
        let next = at.join(std::ffi::OsStr::from_bytes(part));
        if part == b".." || next.symlink_metadata().is_ok() {
            at = next;
            continue;
        }
        let same = |e: &std::fs::DirEntry| e.file_name().as_bytes().eq_ignore_ascii_case(part);
        at = std::fs::read_dir(&at).ok()?.flatten().find(same)?.path();
        changed = true;
    }
    if changed { CString::new(at.into_os_string().into_vec()).ok() } else { None }
}
/// `call(path)`, and again with the right case if the file was not there.
fn any_case<T>(p: *const c_char, missing: impl Fn(&T) -> bool, call: impl Fn(*const c_char) -> T) -> T {
    let r = call(p);
    if missing(&r) && std::io::Error::last_os_error().raw_os_error() == Some(2) {
        if let Some(c) = bundle_case(p) {
            return call(c.as_ptr());
        }
        unsafe { *lin_errno() = 2 };
    }
    r
}
extern "C" { #[link_name = "__errno_location"] fn lin_errno() -> *mut i32; }

pub(crate) extern "C" fn w_open(p: *const c_char, flags: i32, mode: u32) -> i32 {
    let redir = unsafe { maybe_sys_plist_cstr(p) };
    let actual = redir.as_ref().map(|c| c.as_ptr()).unwrap_or(p);
    let fd = any_case(actual, |r| *r < 0 && flags & 0x200 == 0, |p| unsafe { sys_openat(-100, p, abi::mac_open_to_linux(flags), mode) });
    if fd < 0 {
        abi::capture_errno();
        return -1;
    }
    if flags & 0x10 != 0 {
        unsafe { lin::flock(fd, 1) };
    }
    if flags & 0x20 != 0 {
        unsafe { lin::flock(fd, 2) };
    }
    fd
}
pub(crate) extern "C" fn w_openat(d: i32, p: *const c_char, flags: i32, mode: u32) -> i32 {
    let d = if d == -2 { -100 } else { d };
    let fd = unsafe { sys_openat(d, p, abi::mac_open_to_linux(flags), mode) };
    if fd < 0 {
        abi::capture_errno();
    }
    fd
}
extern "C" fn w_creat(p: *const c_char, mode: u32) -> i32 {
    neg_i32(unsafe { sys_openat(-100, p, 64 | 1 | 512, mode) })
}
pub(crate) extern "C" fn w_close(fd: i32) -> i32 {
    set_nosig(fd, false);
    neg_i32(unsafe { lin::close(fd) })
}
pub(crate) extern "C" fn w_read(fd: i32, b: *mut u8, n: usize) -> isize { neg_is(unsafe { lin::read(fd, b, n) }) }
pub(crate) extern "C" fn w_write(fd: i32, b: *const u8, n: usize) -> isize { neg_is(unsafe { lin::write(fd, b, n) }) }
pub(crate) extern "C" fn w_pread(fd: i32, b: *mut u8, n: usize, o: i64) -> isize { neg_is(unsafe { lin::pread(fd, b, n, o) }) }
pub(crate) extern "C" fn w_pwrite(fd: i32, b: *const u8, n: usize, o: i64) -> isize { neg_is(unsafe { lin::pwrite(fd, b, n, o) }) }
extern "C" fn w_readv(fd: i32, iov: *const c_void, n: i32) -> isize { neg_is(unsafe { lin::readv(fd, iov, n) }) }
extern "C" fn w_writev(fd: i32, iov: *const c_void, n: i32) -> isize { neg_is(unsafe { lin::writev(fd, iov, n) }) }
pub(crate) extern "C" fn w_lseek(fd: i32, o: i64, w: i32) -> i64 {
    let r = unsafe { lin::lseek(fd, o, w) };
    if r < 0 { abi::capture_errno(); }
    r
}
extern "C" fn w_dup(fd: i32) -> i32 { neg_i32(unsafe { lin::dup(fd) }) }
extern "C" fn w_dup2(a: i32, b: i32) -> i32 { neg_i32(unsafe { lin::dup2(a, b) }) }
extern "C" fn w_pipe(p: *mut i32) -> i32 { neg_i32(unsafe { lin::pipe(p) }) }
extern "C" fn w_fsync(fd: i32) -> i32 { neg_i32(unsafe { lin::fsync(fd) }) }
extern "C" fn w_ftruncate(fd: i32, n: i64) -> i32 { neg_i32(unsafe { lin::ftruncate(fd, n) }) }
extern "C" fn w_access(p: *const c_char, m: i32) -> i32 { neg_i32(any_case(p, |r| *r < 0, |p| unsafe { lin::access(p, m) })) }
extern "C" fn w_unlink(p: *const c_char) -> i32 { neg_i32(unsafe { lin::unlink(p) }) }
extern "C" fn w_unlinkat(d: i32, p: *const c_char, f: i32) -> i32 {
    let d = if d == -2 { -100 } else { d };
    let fl = if f & 0x80 != 0 { 0x200 } else { 0 };
    neg_i32(unsafe { lin::unlinkat(d, p, fl) })
}
extern "C" fn w_rmdir(p: *const c_char) -> i32 { neg_i32(unsafe { lin::rmdir(p) }) }
extern "C" fn w_mkdir(p: *const c_char, m: u32) -> i32 { neg_i32(unsafe { lin::mkdir(p, m) }) }
extern "C" fn w_mkdirat(d: i32, p: *const c_char, m: u32) -> i32 {
    let d = if d == -2 { -100 } else { d };
    neg_i32(unsafe { lin::mkdirat(d, p, m) })
}
extern "C" fn w_rename(a: *const c_char, b: *const c_char) -> i32 { neg_i32(unsafe { lin::rename(a, b) }) }
extern "C" fn w_chdir(p: *const c_char) -> i32 { neg_i32(unsafe { lin::chdir(p) }) }
extern "C" fn w_getcwd(b: *mut c_char, n: usize) -> *mut c_char {
    let r = unsafe { lin::getcwd(b, n) };
    if r.is_null() { abi::capture_errno(); }
    r
}
extern "C" fn w_chmod(p: *const c_char, m: u32) -> i32 { neg_i32(unsafe { lin::chmod(p, m) }) }
extern "C" fn w_fchmod(fd: i32, m: u32) -> i32 { neg_i32(unsafe { lin::fchmod(fd, m) }) }
extern "C" fn w_fchown(fd: i32, u: u32, g: u32) -> i32 { neg_i32(unsafe { lin::fchown(fd, u, g) }) }
pub(crate) extern "C" fn w_readlink(p: *const c_char, b: *mut c_char, n: usize) -> isize { neg_is(unsafe { lin::readlink(p, b, n) }) }
extern "C" fn w_umask(m: u32) -> u32 { unsafe { lin::umask(m) } }
extern "C" fn w_isatty(fd: i32) -> i32 {
    let r = unsafe { lin::isatty(fd) };
    if r == 0 { abi::capture_errno(); }
    r
}
extern "C" fn w_fork() -> i32 { neg_i32(unsafe { lin::fork() }) }
extern "C" fn w_setsid() -> i32 { neg_i32(unsafe { lin::setsid() }) }
extern "C" fn w_pause() -> i32 { neg_i32(unsafe { lin::pause() }) }
extern "C" fn w_waitpid(pid: i32, st: *mut i32, opt: i32) -> i32 {
    let r = neg_i32(unsafe { lin::waitpid(pid, st, opt) });
    if r > 0 && !st.is_null() {
        let s = unsafe { *st };
        if s & 0x7f != 0 && s & 0x7f != 0x7f {
            let mac = abi::linux_to_mac_sig(s & 0x7f);
            unsafe { *st = (s & !0x7f) | (mac & 0x7f) };
        }
    }
    r
}

fn copy_stat(dst: *mut u8, raw: &[u8]) {
    if dst.is_null() { return; }
    let s = abi::parse_linux_stat(raw);
    let mut mac = [0u8; 144];
    abi::write_mac_stat(&mut mac, &s);
    unsafe { std::ptr::copy_nonoverlapping(mac.as_ptr(), dst, 144); }
}
pub(crate) extern "C" fn w_stat(p: *const c_char, b: *mut u8) -> i32 {
    let mut raw = [0u8; 256];
    let b2 = raw.as_mut_ptr();
    let r = any_case(p, |r| *r < 0, |p| unsafe { lin::stat(p, b2) });
    if r < 0 { abi::capture_errno(); return -1; }
    copy_stat(b, &raw);
    0
}
pub(crate) extern "C" fn w_lstat(p: *const c_char, b: *mut u8) -> i32 {
    let mut raw = [0u8; 256];
    let b2 = raw.as_mut_ptr();
    let r = any_case(p, |r| *r < 0, |p| unsafe { lin::lstat(p, b2) });
    if r < 0 { abi::capture_errno(); return -1; }
    copy_stat(b, &raw);
    0
}
pub(crate) extern "C" fn w_fstat(fd: i32, b: *mut u8) -> i32 {
    let mut raw = [0u8; 256];
    let r = unsafe { lin::fstat(fd, raw.as_mut_ptr()) };
    if r < 0 { abi::capture_errno(); return -1; }
    copy_stat(b, &raw);
    0
}
pub(crate) extern "C" fn w_fstatat(d: i32, p: *const c_char, b: *mut u8, flags: i32) -> i32 {
    let d = if d == -2 { -100 } else { d };
    let mut fl = 0;
    if flags & 0x20 != 0 { fl |= 0x100; }
    let mut raw = [0u8; 256];
    let r = unsafe { lin::fstatat(d, p, raw.as_mut_ptr(), fl) };
    if r < 0 { abi::capture_errno(); return -1; }
    copy_stat(b, &raw);
    0
}

fn write_statfs(dst: *mut u8, raw: &[u8]) {
    if dst.is_null() || raw.len() < 88 { return; }
    // macOS `struct statfs` (64-bit inode, statfs$INODE64) is exactly 2168 bytes.
    let mut mac = vec![0u8; 2168];
    let bsize = i64::from_le_bytes(raw[8..16].try_into().unwrap());
    let blocks = u64::from_le_bytes(raw[16..24].try_into().unwrap());
    let bfree = u64::from_le_bytes(raw[24..32].try_into().unwrap());
    let bavail = u64::from_le_bytes(raw[32..40].try_into().unwrap());
    let files = u64::from_le_bytes(raw[40..48].try_into().unwrap());
    let ffree = u64::from_le_bytes(raw[48..56].try_into().unwrap());
    mac[0..4].copy_from_slice(&(bsize as u32).to_le_bytes());
    mac[4..8].copy_from_slice(&(bsize as u32).to_le_bytes());
    mac[8..16].copy_from_slice(&blocks.to_le_bytes());
    mac[16..24].copy_from_slice(&bfree.to_le_bytes());
    mac[24..32].copy_from_slice(&bavail.to_le_bytes());
    mac[32..40].copy_from_slice(&files.to_le_bytes());
    mac[40..48].copy_from_slice(&ffree.to_le_bytes());
    let ftype = i64::from_le_bytes(raw[0..8].try_into().unwrap());
    let ty: &[u8] = match ftype {
        0xEF53 => b"ext4\0",
        0x9123683E => b"btrfs\0",
        0x01021994 => b"tmpfs\0",
        0x58465342 => b"xfs\0",
        _ => b"apfs\0",
    };
    let n = ty.len().min(15);
    mac[72..72 + n].copy_from_slice(&ty[..n]);
    mac[88..90].copy_from_slice(b"/\0");
    unsafe { std::ptr::copy_nonoverlapping(mac.as_ptr(), dst, mac.len()) };
}
extern "C" fn w_statfs(p: *const c_char, b: *mut u8) -> i32 {
    let mut raw = [0u8; 256];
    let r = unsafe { lin::statfs(p, raw.as_mut_ptr()) };
    if r < 0 { abi::capture_errno(); return -1; }
    write_statfs(b, &raw);
    0
}
extern "C" fn w_fstatfs(fd: i32, b: *mut u8) -> i32 {
    let mut raw = [0u8; 256];
    let r = unsafe { lin::fstatfs(fd, raw.as_mut_ptr()) };
    if r < 0 { abi::capture_errno(); return -1; }
    write_statfs(b, &raw);
    0
}
/// Translate Linux x86_64 `struct statvfs` (112 bytes, 64-bit block/inode counts)
/// to macOS x86_64 `struct statvfs` (64 bytes, 32-bit fsblkcnt_t/fsfilcnt_t).
fn write_statvfs(dst: *mut u8, raw: &[u8; 128]) {
    if dst.is_null() {
        return;
    }
    let ru64 = |off: usize| u64::from_ne_bytes(raw[off..off + 8].try_into().unwrap());
    let bsize = ru64(0x00);
    let mut frsize = ru64(0x08).max(1);
    let mut blocks = ru64(0x10);
    let mut bfree = ru64(0x18);
    let mut bavail = ru64(0x20);
    while blocks > u32::MAX as u64 {
        frsize = frsize.saturating_mul(2);
        blocks >>= 1;
        bfree >>= 1;
        bavail >>= 1;
    }
    let files = ru64(0x28).min(u32::MAX as u64) as u32;
    let ffree = ru64(0x30).min(u32::MAX as u64) as u32;
    let favail = ru64(0x38).min(u32::MAX as u64) as u32;
    let fsid = ru64(0x40);
    let flag = ru64(0x48);
    let namemax = ru64(0x50);
    let mut out = [0u8; 64];
    out[0x00..0x08].copy_from_slice(&bsize.to_le_bytes());
    out[0x08..0x10].copy_from_slice(&frsize.to_le_bytes());
    out[0x10..0x14].copy_from_slice(&(blocks as u32).to_le_bytes());
    out[0x14..0x18].copy_from_slice(&(bfree as u32).to_le_bytes());
    out[0x18..0x1c].copy_from_slice(&(bavail as u32).to_le_bytes());
    out[0x1c..0x20].copy_from_slice(&files.to_le_bytes());
    out[0x20..0x24].copy_from_slice(&ffree.to_le_bytes());
    out[0x24..0x28].copy_from_slice(&favail.to_le_bytes());
    out[0x28..0x30].copy_from_slice(&fsid.to_le_bytes());
    out[0x30..0x38].copy_from_slice(&flag.to_le_bytes());
    out[0x38..0x40].copy_from_slice(&namemax.to_le_bytes());
    unsafe { std::ptr::copy_nonoverlapping(out.as_ptr(), dst, 64) };
}
extern "C" fn w_statvfs(p: *const c_char, b: *mut u8) -> i32 {
    let mut raw = [0u8; 128];
    let r = unsafe { lin::statvfs(p, raw.as_mut_ptr()) };
    if r < 0 { abi::capture_errno(); return -1; }
    write_statvfs(b, &raw);
    0
}
extern "C" fn w_fstatvfs(fd: i32, b: *mut u8) -> i32 {
    let mut raw = [0u8; 128];
    let r = unsafe { lin::fstatvfs(fd, raw.as_mut_ptr()) };
    if r < 0 { abi::capture_errno(); return -1; }
    write_statvfs(b, &raw);
    0
}

fn dir_store() -> std::sync::MutexGuard<'static, HashMap<usize, Vec<u8>>> {
    static D: OnceLock<Mutex<HashMap<usize, Vec<u8>>>> = OnceLock::new();
    D.get_or_init(|| Mutex::new(HashMap::new())).lock().unwrap_or_else(|e| e.into_inner())
}
extern "C" fn w_opendir(p: *const c_char) -> *mut c_void {
    let d = any_case(p, |d: &*mut c_void| d.is_null(), |p| unsafe { lin::opendir(p) });
    if d.is_null() { abi::capture_errno(); }
    d
}
extern "C" fn w_fdopendir(fd: i32) -> *mut c_void {
    let d = unsafe { lin::fdopendir(fd) };
    if d.is_null() { abi::capture_errno(); }
    d
}
extern "C" fn w_closedir(d: *mut c_void) -> i32 {
    dir_store().remove(&(d as usize));
    neg_i32(unsafe { lin::closedir(d) })
}
extern "C" fn w_readdir(d: *mut c_void) -> *mut u8 {
    abi::clear_linux_errno();
    let ent = unsafe { lin::readdir(d) };
    if ent.is_null() {
        if abi::linux_errno() != 0 { abi::capture_errno(); }
        return std::ptr::null_mut();
    }
    let ino = unsafe { (ent as *const u64).read_unaligned() };
    let off = unsafe { (ent.add(8) as *const u64).read_unaligned() };
    let typ = unsafe { *ent.add(18) };
    let name = unsafe { CStr::from_ptr(ent.add(19) as *const c_char) }.to_bytes();
    let mut buf = vec![0u8; abi::MAC_DIRENT_SIZE];
    abi::write_mac_dirent(&mut buf, ino, off, typ, name);
    let mut map = dir_store();
    let slot = map.entry(d as usize).or_default();
    *slot = buf;
    slot.as_mut_ptr()
}

extern "C" fn w_alphasort(a: *const *const u8, b: *const *const u8) -> i32 {
    if a.is_null() || b.is_null() { return 0; }
    unsafe {
        let pa = (*a).add(21) as *const c_char;
        let pb = (*b).add(21) as *const c_char;
        CStr::from_ptr(pa).to_bytes().cmp(CStr::from_ptr(pb).to_bytes()) as i32
    }
}

extern "C" fn w_scandir(
    dirname: *const c_char,
    namelist: *mut *mut *mut u8,
    filter: Option<extern "C" fn(*const u8) -> i32>,
    compar: Option<extern "C" fn(*const *const u8, *const *const u8) -> i32>,
) -> i32 {
    if dirname.is_null() || namelist.is_null() {
        abi::set_mac_errno(22);
        return -1;
    }
    let dir = w_opendir(dirname);
    if dir.is_null() {
        return -1;
    }
    let mut entries: Vec<*mut u8> = Vec::new();
    loop {
        let ent = w_readdir(dir);
        if ent.is_null() {
            break;
        }
        if let Some(f) = filter {
            if f(ent) == 0 {
                continue;
            }
        }
        let copy = unsafe { lin::malloc(abi::MAC_DIRENT_SIZE) };
        if copy.is_null() {
            for p in entries { unsafe { lin::free(p) }; }
            w_closedir(dir);
            abi::set_mac_errno(12);
            return -1;
        }
        unsafe { std::ptr::copy_nonoverlapping(ent, copy, abi::MAC_DIRENT_SIZE) };
        entries.push(copy);
    }
    w_closedir(dir);
    if let Some(cmp) = compar {
        entries.sort_by(|a, b| {
            let r = cmp(a as *const *mut u8 as *const *const u8, b as *const *mut u8 as *const *const u8);
            r.cmp(&0)
        });
    }
    let n = entries.len();
    let arr = unsafe { lin::malloc((n.max(1)) * std::mem::size_of::<*mut u8>()) as *mut *mut u8 };
    if arr.is_null() {
        for p in entries { unsafe { lin::free(p) }; }
        abi::set_mac_errno(12);
        return -1;
    }
    for (i, p) in entries.into_iter().enumerate() {
        unsafe { *arr.add(i) = p };
    }
    unsafe { *namelist = arr };
    n as i32
}

pub(crate) extern "C" fn w_mmap(a: *mut c_void, n: usize, prot: i32, flags: i32, fd: i32, off: i64) -> *mut c_void {
    let lflags = abi::mac_mmap_to_linux(flags);
    let p = unsafe { lin::mmap(a, n, prot, lflags, fd, off) };
    if p as isize == -1 {
        abi::capture_errno();
    } else if fd < 0 && (prot == 0 || n >= (64 << 20)) {
        // Prevent Chromium/V8 multi-GB anonymous virtual reservations from blowing up coredumps.
        unsafe { lin::madvise(p, n, 16 /* MADV_DONTDUMP */) };
    }
    p
}
pub(crate) extern "C" fn w_munmap(a: *mut c_void, n: usize) -> i32 { neg_i32(unsafe { lin::munmap(a, n) }) }
pub(crate) extern "C" fn w_mprotect(a: *mut c_void, n: usize, prot: i32) -> i32 { neg_i32(unsafe { lin::mprotect(a, n, prot) }) }
pub(crate) extern "C" fn w_madvise(a: *mut c_void, n: usize, adv: i32) -> i32 {
    neg_i32(unsafe { lin::madvise(a, n, abi::mac_madvise_to_linux(adv)) })
}
extern "C" fn w_msync(a: *mut c_void, n: usize, fl: i32) -> i32 {
    neg_i32(unsafe { lin::msync(a, n, abi::mac_msync_to_linux(fl)) })
}
extern "C" fn w_mlock(a: *const c_void, n: usize) -> i32 { neg_i32(unsafe { lin::mlock(a, n) }) }
extern "C" fn w_mincore(a: *mut c_void, n: usize, v: *mut u8) -> i32 { neg_i32(unsafe { lin::mincore(a, n, v) }) }

fn sa_in(sa: *const u8, len: u32) -> Vec<u8> {
    if sa.is_null() || len == 0 { return Vec::new(); }
    let n = len as usize;
    abi::mac_sa_to_linux(unsafe { std::slice::from_raw_parts(sa, n) })
}
fn sa_out(dst: *mut u8, lenp: *mut u32, lin: &[u8]) {
    if dst.is_null() || lenp.is_null() { return; }
    let mac = abi::linux_sa_to_mac(lin);
    let cap = unsafe { *lenp } as usize;
    let n = mac.len().min(cap.max(mac.len()));
    let n = mac.len().min(if cap == 0 { mac.len() } else { cap });
    unsafe {
        if n > 0 { std::ptr::copy_nonoverlapping(mac.as_ptr(), dst, n); }
        *lenp = mac[0] as u32;
    }
}
extern "C" fn w_socket(dom: i32, ty: i32, proto: i32) -> i32 {
    neg_i32(unsafe { lin::socket(abi::mac_af_to_linux(dom), abi::mac_sock_type_to_linux(ty), proto) })
}
extern "C" fn w_socketpair(dom: i32, ty: i32, proto: i32, sv: *mut i32) -> i32 {
    neg_i32(unsafe { lin::socketpair(abi::mac_af_to_linux(dom), abi::mac_sock_type_to_linux(ty), proto, sv) })
}
extern "C" fn w_bind(fd: i32, a: *const u8, n: u32) -> i32 {
    let lin = sa_in(a, n);
    neg_i32(unsafe { lin::bind(fd, lin.as_ptr(), lin.len() as u32) })
}
extern "C" fn w_connect(fd: i32, a: *const u8, n: u32) -> i32 {
    let lin = sa_in(a, n);
    neg_i32(unsafe { lin::connect(fd, lin.as_ptr(), lin.len() as u32) })
}
extern "C" fn w_listen(fd: i32, b: i32) -> i32 {
    let r = neg_i32(unsafe { lin::listen(fd, b) });
    if std::env::var_os("OBUNTU_MAC_KQ").is_some() {
        eprintln!("sock listen fd={fd} backlog={b} -> {r}");
    }
    r
}
extern "C" fn w_shutdown(fd: i32, how: i32) -> i32 { neg_i32(unsafe { lin::shutdown(fd, how) }) }
fn addr_call(fd: i32, a: *mut u8, n: *mut u32, f: unsafe extern "C" fn(i32, *mut u8, *mut u32) -> i32) -> i32 {
    let mut buf = [0u8; 128];
    let mut ln = 128u32;
    let r = unsafe { f(fd, buf.as_mut_ptr(), &mut ln) };
    if r < 0 { abi::capture_errno(); return -1; }
    sa_out(a, n, &buf[..ln as usize]);
    r
}
extern "C" fn w_accept(fd: i32, a: *mut u8, n: *mut u32) -> i32 {
    let r = addr_call(fd, a, n, lin::accept);
    if std::env::var_os("OBUNTU_MAC_KQ").is_some() {
        eprintln!("sock accept fd={fd} -> {r} errno={}", abi::mac_errno());
    }
    r
}
extern "C" fn w_getsockname(fd: i32, a: *mut u8, n: *mut u32) -> i32 { addr_call(fd, a, n, lin::getsockname) }
extern "C" fn w_getpeername(fd: i32, a: *mut u8, n: *mut u32) -> i32 { addr_call(fd, a, n, lin::getpeername) }
extern "C" fn w_send(fd: i32, b: *const u8, n: usize, f: i32) -> isize { neg_is(unsafe { lin::send(fd, b, n, msg_flags(fd, f)) }) }
extern "C" fn w_recv(fd: i32, b: *mut u8, n: usize, f: i32) -> isize { neg_is(unsafe { lin::recv(fd, b, n, msg_flags(fd, f)) }) }
#[no_mangle]
extern "C" fn obuntu_sendto_impl(fd: i32, b: *const u8, n: usize, f: i32, a: *const u8, al: u32) -> isize {
    let lin = sa_in(a, al);
    let (p, l) = if lin.is_empty() { (std::ptr::null(), 0) } else { (lin.as_ptr(), lin.len() as u32) };
    neg_is(unsafe { lin::sendto(fd, b, n, msg_flags(fd, f), p, l) })
}
// Chromium on macOS inspects `%rdx == 0` right after `_sendto` returns (XNU syscall return contract,
// crbug.com/1428430); zero `%rdx` before returning so optimized Rust epilogues never trigger ERR_NETWORK_CHANGED.
std::arch::global_asm!(
    ".global obuntu_sendto_darwin",
    "obuntu_sendto_darwin:",
    "sub rsp, 8",
    "call obuntu_sendto_impl",
    "xor edx, edx",
    "add rsp, 8",
    "ret"
);
extern "C" { fn obuntu_sendto_darwin(); }
extern "C" fn w_recvfrom(fd: i32, b: *mut u8, n: usize, f: i32, a: *mut u8, al: *mut u32) -> isize {
    let mut buf = [0u8; 128];
    let mut ln = 128u32;
    let use_addr = !a.is_null();
    let r = unsafe { lin::recvfrom(fd, b, n, msg_flags(fd, f), if use_addr { buf.as_mut_ptr() } else { std::ptr::null_mut() }, if use_addr { &mut ln } else { std::ptr::null_mut() }) };
    if r < 0 { abi::capture_errno(); return -1; }
    if use_addr { sa_out(a, al, &buf[..ln as usize]); }
    r
}

fn translate_cmsg_to_linux(mac: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut o = 0;
    while o + 12 <= mac.len() {
        let len = u32::from_le_bytes(mac[o..o + 4].try_into().unwrap()) as usize;
        if len < 12 || o + len > mac.len() { break; }
        let level = i32::from_le_bytes(mac[o + 4..o + 8].try_into().unwrap());
        let typ = i32::from_le_bytes(mac[o + 8..o + 12].try_into().unwrap());
        let data = &mac[o + 12..o + len];
        let level = abi::mac_socklevel_to_linux(level);
        let mut hdr = vec![0u8; 16];
        let total = (16 + data.len() + 7) & !7;
        hdr.resize(total, 0);
        hdr[..8].copy_from_slice(&(total as u64).to_le_bytes());
        hdr[8..12].copy_from_slice(&level.to_le_bytes());
        hdr[12..16].copy_from_slice(&typ.to_le_bytes());
        hdr[16..16 + data.len()].copy_from_slice(data);
        out.extend_from_slice(&hdr);
        o = (o + len + 3) & !3;
    }
    out
}
fn translate_cmsg_to_mac(lin: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut o = 0;
    while o + 16 <= lin.len() {
        let len = u64::from_le_bytes(lin[o..o + 8].try_into().unwrap()) as usize;
        if len < 16 || o + len > lin.len() { break; }
        let mut level = i32::from_le_bytes(lin[o + 8..o + 12].try_into().unwrap());
        let typ = i32::from_le_bytes(lin[o + 12..o + 16].try_into().unwrap());
        if level == 1 { level = 0xffff; }
        let data = &lin[o + 16..o + len];
        let total = (12 + data.len() + 3) & !3;
        let mut hdr = vec![0u8; total];
        hdr[..4].copy_from_slice(&(total as u32).to_le_bytes());
        hdr[4..8].copy_from_slice(&level.to_le_bytes());
        hdr[8..12].copy_from_slice(&typ.to_le_bytes());
        let n = data.len().min(total - 12);
        hdr[12..12 + n].copy_from_slice(&data[..n]);
        out.extend_from_slice(&hdr);
        o = (o + len + 7) & !7;
    }
    out
}

extern "C" fn w_sendmsg(fd: i32, msg: *const u8, flags: i32) -> isize {
    if msg.is_null() { abi::set_mac_errno(abi::MAC_EFAULT); return -1; }
    let name = unsafe { (msg as *const u64).read_unaligned() } as *const u8;
    let namelen = unsafe { (msg.add(8) as *const u32).read_unaligned() };
    let iov = unsafe { (msg.add(16) as *const u64).read_unaligned() };
    let iovlen = unsafe { (msg.add(24) as *const i32).read_unaligned() } as u64;
    let control = unsafe { (msg.add(32) as *const u64).read_unaligned() } as *const u8;
    let clen = unsafe { (msg.add(40) as *const u32).read_unaligned() } as usize;
    let lin_name = sa_in(name, namelen);
    let lin_c = if control.is_null() || clen == 0 {
        Vec::new()
    } else {
        translate_cmsg_to_linux(unsafe { std::slice::from_raw_parts(control, clen) })
    };
    let mut lm = [0u8; 56];
    if !lin_name.is_empty() {
        lm[0..8].copy_from_slice(&(lin_name.as_ptr() as u64).to_le_bytes());
        lm[8..12].copy_from_slice(&(lin_name.len() as u32).to_le_bytes());
    }
    lm[16..24].copy_from_slice(&iov.to_le_bytes());
    lm[24..32].copy_from_slice(&iovlen.to_le_bytes());
    if !lin_c.is_empty() {
        lm[32..40].copy_from_slice(&(lin_c.as_ptr() as u64).to_le_bytes());
        lm[40..48].copy_from_slice(&(lin_c.len() as u64).to_le_bytes());
    }
    neg_is(unsafe { lin::sendmsg(fd, lm.as_ptr(), msg_flags(fd, flags)) })
}
extern "C" fn w_recvmsg(fd: i32, msg: *mut u8, flags: i32) -> isize {
    if msg.is_null() { abi::set_mac_errno(abi::MAC_EFAULT); return -1; }
    let name = unsafe { (msg as *const u64).read_unaligned() } as *mut u8;
    let namelen = unsafe { (msg.add(8) as *const u32).read_unaligned() };
    let iov = unsafe { (msg.add(16) as *const u64).read_unaligned() };
    let iovlen = unsafe { (msg.add(24) as *const i32).read_unaligned() } as u64;
    let control = unsafe { (msg.add(32) as *const u64).read_unaligned() } as *mut u8;
    let clen = unsafe { (msg.add(40) as *const u32).read_unaligned() } as usize;
    let mut namebuf = vec![0u8; namelen.max(128) as usize];
    let mut cbuf = vec![0u8; clen.max(16) + 64];
    let mut lm = [0u8; 56];
    if !name.is_null() {
        lm[0..8].copy_from_slice(&(namebuf.as_mut_ptr() as u64).to_le_bytes());
        lm[8..12].copy_from_slice(&(namebuf.len() as u32).to_le_bytes());
    }
    lm[16..24].copy_from_slice(&iov.to_le_bytes());
    lm[24..32].copy_from_slice(&iovlen.to_le_bytes());
    if !control.is_null() && clen > 0 {
        lm[32..40].copy_from_slice(&(cbuf.as_mut_ptr() as u64).to_le_bytes());
        lm[40..48].copy_from_slice(&(cbuf.len() as u64).to_le_bytes());
    }
    let r = unsafe { lin::recvmsg(fd, lm.as_mut_ptr(), msg_flags(fd, flags)) };
    if r < 0 { abi::capture_errno(); return -1; }
    if !name.is_null() {
        let ln = u32::from_le_bytes(lm[8..12].try_into().unwrap()) as usize;
        let mut lp = namelen;
        sa_out(name, &mut lp, &namebuf[..ln.min(namebuf.len())]);
        unsafe { (msg.add(8) as *mut u32).write_unaligned(lp) };
    }
    if !control.is_null() && clen > 0 {
        let ln = u64::from_le_bytes(lm[40..48].try_into().unwrap()) as usize;
        let mac = translate_cmsg_to_mac(&cbuf[..ln.min(cbuf.len())]);
        let n = mac.len().min(clen);
        unsafe {
            std::ptr::copy_nonoverlapping(mac.as_ptr(), control, n);
            (msg.add(40) as *mut u32).write_unaligned(n as u32);
        }
    }
    let lflags = i32::from_le_bytes(lm[48..52].try_into().unwrap());
    unsafe { (msg.add(44) as *mut i32).write_unaligned(abi::linux_msg_to_mac(lflags)) };
    r
}

extern "C" fn w_getsockopt(fd: i32, level: i32, opt: i32, val: *mut u8, len: *mut u32) -> i32 {
    let lvl = abi::mac_socklevel_to_linux(level);
    if level == 0xffff {
        if opt == 0x1022 {
            if !val.is_null() && !len.is_null() && unsafe { *len } >= 4 {
                let on: i32 = if nosig(fd) { 1 } else { 0 };
                unsafe { std::ptr::copy_nonoverlapping(on.to_le_bytes().as_ptr(), val, 4); *len = 4; }
            }
            return 0;
        }
        let Some(lo) = abi::mac_so_to_linux(opt) else {
            abi::set_mac_errno(abi::MAC_ENOTSUP);
            return -1;
        };
        if lo < 0 { return 0; }
        let r = unsafe { lin::getsockopt(fd, lvl, lo, val, len) };
        if r < 0 { abi::capture_errno(); return -1; }
        if opt == 0x1007 && !val.is_null() {
            let e = unsafe { (val as *const i32).read_unaligned() };
            let m = abi::linux_to_mac_errno(e);
            unsafe { (val as *mut i32).write_unaligned(m) };
        }
        return r;
    }
    neg_i32(unsafe { lin::getsockopt(fd, lvl, opt, val, len) })
}
extern "C" fn w_setsockopt(fd: i32, level: i32, opt: i32, val: *const u8, len: u32) -> i32 {
    let lvl = abi::mac_socklevel_to_linux(level);
    if level == 0xffff {
        if opt == 0x1022 {
            let on = !val.is_null() && len >= 4 && unsafe { (val as *const i32).read_unaligned() } != 0;
            set_nosig(fd, on);
            return 0;
        }
        let Some(lo) = abi::mac_so_to_linux(opt) else {
            abi::set_mac_errno(abi::MAC_ENOTSUP);
            return -1;
        };
        if lo < 0 { return 0; }
        return neg_i32(unsafe { lin::setsockopt(fd, lvl, lo, val, len) });
    }
    let lopt = if lvl == 6 {
        match opt {
            0x10 => 4,   // Darwin TCP_KEEPALIVE (0x10) -> Linux TCP_KEEPIDLE (4)
            0x101 => 5,  // Darwin TCP_KEEPINTVL (0x101) -> Linux TCP_KEEPINTVL (5)
            0x102 => 6,  // Darwin TCP_KEEPCNT (0x102) -> Linux TCP_KEEPCNT (6)
            other => other,
        }
    } else {
        opt
    };
    neg_i32(unsafe { lin::setsockopt(fd, lvl, lopt, val, len) })
}

pub(crate) extern "C" fn w_fcntl(fd: i32, cmd: i32, arg: usize) -> i32 {
    match cmd {
        50 | 102 => {
            // F_GETPATH / F_GETPATH_NOFIRMLINK
            let link = format!("/proc/self/fd/{fd}");
            match std::fs::read_link(&link) {
                Ok(p) => {
                    let s = p.to_string_lossy();
                    let b = s.as_bytes();
                    if b.len() >= 1024 {
                        abi::set_mac_errno(abi::MAC_ENAMETOOLONG);
                        return -1;
                    }
                    unsafe {
                        std::ptr::copy_nonoverlapping(b.as_ptr(), arg as *mut u8, b.len());
                        *(arg as *mut u8).add(b.len()) = 0;
                    }
                    0
                }
                Err(_) => { abi::capture_errno(); -1 }
            }
        }
        73 => {
            let on = arg != 0;
            set_nosig(fd, on);
            0
        }
        74 => {
            if arg != 0 {
                unsafe { *(arg as *mut i32) = if nosig(fd) { 1 } else { 0 } };
            }
            0
        }
        51 | 85 => w_fsync(fd),
        48 | 55 | 62 => 0,
        7 | 8 | 9 | 90 | 91 | 92 => {
            let mac = unsafe { std::slice::from_raw_parts(arg as *const u8, 24) };
            let lin = abi::mac_flock_bytes_to_linux(mac);
            let lcmd = abi::mac_flock_to_linux(cmd).unwrap_or(cmd);
            let mut lbuf = lin;
            let r = unsafe { lin::fcntl(fd, lcmd, lbuf.as_mut_ptr() as usize) };
            if r < 0 { abi::capture_errno(); return -1; }
            let back = abi::linux_flock_bytes_to_mac(&lbuf);
            unsafe { std::ptr::copy_nonoverlapping(back.as_ptr(), arg as *mut u8, 24) };
            r
        }
        _ => {
            let (lcmd, larg) = match cmd {
                3 => (3, 0), // GETFL, arg ignored
                4 => (4, abi::mac_open_to_linux(arg as i32) as usize),
                other => (abi::mac_flock_to_linux(other).unwrap_or(other), arg),
            };
            let r = unsafe { lin::fcntl(fd, lcmd, larg) };
            if r < 0 {
                abi::capture_errno();
                return -1;
            }
            if cmd == 3 { abi::linux_open_to_mac(r) } else { r }
        }
    }
}
extern "C" fn w_ioctl(fd: i32, req: u64, arg: usize) -> i32 {
    neg_i32(unsafe { lin::ioctl(fd, abi::mac_ioctl_to_linux(req), arg) })
}
extern "C" fn w_flock(fd: i32, op: i32) -> i32 { neg_i32(unsafe { lin::flock(fd, op) }) }

static HANDLERS: [AtomicU64; 64] = [const { AtomicU64::new(0) }; 64];
static HANDLERS_INFO: [AtomicU64; 64] = [const { AtomicU64::new(0) }; 64];
static HANDLERS_MASK: [std::sync::atomic::AtomicU32; 64] = [const { std::sync::atomic::AtomicU32::new(0) }; 64];
static HANDLERS_FLAGS: [std::sync::atomic::AtomicI32; 64] = [const { std::sync::atomic::AtomicI32::new(0) }; 64];

thread_local! {
    static SIG_TRAMP_DEPTH: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

#[repr(C)]
#[derive(Clone, Copy)]
struct MacSigaction {
    handler: u64, // offset 0..8  (union __sigaction_u)
    mask: u32,    // offset 8..12 (sigset_t)
    flags: i32,   // offset 12..16 (int)
}

#[repr(C)]
#[derive(Clone, Copy)]
struct MacStackT {
    ss_sp: *mut c_void, // offset 0..8
    ss_size: usize,     // offset 8..16
    ss_flags: i32,      // offset 16..20
    _pad: i32,          // offset 20..24
}

#[repr(C)]
#[derive(Clone, Copy)]
struct LinuxStackT {
    ss_sp: *mut c_void, // offset 0..8
    ss_flags: i32,      // offset 8..12
    _pad: i32,          // offset 12..16
    ss_size: usize,     // offset 16..24
}

#[repr(C)]
#[derive(Clone, Copy)]
struct MacMContext64 {
    // __darwin_x86_exception_state64 (+0..16)
    trapno: u16,
    cpu: u16,
    err: u32,
    faultvaddr: u64,
    // __darwin_x86_thread_state64 (+16..184)
    rax: u64,
    rbx: u64,
    rcx: u64,
    rdx: u64,
    rdi: u64,
    rsi: u64,
    rbp: u64,
    rsp: u64,
    r8: u64,
    r9: u64,
    r10: u64,
    r11: u64,
    r12: u64,
    r13: u64,
    r14: u64,
    r15: u64,
    rip: u64,
    rflags: u64,
    cs: u64,
    fs: u64,
    gs: u64,
    // __darwin_x86_float_state64 (+184..712)
    fp_pad: [u8; 528],
}

#[repr(C)]
#[derive(Clone, Copy)]
struct MacUContext64 {
    uc_onstack: i32,
    uc_sigmask: u32,
    uc_stack: MacStackT,
    uc_link: *mut MacUContext64,
    uc_mcsize: usize,
    uc_mcontext: *mut MacMContext64, // offset 48 (0x30)
}

unsafe fn linux_to_mac_ucontext(linux_ctx: *const c_void, mac_uc: &mut MacUContext64, mac_mc: &mut MacMContext64) {
    *mac_mc = unsafe { std::mem::zeroed() };
    *mac_uc = MacUContext64 {
        uc_onstack: 0,
        uc_sigmask: 0,
        uc_stack: MacStackT { ss_sp: std::ptr::null_mut(), ss_size: 0, ss_flags: 0, _pad: 0 },
        uc_link: std::ptr::null_mut(),
        uc_mcsize: std::mem::size_of::<MacMContext64>(),
        uc_mcontext: mac_mc as *mut MacMContext64,
    };
    if linux_ctx.is_null() {
        return;
    }
    // Linux x86_64 ucontext_t: uc_stack at +16, uc_mcontext.gregs[23] at +40.
    let base = linux_ctx as *const u8;
    let lstack = unsafe { (base.add(16) as *const LinuxStackT).read_unaligned() };
    let mut mflags = 0i32;
    if lstack.ss_flags & 1 != 0 { mflags |= 1; } // SS_ONSTACK
    if lstack.ss_flags & 2 != 0 { mflags |= 4; } // SS_DISABLE
    mac_uc.uc_stack = MacStackT { ss_sp: lstack.ss_sp, ss_size: lstack.ss_size, ss_flags: mflags, _pad: 0 };
    mac_uc.uc_onstack = i32::from(lstack.ss_flags & 1 != 0);
    let gregs = base.add(40) as *const u64;
    unsafe {
        mac_mc.r8 = gregs.add(0).read_unaligned();
        mac_mc.r9 = gregs.add(1).read_unaligned();
        mac_mc.r10 = gregs.add(2).read_unaligned();
        mac_mc.r11 = gregs.add(3).read_unaligned();
        mac_mc.r12 = gregs.add(4).read_unaligned();
        mac_mc.r13 = gregs.add(5).read_unaligned();
        mac_mc.r14 = gregs.add(6).read_unaligned();
        mac_mc.r15 = gregs.add(7).read_unaligned();
        mac_mc.rdi = gregs.add(8).read_unaligned();
        mac_mc.rsi = gregs.add(9).read_unaligned();
        mac_mc.rbp = gregs.add(10).read_unaligned();
        mac_mc.rbx = gregs.add(11).read_unaligned();
        mac_mc.rdx = gregs.add(12).read_unaligned();
        mac_mc.rax = gregs.add(13).read_unaligned();
        mac_mc.rcx = gregs.add(14).read_unaligned();
        mac_mc.rsp = gregs.add(15).read_unaligned();
        mac_mc.rip = gregs.add(16).read_unaligned();
        mac_mc.rflags = gregs.add(17).read_unaligned();
        let csgsfs = gregs.add(18).read_unaligned();
        mac_mc.cs = csgsfs & 0xffff;
        mac_mc.gs = (csgsfs >> 16) & 0xffff;
        mac_mc.fs = (csgsfs >> 32) & 0xffff;
        mac_mc.err = gregs.add(19).read_unaligned() as u32;
        mac_mc.trapno = gregs.add(20).read_unaligned() as u16;
        mac_mc.faultvaddr = gregs.add(22).read_unaligned();
    }
}

unsafe fn mac_to_linux_ucontext(mac_mc: &MacMContext64, linux_ctx: *mut c_void) {
    if linux_ctx.is_null() {
        return;
    }
    let gregs = unsafe { (linux_ctx as *mut u8).add(40) as *mut u64 };
    unsafe {
        gregs.add(0).write_unaligned(mac_mc.r8);
        gregs.add(1).write_unaligned(mac_mc.r9);
        gregs.add(2).write_unaligned(mac_mc.r10);
        gregs.add(3).write_unaligned(mac_mc.r11);
        gregs.add(4).write_unaligned(mac_mc.r12);
        gregs.add(5).write_unaligned(mac_mc.r13);
        gregs.add(6).write_unaligned(mac_mc.r14);
        gregs.add(7).write_unaligned(mac_mc.r15);
        gregs.add(8).write_unaligned(mac_mc.rdi);
        gregs.add(9).write_unaligned(mac_mc.rsi);
        gregs.add(10).write_unaligned(mac_mc.rbp);
        gregs.add(11).write_unaligned(mac_mc.rbx);
        gregs.add(12).write_unaligned(mac_mc.rdx);
        gregs.add(13).write_unaligned(mac_mc.rax);
        gregs.add(14).write_unaligned(mac_mc.rcx);
        gregs.add(15).write_unaligned(mac_mc.rsp);
        gregs.add(16).write_unaligned(mac_mc.rip);
        gregs.add(17).write_unaligned(mac_mc.rflags);
    }
}

extern "C" fn sig_tramp(sig: i32) {
    let mac = abi::linux_to_mac_sig(sig);
    if !(1..64).contains(&mac) { return; }
    let is_fatal = matches!(mac, 4 | 5 | 6 | 7 | 8 | 10 | 11);
    let prev_depth = SIG_TRAMP_DEPTH.with(|d| {
        let cur = d.get();
        d.set(cur.saturating_add(1));
        cur
    });
    if is_fatal && prev_depth > 0 {
        let mut dfl = [0u8; 152];
        unsafe {
            lin::sigaction(sig, dfl.as_ptr(), std::ptr::null_mut());
            lin::raise(sig);
        }
        return;
    }
    let h = HANDLERS[mac as usize].load(Ordering::Relaxed);
    if h > 1 {
        if crate::rosetta::is_guest_code(h) {
            let mut x = [0u64; 8];
            x[0] = mac as u64;
            let _ = crate::rosetta::call_guest_full(h, &x, &[[0u64; 2]; 8], &[]);
        } else {
            let f: extern "C" fn(i32) = unsafe { std::mem::transmute(h) };
            f(mac);
        }
    }
    SIG_TRAMP_DEPTH.with(|d| d.set(prev_depth));
}
extern "C" fn sig_tramp_info(sig: i32, info: *mut u8, ctx: *mut c_void) {
    let mac = abi::linux_to_mac_sig(sig);
    if !(1..64).contains(&mac) { return; }
    let is_fatal = matches!(mac, 4 | 5 | 6 | 7 | 8 | 10 | 11);
    let prev_depth = SIG_TRAMP_DEPTH.with(|d| {
        let cur = d.get();
        d.set(cur.saturating_add(1));
        cur
    });
    if is_fatal && prev_depth > 0 {
        // Prevent infinite signal-handler recursion if a guest crash handler faults.
        let mut dfl = [0u8; 152];
        unsafe {
            lin::sigaction(sig, dfl.as_ptr(), std::ptr::null_mut());
            lin::raise(sig);
        }
        return;
    }
    let h = HANDLERS_INFO[mac as usize].load(Ordering::Relaxed);
    if h <= 1 {
        SIG_TRAMP_DEPTH.with(|d| d.set(prev_depth));
        return;
    }
    if is_fatal {
        crate::loader::note_fatal_signal(sig, info as *const u8, ctx as *const u8);
    }
    let mut mi = [0u8; 128];
    if !info.is_null() {
        let errno = abi::linux_to_mac_errno(unsafe { (info.add(4) as *const i32).read_unaligned() });
        let code = unsafe { (info.add(8) as *const i32).read_unaligned() };
        mi[0..4].copy_from_slice(&mac.to_le_bytes());
        mi[4..8].copy_from_slice(&errno.to_le_bytes());
        mi[8..12].copy_from_slice(&code.to_le_bytes());
        // fault address or pid lives at linux offset 16; Darwin siginfo_t.si_addr is at +24
        let word = unsafe { (info.add(16) as *const u64).read_unaligned() };
        mi[24..32].copy_from_slice(&word.to_le_bytes());
        mi[12..16].copy_from_slice(&(word as u32).to_le_bytes());
    }
    let mut mac_mc: MacMContext64 = unsafe { std::mem::zeroed() };
    let mut mac_uc: MacUContext64 = unsafe { std::mem::zeroed() };
    unsafe { linux_to_mac_ucontext(ctx, &mut mac_uc, &mut mac_mc) };
    if crate::rosetta::is_guest_code(h) {
        let mut x = [0u64; 8];
        x[0] = mac as u64;
        x[1] = mi.as_mut_ptr() as u64;
        x[2] = (&mut mac_uc as *mut MacUContext64) as u64;
        let _ = crate::rosetta::call_guest_full(h, &x, &[[0u64; 2]; 8], &[]);
    } else {
        let f: extern "C" fn(i32, *mut u8, *mut c_void) = unsafe { std::mem::transmute(h) };
        f(mac, mi.as_mut_ptr(), (&mut mac_uc as *mut MacUContext64) as *mut c_void);
    }
    unsafe { mac_to_linux_ucontext(&mac_mc, ctx) };
    SIG_TRAMP_DEPTH.with(|d| d.set(prev_depth));
}

extern "C" fn w_sigaction(sig: i32, act: *const u8, old: *mut u8) -> i32 {
    if (!act.is_null() && (act as usize) < 0x1000) || (!old.is_null() && (old as usize) < 0x1000) {
        abi::set_mac_errno(14); // EFAULT
        return -1;
    }
    if !(1..64).contains(&sig) {
        abi::set_mac_errno(22); // EINVAL
        return -1;
    }
    let idx = sig as usize;
    let prev_flags = HANDLERS_FLAGS[idx].load(Ordering::Relaxed);
    let prev_mask = HANDLERS_MASK[idx].load(Ordering::Relaxed);
    let prev_handler = if prev_flags & 0x40 != 0 {
        HANDLERS_INFO[idx].load(Ordering::Relaxed)
    } else {
        HANDLERS[idx].load(Ordering::Relaxed)
    };
    let write_old = |old_ptr: *mut u8| {
        if !old_ptr.is_null() {
            // macOS struct sigaction is 16 bytes: handler[0..8], sa_mask[8..12], sa_flags[12..16].
            let prev = MacSigaction { handler: prev_handler, mask: prev_mask, flags: prev_flags };
            unsafe { (old_ptr as *mut MacSigaction).write_unaligned(prev) };
        }
    };
    // Debug aid: keep Obuntu's crash report (image+offset) instead of the app's handler.
    if std::env::var_os("OBUNTU_MAC_KEEP_CRASH_HANDLER").is_some() && matches!(sig, 4 | 5 | 10 | 11) && !act.is_null() {
        write_old(old);
        return 0;
    }
    // ARM64 guest crash handlers (e.g. Sentry/KSCrash) expect a Darwin arm64 ucontext and
    // cannot safely run inside Rosetta from an async host signal frame; keep Obuntu's crash
    // handler installed while recording the guest pointer for `old` queries.
    if !act.is_null() && matches!(sig, 4 | 5 | 6 | 7 | 8 | 10 | 11) {
        let in_act = unsafe { (act as *const MacSigaction).read_unaligned() };
        if in_act.handler > 1 && crate::rosetta::is_guest_code(in_act.handler) {
            write_old(old);
            if in_act.flags & 0x40 != 0 {
                HANDLERS_INFO[idx].store(in_act.handler, Ordering::Relaxed);
            } else {
                HANDLERS[idx].store(in_act.handler, Ordering::Relaxed);
            }
            HANDLERS_MASK[idx].store(in_act.mask, Ordering::Relaxed);
            HANDLERS_FLAGS[idx].store(in_act.flags, Ordering::Relaxed);
            return 0;
        }
    }
    let lsig = abi::mac_to_linux_sig(sig);
    // Keep Obuntu's seccomp SECCOMP_RET_TRAP SIGSYS handler for raw XNU syscalls.
    if lsig == 31 && !act.is_null() {
        write_old(old);
        return 0;
    }
    let mut lnew = [0u8; 152];
    let mut user = 0u64;
    let mut mask = 0u32;
    let mut flags = 0i32;
    let mut info = false;
    if !act.is_null() {
        let in_act = unsafe { (act as *const MacSigaction).read_unaligned() };
        user = in_act.handler;
        mask = in_act.mask;
        flags = in_act.flags;
        info = flags & 0x40 != 0;
        let m = abi::mac_sigset_to_linux(mask);
        lnew[8..136].copy_from_slice(&m);
        let lf = abi::mac_sa_flags_to_linux(flags);
        lnew[136..140].copy_from_slice(&lf.to_le_bytes());
        let handler = if user <= 1 {
            user
        } else if info {
            sig_tramp_info as u64
        } else {
            sig_tramp as u64
        };
        lnew[..8].copy_from_slice(&handler.to_le_bytes());
    }
    let mut lold = [0u8; 152];
    let r = unsafe { lin::sigaction(lsig, if act.is_null() { std::ptr::null() } else { lnew.as_ptr() }, lold.as_mut_ptr()) };
    if r < 0 { abi::capture_errno(); return -1; }
    write_old(old);
    if !act.is_null() {
        if info { HANDLERS_INFO[idx].store(user, Ordering::Relaxed); }
        else { HANDLERS[idx].store(user, Ordering::Relaxed); }
        HANDLERS_MASK[idx].store(mask, Ordering::Relaxed);
        HANDLERS_FLAGS[idx].store(flags, Ordering::Relaxed);
    }
    0
}
extern "C" fn w_signal(sig: i32, handler: usize) -> usize {
    let act = MacSigaction {
        handler: handler as u64,
        mask: 0,
        flags: std::hint::black_box(2), // SA_RESTART
    };
    let mut old = MacSigaction { handler: 0, mask: 0, flags: 0 };
    if w_sigaction(
        sig,
        (&act as *const MacSigaction) as *const u8,
        (&mut old as *mut MacSigaction) as *mut u8,
    ) < 0
    {
        return usize::MAX;
    }
    old.handler as usize
}
extern "C" fn w_kill(pid: i32, sig: i32) -> i32 { neg_i32(unsafe { lin::kill(pid, abi::mac_to_linux_sig(sig)) }) }
extern "C" fn w_raise(sig: i32) -> i32 { neg_i32(unsafe { lin::raise(abi::mac_to_linux_sig(sig)) }) }
extern "C" fn w_pthread_kill(t: u64, sig: i32) -> i32 {
    abi::linux_to_mac_errno(unsafe { lin::pthread_kill(t, abi::mac_to_linux_sig(sig)) })
}
/// macOS SIG_BLOCK 1 / SIG_UNBLOCK 2 / SIG_SETMASK 3 -> Linux 0 / 1 / 2.
fn mac_sig_how(how: i32) -> Option<i32> {
    match how { 1 => Some(0), 2 => Some(1), 3 => Some(2), _ => None }
}
extern "C" fn w_pthread_sigmask(how: i32, set: *const u32, old: *mut u32) -> i32 {
    let mut ls = [0u8; 128];
    let mut lo = [0u8; 128];
    if !set.is_null() { ls = abi::mac_sigset_to_linux(unsafe { *set }); }
    let lhow = if set.is_null() { 0 } else { match mac_sig_how(how) { Some(h) => h, None => return abi::MAC_EINVAL } };
    let r = unsafe { lin::pthread_sigmask(lhow, if set.is_null() { std::ptr::null() } else { ls.as_ptr() }, lo.as_mut_ptr()) };
    if !old.is_null() { unsafe { *old = abi::linux_sigset_to_mac(&lo) }; }
    abi::linux_to_mac_errno(r)
}
/// macOS sigset_t is a 32-bit mask of macOS signal numbers (bit n-1 = signal n).
extern "C" fn w_sigprocmask(how: i32, set: *const u32, old: *mut u32) -> i32 {
    let r = w_pthread_sigmask(how, set, old);
    if r != 0 { abi::set_mac_errno(r); return -1; }
    0
}
extern "C" fn w_sigemptyset(s: *mut u32) -> i32 { if s.is_null() { return -1; } unsafe { *s = 0 }; 0 }
extern "C" fn w_sigfillset(s: *mut u32) -> i32 { if s.is_null() { return -1; } unsafe { *s = u32::MAX }; 0 }
fn sig_ok(sig: i32) -> bool { (1..=32).contains(&sig) }
extern "C" fn w_sigaddset(s: *mut u32, sig: i32) -> i32 {
    if s.is_null() || !sig_ok(sig) { abi::set_mac_errno(abi::MAC_EINVAL); return -1; }
    unsafe { *s |= 1u32 << (sig - 1) }; 0
}
extern "C" fn w_sigdelset(s: *mut u32, sig: i32) -> i32 {
    if s.is_null() || !sig_ok(sig) { abi::set_mac_errno(abi::MAC_EINVAL); return -1; }
    unsafe { *s &= !(1u32 << (sig - 1)) }; 0
}
extern "C" fn w_sigismember(s: *const u32, sig: i32) -> i32 {
    if s.is_null() || !sig_ok(sig) { abi::set_mac_errno(abi::MAC_EINVAL); return -1; }
    (unsafe { *s } & (1u32 << (sig - 1)) != 0) as i32
}
extern "C" fn w_sigpending(s: *mut u32) -> i32 {
    extern "C" { fn sigpending(s: *mut u8) -> i32; }
    let mut l = [0u8; 128];
    if unsafe { sigpending(l.as_mut_ptr()) } != 0 { return -1; }
    if !s.is_null() { unsafe { *s = abi::linux_sigset_to_mac(&l) }; }
    0
}
extern "C" fn w_sigsuspend(s: *const u32) -> i32 {
    extern "C" { fn sigsuspend(s: *const u8) -> i32; }
    let l = abi::mac_sigset_to_linux(if s.is_null() { 0 } else { unsafe { *s } });
    unsafe { sigsuspend(l.as_ptr()) };
    abi::set_mac_errno(abi::linux_to_mac_errno(abi::linux_errno()));
    -1
}
extern "C" fn w_execvp(file: *const c_char, argv: *const *const c_char) -> i32 {
    extern "C" { static environ: *const *const c_char; }
    let f = unsafe { CStr::from_ptr(file) }.to_string_lossy().into_owned();
    if !f.contains('/') {
        if let Ok(path) = std::env::var("PATH") {
            for d in path.split(':') {
                let c = format!("{d}/{f}");
                if std::path::Path::new(&c).is_file() {
                    let c = CString::new(c).unwrap();
                    return w_execve(c.as_ptr(), argv, unsafe { environ });
                }
            }
        }
        abi::set_mac_errno(2);
        return -1;
    }
    w_execve(file, argv, unsafe { environ })
}
extern "C" fn w_pthread_setname(name: *const c_char) -> i32 {
    // Darwin's pthread_setname_np takes a single argument (const char *name) for the current thread
    // and allows up to 63 bytes; Linux's takes (pthread_t, name) with a 15-byte limit.
    if name.is_null() {
        return abi::linux_to_mac_errno(22);
    }
    let s = unsafe { CStr::from_ptr(name).to_bytes() };
    let mut buf = [0u8; 16];
    let n = s.len().min(15);
    buf[..n].copy_from_slice(&s[..n]);
    buf[n] = 0;
    let me = unsafe { lin::pthread_self() };
    abi::linux_to_mac_errno(unsafe { lin::pthread_setname_np(me, buf.as_ptr() as *const c_char) })
}
extern "C" fn w_pthread_getname(t: u64, name: *mut c_char, n: usize) -> i32 {
    abi::linux_to_mac_errno(unsafe { lin::pthread_getname_np(t, name, n) })
}
extern "C" fn w_pthread_threadid(_t: u64, out: *mut u64) -> i32 {
    if !out.is_null() {
        unsafe { *out = lin::pthread_self() };
    }
    0
}
fn linux_thread_stack(t: u64) -> Option<(*mut c_void, usize)> {
    unsafe extern "C" {
        fn pthread_getattr_np(t: u64, attr: *mut u8) -> i32;
        fn pthread_attr_getstack(attr: *const u8, addr: *mut *mut c_void, size: *mut usize) -> i32;
        fn pthread_attr_destroy(attr: *mut u8) -> i32;
    }
    let mut attr = [0u8; 64]; // glibc pthread_attr_t is 56 bytes on x86_64
    if unsafe { pthread_getattr_np(t, attr.as_mut_ptr()) } != 0 {
        return None;
    }
    let mut base: *mut c_void = std::ptr::null_mut();
    let mut size: usize = 0;
    let rc = unsafe { pthread_attr_getstack(attr.as_ptr(), &mut base, &mut size) };
    unsafe { pthread_attr_destroy(attr.as_mut_ptr()) };
    if rc == 0 && !base.is_null() && size > 0 {
        Some((base, size))
    } else {
        None
    }
}
extern "C" fn w_pthread_get_stacksize(t: u64) -> usize {
    linux_thread_stack(t).map(|(_, sz)| sz).unwrap_or(8 << 20)
}
extern "C" fn w_pthread_get_stackaddr(t: u64) -> *mut c_void {
    // macOS pthread_get_stackaddr_np returns the high end (stack base) of the downward-growing stack.
    if let Some((low, sz)) = linux_thread_stack(t) {
        return (low as usize).wrapping_add(sz) as *mut c_void;
    }
    let local: usize = 0;
    (((&local as *const usize as usize) + 0xfff) & !0xfff) as *mut c_void
}
extern "C" fn w_pthread_attr_getstacksize(attr: *const c_void, out: *mut usize) -> i32 {
    unsafe extern "C" { fn pthread_attr_getstacksize(a: *const c_void, s: *mut usize) -> i32; }
    abi::linux_to_mac_errno(unsafe { pthread_attr_getstacksize(attr, out) })
}

extern "C" fn w_cond_timedwait_rel(c: *mut c_void, m: *mut c_void, rel: *const i64) -> i32 {
    let mut abs = [0i64; 2];
    unsafe { lin::clock_gettime(0, abs.as_mut_ptr()) };
    if !rel.is_null() {
        let s = unsafe { *rel };
        let ns = unsafe { *rel.add(1) };
        abs[0] += s;
        abs[1] += ns;
        if abs[1] >= 1_000_000_000 { abs[0] += 1; abs[1] -= 1_000_000_000; }
    }
    unsafe {
        crate::libsystem::fix_cond(c);
        crate::libsystem::fix_mutex(m);
    }
    abi::linux_to_mac_errno(unsafe { lin::pthread_cond_timedwait(c, m, abs.as_ptr() as *const c_void) })
}

extern "C" fn w_clock_gettime(id: i32, ts: *mut i64) -> i32 {
    neg_i32(unsafe { lin::clock_gettime(abi::mac_clock_to_linux(id), ts) })
}
extern "C" fn w_nanosleep(req: *const i64, rem: *mut i64) -> i32 { neg_i32(unsafe { lin::nanosleep(req, rem) }) }
pub(crate) extern "C" fn w_gettimeofday(tv: *mut i64, tz: *mut c_void) -> i32 { neg_i32(unsafe { lin::gettimeofday(tv, tz) }) }
const DARWIN_RLIM_INFINITY: u64 = 0x7fff_ffff_ffff_ffff;
extern "C" fn w_getrlimit(res: i32, lim: *mut u64) -> i32 {
    let r = neg_i32(unsafe { lin::getrlimit(abi::mac_rlimit_to_linux(res), lim) });
    if r == 0 && !lim.is_null() {
        unsafe {
            if *lim == u64::MAX { *lim = DARWIN_RLIM_INFINITY; }
            if *lim.add(1) == u64::MAX { *lim.add(1) = DARWIN_RLIM_INFINITY; }
        }
    }
    r
}
extern "C" fn w_setrlimit(res: i32, lim: *const u64) -> i32 {
    if lim.is_null() {
        return neg_i32(unsafe { lin::setrlimit(abi::mac_rlimit_to_linux(res), lim) });
    }
    let mut fixed = unsafe { [*lim, *lim.add(1)] };
    for v in &mut fixed {
        if *v == DARWIN_RLIM_INFINITY { *v = u64::MAX; }
    }
    neg_i32(unsafe { lin::setrlimit(abi::mac_rlimit_to_linux(res), fixed.as_ptr()) })
}
extern "C" fn w_setlocale(cat: i32, loc: *const c_char) -> *mut c_char {
    let lc = abi::mac_lc_to_linux(cat);
    let p = unsafe { lin::setlocale(lc, loc) };
    if !p.is_null() || loc.is_null() {
        return p;
    }
    let s = unsafe { CStr::from_ptr(loc).to_string_lossy() };
    if s.contains("UTF-8") || s.contains("utf8") || s.contains("UTF8") {
        let fb = unsafe { lin::setlocale(lc, b"C.UTF-8\0".as_ptr() as *const c_char) };
        if !fb.is_null() {
            return fb;
        }
    }
    p
}
extern "C" fn w_newlocale(mask: i32, name: *const c_char, base: *mut c_void) -> *mut c_void {
    let lm = abi::mac_lc_mask_to_linux(mask);
    // On Darwin <xlocale.h>, name == NULL means the "C" locale (glibc rejects NULL with EINVAL!).
    let eff_name = if name.is_null() { c"C".as_ptr() } else { name };
    let p = unsafe { lin::newlocale(lm, eff_name, base) };
    if !p.is_null() {
        return p;
    }
    if !name.is_null() {
        let s = unsafe { CStr::from_ptr(name).to_string_lossy() };
        if s.contains("UTF-8") || s.contains("utf8") || s.contains("UTF8") {
            let fb = unsafe { lin::newlocale(lm, b"C.UTF-8\0".as_ptr() as *const c_char, base) };
            if !fb.is_null() {
                return fb;
            }
        }
    }
    abi::capture_errno();
    p
}
extern "C" fn w_uselocale(l: *mut c_void) -> *mut c_void { unsafe { lin::uselocale(l) } }
extern "C" fn w_freelocale(l: *mut c_void) {
    if !l.is_null() {
        unsafe { lin::freelocale(l) };
    }
}
fn c_locale() -> *mut c_void {
    use std::sync::atomic::{AtomicUsize, Ordering};
    static LOC: AtomicUsize = AtomicUsize::new(0);
    let p = LOC.load(Ordering::Acquire);
    if p != 0 {
        return p as *mut c_void;
    }
    let created = unsafe { lin::newlocale(0x1fbf /* LC_ALL_MASK */, b"C\0".as_ptr() as *const c_char, std::ptr::null_mut()) };
    if !created.is_null() {
        let _ = LOC.compare_exchange(0, created as usize, Ordering::AcqRel, Ordering::Acquire);
    }
    LOC.load(Ordering::Acquire) as *mut c_void
}
fn eff_locale(l: *mut c_void) -> *mut c_void {
    if l.is_null() { c_locale() } else { l }
}
extern "C" fn w_strtof_l(s: *const c_char, end: *mut *mut c_char, loc: *mut c_void) -> f32 {
    unsafe extern "C" { fn strtof_l(s: *const c_char, end: *mut *mut c_char, loc: *mut c_void) -> f32; }
    abi::clear_linux_errno();
    let r = unsafe { strtof_l(s, end, eff_locale(loc)) };
    if abi::linux_errno() != 0 { abi::capture_errno(); }
    r
}
extern "C" fn w_strtod_l(s: *const c_char, end: *mut *mut c_char, loc: *mut c_void) -> f64 {
    unsafe extern "C" { fn strtod_l(s: *const c_char, end: *mut *mut c_char, loc: *mut c_void) -> f64; }
    abi::clear_linux_errno();
    let r = unsafe { strtod_l(s, end, eff_locale(loc)) };
    if abi::linux_errno() != 0 { abi::capture_errno(); }
    r
}
extern "C" fn w_strtol_l(s: *const c_char, end: *mut *mut c_char, base: i32, loc: *mut c_void) -> i64 {
    unsafe extern "C" { fn strtol_l(s: *const c_char, end: *mut *mut c_char, base: i32, loc: *mut c_void) -> i64; }
    abi::clear_linux_errno();
    let r = unsafe { strtol_l(s, end, base, eff_locale(loc)) };
    if abi::linux_errno() != 0 { abi::capture_errno(); }
    r
}
extern "C" fn w_strtoul_l(s: *const c_char, end: *mut *mut c_char, base: i32, loc: *mut c_void) -> u64 {
    unsafe extern "C" { fn strtoul_l(s: *const c_char, end: *mut *mut c_char, base: i32, loc: *mut c_void) -> u64; }
    abi::clear_linux_errno();
    let r = unsafe { strtoul_l(s, end, base, eff_locale(loc)) };
    if abi::linux_errno() != 0 { abi::capture_errno(); }
    r
}
extern "C" fn w_strtoll_l(s: *const c_char, end: *mut *mut c_char, base: i32, loc: *mut c_void) -> i64 {
    unsafe extern "C" { fn strtoll_l(s: *const c_char, end: *mut *mut c_char, base: i32, loc: *mut c_void) -> i64; }
    abi::clear_linux_errno();
    let r = unsafe { strtoll_l(s, end, base, eff_locale(loc)) };
    if abi::linux_errno() != 0 { abi::capture_errno(); }
    r
}
extern "C" fn w_strtoull_l(s: *const c_char, end: *mut *mut c_char, base: i32, loc: *mut c_void) -> u64 {
    unsafe extern "C" { fn strtoull_l(s: *const c_char, end: *mut *mut c_char, base: i32, loc: *mut c_void) -> u64; }
    abi::clear_linux_errno();
    let r = unsafe { strtoull_l(s, end, base, eff_locale(loc)) };
    if abi::linux_errno() != 0 { abi::capture_errno(); }
    r
}
extern "C" fn w_pthread_attr_setdetachstate(attr: *mut c_void, state: i32) -> i32 {
    unsafe extern "C" { fn pthread_attr_setdetachstate(attr: *mut c_void, state: i32) -> i32; }
    // Darwin: PTHREAD_CREATE_JOINABLE=1, PTHREAD_CREATE_DETACHED=2; Linux: 0, 1.
    let lstate = match state {
        2 => 1,
        1 => 0,
        x => x,
    };
    abi::linux_to_mac_errno(unsafe { pthread_attr_setdetachstate(attr, lstate) })
}
extern "C" fn w_fnmatch(pat: *const c_char, s: *const c_char, flags: i32) -> i32 {
    unsafe { lin::fnmatch(pat, s, abi::mac_fnmatch_to_linux(flags)) }
}
extern "C" fn w_pathconf(p: *const c_char, name: i32) -> i64 {
    let lin_name = if (1..=9).contains(&name) { name - 1 } else { name };
    let r = unsafe { lin::pathconf(p, lin_name) };
    if r < 0 { abi::capture_errno(); }
    r
}
extern "C" fn w_sysconf(name: i32) -> i64 {
    let ncpu = std::thread::available_parallelism().map(|n| n.get() as i64).unwrap_or(1);
    match name {
        1 => 262_144,
        3 => 100,
        5 => 10240,
        8 => 200809,
        26 => 8,
        29 => 4096,
        57 | 58 => ncpu,
        _ => {
            let r = unsafe { lin::sysconf(name) };
            if r < 0 { ncpu } else { r }
        }
    }
}
extern "C" fn w_confstr(name: i32, buf: *mut c_char, len: usize) -> usize {
    let dir_str: Option<String> = match name {
        1 => Some("/usr/bin:/bin:/usr/sbin:/sbin".to_string()),
        0x10000 | 0x10001 => {
            // _CS_DARWIN_USER_DIR (0x10000), _CS_DARWIN_USER_TEMP_DIR (0x10001)
            extern "C" { fn getuid() -> u32; }
            let base = std::env::var("XDG_RUNTIME_DIR")
                .unwrap_or_else(|_| format!("/tmp/obuntu-mac-{}", unsafe { getuid() }));
            let sub = if name == 0x10000 { "darwin-user" } else { "darwin-temp" };
            let p = format!("{base}/obuntu-mac/{sub}/");
            let _ = std::fs::create_dir_all(&p);
            Some(p)
        }
        0x10002 => {
            // _CS_DARWIN_USER_CACHE_DIR (0x10002)
            let home = std::env::var("HOME").unwrap_or_else(|_| "/tmp".to_string());
            let p = format!("{home}/.cache/obuntu-mac/darwin-cache/");
            let _ = std::fs::create_dir_all(&p);
            Some(p)
        }
        _ => None,
    };
    if let Some(s) = dir_str {
        let mut bytes = s.into_bytes();
        bytes.push(0);
        if !buf.is_null() && len > 0 {
            let n = bytes.len().min(len);
            unsafe {
                std::ptr::copy_nonoverlapping(bytes.as_ptr(), buf as *mut u8, n);
                if n == len {
                    *(buf.add(len - 1)) = 0;
                }
            }
        }
        return bytes.len();
    }
    let r = unsafe { lin::confstr(name, buf, len) };
    if r == 0 { abi::capture_errno(); }
    r
}

extern "C" fn w_getaddrinfo(node: *const c_char, serv: *const c_char, hints: *const u8, res: *mut *mut u8) -> i32 {
    if res.is_null() { return 3; }
    unsafe { *res = std::ptr::null_mut() };
    let mut lh = [0u8; 48];
    if !hints.is_null() {
        let flags = unsafe { (hints as *const i32).read_unaligned() };
        let family = unsafe { (hints.add(4) as *const i32).read_unaligned() };
        let socktype = unsafe { (hints.add(8) as *const i32).read_unaligned() };
        let proto = unsafe { (hints.add(12) as *const i32).read_unaligned() };
        lh[0..4].copy_from_slice(&abi::mac_ai_flags_to_linux(flags).to_le_bytes());
        lh[4..8].copy_from_slice(&abi::mac_af_to_linux(family).to_le_bytes());
        lh[8..12].copy_from_slice(&abi::mac_sock_type_to_linux(socktype).to_le_bytes());
        lh[12..16].copy_from_slice(&proto.to_le_bytes());
    }
    let mut out: *mut u8 = std::ptr::null_mut();
    let rc = unsafe { lin::getaddrinfo(node, serv, if hints.is_null() { std::ptr::null() } else { lh.as_ptr() }, &mut out) };
    if rc != 0 { return abi::linux_eai_to_mac(rc); }
    let mut head: *mut u8 = std::ptr::null_mut();
    let mut tail: *mut u8 = std::ptr::null_mut();
    let mut cur = out;
    while !cur.is_null() {
        let flags = unsafe { (cur as *const i32).read_unaligned() };
        let family = unsafe { (cur.add(4) as *const i32).read_unaligned() };
        let socktype = unsafe { (cur.add(8) as *const i32).read_unaligned() };
        let proto = unsafe { (cur.add(12) as *const i32).read_unaligned() };
        let alen = unsafe { (cur.add(16) as *const u32).read_unaligned() };
        let addr = unsafe { (cur.add(24) as *const u64).read_unaligned() } as *const u8;
        let canon = unsafe { (cur.add(32) as *const u64).read_unaligned() } as *const c_char;
        let next = unsafe { (cur.add(40) as *const u64).read_unaligned() } as *mut u8;
        let node = unsafe { lin::malloc(48) };
        if node.is_null() { break; }
        unsafe { std::ptr::write_bytes(node, 0, 48) };
        let mac_addr = if addr.is_null() {
            std::ptr::null_mut()
        } else {
            let src = unsafe { std::slice::from_raw_parts(addr, alen as usize) };
            let mac = abi::linux_sa_to_mac(src);
            let p = unsafe { lin::malloc(mac.len()) };
            if !p.is_null() { unsafe { std::ptr::copy_nonoverlapping(mac.as_ptr(), p, mac.len()) }; }
            p
        };
        let mac_canon = if canon.is_null() {
            0u64
        } else {
            let s = unsafe { CStr::from_ptr(canon) }.to_bytes_with_nul();
            let p = unsafe { lin::malloc(s.len()) };
            if !p.is_null() { unsafe { std::ptr::copy_nonoverlapping(s.as_ptr(), p, s.len()) }; }
            p as u64
        };
        unsafe {
            (node as *mut i32).write(flags);
            (node.add(4) as *mut i32).write(abi::linux_af_to_mac(family));
            (node.add(8) as *mut i32).write(socktype & 0xff);
            (node.add(12) as *mut i32).write(proto);
            (node.add(16) as *mut u32).write(if mac_addr.is_null() { 0 } else { *mac_addr as u32 });
            (node.add(24) as *mut u64).write(mac_canon);
            (node.add(32) as *mut u64).write(mac_addr as u64);
        }
        if head.is_null() { head = node; } else { unsafe { (tail.add(40) as *mut u64).write(node as u64) }; }
        tail = node;
        cur = next;
    }
    unsafe { lin::freeaddrinfo(out) };
    unsafe { *res = head };
    0
}
extern "C" fn w_freeaddrinfo(mut ai: *mut u8) {
    while !ai.is_null() {
        let next = unsafe { (ai.add(40) as *const u64).read() } as *mut u8;
        let canon = unsafe { (ai.add(24) as *const u64).read() } as *mut u8;
        let addr = unsafe { (ai.add(32) as *const u64).read() } as *mut u8;
        unsafe { lin::free(canon); lin::free(addr); lin::free(ai); }
        ai = next;
    }
}
extern "C" fn w_getnameinfo(a: *const u8, al: u32, h: *mut c_char, hl: u32, s: *mut c_char, sl: u32, f: i32) -> i32 {
    let lin = sa_in(a, al);
    let rc = unsafe { lin::getnameinfo(lin.as_ptr(), lin.len() as u32, h, hl, s, sl, abi::mac_ni_flags_to_linux(f)) };
    abi::linux_eai_to_mac(rc)
}
extern "C" fn w_gai_strerror(err: i32) -> *const c_char {
    let s: &'static [u8] = match err {
        0 => b"success\0",
        2 => b"temporary failure\0",
        3 => b"invalid flags\0",
        8 => b"name not known\0",
        11 => b"system error\0",
        _ => b"address error\0",
    };
    s.as_ptr() as *const c_char
}
extern "C" fn w_getifaddrs(out: *mut *mut u8) -> i32 {
    if out.is_null() { return abi::MAC_EFAULT; }
    let mut lin: *mut u8 = std::ptr::null_mut();
    let rc = unsafe { lin::getifaddrs(&mut lin) };
    if rc < 0 { abi::capture_errno(); return -1; }
    let mut head: *mut u8 = std::ptr::null_mut();
    let mut tail: *mut u8 = std::ptr::null_mut();
    let mut cur = lin;
    while !cur.is_null() {
        let next = unsafe { (cur as *const u64).read() } as *mut u8;
        let name = unsafe { (cur.add(8) as *const u64).read() } as *const c_char;
        let flags = unsafe { (cur.add(16) as *const u32).read() };
        let addr = unsafe { (cur.add(24) as *const u64).read() } as *const u8;
        if addr.is_null() {
            cur = next;
            continue;
        }
        let mask = unsafe { (cur.add(32) as *const u64).read() } as *const u8;
        let dst = unsafe { (cur.add(40) as *const u64).read() } as *const u8;
        let node = unsafe { lin::malloc(56) };
        if node.is_null() { break; }
        unsafe { std::ptr::write_bytes(node, 0, 56) };
        let copy_sa = |p: *const u8| -> u64 {
            if p.is_null() { return 0; }
            let raw = unsafe { std::slice::from_raw_parts(p, 16) };
            // family is a u16 at 0; length is unknown, copy 28 to be safe for inet6 when family says so
            let fam = u16::from_le_bytes([raw[0], raw[1]]);
            let n = if fam == 10 { 28 } else if fam == 1 { 110 } else { 16 };
            let src = unsafe { std::slice::from_raw_parts(p, n) };
            let mac = abi::linux_sa_to_mac(src);
            let d = unsafe { lin::malloc(mac.len()) };
            if d.is_null() { return 0; }
            unsafe { std::ptr::copy_nonoverlapping(mac.as_ptr(), d, mac.len()) };
            d as u64
        };
        let ncopy = if name.is_null() { 0 } else {
            let s = unsafe { CStr::from_ptr(name) }.to_bytes_with_nul();
            let d = unsafe { lin::malloc(s.len()) };
            if !d.is_null() { unsafe { std::ptr::copy_nonoverlapping(s.as_ptr(), d, s.len()) }; }
            d as u64
        };
        unsafe {
            (node.add(8) as *mut u64).write(ncopy);
            (node.add(16) as *mut u32).write(abi::mac_iff_to_from_linux(flags));
            (node.add(24) as *mut u64).write(copy_sa(addr));
            (node.add(32) as *mut u64).write(copy_sa(mask));
            (node.add(40) as *mut u64).write(copy_sa(dst));
        }
        if head.is_null() { head = node; } else { unsafe { (tail as *mut u64).write(node as u64) }; }
        tail = node;
        cur = next;
    }
    unsafe { lin::freeifaddrs(lin) };
    unsafe { *out = head };
    0
}
extern "C" fn w_freeifaddrs(mut p: *mut u8) {
    while !p.is_null() {
        let next = unsafe { (p as *const u64).read() } as *mut u8;
        for off in [8usize, 24, 32, 40] {
            let q = unsafe { (p.add(off) as *const u64).read() } as *mut u8;
            unsafe { lin::free(q) };
        }
        unsafe { lin::free(p) };
        p = next;
    }
}
extern "C" fn w_if_indextoname(i: u32, b: *mut c_char) -> *mut c_char {
    let r = unsafe { lin::if_indextoname(i, b) };
    if r.is_null() { abi::capture_errno(); }
    r
}
extern "C" fn w_if_nametoindex(n: *const c_char) -> u32 {
    let r = unsafe { lin::if_nametoindex(n) };
    if r == 0 { abi::capture_errno(); }
    r
}
extern "C" fn w_inet_ntop(af: i32, src: *const c_void, dst: *mut c_char, size: u32) -> *const c_char {
    unsafe { lin::inet_ntop(abi::mac_af_to_linux(af), src, dst, size) }
}
extern "C" fn w_gethostbyaddr(addr: *const c_void, len: u32, typ: i32) -> *mut c_void {
    unsafe { lin::gethostbyaddr(addr, len, abi::mac_af_to_linux(typ)) }
}
extern "C" fn w_sethostname(name: *const c_char, len: i32) -> i32 {
    neg_i32(unsafe { lin::sethostname(name, len.max(0) as usize) })
}
extern "C" fn w_copysign(x: f64, y: f64) -> f64 {
    x.copysign(y)
}
extern "C" fn w_inet_pton(af: i32, src: *const c_char, dst: *mut c_void) -> i32 {
    unsafe { lin::inet_pton(abi::mac_af_to_linux(af), src, dst) }
}

extern "C" fn w_tcgetattr(fd: i32, t: *mut u8) -> i32 {
    let mut lin_t = [0u8; 64];
    let r = unsafe { lin::tcgetattr(fd, lin_t.as_mut_ptr()) };
    if r < 0 { abi::capture_errno(); return -1; }
    let speed = u32::from_le_bytes(lin_t[8..12].try_into().unwrap());
    let baud = abi::linux_baud_to_number(speed);
    let mut mac = [0u8; 72];
    abi::linux_termios_to_mac(&lin_t, &mut mac, baud, baud);
    unsafe { std::ptr::copy_nonoverlapping(mac.as_ptr(), t, 72) };
    0
}
extern "C" fn w_tcsetattr(fd: i32, act: i32, t: *const u8) -> i32 {
    if t.is_null() { abi::set_mac_errno(abi::MAC_EFAULT); return -1; }
    let mac = unsafe { std::slice::from_raw_parts(t, 72) };
    let mut lin_t = [0u8; 64];
    // seed with current so unspecified c_cc stay valid
    unsafe { lin::tcgetattr(fd, lin_t.as_mut_ptr()) };
    abi::mac_termios_to_linux(mac, &mut lin_t);
    let speed = u64::from_le_bytes(mac[64..72].try_into().unwrap());
    if speed != 0 {
        unsafe { lin::cfsetspeed(lin_t.as_mut_ptr(), abi::number_to_linux_baud(speed)) };
    }
    neg_i32(unsafe { lin::tcsetattr(fd, act, lin_t.as_ptr()) })
}
extern "C" fn w_tcflush(fd: i32, q: i32) -> i32 { neg_i32(unsafe { lin::tcflush(fd, abi::mac_tcflush_to_linux(q)) }) }
extern "C" fn w_tcdrain(fd: i32) -> i32 { neg_i32(unsafe { lin::tcdrain(fd) }) }
extern "C" fn w_cfgetispeed(t: *const u8) -> u64 {
    if t.is_null() { return 0; }
    unsafe { (t.add(56) as *const u64).read_unaligned() }
}
extern "C" fn w_cfgetospeed(t: *const u8) -> u64 {
    if t.is_null() { return 0; }
    w_cfgetispeed(unsafe { t.add(8) })
}
extern "C" fn w_cfsetispeed(t: *mut u8, speed: u64) -> i32 {
    if !t.is_null() { unsafe { (t.add(56) as *mut u64).write_unaligned(speed) }; }
    0
}
extern "C" fn w_cfsetospeed(t: *mut u8, speed: u64) -> i32 {
    if !t.is_null() { unsafe { (t.add(64) as *mut u64).write_unaligned(speed) }; }
    0
}

extern "C" fn w_poll(fds: *mut u8, n: u64, timeout: i32) -> i32 { neg_i32(unsafe { lin::poll(fds, n, timeout) }) }
extern "C" fn w_select(n: i32, r: *mut c_void, w: *mut c_void, e: *mut c_void, t: *mut c_void) -> i32 {
    neg_i32(unsafe { lin::select(n, r, w, e, t) })
}

fn sem_cmd(mac: i32) -> i32 {
    match mac {
        0 => 0, 1 => 1, 2 => 2,
        3 => 14, 4 => 11, 5 => 12, 6 => 13, 7 => 15, 8 => 16, 9 => 17,
        x => x,
    }
}
extern "C" fn w_semget(key: i32, n: i32, fl: i32) -> i32 { neg_i32(unsafe { lin::semget(key, n, fl) }) }
extern "C" fn w_semop(id: i32, ops: *mut c_void, n: usize) -> i32 { neg_i32(unsafe { lin::semop(id, ops, n) }) }
extern "C" fn w_semctl(id: i32, num: i32, cmd: i32, arg: usize) -> i32 {
    neg_i32(unsafe { lin::semctl(id, num, sem_cmd(cmd), arg) })
}

/// macOS xattr names have no namespace; Linux needs one. Plain names live in "user.",
/// so Mac apps' own attributes (e.g. "org.chromium.crashpad...") work on Linux files.
fn xattr_name(n: *const c_char) -> std::ffi::CString {
    let raw = unsafe { std::ffi::CStr::from_ptr(n) }.to_bytes();
    let has_ns = [&b"user."[..], b"trusted.", b"security.", b"system."].iter().any(|p| raw.starts_with(p));
    let mut v = if has_ns { Vec::new() } else { b"user.".to_vec() };
    v.extend_from_slice(raw);
    std::ffi::CString::new(v).unwrap_or_default()
}
fn xattr_err() {
    let e = abi::linux_errno();
    abi::set_mac_errno(if e == 61 { abi::MAC_ENOATTR } else { abi::linux_to_mac_errno(e) });
}
extern "C" fn w_getxattr(p: *const c_char, n: *const c_char, v: *mut u8, s: usize, _pos: u32, opt: i32) -> isize {
    let n = xattr_name(n);
    let r = if opt & 1 != 0 { unsafe { lin::lgetxattr(p, n.as_ptr(), v, s) } } else { unsafe { lin::getxattr(p, n.as_ptr(), v, s) } };
    if r < 0 { xattr_err(); }
    r
}
extern "C" fn w_setxattr(p: *const c_char, n: *const c_char, v: *const u8, s: usize, _pos: u32, opt: i32) -> i32 {
    let n = xattr_name(n);
    // macOS XATTR_CREATE 0x2 / XATTR_REPLACE 0x4 -> Linux 1 / 2
    let fl = (if opt & 2 != 0 { 1 } else { 0 }) | (if opt & 4 != 0 { 2 } else { 0 });
    let r = if opt & 1 != 0 { unsafe { lin::lsetxattr(p, n.as_ptr(), v, s, fl) } } else { unsafe { lin::setxattr(p, n.as_ptr(), v, s, fl) } };
    if r < 0 { xattr_err(); return -1; }
    r
}
extern "C" fn w_removexattr(p: *const c_char, n: *const c_char, opt: i32) -> i32 {
    let n = xattr_name(n);
    let r = if opt & 1 != 0 { unsafe { lin::lremovexattr(p, n.as_ptr()) } } else { unsafe { lin::removexattr(p, n.as_ptr()) } };
    if r < 0 { xattr_err(); return -1; }
    r
}
extern "C" fn w_fgetxattr(fd: i32, n: *const c_char, v: *mut u8, s: usize, _pos: u32, _opt: i32) -> isize {
    let n = xattr_name(n);
    let r = unsafe { lin::fgetxattr(fd, n.as_ptr(), v, s) };
    if r < 0 { xattr_err(); }
    r
}
extern "C" fn w_fsetxattr(fd: i32, n: *const c_char, v: *const u8, s: usize, _pos: u32, opt: i32) -> i32 {
    let n = xattr_name(n);
    let fl = (if opt & 2 != 0 { 1 } else { 0 }) | (if opt & 4 != 0 { 2 } else { 0 });
    let r = unsafe { lin::fsetxattr(fd, n.as_ptr(), v, s, fl) };
    if r < 0 { xattr_err(); return -1; }
    r
}
extern "C" fn w_fremovexattr(fd: i32, n: *const c_char, _opt: i32) -> i32 {
    let n = xattr_name(n);
    let r = unsafe { lin::fremovexattr(fd, n.as_ptr()) };
    if r < 0 { xattr_err(); return -1; }
    r
}
fn listxattr_translate(raw: &[u8], out: *mut u8, s: usize) -> isize {
    let mut tr = Vec::with_capacity(raw.len());
    for entry in raw.split(|&b| b == 0) {
        if entry.is_empty() { continue; }
        let stripped = entry.strip_prefix(b"user.").unwrap_or(entry);
        tr.extend_from_slice(stripped);
        tr.push(0);
    }
    if s == 0 || out.is_null() {
        return tr.len() as isize;
    }
    if tr.len() > s {
        abi::set_mac_errno(34); // ERANGE
        return -1;
    }
    if !tr.is_empty() {
        unsafe { std::ptr::copy_nonoverlapping(tr.as_ptr(), out, tr.len()); }
    }
    tr.len() as isize
}
extern "C" fn w_listxattr(p: *const c_char, buf: *mut u8, s: usize, opt: i32) -> isize {
    let need = if opt & 1 != 0 {
        unsafe { lin::llistxattr(p, std::ptr::null_mut(), 0) }
    } else {
        unsafe { lin::listxattr(p, std::ptr::null_mut(), 0) }
    };
    if need < 0 { xattr_err(); return -1; }
    if need == 0 { return 0; }
    let mut raw = vec![0u8; need as usize];
    let got = if opt & 1 != 0 {
        unsafe { lin::llistxattr(p, raw.as_mut_ptr(), raw.len()) }
    } else {
        unsafe { lin::listxattr(p, raw.as_mut_ptr(), raw.len()) }
    };
    if got < 0 { xattr_err(); return -1; }
    listxattr_translate(&raw[..got as usize], buf, s)
}
extern "C" fn w_flistxattr(fd: i32, buf: *mut u8, s: usize, _opt: i32) -> isize {
    let need = unsafe { lin::flistxattr(fd, std::ptr::null_mut(), 0) };
    if need < 0 { xattr_err(); return -1; }
    if need == 0 { return 0; }
    let mut raw = vec![0u8; need as usize];
    let got = unsafe { lin::flistxattr(fd, raw.as_mut_ptr(), raw.len()) };
    if got < 0 { xattr_err(); return -1; }
    listxattr_translate(&raw[..got as usize], buf, s)
}
extern "C" {
    fn strerror(e: i32) -> *const c_char;
    fn __xpg_strerror_r(e: i32, buf: *mut c_char, n: usize) -> i32;
}
/// macOS errno numbers differ from Linux: translate before asking glibc for the text.
extern "C" fn w_strerror(e: i32) -> *const c_char { unsafe { strerror(abi::mac_to_linux_errno(e)) } }
/// macOS strerror_r is the XSI one (returns int), not glibc's GNU variant.
extern "C" fn w_strerror_r(e: i32, buf: *mut c_char, n: usize) -> i32 {
    let r = unsafe { __xpg_strerror_r(abi::mac_to_linux_errno(e), buf, n) };
    if r == 0 { 0 } else { abi::linux_to_mac_errno(r) }
}
extern "C" fn w_utimes(p: *const c_char, t: *const c_void) -> i32 { neg_i32(unsafe { lin::utimes(p, t) }) }
extern "C" fn w_futimes(fd: i32, t: *const c_void) -> i32 { neg_i32(unsafe { lin::futimes(fd, t) }) }
extern "C" fn w_realpath(p: *const c_char, r: *mut c_char) -> *mut c_char {
    let x = any_case(p, |x: &*mut c_char| x.is_null(), |p| unsafe { lin::realpath(p, r) });
    if x.is_null() { abi::capture_errno(); }
    x
}
extern "C" fn w_mkstemp(t: *mut c_char) -> i32 { neg_i32(unsafe { lin::mkstemp(t) }) }
extern "C" fn w_mkdtemp(t: *mut c_char) -> *mut c_char {
    let r = unsafe { lin::mkdtemp(t) };
    if r.is_null() { abi::capture_errno(); }
    r
}
extern "C" fn w_popen(c: *const c_char, m: *const c_char) -> *mut c_void {
    let r = unsafe { lin::popen(c, m) };
    if r.is_null() { abi::capture_errno(); }
    r
}
extern "C" fn w_pclose(f: *mut c_void) -> i32 { neg_i32(unsafe { lin::pclose(f) }) }
extern "C" fn w_gethostname(b: *mut c_char, n: usize) -> i32 { neg_i32(unsafe { lin::gethostname(b, n) }) }
/// macOS struct utsname has five 256-byte fields (Linux: six 65-byte fields). Mac apps
/// read sysname/release to learn the macOS version, so answer like macOS.
extern "C" fn w_uname(b: *mut c_void) -> i32 {
    if b.is_null() { abi::set_mac_errno(abi::MAC_EFAULT); return -1; }
    let mut l = [0u8; 390];
    if unsafe { lin::uname(l.as_mut_ptr() as *mut c_void) } != 0 {
        abi::set_mac_errno(abi::linux_to_mac_errno(abi::linux_errno()));
        return -1;
    }
    let field = |i: usize| -> &[u8] { let f = &l[i * 65..(i + 1) * 65]; &f[..f.iter().position(|&c| c == 0).unwrap_or(65)] };
    let v = super::macos_version::DARWIN_VERSION.as_bytes();
    let vals: [&[u8]; 5] = [b"Darwin", field(1), super::macos_version::DARWIN_RELEASE.as_bytes(), v, field(4)];
    let out = b as *mut u8;
    unsafe {
        std::ptr::write_bytes(out, 0, 5 * 256);
        for (i, val) in vals.iter().enumerate() {
            let n = val.len().min(255);
            std::ptr::copy_nonoverlapping(val.as_ptr(), out.add(i * 256), n);
        }
    }
    0
}

// ---- posix_spawn with Darwin's pointer-sized file-action objects ----

const SPAWN_MAGIC: u64 = 0x4F53_5041_574E_0001;
struct SpawnOps {
    magic: u64,
    ops: Vec<SpawnOp>,
}
enum SpawnOp {
    Open(i32, CString, i32, u32),
    Close(i32),
    Dup2(i32, i32),
    Chdir(CString),
    Inherit(i32),
}
struct SpawnAttr {
    magic: u64,
    flags: i32,
    pgroup: i32,
    /// Darwin `sigset_t` is a 32-bit mask (signals 1–31).
    sigmask: u32,
    sigdefault: u32,
    has_mask: bool,
    has_default: bool,
}
extern "C" fn fa_init(p: *mut *mut SpawnOps) -> i32 {
    if p.is_null() { return abi::MAC_EINVAL; }
    let b = Box::new(SpawnOps { magic: SPAWN_MAGIC, ops: Vec::new() });
    unsafe { *p = Box::into_raw(b) };
    0
}
fn fa<'a>(p: *mut *mut SpawnOps) -> Option<&'a mut SpawnOps> {
    if p.is_null() || unsafe { *p }.is_null() { return None; }
    let r = unsafe { &mut **p };
    if r.magic != SPAWN_MAGIC { None } else { Some(r) }
}
extern "C" fn fa_destroy(p: *mut *mut SpawnOps) -> i32 {
    if p.is_null() || unsafe { *p }.is_null() { return 0; }
    unsafe { drop(Box::from_raw(*p)) };
    unsafe { *p = std::ptr::null_mut() };
    0
}
extern "C" fn fa_addopen(p: *mut *mut SpawnOps, fd: i32, path: *const c_char, flags: i32, mode: u32) -> i32 {
    let Some(a) = fa(p) else { return abi::MAC_EINVAL };
    let path = unsafe { CStr::from_ptr(path) }.to_owned();
    a.ops.push(SpawnOp::Open(fd, path, flags, mode));
    0
}
extern "C" fn fa_addclose(p: *mut *mut SpawnOps, fd: i32) -> i32 {
    let Some(a) = fa(p) else { return abi::MAC_EINVAL };
    a.ops.push(SpawnOp::Close(fd));
    0
}
extern "C" fn fa_adddup2(p: *mut *mut SpawnOps, o: i32, n: i32) -> i32 {
    let Some(a) = fa(p) else { return abi::MAC_EINVAL };
    a.ops.push(SpawnOp::Dup2(o, n));
    0
}
extern "C" fn fa_addchdir(p: *mut *mut SpawnOps, path: *const c_char) -> i32 {
    let Some(a) = fa(p) else { return abi::MAC_EINVAL };
    a.ops.push(SpawnOp::Chdir(unsafe { CStr::from_ptr(path) }.to_owned()));
    0
}
extern "C" fn fa_addinherit(p: *mut *mut SpawnOps, fd: i32) -> i32 {
    let Some(a) = fa(p) else { return abi::MAC_EINVAL };
    a.ops.push(SpawnOp::Inherit(fd));
    0
}
extern "C" fn at_init(p: *mut *mut SpawnAttr) -> i32 {
    if p.is_null() { return abi::MAC_EINVAL; }
    unsafe { *p = Box::into_raw(Box::new(SpawnAttr { magic: SPAWN_MAGIC, flags: 0, pgroup: 0, sigmask: 0, sigdefault: 0, has_mask: false, has_default: false })) };
    0
}
extern "C" fn at_destroy(p: *mut *mut SpawnAttr) -> i32 {
    if p.is_null() || unsafe { *p }.is_null() { return 0; }
    unsafe { drop(Box::from_raw(*p)); *p = std::ptr::null_mut(); }
    0
}
extern "C" fn at_setflags(p: *mut *mut SpawnAttr, flags: i16) -> i32 {
    if p.is_null() || unsafe { *p }.is_null() { return abi::MAC_EINVAL; }
    unsafe { (**p).flags = flags as u16 as i32 };
    0
}
extern "C" fn at_setpgroup(p: *mut *mut SpawnAttr, pg: i32) -> i32 {
    if p.is_null() || unsafe { *p }.is_null() { return abi::MAC_EINVAL; }
    unsafe { (**p).pgroup = pg };
    0
}
extern "C" fn at_set_csm(_p: *mut *mut SpawnAttr, _flags: u32) -> i32 { 0 }
extern "C" fn at_setsigmask(p: *mut *mut SpawnAttr, set: *const u32) -> i32 {
    if p.is_null() || unsafe { *p }.is_null() || set.is_null() { return abi::MAC_EINVAL; }
    unsafe {
        (**p).sigmask = *set;
        (**p).has_mask = true;
    }
    0
}
extern "C" fn at_setsigdefault(p: *mut *mut SpawnAttr, set: *const u32) -> i32 {
    if p.is_null() || unsafe { *p }.is_null() || set.is_null() { return abi::MAC_EINVAL; }
    unsafe {
        (**p).sigdefault = *set;
        (**p).has_default = true;
    }
    0
}

fn darwin_sigset(bits: u32) -> [u8; 128] {
    let mut set = [0u8; 128];
    unsafe { lin::sigemptyset(set.as_mut_ptr()) };
    for sig in 1..32 {
        if bits & (1 << (sig - 1)) != 0 {
            unsafe { lin::sigaddset(set.as_mut_ptr(), sig) };
        }
    }
    set
}

fn apply_spawn_signals(attr: *const SpawnAttr) {
    if attr.is_null() || unsafe { (*attr).magic } != SPAWN_MAGIC {
        return;
    }
    let flags = unsafe { (*attr).flags };
    if unsafe { (*attr).has_mask } && flags & 0x8 != 0 {
        let set = darwin_sigset(unsafe { (*attr).sigmask });
        unsafe { lin::sigprocmask(2, set.as_ptr(), std::ptr::null_mut()) }; // SIG_SETMASK
    }
    if unsafe { (*attr).has_default } && flags & 0x4 != 0 {
        let bits = unsafe { (*attr).sigdefault };
        for sig in 1..32 {
            if bits & (1 << (sig - 1)) != 0 {
                let mut act = [0u8; 152];
                unsafe { lin::sigaction(sig, act.as_ptr(), std::ptr::null_mut()) };
            }
        }
    }
}

struct OwnedEnv {
    _keep: Vec<CString>,
    ptrs: Vec<*const c_char>,
}

fn build_env(envp: *const *const c_char, extra: &[(&str, &str)]) -> OwnedEnv {
    let mut pairs: Vec<(String, String)> = Vec::new();
    if envp.is_null() {
        pairs.extend(std::env::vars());
    } else {
        let mut i = 0;
        unsafe {
            while !(*envp.add(i)).is_null() {
                let s = CStr::from_ptr(*envp.add(i)).to_string_lossy();
                if let Some((k, v)) = s.split_once('=') {
                    pairs.push((k.to_string(), v.to_string()));
                }
                i += 1;
            }
        }
    }
    for (k, v) in extra {
        pairs.retain(|(ek, _)| ek != k);
        pairs.push(((*k).to_string(), (*v).to_string()));
    }
    let keep: Vec<CString> = pairs.into_iter().filter_map(|(k, v)| CString::new(format!("{k}={v}")).ok()).collect();
    let mut ptrs: Vec<*const c_char> = keep.iter().map(|c| c.as_ptr()).collect();
    ptrs.push(std::ptr::null());
    OwnedEnv { _keep: keep, ptrs }
}

fn mac_child_env(envp: *const *const c_char) -> (Option<i32>, OwnedEnv) {
    let fd = super::ipc::prepare_child_fd();
    let fd_s = fd.map(|n| n.to_string()).unwrap_or_default();
    let boot = super::ipc::child_bootstrap_env().unwrap_or_default();
    let mut extra: Vec<(&str, &str)> = Vec::new();
    if fd.is_some() {
        extra.push(("OBUNTU_MAC_BROKER_FD", fd_s.as_str()));
    }
    if !boot.is_empty() {
        extra.push(("OBUNTU_MAC_SPECIAL_BOOTSTRAP", boot.as_str()));
    }
    // The app's own broker dir: helpers whose environment the app built itself must
    // still reach the same per-app broker if they reconnect.
    let ipc_dir = std::env::var("OBUNTU_MAC_IPC_RUNTIME_DIR").unwrap_or_default();
    if !ipc_dir.is_empty() {
        extra.push(("OBUNTU_MAC_IPC_RUNTIME_DIR", ipc_dir.as_str()));
    }
    (fd, build_env(envp, &extra))
}

fn spawn_setexec(path: *const c_char, fa: *const SpawnOps, attr: *const SpawnAttr, argv: *const *const c_char, envp: *const *const c_char) -> i32 {
    if !fa.is_null() && unsafe { (*fa).magic } == SPAWN_MAGIC {
        for op in unsafe { &(*fa).ops } {
            let rc = match op {
                SpawnOp::Open(fd, p, flags, mode) => {
                    let n = unsafe { sys_openat(-100, p.as_ptr(), abi::mac_open_to_linux(*flags), *mode) };
                    if n < 0 {
                        abi::linux_errno()
                    } else if n == *fd {
                        0
                    } else {
                        let r = unsafe { lin::dup2(n, *fd) };
                        unsafe { lin::close(n) };
                        if r < 0 { abi::linux_errno() } else { 0 }
                    }
                }
                SpawnOp::Close(fd) => {
                    let r = unsafe { lin::close(*fd) };
                    if r < 0 { abi::linux_errno() } else { 0 }
                }
                SpawnOp::Dup2(a, b) => {
                    let r = unsafe { lin::dup2(*a, *b) };
                    if r < 0 { abi::linux_errno() } else { 0 }
                }
                SpawnOp::Chdir(p) => {
                    let r = unsafe { lin::chdir(p.as_ptr()) };
                    if r < 0 { abi::linux_errno() } else { 0 }
                }
                SpawnOp::Inherit(_) => 0,
            };
            if rc != 0 {
                return abi::linux_to_mac_errno(rc);
            }
        }
    }
    apply_spawn_signals(attr);
    let (p, own) = mac_exec_target(path, argv);
    let (fd, env) = if own.is_some() {
        let (fd, e) = mac_child_env(envp);
        (fd, Some(e))
    } else {
        (None, None)
    };
    let argv = match &own { Some(v) => v.ptrs.as_ptr(), None => argv };
    let envp = match &env { Some(e) => e.ptrs.as_ptr(), None => envp };
    unsafe { lin::execve(p, argv, envp) };
    if let Some(fd) = fd { unsafe { lin::close(fd) }; }
    abi::linux_to_mac_errno(abi::linux_errno())
}

extern "C" fn w_posix_spawn(pid: *mut i32, path: *const c_char, fap: *const *const SpawnOps, attrp: *const *const SpawnAttr, argv: *const *const c_char, envp: *const *const c_char) -> i32 {
    if path.is_null() { return abi::MAC_EINVAL; }
    let fa: *const SpawnOps = if fap.is_null() { std::ptr::null() } else { unsafe { *fap } };
    let attr: *const SpawnAttr = if attrp.is_null() { std::ptr::null() } else { unsafe { *attrp } };
    let ps = unsafe { CStr::from_ptr(path) }.to_string_lossy();
    if ps == "/usr/bin/open" || ps == "open" {
        let mut args = Vec::new();
        if !argv.is_null() {
            let mut i = 0;
            unsafe {
                while !(*argv.add(i)).is_null() {
                    args.push(CStr::from_ptr(*argv.add(i)).to_string_lossy().into_owned());
                    i += 1;
                }
            }
        }
        if !pid.is_null() { unsafe { *pid = 0 } };
        return crate::libsystem::mac_open_command(&args);
    }
    let flags = if !attr.is_null() && unsafe { (*attr).magic } == SPAWN_MAGIC { unsafe { (*attr).flags } } else { 0 };
    // POSIX_SPAWN_SETEXEC: file actions and signal changes happen here, then this process becomes the new image.
    if flags & 0x40 != 0 {
        return spawn_setexec(path, fa, attr, argv, envp);
    }
    let mut actions = [0u8; 256];
    let mut have_fa = false;
    unsafe { lin::posix_spawn_file_actions_init(actions.as_mut_ptr()) };
    if !fa.is_null() && unsafe { (*fa).magic } == SPAWN_MAGIC {
        have_fa = true;
        for op in unsafe { &(*fa).ops } {
            let trace_keep_err = std::env::var_os("OBUNTU_MAC_TRACE_SPAWN").is_some();
            match op {
                SpawnOp::Open(fd, path, flags, mode) => {
                    if trace_keep_err && *fd == 2 { continue; }
                    unsafe { lin::posix_spawn_file_actions_addopen(actions.as_mut_ptr(), *fd, path.as_ptr(), abi::mac_open_to_linux(*flags), *mode) };
                }
                SpawnOp::Close(fd) => {
                    if trace_keep_err && *fd == 2 { continue; }
                    unsafe { lin::posix_spawn_file_actions_addclose(actions.as_mut_ptr(), *fd) };
                }
                SpawnOp::Dup2(a, b) => {
                    if trace_keep_err && *b == 2 { continue; }
                    unsafe { lin::posix_spawn_file_actions_adddup2(actions.as_mut_ptr(), *a, *b) };
                }
                SpawnOp::Chdir(path) => { unsafe { lin::posix_spawn_file_actions_addchdir_np(actions.as_mut_ptr(), path.as_ptr()) }; }
                SpawnOp::Inherit(_) => {}
            }
        }
    }
    // A Mac program starting another Mac program: run it through obuntu-mac too,
    // and hand the child its own broker connection.
    let (path, argv_own) = mac_exec_target(path, argv);
    let (inherit_fd, env_own) = if argv_own.is_some() {
        let (fd, env) = mac_child_env(envp);
        (fd, Some(env))
    } else {
        (None, None)
    };
    let argv: *const *const c_char = match &argv_own { Some(v) => v.ptrs.as_ptr(), None => argv };
    let envp = match &env_own { Some(e) => e.ptrs.as_ptr(), None => envp };
    // POSIX_SPAWN_CLOEXEC_DEFAULT (0x4000): only inherited, opened or dup2'd fds survive
    let cloexec_default = flags & 0x4000 != 0;
    if cloexec_default {
        let mut keep: Vec<i32> = Vec::new();
        if std::env::var_os("OBUNTU_MAC_TRACE_SPAWN").is_some() { keep.push(2); }
        if let Some(fd) = inherit_fd { keep.push(fd); }
        if !fa.is_null() && unsafe { (*fa).magic } == SPAWN_MAGIC {
            for op in unsafe { &(*fa).ops } {
                match op {
                    SpawnOp::Inherit(fd) | SpawnOp::Dup2(_, fd) | SpawnOp::Open(fd, ..) => keep.push(*fd),
                    _ => {}
                }
            }
        }
        if let Ok(rd) = std::fs::read_dir("/proc/self/fd") {
            for e in rd.flatten() {
                if let Ok(fd) = e.file_name().to_string_lossy().parse::<i32>() {
                    if !keep.contains(&fd) {
                        have_fa = true;
                        unsafe { lin::posix_spawn_file_actions_addclose(actions.as_mut_ptr(), fd) };
                    }
                }
            }
        }
    }
    let mut at = [0u8; 336];
    let mut have_at = false;
    if !attr.is_null() && unsafe { (*attr).magic } == SPAWN_MAGIC {
        have_at = true;
        unsafe { lin::posix_spawnattr_init(at.as_mut_ptr()) };
        let f = flags & (0x1 | 0x2 | 0x4 | 0x8);
        unsafe { lin::posix_spawnattr_setflags(at.as_mut_ptr(), f as i16) };
        if flags & 0x2 != 0 {
            unsafe { lin::posix_spawnattr_setpgroup(at.as_mut_ptr(), (*attr).pgroup) };
        }
        if unsafe { (*attr).has_mask } && flags & 0x8 != 0 {
            let set = darwin_sigset(unsafe { (*attr).sigmask });
            unsafe { lin::posix_spawnattr_setsigmask(at.as_mut_ptr(), set.as_ptr()) };
        }
        if unsafe { (*attr).has_default } && flags & 0x4 != 0 {
            let set = darwin_sigset(unsafe { (*attr).sigdefault });
            unsafe { lin::posix_spawnattr_setsigdefault(at.as_mut_ptr(), set.as_ptr()) };
        }
    }
    if std::env::var_os("OBUNTU_MAC_TRACE_SPAWN").is_some() {
        let mut a = Vec::new();
        if !argv.is_null() {
            let mut i = 0;
            unsafe {
                while !(*argv.add(i)).is_null() && i < 16 {
                    a.push(CStr::from_ptr(*argv.add(i)).to_string_lossy().into_owned());
                    i += 1;
                }
            }
        }
        eprintln!("obuntu-mac: [spawn] path={:?} args={:?}", unsafe { CStr::from_ptr(path) }, a);
    }
    let rc = unsafe {
        lin::posix_spawn(
            pid,
            path,
            if have_fa { actions.as_ptr() } else { std::ptr::null() },
            if have_at { at.as_ptr() } else { std::ptr::null() },
            argv,
            envp,
        )
    };
    if let Some(fd) = inherit_fd { unsafe { lin::close(fd) }; }
    unsafe { lin::posix_spawn_file_actions_destroy(actions.as_mut_ptr()) };
    if have_at { unsafe { lin::posix_spawnattr_destroy(at.as_mut_ptr()) }; }
    if std::env::var_os("OBUNTU_MAC_IPC").is_some() {
        let cpid = if !pid.is_null() { unsafe { *pid } } else { -1 };
        eprintln!("obuntu-mac spawn: rc={rc} child_pid={cpid} flags={flags:#x} path={:?}", unsafe { CStr::from_ptr(path) });
    }
    if rc != 0 { abi::set_mac_errno(abi::linux_to_mac_errno(rc)); }
    rc
}
extern "C" fn w_posix_spawnp(pid: *mut i32, file: *const c_char, fa: *const *const SpawnOps, attr: *const *const SpawnAttr, argv: *const *const c_char, envp: *const *const c_char) -> i32 {
    // Search PATH when the file has no slash; otherwise it is a path.
    let f = unsafe { CStr::from_ptr(file) }.to_string_lossy().into_owned();
    if !f.contains('/') {
        if let Ok(path) = std::env::var("PATH") {
            for d in path.split(':') {
                let c = format!("{d}/{f}");
                if std::path::Path::new(&c).is_file() {
                    let c = CString::new(c).unwrap();
                    return w_posix_spawn(pid, c.as_ptr(), fa, attr, argv, envp);
                }
            }
        }
    }
    w_posix_spawn(pid, file, fa, attr, argv, envp)
}

/// Owned argv for re-launching a Mac program through obuntu-mac.
pub struct OwnedArgv {
    _keep: Vec<CString>,
    pub ptrs: Vec<*const c_char>,
}

/// If `path` is a Mach-O program, return (/proc/self/exe, ["obuntu-mac","run",path,argv[1..]]).
pub fn mac_exec_target(path: *const c_char, argv: *const *const c_char) -> (*const c_char, Option<OwnedArgv>) {
    let p = unsafe { CStr::from_ptr(path) }.to_string_lossy().into_owned();
    let mut head = [0u8; 4];
    let is_macho = std::fs::File::open(&p)
        .and_then(|mut f| { use std::io::Read; f.read_exact(&mut head) })
        .map(|_| matches!(u32::from_le_bytes(head), 0xfeed_facf | 0xbeba_feca | 0xbfba_feca))
        .unwrap_or(false);
    if !is_macho {
        return (path, None);
    }
    static SELF_EXE: std::sync::OnceLock<CString> = std::sync::OnceLock::new();
    let exe = SELF_EXE.get_or_init(|| CString::new(std::fs::read_link("/proc/self/exe").map(|x| x.display().to_string()).unwrap_or("/usr/bin/obuntu-mac".into())).unwrap());
    let mut keep = vec![CString::new("obuntu-mac").unwrap(), CString::new("run").unwrap(), CString::new(p).unwrap()];
    if !argv.is_null() {
        let mut i = 1;
        unsafe {
            if !(*argv).is_null() {
                while !(*argv.add(i)).is_null() {
                    keep.push(CStr::from_ptr(*argv.add(i)).to_owned());
                    i += 1;
                }
            }
        }
    }
    let mut ptrs: Vec<*const c_char> = keep.iter().map(|c| c.as_ptr()).collect();
    ptrs.push(std::ptr::null());
    (exe.as_ptr(), Some(OwnedArgv { _keep: keep, ptrs }))
}

extern "C" fn w_execve(path: *const c_char, argv: *const *const c_char, envp: *const *const c_char) -> i32 {
    let ps = unsafe { CStr::from_ptr(path) }.to_string_lossy().into_owned();
    if ps == "/usr/bin/open" {
        let mut args = Vec::new();
        let mut i = 0;
        unsafe { while !argv.is_null() && !(*argv.add(i)).is_null() { args.push(CStr::from_ptr(*argv.add(i)).to_string_lossy().into_owned()); i += 1; } }
        unsafe { lin_exit(crate::libsystem::mac_open_command(&args)) }
    }
    let (p, own) = mac_exec_target(path, argv);
    let a = match &own { Some(v) => v.ptrs.as_ptr(), None => argv };
    unsafe { lin_execve(p, a, envp) };
    abi::set_mac_errno(abi::linux_to_mac_errno(abi::linux_errno()));
    -1
}
extern "C" fn w_execv(path: *const c_char, argv: *const *const c_char) -> i32 {
    extern "C" { static environ: *const *const c_char; }
    w_execve(path, argv, unsafe { environ })
}
extern "C" {
    #[link_name = "execve"]
    fn lin_execve(p: *const c_char, a: *const *const c_char, e: *const *const c_char) -> i32;
    #[link_name = "_exit"]
    fn lin_exit(c: i32) -> !;
}

extern "C" fn w_dladdr(addr: *const c_void, info: *mut u64) -> i32 {
    if info.is_null() {
        return 0;
    }
    let a = addr as u64;
    let mh = crate::loader::dyld_image_header_containing_address(a);
    if mh != 0 {
        let fname = crate::loader::dyld_image_path_containing_address(a);
        unsafe {
            *info.add(0) = fname as u64; // dli_fname
            *info.add(1) = mh;           // dli_fbase
            *info.add(2) = 0;            // dli_sname
            *info.add(3) = 0;            // dli_saddr
        }
        return 1;
    }
    unsafe { lin::dladdr(addr, info as *mut c_void) }
}

// Capture caller's true %rbp and %rsp before Rust's frame-pointer-omitted prologue can reuse %rbp,
// and force 16-byte stack alignment so SSE stores inside w_backtrace_impl never SIGSEGV on
// misaligned callers.
#[cfg(target_arch = "x86_64")]
std::arch::global_asm!(
    ".text",
    ".balign 16",
    ".globl obuntu_w_backtrace_entry",
    ".type obuntu_w_backtrace_entry, @function",
    "obuntu_w_backtrace_entry:",
    "    pushq %rbp",
    "    movq %rsp, %rbp",
    "    andq $-16, %rsp",
    "    movq (%rbp), %rdx",      // caller's true %rbp
    "    lea 16(%rbp), %rcx",     // caller's %rsp before call
    "    call obuntu_w_backtrace_impl",
    "    movq %rbp, %rsp",
    "    popq %rbp",
    "    ret",
    ".size obuntu_w_backtrace_entry, . - obuntu_w_backtrace_entry",
    options(att_syntax)
);

#[cfg(target_arch = "x86_64")]
extern "C" {
    fn obuntu_w_backtrace_entry(buf: *mut *mut c_void, size: i32) -> i32;
}

#[no_mangle]
extern "C" fn obuntu_w_backtrace_impl(buf: *mut *mut c_void, size: i32, mut rbp: u64, rsp: u64) -> i32 {
    if buf.is_null() || size <= 0 {
        return 0;
    }
    thread_local! {
        static STACK_BOUNDS: std::cell::Cell<(u64, u64)> = const { std::cell::Cell::new((0, 0)) };
    }
    let (lo, hi) = STACK_BOUNDS.with(|cell| {
        let cached = cell.get();
        if cached.0 != 0 && rsp >= cached.0 && rsp < cached.1 {
            return cached;
        }
        extern "C" {
            fn pthread_self() -> usize;
            fn pthread_getattr_np(th: usize, attr: *mut u8) -> i32;
            fn pthread_attr_getstack(attr: *const u8, addr: *mut *mut c_void, sz: *mut usize) -> i32;
            fn pthread_attr_destroy(attr: *mut u8) -> i32;
        }
        let mut attr = [0u64; 8];
        let mut stack_addr: *mut c_void = std::ptr::null_mut();
        let mut stack_size: usize = 0;
        let bounds = unsafe {
            if pthread_getattr_np(pthread_self(), attr.as_mut_ptr() as *mut u8) == 0 {
                let rc = pthread_attr_getstack(attr.as_ptr() as *const u8, &mut stack_addr, &mut stack_size);
                pthread_attr_destroy(attr.as_mut_ptr() as *mut u8);
                if rc == 0 && !stack_addr.is_null() && stack_size >= 4096 {
                    let lo = stack_addr as u64;
                    (lo, lo.saturating_add(stack_size as u64))
                } else {
                    (0, 0)
                }
            } else {
                (0, 0)
            }
        };
        if bounds.0 != 0 {
            cell.set(bounds);
        }
        bounds
    });
    if lo == 0 {
        return 0;
    }
    let min_bp = lo.max(rsp);
    let mut n = 0;
    while n < size && n < 64 && rbp >= min_bp && rbp + 16 <= hi && (rbp & 7) == 0 {
        let ip = unsafe { ((rbp + 8) as *const u64).read() };
        if ip < 0x10000 || ip >= 0x7fff_ffff_0000 {
            break;
        }
        unsafe { *buf.add(n as usize) = ip as *mut c_void };
        n += 1;
        let next = unsafe { (rbp as *const u64).read() };
        if next <= rbp || next - rbp > 0x20_0000 || next + 16 > hi {
            break;
        }
        rbp = next;
    }
    n
}

pub(crate) extern "C" fn w_backtrace(buf: *mut *mut c_void, size: i32) -> i32 {
    #[cfg(target_arch = "x86_64")]
    {
        unsafe { obuntu_w_backtrace_entry(buf, size) }
    }
    #[cfg(not(target_arch = "x86_64"))]
    {
        obuntu_w_backtrace_impl(buf, size, 0, 0)
    }
}
extern "C" fn w_backtrace_symbols(buf: *const *const c_void, size: i32) -> *mut *mut c_char {
    if size <= 0 { return std::ptr::null_mut(); }
    let arr = unsafe { lin::malloc(size as usize * 8) } as *mut *mut c_char;
    if arr.is_null() { return std::ptr::null_mut(); }
    for i in 0..size as usize {
        let addr = unsafe { *buf.add(i) } as usize;
        let text = format!("0x{addr:x}");
        let p = unsafe { lin::malloc(text.len() + 1) };
        if !p.is_null() {
            unsafe {
                std::ptr::copy_nonoverlapping(text.as_ptr(), p, text.len());
                *p.add(text.len()) = 0;
                *arr.add(i) = p as *mut c_char;
            }
        }
    }
    arr
}

fn rune_table() -> &'static [u8] {
    static T: OnceLock<Vec<u8>> = OnceLock::new();
    T.get_or_init(|| {
        let mut b = vec![0u8; 3200];
        b[..8].copy_from_slice(b"RuneMagA");
        b[8..13].copy_from_slice(b"UTF-8");
        for c in 0..256u32 {
            let ch = char::from(c as u8);
            let mut bits = 0u32;
            if ch.is_ascii_alphabetic() { bits |= 0x0000_0100; }
            if ch.is_ascii_control() { bits |= 0x0000_0200; }
            if ch.is_ascii_digit() { bits |= 0x0000_0400; }
            if ch.is_ascii_graphic() { bits |= 0x0000_0800; }
            if ch.is_ascii_lowercase() { bits |= 0x0000_1000; }
            if ch.is_ascii_punctuation() { bits |= 0x0000_2000; }
            if ch.is_ascii_whitespace() || c == 0x0b { bits |= 0x0000_4000; }
            if ch.is_ascii_uppercase() { bits |= 0x0000_8000; }
            if ch.is_ascii_hexdigit() { bits |= 0x0001_0000; }
            if ch == ' ' || ch == '\t' { bits |= 0x0002_0000; }
            if ch.is_ascii_graphic() || ch == ' ' { bits |= 0x0004_0000; }
            let o = 60 + c as usize * 4;
            b[o..o + 4].copy_from_slice(&bits.to_le_bytes());
            let lower = (c as u8).to_ascii_lowercase() as u32;
            let upper = (c as u8).to_ascii_uppercase() as u32;
            let lo = 1084 + c as usize * 4;
            let up = 2108 + c as usize * 4;
            if up + 4 <= b.len() {
                b[lo..lo + 4].copy_from_slice(&lower.to_le_bytes());
                b[up..up + 4].copy_from_slice(&upper.to_le_bytes());
            }
        }
        b
    })
}

/// 256-entry Darwin `ctype_base::mask` (`uint32_t`) table (`__DefaultRuneLocale.__runetype`).
pub fn darwin_ctype_table() -> *const u32 {
    unsafe { rune_table().as_ptr().add(60) as *const u32 }
}
extern "C" fn w_maskrune(c: i32, f: u64) -> u64 {
    if !(0..256).contains(&c) { return 0; }
    let t = rune_table();
    let o = 60 + c as usize * 4;
    let bits = u32::from_le_bytes(t[o..o + 4].try_into().unwrap()) as u64;
    bits & f
}
extern "C" fn w_tolower(c: i32) -> i32 {
    if (0..256).contains(&c) { (c as u8).to_ascii_lowercase() as i32 } else { c }
}
extern "C" fn w_toupper(c: i32) -> i32 {
    if (0..256).contains(&c) { (c as u8).to_ascii_uppercase() as i32 } else { c }
}

extern "C" fn w_strlcpy(dst: *mut c_char, src: *const c_char, size: usize) -> usize {
    if src.is_null() { return 0; }
    let s = unsafe { CStr::from_ptr(src) }.to_bytes();
    if !dst.is_null() && size > 0 {
        let n = s.len().min(size - 1);
        unsafe {
            std::ptr::copy_nonoverlapping(s.as_ptr(), dst as *mut u8, n);
            *dst.add(n) = 0;
        }
    }
    s.len()
}
extern "C" fn w_strlcat(dst: *mut c_char, src: *const c_char, size: usize) -> usize {
    if dst.is_null() || size == 0 { return w_strlcpy(dst, src, 0); }
    let mut have = 0;
    while have < size && unsafe { *dst.add(have) } != 0 { have += 1; }
    let s = if src.is_null() { &[][..] } else { unsafe { CStr::from_ptr(src) }.to_bytes() };
    if have < size {
        let room = size - have - 1;
        let n = s.len().min(room);
        unsafe {
            std::ptr::copy_nonoverlapping(s.as_ptr(), dst.add(have) as *mut u8, n);
            *dst.add(have + n) = 0;
        }
    }
    have + s.len()
}
extern "C" fn w_memset_s(s: *mut u8, smax: usize, c: i32, n: usize) -> i32 {
    if s.is_null() { return abi::MAC_EINVAL; }
    let m = n.min(smax);
    unsafe { std::ptr::write_bytes(s, c as u8, m) };
    if n > smax { abi::MAC_ERANGE } else { 0 }
}
extern "C" fn w_memset_pattern16(b: *mut u8, pat: *const u8, len: usize) {
    if b.is_null() || pat.is_null() { return; }
    let p = unsafe { std::slice::from_raw_parts(pat, 16) };
    let d = unsafe { std::slice::from_raw_parts_mut(b, len) };
    for (i, byte) in d.iter_mut().enumerate() { *byte = p[i % 16]; }
}
extern "C" fn w_memcpy_chk(dst: *mut u8, src: *const u8, n: usize, dstlen: usize) -> *mut u8 {
    if n > dstlen { unsafe { libc_abort() }; }
    unsafe { std::ptr::copy_nonoverlapping(src, dst, n) };
    dst
}
extern "C" fn w_memmove_chk(dst: *mut u8, src: *const u8, n: usize, dstlen: usize) -> *mut u8 {
    if n > dstlen { unsafe { libc_abort() }; }
    unsafe { std::ptr::copy(src, dst, n) };
    dst
}
extern "C" fn w_memset_chk(dst: *mut u8, c: i32, n: usize, dstlen: usize) -> *mut u8 {
    if n > dstlen { unsafe { libc_abort() }; }
    unsafe { std::ptr::write_bytes(dst, c as u8, n) };
    dst
}
extern "C" fn w_strlcpy_chk(dst: *mut c_char, src: *const c_char, size: usize, dstlen: usize) -> usize {
    if size > dstlen { unsafe { libc_abort() }; }
    w_strlcpy(dst, src, size)
}
extern "C" fn w_strlcat_chk(dst: *mut c_char, src: *const c_char, size: usize, dstlen: usize) -> usize {
    if size > dstlen { unsafe { libc_abort() }; }
    w_strlcat(dst, src, size)
}
extern "C" fn w_strncpy_chk(dst: *mut c_char, src: *const c_char, n: usize, dstlen: usize) -> *mut c_char {
    if n > dstlen { unsafe { libc_abort() }; }
    unsafe extern "C" { fn strncpy(d: *mut c_char, s: *const c_char, n: usize) -> *mut c_char; }
    unsafe { strncpy(dst, src, n) }
}
extern "C" fn w_strncat_chk(dst: *mut c_char, src: *const c_char, n: usize, dstlen: usize) -> *mut c_char {
    if n > dstlen { unsafe { libc_abort() }; }
    unsafe extern "C" { fn strncat(d: *mut c_char, s: *const c_char, n: usize) -> *mut c_char; }
    unsafe { strncat(dst, src, n) }
}
extern "C" { fn abort() -> !; }
fn libc_abort() -> ! { unsafe { abort() } }

extern "C" fn w_divti3(a: i128, b: i128) -> i128 { if b == 0 { 0 } else { a.wrapping_div(b) } }
extern "C" fn w_udivti3(a: u128, b: u128) -> u128 { if b == 0 { 0 } else { a.wrapping_div(b) } }
extern "C" fn w_exp10(x: f64) -> f64 { (x * std::f64::consts::LN_10).exp() }
extern "C" fn w_exp10f(x: f32) -> f32 { (x as f64 * std::f64::consts::LN_10).exp() as f32 }

#[repr(C)]
struct SinCos { s: f64, c: f64 }
#[repr(C)]
struct SinCosF { s: f32, c: f32 }
extern "C" fn w_sincos_stret(x: f64) -> SinCos { SinCos { s: x.sin(), c: x.cos() } }
extern "C" fn w_sincosf_stret(x: f32) -> SinCosF { SinCosF { s: x.sin(), c: x.cos() } }

std::arch::global_asm!(
    ".global obuntu_mulsc3",
    "obuntu_mulsc3:",
    "movaps xmm4, xmm0",
    "movaps xmm5, xmm1",
    "mulss xmm0, xmm2",
    "mulss xmm4, xmm3",
    "mulss xmm5, xmm2",
    "mulss xmm1, xmm3",
    "subss xmm0, xmm1",
    "addss xmm4, xmm5",
    "movaps xmm1, xmm4",
    "ret"
);
extern "C" { fn obuntu_mulsc3(); }

std::arch::global_asm!(
    ".global obuntu_chkstk",
    "obuntu_chkstk:",
    "push rcx",
    "push rax",
    "mov rcx, rsp",
    "cmp rax, 0x1000",
    "jb 2f",
    "1:",
    "sub rcx, 0x1000",
    "or byte ptr [rcx], 0",
    "sub rax, 0x1000",
    "cmp rax, 0x1000",
    "jae 1b",
    "2:",
    "test rax, rax",
    "jz 3f",
    "sub rcx, rax",
    "or byte ptr [rcx], 0",
    "3:",
    "pop rax",
    "pop rcx",
    "ret"
);
extern "C" { fn obuntu_chkstk(); }

std::arch::global_asm!(
    ".global obuntu_setjmp",
    "obuntu_setjmp:",
    "mov [rdi], rbx",
    "mov [rdi+8], rbp",
    "mov [rdi+16], r12",
    "mov [rdi+24], r13",
    "mov [rdi+32], r14",
    "mov [rdi+40], r15",
    "lea rax, [rsp+8]",
    "mov [rdi+48], rax",
    "mov rax, [rsp]",
    "mov [rdi+56], rax",
    "xor eax, eax",
    "ret",
    ".global obuntu_longjmp",
    "obuntu_longjmp:",
    "mov rbx, [rdi]",
    "mov rbp, [rdi+8]",
    "mov r12, [rdi+16]",
    "mov r13, [rdi+24]",
    "mov r14, [rdi+32]",
    "mov r15, [rdi+40]",
    "mov rcx, [rdi+56]",
    "mov rsp, [rdi+48]",
    "mov eax, esi",
    "test eax, eax",
    "jnz 1f",
    "mov eax, 1",
    "1:",
    "jmp rcx"
);
extern "C" { fn obuntu_setjmp(); fn obuntu_longjmp(); }

static ATOMIC_LOCK: Mutex<()> = Mutex::new(());
extern "C" fn w_atomic_load(size: usize, src: *const u8, dest: *mut u8, _order: i32) {
    let _g = ATOMIC_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    unsafe { std::ptr::copy_nonoverlapping(src, dest, size) };
}
extern "C" fn w_atomic_store(size: usize, dest: *mut u8, src: *const u8, _order: i32) {
    let _g = ATOMIC_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    unsafe { std::ptr::copy_nonoverlapping(src, dest, size) };
}
extern "C" fn w_atomic_exchange(size: usize, ptr: *mut u8, val: *const u8, old: *mut u8, _order: i32) {
    let _g = ATOMIC_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    unsafe {
        std::ptr::copy_nonoverlapping(ptr, old, size);
        std::ptr::copy_nonoverlapping(val, ptr, size);
    }
}

extern "C" fn w_dyld_count() -> u32 { crate::loader::dyld_count() }
extern "C" fn w_dyld_header(i: u32) -> u64 { crate::loader::dyld_header(i) }
extern "C" fn w_dyld_name(i: u32) -> *const c_char { crate::loader::dyld_name(i) }
extern "C" fn w_dyld_slide(i: u32) -> i64 { crate::loader::dyld_slide(i) as i64 }
extern "C" fn w_getsectiondata(mh: u64, seg: *const c_char, sect: *const c_char, size: *mut u64) -> *mut u8 {
    if seg.is_null() || sect.is_null() { return std::ptr::null_mut(); }
    let seg = unsafe { CStr::from_ptr(seg) }.to_string_lossy();
    let sect = unsafe { CStr::from_ptr(sect) }.to_string_lossy();
    match crate::loader::section_data(mh, &seg, &sect) {
        Some((a, n)) => {
            if !size.is_null() { unsafe { *size = n } };
            a as *mut u8
        }
        None => std::ptr::null_mut(),
    }
}

unsafe extern "C" fn w_asprintf_l(ret: *mut *mut c_char, _loc: *mut c_void, fmt: *const c_char, args: ...) -> i32 {
    let r = unsafe { lin::vasprintf(ret, fmt, args) };
    if r < 0 { abi::capture_errno(); }
    r
}
unsafe extern "C" fn w_snprintf_l(s: *mut c_char, n: usize, _loc: *mut c_void, fmt: *const c_char, args: ...) -> i32 {
    unsafe { lin::vsnprintf(s, n, fmt, args) }
}

extern "C" fn w_copyfile(from: *const c_char, to: *const c_char, _state: *mut c_void, _flags: u32) -> i32 {
    if from.is_null() || to.is_null() { abi::set_mac_errno(abi::MAC_EINVAL); return -1; }
    let a = unsafe { CStr::from_ptr(from) }.to_string_lossy();
    let b = unsafe { CStr::from_ptr(to) }.to_string_lossy();
    match std::fs::copy(a.as_ref(), b.as_ref()) {
        Ok(_) => 0,
        Err(_) => { abi::set_mac_errno(5); -1 }
    }
}
extern "C" fn w_clonefile(src: *const c_char, dst: *const c_char, flags: u32) -> i32 { w_copyfile(src, dst, std::ptr::null_mut(), flags) }
extern "C" fn w_chflags(_p: *const c_char, _f: u32) -> i32 { 0 }
extern "C" fn w_fsctl(_p: *const c_char, _req: u64, _data: *mut c_void) -> i32 { abi::set_mac_errno(abi::MAC_ENOTSUP); -1 }
pub(crate) extern "C" fn w_csops(_pid: i32, ops: u32, user: *mut u8, usersize: usize) -> i32 {
    if ops == 0 && !user.is_null() && usersize >= 4 {
        // CS_VALID (0x1) | CS_HARD (0x100) | CS_KILL (0x200) | CS_RUNTIME (0x10000)
        // Never set CS_GET_TASK_ALLOW (0x4): hardened macOS apps & Widevine treat it as debuggable.
        let flags: u32 = 0x0001_0301;
        unsafe { std::ptr::copy_nonoverlapping(flags.to_le_bytes().as_ptr(), user, 4) };
        return 0;
    }
    abi::set_mac_errno(abi::MAC_ENOTSUP);
    -1
}
extern "C" fn w_getattrlist(path: *const c_char, alist: *const u8, buf: *mut u8, bufsize: usize, _options: u64) -> i32 {
    if path.is_null() || alist.is_null() || buf.is_null() || bufsize < 4 {
        abi::set_mac_errno(abi::MAC_EINVAL);
        return -1;
    }
    let common = unsafe { (alist.add(4) as *const u32).read_unaligned() };
    let mut raw = [0u8; 256];
    if unsafe { lin::stat(path, raw.as_mut_ptr()) } < 0 { abi::capture_errno(); return -1; }
    let st = abi::parse_linux_stat(&raw);
    let mut out = vec![0u8; 4];
    if common & 0x1 != 0 {
        let name = unsafe { CStr::from_ptr(path) }.to_bytes();
        let base = name.rsplit(|c| *c == b'/').next().unwrap_or(name);
        let mut attr = vec![0u8; 4 + base.len() + 1];
        attr[0..4].copy_from_slice(&((4 + base.len() + 1) as u32).to_le_bytes());
        attr[4..4 + base.len()].copy_from_slice(base);
        out.extend_from_slice(&attr);
    }
    if common & 0x20000 != 0 { out.extend_from_slice(&(st.mode).to_le_bytes()); }
    if common & 0x8000 != 0 { out.extend_from_slice(&st.uid.to_le_bytes()); }
    if common & 0x10000 != 0 { out.extend_from_slice(&st.gid.to_le_bytes()); }
    if common & 0x8 != 0 {
        let kind: u32 = if st.mode & 0o170000 == 0o040000 { 2 } else if st.mode & 0o170000 == 0o120000 { 5 } else { 1 };
        out.extend_from_slice(&kind.to_le_bytes());
    }
    if out.len() > bufsize { abi::set_mac_errno(abi::MAC_ERANGE); return -1; }
    let n = out.len();
    out[0..4].copy_from_slice(&(n as u32).to_le_bytes());
    unsafe { std::ptr::copy_nonoverlapping(out.as_ptr(), buf, n) };
    0
}
fn mac_exe_for_pid(pid: i32) -> Option<String> {
    if pid == unsafe { lin::getpid() } {
        let cur = crate::libsystem::executable_path();
        if !cur.is_empty() {
            return Some(cur);
        }
    }
    let exe = std::fs::read_link(format!("/proc/{pid}/exe")).ok()?;
    let is_runner = exe.file_name().and_then(|n| n.to_str()) == Some("obuntu-mac");
    if is_runner {
        if let Ok(raw) = std::fs::read(format!("/proc/{pid}/cmdline")) {
            let parts: Vec<&[u8]> = raw.split(|&b| b == 0).filter(|s| !s.is_empty()).collect();
            if parts.len() >= 3 {
                let sub = std::str::from_utf8(parts[1]).unwrap_or("");
                if matches!(sub, "run" | "open") {
                    let target = String::from_utf8_lossy(parts[2]).into_owned();
                    let p = std::path::Path::new(&target);
                    if p.is_file() {
                        return Some(std::fs::canonicalize(p).map(|x| x.display().to_string()).unwrap_or(target));
                    }
                    if p.is_dir() && target.ends_with(".app") {
                        let macos = p.join("Contents/MacOS");
                        if let Some(stem) = p.file_stem().and_then(|s| s.to_str()) {
                            let cand = macos.join(stem);
                            if cand.is_file() {
                                return Some(std::fs::canonicalize(&cand).map(|x| x.display().to_string()).unwrap_or_else(|_| cand.display().to_string()));
                            }
                        }
                        if let Ok(rd) = std::fs::read_dir(&macos) {
                            for ent in rd.flatten() {
                                if ent.path().is_file() {
                                    let ep = ent.path();
                                    return Some(std::fs::canonicalize(&ep).map(|x| x.display().to_string()).unwrap_or_else(|_| ep.display().to_string()));
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    Some(exe.to_string_lossy().into_owned())
}

pub(crate) extern "C" fn w_proc_pidpath(pid: i32, buf: *mut c_char, size: u32) -> i32 {
    match mac_exe_for_pid(pid) {
        Some(s) => {
            let b = s.as_bytes();
            let n = b.len().min(size.saturating_sub(1) as usize);
            if !buf.is_null() {
                unsafe { std::ptr::copy_nonoverlapping(b.as_ptr(), buf as *mut u8, n); *buf.add(n) = 0; }
            }
            n as i32
        }
        None => { abi::set_mac_errno(3); -1 }
    }
}
pub(crate) extern "C" fn w_proc_listpids(typ: u32, _typeinfo: u32, buf: *mut i32, size: i32) -> i32 {
    let _ = typ;
    let mut pids = Vec::new();
    if let Ok(rd) = std::fs::read_dir("/proc") {
        for e in rd.flatten() {
            if let Ok(pid) = e.file_name().to_string_lossy().parse::<i32>() { pids.push(pid); }
        }
    }
    let bytes = (pids.len() * 4) as i32;
    if !buf.is_null() && size > 0 {
        let n = (size as usize / 4).min(pids.len());
        unsafe { std::ptr::copy_nonoverlapping(pids.as_ptr(), buf, n) };
        return (n * 4) as i32;
    }
    bytes
}
pub(crate) extern "C" fn w_proc_pidinfo(pid: i32, flavor: i32, arg: u64, buf: *mut u8, size: i32) -> i32 {
    let target_pid = if pid <= 0 { unsafe { lin::getpid() } } else { pid };
    let proc_dir = format!("/proc/{target_pid}");
    if target_pid != unsafe { lin::getpid() } && !std::path::Path::new(&proc_dir).exists() {
        return 0;
    }
    if buf.is_null() || size <= 0 {
        // Darwin proc_pidinfo with NULL buffer returns the required byte size for list flavors.
        return match flavor {
            6 | 28 => {
                let count = std::fs::read_dir(format!("{proc_dir}/task"))
                    .map(|it| it.filter_map(|e| e.ok()).count())
                    .unwrap_or(1)
                    .max(1);
                (count * 8) as i32
            }
            _ => 0,
        };
    }
    let sz = size as usize;
    unsafe { std::ptr::write_bytes(buf, 0, sz) };
    let wr_u32 = |off: usize, v: u32| {
        if off + 4 <= sz {
            unsafe { (buf.add(off) as *mut u32).write_unaligned(v) };
        }
    };
    let wr_i32 = |off: usize, v: i32| wr_u32(off, v as u32);
    let wr_u64 = |off: usize, v: u64| {
        if off + 8 <= sz {
            unsafe { (buf.add(off) as *mut u64).write_unaligned(v) };
        }
    };
    match flavor {
        // PROC_PIDLISTTHREADS (6) / PROC_PIDLISTTHREADIDS (28)
        6 | 28 => {
            let mut tids: Vec<u64> = std::fs::read_dir(format!("{proc_dir}/task"))
                .ok()
                .map(|it| {
                    it.filter_map(|e| e.ok())
                        .filter_map(|e| e.file_name().to_str()?.parse::<u64>().ok())
                        .collect()
                })
                .unwrap_or_default();
            if tids.is_empty() {
                tids.push(target_pid as u64);
            }
            let cap = sz / 8;
            let n = tids.len().min(cap);
            for (i, tid) in tids.into_iter().take(n).enumerate() {
                wr_u64(i * 8, tid);
            }
            (n * 8) as i32
        }
        // PROC_PIDTASKINFO (4): struct proc_taskinfo (96 bytes)
        4 => {
            let statm = std::fs::read_to_string(format!("{proc_dir}/statm")).unwrap_or_default();
            let mut it = statm.split_whitespace();
            let virt = it.next().and_then(|s| s.parse::<u64>().ok()).unwrap_or(1024) * 4096;
            let res = it.next().and_then(|s| s.parse::<u64>().ok()).unwrap_or(512) * 4096;
            let threads = std::fs::read_dir(format!("{proc_dir}/task"))
                .map(|d| d.filter_map(|e| e.ok()).count() as i32)
                .unwrap_or(1)
                .max(1);
            wr_u64(0, virt);
            wr_u64(8, res);
            wr_i32(48, 1); // POLICY_TIMESHARE
            wr_i32(84, threads); // pti_threadnum
            wr_i32(88, 1); // pti_numrunning
            wr_i32(92, 31); // pti_priority
            sz.min(96) as i32
        }
        // PROC_PIDTHREADINFO (5) / PROC_PIDTHREADID64INFO (15): struct proc_threadinfo (112 bytes)
        5 | 15 => {
            let tid = if arg != 0 { arg } else { target_pid as u64 };
            let comm = std::fs::read_to_string(format!("{proc_dir}/task/{tid}/comm"))
                .or_else(|_| std::fs::read_to_string(format!("{proc_dir}/comm")))
                .unwrap_or_default();
            wr_i32(20, 1); // pth_policy = POLICY_TIMESHARE
            wr_i32(24, 1); // pth_run_state = TH_STATE_RUNNING
            wr_i32(36, 31); // pth_curpri
            wr_i32(40, 31); // pth_priority
            wr_i32(44, 63); // pth_maxpriority
            let name_bytes = comm.trim_end().as_bytes();
            let max_copy = name_bytes.len().min(63).min(sz.saturating_sub(48));
            if max_copy > 0 {
                unsafe { std::ptr::copy_nonoverlapping(name_bytes.as_ptr(), buf.add(48), max_copy) };
            }
            sz.min(112) as i32
        }
        // PROC_PIDTBSDINFO (3, 136 bytes) / PROC_PIDT_SHORTBSDINFO (13, 64 bytes)
        3 | 13 => {
            let uid = unsafe { lin::getuid() };
            let gid = unsafe { lin::getgid() };
            let ppid = unsafe { lin::getppid() } as u32;
            wr_u32(0, 0x4); // pbi_flags = PROC_FLAG_LP64 (not traced)
            wr_u32(4, 2);   // pbi_status = SRUN
            wr_u32(8, 0);   // pbi_xstatus
            wr_u32(12, target_pid as u32);
            wr_u32(16, ppid);
            wr_u32(20, uid);
            wr_u32(24, gid);
            let comm = std::fs::read_to_string(format!("{proc_dir}/comm")).unwrap_or_default();
            let bytes = comm.trim_end().as_bytes();
            let comm_off = if flavor == 13 { 40 } else { 44 };
            let max_copy = bytes.len().min(15).min(sz.saturating_sub(comm_off));
            if max_copy > 0 {
                unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), buf.add(comm_off), max_copy) };
            }
            sz.min(if flavor == 13 { 64 } else { 136 }) as i32
        }
        _ => size.max(0),
    }
}
extern "C" fn w_proc_wakemon(_pid: i32, _a: *mut c_void, _b: *mut c_void) -> i32 { 0 }
static NOTIFY_FDS: std::sync::LazyLock<std::sync::Mutex<std::collections::HashMap<i32, i32>>> =
    std::sync::LazyLock::new(|| std::sync::Mutex::new(std::collections::HashMap::new()));
static NEXT_NOTIFY_TOK: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(100);

extern "C" fn w_notify_is_valid_token(val: i32) -> u8 {
    u8::from(val >= 0)
}
extern "C" fn w_notify_register_fd(_name: *const c_char, fd: *mut i32, _flags: i32, token: *mut i32) -> i32 {
    if fd.is_null() {
        return 1; // NOTIFY_STATUS_INVALID_NAME / error
    }
    let mut fds = [-1i32; 2];
    if unsafe { lin::pipe(fds.as_mut_ptr()) } != 0 {
        unsafe { *fd = -1 };
        return 1;
    }
    // Keep read end non-blocking so watchers polling it never hang; hold write end until notify_cancel.
    unsafe {
        let fl = lin::fcntl(fds[0], 3 /* F_GETFL */, 0);
        if fl >= 0 {
            let _ = lin::fcntl(fds[0], 4 /* F_SETFL */, (fl | 0x800) as usize /* O_NONBLOCK */);
        }
        *fd = fds[0];
    }
    let tok = NEXT_NOTIFY_TOK.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    if !token.is_null() {
        unsafe { *token = tok };
    }
    if let Ok(mut map) = NOTIFY_FDS.lock() {
        map.insert(tok, fds[1]);
    }
    0
}
extern "C" fn w_notify_cancel(token: i32) -> i32 {
    if let Ok(mut map) = NOTIFY_FDS.lock() {
        if let Some(wfd) = map.remove(&token) {
            unsafe { lin::close(wfd) };
        }
    }
    0
}
extern "C" fn w_sandbox_extension(_kind: *const c_char, path: *const c_char, _flags: u32, _ext: *mut c_void) -> *mut c_char {
    let s = if path.is_null() { "sandbox" } else { "sandbox-ext" };
    let p = unsafe { lin::malloc(s.len() + 1) } as *mut c_char;
    if !p.is_null() {
        unsafe { std::ptr::copy_nonoverlapping(s.as_ptr(), p as *mut u8, s.len()); *p.add(s.len()) = 0; }
    }
    p
}
extern "C" fn w_responsibility(_pid: i32) -> i32 { unsafe { lin::getpid() } }
extern "C" fn w_responsibility_spawn(_attr: *mut c_void, _flags: u64) -> i32 { 0 }
extern "C" fn w_guarded_close(fd: i32, _guard: *const u64) -> i32 { w_close(fd) }
extern "C" fn w_change_fdguard(_fd: i32, _guard: *const u64, _nguard: u64, _fd2: *mut i32) -> i32 { 0 }
extern "C" fn w_gethostuuid(id: *mut u8, _timeout: *const c_void) -> i32 {
    if id.is_null() { return abi::MAC_EINVAL; }
    let mut b = [0u8; 16];
    if let Ok(text) = std::fs::read_to_string("/etc/machine-id") {
        let hex = text.trim();
        for i in 0..16 {
            b[i] = u8::from_str_radix(hex.get(i * 2..i * 2 + 2).unwrap_or("00"), 16).unwrap_or(0);
        }
    }
    unsafe { std::ptr::copy_nonoverlapping(b.as_ptr(), id, 16) };
    0
}
extern "C" fn w_catopen(_name: *const c_char, _flag: i32) -> *mut c_void { 1 as *mut c_void }
extern "C" fn w_catgets(_cat: *mut c_void, _set: i32, _msg: i32, def: *const c_char) -> *const c_char { def }
extern "C" fn w_catclose(_cat: *mut c_void) -> i32 { 0 }
extern "C" fn w_getcontext(_uc: *mut u8) -> i32 { 0 }
extern "C" fn w_setcontext(_uc: *const u8) -> i32 { abi::set_mac_errno(abi::MAC_ENOSYS); -1 }
extern "C" fn w_swapcontext(_oucp: *mut u8, _ucp: *const u8) -> i32 { abi::set_mac_errno(abi::MAC_ENOSYS); -1 }
extern "C" fn w_makecontext(_uc: *mut u8, _fn: usize, _argc: i32) {}
extern "C" fn w_mb_cur_max_l(_loc: *mut c_void) -> usize { 4 }
extern "C" fn w_pthread_atfork(_prep: usize, _parent: usize, _child: usize) -> i32 { 0 }
extern "C" fn w_qos_self(_c: u32, _r: i32) -> i32 { 0 }
extern "C" fn w_qos_override_start(_t: u64, _c: u32, _r: i32) -> i32 { 0 }
extern "C" fn w_qos_override_end(_t: u64, _c: u32) -> i32 { 0 }
extern "C" fn w_pthread_from_mach(_port: u32) -> u64 { unsafe { lin::pthread_self() } }
extern "C" fn w_pthread_mutexattr_setpolicy(_a: *mut c_void, _p: i32) -> i32 { 0 }
extern "C" fn w_pthread_mutexattr_setprotocol(a: *mut c_void, p: i32) -> i32 {
    unsafe extern "C" { fn pthread_mutexattr_setprotocol(a: *mut c_void, p: i32) -> i32; }
    abi::linux_to_mac_errno(unsafe { pthread_mutexattr_setprotocol(a, p) })
}
extern "C" fn w_pthread_getschedparam(t: u64, policy: *mut i32, param: *mut i32) -> i32 {
    unsafe extern "C" { fn pthread_getschedparam(t: u64, p: *mut i32, sp: *mut i32) -> i32; }
    abi::linux_to_mac_errno(unsafe { pthread_getschedparam(t, policy, param) })
}
extern "C" fn w_pthread_attr_setdetach(a: *mut c_void, s: i32) -> i32 {
    unsafe extern "C" { fn pthread_attr_setdetachstate(a: *mut c_void, s: i32) -> i32; }
    abi::linux_to_mac_errno(unsafe { pthread_attr_setdetachstate(a, s) })
}
extern "C" fn w_pthread_attr_setstack(a: *mut c_void, s: usize) -> i32 {
    unsafe extern "C" { fn pthread_attr_setstacksize(a: *mut c_void, s: usize) -> i32; }
    abi::linux_to_mac_errno(unsafe { pthread_attr_setstacksize(a, s) })
}
extern "C" fn w_pthread_attr_init(a: *mut c_void) -> i32 {
    unsafe extern "C" { fn pthread_attr_init(a: *mut c_void) -> i32; }
    abi::linux_to_mac_errno(unsafe { pthread_attr_init(a) })
}
extern "C" fn w_pthread_attr_destroy(a: *mut c_void) -> i32 {
    unsafe extern "C" { fn pthread_attr_destroy(a: *mut c_void) -> i32; }
    abi::linux_to_mac_errno(unsafe { pthread_attr_destroy(a) })
}
const DARWIN_RWLOCK_SIG_INIT: u64 = 0x2DA8_B3B4;
unsafe fn fix_rwlock(l: *mut c_void) {
    crate::libsystem::fix_rwlock(l);
}
extern "C" fn w_pthread_rwlock_init(l: *mut c_void, _a: *const c_void) -> i32 {
    unsafe extern "C" { fn pthread_rwlock_init(l: *mut c_void, a: *const c_void) -> i32; }
    abi::linux_to_mac_errno(unsafe { pthread_rwlock_init(l, std::ptr::null()) })
}
extern "C" fn w_pthread_rwlock_destroy(l: *mut c_void) -> i32 {
    unsafe extern "C" { fn pthread_rwlock_destroy(l: *mut c_void) -> i32; }
    unsafe { fix_rwlock(l) };
    abi::linux_to_mac_errno(unsafe { pthread_rwlock_destroy(l) })
}
extern "C" fn w_pthread_rwlock_rdlock(l: *mut c_void) -> i32 {
    unsafe extern "C" { fn pthread_rwlock_rdlock(l: *mut c_void) -> i32; }
    unsafe { fix_rwlock(l) };
    abi::linux_to_mac_errno(unsafe { pthread_rwlock_rdlock(l) })
}
extern "C" fn w_pthread_rwlock_wrlock(l: *mut c_void) -> i32 {
    unsafe extern "C" { fn pthread_rwlock_wrlock(l: *mut c_void) -> i32; }
    unsafe { fix_rwlock(l) };
    abi::linux_to_mac_errno(unsafe { pthread_rwlock_wrlock(l) })
}
extern "C" fn w_pthread_rwlock_tryrdlock(l: *mut c_void) -> i32 {
    unsafe extern "C" { fn pthread_rwlock_tryrdlock(l: *mut c_void) -> i32; }
    unsafe { fix_rwlock(l) };
    abi::linux_to_mac_errno(unsafe { pthread_rwlock_tryrdlock(l) })
}
extern "C" fn w_pthread_rwlock_trywrlock(l: *mut c_void) -> i32 {
    unsafe extern "C" { fn pthread_rwlock_trywrlock(l: *mut c_void) -> i32; }
    unsafe { fix_rwlock(l) };
    abi::linux_to_mac_errno(unsafe { pthread_rwlock_trywrlock(l) })
}
extern "C" fn w_pthread_rwlock_unlock(l: *mut c_void) -> i32 {
    unsafe extern "C" { fn pthread_rwlock_unlock(l: *mut c_void) -> i32; }
    abi::linux_to_mac_errno(unsafe { pthread_rwlock_unlock(l) })
}
extern "C" fn w_pthread_exit(v: *mut c_void) -> ! {
    unsafe extern "C" { fn pthread_exit(v: *mut c_void) -> !; }
    unsafe { pthread_exit(v) }
}

fn cxa_map() -> std::sync::MutexGuard<'static, HashMap<usize, bool>> {
    static G: OnceLock<Mutex<HashMap<usize, bool>>> = OnceLock::new();
    static C: std::sync::Condvar = std::sync::Condvar::new();
    let _ = C;
    G.get_or_init(|| Mutex::new(HashMap::new())).lock().unwrap_or_else(|e| e.into_inner())
}
extern "C" fn cxa_guard_acquire(g: *mut u8) -> i32 {
    if g.is_null() { return 0; }
    loop {
        let mut map = cxa_map();
        if unsafe { *g } != 0 { return 0; }
        if !map.get(&(g as usize)).copied().unwrap_or(false) {
            map.insert(g as usize, true);
            return 1;
        }
        drop(map);
        std::thread::yield_now();
    }
}
extern "C" fn cxa_guard_release(g: *mut u8) {
    if g.is_null() { return; }
    unsafe { *g = 1; }
    cxa_map().remove(&(g as usize));
}
extern "C" fn cxa_guard_abort(g: *mut u8) {
    if !g.is_null() { unsafe { *g = 0; } }
    cxa_map().remove(&(g as usize));
}
extern "C" fn cxa_pure_virtual() -> ! {
    eprintln!("obuntu-mac: pure virtual call");
    unsafe { abort() }
}

static IN6_ANY: [u8; 16] = [0; 16];
static IN6_LOOP: [u8; 16] = [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1];
static XPC_DICT: u64 = 0x11;
static XPC_ENDPOINT: u64 = 0x12;
static RES_STATE: [u8; 1024] = [0; 1024];

extern "C" fn w_bzero(p: *mut u8, n: usize) { if !p.is_null() { unsafe { std::ptr::write_bytes(p, 0, n) } } }
extern "C" fn w_atexit(f: extern "C" fn()) -> i32 {
    extern "C" fn tramp(p: *mut c_void) { let f: extern "C" fn() = unsafe { std::mem::transmute(p) }; f(); }
    unsafe extern "C" {
        fn __cxa_atexit(f: extern "C" fn(*mut c_void), arg: *mut c_void, dso: *mut c_void) -> i32;
        static __dso_handle: u8;
    }
    unsafe { __cxa_atexit(tramp, f as *mut c_void, &__dso_handle as *const u8 as *mut c_void) }
}
extern "C" fn w_fpclassifyf(x: f32) -> i32 {
    if x.is_nan() { 1 } else if x.is_infinite() { 2 } else if x == 0.0 { 3 } else if x.is_subnormal() { 4 } else { 5 }
}
extern "C" fn w_dirhelper(_kind: i32, buf: *mut c_char, len: usize) -> i32 {
    let s = b"/tmp\0";
    if !buf.is_null() && len >= s.len() {
        unsafe { std::ptr::copy_nonoverlapping(s.as_ptr(), buf as *mut u8, s.len()) };
    }
    0
}
extern "C" fn w_fd_overflow(_n: i32, _set: *const c_void, _silent: i32) -> i32 { 0 }
extern "C" fn w_getprogname() -> *const c_char {
    static N: OnceLock<CString> = OnceLock::new();
    N.get_or_init(|| CString::new("obuntu-mac").unwrap()).as_ptr()
}
extern "C" fn w_pthread_main_np() -> i32 { if super::dispatch::on_main_thread() { 1 } else { 0 } }
extern "C" fn w_stack_decode(frame: u64, ret: *mut u64) -> u64 {
    if frame < 0x1000 { return 0; }
    let next = unsafe { (frame as *const u64).read() };
    if !ret.is_null() { unsafe { *ret = ((frame + 8) as *const u64).read() }; }
    next
}
extern "C" fn w_posix_madvise(a: *mut c_void, n: usize, adv: i32) -> i32 {
    let r = unsafe { lin::madvise(a, n, abi::mac_madvise_to_linux(adv)) };
    if r < 0 { abi::linux_to_mac_errno(abi::linux_errno()) } else { 0 }
}
extern "C" fn w_setschedpolicy(a: *mut c_void, p: i32) -> i32 {
    unsafe extern "C" { fn pthread_attr_setschedpolicy(a: *mut c_void, p: i32) -> i32; }
    abi::linux_to_mac_errno(unsafe { pthread_attr_setschedpolicy(a, p) })
}
extern "C" fn w_setscope(a: *mut c_void, s: i32) -> i32 {
    unsafe extern "C" { fn pthread_attr_setscope(a: *mut c_void, s: i32) -> i32; }
    abi::linux_to_mac_errno(unsafe { pthread_attr_setscope(a, s) })
}
extern "C" fn w_task_self_trap() -> u32 { super::mach::TASK_SELF }
extern "C" fn w_vm_protect(_t: u32, addr: u64, size: u64, _setmax: i32, prot: i32) -> i32 {
    let r = unsafe { lin::mprotect(addr as *mut c_void, size as usize, prot & 7) };
    if r < 0 { 5 } else { 0 }
}
extern "C" fn w_vm_region_64(_t: u32, addr: *mut u64, size: *mut u64, _flavor: i32, info: *mut u8, count: *mut u32, obj: *mut u32) -> i32 {
    super::mach::region_at(addr, size, info, count, obj)
}
extern "C" fn w_thread_resume(_t: u32) -> i32 { 0 }
extern "C" fn w_thread_suspend(_t: u32) -> i32 { 0 }
extern "C" fn w_csr(_buf: *mut u32, _size: *mut u32) -> i32 {
    if !_buf.is_null() { unsafe { *_buf = 0 } };
    0
}
static SANDBOXED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn apply_linux_sandbox() -> i32 {
    extern "C" {
        fn prctl(option: i32, arg2: u64, arg3: u64, arg4: u64, arg5: u64) -> i32;
    }
    // PR_SET_NO_NEW_PRIVS = 38: real kernel privilege-drop hardening (cannot gain privileges across exec).
    unsafe { prctl(38, 1, 0, 0, 0) };
    SANDBOXED.store(true, Ordering::Release);
    0
}

#[repr(C)]
struct SandboxProfile {
    kind: u32,
    _pad: u32,
    data: *mut u8,
    size: usize,
    _owned: Vec<u8>,
}

extern "C" fn w_sandbox_create_params() -> *mut c_void {
    Box::into_raw(Box::new(HashMap::<String, String>::new())) as *mut c_void
}
extern "C" fn w_sandbox_set_param(p: *mut c_void, k: *const c_char, v: *const c_char) -> i32 {
    if p.is_null() || k.is_null() || v.is_null() {
        return -1;
    }
    let map = unsafe { &mut *(p as *mut HashMap<String, String>) };
    let ks = unsafe { CStr::from_ptr(k).to_string_lossy().into_owned() };
    let vs = unsafe { CStr::from_ptr(v).to_string_lossy().into_owned() };
    map.insert(ks, vs);
    0
}
extern "C" fn w_sandbox_free_params(p: *mut c_void) {
    if !p.is_null() {
        unsafe { drop(Box::from_raw(p as *mut HashMap<String, String>)) };
    }
}
extern "C" fn w_sandbox_compile_string(profile: *const c_char, _params: *mut c_void, err_out: *mut *mut c_char) -> *mut c_void {
    if !err_out.is_null() {
        unsafe { *err_out = std::ptr::null_mut() };
    }
    let mut bytes = if profile.is_null() {
        Vec::new()
    } else {
        unsafe { CStr::from_ptr(profile).to_bytes().to_vec() }
    };
    let size = bytes.len();
    let data = bytes.as_mut_ptr();
    Box::into_raw(Box::new(SandboxProfile { kind: 0, _pad: 0, data, size, _owned: bytes })) as *mut c_void
}
extern "C" fn w_sandbox_free_profile(p: *mut c_void) {
    if !p.is_null() {
        unsafe { drop(Box::from_raw(p as *mut SandboxProfile)) };
    }
}
extern "C" fn w_sandbox_apply(_p: *mut c_void) -> i32 { apply_linux_sandbox() }
extern "C" fn w_sandbox_init(_prof: *const c_char, _flags: u64, err_out: *mut *mut c_char) -> i32 {
    if !err_out.is_null() { unsafe { *err_out = std::ptr::null_mut() }; }
    apply_linux_sandbox()
}
extern "C" fn w_sandbox_init_with_params(_prof: *const c_char, _flags: u64, _params: *const *const c_char, err_out: *mut *mut c_char) -> i32 {
    if !err_out.is_null() { unsafe { *err_out = std::ptr::null_mut() }; }
    apply_linux_sandbox()
}
extern "C" fn w_sandbox_free_error(_err: *mut c_char) {}
extern "C" fn w_sandbox_check(pid: i32, op: *const c_char, _type: i32, _arg: *const c_void) -> i32 {
    if op.is_null() {
        if SANDBOXED.load(Ordering::Acquire) {
            return 1;
        }
        let path = if pid <= 0 { "/proc/self/status".to_string() } else { format!("/proc/{pid}/status") };
        if let Ok(st) = std::fs::read_to_string(path) {
            if st.lines().any(|l| l.starts_with("NoNewPrivs:") && l.trim_end().ends_with('1')) {
                return 1;
            }
        }
        return 0;
    }
    0
}
extern "C" fn w_sandbox_consume(_token: *const c_char) -> i32 { 0 }
extern "C" fn w_sandbox_release(_token: *mut c_char) -> i32 { 0 }
extern "C" fn w_mstats(_s: *mut u8) -> i32 { 0 }
extern "C" fn w_notify_reg_dispatch(_name: *const c_char, token: *mut i32, _q: *mut c_void, _h: *mut u8) -> i32 {
    if !token.is_null() { unsafe { *token = 1 } };
    0
}

struct Sema { n: Mutex<i32>, cv: std::sync::Condvar }
fn sems() -> std::sync::MutexGuard<'static, HashMap<u32, std::sync::Arc<Sema>>> {
    static S: OnceLock<Mutex<HashMap<u32, std::sync::Arc<Sema>>>> = OnceLock::new();
    S.get_or_init(|| Mutex::new(HashMap::new())).lock().unwrap_or_else(|e| e.into_inner())
}
static SEM_ID: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(1);
extern "C" fn w_sem_create(_task: u32, out: *mut u32, _policy: i32, value: i32) -> i32 {
    let id = SEM_ID.fetch_add(1, Ordering::Relaxed);
    sems().insert(id, std::sync::Arc::new(Sema { n: Mutex::new(value), cv: std::sync::Condvar::new() }));
    if !out.is_null() { unsafe { *out = id } };
    0
}
extern "C" fn w_sem_destroy(_task: u32, id: u32) -> i32 { sems().remove(&id); 0 }
extern "C" fn w_sem_signal(id: u32) -> i32 {
    let s = sems().get(&id).cloned();
    if let Some(s) = s {
        *s.n.lock().unwrap_or_else(|e| e.into_inner()) += 1;
        s.cv.notify_one();
    }
    0
}
extern "C" fn w_sem_wait(id: u32) -> i32 {
    let s = sems().get(&id).cloned();
    let Some(s) = s else { return 0 };
    let mut n = s.n.lock().unwrap_or_else(|e| e.into_inner());
    while *n <= 0 { n = s.cv.wait(n).unwrap_or_else(|e| e.into_inner()); }
    *n -= 1;
    0
}
extern "C" fn w_sem_signal_all(id: u32) -> i32 {
    let s = sems().get(&id).cloned();
    if let Some(s) = s {
        let mut n = s.n.lock().unwrap_or_else(|e| e.into_inner());
        if *n < 0 {
            *n = 0;
        } else {
            *n += 1;
        }
        s.cv.notify_all();
    }
    0
}
/// Darwin `semaphore_timedwait(semaphore_t sem, mach_timespec_t wait_time)`:
/// `mach_timespec_t` is `{ unsigned int tv_sec; int tv_nsec; }` (8 bytes, passed in 1 register).
extern "C" fn w_sem_timedwait(id: u32, packed_ts: u64) -> i32 {
    let s = sems().get(&id).cloned();
    let Some(s) = s else { return 0 };
    let tv_sec = (packed_ts & 0xFFFF_FFFF) as u64;
    let tv_nsec = ((packed_ts >> 32) as i32).max(0) as u64;
    let dur = std::time::Duration::new(tv_sec, (tv_nsec.min(999_999_999)) as u32);
    let deadline = std::time::Instant::now() + dur;
    let mut n = s.n.lock().unwrap_or_else(|e| e.into_inner());
    while *n <= 0 {
        let now = std::time::Instant::now();
        if now >= deadline {
            return 49; // KERN_OPERATION_TIMED_OUT
        }
        let (guard, res) = s.cv.wait_timeout(n, deadline - now).unwrap_or_else(|e| e.into_inner());
        n = guard;
        if res.timed_out() && *n <= 0 {
            return 49;
        }
    }
    *n -= 1;
    0
}
extern "C" fn w_thread_terminate(_thr: u32) -> i32 { 0 }
extern "C" fn w_clock_alarm(_clock: u32, _alarm_type: i32, _alarm_time: u64, _reply_port: u32) -> i32 { 0 }

/// Darwin `qsort_r(base, nel, width, thunk, compar(thunk, a, b))` ->
/// glibc `qsort_r(base, nel, width, compar(a, b, arg), arg)`.
extern "C" fn w_qsort_r(
    base: *mut c_void,
    nel: usize,
    width: usize,
    thunk: *mut c_void,
    compar: extern "C" fn(*mut c_void, *const c_void, *const c_void) -> i32,
) {
    struct Ctx {
        thunk: *mut c_void,
        compar: extern "C" fn(*mut c_void, *const c_void, *const c_void) -> i32,
    }
    extern "C" fn glibc_cmp(a: *const c_void, b: *const c_void, arg: *mut c_void) -> i32 {
        let c = unsafe { &*(arg as *const Ctx) };
        (c.compar)(c.thunk, a, b)
    }
    extern "C" {
        fn qsort_r(
            base: *mut c_void,
            nmemb: usize,
            size: usize,
            compar: extern "C" fn(*const c_void, *const c_void, *mut c_void) -> i32,
            arg: *mut c_void,
        );
    }
    let mut ctx = Ctx { thunk, compar };
    unsafe { qsort_r(base, nel, width, glibc_cmp, &mut ctx as *mut Ctx as *mut c_void) };
}

extern "C" fn w_os_memory_barrier() {
    std::sync::atomic::fence(std::sync::atomic::Ordering::SeqCst);
}
extern "C" fn w_os_atomic_add32(amount: i32, value: *mut i32) -> i32 {
    if value.is_null() { return 0; }
    let a = unsafe { &*(value as *const std::sync::atomic::AtomicI32) };
    a.fetch_add(amount, std::sync::atomic::Ordering::SeqCst).wrapping_add(amount)
}
extern "C" fn w_os_atomic_add64(amount: i64, value: *mut i64) -> i64 {
    if value.is_null() { return 0; }
    let a = unsafe { &*(value as *const std::sync::atomic::AtomicI64) };
    a.fetch_add(amount, std::sync::atomic::Ordering::SeqCst).wrapping_add(amount)
}
extern "C" fn w_os_atomic_inc32(value: *mut i32) -> i32 { w_os_atomic_add32(1, value) }
extern "C" fn w_os_atomic_dec32(value: *mut i32) -> i32 { w_os_atomic_add32(-1, value) }
extern "C" fn w_os_atomic_inc64(value: *mut i64) -> i64 { w_os_atomic_add64(1, value) }
extern "C" fn w_os_atomic_dec64(value: *mut i64) -> i64 { w_os_atomic_add64(-1, value) }
extern "C" fn w_os_atomic_cas32(old: i32, new: i32, value: *mut i32) -> u8 {
    if value.is_null() { return 0; }
    let a = unsafe { &*(value as *const std::sync::atomic::AtomicI32) };
    u8::from(a.compare_exchange(old, new, std::sync::atomic::Ordering::SeqCst, std::sync::atomic::Ordering::SeqCst).is_ok())
}
extern "C" fn w_os_atomic_cas64(old: i64, new: i64, value: *mut i64) -> u8 {
    if value.is_null() { return 0; }
    let a = unsafe { &*(value as *const std::sync::atomic::AtomicI64) };
    u8::from(a.compare_exchange(old, new, std::sync::atomic::Ordering::SeqCst, std::sync::atomic::Ordering::SeqCst).is_ok())
}
extern "C" fn w_os_atomic_cas_ptr(old: *mut c_void, new: *mut c_void, value: *mut *mut c_void) -> u8 {
    if value.is_null() { return 0; }
    let a = unsafe { &*(value as *const std::sync::atomic::AtomicUsize) };
    u8::from(a.compare_exchange(old as usize, new as usize, std::sync::atomic::Ordering::SeqCst, std::sync::atomic::Ordering::SeqCst).is_ok())
}
extern "C" fn w_os_atomic_or32(mask: u32, value: *mut u32) -> u32 {
    if value.is_null() { return 0; }
    let a = unsafe { &*(value as *const std::sync::atomic::AtomicU32) };
    a.fetch_or(mask, std::sync::atomic::Ordering::SeqCst) | mask
}
extern "C" fn w_os_atomic_or32_orig(mask: u32, value: *mut u32) -> u32 {
    if value.is_null() { return 0; }
    let a = unsafe { &*(value as *const std::sync::atomic::AtomicU32) };
    a.fetch_or(mask, std::sync::atomic::Ordering::SeqCst)
}
extern "C" fn w_os_atomic_and32(mask: u32, value: *mut u32) -> u32 {
    if value.is_null() { return 0; }
    let a = unsafe { &*(value as *const std::sync::atomic::AtomicU32) };
    a.fetch_and(mask, std::sync::atomic::Ordering::SeqCst) & mask
}
extern "C" fn w_os_atomic_and32_orig(mask: u32, value: *mut u32) -> u32 {
    if value.is_null() { return 0; }
    let a = unsafe { &*(value as *const std::sync::atomic::AtomicU32) };
    a.fetch_and(mask, std::sync::atomic::Ordering::SeqCst)
}
extern "C" fn w_os_atomic_xor32(mask: u32, value: *mut u32) -> u32 {
    if value.is_null() { return 0; }
    let a = unsafe { &*(value as *const std::sync::atomic::AtomicU32) };
    a.fetch_xor(mask, std::sync::atomic::Ordering::SeqCst) ^ mask
}
extern "C" fn w_os_atomic_xor32_orig(mask: u32, value: *mut u32) -> u32 {
    if value.is_null() { return 0; }
    let a = unsafe { &*(value as *const std::sync::atomic::AtomicU32) };
    a.fetch_xor(mask, std::sync::atomic::Ordering::SeqCst)
}
extern "C" fn w_os_atomic_test_and_set(bit: u32, addr: *mut c_void) -> u8 {
    if addr.is_null() { return 0; }
    let byte_off = (bit / 8) as usize;
    let mask = 0x80u8 >> (bit % 8);
    let a = unsafe { &*((addr as *const u8).add(byte_off) as *const std::sync::atomic::AtomicU8) };
    u8::from((a.fetch_or(mask, std::sync::atomic::Ordering::SeqCst) & mask) != 0)
}
extern "C" fn w_os_atomic_test_and_clear(bit: u32, addr: *mut c_void) -> u8 {
    if addr.is_null() { return 0; }
    let byte_off = (bit / 8) as usize;
    let mask = 0x80u8 >> (bit % 8);
    let a = unsafe { &*((addr as *const u8).add(byte_off) as *const std::sync::atomic::AtomicU8) };
    u8::from((a.fetch_and(!mask, std::sync::atomic::Ordering::SeqCst) & mask) != 0)
}
extern "C" fn w_timingsafe_bcmp(b1: *const u8, b2: *const u8, n: usize) -> i32 {
    if n == 0 { return 0; }
    if b1.is_null() || b2.is_null() { return 1; }
    let mut diff: u8 = 0;
    for i in 0..n {
        unsafe { diff |= *b1.add(i) ^ *b2.add(i); }
    }
    i32::from(diff != 0)
}
extern "C" fn w_pthread_get_qos_class_np(_t: u64, qos: *mut u32, rel_prio: *mut i32) -> i32 {
    if !qos.is_null() { unsafe { *qos = 0x15 }; }
    if !rel_prio.is_null() { unsafe { *rel_prio = 0 }; }
    0
}
extern "C" fn w_malloc_destroy_zone(_zone: *mut c_void) {}
extern "C" fn w_proc_listchildpids(ppid: i32, buffer: *mut i32, buffersize: i32) -> i32 {
    let mut kids = Vec::new();
    let tasks_dir = format!("/proc/{ppid}/task");
    if let Ok(entries) = std::fs::read_dir(&tasks_dir) {
        for e in entries.flatten() {
            if let Ok(s) = std::fs::read_to_string(e.path().join("children")) {
                for tok in s.split_whitespace() {
                    if let Ok(pid) = tok.parse::<i32>() {
                        if !kids.contains(&pid) { kids.push(pid); }
                    }
                }
            }
        }
    }
    if buffer.is_null() || buffersize <= 0 {
        return (kids.len() * 4) as i32;
    }
    let max_n = (buffersize as usize / 4).min(kids.len());
    for i in 0..max_n {
        unsafe { *buffer.add(i) = kids[i]; }
    }
    (max_n * 4) as i32
}
struct SysdirEnum { paths: Vec<String>, idx: usize }
static SYSDIR_ENUMS: std::sync::LazyLock<Mutex<HashMap<u32, SysdirEnum>>> = std::sync::LazyLock::new(|| Mutex::new(HashMap::new()));
static SYSDIR_NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(1);
extern "C" fn w_sysdir_start(dir: u32, domain_mask: u32) -> u32 {
    let home = std::env::var("HOME").unwrap_or_else(|_| "/home/jordan".into());
    let mut paths = Vec::new();
    let user_dom = (domain_mask & 1) != 0;
    let local_dom = (domain_mask & 2) != 0;
    let sys_dom = (domain_mask & 8) != 0;
    let sub = match dir {
        1 => ("Applications/Mac", "/Applications", "/System/Applications"),
        5 => ("Library", "/Library", "/System/Library"),
        9 => ("Documents", "", ""),
        12 => ("Desktop", "", ""),
        13 => (".cache/obuntu-mac", "/var/cache", ""),
        14 => ("Library/Application Support", "/Library/Application Support", ""),
        15 => ("Downloads", "", ""),
        16 => ("Videos", "", ""),
        17 => ("Music", "", ""),
        18 => ("Pictures", "", ""),
        _ => ("Library", "/Library", "/System/Library"),
    };
    if user_dom && !sub.0.is_empty() { paths.push(format!("{home}/{}", sub.0)); }
    if local_dom && !sub.1.is_empty() { paths.push(sub.1.to_string()); }
    if sys_dom && !sub.2.is_empty() { paths.push(sub.2.to_string()); }
    let id = SYSDIR_NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    SYSDIR_ENUMS.lock().unwrap_or_else(|e| e.into_inner()).insert(id, SysdirEnum { paths, idx: 0 });
    id
}
extern "C" fn w_sysdir_next(state: u32, path_buf: *mut c_char) -> u32 {
    if state == 0 || path_buf.is_null() { return 0; }
    let mut g = SYSDIR_ENUMS.lock().unwrap_or_else(|e| e.into_inner());
    let Some(e) = g.get_mut(&state) else { return 0 };
    if e.idx >= e.paths.len() {
        g.remove(&state);
        return 0;
    }
    let s = &e.paths[e.idx];
    e.idx += 1;
    let b = s.as_bytes();
    let n = b.len().min(1023);
    unsafe {
        std::ptr::copy_nonoverlapping(b.as_ptr(), path_buf as *mut u8, n);
        *(path_buf as *mut u8).add(n) = 0;
    }
    if e.idx >= e.paths.len() {
        g.remove(&state);
        0
    } else {
        state
    }
}
struct CopyfileState { copied: i64 }
extern "C" fn w_copyfile_state_alloc() -> *mut CopyfileState {
    Box::into_raw(Box::new(CopyfileState { copied: 0 }))
}
extern "C" fn w_copyfile_state_free(s: *mut CopyfileState) -> i32 {
    if !s.is_null() { unsafe { drop(Box::from_raw(s)); } }
    0
}
extern "C" fn w_copyfile_state_get(s: *mut CopyfileState, flag: u32, dst: *mut c_void) -> i32 {
    if s.is_null() || dst.is_null() { return -1; }
    unsafe {
        if flag == 8 { *(dst as *mut i64) = (*s).copied; } else { *(dst as *mut usize) = 0; }
    }
    0
}
extern "C" fn w_copyfile_state_set(_s: *mut CopyfileState, _flag: u32, _src: *const c_void) -> i32 { 0 }
extern "C" fn w_mb_cur_max() -> usize { 4 }
extern "C" fn w_getsectdatafromheader_64(mhp: *const u8, segname: *const c_char, sectname: *const c_char, size: *mut u64) -> *mut u8 {
    if !size.is_null() { unsafe { *size = 0 }; }
    if mhp.is_null() || segname.is_null() || sectname.is_null() { return std::ptr::null_mut(); }
    let seg_want = unsafe { CStr::from_ptr(segname) }.to_bytes();
    let sect_want = unsafe { CStr::from_ptr(sectname) }.to_bytes();
    unsafe {
        let magic = (mhp as *const u32).read_unaligned();
        if magic != 0xfeed_facf { return std::ptr::null_mut(); }
        let ncmds = (mhp.add(16) as *const u32).read_unaligned();
        let mut p = mhp.add(32);
        let mut slide: isize = 0;
        let mut found_text = false;
        let mut q = p;
        for _ in 0..ncmds {
            let cmd = (q as *const u32).read_unaligned();
            let sz = (q.add(4) as *const u32).read_unaligned() as usize;
            if cmd == 0x19 {
                let sname = std::slice::from_raw_parts(q.add(8), 16);
                let slen = sname.iter().position(|&b| b == 0).unwrap_or(16);
                if &sname[..slen] == b"__TEXT" && !found_text {
                    let vmaddr = (q.add(24) as *const u64).read_unaligned();
                    slide = (mhp as usize).wrapping_sub(vmaddr as usize) as isize;
                    found_text = true;
                }
            }
            if sz < 8 { break; }
            q = q.add(sz);
        }
        for _ in 0..ncmds {
            let cmd = (p as *const u32).read_unaligned();
            let sz = (p.add(4) as *const u32).read_unaligned() as usize;
            if cmd == 0x19 {
                let sname = std::slice::from_raw_parts(p.add(8), 16);
                let slen = sname.iter().position(|&b| b == 0).unwrap_or(16);
                if &sname[..slen] == seg_want {
                    let nsects = (p.add(64) as *const u32).read_unaligned();
                    let mut sp = p.add(72);
                    for _ in 0..nsects {
                        let scname = std::slice::from_raw_parts(sp, 16);
                        let sclen = scname.iter().position(|&b| b == 0).unwrap_or(16);
                        if &scname[..sclen] == sect_want {
                            let addr = (sp.add(32) as *const u64).read_unaligned();
                            let ssz = (sp.add(40) as *const u64).read_unaligned();
                            if !size.is_null() { *size = ssz; }
                            return (addr as isize).wrapping_add(slide) as usize as *mut u8;
                        }
                        sp = sp.add(80);
                    }
                }
            }
            if sz < 8 { break; }
            p = p.add(sz);
        }
    }
    std::ptr::null_mut()
}
extern "C" fn w_exception_raise_noop() -> i32 { 5 /* KERN_FAILURE */ }

static OS_ATOMIC_Q_LOCK: Mutex<()> = Mutex::new(());
extern "C" fn w_os_atomic_enqueue(list: *mut *mut c_void, new_item: *mut c_void, offset: usize) {
    if list.is_null() || new_item.is_null() {
        return;
    }
    let _g = OS_ATOMIC_Q_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    unsafe {
        let head = *list;
        *((new_item as *mut u8).add(offset) as *mut *mut c_void) = head;
        *list = new_item;
    }
}
extern "C" fn w_os_atomic_dequeue(list: *mut *mut c_void, offset: usize) -> *mut c_void {
    if list.is_null() {
        return std::ptr::null_mut();
    }
    let _g = OS_ATOMIC_Q_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    unsafe {
        let head = *list;
        if head.is_null() {
            return std::ptr::null_mut();
        }
        let next = *((head as *const u8).add(offset) as *const *mut c_void);
        *list = next;
        head
    }
}

struct Xpc { typ: u64, map: Mutex<HashMap<String, String>> }
extern "C" fn xpc_dict_create(_keys: *const *const c_char, _vals: *const *const c_char, _n: usize) -> *mut Xpc {
    Box::into_raw(Box::new(Xpc { typ: XPC_DICT, map: Mutex::new(HashMap::new()) }))
}
extern "C" fn xpc_dict_set_string(d: *mut Xpc, key: *const c_char, val: *const c_char) {
    if d.is_null() || key.is_null() { return; }
    let k = unsafe { CStr::from_ptr(key) }.to_string_lossy().into_owned();
    let v = if val.is_null() { String::new() } else { unsafe { CStr::from_ptr(val) }.to_string_lossy().into_owned() };
    unsafe { (*d).map.lock().unwrap_or_else(|e| e.into_inner()).insert(k, v) };
}
extern "C" fn xpc_dict_get(d: *mut Xpc, key: *const c_char) -> *mut Xpc {
    if d.is_null() || key.is_null() { return std::ptr::null_mut(); }
    let k = unsafe { CStr::from_ptr(key) }.to_string_lossy().into_owned();
    let hit = unsafe { (*d).map.lock().unwrap_or_else(|e| e.into_inner()).contains_key(&k) };
    if hit { d } else { std::ptr::null_mut() }
}
extern "C" fn xpc_get_type(o: *const Xpc) -> *const u64 {
    if o.is_null() { return std::ptr::null(); }
    unsafe { if (*o).typ == XPC_ENDPOINT { &XPC_ENDPOINT } else { &XPC_DICT } }
}
extern "C" fn xpc_pipe_create(_port: u32) -> *mut Xpc {
    Box::into_raw(Box::new(Xpc { typ: XPC_ENDPOINT, map: Mutex::new(HashMap::new()) }))
}
extern "C" fn xpc_pipe_routine(_pipe: *mut Xpc, _msg: *mut Xpc, _reply: *mut *mut Xpc) -> i32 { 1 }

extern "C" fn launch_alloc(_t: u32) -> *mut u8 { unsafe { lin::malloc(16) } }
extern "C" fn launch_free(p: *mut u8) { unsafe { lin::free(p) } }
extern "C" fn launch_insert(_d: *mut u8, _k: *const c_char, _v: *mut u8) {}
extern "C" fn launch_lookup(_d: *mut u8, _k: *const c_char) -> *mut u8 { std::ptr::null_mut() }
extern "C" fn launch_errno(_d: *mut u8) -> i32 { 0 }
extern "C" fn launch_int(_d: *mut u8) -> i64 { 0 }
extern "C" fn launch_type(_d: *mut u8) -> u32 { 0 }
extern "C" fn launch_new_string(s: *const c_char) -> *mut u8 {
    if s.is_null() { return std::ptr::null_mut(); }
    let b = unsafe { CStr::from_ptr(s) }.to_bytes_with_nul();
    let p = unsafe { lin::malloc(b.len()) };
    if !p.is_null() { unsafe { std::ptr::copy_nonoverlapping(b.as_ptr(), p, b.len()) }; }
    p
}
extern "C" fn launch_msg(_m: *mut u8) -> *mut u8 { std::ptr::null_mut() }

extern "C" fn w_chown(p: *const c_char, u: u32, g: u32) -> i32 {
    unsafe extern "C" { fn chown(p: *const c_char, u: u32, g: u32) -> i32; }
    neg_i32(unsafe { chown(p, u, g) })
}
extern "C" fn w_link(a: *const c_char, b: *const c_char) -> i32 {
    unsafe extern "C" { fn link(a: *const c_char, b: *const c_char) -> i32; }
    neg_i32(unsafe { link(a, b) })
}
extern "C" fn w_symlink(a: *const c_char, b: *const c_char) -> i32 {
    unsafe extern "C" { fn symlink(a: *const c_char, b: *const c_char) -> i32; }
    neg_i32(unsafe { symlink(a, b) })
}
extern "C" fn w_truncate(p: *const c_char, n: i64) -> i32 {
    unsafe extern "C" { fn truncate(p: *const c_char, n: i64) -> i32; }
    neg_i32(unsafe { truncate(p, n) })
}
extern "C" fn w_utime(p: *const c_char, t: *const i64) -> i32 {
    unsafe extern "C" { fn utime(p: *const c_char, t: *const i64) -> i32; }
    neg_i32(unsafe { utime(p, t) })
}
extern "C" fn w_ftok(p: *const c_char, id: i32) -> i32 {
    unsafe extern "C" { fn ftok(p: *const c_char, id: i32) -> i32; }
    let r = unsafe { ftok(p, id) };
    if r < 0 { abi::capture_errno(); }
    r
}
extern "C" fn w_dirfd(d: *mut c_void) -> i32 {
    unsafe extern "C" { fn dirfd(d: *mut c_void) -> i32; }
    neg_i32(unsafe { dirfd(d) })
}
extern "C" fn w_getlogin() -> *mut c_char {
    unsafe extern "C" { fn getlogin() -> *mut c_char; }
    let r = unsafe { getlogin() };
    if r.is_null() { abi::capture_errno(); }
    r
}
extern "C" fn w_getpriority(which: i32, who: i32) -> i32 {
    unsafe extern "C" { fn getpriority(w: i32, who: i32) -> i32; }
    let r = unsafe { getpriority(which, who) };
    if r < 0 && abi::linux_errno() != 0 { abi::capture_errno(); }
    r
}
extern "C" fn w_getpeereid(fd: i32, uid: *mut u32, gid: *mut u32) -> i32 {
    #[repr(C)]
    struct Ucred { pid: i32, uid: u32, gid: u32 }
    let mut u = Ucred { pid: 0, uid: 0, gid: 0 };
    let mut len = std::mem::size_of::<Ucred>() as u32;
    let r = unsafe { lin::getsockopt(fd, 1, 17, &mut u as *mut Ucred as *mut u8, &mut len) };
    if r < 0 { abi::capture_errno(); return -1; }
    if !uid.is_null() { unsafe { *uid = u.uid } };
    if !gid.is_null() { unsafe { *gid = u.gid } };
    0
}
extern "C" fn w_rand_r(seed: *mut u32) -> i32 {
    unsafe extern "C" { fn rand_r(s: *mut u32) -> i32; }
    unsafe { rand_r(seed) }
}
extern "C" fn w_ctime(t: *const i64) -> *mut c_char {
    unsafe extern "C" { fn ctime(t: *const i64) -> *mut c_char; }
    unsafe { ctime(t) }
}
extern "C" fn w_difftime(a: f64, b: f64) -> f64 { a - b }
unsafe extern "C" fn w_fscanf(f: *mut c_void, fmt: *const c_char, args: ...) -> i32 {
    unsafe extern "C" { fn vfscanf(f: *mut c_void, fmt: *const c_char, ap: VaList) -> i32; }
    unsafe { vfscanf(f, fmt, args) }
}
unsafe extern "C" fn w_asprintf(out: *mut *mut c_char, fmt: *const c_char, args: ...) -> i32 {
    let r = unsafe { lin::vasprintf(out, fmt, args) };
    if r < 0 { abi::capture_errno(); }
    r
}
unsafe extern "C" fn w_vasprintf(out: *mut *mut c_char, fmt: *const c_char, ap: VaList) -> i32 {
    let r = unsafe { lin::vasprintf(out, fmt, ap) };
    if r < 0 { abi::capture_errno(); }
    r
}
unsafe extern "C" fn w_swprintf(s: *mut u32, n: usize, fmt: *const u32, args: ...) -> i32 {
    unsafe extern "C" { fn vswprintf(s: *mut u32, n: usize, fmt: *const u32, ap: VaList) -> i32; }
    unsafe { vswprintf(s, n, fmt, args) }
}
unsafe extern "C" fn w_vswprintf(s: *mut u32, n: usize, fmt: *const u32, args: ...) -> i32 {
    unsafe extern "C" { fn vswprintf(s: *mut u32, n: usize, fmt: *const u32, ap: VaList) -> i32; }
    unsafe { vswprintf(s, n, fmt, args) }
}
extern "C" fn w_fgetln(fp: *mut c_void, len: *mut usize) -> *mut c_char {
    unsafe extern "C" { fn fgetc(f: *mut c_void) -> i32; }
    static BUF: Mutex<Vec<u8>> = Mutex::new(Vec::new());
    let mut buf = BUF.lock().unwrap_or_else(|e| e.into_inner());
    buf.clear();
    loop {
        let c = unsafe { fgetc(fp) };
        if c < 0 { break; }
        buf.push(c as u8);
        if c == b'\n' as i32 { break; }
    }
    if buf.is_empty() { return std::ptr::null_mut(); }
    if !len.is_null() { unsafe { *len = buf.len() } };
    buf.as_mut_ptr() as *mut c_char
}

fn with_locale<T>(loc: *mut c_void, f: impl FnOnce() -> T) -> T {
    if loc.is_null() { return f(); }
    let prev = unsafe { lin::uselocale(loc) };
    let r = f();
    unsafe { lin::uselocale(prev) };
    r
}
extern "C" fn w_mbrlen_l(s: *const c_char, n: usize, ps: *mut c_void, loc: *mut c_void) -> usize {
    unsafe extern "C" { fn mbrlen(s: *const c_char, n: usize, ps: *mut c_void) -> usize; }
    with_locale(loc, || unsafe { mbrlen(s, n, ps) })
}
extern "C" fn w_mbrtowc_l(pwc: *mut u32, s: *const c_char, n: usize, ps: *mut c_void, loc: *mut c_void) -> usize {
    unsafe extern "C" { fn mbrtowc(pwc: *mut u32, s: *const c_char, n: usize, ps: *mut c_void) -> usize; }
    with_locale(loc, || unsafe { mbrtowc(pwc, s, n, ps) })
}
extern "C" fn w_mbsnrtowcs_l(dst: *mut u32, src: *mut *const c_char, nms: usize, len: usize, ps: *mut c_void, loc: *mut c_void) -> usize {
    unsafe extern "C" { fn mbsnrtowcs(dst: *mut u32, src: *mut *const c_char, nms: usize, len: usize, ps: *mut c_void) -> usize; }
    with_locale(loc, || unsafe { mbsnrtowcs(dst, src, nms, len, ps) })
}
extern "C" fn w_mbsrtowcs_l(dst: *mut u32, src: *mut *const c_char, len: usize, ps: *mut c_void, loc: *mut c_void) -> usize {
    unsafe extern "C" { fn mbsrtowcs(dst: *mut u32, src: *mut *const c_char, len: usize, ps: *mut c_void) -> usize; }
    with_locale(loc, || unsafe { mbsrtowcs(dst, src, len, ps) })
}
extern "C" fn w_mbtowc_l(pwc: *mut u32, s: *const c_char, n: usize, loc: *mut c_void) -> i32 {
    unsafe extern "C" { fn mbtowc(pwc: *mut u32, s: *const c_char, n: usize) -> i32; }
    with_locale(loc, || unsafe { mbtowc(pwc, s, n) })
}
extern "C" fn w_wcrtomb_l(s: *mut c_char, wc: u32, ps: *mut c_void, loc: *mut c_void) -> usize {
    unsafe extern "C" { fn wcrtomb(s: *mut c_char, wc: u32, ps: *mut c_void) -> usize; }
    with_locale(loc, || unsafe { wcrtomb(s, wc, ps) })
}
extern "C" fn w_wcsnrtombs_l(dst: *mut c_char, src: *mut *const u32, nwc: usize, len: usize, ps: *mut c_void, loc: *mut c_void) -> usize {
    unsafe extern "C" { fn wcsnrtombs(dst: *mut c_char, src: *mut *const u32, nwc: usize, len: usize, ps: *mut c_void) -> usize; }
    with_locale(loc, || unsafe { wcsnrtombs(dst, src, nwc, len, ps) })
}

#[repr(C)]
struct LinPass { name: *mut c_char, pass: *mut c_char, uid: u32, gid: u32, gecos: *mut c_char, dir: *mut c_char, shell: *mut c_char }
#[repr(C)]
struct MacPass {
    name: *mut c_char, pass: *mut c_char, uid: u32, gid: u32, change: i64, class: *mut c_char,
    gecos: *mut c_char, dir: *mut c_char, shell: *mut c_char, expire: i64,
}
unsafe impl Send for MacPass {}
fn mac_pass(p: *const LinPass) -> *mut MacPass {
    static SLOT: Mutex<Option<Box<MacPass>>> = Mutex::new(None);
    if p.is_null() { return std::ptr::null_mut(); }
    let src = unsafe { &*p };
    let mac = MacPass { name: src.name, pass: src.pass, uid: src.uid, gid: src.gid, change: 0, class: std::ptr::null_mut(), gecos: src.gecos, dir: src.dir, shell: src.shell, expire: 0 };
    let mut g = SLOT.lock().unwrap_or_else(|e| e.into_inner());
    *g = Some(Box::new(mac));
    g.as_mut().unwrap().as_mut() as *mut MacPass
}
extern "C" fn w_getpwnam(name: *const c_char) -> *mut MacPass {
    unsafe extern "C" { fn getpwnam(n: *const c_char) -> *const LinPass; }
    let p = unsafe { getpwnam(name) };
    if p.is_null() { abi::capture_errno(); }
    mac_pass(p)
}
extern "C" fn w_getpwuid(uid: u32) -> *mut MacPass {
    unsafe extern "C" { fn getpwuid(u: u32) -> *const LinPass; }
    let p = unsafe { getpwuid(uid) };
    if p.is_null() { abi::capture_errno(); }
    mac_pass(p)
}
extern "C" fn w_getgrgid(gid: u32) -> *mut c_void {
    unsafe extern "C" { fn getgrgid(g: u32) -> *mut c_void; }
    let p = unsafe { getgrgid(gid) };
    if p.is_null() { abi::capture_errno(); }
    p
}
extern "C" fn w_getgrnam(name: *const c_char) -> *mut c_void {
    unsafe extern "C" { fn getgrnam(n: *const c_char) -> *mut c_void; }
    let p = unsafe { getgrnam(name) };
    if p.is_null() { abi::capture_errno(); }
    p
}

// ---- Additional POSIX / BSD / Mach-O / Regex shims (exact macOS <-> Linux ABI translation)

static SYS_NERR_VAL: i32 = 135;

fn mac_at_fd(fd: i32) -> i32 {
    if fd == -2 { -100 } else { fd }
}
fn mac_at_flags(f: i32) -> i32 {
    let mut out = 0;
    if f & 0x0010 != 0 { out |= 0x0200; } // AT_EACCESS
    if f & 0x0020 != 0 { out |= 0x0100; } // AT_SYMLINK_NOFOLLOW
    if f & 0x0040 != 0 { out |= 0x0400; } // AT_SYMLINK_FOLLOW
    if f & 0x0080 != 0 { out |= 0x0200; } // AT_REMOVEDIR
    out
}

extern "C" fn w_fpclassifyd(x: f64) -> i32 {
    if x.is_nan() { 1 } else if x.is_infinite() { 2 } else if x == 0.0 { 3 } else if x.is_subnormal() { 4 } else { 5 }
}
extern "C" fn w_isfinited(x: f64) -> i32 {
    if x.is_finite() { 1 } else { 0 }
}
extern "C" fn w_maskrune_l(c: i32, f: u64, _loc: *mut c_void) -> u64 {
    w_maskrune(c, f)
}
extern "C" fn w_srget(fp: *mut c_void) -> i32 {
    extern "C" { fn fgetc(f: *mut c_void) -> i32; }
    unsafe { fgetc(fp) }
}
extern "C" fn w_ctermid_r(buf: *mut c_char) -> *mut c_char {
    extern "C" { fn ctermid(s: *mut c_char) -> *mut c_char; }
    if buf.is_null() { return std::ptr::null_mut(); }
    unsafe { ctermid(buf) }
}
unsafe extern "C" fn w_sscanf_l(s: *const c_char, _loc: *mut c_void, fmt: *const c_char, args: ...) -> i32 {
    unsafe extern "C" { fn vsscanf(s: *const c_char, fmt: *const c_char, ap: VaList) -> i32; }
    unsafe { vsscanf(s, fmt, args) }
}
unsafe extern "C" fn w_syslog_extsn(pri: i32, fmt: *const c_char, args: ...) {
    unsafe extern "C" { fn vsyslog(pri: i32, fmt: *const c_char, ap: VaList); }
    unsafe { vsyslog(pri, fmt, args) }
}
extern "C" fn w_fdopen_extsn(fd: i32, mode: *const c_char) -> *mut c_void {
    extern "C" { fn fdopen(fd: i32, mode: *const c_char) -> *mut c_void; }
    let r = unsafe { fdopen(fd, mode) };
    if r.is_null() { abi::capture_errno(); }
    r
}
extern "C" fn w_getgroups_extsn(n: i32, list: *mut u32) -> i32 {
    extern "C" { fn getgroups(n: i32, list: *mut u32) -> i32; }
    neg_i32(unsafe { getgroups(n, list) })
}
extern "C" fn w_getgrouplist(user: *const c_char, base_gid: i32, groups: *mut i32, ngroups: *mut i32) -> i32 {
    extern "C" { fn getgrouplist(user: *const c_char, group: u32, groups: *mut u32, ngroups: *mut i32) -> i32; }
    if user.is_null() || ngroups.is_null() { return -1; }
    unsafe { getgrouplist(user, base_gid as u32, groups as *mut u32, ngroups) }
}
extern "C" fn w_fgetpos(fp: *mut c_void, pos: *mut i64) -> i32 {
    extern "C" { fn ftello(f: *mut c_void) -> i64; }
    if fp.is_null() || pos.is_null() { return -1; }
    let off = unsafe { ftello(fp) };
    if off < 0 { abi::capture_errno(); return -1; }
    unsafe { *pos = off };
    0
}
extern "C" fn w_fsetpos(fp: *mut c_void, pos: *const i64) -> i32 {
    extern "C" { fn fseeko(f: *mut c_void, off: i64, whence: i32) -> i32; }
    if fp.is_null() || pos.is_null() { return -1; }
    neg_i32(unsafe { fseeko(fp, *pos, 0) })
}
extern "C" fn w_faccessat(dfd: i32, p: *const c_char, mode: i32, flags: i32) -> i32 {
    extern "C" { fn faccessat(d: i32, p: *const c_char, m: i32, f: i32) -> i32; }
    neg_i32(unsafe { faccessat(mac_at_fd(dfd), p, mode, mac_at_flags(flags)) })
}
extern "C" fn w_fchmodat(dfd: i32, p: *const c_char, mode: u32, flags: i32) -> i32 {
    extern "C" { fn fchmodat(d: i32, p: *const c_char, m: u32, f: i32) -> i32; }
    neg_i32(unsafe { fchmodat(mac_at_fd(dfd), p, mode, mac_at_flags(flags)) })
}
extern "C" fn w_fchownat(dfd: i32, p: *const c_char, uid: u32, gid: u32, flags: i32) -> i32 {
    extern "C" { fn fchownat(d: i32, p: *const c_char, u: u32, g: u32, f: i32) -> i32; }
    neg_i32(unsafe { fchownat(mac_at_fd(dfd), p, uid, gid, mac_at_flags(flags)) })
}
extern "C" fn w_linkat(fd1: i32, p1: *const c_char, fd2: i32, p2: *const c_char, flags: i32) -> i32 {
    extern "C" { fn linkat(d1: i32, p1: *const c_char, d2: i32, p2: *const c_char, f: i32) -> i32; }
    neg_i32(unsafe { linkat(mac_at_fd(fd1), p1, mac_at_fd(fd2), p2, mac_at_flags(flags)) })
}
pub(crate) extern "C" fn w_readlinkat(dfd: i32, p: *const c_char, buf: *mut c_char, sz: usize) -> isize {
    extern "C" { fn readlinkat(d: i32, p: *const c_char, b: *mut c_char, n: usize) -> isize; }
    neg_is(unsafe { readlinkat(mac_at_fd(dfd), p, buf, sz) })
}
extern "C" fn w_renameat(fd1: i32, p1: *const c_char, fd2: i32, p2: *const c_char) -> i32 {
    extern "C" { fn renameat(d1: i32, p1: *const c_char, d2: i32, p2: *const c_char) -> i32; }
    neg_i32(unsafe { renameat(mac_at_fd(fd1), p1, mac_at_fd(fd2), p2) })
}
extern "C" fn w_renamex_np(p1: *const c_char, p2: *const c_char, flags: u32) -> i32 {
    extern "C" { fn renameat2(d1: i32, p1: *const c_char, d2: i32, p2: *const c_char, flags: u32) -> i32; }
    let mut lf = 0u32;
    if flags & 0x0002 != 0 { lf |= 2; } // RENAME_SWAP -> RENAME_EXCHANGE
    if flags & 0x0004 != 0 { lf |= 1; } // RENAME_EXCL -> RENAME_NOREPLACE
    neg_i32(unsafe { renameat2(-100, p1, -100, p2, lf) })
}
extern "C" fn w_symlinkat(target: *const c_char, dfd: i32, linkpath: *const c_char) -> i32 {
    extern "C" { fn symlinkat(t: *const c_char, d: i32, l: *const c_char) -> i32; }
    neg_i32(unsafe { symlinkat(target, mac_at_fd(dfd), linkpath) })
}
extern "C" fn w_lchflags(_p: *const c_char, _flags: u32) -> i32 {
    0 // Linux filesystems do not use BSD UF_* file flags
}
extern "C" fn w_fcopyfile(from_fd: i32, to_fd: i32, _state: *mut c_void, flags: u32) -> i32 {
    if flags & 0x0004 != 0 || flags == 0 { // COPYFILE_DATA (or default)
        let mut buf = [0u8; 65536];
        loop {
            let n = unsafe { lin::read(from_fd, buf.as_mut_ptr(), buf.len()) };
            if n == 0 { break; }
            if n < 0 { abi::capture_errno(); return -1; }
            let mut off = 0usize;
            while off < n as usize {
                let w = unsafe { lin::write(to_fd, buf.as_ptr().add(off), n as usize - off) };
                if w < 0 { abi::capture_errno(); return -1; }
                off += w as usize;
            }
        }
    }
    0
}
extern "C" fn w_fpathconf(fd: i32, name: i32) -> i64 {
    extern "C" { fn fpathconf(fd: i32, name: i32) -> i64; }
    let ln = match name {
        1 => 0,  // _PC_LINK_MAX
        2 => 1,  // _PC_MAX_CANON
        3 => 2,  // _PC_MAX_INPUT
        4 => 3,  // _PC_NAME_MAX
        5 => 4,  // _PC_PATH_MAX
        6 => 5,  // _PC_PIPE_BUF
        7 => 6,  // _PC_CHOWN_RESTRICTED
        8 => 7,  // _PC_NO_TRUNC
        9 => 8,  // _PC_VDISABLE
        20 => 19, // _PC_CASE_SENSITIVE (Linux returns -1/1; report 1 for Linux FS)
        _ => name.saturating_sub(1),
    };
    if name == 20 { return 1; }
    let r = unsafe { fpathconf(fd, ln) };
    if r < 0 { abi::capture_errno(); }
    r
}
extern "C" fn w_sem_open(name: *const c_char, oflag: i32, mode: u32, val: u32) -> *mut c_void {
    extern "C" { fn sem_open(n: *const c_char, oflag: i32, ...) -> *mut c_void; }
    let lf = abi::mac_open_to_linux(oflag);
    let r = if (oflag & 0x0200) != 0 {
        unsafe { sem_open(name, lf, mode, val) }
    } else {
        unsafe { sem_open(name, lf) }
    };
    if r == (-1isize as *mut c_void) { abi::capture_errno(); }
    r
}
extern "C" fn w_getpwent() -> *mut MacPass {
    unsafe extern "C" { fn getpwent() -> *const LinPass; }
    let p = unsafe { getpwent() };
    if p.is_null() { abi::capture_errno(); }
    mac_pass(p)
}
extern "C" fn w_getpwnam_r(name: *const c_char, pwd: *mut MacPass, buf: *mut c_char, buflen: usize, res: *mut *mut MacPass) -> i32 {
    unsafe extern "C" { fn getpwnam_r(n: *const c_char, p: *mut LinPass, b: *mut c_char, l: usize, r: *mut *mut LinPass) -> i32; }
    if pwd.is_null() || res.is_null() { return 22; }
    let mut lp = LinPass { name: std::ptr::null_mut(), pass: std::ptr::null_mut(), uid: 0, gid: 0, gecos: std::ptr::null_mut(), dir: std::ptr::null_mut(), shell: std::ptr::null_mut() };
    let mut lr: *mut LinPass = std::ptr::null_mut();
    let rc = unsafe { getpwnam_r(name, &mut lp, buf, buflen, &mut lr) };
    if rc == 0 && !lr.is_null() {
        unsafe {
            *pwd = MacPass { name: lp.name, pass: lp.pass, uid: lp.uid, gid: lp.gid, change: 0, class: std::ptr::null_mut(), gecos: lp.gecos, dir: lp.dir, shell: lp.shell, expire: 0 };
            *res = pwd;
        }
    } else {
        unsafe { *res = std::ptr::null_mut(); }
    }
    rc
}
extern "C" fn w_getpwuid_r(uid: u32, pwd: *mut MacPass, buf: *mut c_char, buflen: usize, res: *mut *mut MacPass) -> i32 {
    unsafe extern "C" { fn getpwuid_r(u: u32, p: *mut LinPass, b: *mut c_char, l: usize, r: *mut *mut LinPass) -> i32; }
    if pwd.is_null() || res.is_null() { return 22; }
    let mut lp = LinPass { name: std::ptr::null_mut(), pass: std::ptr::null_mut(), uid: 0, gid: 0, gecos: std::ptr::null_mut(), dir: std::ptr::null_mut(), shell: std::ptr::null_mut() };
    let mut lr: *mut LinPass = std::ptr::null_mut();
    let rc = unsafe { getpwuid_r(uid, &mut lp, buf, buflen, &mut lr) };
    if rc == 0 && !lr.is_null() {
        unsafe {
            *pwd = MacPass { name: lp.name, pass: lp.pass, uid: lp.uid, gid: lp.gid, change: 0, class: std::ptr::null_mut(), gecos: lp.gecos, dir: lp.dir, shell: lp.shell, expire: 0 };
            *res = pwd;
        }
    } else {
        unsafe { *res = std::ptr::null_mut(); }
    }
    rc
}
extern "C" fn w_rewinddir(d: *mut c_void) {
    extern "C" { fn rewinddir(d: *mut c_void); }
    if !d.is_null() { unsafe { rewinddir(d) }; }
}
extern "C" fn w_readdir_r(d: *mut c_void, entry: *mut u8, result: *mut *mut u8) -> i32 {
    if d.is_null() || entry.is_null() || result.is_null() { return 22; }
    let p = w_readdir(d);
    if p.is_null() {
        unsafe { *result = std::ptr::null_mut(); }
        return 0;
    }
    unsafe {
        std::ptr::copy_nonoverlapping(p, entry, abi::MAC_DIRENT_SIZE);
        *result = entry;
    }
    0
}
extern "C" fn w_getrusage(who: i32, usage: *mut u8) -> i32 {
    extern "C" { fn getrusage(w: i32, u: *mut u8) -> i32; }
    neg_i32(unsafe { getrusage(who, usage) })
}
extern "C" fn w_wait3(status: *mut i32, opts: i32, rusage: *mut u8) -> i32 {
    extern "C" { fn wait3(s: *mut i32, o: i32, r: *mut u8) -> i32; }
    neg_i32(unsafe { wait3(status, opts, rusage) })
}
extern "C" fn w_wait4(pid: i32, status: *mut i32, opts: i32, rusage: *mut u8) -> i32 {
    extern "C" { fn wait4(p: i32, s: *mut i32, o: i32, r: *mut u8) -> i32; }
    neg_i32(unsafe { wait4(pid, status, opts, rusage) })
}
extern "C" fn w_getitimer(which: i32, val: *mut u8) -> i32 {
    extern "C" { fn getitimer(w: i32, v: *mut u8) -> i32; }
    neg_i32(unsafe { getitimer(which, val) })
}
extern "C" fn w_setitimer(which: i32, new: *const u8, old: *mut u8) -> i32 {
    extern "C" { fn setitimer(w: i32, n: *const u8, o: *mut u8) -> i32; }
    neg_i32(unsafe { setitimer(which, new, old) })
}
extern "C" fn w_sigwait(set: *const u32, sig: *mut i32) -> i32 {
    extern "C" { fn sigwait(set: *const u8, sig: *mut i32) -> i32; }
    if set.is_null() || sig.is_null() { return 22; }
    let mut lset = [0u8; 128];
    let mask = unsafe { *set };
    for s in 1..32u32 {
        if (mask & (1u32 << (s - 1))) != 0 {
            let ls = match s {
                10 => 7,  // SIGBUS
                12 => 31, // SIGSYS
                16 => 23, // SIGURG
                17 => 19, // SIGSTOP
                18 => 20, // SIGTSTP
                19 => 18, // SIGCONT
                20 => 17, // SIGCHLD
                23 => 29, // SIGIO
                30 => 10, // SIGUSR1
                31 => 12, // SIGUSR2
                x => x,
            };
            let idx = (ls - 1) as usize;
            lset[idx / 8] |= 1u8 << (idx % 8);
        }
    }
    unsafe { sigwait(lset.as_ptr(), sig) }
}
extern "C" fn w_sendfile(fd: i32, s: i32, offset: i64, len: *mut i64, _hdtr: *mut c_void, _flags: i32) -> i32 {
    extern "C" { fn sendfile(out_fd: i32, in_fd: i32, off: *mut i64, count: usize) -> isize; }
    if len.is_null() { return -1; }
    let mut off = offset;
    let req = unsafe { *len };
    let want = if req <= 0 { usize::MAX / 2 } else { req as usize };
    let mut total: i64 = 0;
    while (total as usize) < want {
        let chunk = (want - total as usize).min(0x4000_0000);
        let n = unsafe { sendfile(s, fd, &mut off, chunk) };
        if n < 0 {
            unsafe { *len = total };
            abi::capture_errno();
            return -1;
        }
        if n == 0 { break; }
        total += n as i64;
    }
    unsafe { *len = total };
    0
}
extern "C" fn w_proc_pid_rusage(pid: i32, _flavor: i32, buf: *mut u8) -> i32 {
    if buf.is_null() { return -1; }
    // rusage_info_v4 is 296 bytes; zero and fill real resident memory & user/sys ns from /proc
    unsafe { std::ptr::write_bytes(buf, 0, 296) };
    let p = if pid <= 0 { "self".to_string() } else { pid.to_string() };
    if let Ok(st) = std::fs::read_to_string(format!("/proc/{p}/statm")) {
        let pages: u64 = st.split_whitespace().nth(1).and_then(|s| s.parse().ok()).unwrap_or(0);
        let rss = pages * 4096;
        // ri_phys_footprint at offset 72, ri_resident_size at offset 64
        unsafe {
            (buf.add(64) as *mut u64).write_unaligned(rss);
            (buf.add(72) as *mut u64).write_unaligned(rss);
        }
    }
    0
}
extern "C" fn w_malloc_zone_statistics(_zone: *mut c_void, stats: *mut usize) {
    if stats.is_null() { return; }
    unsafe {
        *stats.add(0) = 0; // blocks_in_use
        *stats.add(1) = 0; // size_in_use
        *stats.add(2) = 0; // max_size_in_use
        *stats.add(3) = 0; // size_allocated
    }
}

// POSIX regex_t: macOS regex_t is 32 bytes { re_magic: i32, re_nsub: usize, re_endp: *const c_char, re_g: *mut c_void }
// Linux glibc regex_t is 64 bytes -> allocate Linux regex_t on heap and store in re_g!
#[repr(C)]
struct MacRegexT {
    re_magic: i32,
    re_nsub: usize,
    re_endp: *const c_char,
    re_g: *mut c_void,
}
extern "C" fn w_regcomp(preg: *mut MacRegexT, pat: *const c_char, cflags: i32) -> i32 {
    extern "C" { fn regcomp(p: *mut u8, pat: *const c_char, cf: i32) -> i32; }
    if preg.is_null() || pat.is_null() { return 14; }
    let lin_re = Box::into_raw(Box::new([0u8; 64])) as *mut u8;
    let mut lf = 0;
    if cflags & 0x0001 != 0 { lf |= 1; } // REG_EXTENDED
    if cflags & 0x0002 != 0 { lf |= 2; } // REG_ICASE
    if cflags & 0x0004 != 0 { lf |= 8; } // REG_NOSUB
    if cflags & 0x0008 != 0 { lf |= 4; } // REG_NEWLINE
    let rc = unsafe { regcomp(lin_re, pat, lf) };
    if rc != 0 {
        unsafe { drop(Box::from_raw(lin_re as *mut [u8; 64])) };
        return rc;
    }
    let nsub = unsafe { *(lin_re.add(48) as *const usize) }; // glibc re_nsub offset = 48
    unsafe {
        (*preg).re_magic = 0x12345678;
        (*preg).re_nsub = nsub;
        (*preg).re_endp = std::ptr::null();
        (*preg).re_g = lin_re as *mut c_void;
    }
    0
}
extern "C" fn w_regexec(preg: *const MacRegexT, s: *const c_char, nmatch: usize, pmatch: *mut i64, eflags: i32) -> i32 {
    extern "C" { fn regexec(p: *const u8, s: *const c_char, nm: usize, pm: *mut i32, ef: i32) -> i32; }
    if preg.is_null() || s.is_null() { return 1; }
    let lin_re = unsafe { (*preg).re_g as *const u8 };
    if lin_re.is_null() { return 1; }
    let mut lf = 0;
    if eflags & 0x0001 != 0 { lf |= 1; } // REG_NOTBOL
    if eflags & 0x0002 != 0 { lf |= 2; } // REG_NOTEOL
    // macOS regmatch_t is { i64 rm_so, i64 rm_eo }, glibc is { i32 rm_so, i32 rm_eo }!
    let mut lmatch = vec![0i32; nmatch * 2];
    let rc = unsafe { regexec(lin_re, s, nmatch, if nmatch > 0 { lmatch.as_mut_ptr() } else { std::ptr::null_mut() }, lf) };
    if rc == 0 && !pmatch.is_null() {
        for i in 0..nmatch {
            unsafe {
                *pmatch.add(i * 2) = lmatch[i * 2] as i64;
                *pmatch.add(i * 2 + 1) = lmatch[i * 2 + 1] as i64;
            }
        }
    }
    rc
}
extern "C" fn w_regfree(preg: *mut MacRegexT) {
    extern "C" { fn regfree(p: *mut u8); }
    if preg.is_null() { return; }
    let lin_re = unsafe { (*preg).re_g as *mut u8 };
    if !lin_re.is_null() {
        unsafe {
            regfree(lin_re);
            drop(Box::from_raw(lin_re as *mut [u8; 64]));
            (*preg).re_g = std::ptr::null_mut();
        }
    }
}
extern "C" fn w_regerror(errcode: i32, preg: *const MacRegexT, errbuf: *mut c_char, errbuf_size: usize) -> usize {
    extern "C" { fn regerror(e: i32, p: *const u8, b: *mut c_char, sz: usize) -> usize; }
    let lin_re = if preg.is_null() { std::ptr::null() } else { unsafe { (*preg).re_g as *const u8 } };
    unsafe { regerror(errcode, lin_re, errbuf, errbuf_size) }
}

// POSIX glob$INODE64 / globfree: macOS glob_t has gl_pathc(0), gl_matchc(8), gl_offs(16), gl_flags(24), gl_pathv(32)
// Linux glibc glob_t has gl_pathc(0), gl_pathv(8), gl_offs(16), gl_flags(24)
#[repr(C)]
struct MacGlobT {
    gl_pathc: usize,
    gl_matchc: i32,
    gl_offs: usize,
    gl_flags: i32,
    gl_pathv: *mut *mut c_char,
}
#[repr(C)]
struct LinGlobT {
    gl_pathc: usize,
    gl_pathv: *mut *mut c_char,
    gl_offs: usize,
    gl_flags: i32,
    pad: [usize; 5],
}
extern "C" fn w_glob(pat: *const c_char, flags: i32, errfunc: *const c_void, pglob: *mut MacGlobT) -> i32 {
    extern "C" { fn glob(pat: *const c_char, flags: i32, ef: *const c_void, pg: *mut LinGlobT) -> i32; }
    if pat.is_null() || pglob.is_null() { return 2; }
    let mut lg = LinGlobT { gl_pathc: 0, gl_pathv: std::ptr::null_mut(), gl_offs: 0, gl_flags: 0, pad: [0; 5] };
    let mut lf = 0;
    if flags & 0x0001 != 0 { lf |= 0x0020; } // GLOB_APPEND
    if flags & 0x0002 != 0 { lf |= 0x0008; } // GLOB_DOOFFS
    if flags & 0x0004 != 0 { lf |= 0x0001; } // GLOB_ERR
    if flags & 0x0008 != 0 { lf |= 0x0002; } // GLOB_MARK
    if flags & 0x0010 != 0 { lf |= 0x0010; } // GLOB_NOCHECK
    if flags & 0x0020 != 0 { lf |= 0x0004; } // GLOB_NOSORT
    if flags & 0x1000 != 0 { lf |= 0x0040; } // GLOB_NOESCAPE
    if flags & 0x0800 != 0 { lf |= 0x1000; } // GLOB_TILDE
    if flags & 0x0080 != 0 { lf |= 0x0400; } // GLOB_BRACE
    let rc = unsafe { glob(pat, lf, errfunc, &mut lg) };
    unsafe {
        (*pglob).gl_pathc = lg.gl_pathc;
        (*pglob).gl_matchc = lg.gl_pathc as i32;
        (*pglob).gl_offs = lg.gl_offs;
        (*pglob).gl_flags = lg.gl_flags;
        (*pglob).gl_pathv = lg.gl_pathv;
    }
    rc
}
extern "C" fn w_globfree(pglob: *mut MacGlobT) {
    extern "C" { fn globfree(pg: *mut LinGlobT); }
    if pglob.is_null() { return; }
    let mut lg = unsafe {
        LinGlobT { gl_pathc: (*pglob).gl_pathc, gl_pathv: (*pglob).gl_pathv, gl_offs: (*pglob).gl_offs, gl_flags: (*pglob).gl_flags, pad: [0; 5] }
    };
    unsafe {
        globfree(&mut lg);
        (*pglob).gl_pathv = std::ptr::null_mut();
        (*pglob).gl_pathc = 0;
    }
}

// Mach-O <mach-o/swap.h> byte-swapping functions (target_byte_order: 1=LittleEndian, 2=BigEndian)
fn swap_u32s(ptr: *mut u32, count: usize) {
    if ptr.is_null() { return; }
    for i in 0..count {
        unsafe { *ptr.add(i) = (*ptr.add(i)).swap_bytes(); }
    }
}
extern "C" fn w_swap_fat_header(fh: *mut u32, _order: i32) { swap_u32s(fh, 2); }
extern "C" fn w_swap_fat_arch(fa: *mut u32, n: u32, _order: i32) { swap_u32s(fa, n as usize * 5); }
extern "C" fn w_swap_mach_header(mh: *mut u32, _order: i32) { swap_u32s(mh, 7); }
extern "C" fn w_swap_mach_header_64(mh: *mut u32, _order: i32) { swap_u32s(mh, 8); }
extern "C" fn w_swap_load_command(lc: *mut u32, _order: i32) { swap_u32s(lc, 2); }
extern "C" fn w_swap_symtab_command(sc: *mut u32, _order: i32) { swap_u32s(sc, 6); }
extern "C" fn w_swap_linkedit_data_command(ld: *mut u32, _order: i32) { swap_u32s(ld, 4); }
extern "C" fn w_swap_segment_command(sc: *mut u8, _order: i32) {
    if sc.is_null() { return; }
    swap_u32s(sc as *mut u32, 2); // cmd, cmdsize
    swap_u32s(unsafe { sc.add(24) } as *mut u32, 8); // vmaddr..flags
}
extern "C" fn w_swap_segment_command_64(sc: *mut u8, _order: i32) {
    if sc.is_null() { return; }
    swap_u32s(sc as *mut u32, 2); // cmd, cmdsize
    for i in 0..4 {
        let p = unsafe { sc.add(24 + i * 8) as *mut u64 };
        unsafe { *p = (*p).swap_bytes(); }
    }
    swap_u32s(unsafe { sc.add(56) } as *mut u32, 4); // maxprot, initprot, nsects, flags
}

fn more(name: &str) -> Option<u64> {
    Some(match name {
        "___cxa_guard_acquire" => fp(cxa_guard_acquire as *const ()),
        "___cxa_guard_release" => fp(cxa_guard_release as *const ()),
        "___cxa_guard_abort" => fp(cxa_guard_abort as *const ()),
        "___cxa_pure_virtual" => fp(cxa_pure_virtual as *const ()),
        "___fpclassifyf" => fp(w_fpclassifyf as *const ()),
        "___fpclassifyd" => fp(w_fpclassifyd as *const ()),
        "___isfinited" => fp(w_isfinited as *const ()),
        "___maskrune_l" => fp(w_maskrune_l as *const ()),
        "___srget" => fp(w_srget as *const ()),
        "_ctermid_r" => fp(w_ctermid_r as *const ()),
        "_sscanf_l" => fp(w_sscanf_l as *const ()),
        "_syslog$DARWIN_EXTSN" => fp(w_syslog_extsn as *const ()),
        "_fdopen$DARWIN_EXTSN" => fp(w_fdopen_extsn as *const ()),
        "_getgroups$DARWIN_EXTSN" => fp(w_getgroups_extsn as *const ()),
        "_getgrouplist" => fp(w_getgrouplist as *const ()),
        "_fgetpos" => fp(w_fgetpos as *const ()),
        "_fsetpos" => fp(w_fsetpos as *const ()),
        "_faccessat" => fp(w_faccessat as *const ()),
        "_fchmodat" => fp(w_fchmodat as *const ()),
        "_fchownat" => fp(w_fchownat as *const ()),
        "_linkat" => fp(w_linkat as *const ()),
        "_readlinkat" => fp(w_readlinkat as *const ()),
        "_renameat" => fp(w_renameat as *const ()),
        "_renamex_np" => fp(w_renamex_np as *const ()),
        "_symlinkat" => fp(w_symlinkat as *const ()),
        "_lchflags" => fp(w_lchflags as *const ()),
        "_fcopyfile" => fp(w_fcopyfile as *const ()),
        "_fpathconf" => fp(w_fpathconf as *const ()),
        "_sem_open" => fp(w_sem_open as *const ()),
        "_getpwent" => fp(w_getpwent as *const ()),
        "_getpwnam_r" => fp(w_getpwnam_r as *const ()),
        "_getpwuid_r" => fp(w_getpwuid_r as *const ()),
        "_rewinddir$INODE64" => fp(w_rewinddir as *const ()),
        "_readdir_r$INODE64" => fp(w_readdir_r as *const ()),
        "_getrusage" => fp(w_getrusage as *const ()),
        "_wait3" => fp(w_wait3 as *const ()),
        "_wait4" => fp(w_wait4 as *const ()),
        "_getitimer" => fp(w_getitimer as *const ()),
        "_setitimer" => fp(w_setitimer as *const ()),
        "_sigwait" => fp(w_sigwait as *const ()),
        "_sendfile" => fp(w_sendfile as *const ()),
        "_proc_pid_rusage" => fp(w_proc_pid_rusage as *const ()),
        "_malloc_zone_statistics" => fp(w_malloc_zone_statistics as *const ()),
        "_sys_nerr" => &SYS_NERR_VAL as *const i32 as u64,
        "_regcomp" => fp(w_regcomp as *const ()),
        "_regexec" => fp(w_regexec as *const ()),
        "_regfree" => fp(w_regfree as *const ()),
        "_regerror" => fp(w_regerror as *const ()),
        "_glob$INODE64" => fp(w_glob as *const ()),
        "_globfree" => fp(w_globfree as *const ()),
        "_swap_fat_header" => fp(w_swap_fat_header as *const ()),
        "_swap_fat_arch" => fp(w_swap_fat_arch as *const ()),
        "_swap_mach_header" => fp(w_swap_mach_header as *const ()),
        "_swap_mach_header_64" => fp(w_swap_mach_header_64 as *const ()),
        "_swap_load_command" => fp(w_swap_load_command as *const ()),
        "_swap_symtab_command" => fp(w_swap_symtab_command as *const ()),
        "_swap_linkedit_data_command" => fp(w_swap_linkedit_data_command as *const ()),
        "_swap_segment_command" => fp(w_swap_segment_command as *const ()),
        "_swap_segment_command_64" => fp(w_swap_segment_command_64 as *const ()),
        "_uuid_copy" => fp(w_uuid_copy as *const ()),
        "_uuid_clear" => fp(w_uuid_clear as *const ()),
        "_uuid_compare" => fp(w_uuid_compare as *const ()),
        "_uuid_is_null" => fp(w_uuid_is_null as *const ()),
        "_uuid_parse" => fp(w_uuid_parse as *const ()),
        "_uuid_unparse" => fp(w_uuid_unparse_upper as *const ()),
        "_uuid_unparse_upper" => fp(w_uuid_unparse_upper as *const ()),
        "_uuid_unparse_lower" => fp(w_uuid_unparse_lower as *const ()),
        "_uuid_generate" | "_uuid_generate_random" | "_uuid_generate_time" => {
            fp(w_uuid_generate as *const ())
        }
        "___darwin_check_fd_set_overflow" => fp(w_fd_overflow as *const ()),
        "__dirhelper" => fp(w_dirhelper as *const ()),
        "__res" => RES_STATE.as_ptr() as u64,
        "__xpc_type_dictionary" => &XPC_DICT as *const u64 as u64,
        "__xpc_type_endpoint" => &XPC_ENDPOINT as *const u64 as u64,
        "_in6addr_any" => IN6_ANY.as_ptr() as u64,
        "_in6addr_loopback" => IN6_LOOP.as_ptr() as u64,
        "_atexit" => fp(w_atexit as *const ()),
        "_bzero" => fp(w_bzero as *const ()),
        "_chown" => fp(w_chown as *const ()),
        "_csr_get_active_config" => fp(w_csr as *const ()),
        "_ctime" => fp(w_ctime as *const ()),
        "_difftime" => fp(w_difftime as *const ()),
        "_dirfd" => fp(w_dirfd as *const ()),
        "_fgetln" => fp(w_fgetln as *const ()),
        "_fscanf" => fp(w_fscanf as *const ()),
        "_ftok" => fp(w_ftok as *const ()),
        "_getgrgid" => fp(w_getgrgid as *const ()),
        "_getgrnam" => fp(w_getgrnam as *const ()),
        "_getlogin" => fp(w_getlogin as *const ()),
        "_getpeereid" => fp(w_getpeereid as *const ()),
        "_getpriority" => fp(w_getpriority as *const ()),
        "_getprogname" => fp(w_getprogname as *const ()),
        "_getpwnam" => fp(w_getpwnam as *const ()),
        "_getpwuid" => fp(w_getpwuid as *const ()),
        "_link" => fp(w_link as *const ()),
        "_mbrlen_l" => fp(w_mbrlen_l as *const ()),
        "_mbrtowc_l" => fp(w_mbrtowc_l as *const ()),
        "_mbsnrtowcs_l" => fp(w_mbsnrtowcs_l as *const ()),
        "_mbsrtowcs_l" => fp(w_mbsrtowcs_l as *const ()),
        "_mbtowc_l" => fp(w_mbtowc_l as *const ()),
        "_mstats" => fp(w_mstats as *const ()),
        "_notify_register_dispatch" => fp(w_notify_reg_dispatch as *const ()),
        "_posix_madvise" => fp(w_posix_madvise as *const ()),
        "_pthread_attr_setschedpolicy" => fp(w_setschedpolicy as *const ()),
        "_pthread_attr_setscope" => fp(w_setscope as *const ()),
        "_pthread_main_np" => fp(w_pthread_main_np as *const ()),
        "_pthread_stack_frame_decode_np" => fp(w_stack_decode as *const ()),
        "_rand_r" => fp(w_rand_r as *const ()),
        "_sandbox_check" => fp(w_sandbox_check as *const ()),
        "_sandbox_create_params" => fp(w_sandbox_create_params as *const ()),
        "_sandbox_set_param" => fp(w_sandbox_set_param as *const ()),
        "_sandbox_free_params" => fp(w_sandbox_free_params as *const ()),
        "_sandbox_compile_string" => fp(w_sandbox_compile_string as *const ()),
        "_sandbox_free_profile" => fp(w_sandbox_free_profile as *const ()),
        "_sandbox_apply" => fp(w_sandbox_apply as *const ()),
        "_sandbox_init" => fp(w_sandbox_init as *const ()),
        "_sandbox_init_with_parameters" => fp(w_sandbox_init_with_params as *const ()),
        "_sandbox_free_error" => fp(w_sandbox_free_error as *const ()),
        "_sandbox_extension_consume" => fp(w_sandbox_consume as *const ()),
        "_sandbox_extension_release" => fp(w_sandbox_release as *const ()),
        "_semaphore_create" => fp(w_sem_create as *const ()),
        "_semaphore_destroy" => fp(w_sem_destroy as *const ()),
        "_semaphore_signal" => fp(w_sem_signal as *const ()),
        "_semaphore_signal_all" => fp(w_sem_signal_all as *const ()),
        "_semaphore_wait" => fp(w_sem_wait as *const ()),
        "_semaphore_timedwait" => fp(w_sem_timedwait as *const ()),
        "_thread_terminate" => fp(w_thread_terminate as *const ()),
        "_clock_alarm" => fp(w_clock_alarm as *const ()),
        "_qsort_r" => fp(w_qsort_r as *const ()),
        "_OSAtomicEnqueue" => fp(w_os_atomic_enqueue as *const ()),
        "_OSAtomicDequeue" => fp(w_os_atomic_dequeue as *const ()),
        "_OSMemoryBarrier" => fp(w_os_memory_barrier as *const ()),
        "_OSAtomicAdd32" | "_OSAtomicAdd32Barrier" => fp(w_os_atomic_add32 as *const ()),
        "_OSAtomicAdd64" | "_OSAtomicAdd64Barrier" => fp(w_os_atomic_add64 as *const ()),
        "_OSAtomicIncrement32" | "_OSAtomicIncrement32Barrier" => fp(w_os_atomic_inc32 as *const ()),
        "_OSAtomicDecrement32" | "_OSAtomicDecrement32Barrier" => fp(w_os_atomic_dec32 as *const ()),
        "_OSAtomicIncrement64" | "_OSAtomicIncrement64Barrier" => fp(w_os_atomic_inc64 as *const ()),
        "_OSAtomicDecrement64" | "_OSAtomicDecrement64Barrier" => fp(w_os_atomic_dec64 as *const ()),
        "_OSAtomicCompareAndSwap32" | "_OSAtomicCompareAndSwap32Barrier" | "_OSAtomicCompareAndSwapInt" | "_OSAtomicCompareAndSwapIntBarrier" => fp(w_os_atomic_cas32 as *const ()),
        "_OSAtomicCompareAndSwap64" | "_OSAtomicCompareAndSwap64Barrier" | "_OSAtomicCompareAndSwapLong" | "_OSAtomicCompareAndSwapLongBarrier" => fp(w_os_atomic_cas64 as *const ()),
        "_OSAtomicCompareAndSwapPtr" | "_OSAtomicCompareAndSwapPtrBarrier" => fp(w_os_atomic_cas_ptr as *const ()),
        "_OSAtomicOr32" | "_OSAtomicOr32Barrier" => fp(w_os_atomic_or32 as *const ()),
        "_OSAtomicOr32Orig" | "_OSAtomicOr32OrigBarrier" => fp(w_os_atomic_or32_orig as *const ()),
        "_OSAtomicAnd32" | "_OSAtomicAnd32Barrier" => fp(w_os_atomic_and32 as *const ()),
        "_OSAtomicAnd32Orig" | "_OSAtomicAnd32OrigBarrier" => fp(w_os_atomic_and32_orig as *const ()),
        "_OSAtomicXor32" | "_OSAtomicXor32Barrier" => fp(w_os_atomic_xor32 as *const ()),
        "_OSAtomicXor32Orig" | "_OSAtomicXor32OrigBarrier" => fp(w_os_atomic_xor32_orig as *const ()),
        "_OSAtomicTestAndSet" | "_OSAtomicTestAndSetBarrier" => fp(w_os_atomic_test_and_set as *const ()),
        "_OSAtomicTestAndClear" | "_OSAtomicTestAndClearBarrier" => fp(w_os_atomic_test_and_clear as *const ()),
        "_timingsafe_bcmp" => fp(w_timingsafe_bcmp as *const ()),
        "_pthread_get_qos_class_np" => fp(w_pthread_get_qos_class_np as *const ()),
        "_malloc_destroy_zone" => fp(w_malloc_destroy_zone as *const ()),
        "_proc_listchildpids" => fp(w_proc_listchildpids as *const ()),
        "_sysdir_start_search_path_enumeration" => fp(w_sysdir_start as *const ()),
        "_sysdir_get_next_search_path_enumeration" => fp(w_sysdir_next as *const ()),
        "_copyfile_state_alloc" => fp(w_copyfile_state_alloc as *const ()),
        "_copyfile_state_free" => fp(w_copyfile_state_free as *const ()),
        "_copyfile_state_get" => fp(w_copyfile_state_get as *const ()),
        "_copyfile_state_set" => fp(w_copyfile_state_set as *const ()),
        "____mb_cur_max" => fp(w_mb_cur_max as *const ()),
        "_getsectdatafromheader" | "_getsectdatafromheader_64" => fp(w_getsectdatafromheader_64 as *const ()),
        "_exception_raise" | "_exception_raise_state" | "_exception_raise_state_identity" => fp(w_exception_raise_noop as *const ()),
        "_swprintf" => fp(w_swprintf as *const ()),
        "_symlink" => fp(w_symlink as *const ()),
        "_task_self_trap" => fp(w_task_self_trap as *const ()),
        "_thread_resume" => fp(w_thread_resume as *const ()),
        "_thread_suspend" => fp(w_thread_suspend as *const ()),
        "_truncate" => fp(w_truncate as *const ()),
        "_utime" => fp(w_utime as *const ()),
        "_asprintf" => fp(w_asprintf as *const ()),
        "_vasprintf" => fp(w_vasprintf as *const ()),
        "_vm_protect" => fp(w_vm_protect as *const ()),
        "_vm_region_64" => fp(w_vm_region_64 as *const ()),
        "_vswprintf" => fp(w_vswprintf as *const ()),
        "_wcrtomb_l" => fp(w_wcrtomb_l as *const ()),
        "_wcsnrtombs_l" => fp(w_wcsnrtombs_l as *const ()),
        "_xpc_dictionary_create" => fp(xpc_dict_create as *const ()),
        "_xpc_dictionary_get_value" => fp(xpc_dict_get as *const ()),
        "_xpc_dictionary_set_string" => fp(xpc_dict_set_string as *const ()),
        "_xpc_get_type" => fp(xpc_get_type as *const ()),
        "_xpc_pipe_create_from_port" => fp(xpc_pipe_create as *const ()),
        "_xpc_pipe_routine" => fp(xpc_pipe_routine as *const ()),
        "_launch_data_alloc" => fp(launch_alloc as *const ()),
        "_launch_data_dict_insert" => fp(launch_insert as *const ()),
        "_launch_data_dict_lookup" => fp(launch_lookup as *const ()),
        "_launch_data_free" => fp(launch_free as *const ()),
        "_launch_data_get_errno" => fp(launch_errno as *const ()),
        "_launch_data_get_integer" => fp(launch_int as *const ()),
        "_launch_data_get_type" => fp(launch_type as *const ()),
        "_launch_data_new_string" => fp(launch_new_string as *const ()),
        "_launch_msg" => fp(launch_msg as *const ()),
        _ => return None,
    })
}

extern "C" fn w_strnstr(hay: *const c_char, needle: *const c_char, len: usize) -> *const c_char {
    if hay.is_null() || needle.is_null() {
        return std::ptr::null();
    }
    let n = unsafe { CStr::from_ptr(needle) }.to_bytes();
    if n.is_empty() {
        return hay;
    }
    let hb = unsafe { std::slice::from_raw_parts(hay as *const u8, len) };
    let hlen = hb.iter().position(|&b| b == 0).unwrap_or(len);
    if n.len() > hlen {
        return std::ptr::null();
    }
    for i in 0..=(hlen - n.len()) {
        if &hb[i..i + n.len()] == n {
            return unsafe { hay.add(i) };
        }
    }
    std::ptr::null()
}

#[repr(C)]
struct LlDivT {
    quot: i64,
    rem: i64,
}
extern "C" fn w_lldiv(num: i64, denom: i64) -> LlDivT {
    if denom == 0 {
        LlDivT { quot: 0, rem: 0 }
    } else {
        LlDivT { quot: num / denom, rem: num % denom }
    }
}

extern "C" fn w_lchmod(path: *const c_char, mode: u32) -> i32 {
    neg_i32(unsafe { lin::chmod(path, mode) })
}

extern "C" fn w_lutimes(path: *const c_char, tv: *const c_void) -> i32 {
    extern "C" { fn lutimes(p: *const c_char, tv: *const c_void) -> i32; }
    neg_i32(unsafe { lutimes(path, tv) })
}

extern "C" fn w_renameatx_np(fromfd: i32, from: *const c_char, tofd: i32, to: *const c_char, _flags: u32) -> i32 {
    extern "C" { fn renameat(olddirfd: i32, oldpath: *const c_char, newdirfd: i32, newpath: *const c_char) -> i32; }
    neg_i32(unsafe { renameat(fromfd, from, tofd, to) })
}

extern "C" fn w_assert_rtn(func: *const c_char, file: *const c_char, line: i32, expr: *const c_char) -> ! {
    let f = if func.is_null() { "?" } else { unsafe { CStr::from_ptr(func) }.to_str().unwrap_or("?") };
    let fl = if file.is_null() { "?" } else { unsafe { CStr::from_ptr(file) }.to_str().unwrap_or("?") };
    let e = if expr.is_null() { "?" } else { unsafe { CStr::from_ptr(expr) }.to_str().unwrap_or("?") };
    eprintln!("Assertion failed: ({e}), function {f}, file {fl}, line {line}.");
    std::process::abort()
}

extern "C" fn w_os_log_error_impl(_dso: *const c_void, _log: *const c_void, _ty: u8, fmt: *const c_char, _buf: *const u8, _sz: u32) {
    if std::env::var_os("OBUNTU_MAC_OSLOG").is_some() && !fmt.is_null() {
        let s = unsafe { CStr::from_ptr(fmt) }.to_string_lossy();
        eprintln!("[os_log error] {s}");
    }
}

extern "C" fn w_sigaltstack(ss: *const c_void, old_ss: *mut c_void) -> i32 {
    extern "C" { fn sigaltstack(ss: *const LinuxStackT, old_ss: *mut LinuxStackT) -> i32; }
    let mut lnew = LinuxStackT { ss_sp: std::ptr::null_mut(), ss_flags: 0, _pad: 0, ss_size: 0 };
    let lnew_ptr = if ss.is_null() {
        std::ptr::null()
    } else {
        let m = unsafe { (ss as *const MacStackT).read_unaligned() };
        let mut lf = 0i32;
        if m.ss_flags & 1 != 0 { lf |= 1; } // SS_ONSTACK
        if m.ss_flags & 4 != 0 { lf |= 2; } // macOS SS_DISABLE(4) -> Linux SS_DISABLE(2)
        lnew = LinuxStackT { ss_sp: m.ss_sp, ss_flags: lf, _pad: 0, ss_size: m.ss_size };
        &lnew as *const LinuxStackT
    };
    let mut lold = LinuxStackT { ss_sp: std::ptr::null_mut(), ss_flags: 0, _pad: 0, ss_size: 0 };
    let lold_ptr = if old_ss.is_null() { std::ptr::null_mut() } else { &mut lold as *mut LinuxStackT };
    let r = unsafe { sigaltstack(lnew_ptr, lold_ptr) };
    if r < 0 {
        abi::capture_errno();
        return -1;
    }
    if !old_ss.is_null() {
        let mut mf = 0i32;
        if lold.ss_flags & 1 != 0 { mf |= 1; } // SS_ONSTACK
        if lold.ss_flags & 2 != 0 { mf |= 4; } // Linux SS_DISABLE(2) -> macOS SS_DISABLE(4)
        let mold = MacStackT { ss_sp: lold.ss_sp, ss_size: lold.ss_size, ss_flags: mf, _pad: 0 };
        unsafe { (old_ss as *mut MacStackT).write_unaligned(mold) };
    }
    0
}

extern "C" fn w_pthread_setschedparam(t: u64, pol: i32, param: *const c_void) -> i32 {
    extern "C" { fn pthread_setschedparam(t: u64, pol: i32, p: *const c_void) -> i32; }
    abi::linux_to_mac_errno(unsafe { pthread_setschedparam(t, pol, param) })
}
extern "C" fn w_pthread_attr_getschedparam(a: *const c_void, p: *mut c_void) -> i32 {
    extern "C" { fn pthread_attr_getschedparam(a: *const c_void, p: *mut c_void) -> i32; }
    abi::linux_to_mac_errno(unsafe { pthread_attr_getschedparam(a, p) })
}
extern "C" fn w_pthread_attr_setschedparam(a: *mut c_void, p: *const c_void) -> i32 {
    extern "C" { fn pthread_attr_setschedparam(a: *mut c_void, p: *const c_void) -> i32; }
    abi::linux_to_mac_errno(unsafe { pthread_attr_setschedparam(a, p) })
}
extern "C" fn w_pthread_cancel(t: u64) -> i32 {
    extern "C" { fn pthread_cancel(t: u64) -> i32; }
    abi::linux_to_mac_errno(unsafe { pthread_cancel(t) })
}
extern "C" fn w_pthread_testcancel() {
    extern "C" { fn pthread_testcancel(); }
    unsafe { pthread_testcancel() }
}
extern "C" fn w_sched_get_priority_max(pol: i32) -> i32 {
    extern "C" { fn sched_get_priority_max(pol: i32) -> i32; }
    unsafe { sched_get_priority_max(pol) }
}
extern "C" fn w_sched_get_priority_min(pol: i32) -> i32 {
    extern "C" { fn sched_get_priority_min(pol: i32) -> i32; }
    unsafe { sched_get_priority_min(pol) }
}

extern "C" fn w_erfc(x: f64) -> f64 {
    extern "C" { fn erfc(x: f64) -> f64; }
    unsafe { erfc(x) }
}
extern "C" fn w_tgamma(x: f64) -> f64 {
    extern "C" { fn tgamma(x: f64) -> f64; }
    unsafe { tgamma(x) }
}
extern "C" fn w_tgammaf(x: f32) -> f32 {
    extern "C" { fn tgammaf(x: f32) -> f32; }
    unsafe { tgammaf(x) }
}
extern "C" fn w_lgamma_r(x: f64, signp: *mut i32) -> f64 {
    extern "C" { fn lgamma_r(x: f64, s: *mut i32) -> f64; }
    unsafe { lgamma_r(x, signp) }
}
extern "C" fn w_lgammaf_r(x: f32, signp: *mut i32) -> f32 {
    extern "C" { fn lgammaf_r(x: f32, s: *mut i32) -> f32; }
    unsafe { lgammaf_r(x, signp) }
}

pub fn resolve(name: &str) -> Option<u64> {
    let p = match name {
        "_open" | "_open$NOCANCEL" => fp(w_open as *const ()),
        "_openat" => fp(w_openat as *const ()),
        "_creat" => fp(w_creat as *const ()),
        "_close" | "_close$NOCANCEL" => fp(w_close as *const ()),
        "_read" => fp(w_read as *const ()),
        "_write" => fp(w_write as *const ()),
        "_pread" => fp(w_pread as *const ()),
        "_pwrite" => fp(w_pwrite as *const ()),
        "_readv" => fp(w_readv as *const ()),
        "_writev" => fp(w_writev as *const ()),
        "_lseek" => fp(w_lseek as *const ()),
        "_dup" => fp(w_dup as *const ()),
        "_dup2" => fp(w_dup2 as *const ()),
        "_pipe" => fp(w_pipe as *const ()),
        "_fsync" => fp(w_fsync as *const ()),
        "_ftruncate" => fp(w_ftruncate as *const ()),
        "_access" => fp(w_access as *const ()),
        "_unlink" => fp(w_unlink as *const ()),
        "_unlinkat" => fp(w_unlinkat as *const ()),
        "_rmdir" => fp(w_rmdir as *const ()),
        "_mkdir" => fp(w_mkdir as *const ()),
        "_mkdirat" => fp(w_mkdirat as *const ()),
        "_rename" => fp(w_rename as *const ()),
        "_chdir" => fp(w_chdir as *const ()),
        "_getcwd" => fp(w_getcwd as *const ()),
        "_chmod" => fp(w_chmod as *const ()),
        "_fchmod" => fp(w_fchmod as *const ()),
        "_fchown" => fp(w_fchown as *const ()),
        "_readlink" => fp(w_readlink as *const ()),
        "_umask" => fp(w_umask as *const ()),
        "_isatty" => fp(w_isatty as *const ()),
        "_fork" => fp(w_fork as *const ()),
        "_setsid" => fp(w_setsid as *const ()),
        "_pause" => fp(w_pause as *const ()),
        "_waitpid" => fp(w_waitpid as *const ()),
        "_stat$INODE64" | "_stat" | "_stat64" => fp(w_stat as *const ()),
        "_lstat$INODE64" | "_lstat" | "_lstat64" => fp(w_lstat as *const ()),
        "_fstat$INODE64" | "_fstat" | "_fstat64" => fp(w_fstat as *const ()),
        "_fstatat$INODE64" | "_fstatat" | "_fstatat64" => fp(w_fstatat as *const ()),
        "_statfs$INODE64" | "_statfs" => fp(w_statfs as *const ()),
        "_fstatfs$INODE64" | "_fstatfs" => fp(w_fstatfs as *const ()),
        "_statvfs" => fp(w_statvfs as *const ()),
        "_fstatvfs" => fp(w_fstatvfs as *const ()),
        "_opendir$INODE64" | "_opendir" => fp(w_opendir as *const ()),
        "_fdopendir$INODE64" | "_fdopendir" => fp(w_fdopendir as *const ()),
        "_readdir$INODE64" | "_readdir" => fp(w_readdir as *const ()),
        "_scandir" | "_scandir$INODE64" => fp(w_scandir as *const ()),
        "_alphasort" | "_alphasort$INODE64" => fp(w_alphasort as *const ()),
        "_closedir" => fp(w_closedir as *const ()),
        "_select" => fp(w_select as *const ()),
        "_strnstr" => fp(w_strnstr as *const ()),
        "_lldiv" => fp(w_lldiv as *const ()),
        "_lchmod" => fp(w_lchmod as *const ()),
        "_lutimes" => fp(w_lutimes as *const ()),
        "_renameatx_np" => fp(w_renameatx_np as *const ()),
        "___assert_rtn" => fp(w_assert_rtn as *const ()),
        "__os_log_error_impl" | "__os_log_debug_impl" | "__os_log_fault_impl" => fp(w_os_log_error_impl as *const ()),
        "__os_activity_initiate" => fp(w_os_activity_initiate as *const ()),
        "_voucher_adopt" => fp(w_voucher_adopt as *const ()),
        "_vm_kernel_page_size" => &raw const VM_KERNEL_PAGE_SIZE as u64,
        "___muldc3" => fp(w_muldc3 as *const ()),
        "___umodti3" => fp(w_umodti3 as *const ()),
        "_issetugid" => fp(w_issetugid as *const ()),
        "_ptrace" => fp(w_ptrace as *const ()),
        "_proc_name" => fp(w_proc_name as *const ()),
        "_vsnprintf_l" => fp(w_vsnprintf_l as *const ()),
        "__c_locale" => &raw const C_LOCALE_PTR as u64,
        "_backtrace_async" => fp(w_backtrace_async as *const ()),
        "__dyld_shared_cache_contains_path" => fp(w_dyld_shared_cache_contains_path as *const ()),
        "_aio_write" => fp(w_aio_write as *const ()),
        "_aio_error" => fp(w_aio_error as *const ()),
        "_aio_return" => fp(w_aio_return as *const ()),
        "_aio_suspend" => fp(w_aio_suspend as *const ()),
        "_nftw$INODE64" | "_nftw" => fp(w_nftw as *const ()),
        "_fts_open$INODE64" | "_fts_open" => fp(w_fts_open as *const ()),
        "_fts_read$INODE64" | "_fts_read" => fp(w_fts_read as *const ()),
        "_fts_close$INODE64" | "_fts_close" => fp(w_fts_close as *const ()),
        "_dbm_open" => fp(w_dbm_open as *const ()),
        "_dbm_close" => fp(w_dbm_close as *const ()),
        "_dbm_fetch" => fp(w_dbm_fetch as *const ()),
        "_dbm_store" => fp(w_dbm_store as *const ()),
        "_dbm_delete" => fp(w_dbm_delete as *const ()),
        "_dbm_firstkey" => fp(w_dbm_firstkey as *const ()),
        "_dbm_nextkey" => fp(w_dbm_nextkey as *const ()),
        "_dbm_error" => fp(w_dbm_error as *const ()),
        "_dbm_clearerr" => fp(w_dbm_clearerr as *const ()),
        "_yp_all" => fp(w_yp_err as *const ()),
        "_yp_get_default_domain" => fp(w_yp_get_default_domain as *const ()),
        "_yp_master" => fp(w_yp_err as *const ()),
        "_yp_match" => fp(w_yp_err as *const ()),
        "_yperr_string" => fp(w_yperr_string as *const ()),
        "_sigaltstack" => fp(w_sigaltstack as *const ()),
        "_pthread_setschedparam" => fp(w_pthread_setschedparam as *const ()),
        "_pthread_attr_getschedparam" => fp(w_pthread_attr_getschedparam as *const ()),
        "_pthread_attr_setschedparam" => fp(w_pthread_attr_setschedparam as *const ()),
        "_pthread_cancel" => fp(w_pthread_cancel as *const ()),
        "_pthread_testcancel" => fp(w_pthread_testcancel as *const ()),
        "_sched_get_priority_max" => fp(w_sched_get_priority_max as *const ()),
        "_sched_get_priority_min" => fp(w_sched_get_priority_min as *const ()),
        "_erfc" => fp(w_erfc as *const ()),
        "_tgamma" => fp(w_tgamma as *const ()),
        "_tgammaf" => fp(w_tgammaf as *const ()),
        "_lgamma_r" => fp(w_lgamma_r as *const ()),
        "_lgammaf_r" => fp(w_lgammaf_r as *const ()),
        "_mmap" => fp(w_mmap as *const ()),
        "_munmap" => fp(w_munmap as *const ()),
        "_mprotect" => fp(w_mprotect as *const ()),
        "_madvise" => fp(w_madvise as *const ()),
        "_msync" => fp(w_msync as *const ()),
        "_mlock" => fp(w_mlock as *const ()),
        "_mincore" => fp(w_mincore as *const ()),
        "_socket" => fp(w_socket as *const ()),
        "_socketpair" => fp(w_socketpair as *const ()),
        "_bind" => fp(w_bind as *const ()),
        "_connect" => fp(w_connect as *const ()),
        "_listen" => fp(w_listen as *const ()),
        "_accept" => fp(w_accept as *const ()),
        "_shutdown" => fp(w_shutdown as *const ()),
        "_getsockname" => fp(w_getsockname as *const ()),
        "_getpeername" => fp(w_getpeername as *const ()),
        "_send" => fp(w_send as *const ()),
        "_recv" => fp(w_recv as *const ()),
        "_sendto" => fp(obuntu_sendto_darwin as *const ()),
        "_recvfrom" => fp(w_recvfrom as *const ()),
        "_sendmsg" => fp(w_sendmsg as *const ()),
        "_recvmsg" => fp(w_recvmsg as *const ()),
        "_getsockopt" => fp(w_getsockopt as *const ()),
        "_setsockopt" => fp(w_setsockopt as *const ()),
        "_fcntl" => fp(w_fcntl as *const ()),
        "_ioctl" => fp(w_ioctl as *const ()),
        "_flock" => fp(w_flock as *const ()),
        "_sigaction" => fp(w_sigaction as *const ()),
        "_sigprocmask" => fp(w_sigprocmask as *const ()),
        "_sigemptyset" => fp(w_sigemptyset as *const ()),
        "_sigfillset" => fp(w_sigfillset as *const ()),
        "_sigaddset" => fp(w_sigaddset as *const ()),
        "_sigdelset" => fp(w_sigdelset as *const ()),
        "_sigismember" => fp(w_sigismember as *const ()),
        "_sigpending" => fp(w_sigpending as *const ()),
        "_sigsuspend" => fp(w_sigsuspend as *const ()),
        "_execvp" => fp(w_execvp as *const ()),
        "_signal" => fp(w_signal as *const ()),
        "_kill" => fp(w_kill as *const ()),
        "_raise" => fp(w_raise as *const ()),
        "_pthread_kill" => fp(w_pthread_kill as *const ()),
        "_pthread_sigmask" => fp(w_pthread_sigmask as *const ()),
        "_pthread_setname_np" => fp(w_pthread_setname as *const ()),
        "_pthread_getname_np" => fp(w_pthread_getname as *const ()),
        "_pthread_threadid_np" => fp(w_pthread_threadid as *const ()),
        "_pthread_get_stacksize_np" => fp(w_pthread_get_stacksize as *const ()),
        "_pthread_get_stackaddr_np" => fp(w_pthread_get_stackaddr as *const ()),
        "_pthread_attr_getstacksize" => fp(w_pthread_attr_getstacksize as *const ()),
        "_pthread_cond_timedwait_relative_np" => fp(w_cond_timedwait_rel as *const ()),
        "_clock_gettime" => fp(w_clock_gettime as *const ()),
        "_nanosleep" => fp(w_nanosleep as *const ()),
        "_gettimeofday" => fp(w_gettimeofday as *const ()),
        "_getrlimit" => fp(w_getrlimit as *const ()),
        "_setrlimit" => fp(w_setrlimit as *const ()),
        "_setlocale" => fp(w_setlocale as *const ()),
        "_newlocale" => fp(w_newlocale as *const ()),
        "_uselocale" => fp(w_uselocale as *const ()),
        "_freelocale" => fp(w_freelocale as *const ()),
        "_strtof_l" => fp(w_strtof_l as *const ()),
        "_strtod_l" => fp(w_strtod_l as *const ()),
        "_strtol_l" => fp(w_strtol_l as *const ()),
        "_strtoul_l" => fp(w_strtoul_l as *const ()),
        "_strtoll_l" => fp(w_strtoll_l as *const ()),
        "_strtoull_l" => fp(w_strtoull_l as *const ()),
        "_pthread_attr_setdetachstate" => fp(w_pthread_attr_setdetachstate as *const ()),
        "_fnmatch" => fp(w_fnmatch as *const ()),
        "_pathconf" => fp(w_pathconf as *const ()),
        "_sysconf" => fp(w_sysconf as *const ()),
        "_confstr" => fp(w_confstr as *const ()),
        "_getaddrinfo" => fp(w_getaddrinfo as *const ()),
        "_freeaddrinfo" => fp(w_freeaddrinfo as *const ()),
        "_getnameinfo" => fp(w_getnameinfo as *const ()),
        "_gai_strerror" => fp(w_gai_strerror as *const ()),
        "_strerror" => fp(w_strerror as *const ()),
        "_strerror_r" => fp(w_strerror_r as *const ()),
        "_getifaddrs" => fp(w_getifaddrs as *const ()),
        "_freeifaddrs" => fp(w_freeifaddrs as *const ()),
        "_if_indextoname" => fp(w_if_indextoname as *const ()),
        "_if_nametoindex" => fp(w_if_nametoindex as *const ()),
        "_if_nameindex" => fp(lin::if_nameindex as *const ()),
        "_if_freenameindex" => fp(lin::if_freenameindex as *const ()),
        "_inet_ntop" => fp(w_inet_ntop as *const ()),
        "_inet_pton" => fp(w_inet_pton as *const ()),
        "_inet_addr" => fp(lin::inet_addr as *const ()),
        "_inet_ntoa" => fp(lin::inet_ntoa as *const ()),
        "_gethostbyname" => fp(lin::gethostbyname as *const ()),
        "_gethostbyaddr" => fp(w_gethostbyaddr as *const ()),
        "_getprotobyname" => fp(lin::getprotobyname as *const ()),
        "_getservbyname" => fp(lin::getservbyname as *const ()),
        "_getservbyport" => fp(lin::getservbyport as *const ()),
        "_hstrerror" => fp(lin::hstrerror as *const ()),
        "_h_errno" => unsafe { lin::__h_errno_location() as u64 },
        "_sethostname" => fp(w_sethostname as *const ()),
        "_copysign" => fp(w_copysign as *const ()),
        "_tcgetattr" => fp(w_tcgetattr as *const ()),
        "_tcsetattr" => fp(w_tcsetattr as *const ()),
        "_tcflush" => fp(w_tcflush as *const ()),
        "_tcdrain" => fp(w_tcdrain as *const ()),
        "_cfgetispeed" => fp(w_cfgetispeed as *const ()),
        "_cfgetospeed" => fp(w_cfgetospeed as *const ()),
        "_cfsetispeed" => fp(w_cfsetispeed as *const ()),
        "_cfsetospeed" => fp(w_cfsetospeed as *const ()),
        "_poll" => fp(w_poll as *const ()),
        "_select$1050" | "_select$DARWIN_EXTSN" => fp(w_select as *const ()),
        "_semget" => fp(w_semget as *const ()),
        "_semop" => fp(w_semop as *const ()),
        "_semctl" => fp(w_semctl as *const ()),
        "_getxattr" => fp(w_getxattr as *const ()),
        "_setxattr" => fp(w_setxattr as *const ()),
        "_removexattr" => fp(w_removexattr as *const ()),
        "_listxattr" => fp(w_listxattr as *const ()),
        "_fgetxattr" => fp(w_fgetxattr as *const ()),
        "_fsetxattr" => fp(w_fsetxattr as *const ()),
        "_fremovexattr" => fp(w_fremovexattr as *const ()),
        "_flistxattr" => fp(w_flistxattr as *const ()),
        "_utimes" => fp(w_utimes as *const ()),
        "_futimes" => fp(w_futimes as *const ()),
        "_realpath$DARWIN_EXTSN" => fp(w_realpath as *const ()),
        "_mkstemp" => fp(w_mkstemp as *const ()),
        "_mkdtemp" => fp(w_mkdtemp as *const ()),
        "_popen" => fp(w_popen as *const ()),
        "_pclose" => fp(w_pclose as *const ()),
        "_gethostname" => fp(w_gethostname as *const ()),
        "_uname" => fp(w_uname as *const ()),
        "_posix_spawn" => fp(w_posix_spawn as *const ()),
        "_execve" => fp(w_execve as *const ()),
        "_execv" => fp(w_execv as *const ()),
        "_posix_spawnp" => fp(w_posix_spawnp as *const ()),
        "_posix_spawn_file_actions_init" => fp(fa_init as *const ()),
        "_posix_spawn_file_actions_destroy" => fp(fa_destroy as *const ()),
        "_posix_spawn_file_actions_addopen" => fp(fa_addopen as *const ()),
        "_posix_spawn_file_actions_addclose" => fp(fa_addclose as *const ()),
        "_posix_spawn_file_actions_adddup2" => fp(fa_adddup2 as *const ()),
        "_posix_spawn_file_actions_addchdir" | "_posix_spawn_file_actions_addchdir_np" => fp(fa_addchdir as *const ()),
        "_posix_spawn_file_actions_addinherit_np" => fp(fa_addinherit as *const ()),
        "_posix_spawnattr_init" => fp(at_init as *const ()),
        "_posix_spawnattr_destroy" => fp(at_destroy as *const ()),
        "_posix_spawnattr_setflags" => fp(at_setflags as *const ()),
        "_posix_spawnattr_setpgroup" => fp(at_setpgroup as *const ()),
        "_posix_spawnattr_setsigmask" => fp(at_setsigmask as *const ()),
        "_posix_spawnattr_setsigdefault" => fp(at_setsigdefault as *const ()),
        "_posix_spawnattr_set_csm_np" => fp(at_set_csm as *const ()),
        "_dladdr" => fp(w_dladdr as *const ()),
        "_backtrace" => {
            #[cfg(target_arch = "x86_64")]
            { fp(obuntu_w_backtrace_entry as *const ()) }
            #[cfg(not(target_arch = "x86_64"))]
            { fp(w_backtrace as *const ()) }
        }
        "_backtrace_symbols" => fp(w_backtrace_symbols as *const ()),
        "___maskrune" => fp(w_maskrune as *const ()),
        "___tolower" => fp(w_tolower as *const ()),
        "___toupper" => fp(w_toupper as *const ()),
        "__DefaultRuneLocale" => rune_table().as_ptr() as u64,
        "_strlcpy" => fp(w_strlcpy as *const ()),
        "___strlcpy_chk" => fp(w_strlcpy_chk as *const ()),
        "___strlcat_chk" => fp(w_strlcat_chk as *const ()),
        "___strncpy_chk" => fp(w_strncpy_chk as *const ()),
        "___strncat_chk" => fp(w_strncat_chk as *const ()),
        "___memcpy_chk" => fp(w_memcpy_chk as *const ()),
        "___memmove_chk" => fp(w_memmove_chk as *const ()),
        "___memset_chk" => fp(w_memset_chk as *const ()),
        "_memset_s" => fp(w_memset_s as *const ()),
        "_memset_pattern16" => fp(w_memset_pattern16 as *const ()),
        "___divti3" => fp(w_divti3 as *const ()),
        "___udivti3" => fp(w_udivti3 as *const ()),
        "___exp10" => fp(w_exp10 as *const ()),
        "___exp10f" => fp(w_exp10f as *const ()),
        "___sincos_stret" => fp(w_sincos_stret as *const ()),
        "___sincosf_stret" => fp(w_sincosf_stret as *const ()),
        "___mulsc3" => obuntu_mulsc3 as u64,
        "___chkstk_darwin" | "____chkstk_darwin" => obuntu_chkstk as u64,
        "_setjmp" | "__setjmp" => obuntu_setjmp as u64,
        "_longjmp" | "__longjmp" => obuntu_longjmp as u64,
        "___atomic_load" => fp(w_atomic_load as *const ()),
        "___atomic_store" => fp(w_atomic_store as *const ()),
        "___atomic_exchange" => fp(w_atomic_exchange as *const ()),
        "__dyld_image_count" => fp(w_dyld_count as *const ()),
        "__dyld_register_func_for_add_image" => fp(crate::loader::dyld_register_add_image as *const ()),
        "__dyld_register_func_for_remove_image" => fp(crate::loader::dyld_register_remove_image as *const ()),
        "__dyld_get_image_header_containing_address" | "_dyld_image_header_containing_address" => fp(crate::loader::dyld_image_header_containing_address as *const ()),
        "_dyld_image_path_containing_address" => fp(crate::loader::dyld_image_path_containing_address as *const ()),
        "__NSGetMachExecuteHeader" => fp(crate::loader::ns_get_mach_execute_header as *const ()),
        "_dyld_get_sdk_version" => fp(crate::loader::dyld_get_sdk_version as *const ()),
        "_dyld_get_min_os_version" => fp(crate::loader::dyld_get_min_os_version as *const ()),
        "_dyld_get_program_sdk_version" => fp(crate::loader::dyld_get_program_sdk_version as *const ()),
        "_dyld_get_program_min_os_version" => fp(crate::loader::dyld_get_program_min_os_version as *const ()),
        "__dyld_is_memory_immutable" => fp(crate::loader::dyld_is_memory_immutable as *const ()),
        "__dyld_get_image_header" => fp(w_dyld_header as *const ()),
        "__dyld_get_image_name" => fp(w_dyld_name as *const ()),
        "__dyld_get_image_vmaddr_slide" => fp(w_dyld_slide as *const ()),
        "_getsectiondata" => fp(w_getsectiondata as *const ()),
        "_asprintf_l" => fp(w_asprintf_l as *const ()),
        "_snprintf_l" => fp(w_snprintf_l as *const ()),
        "_copyfile" => fp(w_copyfile as *const ()),
        "_clonefile" => fp(w_clonefile as *const ()),
        "_chflags" => fp(w_chflags as *const ()),
        "_fsctl" => fp(w_fsctl as *const ()),
        "_csops" => fp(w_csops as *const ()),
        "_getattrlist" => fp(w_getattrlist as *const ()),
        "_proc_pidpath" => fp(w_proc_pidpath as *const ()),
        "_proc_listpids" => fp(w_proc_listpids as *const ()),
        "_proc_pidinfo" => fp(w_proc_pidinfo as *const ()),
        "_proc_get_wakemon_params" => fp(w_proc_wakemon as *const ()),
        "_notify_register_file_descriptor" => fp(w_notify_register_fd as *const ()),
        "_notify_is_valid_token" => fp(w_notify_is_valid_token as *const ()),
        "_notify_cancel" => fp(w_notify_cancel as *const ()),
        "_sandbox_extension_issue_file" => fp(w_sandbox_extension as *const ()),
        "_responsibility_get_pid_responsible_for_pid" => fp(w_responsibility as *const ()),
        "_responsibility_spawnattrs_setdisclaim" => fp(w_responsibility_spawn as *const ()),
        "_guarded_close_np" => fp(w_guarded_close as *const ()),
        "_change_fdguard_np" => fp(w_change_fdguard as *const ()),
        "_gethostuuid" => fp(w_gethostuuid as *const ()),
        "_catopen" => fp(w_catopen as *const ()),
        "_catgets" => fp(w_catgets as *const ()),
        "_catclose" => fp(w_catclose as *const ()),
        "_getcontext" => fp(w_getcontext as *const ()),
        "_setcontext" => fp(w_setcontext as *const ()),
        "_swapcontext" => fp(w_swapcontext as *const ()),
        "_makecontext" => fp(w_makecontext as *const ()),
        "____mb_cur_max_l" => fp(w_mb_cur_max_l as *const ()),
        "_pthread_atfork" => fp(w_pthread_atfork as *const ()),
        "_pthread_set_qos_class_self_np" => fp(w_qos_self as *const ()),
        "_pthread_override_qos_class_start_np" => fp(w_qos_override_start as *const ()),
        "_pthread_override_qos_class_end_np" => fp(w_qos_override_end as *const ()),
        "_pthread_from_mach_thread_np" => fp(w_pthread_from_mach as *const ()),
        "_pthread_mutexattr_setpolicy_np" => fp(w_pthread_mutexattr_setpolicy as *const ()),
        "_pthread_mutexattr_setprotocol" => fp(w_pthread_mutexattr_setprotocol as *const ()),
        "_pthread_getschedparam" => fp(w_pthread_getschedparam as *const ()),
        "_pthread_attr_setdetachstate" => fp(w_pthread_attr_setdetach as *const ()),
        "_pthread_attr_setstacksize" => fp(w_pthread_attr_setstack as *const ()),
        "_pthread_attr_init" => fp(w_pthread_attr_init as *const ()),
        "_pthread_attr_destroy" => fp(w_pthread_attr_destroy as *const ()),
        "_pthread_rwlock_init" => fp(w_pthread_rwlock_init as *const ()),
        "_pthread_rwlock_destroy" => fp(w_pthread_rwlock_destroy as *const ()),
        "_pthread_rwlock_rdlock" => fp(w_pthread_rwlock_rdlock as *const ()),
        "_pthread_rwlock_wrlock" => fp(w_pthread_rwlock_wrlock as *const ()),
        "_pthread_rwlock_tryrdlock" => fp(w_pthread_rwlock_tryrdlock as *const ()),
        "_pthread_rwlock_trywrlock" => fp(w_pthread_rwlock_trywrlock as *const ()),
        "_pthread_rwlock_unlock" => fp(w_pthread_rwlock_unlock as *const ()),
        "_pthread_exit" => fp(w_pthread_exit as *const ()),
        "_fegetenv" => fp(w_fegetenv as *const ()),
        "_fesetenv" => fp(w_fesetenv as *const ()),
        "_feholdexcept" => fp(w_feholdexcept as *const ()),
        "_feupdateenv" => fp(w_feupdateenv as *const ()),
        "_fegetround" => fp(w_fegetround as *const ()),
        "_fesetround" => fp(w_fesetround as *const ()),
        "_fetestexcept" => fp(w_fetestexcept as *const ()),
        "_feclearexcept" => fp(w_feclearexcept as *const ()),
        "_feraiseexcept" => fp(w_feraiseexcept as *const ()),
        "_fegetexceptflag" => fp(w_fegetexceptflag as *const ()),
        "_fesetexceptflag" => fp(w_fesetexceptflag as *const ()),
        "_nl_langinfo" => fp(w_nl_langinfo as *const ()),
        "___sprintf_chk" => abi::dlsym_c("__sprintf_chk"),
        "___vsprintf_chk" => abi::dlsym_c("__vsprintf_chk"),
        "___snprintf_chk" => abi::dlsym_c("__snprintf_chk"),
        "___vsnprintf_chk" => abi::dlsym_c("__vsnprintf_chk"),
        "___strcpy_chk" => abi::dlsym_c("__strcpy_chk"),
        "___strncpy_chk" => abi::dlsym_c("__strncpy_chk"),
        "___strcat_chk" => abi::dlsym_c("__strcat_chk"),
        "___strncat_chk" => abi::dlsym_c("__strncat_chk"),
        "___stpcpy_chk" => abi::dlsym_c("__stpcpy_chk"),
        "___stpncpy_chk" => abi::dlsym_c("__stpncpy_chk"),
        "___memcpy_chk" => abi::dlsym_c("__memcpy_chk"),
        "___memmove_chk" => abi::dlsym_c("__memmove_chk"),
        "___memset_chk" => abi::dlsym_c("__memset_chk"),
        "__FE_DFL_ENV" => &raw const DARWIN_FE_DFL_ENV as u64,
        "_fopen" | "_fopen$DARWIN_EXTSN" => fp(w_fopen as *const ()),
        "_fdopen" => fp(w_fdopen as *const ()),
        "_remove" => fp(w_remove as *const ()),
        "_strncasecmp_l" => fp(w_strncasecmp_l as *const ()),
        "_strcasecmp_l" => fp(w_strcasecmp_l as *const ()),
        "_strtod_l" => fp(w_strtod_l as *const ()),
        "_strtof_l" => fp(w_strtof_l as *const ()),
        "_strtol_l" => fp(w_strtol_l as *const ()),
        "_strtoll_l" => fp(w_strtoll_l as *const ()),
        "_strtoul_l" => fp(w_strtoul_l as *const ()),
        "_strtoull_l" => fp(w_strtoull_l as *const ()),
        "_strftime_l" => fp(w_strftime_l as *const ()),
        _ => return more(name).or_else(|| dl_pure(name)),
    };
    if p == 0 { None } else { Some(p) }
}

// --- Darwin <fenv.h> (compact 16-byte Darwin fenv_t; never overflows arm64/x86_64 stack slots) ---
static DARWIN_FE_DFL_ENV: [u64; 2] = [0, 0];

extern "C" {
    fn fegetround() -> i32;
    fn fesetround(round: i32) -> i32;
    fn feclearexcept(excepts: i32) -> i32;
    fn fetestexcept(excepts: i32) -> i32;
    fn feraiseexcept(excepts: i32) -> i32;
}

const FE_ALL_LINUX: i32 = 0x3d;

extern "C" fn w_fegetround() -> i32 {
    unsafe { fegetround() }
}
extern "C" fn w_fesetround(r: i32) -> i32 {
    // Map arm64 FE_TONEAREST=0 / FE_UPWARD=0x400000 / FE_DOWNWARD=0x800000 / FE_TOWARDZERO=0xc00000
    // or x86_64 0x0 / 0x400 / 0x800 / 0xc00 to Linux x86_64 values.
    let lr = match r {
        0 => 0,
        0x400000 => 0x800,  // arm64 FE_UPWARD -> x86 FE_UPWARD
        0x800000 => 0x400,  // arm64 FE_DOWNWARD -> x86 FE_DOWNWARD
        0xc00000 => 0xc00,  // arm64 FE_TOWARDZERO -> x86 FE_TOWARDZERO
        other => other,
    };
    unsafe { fesetround(lr) }
}
extern "C" fn w_feclearexcept(e: i32) -> i32 {
    unsafe { feclearexcept(e & FE_ALL_LINUX) }
}
extern "C" fn w_fetestexcept(e: i32) -> i32 {
    unsafe { fetestexcept(e & FE_ALL_LINUX) }
}
extern "C" fn w_feraiseexcept(e: i32) -> i32 {
    unsafe { feraiseexcept(e & FE_ALL_LINUX) }
}
extern "C" fn w_fegetexceptflag(flagp: *mut u16, e: i32) -> i32 {
    if !flagp.is_null() {
        unsafe { *flagp = fetestexcept(e & FE_ALL_LINUX) as u16 };
    }
    0
}
extern "C" fn w_fesetexceptflag(flagp: *const u16, e: i32) -> i32 {
    if !flagp.is_null() {
        let bits = unsafe { *flagp } as i32 & e & FE_ALL_LINUX;
        unsafe {
            feclearexcept(e & FE_ALL_LINUX);
            if bits != 0 { feraiseexcept(bits); }
        }
    }
    0
}
extern "C" fn w_fegetenv(envp: *mut u64) -> i32 {
    if !envp.is_null() {
        let r = unsafe { fegetround() } as u64 & 0xffff_ffff;
        let ex = unsafe { fetestexcept(FE_ALL_LINUX) } as u64 & 0xffff_ffff;
        unsafe { envp.write_unaligned(r | (ex << 32)) };
    }
    0
}
extern "C" fn w_fesetenv(envp: *const u64) -> i32 {
    if envp.is_null() || envp as usize == usize::MAX {
        unsafe {
            fesetround(0);
            feclearexcept(FE_ALL_LINUX);
        }
        return 0;
    }
    let packed = unsafe { envp.read_unaligned() };
    let r = (packed & 0xffff_ffff) as i32;
    let ex = ((packed >> 32) & 0xffff_ffff) as i32;
    unsafe {
        fesetround(r);
        feclearexcept(FE_ALL_LINUX);
        if ex != 0 { feraiseexcept(ex & FE_ALL_LINUX); }
    }
    0
}
extern "C" fn w_feholdexcept(envp: *mut u64) -> i32 {
    w_fegetenv(envp);
    unsafe { feclearexcept(FE_ALL_LINUX) };
    0
}
extern "C" fn w_feupdateenv(envp: *const u64) -> i32 {
    let cur = unsafe { fetestexcept(FE_ALL_LINUX) };
    w_fesetenv(envp);
    if cur != 0 {
        unsafe { feraiseexcept(cur) };
    }
    0
}

extern "C" fn w_nl_langinfo(item: i32) -> *const c_char {
    // Darwin <langinfo.h> item codes -> UTF-8/POSIX strings (CODESET = 0 on macOS vs 14 on Linux!)
    match item {
        0 => c"UTF-8".as_ptr(),        // CODESET
        1 => c"%a %b %e %H:%M:%S %Y".as_ptr(), // D_T_FMT
        2 => c"%m/%d/%y".as_ptr(),     // D_FMT
        3 => c"%H:%M:%S".as_ptr(),     // T_FMT
        4 => c"%I:%M:%S %p".as_ptr(),  // T_FMT_AMPM
        5 => c"AM".as_ptr(),           // AM_STR
        6 => c"PM".as_ptr(),           // PM_STR
        50 => c".".as_ptr(),           // RADIXCHAR
        51 => c"".as_ptr(),            // THOUSEP
        52 => c"^[yY]".as_ptr(),       // YESEXPR
        53 => c"^[nN]".as_ptr(),       // NOEXPR
        _ => c"".as_ptr(),
    }
}

extern "C" fn w_fopen(path: *const c_char, mode: *const c_char) -> *mut c_void {
    let redir = unsafe { maybe_sys_plist_cstr(path) };
    let actual = redir.as_ref().map(|c| c.as_ptr()).unwrap_or(path);
    let f: extern "C" fn(*const c_char, *const c_char) -> *mut c_void = unsafe {
        std::mem::transmute(abi::dlsym_c("fopen"))
    };
    let reads = !mode.is_null() && unsafe { *mode } as u8 == b'r';
    let p = any_case(actual, |p: &*mut c_void| p.is_null() && reads, |path| f(path, mode));
    if p.is_null() {
        abi::capture_errno();
    }
    p
}
extern "C" fn w_fdopen(fd: i32, mode: *const c_char) -> *mut c_void {
    let f: extern "C" fn(i32, *const c_char) -> *mut c_void = unsafe {
        std::mem::transmute(abi::dlsym_c("fdopen"))
    };
    let p = f(fd, mode);
    if p.is_null() {
        abi::capture_errno();
    }
    p
}
extern "C" fn w_remove(path: *const c_char) -> i32 {
    let f: extern "C" fn(*const c_char) -> i32 = unsafe {
        std::mem::transmute(abi::dlsym_c("remove"))
    };
    neg_i32(f(path))
}

fn eff_loc(loc: *mut c_void) -> *mut c_void {
    if loc.is_null() { c_locale() } else { loc }
}
extern "C" fn w_strncasecmp_l(a: *const c_char, b: *const c_char, n: usize, loc: *mut c_void) -> i32 {
    let f: extern "C" fn(*const c_char, *const c_char, usize, *mut c_void) -> i32 = unsafe {
        std::mem::transmute(abi::dlsym_c("strncasecmp_l"))
    };
    f(a, b, n, eff_loc(loc))
}
extern "C" fn w_strcasecmp_l(a: *const c_char, b: *const c_char, loc: *mut c_void) -> i32 {
    let f: extern "C" fn(*const c_char, *const c_char, *mut c_void) -> i32 = unsafe {
        std::mem::transmute(abi::dlsym_c("strcasecmp_l"))
    };
    f(a, b, eff_loc(loc))
}
extern "C" fn w_strftime_l(s: *mut c_char, max: usize, fmt: *const c_char, tm: *const c_void, loc: *mut c_void) -> usize {
    let f: extern "C" fn(*mut c_char, usize, *const c_char, *const c_void, *mut c_void) -> usize = unsafe {
        std::mem::transmute(abi::dlsym_c("strftime_l"))
    };
    f(s, max, fmt, tm, eff_loc(loc))
}

fn dl_pure(name: &str) -> Option<u64> {
    let c = name.strip_prefix('_')?;
    let pure = c.starts_with("str") || c.starts_with("mem") || c.starts_with("wcs") || c.starts_with("wmem")
        || c.starts_with("is") || matches!(c,
            "qsort" | "bsearch" | "atoi" | "atol" | "atoll" | "atof" | "div" | "random" | "rand" | "srand" | "srandom"
            | "sin" | "cos" | "tan" | "asin" | "acos" | "atan" | "atan2" | "sinh" | "cosh" | "tanh"
            | "exp" | "exp2" | "log" | "log2" | "log10" | "pow" | "sqrt" | "cbrt" | "floor" | "ceil" | "round" | "trunc"
            | "fmod" | "fabs" | "hypot" | "lround" | "llround" | "sinf" | "cosf" | "tanf" | "asinf" | "acosf" | "atanf"
            | "atan2f" | "sinhf" | "coshf" | "tanhf" | "asinh" | "acosh" | "atanh" | "asinhf" | "acoshf" | "atanhf"
            | "expf" | "exp2f" | "logf" | "log2f" | "log10f" | "powf" | "powl" | "sqrtf" | "cbrtf" | "floorf" | "ceilf"
            | "roundf" | "truncf" | "fmodf" | "fabsf" | "hypotf" | "lroundf" | "llroundf" | "fma" | "fmaf" | "erf" | "erff" | "erfcf"
            | "ldexp" | "ldexpf" | "frexp" | "frexpf" | "modf" | "modff" | "nearbyintf" | "nextafter" | "nextafterf"
            | "ilogbf" | "nan" | "remainder" | "expm1" | "expm1f" | "log1p" | "log1pf" | "feclearexcept" | "feraiseexcept"
            | "acosl" | "acoshl" | "asinl" | "asinhl" | "atanl" | "atan2l" | "atanhl" | "cbrtl"
            | "cosl" | "coshl" | "erfl" | "erfcl" | "expl" | "exp2l" | "expm1l" | "hypotl"
            | "lgammal" | "lgammal_r" | "logl" | "log10l" | "log1pl" | "log2l" | "sinl" | "sinhl"
            | "tanl" | "tanhl" | "tgammal" | "truncl" | "floorl" | "ceill" | "roundl" | "fabsl"
            | "fmodl" | "sqrtl" | "ldexpl" | "frexpl" | "modfl" | "nextafterl" | "remainderl" | "fmal"
            | "localeconv" | "strftime" | "strptime" | "timegm" | "gmtime" | "localtime" | "mktime" | "tzset" | "time"
            | "strtod_l" | "strtof_l" | "strtold_l" | "strftime_l" | "mbrtowc_l" | "mbrlen_l" | "mbsnrtowcs_l"
            | "mbsrtowcs_l" | "mbtowc_l" | "wcrtomb_l" | "wcsnrtombs_l" | "mbstowcs" | "wcstombs" | "mbtowc"
            | "wctomb" | "mblen" | "mbrtowc" | "mbrlen" | "wcrtomb" | "mbsrtowcs" | "wcsrtombs" | "mbsnrtowcs" | "wcsnrtombs" | "getopt_long"
            | "printf" | "sprintf" | "snprintf" | "sscanf" | "vprintf" | "vsprintf" | "vsnprintf"
            | "perror" | "remove" | "sleep" | "usleep" | "getenv" | "setenv" | "unsetenv"
            | "getpid" | "getuid" | "geteuid" | "getgid" | "getegid" | "getppid" | "sysconf"
        );
    if !pure { return None; }
    let a = abi::dlsym_c(c);
    if a == 0 { None } else { Some(a) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn open_missing_sets_mac_enoent() {
        let r = w_open(c"/no/such/obuntu-mac-file".as_ptr(), 0, 0);
        assert_eq!(r, -1);
        assert_eq!(abi::mac_errno(), 2);
    }

    #[test]
    fn stat_size_matches() {
        let mut buf = [0u8; 144];
        let r = w_stat(c"/etc/passwd".as_ptr(), buf.as_mut_ptr());
        assert_eq!(r, 0);
        let size = i64::from_le_bytes(buf[96..104].try_into().unwrap());
        let real = std::fs::metadata("/etc/passwd").unwrap().len() as i64;
        assert_eq!(size, real);
        let mode = u16::from_le_bytes(buf[4..6].try_into().unwrap());
        assert_ne!(mode & 0o170000, 0);
    }

    #[test]
    fn readdir_sees_dot() {
        let d = w_opendir(c"/tmp".as_ptr());
        assert!(!d.is_null());
        let mut saw_dot = false;
        for _ in 0..64 {
            let e = w_readdir(d);
            if e.is_null() { break; }
            let name = unsafe { CStr::from_ptr(e.add(21) as *const i8) };
            if name.to_bytes() == b"." { saw_dot = true; }
        }
        assert!(saw_dot);
        assert_eq!(w_closedir(d), 0);
    }
}

extern "C" fn w_uuid_copy(dst: *mut u8, src: *const u8) {
    if !dst.is_null() && !src.is_null() {
        unsafe { std::ptr::copy_nonoverlapping(src, dst, 16) };
    }
}

extern "C" fn w_uuid_clear(uu: *mut u8) {
    if !uu.is_null() {
        unsafe { std::ptr::write_bytes(uu, 0, 16) };
    }
}

extern "C" fn w_uuid_compare(u1: *const u8, u2: *const u8) -> i32 {
    if u1.is_null() && u2.is_null() {
        return 0;
    }
    if u1.is_null() {
        return -1;
    }
    if u2.is_null() {
        return 1;
    }
    let a = unsafe { std::slice::from_raw_parts(u1, 16) };
    let b = unsafe { std::slice::from_raw_parts(u2, 16) };
    match a.cmp(b) {
        std::cmp::Ordering::Less => -1,
        std::cmp::Ordering::Equal => 0,
        std::cmp::Ordering::Greater => 1,
    }
}

extern "C" fn w_uuid_is_null(uu: *const u8) -> i32 {
    if uu.is_null() {
        return 1;
    }
    let b = unsafe { std::slice::from_raw_parts(uu, 16) };
    i32::from(b.iter().all(|&x| x == 0))
}

extern "C" fn w_uuid_parse(in_str: *const i8, uu: *mut u8) -> i32 {
    if in_str.is_null() || uu.is_null() {
        return -1;
    }
    let Ok(s) = unsafe { CStr::from_ptr(in_str) }.to_str() else {
        return -1;
    };
    let b = s.as_bytes();
    if b.len() != 36 || b[8] != b'-' || b[13] != b'-' || b[18] != b'-' || b[23] != b'-' {
        return -1;
    }
    let mut out = [0u8; 16];
    let hex = |c: u8| -> Option<u8> {
        match c {
            b'0'..=b'9' => Some(c - b'0'),
            b'a'..=b'f' => Some(c - b'a' + 10),
            b'A'..=b'F' => Some(c - b'A' + 10),
            _ => None,
        }
    };
    let mut j = 0usize;
    let mut i = 0usize;
    while j < 16 {
        if matches!(i, 8 | 13 | 18 | 23) {
            i += 1;
        }
        let (Some(hi), Some(lo)) = (hex(b[i]), hex(b[i + 1])) else {
            return -1;
        };
        out[j] = (hi << 4) | lo;
        i += 2;
        j += 1;
    }
    unsafe { std::ptr::copy_nonoverlapping(out.as_ptr(), uu, 16) };
    0
}

fn uuid_unparse_fmt(uu: *const u8, out: *mut i8, upper: bool) {
    if uu.is_null() || out.is_null() {
        return;
    }
    let b = unsafe { std::slice::from_raw_parts(uu, 16) };
    let s = if upper {
        format!(
            "{:02X}{:02X}{:02X}{:02X}-{:02X}{:02X}-{:02X}{:02X}-{:02X}{:02X}-{:02X}{:02X}{:02X}{:02X}{:02X}{:02X}\0",
            b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7],
            b[8], b[9], b[10], b[11], b[12], b[13], b[14], b[15]
        )
    } else {
        format!(
            "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}\0",
            b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7],
            b[8], b[9], b[10], b[11], b[12], b[13], b[14], b[15]
        )
    };
    unsafe { std::ptr::copy_nonoverlapping(s.as_ptr(), out as *mut u8, 37) };
}

extern "C" fn w_uuid_unparse_upper(uu: *const u8, out: *mut i8) {
    uuid_unparse_fmt(uu, out, true);
}

extern "C" fn w_uuid_unparse_lower(uu: *const u8, out: *mut i8) {
    uuid_unparse_fmt(uu, out, false);
}

extern "C" fn w_uuid_generate(uu: *mut u8) {
    extern "C" {
        fn getrandom(buf: *mut c_void, buflen: usize, flags: u32) -> isize;
    }
    if uu.is_null() {
        return;
    }
    let mut out = [0u8; 16];
    let n = unsafe { getrandom(out.as_mut_ptr() as *mut c_void, 16, 0) };
    if n != 16 {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        out.copy_from_slice(&now.to_le_bytes());
    }
    out[6] = (out[6] & 0x0f) | 0x40;
    out[8] = (out[8] & 0x3f) | 0x80;
    unsafe { std::ptr::copy_nonoverlapping(out.as_ptr(), uu, 16) };
}

// --- Additional Darwin POSIX, compiler-rt, AIO, NFTW, FTS, and ndbm implementations ---

static VM_KERNEL_PAGE_SIZE: usize = 4096;
static C_LOCALE_PTR: usize = 0;

extern "C" fn w_os_activity_initiate(_dso: *mut c_void, _desc: *const c_char, _flags: u32, func: *const c_void) {
    if !func.is_null() {
        let f: extern "C" fn() = unsafe { std::mem::transmute(func) };
        f();
    }
}
extern "C" fn w_voucher_adopt(v: *mut c_void) -> *mut c_void { v }
extern "C" fn w_dyld_shared_cache_contains_path(_path: *const c_char) -> u8 { 0 }

#[repr(C)]
struct ComplexF64 { re: f64, im: f64 }
/// C99 Annex G complex double multiplication `__muldc3(a, b, c, d) = (a+bi)*(c+di)`.
extern "C" fn w_muldc3(a: f64, b: f64, c: f64, d: f64) -> ComplexF64 {
    let ac = a * c;
    let bd = b * d;
    let ad = a * d;
    let bc = b * c;
    let mut x = ac - bd;
    let mut y = ad + bc;
    if x.is_nan() && y.is_nan() {
        let mut recalc = false;
        let (mut a, mut b, mut c, mut d) = (a, b, c, d);
        if a.is_infinite() || b.is_infinite() {
            a = if a.is_infinite() { 1.0f64.copysign(a) } else { 0.0f64.copysign(a) };
            b = if b.is_infinite() { 1.0f64.copysign(b) } else { 0.0f64.copysign(b) };
            if c.is_nan() { c = 0.0f64.copysign(c); }
            if d.is_nan() { d = 0.0f64.copysign(d); }
            recalc = true;
        }
        if c.is_infinite() || d.is_infinite() {
            c = if c.is_infinite() { 1.0f64.copysign(c) } else { 0.0f64.copysign(c) };
            d = if d.is_infinite() { 1.0f64.copysign(d) } else { 0.0f64.copysign(d) };
            if a.is_nan() { a = 0.0f64.copysign(a); }
            if b.is_nan() { b = 0.0f64.copysign(b); }
            recalc = true;
        }
        if !recalc && (ac.is_infinite() || bd.is_infinite() || ad.is_infinite() || bc.is_infinite()) {
            if a.is_nan() { a = 0.0f64.copysign(a); }
            if b.is_nan() { b = 0.0f64.copysign(b); }
            if c.is_nan() { c = 0.0f64.copysign(c); }
            if d.is_nan() { d = 0.0f64.copysign(d); }
            recalc = true;
        }
        if recalc {
            x = f64::INFINITY * (a * c - b * d);
            y = f64::INFINITY * (a * d + b * c);
        }
    }
    ComplexF64 { re: x, im: y }
}

#[repr(C)]
struct U128Pair { lo: u64, hi: u64 }
extern "C" fn w_umodti3(a_lo: u64, a_hi: u64, b_lo: u64, b_hi: u64) -> U128Pair {
    let a = (a_lo as u128) | ((a_hi as u128) << 64);
    let b = (b_lo as u128) | ((b_hi as u128) << 64);
    let r = if b == 0 { 0 } else { a % b };
    U128Pair { lo: r as u64, hi: (r >> 64) as u64 }
}

extern "C" fn w_issetugid() -> i32 {
    extern "C" {
        fn getuid() -> u32;
        fn geteuid() -> u32;
        fn getgid() -> u32;
        fn getegid() -> u32;
    }
    unsafe { i32::from(getuid() != geteuid() || getgid() != getegid()) }
}

extern "C" fn w_ptrace(req: i32, _pid: i32, _addr: *mut c_void, _data: i32) -> i32 {
    extern "C" { fn prctl(opt: i32, arg2: usize, arg3: usize, arg4: usize, arg5: usize) -> i32; }
    // macOS PT_DENY_ATTACH (31) -> Linux PR_SET_DUMPABLE(0)
    if req == 31 {
        unsafe { prctl(4, 0, 0, 0, 0) };
        return 0;
    }
    0
}

extern "C" fn w_proc_name(pid: i32, buf: *mut c_void, bufsize: u32) -> i32 {
    if buf.is_null() || bufsize == 0 { return 0; }
    let path = format!("/proc/{pid}/comm");
    let name = std::fs::read_to_string(path).unwrap_or_default();
    let trimmed = name.trim_end_matches('\n');
    let b = trimmed.as_bytes();
    let n = b.len().min(bufsize as usize - 1);
    unsafe {
        std::ptr::copy_nonoverlapping(b.as_ptr(), buf as *mut u8, n);
        *(buf as *mut u8).add(n) = 0;
    }
    n as i32
}

extern "C" fn w_vsnprintf_l(s: *mut c_char, n: usize, _loc: *mut c_void, fmt: *const c_char, ap: *mut c_void) -> i32 {
    extern "C" { fn vsnprintf(s: *mut c_char, n: usize, fmt: *const c_char, ap: *mut c_void) -> i32; }
    unsafe { vsnprintf(s, n, fmt, ap) }
}

extern "C" fn w_backtrace_async(array: *mut *mut c_void, length: usize, _task_id: *mut u32) -> usize {
    extern "C" { fn backtrace(buf: *mut *mut c_void, sz: i32) -> i32; }
    if array.is_null() || length == 0 { return 0; }
    unsafe { backtrace(array, length.min(i32::MAX as usize) as i32).max(0) as usize }
}

// macOS <sys/aio.h> struct aiocb (x86_64):
//   0: i32 aio_fildes, 8: i64 aio_offset, 16: *mut c_void aio_buf, 24: usize aio_nbytes, ...
static AIO_RESULTS: Mutex<Vec<(usize, i32, isize)>> = Mutex::new(Vec::new());

fn set_cur_errno(e: i32) {
    extern "C" { fn __errno_location() -> *mut i32; }
    unsafe { *__errno_location() = e };
}
fn get_cur_errno() -> i32 {
    extern "C" { fn __errno_location() -> *mut i32; }
    unsafe { *__errno_location() }
}

extern "C" fn w_aio_write(cb: *mut u8) -> i32 {
    if cb.is_null() { set_cur_errno(22); return -1; }
    let (fd, off, buf, nbytes) = unsafe {
        (
            *(cb as *const i32),
            *(cb.add(8) as *const i64),
            *(cb.add(16) as *const *const c_void),
            *(cb.add(24) as *const usize),
        )
    };
    let r = unsafe { lin::pwrite(fd, buf as *const u8, nbytes, off) };
    let err = if r < 0 { get_cur_errno() } else { 0 };
    let mut g = AIO_RESULTS.lock().unwrap_or_else(|e| e.into_inner());
    g.retain(|(k, _, _)| *k != cb as usize);
    g.push((cb as usize, err, r));
    0
}
extern "C" fn w_aio_error(cb: *const u8) -> i32 {
    if cb.is_null() { return 22; }
    AIO_RESULTS.lock().unwrap_or_else(|e| e.into_inner())
        .iter().find(|(k, _, _)| *k == cb as usize).map(|(_, e, _)| *e).unwrap_or(0)
}
extern "C" fn w_aio_return(cb: *mut u8) -> isize {
    if cb.is_null() { set_cur_errno(22); return -1; }
    let mut g = AIO_RESULTS.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(pos) = g.iter().position(|(k, _, _)| *k == cb as usize) {
        let (_, e, r) = g.remove(pos);
        if e != 0 { set_cur_errno(e); }
        r
    } else {
        0
    }
}
extern "C" fn w_aio_suspend(_list: *const *const u8, _nent: i32, _timeout: *const c_void) -> i32 { 0 }

#[repr(C)]
struct MacFtw { base: i32, level: i32 }
extern "C" fn w_nftw(
    path: *const c_char,
    func: extern "C" fn(*const c_char, *const u8, i32, *mut MacFtw) -> i32,
    _maxfds: i32,
    flags: i32,
) -> i32 {
    if path.is_null() { set_cur_errno(22); return -1; }
    let root = unsafe { CStr::from_ptr(path) }.to_string_lossy().into_owned();
    let depth_first = (flags & 8) != 0; // FTW_DEPTH
    let phys = (flags & 1) != 0;        // FTW_PHYS
    fn visit(
        p: &std::path::Path,
        level: i32,
        depth_first: bool,
        phys: bool,
        func: extern "C" fn(*const c_char, *const u8, i32, *mut MacFtw) -> i32,
    ) -> i32 {
        let s = p.to_string_lossy();
        let Ok(cs) = CString::new(s.as_ref()) else { return 0 };
        let mut st = [0u8; 144];
        let sr = if phys { w_lstat(cs.as_ptr(), st.as_mut_ptr()) } else { w_stat(cs.as_ptr(), st.as_mut_ptr()) };
        let base = s.rfind('/').map(|i| (i + 1) as i32).unwrap_or(0);
        let mut ftw = MacFtw { base, level };
        if sr != 0 {
            return func(cs.as_ptr(), st.as_ptr(), 4, &mut ftw); // FTW_NS
        }
        let mode = u16::from_ne_bytes([st[4], st[5]]);
        let ftype = mode & 0o170000;
        let is_dir = ftype == 0o040000;
        let is_link = ftype == 0o120000;
        if is_dir {
            if !depth_first {
                let r = func(cs.as_ptr(), st.as_ptr(), 1, &mut ftw); // FTW_D
                if r != 0 { return r; }
            }
            if let Ok(rd) = std::fs::read_dir(p) {
                for ent in rd.flatten() {
                    let r = visit(&ent.path(), level + 1, depth_first, phys, func);
                    if r != 0 { return r; }
                }
            }
            if depth_first {
                return func(cs.as_ptr(), st.as_ptr(), 3, &mut ftw); // FTW_DP
            }
            0
        } else {
            let tf = if is_link { 5 } else { 0 }; // FTW_SL / FTW_F
            func(cs.as_ptr(), st.as_ptr(), tf, &mut ftw)
        }
    }
    visit(std::path::Path::new(&root), 0, depth_first, phys, func)
}

// Darwin FTSENT64 layout (x86_64): offsets match <fts.h> with _DARWIN_USE_64_BIT_INODE
#[repr(C)]
struct MacFtsEnt {
    fts_cycle: *mut MacFtsEnt,
    fts_parent: *mut MacFtsEnt,
    fts_link: *mut MacFtsEnt,
    fts_number: i64,
    fts_pointer: *mut c_void,
    fts_accpath: *mut c_char,
    fts_path: *mut c_char,
    fts_errno: i32,
    fts_symfd: i32,
    fts_pathlen: u16,
    fts_namelen: u16,
    fts_ino: u64,
    fts_dev: i32,
    fts_nlink: u16,
    fts_level: i16,
    fts_info: u16,
    fts_flags: u16,
    fts_instr: u16,
    fts_statp: *mut u8,
    fts_name: [c_char; 1],
}
struct FtsStream {
    entries: Vec<(CString, u16, i16, [u8; 144])>,
    idx: usize,
    cur: Option<Box<MacFtsEnt>>,
    cur_stat: Box<[u8; 144]>,
    cur_path: CString,
}
extern "C" fn w_fts_open(path_argv: *const *const c_char, options: i32, _compar: *const c_void) -> *mut FtsStream {
    if path_argv.is_null() { set_cur_errno(22); return std::ptr::null_mut(); }
    let phys = (options & 0x0010) != 0; // FTS_PHYSICAL
    let mut entries = Vec::new();
    fn walk_fts(p: &std::path::Path, level: i16, phys: bool, out: &mut Vec<(CString, u16, i16, [u8; 144])>) {
        let s = p.to_string_lossy();
        let Ok(cs) = CString::new(s.as_ref()) else { return };
        let mut st = [0u8; 144];
        let sr = if phys { w_lstat(cs.as_ptr(), st.as_mut_ptr()) } else { w_stat(cs.as_ptr(), st.as_mut_ptr()) };
        if sr != 0 {
            out.push((cs, 10, level, st)); // FTS_NS
            return;
        }
        let mode = u16::from_ne_bytes([st[4], st[5]]);
        let ftype = mode & 0o170000;
        if ftype == 0o040000 {
            out.push((cs.clone(), 1, level, st)); // FTS_D
            if let Ok(rd) = std::fs::read_dir(p) {
                for ent in rd.flatten() {
                    walk_fts(&ent.path(), level + 1, phys, out);
                }
            }
            out.push((cs, 6, level, st)); // FTS_DP
        } else if ftype == 0o120000 {
            out.push((cs, 12, level, st)); // FTS_SL
        } else {
            out.push((cs, 8, level, st)); // FTS_F
        }
    }
    let mut i = 0usize;
    loop {
        let ptr = unsafe { *path_argv.add(i) };
        if ptr.is_null() { break; }
        let s = unsafe { CStr::from_ptr(ptr) }.to_string_lossy();
        walk_fts(std::path::Path::new(s.as_ref()), 0, phys, &mut entries);
        i += 1;
    }
    Box::into_raw(Box::new(FtsStream {
        entries,
        idx: 0,
        cur: None,
        cur_stat: Box::new([0u8; 144]),
        cur_path: CString::default(),
    }))
}
extern "C" fn w_fts_read(ftsp: *mut FtsStream) -> *mut MacFtsEnt {
    if ftsp.is_null() { return std::ptr::null_mut(); }
    let s = unsafe { &mut *ftsp };
    if s.idx >= s.entries.len() {
        return std::ptr::null_mut();
    }
    let (path, info, level, st) = s.entries[s.idx].clone();
    s.idx += 1;
    *s.cur_stat = st;
    s.cur_path = path;
    let p_ptr = s.cur_path.as_ptr() as *mut c_char;
    let plen = s.cur_path.as_bytes().len() as u16;
    let ent = Box::new(MacFtsEnt {
        fts_cycle: std::ptr::null_mut(),
        fts_parent: std::ptr::null_mut(),
        fts_link: std::ptr::null_mut(),
        fts_number: 0,
        fts_pointer: std::ptr::null_mut(),
        fts_accpath: p_ptr,
        fts_path: p_ptr,
        fts_errno: 0,
        fts_symfd: -1,
        fts_pathlen: plen,
        fts_namelen: plen,
        fts_ino: u64::from_ne_bytes(st[8..16].try_into().unwrap_or([0; 8])),
        fts_dev: i32::from_ne_bytes(st[0..4].try_into().unwrap_or([0; 4])),
        fts_nlink: u16::from_ne_bytes([st[6], st[7]]),
        fts_level: level,
        fts_info: info,
        fts_flags: 0,
        fts_instr: 0,
        fts_statp: s.cur_stat.as_mut_ptr(),
        fts_name: [0],
    });
    let ptr = Box::into_raw(ent);
    if let Some(old) = s.cur.take() { drop(old); }
    s.cur = Some(unsafe { Box::from_raw(ptr) });
    ptr
}
extern "C" fn w_fts_close(ftsp: *mut FtsStream) -> i32 {
    if !ftsp.is_null() { unsafe { drop(Box::from_raw(ftsp)); } }
    0
}

// POSIX ndbm (<ndbm.h>) real file-backed key-value store
#[repr(C)]
#[derive(Clone, Copy)]
struct Datum { dptr: *mut u8, dsize: usize }
struct DbmHandle {
    path: String,
    map: std::collections::BTreeMap<Vec<u8>, Vec<u8>>,
    iter_keys: Vec<Vec<u8>>,
    iter_pos: usize,
    last_buf: Vec<u8>,
    err: i32,
    dirty: bool,
}
impl DbmHandle {
    fn save(&mut self) {
        if !self.dirty { return; }
        let mut out = Vec::new();
        out.extend_from_slice(b"OBDBM1\0\0");
        for (k, v) in &self.map {
            out.extend_from_slice(&(k.len() as u32).to_le_bytes());
            out.extend_from_slice(&(v.len() as u32).to_le_bytes());
            out.extend_from_slice(k);
            out.extend_from_slice(v);
        }
        if std::fs::write(&self.path, &out).is_err() { self.err = 1; }
        self.dirty = false;
    }
}
extern "C" fn w_dbm_open(file: *const c_char, open_flags: i32, _mode: i32) -> *mut DbmHandle {
    if file.is_null() { return std::ptr::null_mut(); }
    let base = unsafe { CStr::from_ptr(file) }.to_string_lossy();
    let path = format!("{base}.db");
    let mut map = std::collections::BTreeMap::new();
    if let Ok(data) = std::fs::read(&path) {
        if data.starts_with(b"OBDBM1\0\0") {
            let mut p = 8usize;
            while p + 8 <= data.len() {
                let kl = u32::from_le_bytes(data[p..p + 4].try_into().unwrap_or([0; 4])) as usize;
                let vl = u32::from_le_bytes(data[p + 4..p + 8].try_into().unwrap_or([0; 4])) as usize;
                p += 8;
                if p + kl + vl > data.len() { break; }
                map.insert(data[p..p + kl].to_vec(), data[p + kl..p + kl + vl].to_vec());
                p += kl + vl;
            }
        }
    } else if (open_flags & 0x200) == 0 {
        // O_CREAT (macOS 0x200) not set and file missing
        set_cur_errno(2);
        return std::ptr::null_mut();
    }
    Box::into_raw(Box::new(DbmHandle { path, map, iter_keys: Vec::new(), iter_pos: 0, last_buf: Vec::new(), err: 0, dirty: false }))
}
extern "C" fn w_dbm_close(db: *mut DbmHandle) {
    if !db.is_null() {
        let mut h = unsafe { Box::from_raw(db) };
        h.save();
    }
}
extern "C" fn w_dbm_fetch(db: *mut DbmHandle, key: Datum) -> Datum {
    if db.is_null() || key.dptr.is_null() { return Datum { dptr: std::ptr::null_mut(), dsize: 0 }; }
    let h = unsafe { &mut *db };
    let k = unsafe { std::slice::from_raw_parts(key.dptr, key.dsize) };
    if let Some(v) = h.map.get(k) {
        h.last_buf = v.clone();
        Datum { dptr: h.last_buf.as_mut_ptr(), dsize: h.last_buf.len() }
    } else {
        Datum { dptr: std::ptr::null_mut(), dsize: 0 }
    }
}
extern "C" fn w_dbm_store(db: *mut DbmHandle, key: Datum, content: Datum, mode: i32) -> i32 {
    if db.is_null() || key.dptr.is_null() { return -1; }
    let h = unsafe { &mut *db };
    let k = unsafe { std::slice::from_raw_parts(key.dptr, key.dsize) }.to_vec();
    if mode == 0 && h.map.contains_key(&k) { return 1; } // DBM_INSERT
    let v = if content.dptr.is_null() || content.dsize == 0 {
        Vec::new()
    } else {
        unsafe { std::slice::from_raw_parts(content.dptr, content.dsize) }.to_vec()
    };
    h.map.insert(k, v);
    h.dirty = true;
    h.save();
    0
}
extern "C" fn w_dbm_delete(db: *mut DbmHandle, key: Datum) -> i32 {
    if db.is_null() || key.dptr.is_null() { return -1; }
    let h = unsafe { &mut *db };
    let k = unsafe { std::slice::from_raw_parts(key.dptr, key.dsize) };
    if h.map.remove(k).is_some() { h.dirty = true; h.save(); 0 } else { -1 }
}
extern "C" fn w_dbm_firstkey(db: *mut DbmHandle) -> Datum {
    if db.is_null() { return Datum { dptr: std::ptr::null_mut(), dsize: 0 }; }
    let h = unsafe { &mut *db };
    h.iter_keys = h.map.keys().cloned().collect();
    h.iter_pos = 0;
    w_dbm_nextkey(db)
}
extern "C" fn w_dbm_nextkey(db: *mut DbmHandle) -> Datum {
    if db.is_null() { return Datum { dptr: std::ptr::null_mut(), dsize: 0 }; }
    let h = unsafe { &mut *db };
    if h.iter_pos >= h.iter_keys.len() {
        return Datum { dptr: std::ptr::null_mut(), dsize: 0 };
    }
    h.last_buf = h.iter_keys[h.iter_pos].clone();
    h.iter_pos += 1;
    Datum { dptr: h.last_buf.as_mut_ptr(), dsize: h.last_buf.len() }
}
extern "C" fn w_dbm_error(db: *mut DbmHandle) -> i32 {
    if db.is_null() { 0 } else { unsafe { (*db).err } }
}
extern "C" fn w_dbm_clearerr(db: *mut DbmHandle) -> i32 {
    if !db.is_null() { unsafe { (*db).err = 0 }; }
    0
}
extern "C" fn w_yp_err() -> i32 { 12 } // YPERR_NODOM (no NIS domain configured)
extern "C" fn w_yp_get_default_domain(out: *mut *mut c_char) -> i32 {
    if !out.is_null() { unsafe { *out = std::ptr::null_mut() }; }
    12
}
extern "C" fn w_yperr_string(_code: i32) -> *const c_char {
    c"Local domain name not set".as_ptr()
}

#[cfg(test)]
mod sigset_tests {
    use super::*;
    #[test]
    fn mac_sigset_is_32_bits_and_masks_round_trip() {
        // A Mac sigset_t is 4 bytes: writing it must never touch the next word.
        let mut buf = [0u32; 2];
        buf[1] = 0xdead_beef;
        assert_eq!(w_sigfillset(&mut buf[0]), 0);
        assert_eq!(buf[1], 0xdead_beef);
        assert_eq!(w_sigemptyset(&mut buf[0]), 0);
        assert_eq!(w_sigaddset(&mut buf[0], 30), 0); // macOS SIGUSR1 = 30
        assert_eq!(w_sigismember(&buf[0], 30), 1);
        assert_eq!(w_sigismember(&buf[0], 31), 0);
        assert_eq!(w_sigdelset(&mut buf[0], 30), 0);
        assert_eq!(buf[0], 0);
        assert_eq!(buf[1], 0xdead_beef);
        // block macOS SIGUSR1 (30) and read the mask back through Linux
        let set: u32 = 1 << 29;
        let mut old: u32 = 0;
        assert_eq!(w_sigprocmask(1, &set, &mut old), 0); // SIG_BLOCK
        let mut now: u32 = 0;
        assert_eq!(w_sigprocmask(1, std::ptr::null(), &mut now), 0);
        assert!(now & set != 0, "SIGUSR1 should be blocked, mask {now:#x}");
        assert_eq!(w_sigprocmask(3, &old, std::ptr::null_mut()), 0); // SIG_SETMASK restore
        assert_eq!(w_sigprocmask(9, &set, std::ptr::null_mut()), -1); // bad how
    }

    #[test]
    fn mac_sigaction_is_16_bytes_and_preserves_adjacent_canary() {
        assert_eq!(std::mem::size_of::<MacSigaction>(), 16);
        #[repr(C)]
        struct Guarded {
            act: MacSigaction,
            canary: u64,
        }
        let mut g = Guarded {
            act: MacSigaction { handler: 0, mask: 0, flags: 0 },
            canary: 0x1122_3344_5566_7788,
        };
        // Querying macOS SIGUSR2 (31) must write strictly 16 bytes and leave canary intact.
        assert_eq!(w_sigaction(31, std::ptr::null(), (&mut g.act as *mut MacSigaction) as *mut u8), 0);
        assert_eq!(g.canary, 0x1122_3344_5566_7788);
    }

    #[test]
    fn mac_sigaltstack_translates_layout() {
        let mut orig = MacStackT { ss_sp: std::ptr::null_mut(), ss_size: 0, ss_flags: 0, _pad: 0 };
        assert_eq!(w_sigaltstack(std::ptr::null(), (&mut orig as *mut MacStackT) as *mut c_void), 0);
        // Install a fresh 32 KiB altstack using macOS layout (ss_size before ss_flags),
        // read it back, verify exact field translation, then restore the thread's original altstack.
        let mut buf = vec![0u8; 32768];
        let custom = MacStackT {
            ss_sp: buf.as_mut_ptr() as *mut c_void,
            ss_size: buf.len(),
            ss_flags: 0,
            _pad: 0,
        };
        assert_eq!(w_sigaltstack((&custom as *const MacStackT) as *const c_void, std::ptr::null_mut()), 0);
        let mut cur = MacStackT { ss_sp: std::ptr::null_mut(), ss_size: 0, ss_flags: 0, _pad: 0 };
        assert_eq!(w_sigaltstack(std::ptr::null(), (&mut cur as *mut MacStackT) as *mut c_void), 0);
        assert_eq!(cur.ss_sp, custom.ss_sp);
        assert_eq!(cur.ss_size, custom.ss_size);
        assert_eq!(cur.ss_flags, 0);
        // Disable altstack with macOS SS_DISABLE (4) and verify Linux translates it back to 4.
        let dis = MacStackT { ss_sp: std::ptr::null_mut(), ss_size: 0, ss_flags: 4, _pad: 0 };
        assert_eq!(w_sigaltstack((&dis as *const MacStackT) as *const c_void, std::ptr::null_mut()), 0);
        let mut after_dis = MacStackT { ss_sp: std::ptr::null_mut(), ss_size: 0, ss_flags: 0, _pad: 0 };
        assert_eq!(w_sigaltstack(std::ptr::null(), (&mut after_dis as *mut MacStackT) as *mut c_void), 0);
        assert_ne!(after_dis.ss_flags & 4, 0, "expected macOS SS_DISABLE(4), got {:#x}", after_dis.ss_flags);
        assert_eq!(w_sigaltstack((&orig as *const MacStackT) as *const c_void, std::ptr::null_mut()), 0);
    }

    #[test]
    fn ucontext_translation_roundtrips_rip() {
        let mut linux_uc = [0u8; 256];
        let gregs = unsafe { linux_uc.as_mut_ptr().add(40) as *mut u64 };
        unsafe {
            gregs.add(13).write_unaligned(0xaaaa); // RAX
            gregs.add(15).write_unaligned(0x7fff_0000); // RSP
            gregs.add(16).write_unaligned(0x1000_1234); // RIP
            gregs.add(22).write_unaligned(0xdead_beef); // CR2
        }
        let mut mac_mc: MacMContext64 = unsafe { std::mem::zeroed() };
        let mut mac_uc: MacUContext64 = unsafe { std::mem::zeroed() };
        unsafe { linux_to_mac_ucontext(linux_uc.as_ptr() as *const c_void, &mut mac_uc, &mut mac_mc) };
        assert_eq!(mac_mc.rax, 0xaaaa);
        assert_eq!(mac_mc.rsp, 0x7fff_0000);
        assert_eq!(mac_mc.rip, 0x1000_1234);
        assert_eq!(mac_mc.faultvaddr, 0xdead_beef);
        assert_eq!(mac_uc.uc_mcontext, &mut mac_mc as *mut MacMContext64);
        // Simulate V8 trap handler advancing RIP to a landing pad and verify writeback.
        mac_mc.rip = 0x1000_9999;
        unsafe { mac_to_linux_ucontext(&mac_mc, linux_uc.as_mut_ptr() as *mut c_void) };
        assert_eq!(unsafe { gregs.add(16).read_unaligned() }, 0x1000_9999);
    }
}

#[cfg(test)]
mod bundle_case_tests {
    use super::*;

    #[test]
    fn an_apps_own_files_are_found_whatever_their_case() {
        let root = std::env::temp_dir().join(format!("obuntu-case-{}", std::process::id()));
        let dir = root.join("Some App.app/Contents/Resources/en-GB");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("Desktop.json"), b"{}").unwrap();
        std::fs::write(root.join("Outside.txt"), b"").unwrap();
        let c = |s: &str| CString::new(root.join(s).to_str().unwrap()).unwrap();
        let odd = c("Some App.app/Contents/resources/en-gb/desktop.json");
        assert_eq!(bundle_case(odd.as_ptr()).unwrap(), c("Some App.app/Contents/Resources/en-GB/Desktop.json"));
        let mut st = [0u8; 256];
        assert_eq!((w_access(odd.as_ptr(), 0), w_stat(odd.as_ptr(), st.as_mut_ptr())), (0, 0));
        let fd = w_open(odd.as_ptr(), 0, 0);
        assert!(fd >= 0);
        unsafe { lin::close(fd) };
        assert_eq!(w_access(c("Some App.app/Contents/Resources/fr/desktop.json").as_ptr(), 0), -1);
        assert_eq!(w_access(c("outside.txt").as_ptr(), 0), -1, "only inside app bundles");
        // Making a new file never picks another one.
        let new = c("Some App.app/Contents/Resources/en-GB/desktop.json");
        let fd = w_open(new.as_ptr(), 0x201, 0o600);
        assert!(fd >= 0 && dir.join("desktop.json").exists());
        unsafe { lin::close(fd) };
        std::fs::remove_dir_all(&root).unwrap();
    }
}
