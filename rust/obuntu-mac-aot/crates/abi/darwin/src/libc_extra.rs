//! libSystem functions with direct Linux equivalents that need Darwin-specific argument,
//! flag, errno or layout translation.

use crate::dir_sig::{darwin_to_linux_sig, linux_to_darwin_sig};
use crate::sysctl::linux_to_darwin_errno;
use std::collections::HashMap;
use std::ffi::{c_char, c_int, c_void, CStr, CString};
use std::sync::Mutex;

const DARWIN_AT_FDCWD: c_int = -2;
const LINUX_AT_FDCWD: c_int = -100;
const DARWIN_EINVAL: c_int = 22;
const DARWIN_ENOTSUP: c_int = 45;
const DARWIN_EOVERFLOW: c_int = 84;

extern "C" {
    fn __errno_location() -> *mut c_int;
}

/// The calling thread's errno slot (shared by Darwin `__error()` and glibc).
pub fn errno_ptr() -> *mut c_int {
    unsafe { __errno_location() }
}

fn errno() -> c_int {
    unsafe { *__errno_location() }
}

/// Stores a Darwin errno value (what guests read through `__error()`).
fn fail(darwin_errno: c_int) -> c_int {
    unsafe { *__errno_location() = darwin_errno };
    -1
}

/// Converts the current Linux errno to Darwin numbering and returns -1.
fn fail_from_linux() -> c_int {
    fail(linux_to_darwin_errno(errno()))
}

fn at_fd(fd: c_int) -> c_int {
    if fd == DARWIN_AT_FDCWD { LINUX_AT_FDCWD } else { fd }
}

// --- Program name ---

static PROGNAME: Mutex<Option<CString>> = Mutex::new(None);

/// Sets `getprogname()` from the guest's `argv[0]` (its basename, as on Darwin).
pub fn set_progname_from_path(path: &str) {
    let base = path.rsplit('/').next().unwrap_or(path);
    *PROGNAME.lock().unwrap() = CString::new(base).ok();
}

pub extern "C" fn darwin_getprogname() -> *const c_char {
    let mut g = PROGNAME.lock().unwrap();
    if g.is_none() {
        let exe = std::env::current_exe().ok();
        let name = exe.as_ref().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().into_owned());
        *g = name.and_then(|n| CString::new(n).ok());
    }
    // The CString is never dropped while the process runs, as with Darwin's static storage.
    g.as_ref().map(|c| c.as_ptr()).unwrap_or(c"".as_ptr())
}

pub extern "C" fn darwin_setprogname(name: *const c_char) {
    if !name.is_null() {
        set_progname_from_path(&unsafe { CStr::from_ptr(name) }.to_string_lossy());
    }
}

// --- Strings and memory ---

/// BSD `strnstr`: find `little` in the first `len` bytes of `big`.
pub extern "C" fn darwin_strnstr(big: *const c_char, little: *const c_char, len: usize) -> *mut c_char {
    if big.is_null() || little.is_null() {
        return std::ptr::null_mut();
    }
    let needle = unsafe { CStr::from_ptr(little) }.to_bytes();
    if needle.is_empty() {
        return big as *mut c_char;
    }
    let mut hay_len = 0usize;
    while hay_len < len && unsafe { *big.add(hay_len) } != 0 {
        hay_len += 1;
    }
    let hay = unsafe { std::slice::from_raw_parts(big as *const u8, hay_len) };
    hay.windows(needle.len())
        .position(|w| w == needle)
        .map(|i| unsafe { big.add(i) as *mut c_char })
        .unwrap_or(std::ptr::null_mut())
}

/// `malloc_good_size`: the usable size glibc malloc actually provides for a request.
pub extern "C" fn darwin_malloc_good_size(size: usize) -> usize {
    const SIZE_SZ: usize = std::mem::size_of::<usize>();
    const ALIGN_MASK: usize = 2 * SIZE_SZ - 1;
    const MIN_CHUNK: usize = 4 * SIZE_SZ;
    let chunk = (size.saturating_add(SIZE_SZ + ALIGN_MASK) & !ALIGN_MASK).max(MIN_CHUNK);
    chunk - SIZE_SZ
}

/// C11 Annex K `memset_s`: never optimised away; returns an errno value.
pub extern "C" fn darwin_memset_s(s: *mut c_void, smax: usize, c: c_int, n: usize) -> c_int {
    const RSIZE_MAX: usize = usize::MAX >> 1;
    if s.is_null() {
        return DARWIN_EINVAL;
    }
    if smax > RSIZE_MAX {
        return 7; // E2BIG
    }
    let count = n.min(smax);
    let p = s as *mut u8;
    for i in 0..count {
        unsafe { std::ptr::write_volatile(p.add(i), c as u8) };
    }
    std::sync::atomic::compiler_fence(std::sync::atomic::Ordering::SeqCst);
    if n > smax { DARWIN_EOVERFLOW } else { 0 }
}

