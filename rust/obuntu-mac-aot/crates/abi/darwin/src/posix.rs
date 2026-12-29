//! POSIX / BSD / Darwin libc, `struct stat64`, `libm.so.6`, stack-protector, TLV, and pthread ABI.

use crate::xnu_syscall::darwin_to_linux_open_flags;
use std::collections::HashMap;
use std::ffi::{c_char, c_int, c_long, c_void, CStr};
use std::sync::atomic::{AtomicI64, AtomicU32, AtomicU64, Ordering};

/// Exact 64-bit Darwin `struct stat64` (144 bytes, `$INODE64` ABI).
#[repr(C)]
#[derive(Default)]
pub struct DarwinStat64 {
    pub st_dev: i32,
    pub st_mode: u16,
    pub st_nlink: u16,
    pub st_ino: u64,
    pub st_uid: u32,
    pub st_gid: u32,
    pub st_rdev: i32,
    pub _pad0: i32,
    pub st_atimespec: [i64; 2],
    pub st_mtimespec: [i64; 2],
    pub st_ctimespec: [i64; 2],
    pub st_birthtimespec: [i64; 2],
    pub st_size: i64,
    pub st_blocks: i64,
    pub st_blksize: i32,
    pub st_flags: u32,
    pub st_gen: u32,
    pub st_lspare: i32,
    pub st_qspare: [i64; 2],
}

const _: () = assert!(std::mem::size_of::<DarwinStat64>() == 144);

/// Exact Linux x86_64 `struct stat` (144 bytes).
#[repr(C)]
#[derive(Default)]
struct LinuxStat {
    st_dev: u64,
    st_ino: u64,
    st_nlink: u64,
    st_mode: u32,
    st_uid: u32,
    st_gid: u32,
    _pad0: i32,
    st_rdev: u64,
    st_size: i64,
    st_blksize: i64,
    st_blocks: i64,
    st_atime: i64,
    st_atime_nsec: i64,
    st_mtime: i64,
    st_mtime_nsec: i64,
    st_ctime: i64,
    st_ctime_nsec: i64,
    _unused: [i64; 3],
}

const _: () = assert!(std::mem::size_of::<LinuxStat>() == 144);

fn convert_stat(src: &LinuxStat, dst: &mut DarwinStat64) {
    dst.st_dev = src.st_dev as i32;
    dst.st_mode = src.st_mode as u16;
    dst.st_nlink = src.st_nlink as u16;
    dst.st_ino = src.st_ino;
    dst.st_uid = src.st_uid;
    dst.st_gid = src.st_gid;
    dst.st_rdev = src.st_rdev as i32;
    dst.st_atimespec = [src.st_atime, src.st_atime_nsec];
    dst.st_mtimespec = [src.st_mtime, src.st_mtime_nsec];
    dst.st_ctimespec = [src.st_ctime, src.st_ctime_nsec];
    dst.st_birthtimespec = [src.st_ctime, src.st_ctime_nsec];
    dst.st_size = src.st_size;
    dst.st_blocks = src.st_blocks;
    dst.st_blksize = src.st_blksize as i32;
    dst.st_flags = 0;
    dst.st_gen = 0;
}

extern "C" {
    fn syscall(num: i64, ...) -> i64;
    fn dlopen(filename: *const c_char, flags: c_int) -> *mut c_void;
    fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
    fn getrandom(buf: *mut c_void, len: usize, flags: u32) -> isize;
    fn abort() -> !;
    fn _exit(status: c_int) -> !;
    pub static mut environ: *mut *mut c_char;
}

pub extern "C" fn darwin_stat64(path: *const c_char, out: *mut DarwinStat64) -> c_int {
    if path.is_null() || out.is_null() {
        return -1;
    }
    let mut ls = LinuxStat::default();
    let rc = unsafe { syscall(4, path, &mut ls as *mut LinuxStat) }; // SYS_stat = 4
    if rc == 0 {
        convert_stat(&ls, unsafe { &mut *out });
        0
    } else {
        translate_last_errno();
        -1
    }
}

pub extern "C" fn darwin_fstat64(fd: c_int, out: *mut DarwinStat64) -> c_int {
    if out.is_null() {
        return -1;
    }
    let mut ls = LinuxStat::default();
    let rc = unsafe { syscall(5, fd as i64, &mut ls as *mut LinuxStat) }; // SYS_fstat = 5
    if rc == 0 {
        convert_stat(&ls, unsafe { &mut *out });
        0
    } else {
        translate_last_errno();
        -1
    }
}

pub extern "C" fn darwin_lstat64(path: *const c_char, out: *mut DarwinStat64) -> c_int {
    if path.is_null() || out.is_null() {
        return -1;
    }
    let mut ls = LinuxStat::default();
    let rc = unsafe { syscall(6, path, &mut ls as *mut LinuxStat) }; // SYS_lstat = 6
    if rc == 0 {
        convert_stat(&ls, unsafe { &mut *out });
        0
    } else {
        translate_last_errno();
        -1
    }
}

pub extern "C" fn darwin_fstatat64(dirfd: c_int, path: *const c_char, out: *mut DarwinStat64, flags: c_int) -> c_int {
    if path.is_null() || out.is_null() {
        return -1;
    }
    let ldirfd = if dirfd == -2 { -100 } else { dirfd }; // Darwin AT_FDCWD (-2) -> Linux (-100)
    let mut lflags = 0;
    if (flags & 0x0020) != 0 {
        lflags |= 0x0100; // Darwin AT_SYMLINK_NOFOLLOW (0x20) -> Linux (0x100)
    }
    let mut ls = LinuxStat::default();
    let rc = unsafe { syscall(262, ldirfd as i64, path, &mut ls as *mut LinuxStat, lflags as i64) }; // SYS_newfstatat = 262
    if rc == 0 {
        convert_stat(&ls, unsafe { &mut *out });
        0
    } else {
        translate_last_errno();
        -1
    }
}

pub extern "C" fn darwin_mmap(
    addr: *mut c_void,
    len: usize,
    prot: c_int,
    flags: c_int,
    fd: c_int,
    offset: i64,
) -> *mut c_void {
    let mut lflags: c_int = 0;
    if (flags & 0x0001) != 0 { lflags |= 0x01; } // MAP_SHARED
    if (flags & 0x0002) != 0 { lflags |= 0x02; } // MAP_PRIVATE
    if (flags & 0x0010) != 0 { lflags |= 0x10; } // MAP_FIXED
    if (flags & 0x1000) != 0 { lflags |= 0x20; } // Darwin MAP_ANON (0x1000) -> Linux MAP_ANONYMOUS (0x20)!
    if (flags & 0x0040) != 0 { lflags |= 0x4000; } // MAP_NORESERVE
    let Some(watch) = arm64_memory() else {
        // SAFETY: the program's own request.
        let r = unsafe { syscall(9, addr as i64, len as i64, prot as i64, lflags as i64, fd as i64, offset) };
        if r == -1 {
            translate_last_errno();
        }
        return r as usize as *mut c_void;
    };
    // Programs for Apple's chips count on pages of 16 KB.
    const PAGE: usize = 16384;
    const FIXED: c_int = 0x10;
    let host = (prot & !PROT_EXEC) | if prot & PROT_EXEC != 0 { PROT_READ } else { 0 };
    let map = |at: usize, len: usize, flags: c_int| {
        // SAFETY: the program's own request.
        unsafe { syscall(9, at as i64, len as i64, host as i64, flags as i64, fd as i64, offset) }
    };
    let mut r = map(addr as usize, len, lflags);
    if r != -1 && r as usize % PAGE != 0 && lflags & FIXED == 0 {
        // SAFETY: gives back what was just mapped, and then what is around the aligned part.
        unsafe {
            syscall(11, r, len as i64);
            let room = syscall(9, 0i64, (len + PAGE) as i64, 0i64, 0x4022i64, -1i64, 0i64);
            r = room;
            if room != -1 {
                let at = (room as usize).next_multiple_of(PAGE);
                let end = at + len.next_multiple_of(4096);
                r = map(at, len, lflags | FIXED);
                if at > room as usize {
                    syscall(11, room, (at - room as usize) as i64);
                }
                let last = (room as usize + len + PAGE).next_multiple_of(4096);
                if last > end {
                    syscall(11, end as i64, (last - end) as i64);
                }
            }
        }
    }
    if r == -1 {
        translate_last_errno();
    } else {
        watch(r as usize, len, prot & PROT_EXEC != 0);
    }
    r as usize as *mut c_void
}

const PROT_READ: c_int = 1;
const PROT_EXEC: c_int = 4;

/// Told when a program for Apple's chips makes memory executable, or takes that back. The memory
/// itself never becomes executable: what is in it cannot run here as it is.
static ARM64_MEMORY: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
pub fn set_arm64_memory(f: fn(usize, usize, bool)) {
    ARM64_MEMORY.store(f as usize, std::sync::atomic::Ordering::Release);
}
fn arm64_memory() -> Option<fn(usize, usize, bool)> {
    let f = ARM64_MEMORY.load(std::sync::atomic::Ordering::Acquire);
    // SAFETY: only ever set to such a function.
    (f != 0).then(|| unsafe { std::mem::transmute(f) })
}

pub extern "C" fn darwin_mprotect(at: *mut c_void, len: usize, prot: c_int) -> c_int {
    extern "C" {
        fn mprotect(at: *mut c_void, len: usize, prot: c_int) -> c_int;
    }
    let watch = arm64_memory();
    let host = if watch.is_some() && prot & PROT_EXEC != 0 { prot & !PROT_EXEC | PROT_READ } else { prot };
    // SAFETY: the program's own memory.
    let r = unsafe { mprotect(at, len, host) };
    if r != 0 {
        translate_last_errno();
    } else if let Some(watch) = watch {
        // Taking the right to run away while it writes is no reason to forget the code.
        if prot & PROT_EXEC != 0 {
            watch(at as usize, len, true);
        }
    }
    r
}

#[inline]
fn darwin_to_linux_at_fd(dirfd: c_int) -> c_int {
    if dirfd == -2 { -100 } else { dirfd }
}

pub extern "C" fn darwin_open(path: *const c_char, flags: c_int, mode: u32) -> c_int {
    let lf = darwin_to_linux_open_flags(flags);
    let r = unsafe { syscall(257, -100i64, path, lf as i64, mode as i64) }; // SYS_openat
    if r < 0 {
        translate_last_errno();
        -1
    } else {
        r as c_int
    }
}

pub extern "C" fn darwin_openat(dirfd: c_int, path: *const c_char, flags: c_int, mode: u32) -> c_int {
    let lfd = darwin_to_linux_at_fd(dirfd);
    let lf = darwin_to_linux_open_flags(flags);
    let r = unsafe { syscall(257, lfd as i64, path, lf as i64, mode as i64) }; // SYS_openat
    if r < 0 {
        translate_last_errno();
        -1
    } else {
        r as c_int
    }
}

pub extern "C" fn darwin_unlinkat(dirfd: c_int, path: *const c_char, flags: c_int) -> c_int {
    let lfd = darwin_to_linux_at_fd(dirfd);
    let lflags = if (flags & 0x80) != 0 { 0x200 } else { 0 }; // Darwin AT_REMOVEDIR -> Linux
    let r = unsafe { syscall(263, lfd as i64, path, lflags as i64) }; // SYS_unlinkat
    if r < 0 {
        translate_last_errno();
        -1
    } else {
        0
    }
}

pub extern "C" fn darwin_mkdirat(dirfd: c_int, path: *const c_char, mode: u32) -> c_int {
    let lfd = darwin_to_linux_at_fd(dirfd);
    let r = unsafe { syscall(258, lfd as i64, path, mode as i64) }; // SYS_mkdirat
    if r < 0 {
        translate_last_errno();
        -1
    } else {
        0
    }
}

pub extern "C" fn darwin_renameat(oldfd: c_int, oldpath: *const c_char, newfd: c_int, newpath: *const c_char) -> c_int {
    let r = unsafe { syscall(264, darwin_to_linux_at_fd(oldfd) as i64, oldpath, darwin_to_linux_at_fd(newfd) as i64, newpath) };
    if r < 0 {
        translate_last_errno();
        -1
    } else {
        0
    }
}

pub extern "C" fn darwin_readlinkat(
    dirfd: c_int,
    path: *const c_char,
    buf: *mut c_char,
    bufsiz: usize,
) -> isize {
    let lfd = darwin_to_linux_at_fd(dirfd);
    let r = unsafe { syscall(267, lfd as i64, path, buf, bufsiz as i64) }; // SYS_readlinkat
    if r < 0 {
        translate_last_errno();
        -1
    } else {
        r as isize
    }
}

/// Darwin `realpath` / `realpath$DARWIN_EXTSN`: respects Darwin's 1024-byte `PATH_MAX` when
/// `resolved` is non-NULL and allocates via `malloc` when `resolved` is NULL.
pub extern "C" fn darwin_realpath(path: *const c_char, resolved: *mut c_char) -> *mut c_char {
    if path.is_null() {
        unsafe { *crate::darwin_error() = 22; } // EINVAL
        return std::ptr::null_mut();
    }
    unsafe extern "C" {
        fn realpath(path: *const c_char, resolved: *mut c_char) -> *mut c_char;
        fn free(p: *mut c_void);
    }
    let raw = unsafe { realpath(path, std::ptr::null_mut()) };
    if raw.is_null() {
        translate_last_errno();
        return std::ptr::null_mut();
    }
    if resolved.is_null() {
        return raw;
    }
    let bytes = unsafe { CStr::from_ptr(raw).to_bytes() };
    if bytes.len() >= 1024 {
        unsafe {
            free(raw as *mut c_void);
            *crate::darwin_error() = 63; // Darwin ENAMETOOLONG
        }
        return std::ptr::null_mut();
    }
    unsafe {
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), resolved as *mut u8, bytes.len());
        *resolved.add(bytes.len()) = 0;
        free(raw as *mut c_void);
    }
    resolved
}

#[repr(C)]
struct DarwinFlock {
    l_start: i64,
    l_len: i64,
    l_pid: i32,
    l_type: i16,
    l_whence: i16,
}

#[repr(C)]
struct LinuxFlock {
    l_type: i16,
    l_whence: i16,
    _pad0: i32,
    l_start: i64,
    l_len: i64,
    l_pid: i32,
    _pad1: i32,
}

const _: () = assert!(std::mem::size_of::<DarwinFlock>() == 24);
const _: () = assert!(std::mem::size_of::<LinuxFlock>() == 32);

pub extern "C" fn darwin_fcntl(fd: c_int, cmd: c_int, arg: isize) -> c_int {
    unsafe extern "C" { fn fsync(fd: c_int) -> c_int; }
    match cmd {
        // Darwin F_GETPATH (50) & F_GETPATH_NOFIRMLINK (102): write NUL-terminated path into `char[MAXPATHLEN]`
        50 | 102 => {
            if arg == 0 {
                unsafe { *crate::darwin_error() = 14; } // EFAULT
                return -1;
            }
            let link = format!("/proc/self/fd/{fd}");
            match std::fs::read_link(&link) {
                Ok(target) => {
                    use std::os::unix::ffi::OsStrExt;
                    let raw = target.as_os_str().as_bytes();
                    let cleaned = raw.strip_suffix(b" (deleted)").unwrap_or(raw);
                    let n = cleaned.len().min(1023);
                    let dst = arg as *mut u8;
                    unsafe {
                        if n > 0 {
                            std::ptr::copy_nonoverlapping(cleaned.as_ptr(), dst, n);
                        }
                        *dst.add(n) = 0;
                    }
                    0
                }
                Err(_) => {
                    unsafe { *crate::darwin_error() = 9; } // EBADF
                    -1
                }
            }
        }
        // Darwin F_FULLFSYNC (51) / F_BARRIERFSYNC (85)
        51 | 85 => {
            let rc = unsafe { fsync(fd) };
            if rc < 0 {
                translate_last_errno();
                -1
            } else {
                0
            }
        }
        // Darwin F_GETLK (7) / F_SETLK (8) / F_SETLKW (9) -> Linux 5 / 6 / 7 with struct flock translation
        7 | 8 | 9 => {
            if arg == 0 {
                unsafe { *crate::darwin_error() = 22; } // EINVAL
                return -1;
            }
            let dfl = unsafe { &mut *(arg as *mut DarwinFlock) };
            let ltype = match dfl.l_type {
                1 => 0, // Darwin F_RDLCK (1) -> Linux F_RDLCK (0)
                3 => 1, // Darwin F_WRLCK (3) -> Linux F_WRLCK (1)
                2 => 2, // Darwin F_UNLCK (2) -> Linux F_UNLCK (2)
                other => other,
            };
            let mut lfl = LinuxFlock {
                l_type: ltype,
                l_whence: dfl.l_whence,
                _pad0: 0,
                l_start: dfl.l_start,
                l_len: dfl.l_len,
                l_pid: dfl.l_pid,
                _pad1: 0,
            };
            let lcmd = match cmd { 7 => 5, 8 => 6, _ => 7 };
            let r = unsafe { syscall(72, fd as i64, lcmd as i64, &mut lfl as *mut LinuxFlock as i64) };
            if r < 0 {
                translate_last_errno();
                return -1;
            }
            if cmd == 7 {
                dfl.l_start = lfl.l_start;
                dfl.l_len = lfl.l_len;
                dfl.l_pid = lfl.l_pid;
                dfl.l_whence = lfl.l_whence;
                dfl.l_type = match lfl.l_type {
                    0 => 1, // Linux F_RDLCK (0) -> Darwin F_RDLCK (1)
                    1 => 3, // Linux F_WRLCK (1) -> Darwin F_WRLCK (3)
                    2 => 2, // Linux F_UNLCK (2) -> Darwin F_UNLCK (2)
                    other => other,
                };
            }
            r as c_int
        }
        // Advisory hints: F_PREALLOCATE (42), F_RDAHEAD (44), F_NOCACHE (48), F_SINGLE_WRITER (62),
        // F_SETNOSIGPIPE (73), F_GETNOSIGPIPE (74)
        42 | 44 | 48 | 62 | 73 | 74 => 0,
        0 | 1 | 2 | 3 | 4 | 67 => {
            let linux_cmd = if cmd == 67 { 1030 } else { cmd }; // F_DUPFD_CLOEXEC -> 1030
            let linux_arg = if cmd == 4 { darwin_to_linux_open_flags(arg as c_int) as isize } else { arg };
            let r = unsafe { syscall(72, fd as i64, linux_cmd as i64, linux_arg as i64) }; // SYS_fcntl
            if r < 0 {
                translate_last_errno();
                return -1;
            }
            if cmd == 3 {
                // Translate Linux F_GETFL flags back to Darwin O_* bits
                let lf = r as c_int;
                let mut df = lf & 3;
                if (lf & 0o2000) != 0 { df |= 0x0008; } // O_APPEND
                if (lf & 0o4000) != 0 { df |= 0x0004; } // O_NONBLOCK
                return df;
            }
            r as c_int
        }
        _ => {
            unsafe { *crate::darwin_error() = 22; } // EINVAL
            -1
        }
    }
}

pub extern "C" fn darwin_arc4random() -> u32 {
    let mut v = 0u32;
    unsafe { getrandom(&mut v as *mut u32 as *mut c_void, 4, 0); }
    v
}

pub extern "C" fn darwin_arc4random_buf(buf: *mut c_void, nbytes: usize) {
    if !buf.is_null() && nbytes > 0 {
        unsafe { getrandom(buf, nbytes, 0); }
    }
}

pub extern "C" fn darwin_arc4random_uniform(upper: u32) -> u32 {
    if upper < 2 { 0 } else { darwin_arc4random() % upper }
}

pub extern "C" fn darwin_memset_pattern16(dst: *mut u8, pat16: *const u8, len: usize) {
    if dst.is_null() || pat16.is_null() || len == 0 {
        return;
    }
    let pat = unsafe { std::slice::from_raw_parts(pat16, 16) };
    let out = unsafe { std::slice::from_raw_parts_mut(dst, len) };
    for (i, b) in out.iter_mut().enumerate() {
        *b = pat[i & 15];
    }
}

pub extern "C" fn darwin_exp10(x: f64) -> f64 {
    10.0f64.powf(x)
}

pub extern "C" fn darwin_exp10f(x: f32) -> f32 {
    10.0f32.powf(x)
}

/// System V AMD64 / AAPCS64 two-double return (`xmm0` = sin, `xmm1` = cos) for `___sincos_stret`.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct SinCos {
    pub s: f64,
    pub c: f64,
}

/// System V AMD64 / AAPCS64 two-float return (`xmm0` packed `[s, c]`) for `___sincosf_stret`.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct SinCosF {
    pub s: f32,
    pub c: f32,
}

pub extern "C" fn darwin_sincos_stret(x: f64) -> SinCos {
    SinCos { s: x.sin(), c: x.cos() }
}

pub extern "C" fn darwin_sincosf_stret(x: f32) -> SinCosF {
    SinCosF { s: x.sin(), c: x.cos() }
}

/// Darwin `<math.h>` `___fpclassifyd`: FP_NAN=1, FP_INFINITE=2, FP_ZERO=3, FP_NORMAL=4, FP_SUBNORMAL=5.
pub extern "C" fn darwin_fpclassifyd(x: f64) -> c_int {
    match x.classify() {
        std::num::FpCategory::Nan => 1,
        std::num::FpCategory::Infinite => 2,
        std::num::FpCategory::Zero => 3,
        std::num::FpCategory::Normal => 4,
        std::num::FpCategory::Subnormal => 5,
    }
}

pub extern "C" fn darwin_isfinited(x: f64) -> c_int {
    i32::from(x.is_finite())
}

pub extern "C" fn darwin_ns_get_environ() -> *mut *mut *mut c_char {
    std::ptr::addr_of_mut!(environ)
}

pub static STACK_CHK_GUARD: AtomicU64 = AtomicU64::new(0x00ab_cd12_34ef_5678);

pub extern "C" fn darwin_stack_chk_fail() -> ! {
    eprintln!("obuntu-mac-aot: stack protector check failed");
    unsafe { abort() }
}

#[cfg(target_arch = "x86_64")]
std::arch::global_asm!(
    ".globl obuntu_darwin_chkstk_x64",
    "obuntu_darwin_chkstk_x64:",
    "ret",
);

extern "C" {
    #[cfg(target_arch = "x86_64")]
    fn obuntu_darwin_chkstk_x64();
}

pub fn darwin_chkstk_addr() -> usize {
    #[cfg(target_arch = "x86_64")]
    { obuntu_darwin_chkstk_x64 as *const () as usize }
    #[cfg(not(target_arch = "x86_64"))]
    { darwin_chkstk as *const () as usize }
}

pub extern "C" fn darwin_chkstk() {
    // Fallback for non-x86_64 hosts; x86_64 uses `obuntu_darwin_chkstk_x64` (`ret`) preserving all regs.
}

pub extern "C" fn darwin_assert_rtn(
    func: *const c_char,
    file: *const c_char,
    line: c_int,
    expr: *const c_char,
) -> ! {
    let f = if func.is_null() { "?" } else { unsafe { CStr::from_ptr(func).to_str().unwrap_or("?") } };
    let fl = if file.is_null() { "?" } else { unsafe { CStr::from_ptr(file).to_str().unwrap_or("?") } };
    let e = if expr.is_null() { "?" } else { unsafe { CStr::from_ptr(expr).to_str().unwrap_or("?") } };
    eprintln!("Assertion failed: ({e}), function {f}, file {fl}, line {line}.");
    unsafe { abort() }
}

pub extern "C" fn darwin_tlv_bootstrap() -> ! {
    eprintln!("obuntu-mac-aot: uninitialized TLV descriptor called");
    unsafe { abort() }
}

pub extern "C" fn darwin_dyld_stub_binder() {}

/// Darwin `struct tlv_descriptor` (24 bytes): `{ thunk, key, offset }`.
#[repr(C)]
pub struct TlvDescriptor {
    pub thunk: usize,
    pub key: usize,
    pub offset: usize,
}

static TLV_TEMPLATES: std::sync::OnceLock<std::sync::Mutex<HashMap<u32, (usize, Vec<u8>)>>> =
    std::sync::OnceLock::new();

pub fn register_tlv_template(key: u32, total_size: usize, init_data: Vec<u8>) {
    TLV_TEMPLATES
        .get_or_init(|| std::sync::Mutex::new(HashMap::new()))
        .lock()
        .unwrap()
        .insert(key, (total_size.max(init_data.len()).max(65536), init_data));
}