pub extern "C" fn darwin_srandomdev() {
    extern "C" {
        fn getrandom(buf: *mut c_void, len: usize, flags: u32) -> isize;
        fn srandom(seed: u32);
    }
    let mut seed = 0u32;
    if unsafe { getrandom((&mut seed as *mut u32).cast(), 4, 0) } != 4 {
        let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
        seed = (t.as_nanos() as u32) ^ std::process::id();
    }
    unsafe { srandom(seed) };
}

pub extern "C" fn darwin_mb_cur_max() -> c_int {
    extern "C" {
        fn __ctype_get_mb_cur_max() -> usize;
    }
    unsafe { __ctype_get_mb_cur_max() as c_int }
}

/// `math_errhandling`: glibc's libm sets errno and raises FP exceptions.
pub extern "C" fn darwin_math_errhandling() -> c_int {
    const MATH_ERRNO: c_int = 1;
    const MATH_ERREXCEPT: c_int = 2;
    MATH_ERRNO | MATH_ERREXCEPT
}

// --- Signals: Darwin sigset_t is a 32-bit mask (bit n-1 = signal n) ---

#[repr(C, align(8))]
struct LinuxSigset([u64; 16]);

pub extern "C" fn darwin_sigwait(set: *const u32, sig: *mut c_int) -> c_int {
    extern "C" {
        fn sigemptyset(set: *mut LinuxSigset) -> c_int;
        fn sigaddset(set: *mut LinuxSigset, sig: c_int) -> c_int;
        fn sigwait(set: *const LinuxSigset, sig: *mut c_int) -> c_int;
    }
    if set.is_null() || sig.is_null() {
        return DARWIN_EINVAL;
    }
    let mask = unsafe { *set };
    let mut lset = LinuxSigset([0; 16]);
    unsafe { sigemptyset(&mut lset) };
    for dsig in 1..32 {
        if mask & (1u32 << (dsig - 1)) != 0 {
            unsafe { sigaddset(&mut lset, darwin_to_linux_sig(dsig)) };
        }
    }
    let mut lsig = 0;
    let rc = unsafe { sigwait(&lset, &mut lsig) };
    if rc != 0 {
        return linux_to_darwin_errno(rc);
    }
    unsafe { *sig = linux_to_darwin_sig(lsig) };
    0
}

// --- Renaming ---

const DARWIN_RENAME_SWAP: u32 = 0x2;
const DARWIN_RENAME_EXCL: u32 = 0x4;
const LINUX_RENAME_NOREPLACE: u32 = 1;
const LINUX_RENAME_EXCHANGE: u32 = 2;

pub extern "C" fn darwin_renameatx_np(
    fromfd: c_int,
    from: *const c_char,
    tofd: c_int,
    to: *const c_char,
    flags: u32,
) -> c_int {
    extern "C" {
        fn renameat2(olddirfd: c_int, oldpath: *const c_char, newdirfd: c_int, newpath: *const c_char, flags: u32) -> c_int;
    }
    if flags & !(DARWIN_RENAME_SWAP | DARWIN_RENAME_EXCL) != 0
        || flags == DARWIN_RENAME_SWAP | DARWIN_RENAME_EXCL
    {
        return fail(DARWIN_EINVAL);
    }
    let mut lflags = 0;
    if flags & DARWIN_RENAME_SWAP != 0 {
        lflags |= LINUX_RENAME_EXCHANGE;
    }
    if flags & DARWIN_RENAME_EXCL != 0 {
        lflags |= LINUX_RENAME_NOREPLACE;
    }
    if unsafe { renameat2(at_fd(fromfd), from, at_fd(tofd), to, lflags) } == 0 { 0 } else { fail_from_linux() }
}

pub extern "C" fn darwin_renamex_np(from: *const c_char, to: *const c_char, flags: u32) -> c_int {
    darwin_renameatx_np(DARWIN_AT_FDCWD, from, DARWIN_AT_FDCWD, to, flags)
}

// --- clonefile: copy-on-write clones via FICLONE (ENOTSUP where the filesystem cannot clone) ---

const CLONE_NOFOLLOW: u32 = 0x1;
const FICLONE: u64 = 0x4004_9409;

#[repr(C)]
pub(crate) struct Timespec {
    sec: i64,
    nsec: i64,
}

extern "C" {
    fn openat(dirfd: c_int, path: *const c_char, flags: c_int, mode: u32) -> c_int;
    fn close(fd: c_int) -> c_int;
    fn ioctl(fd: c_int, req: u64, ...) -> c_int;
    fn fchmod(fd: c_int, mode: u32) -> c_int;
    pub(crate) fn futimens(fd: c_int, times: *const Timespec) -> c_int;
    fn unlinkat(dirfd: c_int, path: *const c_char, flags: c_int) -> c_int;
}