/// Real Darwin TLV getter thunk (`void* tlv_get_addr(tlv_descriptor*)`): allocates per-thread
/// storage lazily via `pthread_key` using the image's exact `__thread_data + __thread_bss` template
/// size & initializers, and returns `base + desc.offset`.
#[no_mangle]
pub extern "C" fn obuntu_darwin_tlv_get_addr_impl(desc: *mut TlvDescriptor) -> *mut c_void {
    if desc.is_null() {
        return std::ptr::null_mut();
    }
    extern "C" {
        fn pthread_getspecific(key: u32) -> *mut c_void;
        fn pthread_setspecific(key: u32, val: *const c_void) -> c_int;
        fn calloc(n: usize, sz: usize) -> *mut c_void;
    }
    unsafe {
        let key = (*desc).key as u32;
        let off = (*desc).offset;
        let mut base = pthread_getspecific(key);
        if base.is_null() {
            let (tpl_sz, init_data) = TLV_TEMPLATES
                .get()
                .and_then(|m| m.lock().ok())
                .and_then(|m| m.get(&key).cloned())
                .unwrap_or((262_144, Vec::new()));
            let sz = tpl_sz.max(off.saturating_add(65536));
            base = calloc(1, sz);
            if !base.is_null() && !init_data.is_empty() {
                std::ptr::copy_nonoverlapping(init_data.as_ptr(), base as *mut u8, init_data.len().min(sz));
            }
            pthread_setspecific(key, base);
        }
        (base as *mut u8).add(off) as *mut c_void
    }
}

// Apple Darwin x86_64 `_tlv_get_addr` ABI wrapper: preserves ALL caller-saved GP registers
// (`rcx, rdx, rsi, rdi, r8, r9, r10, r11`) and `xmm0..xmm7`, modifying ONLY `rax`!
#[cfg(target_arch = "x86_64")]
std::arch::global_asm!(
    ".globl darwin_tlv_get_addr",
    ".type darwin_tlv_get_addr, @function",
    "darwin_tlv_get_addr:",
    "push rcx",
    "push rdx",
    "push rsi",
    "push rdi",
    "push r8",
    "push r9",
    "push r10",
    "push r11",
    "sub rsp, 136",
    "movdqu xmmword ptr [rsp + 0], xmm0",
    "movdqu xmmword ptr [rsp + 16], xmm1",
    "movdqu xmmword ptr [rsp + 32], xmm2",
    "movdqu xmmword ptr [rsp + 48], xmm3",
    "movdqu xmmword ptr [rsp + 64], xmm4",
    "movdqu xmmword ptr [rsp + 80], xmm5",
    "movdqu xmmword ptr [rsp + 96], xmm6",
    "movdqu xmmword ptr [rsp + 112], xmm7",
    "call obuntu_darwin_tlv_get_addr_impl",
    "movdqu xmm0, xmmword ptr [rsp + 0]",
    "movdqu xmm1, xmmword ptr [rsp + 16]",
    "movdqu xmm2, xmmword ptr [rsp + 32]",
    "movdqu xmm3, xmmword ptr [rsp + 48]",
    "movdqu xmm4, xmmword ptr [rsp + 64]",
    "movdqu xmm5, xmmword ptr [rsp + 80]",
    "movdqu xmm6, xmmword ptr [rsp + 96]",
    "movdqu xmm7, xmmword ptr [rsp + 112]",
    "add rsp, 136",
    "pop r11",
    "pop r10",
    "pop r9",
    "pop r8",
    "pop rdi",
    "pop rsi",
    "pop rdx",
    "pop rcx",
    "ret",
);

#[cfg(target_arch = "x86_64")]
extern "C" {
    pub fn darwin_tlv_get_addr(desc: *mut TlvDescriptor) -> *mut c_void;
}

pub extern "C" fn darwin_proc_pidpath(pid: c_int, buf: *mut c_char, bufsize: u32) -> c_int {
    if buf.is_null() || bufsize == 0 {
        return 0;
    }
    let link = if pid <= 0 || pid == std::process::id() as c_int {
        "/proc/self/exe".to_owned()
    } else {
        format!("/proc/{pid}/exe")
    };
    let Ok(target) = std::fs::read_link(link) else {
        return 0;
    };
    let s = target.to_string_lossy();
    let bytes = s.as_bytes();
    let n = bytes.len().min((bufsize as usize).saturating_sub(1));
    unsafe {
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), buf as *mut u8, n);
        *(buf.add(n)) = 0;
    }
    n as c_int
}

pub extern "C" fn darwin_proc_pidinfo(
    pid: c_int,
    flavor: c_int,
    _arg: u64,
    buffer: *mut c_void,
    buffersize: c_int,
) -> c_int {
    if buffer.is_null() || buffersize <= 0 {
        return 0;
    }
    let sz = buffersize as usize;
    unsafe { std::ptr::write_bytes(buffer as *mut u8, 0, sz); }
    let eff_pid = if pid <= 0 { std::process::id() as u32 } else { pid as u32 };
    // PROC_PIDTBSDINFO (3): 136-byte struct proc_bsdinfo
    if flavor == 3 && sz >= 136 {
        let base = buffer as *mut u8;
        let now_s = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(1_700_000_000);
        unsafe {
            *(base.add(8) as *mut u32) = 2; // SRUN
            *(base.add(12) as *mut u32) = eff_pid;
            *(base.add(16) as *mut u32) = 1; // ppid
            *(base.add(120) as *mut u64) = now_s;
            *(base.add(128) as *mut u64) = 0;
        }
        return 136;
    }
    sz.min(256) as c_int
}

pub extern "C" fn darwin_proc_name(pid: c_int, buf: *mut c_char, bufsize: u32) -> c_int {
    if buf.is_null() || bufsize == 0 { return 0; }
    let comm_path = if pid <= 0 || pid == std::process::id() as c_int {
        "/proc/self/comm".to_owned()
    } else {
        format!("/proc/{pid}/comm")
    };
    let name = std::fs::read_to_string(comm_path).unwrap_or_else(|_| "obuntu-mac-aot".into());
    let s = name.trim();
    let n = s.len().min((bufsize as usize).saturating_sub(1));
    unsafe {
        std::ptr::copy_nonoverlapping(s.as_ptr(), buf as *mut u8, n);
        *buf.add(n) = 0;
    }
    n as c_int
}

/// Spec-accurate Darwin `struct utsname` (5 × 256-byte fields = 1280 bytes; Linux uses 65-byte fields!).
pub extern "C" fn darwin_uname(buf: *mut u8) -> c_int {
    if buf.is_null() {
        return -1;
    }
    extern "C" {
        fn gethostname(name: *mut c_char, len: usize) -> c_int;
    }
    unsafe {
        std::ptr::write_bytes(buf, 0, 5 * 256);
        let write_field = |off: usize, s: &[u8]| {
            let n = s.len().min(255);
            std::ptr::copy_nonoverlapping(s.as_ptr(), buf.add(off), n);
        };
        write_field(0, b"Darwin");
        gethostname(buf.add(256) as *mut c_char, 255);
        write_field(512, crate::os_identity::DARWIN_RELEASE.as_bytes());
        write_field(768, crate::os_identity::DARWIN_KERNEL_VERSION.as_bytes());
        let machine: &[u8] = if crate::os_identity::guest_is_arm64() { b"arm64" } else { b"x86_64" };
        write_field(1024, machine);
    }
    0
}

pub extern "C" fn darwin_csops(_pid: c_int, ops: u32, useraddr: *mut u32, usersize: usize) -> c_int {
    if ops == 0 && !useraddr.is_null() && usersize >= 4 {
        // CS_VALID (0x1) | CS_HARD (0x100) | CS_KILL (0x200) | CS_RUNTIME (0x10000)
        unsafe { *useraddr = 0x0001_0301; }
        return 0;
    }
    extern "C" { fn __errno_location() -> *mut c_int; }
    unsafe { *__errno_location() = 95; } // Linux EOPNOTSUPP -> Darwin ENOTSUP (45)
    -1
}

pub extern "C" fn darwin_csops_audittoken(
    pid: c_int,
    ops: u32,
    useraddr: *mut u32,
    usersize: usize,
    _token: *mut c_void,
) -> c_int {
    darwin_csops(pid, ops, useraddr, usersize)
}

/// Darwin `<unistd.h>` `_SC_*` names mapped to glibc's numbering.
const DARWIN_TO_LINUX_SC: &[(c_int, c_int)] = &[
    (1, 0),     // _SC_ARG_MAX
    (2, 1),     // _SC_CHILD_MAX
    (3, 2),     // _SC_CLK_TCK
    (4, 3),     // _SC_NGROUPS_MAX
    (5, 4),     // _SC_OPEN_MAX
    (6, 7),     // _SC_JOB_CONTROL
    (7, 8),     // _SC_SAVED_IDS
    (8, 29),    // _SC_VERSION
    (9, 36),    // _SC_BC_BASE_MAX
    (10, 37),   // _SC_BC_DIM_MAX
    (11, 38),   // _SC_BC_SCALE_MAX
    (12, 39),   // _SC_BC_STRING_MAX
    (13, 40),   // _SC_COLL_WEIGHTS_MAX
    (14, 42),   // _SC_EXPR_NEST_MAX
    (15, 43),   // _SC_LINE_MAX
    (16, 44),   // _SC_RE_DUP_MAX
    (17, 46),   // _SC_2_VERSION
    (18, 47),   // _SC_2_C_BIND
    (19, 48),   // _SC_2_C_DEV
    (20, 95),   // _SC_2_CHAR_TERM
    (21, 49),   // _SC_2_FORT_DEV
    (22, 50),   // _SC_2_FORT_RUN
    (23, 52),   // _SC_2_LOCALEDEF
    (24, 51),   // _SC_2_SW_DEV
    (25, 97),   // _SC_2_UPE
    (26, 5),    // _SC_STREAM_MAX
    (27, 6),    // _SC_TZNAME_MAX
    (28, 12),   // _SC_ASYNCHRONOUS_IO
    (29, 30),   // _SC_PAGESIZE
    (30, 17),   // _SC_MEMLOCK
    (31, 18),   // _SC_MEMLOCK_RANGE
    (32, 19),   // _SC_MEMORY_PROTECTION
    (33, 20),   // _SC_MESSAGE_PASSING
    (34, 13),   // _SC_PRIORITIZED_IO
    (35, 10),   // _SC_PRIORITY_SCHEDULING
    (36, 9),    // _SC_REALTIME_SIGNALS
    (37, 21),   // _SC_SEMAPHORES
    (38, 15),   // _SC_FSYNC
    (39, 22),   // _SC_SHARED_MEMORY_OBJECTS
    (40, 14),   // _SC_SYNCHRONIZED_IO
    (41, 11),   // _SC_TIMERS
    (42, 23),   // _SC_AIO_LISTIO_MAX
    (43, 24),   // _SC_AIO_MAX
    (44, 25),   // _SC_AIO_PRIO_DELTA_MAX
    (45, 26),   // _SC_DELAYTIMER_MAX
    (46, 27),   // _SC_MQ_OPEN_MAX
    (47, 16),   // _SC_MAPPED_FILES
    (48, 31),   // _SC_RTSIG_MAX
    (49, 32),   // _SC_SEM_NSEMS_MAX
    (50, 33),   // _SC_SEM_VALUE_MAX
    (51, 34),   // _SC_SIGQUEUE_MAX
    (52, 35),   // _SC_TIMER_MAX
    (56, 60),   // _SC_IOV_MAX
    (57, 83),   // _SC_NPROCESSORS_CONF
    (58, 84),   // _SC_NPROCESSORS_ONLN
    (70, 69),   // _SC_GETGR_R_SIZE_MAX
    (71, 70),   // _SC_GETPW_R_SIZE_MAX
    (72, 180),  // _SC_HOST_NAME_MAX
    (73, 71),   // _SC_LOGIN_NAME_MAX
    (74, 149),  // _SC_MONOTONIC_CLOCK
    (86, 74),   // _SC_THREAD_KEYS_MAX
    (93, 75),   // _SC_THREAD_STACK_MIN
    (94, 76),   // _SC_THREAD_THREADS_MAX
    (101, 72),  // _SC_TTY_NAME_MAX
    (200, 85),  // _SC_PHYS_PAGES
];