const O_RDONLY: c_int = 0;
const O_WRONLY: c_int = 1;
const O_CREAT: c_int = 0o100;
const O_EXCL: c_int = 0o200;
const O_NOFOLLOW: c_int = 0o400000;
const O_CLOEXEC: c_int = 0o2000000;

fn clone_regular(src: &std::path::Path, dst: &std::path::Path, meta: &std::fs::Metadata) -> Result<(), c_int> {
    use std::os::unix::fs::MetadataExt;
    let (cs, cd) = (path_c(src)?, path_c(dst)?);
    let sfd = unsafe { openat(LINUX_AT_FDCWD, cs.as_ptr(), O_RDONLY | O_NOFOLLOW | O_CLOEXEC, 0) };
    if sfd < 0 {
        return Err(linux_to_darwin_errno(errno()));
    }
    let dfd = unsafe { openat(LINUX_AT_FDCWD, cd.as_ptr(), O_WRONLY | O_CREAT | O_EXCL | O_CLOEXEC, meta.mode() & 0o7777) };
    if dfd < 0 {
        let e = linux_to_darwin_errno(errno());
        unsafe { close(sfd) };
        return Err(e);
    }
    let cloned = unsafe { ioctl(dfd, FICLONE, sfd) } == 0;
    if cloned {
        let times = [
            Timespec { sec: meta.atime(), nsec: meta.atime_nsec() },
            Timespec { sec: meta.mtime(), nsec: meta.mtime_nsec() },
        ];
        unsafe {
            fchmod(dfd, meta.mode() & 0o7777);
            futimens(dfd, times.as_ptr());
        }
    }
    unsafe {
        close(sfd);
        close(dfd);
    }
    if cloned {
        Ok(())
    } else {
        unsafe { unlinkat(LINUX_AT_FDCWD, cd.as_ptr(), 0) };
        Err(DARWIN_ENOTSUP)
    }
}

fn path_c(p: &std::path::Path) -> Result<CString, c_int> {
    use std::os::unix::ffi::OsStrExt;
    CString::new(p.as_os_str().as_bytes()).map_err(|_| DARWIN_EINVAL)
}

fn clone_tree(src: &std::path::Path, dst: &std::path::Path, follow: bool) -> Result<(), c_int> {
    let meta = if follow { std::fs::metadata(src) } else { std::fs::symlink_metadata(src) }
        .map_err(|e| linux_to_darwin_errno(e.raw_os_error().unwrap_or(2)))?;
    let ft = meta.file_type();
    if ft.is_symlink() {
        let target = std::fs::read_link(src).map_err(|e| linux_to_darwin_errno(e.raw_os_error().unwrap_or(2)))?;
        return std::os::unix::fs::symlink(target, dst).map_err(|e| linux_to_darwin_errno(e.raw_os_error().unwrap_or(5)));
    }
    if ft.is_dir() {
        use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
        std::fs::DirBuilder::new()
            .mode(meta.permissions().mode() & 0o7777)
            .create(dst)
            .map_err(|e| linux_to_darwin_errno(e.raw_os_error().unwrap_or(5)))?;
        let entries = std::fs::read_dir(src).map_err(|e| linux_to_darwin_errno(e.raw_os_error().unwrap_or(5)))?;
        for entry in entries {
            let entry = entry.map_err(|e| linux_to_darwin_errno(e.raw_os_error().unwrap_or(5)))?;
            if let Err(e) = clone_tree(&entry.path(), &dst.join(entry.file_name()), false) {
                let _ = std::fs::remove_dir_all(dst);
                return Err(e);
            }
        }
        return Ok(());
    }
    if ft.is_file() {
        return clone_regular(src, dst, &meta);
    }
    Err(DARWIN_ENOTSUP)
}

fn resolve_at(fd: c_int, path: *const c_char) -> Option<std::path::PathBuf> {
    if path.is_null() {
        return None;
    }
    let p = std::path::PathBuf::from(unsafe { CStr::from_ptr(path) }.to_string_lossy().into_owned());
    if p.is_absolute() || fd == DARWIN_AT_FDCWD {
        return Some(p);
    }
    std::fs::read_link(format!("/proc/self/fd/{fd}")).ok().map(|d| d.join(p))
}

pub extern "C" fn darwin_clonefileat(srcfd: c_int, src: *const c_char, dstfd: c_int, dst: *const c_char, flags: u32) -> c_int {
    let (Some(s), Some(d)) = (resolve_at(srcfd, src), resolve_at(dstfd, dst)) else {
        return fail(DARWIN_EINVAL);
    };
    if d.symlink_metadata().is_ok() {
        return fail(17); // EEXIST
    }
    match clone_tree(&s, &d, flags & CLONE_NOFOLLOW == 0) {
        Ok(()) => 0,
        Err(e) => fail(e),
    }
}