/// Darwin `sysconf`: translates the name to glibc's numbering and returns the host's answer.
pub extern "C" fn darwin_sysconf(name: c_int) -> c_long {
    extern "C" {
        fn sysconf(name: c_int) -> c_long;
        fn __errno_location() -> *mut c_int;
    }
    match DARWIN_TO_LINUX_SC.iter().find(|(d, _)| *d == name) {
        Some(&(_, linux)) => unsafe { sysconf(linux) },
        None => {
            unsafe { *__errno_location() = 22 }; // EINVAL
            -1
        }
    }
}

pub extern "C" fn darwin_pathconf(path: *const c_char, name: c_int) -> c_long {
    let _ = path;
    match name {
        4 => 255,  // _PC_NAME_MAX
        5 => 4096, // _PC_PATH_MAX
        _ => 4096,
    }
}

/// Spec-accurate Darwin `pthread_once` (`pthread_once_t` starts with `_PTHREAD_ONCE_SIG_init = 0x30B1BCBA`
/// where bit 1 is set, which glibc's `pthread_once` mistakenly treats as already completed!).
pub extern "C" fn darwin_pthread_once(once_control: *mut AtomicI64, init_routine: extern "C" fn()) -> c_int {
    const DARWIN_ONCE_INIT: i64 = 0x30B1_BCBA;
    const DARWIN_ONCE_DONE: i64 = 0x4f42_4e54_444f_4e45; // "OBNTDONE"
    const DARWIN_ONCE_BUSY: i64 = 0x4f42_4e54_4255_5359; // "OBNTBUSY"
    if once_control.is_null() {
        return 22; // EINVAL
    }
    let cell = unsafe { &*once_control };
    loop {
        let v = cell.load(Ordering::Acquire);
        if v == DARWIN_ONCE_DONE {
            return 0;
        }
        if v == DARWIN_ONCE_INIT || v == 0 {
            if cell.compare_exchange(v, DARWIN_ONCE_BUSY, Ordering::AcqRel, Ordering::Acquire).is_ok() {
                init_routine();
                cell.store(DARWIN_ONCE_DONE, Ordering::Release);
                return 0;
            }
        } else {
            std::hint::spin_loop();
        }
    }
}

/// Spec-accurate Darwin `pthread_mutex_t` (64 bytes, static init magic `_PTHREAD_MUTEX_SIG_init = 0x32AAABA7`).
/// Uses the embedded 32-bit lock word at offset +8 directly with Linux `futex` (`os_unfair_lock`!).
pub extern "C" fn darwin_pthread_mutex_init(m: *mut u8, _attr: *const c_void) -> c_int {
    if !m.is_null() {
        unsafe { std::ptr::write_bytes(m, 0, 64); }
    }
    0
}

pub extern "C" fn darwin_pthread_mutex_lock(m: *mut u8) -> c_int {
    if m.is_null() { return 22; }
    let lock = unsafe { m.add(8) as *mut AtomicU32 };
    crate::sync::os_unfair_lock_lock(lock);
    0
}

pub extern "C" fn darwin_pthread_mutex_trylock(m: *mut u8) -> c_int {
    if m.is_null() { return 22; }
    let lock = unsafe { m.add(8) as *mut AtomicU32 };
    if crate::sync::os_unfair_lock_trylock(lock) { 0 } else { 16 } // EBUSY
}

pub extern "C" fn darwin_pthread_mutex_unlock(m: *mut u8) -> c_int {
    if m.is_null() { return 22; }
    let lock = unsafe { m.add(8) as *mut AtomicU32 };
    crate::sync::os_unfair_lock_unlock(lock);
    0
}

pub extern "C" fn darwin_pthread_mutex_destroy(_m: *mut u8) -> c_int {
    0
}

pub extern "C" fn darwin_memcpy_chk(dst: *mut u8, src: *const u8, len: usize, _dstlen: usize) -> *mut u8 {
    if !dst.is_null() && !src.is_null() && len > 0 {
        unsafe { std::ptr::copy_nonoverlapping(src, dst, len); }
    }
    dst
}

pub extern "C" fn darwin_memmove_chk(dst: *mut u8, src: *const u8, len: usize, _dstlen: usize) -> *mut u8 {
    if !dst.is_null() && !src.is_null() && len > 0 {
        unsafe { std::ptr::copy(src, dst, len); }
    }
    dst
}

pub extern "C" fn darwin_memset_chk(dst: *mut u8, val: c_int, len: usize, _dstlen: usize) -> *mut u8 {
    if !dst.is_null() && len > 0 {
        unsafe { std::ptr::write_bytes(dst, val as u8, len); }
    }
    dst
}

pub extern "C" fn darwin_strcpy_chk(dst: *mut c_char, src: *const c_char, _dstlen: usize) -> *mut c_char {
    if !dst.is_null() && !src.is_null() {
        let bytes = unsafe { CStr::from_ptr(src).to_bytes_with_nul() };
        unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), dst as *mut u8, bytes.len()); }
    }
    dst
}

pub extern "C" fn darwin_strncpy_chk(dst: *mut c_char, src: *const c_char, n: usize, _dstlen: usize) -> *mut c_char {
    if !dst.is_null() && !src.is_null() && n > 0 {
        let bytes = unsafe { CStr::from_ptr(src).to_bytes() };
        let copy_n = bytes.len().min(n);
        unsafe {
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), dst as *mut u8, copy_n);
            if copy_n < n {
                std::ptr::write_bytes((dst as *mut u8).add(copy_n), 0, n - copy_n);
            }
        }
    }
    dst
}

pub extern "C" fn darwin_strcat_chk(dst: *mut c_char, src: *const c_char, _dstlen: usize) -> *mut c_char {
    if !dst.is_null() && !src.is_null() {
        let dst_len = unsafe { CStr::from_ptr(dst).to_bytes().len() };
        let src_bytes = unsafe { CStr::from_ptr(src).to_bytes_with_nul() };
        unsafe {
            std::ptr::copy_nonoverlapping(
                src_bytes.as_ptr(),
                (dst as *mut u8).add(dst_len),
                src_bytes.len(),
            );
        }
    }
    dst
}

pub extern "C" fn darwin_strncat_chk(dst: *mut c_char, src: *const c_char, n: usize, _dstlen: usize) -> *mut c_char {
    if !dst.is_null() && !src.is_null() {
        let dst_len = unsafe { CStr::from_ptr(dst).to_bytes().len() };
        let src_bytes = unsafe { CStr::from_ptr(src).to_bytes() };
        let copy_n = src_bytes.len().min(n);
        unsafe {
            let out = (dst as *mut u8).add(dst_len);
            if copy_n > 0 {
                std::ptr::copy_nonoverlapping(src_bytes.as_ptr(), out, copy_n);
            }
            *out.add(copy_n) = 0;
        }
    }
    dst
}

/// Bind standard Linux glibc & `libm.so.6` functions directly into the Darwin symbol table.
pub fn register_glibc_and_libm(syms: &mut HashMap<&'static str, usize>) {
    let libc_names: &[(&'static str, &'static str)] = &[
        ("_strchr", "strchr"),
        ("_strrchr", "strrchr"),
        ("_strstr", "strstr"),
        ("_strcpy", "strcpy"),
        ("_strcat", "strcat"),
        ("_strncat", "strncat"),
        ("_strspn", "strspn"),
        ("_strcspn", "strcspn"),
        ("_strpbrk", "strpbrk"),
        ("_strtok", "strtok"),
        ("_strtol", "strtol"),
        ("_strtoul", "strtoul"),
        ("_strtoll", "strtoll"),
        ("_strtoull", "strtoull"),
        ("_strtod", "strtod"),
        ("_strtof", "strtof"),
        ("_atoi", "atoi"),
        ("_atol", "atol"),
        ("_atoll", "atoll"),
        ("_atof", "atof"),
        ("_memchr", "memchr"),
        ("_memmem", "memmem"),
        ("_qsort", "qsort"),
        ("_bsearch", "bsearch"),
        ("_strerror", "strerror"),
        ("_perror", "perror"),
        ("_dirname", "dirname"),
        ("_basename", "basename"),
        ("_realpath", "realpath"),
        ("_getcwd", "getcwd"),
        ("_chdir", "chdir"),
        ("_isatty", "isatty"),
        ("_access", "access"),
        ("_unlink", "unlink"),
        ("_mkdir", "mkdir"),
        ("_rmdir", "rmdir"),
        ("_rename", "rename"),
        ("_readlink", "readlink"),
        ("_mkdtemp", "mkdtemp"),
        ("_mkstemp", "mkstemp"),
        ("_setenv", "setenv"),
        ("_unsetenv", "unsetenv"),
        ("_time", "time"),
        ("_gettimeofday", "gettimeofday"),
        ("_gmtime_r", "gmtime_r"),
        ("_localtime_r", "localtime_r"),
        ("_mktime", "mktime"),
        ("_timegm", "timegm"),
        ("_strftime", "strftime"),
        ("_strptime", "strptime"),
        ("_raise", "raise"),
        ("_printf", "printf"),
        ("_snprintf", "snprintf"),
        ("_vsnprintf", "vsnprintf"),
        ("_sprintf", "sprintf"),
        ("___sprintf_chk", "__sprintf_chk"),
        ("___snprintf_chk", "__snprintf_chk"),
        ("_sscanf", "sscanf"),
        ("_putchar", "putchar"),
        ("_pthread_key_create", "pthread_key_create"),
        ("_pthread_key_delete", "pthread_key_delete"),
        ("_pthread_getspecific", "pthread_getspecific"),
        ("_pthread_setspecific", "pthread_setspecific"),
        ("_pthread_cond_init", "pthread_cond_init"),
        ("_pthread_cond_wait", "pthread_cond_wait"),
        ("_pthread_cond_signal", "pthread_cond_signal"),
        ("_pthread_cond_broadcast", "pthread_cond_broadcast"),
        ("_pthread_cond_destroy", "pthread_cond_destroy"),
        ("_pthread_rwlock_init", "pthread_rwlock_init"),
        ("_pthread_rwlock_rdlock", "pthread_rwlock_rdlock"),
        ("_pthread_rwlock_wrlock", "pthread_rwlock_wrlock"),
        ("_pthread_rwlock_unlock", "pthread_rwlock_unlock"),
        ("_pthread_rwlock_destroy", "pthread_rwlock_destroy"),
        ("_sysconf", "sysconf"),
        ("_getpagesize", "getpagesize"),
        ("_lseek", "lseek"),
        ("_dup", "dup"),
        ("_dup2", "dup2"),
        ("_pipe", "pipe"),
        ("_sleep", "sleep"),
        ("_nanosleep", "nanosleep"),
        ("_getopt", "getopt"),
        ("_getopt_long", "getopt_long"),
    ];
    let libc = unsafe { dlopen(b"libc.so.6\0".as_ptr() as *const c_char, 1) };
    if !libc.is_null() {
        for &(darwin_sym, linux_sym) in libc_names {
            let mut cname = Vec::with_capacity(linux_sym.len() + 1);
            cname.extend_from_slice(linux_sym.as_bytes());
            cname.push(0);
            let p = unsafe { dlsym(libc, cname.as_ptr() as *const c_char) };
            if !p.is_null() {
                syms.insert(darwin_sym, p as usize);
            }
        }
    }

    let libm_names: &[(&'static str, &'static str)] = &[
        ("_acos", "acos"), ("_acosh", "acosh"), ("_asin", "asin"), ("_asinh", "asinh"),
        ("_atan", "atan"), ("_atan2", "atan2"), ("_atanh", "atanh"), ("_cbrt", "cbrt"),
        ("_ceil", "ceil"), ("_cos", "cos"), ("_cosh", "cosh"), ("_erf", "erf"),
        ("_erfc", "erfc"), ("_exp", "exp"), ("_exp2", "exp2"), ("_expm1", "expm1"),
        ("_fabs", "fabs"), ("_fdim", "fdim"), ("_floor", "floor"), ("_fma", "fma"),
        ("_fmod", "fmod"), ("_frexp", "frexp"), ("_hypot", "hypot"), ("_j0", "j0"),
        ("_j1", "j1"), ("_jn", "jn"), ("_ldexp", "ldexp"), ("_lgamma", "lgamma"),
        ("_lgamma_r", "lgamma_r"), ("_log", "log"), ("_log10", "log10"), ("_log1p", "log1p"),
        ("_log2", "log2"), ("_logb", "logb"), ("_modf", "modf"), ("_nextafter", "nextafter"),
        ("_nexttoward", "nexttoward"), ("_pow", "pow"), ("_remainder", "remainder"),
        ("_round", "round"), ("_scalb", "scalb"), ("_scalbln", "scalbln"), ("_sin", "sin"),
        ("_sinh", "sinh"), ("_sqrt", "sqrt"), ("_tan", "tan"), ("_tanh", "tanh"),
        ("_tgamma", "tgamma"), ("_trunc", "trunc"), ("_y0", "y0"), ("_y1", "y1"), ("_yn", "yn"),
    ];
    let libm = unsafe { dlopen(b"libm.so.6\0".as_ptr() as *const c_char, 1) };
    if !libm.is_null() {
        for &(darwin_sym, linux_sym) in libm_names {
            let mut cname = Vec::with_capacity(linux_sym.len() + 1);
            cname.extend_from_slice(linux_sym.as_bytes());
            cname.push(0);
            let p = unsafe { dlsym(libm, cname.as_ptr() as *const c_char) };
            if !p.is_null() {
                syms.insert(darwin_sym, p as usize);
            }
        }
    }

    // Data & runtime symbols
    syms.insert("_environ", std::ptr::addr_of!(environ) as usize);
    syms.insert("___stack_chk_guard", (&STACK_CHK_GUARD as *const AtomicU64) as usize);
    syms.insert("___stack_chk_fail", darwin_stack_chk_fail as *const () as usize);
    syms.insert("____chkstk_darwin", darwin_chkstk_addr());
    syms.insert("___chkstk_darwin", darwin_chkstk_addr());
    syms.insert("___assert_rtn", darwin_assert_rtn as *const () as usize);
    syms.insert("__tlv_bootstrap", darwin_tlv_bootstrap as *const () as usize);
    syms.insert("dyld_stub_binder", darwin_dyld_stub_binder as *const () as usize);
    syms.insert("_stat", darwin_stat64 as *const () as usize);
    syms.insert("_stat$INODE64", darwin_stat64 as *const () as usize);
    syms.insert("_stat64", darwin_stat64 as *const () as usize);
    syms.insert("_fstat", darwin_fstat64 as *const () as usize);
    syms.insert("_fstat$INODE64", darwin_fstat64 as *const () as usize);
    syms.insert("_fstat64", darwin_fstat64 as *const () as usize);
    syms.insert("_lstat", darwin_lstat64 as *const () as usize);
    syms.insert("_lstat$INODE64", darwin_lstat64 as *const () as usize);
    syms.insert("_lstat64", darwin_lstat64 as *const () as usize);
    syms.insert("_fstatat", darwin_fstatat64 as *const () as usize);
    syms.insert("_fstatat$INODE64", darwin_fstatat64 as *const () as usize);
    syms.insert("_fstatat64", darwin_fstatat64 as *const () as usize);
    syms.insert("_statfs", darwin_statfs as *const () as usize);
    syms.insert("_statfs$INODE64", darwin_statfs as *const () as usize);
    syms.insert("_fstatfs", darwin_fstatfs as *const () as usize);
    syms.insert("_fstatfs$INODE64", darwin_fstatfs as *const () as usize);
    syms.insert("_statvfs", darwin_statvfs as *const () as usize);
    syms.insert("_fstatvfs", darwin_fstatvfs as *const () as usize);
    syms.insert("_confstr", darwin_confstr as *const () as usize);
    syms.insert("_getattrlist", darwin_getattrlist as *const () as usize);
    syms.insert("_setattrlist", darwin_getattrlist as *const () as usize);
    syms.insert("_fgetattrlist", darwin_getattrlist as *const () as usize);
    syms.insert("_fsetattrlist", darwin_getattrlist as *const () as usize);
    syms.insert("_open", darwin_open as *const () as usize);
    syms.insert("_open$NOCANCEL", darwin_open as *const () as usize);
    syms.insert("_openat", darwin_openat as *const () as usize);
    syms.insert("_openat$NOCANCEL", darwin_openat as *const () as usize);
    syms.insert("_fstatat", darwin_fstatat64 as *const () as usize);
    syms.insert("_fstatat64", darwin_fstatat64 as *const () as usize);
    syms.insert("_fstatat$INODE64", darwin_fstatat64 as *const () as usize);
    syms.insert("_unlinkat", darwin_unlinkat as *const () as usize);
    syms.insert("_mkdirat", darwin_mkdirat as *const () as usize);
    syms.insert("_renameat", darwin_renameat as *const () as usize);
    syms.insert("_readlinkat", darwin_readlinkat as *const () as usize);
    syms.insert("_realpath", darwin_realpath as *const () as usize);
    syms.insert("_realpath$DARWIN_EXTSN", darwin_realpath as *const () as usize);
    syms.insert("_mmap", darwin_mmap as *const () as usize);
    syms.insert("_mprotect", darwin_mprotect as *const () as usize);
    syms.insert("_munmap", darwin_munmap as *const () as usize);
    syms.insert("_fcntl", darwin_fcntl as *const () as usize);
    syms.insert("_fcntl$NOCANCEL", darwin_fcntl as *const () as usize);
    syms.insert("_ioctl", darwin_ioctl as *const () as usize);
    syms.insert("_arc4random", darwin_arc4random as *const () as usize);
    syms.insert("_arc4random_buf", darwin_arc4random_buf as *const () as usize);
    syms.insert("_arc4random_uniform", darwin_arc4random_uniform as *const () as usize);
    syms.insert("_memset_pattern16", darwin_memset_pattern16 as *const () as usize);
    syms.insert("___exp10", darwin_exp10 as *const () as usize);
    syms.insert("___exp10f", darwin_exp10f as *const () as usize);
    syms.insert("___sincos_stret", darwin_sincos_stret as *const () as usize);
    syms.insert("___sincosf_stret", darwin_sincosf_stret as *const () as usize);
    syms.insert("___fpclassifyd", darwin_fpclassifyd as *const () as usize);
    syms.insert("___isfinited", darwin_isfinited as *const () as usize);
    syms.insert("___tolower", crate::locale::darwin_tolower as *const () as usize);
    syms.insert("___toupper", crate::locale::darwin_toupper as *const () as usize);
    syms.insert("__NSGetEnviron", darwin_ns_get_environ as *const () as usize);
    syms.insert("__NSGetArgc", darwin_ns_get_argc as *const () as usize);
    syms.insert("__NSGetArgv", darwin_ns_get_argv as *const () as usize);
    syms.insert("__Exit", _exit as *const () as usize);
    syms.insert("__exit", _exit as *const () as usize);
    syms.insert("_proc_pidpath", darwin_proc_pidpath as *const () as usize);
    syms.insert("_proc_pidinfo", darwin_proc_pidinfo as *const () as usize);
    syms.insert("_proc_name", darwin_proc_name as *const () as usize);
    syms.insert("_uname", darwin_uname as *const () as usize);
    syms.insert("_csops", darwin_csops as *const () as usize);
    syms.insert("_csops_audittoken", darwin_csops_audittoken as *const () as usize);
    syms.insert("_pathconf", darwin_pathconf as *const () as usize);
    syms.insert("_sysconf", darwin_sysconf as *const () as usize);
    syms.insert("_atexit", crate::signals::darwin_atexit as *const () as usize);
    syms.insert("___cxa_atexit", crate::signals::darwin_cxa_atexit as *const () as usize);
    syms.insert("___cxa_finalize", crate::signals::darwin_cxa_finalize as *const () as usize);
    syms.insert("_pthread_once", darwin_pthread_once as *const () as usize);
    syms.insert("_pthread_mutex_init", darwin_pthread_mutex_init as *const () as usize);
    syms.insert("_pthread_mutex_lock", darwin_pthread_mutex_lock as *const () as usize);
    syms.insert("_pthread_mutex_trylock", darwin_pthread_mutex_trylock as *const () as usize);
    syms.insert("_pthread_mutex_unlock", darwin_pthread_mutex_unlock as *const () as usize);
    syms.insert("_pthread_mutex_destroy", darwin_pthread_mutex_destroy as *const () as usize);
    syms.insert("___memcpy_chk", darwin_memcpy_chk as *const () as usize);
    syms.insert("___memmove_chk", darwin_memmove_chk as *const () as usize);
    syms.insert("___memset_chk", darwin_memset_chk as *const () as usize);
    syms.insert("___strcpy_chk", darwin_strcpy_chk as *const () as usize);
    syms.insert("___strncpy_chk", darwin_strncpy_chk as *const () as usize);
    syms.insert("___strcat_chk", darwin_strcat_chk as *const () as usize);
    syms.insert("___strncat_chk", darwin_strncat_chk as *const () as usize);
    syms.insert("_getxattr", darwin_getxattr as *const () as usize);
    syms.insert("_fgetxattr", darwin_fgetxattr as *const () as usize);
    syms.insert("_setxattr", darwin_setxattr as *const () as usize);
    syms.insert("_fsetxattr", darwin_fsetxattr as *const () as usize);
    syms.insert("_listxattr", darwin_listxattr as *const () as usize);
    syms.insert("_flistxattr", darwin_flistxattr as *const () as usize);
    syms.insert("_removexattr", darwin_removexattr as *const () as usize);
    syms.insert("_fremovexattr", darwin_fremovexattr as *const () as usize);
    syms.insert("_strerror", darwin_strerror as *const () as usize);
    syms.insert("_strerror_r", darwin_strerror_r as *const () as usize);
    syms.insert("_getrlimit", darwin_getrlimit as *const () as usize);
    syms.insert("_setrlimit", darwin_setrlimit as *const () as usize);
    syms.insert("_getifaddrs", darwin_getifaddrs as *const () as usize);
    syms.insert("_freeifaddrs", darwin_freeifaddrs as *const () as usize);
    syms.insert("_change_fdguard_np", darwin_change_fdguard_np as *const () as usize);
    syms.insert("_read", darwin_read as *const () as usize);
    syms.insert("_read$NOCANCEL", darwin_read as *const () as usize);
    syms.insert("_write", darwin_write as *const () as usize);
    syms.insert("_write$NOCANCEL", darwin_write as *const () as usize);
    syms.insert("_pread", darwin_pread as *const () as usize);
    syms.insert("_pread$NOCANCEL", darwin_pread as *const () as usize);
    syms.insert("_pwrite", darwin_pwrite as *const () as usize);
    syms.insert("_pwrite$NOCANCEL", darwin_pwrite as *const () as usize);
    syms.insert("_readv", darwin_readv as *const () as usize);
    syms.insert("_readv$NOCANCEL", darwin_readv as *const () as usize);
    syms.insert("_writev", darwin_writev as *const () as usize);
    syms.insert("_writev$NOCANCEL", darwin_writev as *const () as usize);
    syms.insert("_poll", darwin_poll as *const () as usize);
    syms.insert("_poll$NOCANCEL", darwin_poll as *const () as usize);
    syms.insert("_select", darwin_select as *const () as usize);
    syms.insert("_select$1050", darwin_select as *const () as usize);
    syms.insert("_select$DARWIN_EXTSN", darwin_select as *const () as usize);
    syms.insert("_select$NOCANCEL", darwin_select as *const () as usize);
    syms.insert("_pipe", darwin_pipe as *const () as usize);
    syms.insert("_close", darwin_close as *const () as usize);
    syms.insert("_close$NOCANCEL", darwin_close as *const () as usize);
    syms.insert("_guarded_close_np", darwin_guarded_close_np as *const () as usize);
    syms.insert("_guarded_open_np", darwin_guarded_open_np as *const () as usize);
    syms.insert("_guarded_pwrite_np", darwin_guarded_pwrite_np as *const () as usize);
    syms.insert("_guarded_write_np", darwin_guarded_write_np as *const () as usize);
}

pub extern "C" fn darwin_change_fdguard_np(
    _fd: c_int,
    _guard: *const u64,
    _guardflags: u32,
    _nguard: *const u64,
    _nguardflags: u32,
    fdflagsp: *mut c_int,
) -> c_int {
    if !fdflagsp.is_null() {
        unsafe { *fdflagsp = 0; }
    }
    0
}

pub extern "C" fn darwin_munmap(addr: *mut c_void, len: usize) -> c_int {
    unsafe extern "C" {
        fn munmap(addr: *mut c_void, len: usize) -> c_int;
    }
    if !addr.is_null() && len > 0 {
        crate::mach_sys::untrack_mapped_shm_region(addr as u64, len as u64);
    }
    if let Some(watch) = arm64_memory() {
        watch(addr as usize, len, false);
    }
    let rc = unsafe { munmap(addr, len) };
    if rc < 0 {
        translate_last_errno();
    }
    rc
}