pub extern "C" fn darwin_clonefile(src: *const c_char, dst: *const c_char, flags: u32) -> c_int {
    darwin_clonefileat(DARWIN_AT_FDCWD, src, DARWIN_AT_FDCWD, dst, flags)
}

pub extern "C" fn darwin_fclonefileat(srcfd: c_int, dstfd: c_int, dst: *const c_char, flags: u32) -> c_int {
    let Ok(src) = std::fs::read_link(format!("/proc/self/fd/{srcfd}")) else {
        return fail(9); // EBADF
    };
    let Ok(cs) = path_c(&src) else { return fail(DARWIN_EINVAL) };
    darwin_clonefileat(DARWIN_AT_FDCWD, cs.as_ptr(), dstfd, dst, flags)
}

pub fn register(syms: &mut HashMap<&'static str, usize>) {
    let table: &[(&'static str, usize)] = &[
        ("_getprogname", darwin_getprogname as *const () as usize),
        ("_setprogname", darwin_setprogname as *const () as usize),
        ("_strnstr", darwin_strnstr as *const () as usize),
        ("_malloc_good_size", darwin_malloc_good_size as *const () as usize),
        ("_memset_s", darwin_memset_s as *const () as usize),
        ("_srandomdev", darwin_srandomdev as *const () as usize),
        ("____mb_cur_max", darwin_mb_cur_max as *const () as usize),
        ("___math_errhandling", darwin_math_errhandling as *const () as usize),
        ("_sigwait", darwin_sigwait as *const () as usize),
        ("_renameatx_np", darwin_renameatx_np as *const () as usize),
        ("_renamex_np", darwin_renamex_np as *const () as usize),
        ("_clonefile", darwin_clonefile as *const () as usize),
        ("_clonefileat", darwin_clonefileat as *const () as usize),
        ("_fclonefileat", darwin_fclonefileat as *const () as usize),
    ];
    for &(n, a) in table {
        syms.insert(n, a);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn string_memory_and_name_helpers() {
        let hay = c"hello world";
        assert_eq!(darwin_strnstr(hay.as_ptr(), c"world".as_ptr(), 11), unsafe { hay.as_ptr().add(6) as *mut c_char });
        assert!(darwin_strnstr(hay.as_ptr(), c"world".as_ptr(), 10).is_null());
        assert_eq!(darwin_malloc_good_size(1), 24);
        assert_eq!(darwin_malloc_good_size(24), 24);
        assert_eq!(darwin_malloc_good_size(25), 40);
        let mut buf = [1u8; 8];
        assert_eq!(darwin_memset_s(buf.as_mut_ptr().cast(), 4, 0, 8), DARWIN_EOVERFLOW);
        assert_eq!(buf, [0, 0, 0, 0, 1, 1, 1, 1]);
        set_progname_from_path("/Applications/Example.app/Contents/MacOS/Example");
        assert_eq!(unsafe { CStr::from_ptr(darwin_getprogname()) }.to_str().unwrap(), "Example");
    }

    #[test]
    fn renamex_swaps_and_respects_excl() {
        let dir = std::env::temp_dir().join(format!("omac-rename-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (a, b) = (dir.join("a"), dir.join("b"));
        std::fs::write(&a, "A").unwrap();
        std::fs::write(&b, "B").unwrap();
        let (ca, cb) = (path_c(&a).unwrap(), path_c(&b).unwrap());
        assert_eq!(darwin_renamex_np(ca.as_ptr(), cb.as_ptr(), DARWIN_RENAME_SWAP), 0);
        assert_eq!(std::fs::read_to_string(&a).unwrap(), "B");
        assert_eq!(darwin_renamex_np(ca.as_ptr(), cb.as_ptr(), DARWIN_RENAME_EXCL), -1);
        assert_eq!(errno(), 17); // EEXIST
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn clonefile_clones_or_reports_enotsup_without_leaving_files() {
        let dir = std::env::temp_dir().join(format!("omac-clone-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (src, dst) = (dir.join("src"), dir.join("dst"));
        std::fs::write(&src, "payload").unwrap();
        let (cs, cd) = (path_c(&src).unwrap(), path_c(&dst).unwrap());
        match darwin_clonefile(cs.as_ptr(), cd.as_ptr(), 0) {
            0 => assert_eq!(std::fs::read_to_string(&dst).unwrap(), "payload"),
            _ => {
                assert_eq!(errno(), DARWIN_ENOTSUP);
                assert!(!dst.exists(), "a failed clone must not leave a partial file");
            }
        }
        assert_eq!(darwin_clonefile(cs.as_ptr(), cs.as_ptr(), 0), -1);
        assert_eq!(errno(), 17); // EEXIST
        let _ = std::fs::remove_dir_all(&dir);
    }
}