pub extern "C" fn darwin_close(fd: c_int) -> c_int {
    unsafe extern "C" {
        fn close(fd: c_int) -> c_int;
    }
    crate::kqueue::on_fd_closed(fd);
    let rc = unsafe { close(fd) };
    if rc < 0 {
        translate_last_errno();
    }
    rc
}

pub extern "C" fn darwin_guarded_close_np(fd: c_int, _guard: *const u64) -> c_int {
    darwin_close(fd)
}

pub extern "C" fn darwin_guarded_open_np(
    path: *const c_char,
    _guard: *const u64,
    _guardflags: u32,
    flags: c_int,
    mode: u32,
) -> c_int {
    darwin_open(path, flags, mode)
}

pub extern "C" fn darwin_read(fd: c_int, buf: *mut c_void, count: usize) -> isize {
    unsafe extern "C" {
        fn read(fd: c_int, buf: *mut c_void, count: usize) -> isize;
    }
    let rc = unsafe { read(fd, buf, count) };
    if rc < 0 {
        translate_last_errno();
    }
    rc
}

pub extern "C" fn darwin_write(fd: c_int, buf: *const c_void, count: usize) -> isize {
    unsafe extern "C" {
        fn write(fd: c_int, buf: *const c_void, count: usize) -> isize;
    }
    let rc = unsafe { write(fd, buf, count) };
    if rc < 0 {
        translate_last_errno();
    }
    rc
}

pub extern "C" fn darwin_pread(fd: c_int, buf: *mut c_void, count: usize, offset: i64) -> isize {
    unsafe extern "C" {
        fn pread(fd: c_int, buf: *mut c_void, count: usize, offset: i64) -> isize;
    }
    let rc = unsafe { pread(fd, buf, count, offset) };
    if rc < 0 {
        translate_last_errno();
    }
    rc
}

pub extern "C" fn darwin_pwrite(fd: c_int, buf: *const c_void, count: usize, offset: i64) -> isize {
    unsafe extern "C" {
        fn pwrite(fd: c_int, buf: *const c_void, count: usize, offset: i64) -> isize;
    }
    let rc = unsafe { pwrite(fd, buf, count, offset) };
    if rc < 0 {
        translate_last_errno();
    }
    rc
}

pub extern "C" fn darwin_readv(fd: c_int, iov: *const c_void, iovcnt: c_int) -> isize {
    unsafe extern "C" {
        fn readv(fd: c_int, iov: *const c_void, iovcnt: c_int) -> isize;
    }
    let rc = unsafe { readv(fd, iov, iovcnt) };
    if rc < 0 {
        translate_last_errno();
    }
    rc
}

pub extern "C" fn darwin_writev(fd: c_int, iov: *const c_void, iovcnt: c_int) -> isize {
    unsafe extern "C" {
        fn writev(fd: c_int, iov: *const c_void, iovcnt: c_int) -> isize;
    }
    let rc = unsafe { writev(fd, iov, iovcnt) };
    if rc < 0 {
        translate_last_errno();
    }
    rc
}

#[repr(C)]
struct PollFd {
    fd: c_int,
    events: i16,
    revents: i16,
}

pub extern "C" fn darwin_poll(fds: *mut c_void, nfds: usize, timeout: c_int) -> c_int {
    unsafe extern "C" {
        fn poll(fds: *mut PollFd, nfds: usize, timeout: c_int) -> c_int;
    }
    let rc = unsafe { poll(fds as *mut PollFd, nfds, timeout) };
    if rc < 0 {
        translate_last_errno();
    }
    rc
}

#[repr(C)]
struct DarwinTimeval {
    tv_sec: i64,
    tv_usec: i32,
    _pad: i32,
}

#[repr(C)]
struct LinuxTimeval {
    tv_sec: i64,
    tv_usec: i64,
}

pub extern "C" fn darwin_select(
    nfds: c_int,
    readfds: *mut c_void,
    writefds: *mut c_void,
    exceptfds: *mut c_void,
    timeout: *mut c_void,
) -> c_int {
    unsafe extern "C" {
        fn select(
            nfds: c_int,
            readfds: *mut c_void,
            writefds: *mut c_void,
            exceptfds: *mut c_void,
            timeout: *mut LinuxTimeval,
        ) -> c_int;
    }
    let mut ltv = LinuxTimeval { tv_sec: 0, tv_usec: 0 };
    let ltv_ptr = if timeout.is_null() {
        std::ptr::null_mut()
    } else {
        let dtv = unsafe { &*(timeout as *const DarwinTimeval) };
        ltv.tv_sec = dtv.tv_sec;
        ltv.tv_usec = dtv.tv_usec as i64;
        &mut ltv as *mut LinuxTimeval
    };
    let rc = unsafe { select(nfds, readfds, writefds, exceptfds, ltv_ptr) };
    if rc < 0 {
        translate_last_errno();
    }
    rc
}

pub extern "C" fn darwin_pipe(fds: *mut c_int) -> c_int {
    unsafe extern "C" {
        fn pipe(fds: *mut c_int) -> c_int;
    }
    let rc = unsafe { pipe(fds) };
    if rc < 0 {
        translate_last_errno();
    }
    rc
}

pub extern "C" fn darwin_guarded_pwrite_np(
    fd: c_int,
    _guard: *const u64,
    buf: *const c_void,
    nbyte: usize,
    offset: i64,
) -> isize {
    darwin_pwrite(fd, buf, nbyte, offset)
}

pub extern "C" fn darwin_guarded_write_np(
    fd: c_int,
    _guard: *const u64,
    buf: *const c_void,
    nbyte: usize,
) -> isize {
    darwin_write(fd, buf, nbyte)
}

const DARWIN_RLIM_INFINITY: u64 = 0x7fff_ffff_ffff_ffff;

fn darwin_rlimit_resource_to_linux(res: c_int) -> c_int {
    match res {
        0 => 0, // RLIMIT_CPU
        1 => 1, // RLIMIT_FSIZE
        2 => 2, // RLIMIT_DATA
        3 => 3, // RLIMIT_STACK
        4 => 4, // RLIMIT_CORE
        5 => 9, // Darwin RLIMIT_AS / RLIMIT_RSS (5) -> Linux RLIMIT_AS (9)
        6 => 8, // Darwin RLIMIT_MEMLOCK (6) -> Linux RLIMIT_MEMLOCK (8)
        7 => 6, // Darwin RLIMIT_NPROC (7) -> Linux RLIMIT_NPROC (6)
        8 => 7, // Darwin RLIMIT_NOFILE (8) -> Linux RLIMIT_NOFILE (7)
        _ => res,
    }
}

#[repr(C)]
pub struct Rlimit64 {
    pub rlim_cur: u64,
    pub rlim_max: u64,
}

pub extern "C" fn darwin_getrlimit(resource: c_int, rlp: *mut Rlimit64) -> c_int {
    if rlp.is_null() {
        return -1;
    }
    extern "C" {
        fn getrlimit(resource: c_int, rlim: *mut Rlimit64) -> c_int;
    }
    let linux_res = darwin_rlimit_resource_to_linux(resource);
    let rc = unsafe { getrlimit(linux_res, rlp) };
    if rc == 0 {
        unsafe {
            if (*rlp).rlim_cur == u64::MAX || (*rlp).rlim_cur > DARWIN_RLIM_INFINITY {
                (*rlp).rlim_cur = DARWIN_RLIM_INFINITY;
            }
            if (*rlp).rlim_max == u64::MAX || (*rlp).rlim_max > DARWIN_RLIM_INFINITY {
                (*rlp).rlim_max = DARWIN_RLIM_INFINITY;
            }
        }
    }
    rc
}

pub extern "C" fn darwin_setrlimit(resource: c_int, rlp: *const Rlimit64) -> c_int {
    if rlp.is_null() {
        return -1;
    }
    extern "C" {
        fn setrlimit(resource: c_int, rlim: *const Rlimit64) -> c_int;
    }
    let linux_res = darwin_rlimit_resource_to_linux(resource);
    let mut lim = unsafe {
        Rlimit64 {
            rlim_cur: if (*rlp).rlim_cur >= DARWIN_RLIM_INFINITY { u64::MAX } else { (*rlp).rlim_cur },
            rlim_max: if (*rlp).rlim_max >= DARWIN_RLIM_INFINITY { u64::MAX } else { (*rlp).rlim_max },
        }
    };
    let rc = unsafe { setrlimit(linux_res, &lim) };
    if rc != 0 && linux_res == 7 {
        // Clamp RLIMIT_NOFILE to current hard limit instead of failing with EPERM.
        let mut cur = Rlimit64 { rlim_cur: 0, rlim_max: 0 };
        if darwin_getrlimit(resource, &mut cur) == 0 {
            let hard = if cur.rlim_max >= DARWIN_RLIM_INFINITY { u64::MAX } else { cur.rlim_max };
            lim.rlim_cur = lim.rlim_cur.min(hard);
            lim.rlim_max = lim.rlim_max.min(hard);
            return unsafe { setrlimit(linux_res, &lim) };
        }
    }
    rc
}

#[repr(C)]
struct LinuxIfAddrs {
    ifa_next: *mut LinuxIfAddrs,
    ifa_name: *mut c_char,
    ifa_flags: u32,
    ifa_addr: *mut u8,
    ifa_netmask: *mut u8,
    ifa_ifu: *mut u8,
    ifa_data: *mut c_void,
}

#[repr(C)]
struct DarwinIfAddrs {
    ifa_next: *mut DarwinIfAddrs,
    ifa_name: *mut c_char,
    ifa_flags: u32,
    ifa_addr: *mut u8,
    ifa_netmask: *mut u8,
    ifa_dstaddr: *mut u8,
    ifa_data: *mut c_void,
}

fn translate_linux_sockaddr_to_darwin(sa: *const u8) -> *mut u8 {
    if sa.is_null() {
        return std::ptr::null_mut();
    }
    let linux_fam = unsafe { *(sa as *const u16) };
    match linux_fam {
        2 => {
            // AF_INET (16 bytes): { sa_len=16, sa_family=2, port[2], addr[4], zero[8] }
            let buf = Box::into_raw(Box::new([0u8; 16])) as *mut u8;
            unsafe {
                *buf = 16;
                *buf.add(1) = 2; // Darwin AF_INET
                std::ptr::copy_nonoverlapping(sa.add(2), buf.add(2), 14);
            }
            buf
        }
        10 => {
            // Linux AF_INET6 (10) -> Darwin AF_INET6 (30) (28 bytes)
            let buf = Box::into_raw(Box::new([0u8; 28])) as *mut u8;
            unsafe {
                *buf = 28;
                *buf.add(1) = 30; // Darwin AF_INET6
                std::ptr::copy_nonoverlapping(sa.add(2), buf.add(2), 26);
            }
            buf
        }
        _ => std::ptr::null_mut(),
    }
}

pub extern "C" fn darwin_getifaddrs(ifap: *mut *mut c_void) -> c_int {
    if ifap.is_null() {
        return -1;
    }
    extern "C" {
        fn getifaddrs(ifap: *mut *mut LinuxIfAddrs) -> c_int;
        fn freeifaddrs(ifa: *mut LinuxIfAddrs);
    }
    let mut linux_head: *mut LinuxIfAddrs = std::ptr::null_mut();
    let rc = unsafe { getifaddrs(&mut linux_head) };
    if rc != 0 {
        unsafe { *ifap = std::ptr::null_mut(); }
        return rc;
    }
    let mut head: *mut DarwinIfAddrs = std::ptr::null_mut();
    let mut tail: *mut DarwinIfAddrs = std::ptr::null_mut();
    let mut cur = linux_head;
    while !cur.is_null() {
        let entry = unsafe { &*cur };
        let d_addr = translate_linux_sockaddr_to_darwin(entry.ifa_addr);
        if !d_addr.is_null() {
            let name_c = if entry.ifa_name.is_null() {
                std::ffi::CString::new("lo0").unwrap()
            } else {
                let s = unsafe { std::ffi::CStr::from_ptr(entry.ifa_name).to_string_lossy() };
                std::ffi::CString::new(s.as_ref()).unwrap_or_else(|_| std::ffi::CString::new("en0").unwrap())
            };
            let d_mask = translate_linux_sockaddr_to_darwin(entry.ifa_netmask);
            let d_dst = translate_linux_sockaddr_to_darwin(entry.ifa_ifu);
            let node = Box::into_raw(Box::new(DarwinIfAddrs {
                ifa_next: std::ptr::null_mut(),
                ifa_name: name_c.into_raw(),
                ifa_flags: entry.ifa_flags,
                ifa_addr: d_addr,
                ifa_netmask: d_mask,
                ifa_dstaddr: d_dst,
                ifa_data: std::ptr::null_mut(),
            }));
            if head.is_null() {
                head = node;
                tail = node;
            } else {
                unsafe { (*tail).ifa_next = node; }
                tail = node;
            }
        }
        cur = entry.ifa_next;
    }
    unsafe {
        freeifaddrs(linux_head);
        *ifap = head as *mut c_void;
    }
    0
}

pub extern "C" fn darwin_freeifaddrs(ifa: *mut c_void) {
    let mut cur = ifa as *mut DarwinIfAddrs;
    while !cur.is_null() {
        let node = unsafe { Box::from_raw(cur) };
        cur = node.ifa_next;
        if !node.ifa_name.is_null() {
            unsafe { drop(std::ffi::CString::from_raw(node.ifa_name)); }
        }
        for p in [node.ifa_addr, node.ifa_netmask, node.ifa_dstaddr] {
            if !p.is_null() {
                let len = unsafe { *p };
                if len == 16 {
                    unsafe { drop(Box::from_raw(p as *mut [u8; 16])); }
                } else if len == 28 {
                    unsafe { drop(Box::from_raw(p as *mut [u8; 28])); }
                }
            }
        }
    }
}

#[repr(C)]
pub struct DarwinStatFs {
    pub f_bsize: u32,
    pub f_iosize: i32,
    pub f_blocks: u64,
    pub f_bfree: u64,
    pub f_bavail: u64,
    pub f_files: u64,
    pub f_ffree: u64,
    pub f_fsid: [i32; 2],
    pub f_owner: u32,
    pub f_type: u32,
    pub f_flags: u32,
    pub f_fssubtype: u32,
    pub f_fstypename: [u8; 16],
    pub f_mntonname: [u8; 1024],
    pub f_mntfromname: [u8; 1024],
    pub f_flags_ext: u32,
    pub f_reserved: [u32; 7],
}
const _: () = assert!(std::mem::size_of::<DarwinStatFs>() == 2168);

#[repr(C)]
#[derive(Default)]
struct LinuxStatVfs {
    f_bsize: usize,
    f_frsize: usize,
    f_blocks: u64,
    f_bfree: u64,
    f_bavail: u64,
    f_files: u64,
    f_ffree: u64,
    f_favail: u64,
    f_fsid: usize,
    f_flag: usize,
    f_namemax: usize,
    _spare: [i32; 6],
}

fn fill_darwin_statfs(out: *mut DarwinStatFs, lv: &LinuxStatVfs) {
    unsafe {
        std::ptr::write_bytes(out as *mut u8, 0, std::mem::size_of::<DarwinStatFs>());
        let d = &mut *out;
        d.f_bsize = (lv.f_frsize.max(4096)) as u32;
        d.f_iosize = (lv.f_bsize.max(4096)) as i32;
        d.f_blocks = lv.f_blocks;
        d.f_bfree = lv.f_bfree;
        d.f_bavail = lv.f_bavail;
        d.f_files = lv.f_files;
        d.f_ffree = lv.f_ffree;
        d.f_flags = 0x0000_1000; // MNT_LOCAL
        d.f_fstypename[..4].copy_from_slice(b"apfs");
        d.f_mntonname[0] = b'/';
        d.f_mntfromname[..12].copy_from_slice(b"/dev/disk1s1");
    }
}

pub extern "C" fn darwin_statfs(path: *const c_char, buf: *mut DarwinStatFs) -> c_int {
    if path.is_null() || buf.is_null() { return -1; }
    unsafe extern "C" { fn statvfs(path: *const c_char, buf: *mut LinuxStatVfs) -> c_int; }
    let mut lv = LinuxStatVfs::default();
    let rc = unsafe { statvfs(path, &mut lv) };
    if rc == 0 {
        fill_darwin_statfs(buf, &lv);
        let given = unsafe { std::ffi::CStr::from_ptr(path) }.to_string_lossy();
        if let Ok(real) = std::fs::canonicalize(given.as_ref()) {
            crate::system_more::name_file_system(unsafe { &mut *buf }, &real);
        }
    }
    rc
}

pub extern "C" fn darwin_fstatfs(fd: c_int, buf: *mut DarwinStatFs) -> c_int {
    if buf.is_null() { return -1; }
    unsafe extern "C" { fn fstatvfs(fd: c_int, buf: *mut LinuxStatVfs) -> c_int; }
    let mut lv = LinuxStatVfs::default();
    let rc = unsafe { fstatvfs(fd, &mut lv) };
    if rc == 0 {
        fill_darwin_statfs(buf, &lv);
        if let Ok(real) = std::fs::read_link(format!("/proc/self/fd/{fd}")) {
            crate::system_more::name_file_system(unsafe { &mut *buf }, &real);
        }
    }
    rc
}

#[repr(C)]
pub struct DarwinStatVfs {
    pub f_bsize: u64,
    pub f_frsize: u64,
    pub f_blocks: u32,
    pub f_bfree: u32,
    pub f_bavail: u32,
    pub f_files: u32,
    pub f_ffree: u32,
    pub f_favail: u32,
    pub f_fsid: u64,
    pub f_flag: u64,
    pub f_namemax: u64,
}
const _: () = assert!(std::mem::size_of::<DarwinStatVfs>() == 64);

fn fill_darwin_statvfs(out: *mut DarwinStatVfs, lv: &LinuxStatVfs) {
    unsafe {
        (*out) = DarwinStatVfs {
            f_bsize: lv.f_bsize as u64,
            f_frsize: (lv.f_frsize as u64).max(4096),
            f_blocks: lv.f_blocks.min(u32::MAX as u64) as u32,
            f_bfree: lv.f_bfree.min(u32::MAX as u64) as u32,
            f_bavail: lv.f_bavail.min(u32::MAX as u64) as u32,
            f_files: lv.f_files.min(u32::MAX as u64) as u32,
            f_ffree: lv.f_ffree.min(u32::MAX as u64) as u32,
            f_favail: lv.f_favail.min(u32::MAX as u64) as u32,
            f_fsid: lv.f_fsid as u64,
            f_flag: lv.f_flag as u64,
            f_namemax: (lv.f_namemax as u64).max(255),
        };
    }
}

pub extern "C" fn darwin_statvfs(path: *const c_char, buf: *mut DarwinStatVfs) -> c_int {
    if path.is_null() || buf.is_null() { return -1; }
    unsafe extern "C" { fn statvfs(path: *const c_char, buf: *mut LinuxStatVfs) -> c_int; }
    let mut lv = LinuxStatVfs::default();
    let rc = unsafe { statvfs(path, &mut lv) };
    if rc == 0 { fill_darwin_statvfs(buf, &lv); }
    rc
}

pub extern "C" fn darwin_fstatvfs(fd: c_int, buf: *mut DarwinStatVfs) -> c_int {
    if buf.is_null() { return -1; }
    unsafe extern "C" { fn fstatvfs(fd: c_int, buf: *mut LinuxStatVfs) -> c_int; }
    let mut lv = LinuxStatVfs::default();
    let rc = unsafe { fstatvfs(fd, &mut lv) };
    if rc == 0 { fill_darwin_statvfs(buf, &lv); }
    rc
}

pub extern "C" fn darwin_ioctl(fd: c_int, req: u64, arg: usize) -> c_int {
    unsafe extern "C" { fn ioctl(fd: c_int, req: u64, ...) -> c_int; }
    let req32 = req & 0xffff_ffff;
    // Darwin IPv6 interface address flags / lifetime ioctls (Chromium AddressSorterPosix):
    // SIOCGIFAFLAG_IN6 = _IOWR('i', 73, struct in6_ifreq) = 0xc120_6949
    // SIOCGIFALIFETIME_IN6 = _IOWR('i', 81, struct in6_ifreq) = 0xc120_6951
    if req32 == 0xc120_6949 {
        if arg != 0 {
            unsafe { ((arg as *mut u8).add(16) as *mut i32).write_unaligned(0); }
        }
        return 0;
    }
    if req32 == 0xc120_6951 {
        if arg != 0 {
            unsafe { std::ptr::write_bytes((arg as *mut u8).add(16), 0, 32); }
        }
        return 0;
    }
    if let Some(r) = crate::terminals::request(fd, req32 as u32, arg) {
        return r;
    }
    let lreq = match req32 {
        0x2000_6601 => 0x5451u64, // Darwin FIOCLEX  -> Linux FIOCLEX
        0x2000_6602 => 0x5450u64, // Darwin FIONCLEX -> Linux FIONCLEX
        0x8004_667e => 0x5421u64, // Darwin FIONBIO  -> Linux FIONBIO
        other => other,
    };
    let rc = unsafe { ioctl(fd, lreq, arg) };
    if rc < 0 {
        translate_last_errno();
    }
    rc
}

pub extern "C" fn darwin_confstr(name: c_int, buf: *mut c_char, len: usize) -> usize {
    let dir = match name {
        65536 => {
            let home = std::env::var("HOME").unwrap_or_else(|_| "/tmp".to_owned());
            Some(format!("{home}/.local/share/obuntu-mac-aot/darwin-user/"))
        }
        65537 => {
            let tmp = std::env::var("TMPDIR").unwrap_or_else(|_| "/tmp".to_owned());
            Some(format!("{}/obuntu-mac-aot-tmp/", tmp.trim_end_matches('/')))
        }
        65538 => {
            let home = std::env::var("HOME").unwrap_or_else(|_| "/tmp".to_owned());
            Some(format!("{home}/.cache/obuntu-mac-aot/darwin-cache/"))
        }
        _ => None,
    };
    if let Some(path) = dir {
        let _ = std::fs::create_dir_all(&path);
        let bytes = path.as_bytes();
        let needed = bytes.len() + 1;
        if !buf.is_null() && len > 0 {
            let copy_len = bytes.len().min(len - 1);
            unsafe {
                std::ptr::copy_nonoverlapping(bytes.as_ptr(), buf as *mut u8, copy_len);
                *buf.add(copy_len) = 0;
            }
        }
        return needed;
    }
    unsafe extern "C" { fn confstr(name: c_int, buf: *mut c_char, len: usize) -> usize; }
    unsafe { confstr(name, buf, len) }
}

pub extern "C" fn darwin_getattrlist(_a: usize, _b: usize, _c: usize, _d: usize, _e: usize) -> c_int {
    unsafe { *crate::darwin_error() = 45; } // Darwin ENOTSUP
    -1
}

/// Darwin `__darwin_check_fd_set_overflow(int fd, const void *fdset, int is_set)`: returns 1 if valid.
pub extern "C" fn darwin_check_fd_set_overflow(fd: c_int, _fdset: *const c_void, _is_set: c_int) -> c_int {
    if (0..1024).contains(&fd) { 1 } else { 0 }
}

// --- Darwin Extended Attributes (`<sys/xattr.h>`) & Darwin `strerror` / `strerror_r` ---

const DARWIN_XATTR_NOFOLLOW: c_int = 0x0001;
const DARWIN_XATTR_CREATE: c_int = 0x0002;
const DARWIN_XATTR_REPLACE: c_int = 0x0004;

unsafe extern "C" {
    fn getxattr(path: *const c_char, name: *const c_char, value: *mut c_void, size: usize) -> isize;
    fn lgetxattr(path: *const c_char, name: *const c_char, value: *mut c_void, size: usize) -> isize;
    fn fgetxattr(fd: c_int, name: *const c_char, value: *mut c_void, size: usize) -> isize;
    fn setxattr(path: *const c_char, name: *const c_char, value: *const c_void, size: usize, flags: c_int) -> c_int;
    fn lsetxattr(path: *const c_char, name: *const c_char, value: *const c_void, size: usize, flags: c_int) -> c_int;
    fn fsetxattr(fd: c_int, name: *const c_char, value: *const c_void, size: usize, flags: c_int) -> c_int;
    fn listxattr(path: *const c_char, list: *mut c_char, size: usize) -> isize;
    fn llistxattr(path: *const c_char, list: *mut c_char, size: usize) -> isize;
    fn flistxattr(fd: c_int, list: *mut c_char, size: usize) -> isize;
    fn removexattr(path: *const c_char, name: *const c_char) -> c_int;
    fn lremovexattr(path: *const c_char, name: *const c_char) -> c_int;
    fn fremovexattr(fd: c_int, name: *const c_char) -> c_int;
    fn strerror(errnum: c_int) -> *const c_char;
}

#[inline]
fn translate_last_errno() {
    unsafe {
        let ep = crate::darwin_error();
        *ep = crate::sysctl::linux_to_darwin_errno(*ep);
    }
}

fn darwin_xattr_name_to_linux(name: *const c_char) -> Option<std::ffi::CString> {
    if name.is_null() {
        return None;
    }
    let raw = unsafe { CStr::from_ptr(name).to_bytes() };
    if raw.is_empty() {
        return None;
    }
    let has_ns = raw.starts_with(b"user.")
        || raw.starts_with(b"trusted.")
        || raw.starts_with(b"security.")
        || raw.starts_with(b"system.");
    let mut buf = Vec::with_capacity(if has_ns { raw.len() } else { raw.len() + 5 });
    if !has_ns {
        buf.extend_from_slice(b"user.");
    }
    buf.extend_from_slice(raw);
    std::ffi::CString::new(buf).ok()
}

fn darwin_xattr_set_flags(options: c_int) -> c_int {
    let mut lf = 0;
    if (options & DARWIN_XATTR_CREATE) != 0 {
        lf |= 1; // Linux XATTR_CREATE
    }
    if (options & DARWIN_XATTR_REPLACE) != 0 {
        lf |= 2; // Linux XATTR_REPLACE
    }
    lf
}

pub extern "C" fn darwin_getxattr(
    path: *const c_char,
    name: *const c_char,
    value: *mut c_void,
    size: usize,
    _position: u32,
    options: c_int,
) -> isize {
    if path.is_null() {
        unsafe { *crate::darwin_error() = 22; } // EINVAL
        return -1;
    }
    let Some(lname) = darwin_xattr_name_to_linux(name) else {
        unsafe { *crate::darwin_error() = 22; }
        return -1;
    };
    let rc = unsafe {
        if (options & DARWIN_XATTR_NOFOLLOW) != 0 {
            lgetxattr(path, lname.as_ptr(), value, size)
        } else {
            getxattr(path, lname.as_ptr(), value, size)
        }
    };
    if rc < 0 {
        translate_last_errno();
    }
    rc
}

pub extern "C" fn darwin_fgetxattr(
    fd: c_int,
    name: *const c_char,
    value: *mut c_void,
    size: usize,
    _position: u32,
    _options: c_int,
) -> isize {
    let Some(lname) = darwin_xattr_name_to_linux(name) else {
        unsafe { *crate::darwin_error() = 22; }
        return -1;
    };
    let rc = unsafe { fgetxattr(fd, lname.as_ptr(), value, size) };
    if rc < 0 {
        translate_last_errno();
    }
    rc
}

pub extern "C" fn darwin_setxattr(
    path: *const c_char,
    name: *const c_char,
    value: *const c_void,
    size: usize,
    _position: u32,
    options: c_int,
) -> c_int {
    if path.is_null() {
        unsafe { *crate::darwin_error() = 22; }
        return -1;
    }
    let Some(lname) = darwin_xattr_name_to_linux(name) else {
        unsafe { *crate::darwin_error() = 22; }
        return -1;
    };
    let lflags = darwin_xattr_set_flags(options);
    let rc = unsafe {
        if (options & DARWIN_XATTR_NOFOLLOW) != 0 {
            lsetxattr(path, lname.as_ptr(), value, size, lflags)
        } else {
            setxattr(path, lname.as_ptr(), value, size, lflags)
        }
    };
    if rc < 0 {
        translate_last_errno();
    }
    rc
}

pub extern "C" fn darwin_fsetxattr(
    fd: c_int,
    name: *const c_char,
    value: *const c_void,
    size: usize,
    _position: u32,
    options: c_int,
) -> c_int {
    let Some(lname) = darwin_xattr_name_to_linux(name) else {
        unsafe { *crate::darwin_error() = 22; }
        return -1;
    };
    let lflags = darwin_xattr_set_flags(options);
    let rc = unsafe { fsetxattr(fd, lname.as_ptr(), value, size, lflags) };
    if rc < 0 {
        translate_last_errno();
    }
    rc
}

fn finish_listxattr(raw: &[u8], namebuf: *mut c_char, size: usize) -> isize {
    let mut out = Vec::with_capacity(raw.len());
    for entry in raw.split(|&b| b == 0) {
        if entry.is_empty() {
            continue;
        }
        let stripped = entry.strip_prefix(b"user.").unwrap_or(entry);
        out.extend_from_slice(stripped);
        out.push(0);
    }
    if namebuf.is_null() || size == 0 {
        return out.len() as isize;
    }
    if size < out.len() {
        unsafe { *crate::darwin_error() = 34; } // ERANGE
        return -1;
    }
    unsafe {
        std::ptr::copy_nonoverlapping(out.as_ptr(), namebuf as *mut u8, out.len());
    }
    out.len() as isize
}

pub extern "C" fn darwin_listxattr(
    path: *const c_char,
    namebuf: *mut c_char,
    size: usize,
    options: c_int,
) -> isize {
    if path.is_null() {
        unsafe { *crate::darwin_error() = 22; }
        return -1;
    }
    let nofollow = (options & DARWIN_XATTR_NOFOLLOW) != 0;
    let raw_len = unsafe {
        if nofollow {
            llistxattr(path, std::ptr::null_mut(), 0)
        } else {
            listxattr(path, std::ptr::null_mut(), 0)
        }
    };
    if raw_len < 0 {
        translate_last_errno();
        return -1;
    }
    if raw_len == 0 {
        return 0;
    }
    let mut raw = vec![0u8; raw_len as usize];
    let got = unsafe {
        if nofollow {
            llistxattr(path, raw.as_mut_ptr() as *mut c_char, raw.len())
        } else {
            listxattr(path, raw.as_mut_ptr() as *mut c_char, raw.len())
        }
    };
    if got < 0 {
        translate_last_errno();
        return -1;
    }
    finish_listxattr(&raw[..got as usize], namebuf, size)
}

pub extern "C" fn darwin_flistxattr(
    fd: c_int,
    namebuf: *mut c_char,
    size: usize,
    _options: c_int,
) -> isize {
    let raw_len = unsafe { flistxattr(fd, std::ptr::null_mut(), 0) };
    if raw_len < 0 {
        translate_last_errno();
        return -1;
    }
    if raw_len == 0 {
        return 0;
    }
    let mut raw = vec![0u8; raw_len as usize];
    let got = unsafe { flistxattr(fd, raw.as_mut_ptr() as *mut c_char, raw.len()) };
    if got < 0 {
        translate_last_errno();
        return -1;
    }
    finish_listxattr(&raw[..got as usize], namebuf, size)
}

pub extern "C" fn darwin_removexattr(
    path: *const c_char,
    name: *const c_char,
    options: c_int,
) -> c_int {
    if path.is_null() {
        unsafe { *crate::darwin_error() = 22; }
        return -1;
    }
    let Some(lname) = darwin_xattr_name_to_linux(name) else {
        unsafe { *crate::darwin_error() = 22; }
        return -1;
    };
    let rc = unsafe {
        if (options & DARWIN_XATTR_NOFOLLOW) != 0 {
            lremovexattr(path, lname.as_ptr())
        } else {
            removexattr(path, lname.as_ptr())
        }
    };
    if rc < 0 {
        translate_last_errno();
    }
    rc
}

pub extern "C" fn darwin_fremovexattr(
    fd: c_int,
    name: *const c_char,
    _options: c_int,
) -> c_int {
    let Some(lname) = darwin_xattr_name_to_linux(name) else {
        unsafe { *crate::darwin_error() = 22; }
        return -1;
    };
    let rc = unsafe { fremovexattr(fd, lname.as_ptr()) };
    if rc < 0 {
        translate_last_errno();
    }
    rc
}

pub extern "C" fn darwin_strerror(errnum: c_int) -> *const c_char {
    match errnum {
        35 => b"Resource temporarily unavailable\0".as_ptr() as *const c_char,
        45 => b"Operation not supported\0".as_ptr() as *const c_char,
        60 => b"Operation timed out\0".as_ptr() as *const c_char,
        61 => b"Connection refused\0".as_ptr() as *const c_char,
        63 => b"File name too long\0".as_ptr() as *const c_char,
        66 => b"Directory not empty\0".as_ptr() as *const c_char,
        78 => b"Function not implemented\0".as_ptr() as *const c_char,
        93 => b"Attribute not found\0".as_ptr() as *const c_char,
        other => unsafe { strerror(crate::sysctl::darwin_to_linux_errno(other)) },
    }
}

/// POSIX/Darwin XSI `int strerror_r(int errnum, char *strerrbuf, size_t buflen)`.
pub extern "C" fn darwin_strerror_r(errnum: c_int, buf: *mut c_char, buflen: usize) -> c_int {
    if buf.is_null() || buflen == 0 {
        return 34; // ERANGE
    }
    let msg_ptr = darwin_strerror(errnum);
    let msg = if msg_ptr.is_null() {
        b"Unknown error" as &[u8]
    } else {
        unsafe { CStr::from_ptr(msg_ptr).to_bytes() }
    };
    let copy_len = msg.len().min(buflen - 1);
    unsafe {
        if copy_len > 0 {
            std::ptr::copy_nonoverlapping(msg.as_ptr(), buf as *mut u8, copy_len);
        }
        *buf.add(copy_len) = 0;
    }
    if msg.len() + 1 > buflen {
        34 // ERANGE
    } else {
        0
    }
}

// --- Darwin CRT `_NSGetArgc` / `_NSGetArgv` ---

static mut DARWIN_ARGC_STORAGE: c_int = 0;
static mut DARWIN_ARGV_STORAGE: *mut *mut c_char = std::ptr::null_mut();
static ARGC_ARGV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Optionally set explicit Darwin `argc`/`argv` from the Mach-O launcher before guest `main`.
pub fn set_darwin_argc_argv(argc: c_int, argv: *mut *mut c_char) {
    let _g = ARGC_ARGV_LOCK.lock().unwrap();
    unsafe {
        DARWIN_ARGC_STORAGE = argc;
        DARWIN_ARGV_STORAGE = argv;
    }
}

/// Publishes the guest program's `argv` (Mach-O path + arguments) for `_NSGetArgc` /
/// `_NSGetArgv`, replacing the host runtime's own command line.
pub fn set_guest_argv(args: &[String]) {
    if let Some(first) = args.first() {
        crate::libc_extra::set_progname_from_path(first);
    }
    let _g = ARGC_ARGV_LOCK.lock().unwrap();
    let mut ptrs: Vec<*mut c_char> = args
        .iter()
        .map(|a| std::ffi::CString::new(a.as_str()).unwrap_or_default().into_raw())
        .collect();
    let count = ptrs.len() as c_int;
    ptrs.push(std::ptr::null_mut());
    unsafe {
        DARWIN_ARGC_STORAGE = count;
        DARWIN_ARGV_STORAGE = Box::into_raw(ptrs.into_boxed_slice()) as *mut *mut c_char;
    }
}

fn ensure_darwin_argc_argv() {
    let _g = ARGC_ARGV_LOCK.lock().unwrap();
    unsafe {
        if !DARWIN_ARGV_STORAGE.is_null() {
            return;
        }
        use std::os::unix::ffi::OsStrExt;
        let mut ptrs: Vec<*mut c_char> = Vec::new();
        for arg in std::env::args_os() {
            let bytes = arg.as_bytes();
            let cs = std::ffi::CString::new(bytes).unwrap_or_else(|_| std::ffi::CString::new("").unwrap());
            ptrs.push(cs.into_raw());
        }

        let count = ptrs.len() as c_int;
        ptrs.push(std::ptr::null_mut());
        let leaked = ptrs.into_boxed_slice();
        DARWIN_ARGC_STORAGE = count;
        DARWIN_ARGV_STORAGE = Box::into_raw(leaked) as *mut *mut c_char;
    }
}

pub extern "C" fn darwin_ns_get_argc() -> *mut c_int {
    ensure_darwin_argc_argv();
    std::ptr::addr_of_mut!(DARWIN_ARGC_STORAGE)
}

pub extern "C" fn darwin_ns_get_argv() -> *mut *mut *mut c_char {
    ensure_darwin_argc_argv();
    std::ptr::addr_of_mut!(DARWIN_ARGV_STORAGE)
}
