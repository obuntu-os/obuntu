//! `copyfile.h`, and what else Macs do to files that Linux does in another way.
//!
//! Not provided: packing what goes with a file into one of its own (`COPYFILE_PACK`).

use crate::guest_call::call_c;
use crate::sysctl::linux_to_darwin_errno;
use std::collections::HashMap;
use std::ffi::{c_char, c_int, c_void, CStr, CString};
use std::fs::{self, File, OpenOptions};
use std::io::{Error, Read, Seek, SeekFrom, Write};
use std::mem::ManuallyDrop;
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::{FileTypeExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

const ACL: u32 = 1;
const STAT: u32 = 1 << 1;
const XATTR: u32 = 1 << 2;
const DATA: u32 = 1 << 3;
const ALL: u32 = ACL | STAT | XATTR | DATA;
const RECURSIVE: u32 = 1 << 15;
const CHECK: u32 = 1 << 16;
const EXCL: u32 = 1 << 17;
const NOFOLLOW_SRC: u32 = 1 << 18;
const NOFOLLOW_DST: u32 = 1 << 19;
const MOVE: u32 = 1 << 20;
const UNLINK: u32 = 1 << 21;
const PACK: u32 = 1 << 22;
const UNPACK: u32 = 1 << 23;
const CLONE: u32 = 1 << 24;
const CLONE_FORCE: u32 = 1 << 25;
const DATA_SPARSE: u32 = 1 << 27;

const EPERM: i32 = 1;
const EINVAL: i32 = 22;
const ENOTSUP: i32 = 45;
const ECANCELED: i32 = 89;

extern "C" {
    fn listxattr(path: *const c_char, list: *mut c_char, size: usize) -> isize;
    fn llistxattr(path: *const c_char, list: *mut c_char, size: usize) -> isize;
    fn flistxattr(fd: c_int, list: *mut c_char, size: usize) -> isize;
    fn getxattr(path: *const c_char, name: *const c_char, value: *mut c_void, size: usize) -> isize;
    fn lgetxattr(path: *const c_char, name: *const c_char, value: *mut c_void, size: usize) -> isize;
    fn fgetxattr(fd: c_int, name: *const c_char, value: *mut c_void, size: usize) -> isize;
    fn setxattr(path: *const c_char, name: *const c_char, value: *const c_void, size: usize, flags: c_int) -> c_int;
    fn lsetxattr(path: *const c_char, name: *const c_char, value: *const c_void, size: usize, flags: c_int) -> c_int;
    fn fsetxattr(fd: c_int, name: *const c_char, value: *const c_void, size: usize, flags: c_int) -> c_int;
    fn ioctl(fd: c_int, request: u64, ...) -> c_int;
    fn lseek(fd: c_int, at: i64, from: c_int) -> i64;
    fn utimensat(dir: c_int, path: *const c_char, times: *const [i64; 4], flags: c_int) -> c_int;
}

/// What an app asks about while and after it copies.
struct State {
    fds: [c_int; 2],
    names: [Option<CString>; 2],
    told: usize,
    context: usize,
    copied: i64,
    xattr: Option<CString>,
    cloned: bool,
    block: u32,
}
impl State {
    fn new() -> State {
        State { fds: [-1, -1], names: [None, None], told: 0, context: 0, copied: 0, xattr: None, cloned: false, block: 1 << 20 }
    }
}
/// With Darwin's number for it.
type Done<T> = Result<T, i32>;
fn e(x: Error) -> i32 {
    linux_to_darwin_errno(x.raw_os_error().unwrap_or(5))
}
fn last() -> i32 {
    e(Error::last_os_error())
}
fn give(r: Done<c_int>) -> c_int {
    r.unwrap_or_else(|n| {
        unsafe { *crate::darwin_error() = n };
        -1
    })
}
fn path(p: *const c_char) -> Option<PathBuf> {
    (!p.is_null()).then(|| PathBuf::from(std::ffi::OsString::from_vec(unsafe { CStr::from_ptr(p) }.to_bytes().to_vec())))
}
fn c(p: &Path) -> CString {
    CString::new(p.as_os_str().as_bytes()).unwrap_or_default()
}

const RECURSE_ERROR: u64 = 0;
const RECURSE_FILE: u64 = 1;
const RECURSE_DIR: u64 = 2;
const RECURSE_DIR_CLEANUP: u64 = 3;
const COPY_DATA: u64 = 4;
const COPY_XATTR: u64 = 5;
const START: u64 = 1;
const FINISH: u64 = 2;
const ERR: u64 = 3;
const PROGRESS: u64 = 4;
#[derive(PartialEq)]
enum Answer {
    GoOn,
    Skip,
}
struct Copy<'a> {
    state: &'a mut State,
    flags: u32,
    /// Its own address, which the app knows it by.
    handle: usize,
}
impl Copy<'_> {
    fn tell(&self, what: u64, stage: u64, a: &CStr, b: &CStr) -> Done<Answer> {
        if self.state.told == 0 {
            return Ok(Answer::GoOn);
        }
        let r = call_c(self.state.told, &[what, stage, self.handle as u64, a.as_ptr() as u64, b.as_ptr() as u64, self.state.context as u64]) as i32;
        match r {
            0 => Ok(Answer::GoOn),
            1 => Ok(Answer::Skip),
            _ => Err(ECANCELED),
        }
    }
    fn has(&self, f: u32) -> bool {
        self.flags & f != 0
    }
    /// What is in a file, from where both are.
    fn data(&mut self, from: &mut File, to: &mut File, a: &CStr, b: &CStr) -> Done<()> {
        self.state.copied = 0;
        let whole = from.stream_position().unwrap_or(1) == 0 && to.stream_position().unwrap_or(1) == 0;
        if self.has(DATA_SPARSE) && whole && from.metadata().is_ok_and(|m| m.is_file()) {
            return self.sparse(from, to, a, b);
        }
        let mut chunk = vec![0u8; self.state.block.clamp(4096, 1 << 24) as usize];
        if self.tell(COPY_DATA, START, a, b)? == Answer::Skip {
            return Ok(());
        }
        loop {
            let n = match from.read(&mut chunk) {
                Ok(0) => break,
                Ok(n) => n,
                Err(x) if x.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(x) => return self.trouble(e(x), a, b),
            };
            if let Err(x) = to.write_all(&chunk[..n]) {
                return self.trouble(e(x), a, b);
            }
            self.state.copied += n as i64;
            if self.tell(COPY_DATA, PROGRESS, a, b)? == Answer::Skip {
                break;
            }
        }
        if whole && to.metadata().is_ok_and(|m| m.is_file()) {
            // What was longer before ends here now.
            to.set_len(self.state.copied as u64).map_err(e)?;
        }
        self.tell(COPY_DATA, FINISH, a, b).map(drop)
    }
    fn trouble(&self, n: i32, a: &CStr, b: &CStr) -> Done<()> {
        unsafe { *crate::darwin_error() = n };
        self.tell(COPY_DATA, ERR, a, b)?;
        Err(n)
    }
    /// The same, with the holes it has.
    fn sparse(&mut self, from: &mut File, to: &mut File, a: &CStr, b: &CStr) -> Done<()> {
        const SEEK_DATA: c_int = 3;
        const SEEK_HOLE: c_int = 4;
        let size = from.metadata().map_err(e)?.len() as i64;
        to.set_len(0).map_err(e)?;
        to.set_len(size as u64).map_err(e)?;
        let mut at = 0;
        while at < size {
            let start = unsafe { lseek(from.as_raw_fd(), at, SEEK_DATA) };
            if start < 0 {
                break;
            }
            let end = unsafe { lseek(from.as_raw_fd(), start, SEEK_HOLE) }.max(start);
            from.seek(SeekFrom::Start(start as u64)).map_err(e)?;
            to.seek(SeekFrom::Start(start as u64)).map_err(e)?;
            self.state.copied += std::io::copy(&mut from.take((end - start) as u64), to).map_err(e)? as i64;
            at = end.max(at + 1);
            if self.tell(COPY_DATA, PROGRESS, a, b)? == Answer::Skip {
                break;
            }
        }
        Ok(())
    }
    /// What goes with a file.
    fn extras(&mut self, from: &Place, to: &Place, a: &CStr, b: &CStr) -> Done<()> {
        for name in from.names() {
            let is_acl = name.to_bytes().starts_with(b"system.posix_acl_");
            let wanted = if is_acl { self.has(ACL) } else { self.has(XATTR) && name.to_bytes().starts_with(b"user.") };
            if !wanted {
                continue;
            }
            // Apps know them without the part that is Linux's.
            self.state.xattr = CString::new(name.to_bytes().strip_prefix(b"user.").unwrap_or(name.to_bytes())).ok();
            if !is_acl && self.tell(COPY_XATTR, START, a, b)? == Answer::Skip {
                continue;
            }
            let Some(v) = from.value(&name) else { continue };
            match to.set(&name, &v) {
                Err(ENOTSUP) => {}
                Err(n) if !is_acl => {
                    unsafe { *crate::darwin_error() = n };
                    self.tell(COPY_XATTR, ERR, a, b)?;
                    return Err(n);
                }
                _ if !is_acl => drop(self.tell(COPY_XATTR, FINISH, a, b)?),
                _ => {}
            }
        }
        Ok(())
    }
    fn stat(&self, m: &fs::Metadata, to: &Place) -> Done<()> {
        let times = [m.atime(), m.atime_nsec(), m.mtime(), m.mtime_nsec()];
        const HERE: c_int = -100;
        const NOFOLLOW: c_int = 0x100;
        // Only the system may give a file to somebody else, which is no trouble for the copy.
        match to {
            Place::File(f) => {
                let _ = std::os::unix::fs::fchown(ManuallyDrop::new(unsafe { File::from_raw_fd(*f) }).as_raw_fd().borrowed(), Some(m.uid()), Some(m.gid()));
                let own = ManuallyDrop::new(unsafe { File::from_raw_fd(*f) });
                own.set_permissions(fs::Permissions::from_mode(m.mode() & 0o7777)).map_err(e)?;
                if unsafe { crate::libc_extra::futimens(*f, times.as_ptr().cast()) } != 0 { Err(last()) } else { Ok(()) }
            }
            Place::Path(p, follow) => {
                let _ = std::os::unix::fs::lchown(p, Some(m.uid()), Some(m.gid()));
                if !m.is_symlink() {
                    fs::set_permissions(p, fs::Permissions::from_mode(m.mode() & 0o7777)).map_err(e)?;
                }
                if unsafe { utimensat(HERE, c(p).as_ptr(), &times, if *follow { 0 } else { NOFOLLOW }) } != 0 { Err(last()) } else { Ok(()) }
            }
        }
    }
    fn one(&mut self, from: &Path, to: &Path) -> Done<()> {
        let (a, b) = (c(from), c(to));
        let m = if self.has(NOFOLLOW_SRC) { fs::symlink_metadata(from) } else { fs::metadata(from) }.map_err(e)?;
        if self.has(UNLINK) && fs::symlink_metadata(to).is_ok_and(|m| !m.is_dir()) {
            fs::remove_file(to).map_err(e)?;
        }
        (self.state.cloned, self.state.copied) = (false, 0);
        if m.is_symlink() {
            if self.has(DATA) {
                let at = fs::read_link(from).map_err(e)?;
                if !self.has(EXCL) && fs::symlink_metadata(to).is_ok_and(|m| m.is_symlink()) {
                    fs::remove_file(to).map_err(e)?;
                }
                std::os::unix::fs::symlink(at, to).map_err(e)?;
            }
        } else if m.is_dir() {
            match fs::create_dir(to) {
                Err(x) if x.kind() == std::io::ErrorKind::AlreadyExists && !self.has(EXCL) && to.is_dir() => {}
                r => r.map_err(e)?,
            }
        } else {
            if m.file_type().is_fifo() || m.file_type().is_socket() {
                return Err(ENOTSUP);
            }
            const O_NOFOLLOW: c_int = 0o400000;
            let mut source = File::open(from).map_err(e)?;
            let mut how = OpenOptions::new();
            how.write(true).mode(m.mode() & 0o777).custom_flags(if self.has(NOFOLLOW_DST) { O_NOFOLLOW } else { 0 });
            // One that is a copy of its own is a new file always.
            let mut target = if self.has(EXCL | CLONE | CLONE_FORCE) { how.create_new(true) } else { how.create(true) }.open(to).map_err(e)?;
            if self.has(DATA | CLONE | CLONE_FORCE) {
                const SHARE: u64 = 0x4004_9409;
                self.state.cloned = unsafe { ioctl(target.as_raw_fd(), SHARE, source.as_raw_fd()) } == 0 && self.has(CLONE | CLONE_FORCE);
                if self.has(CLONE_FORCE) && !self.state.cloned {
                    let _ = fs::remove_file(to);
                    return Err(ENOTSUP);
                }
                if !self.state.cloned {
                    self.data(&mut source, &mut target, &a, &b)?;
                }
            }
        }
        let place = |p: &Path, follow| Place::Path(p.to_owned(), follow);
        let (x, y) = (place(from, !self.has(NOFOLLOW_SRC)), place(to, !m.is_symlink()));
        self.extras(&x, &y, &a, &b)?;
        // A folder's times are set when all is in it.
        if self.has(STAT) && !(m.is_dir() && self.has(RECURSIVE)) {
            self.stat(&m, &y)?;
        }
        Ok(())
    }
    /// Copies one and tells of it; false if what is in it is not wanted.
    fn told_one(&mut self, what: u64, from: &Path, to: &Path) -> Done<bool> {
        let (a, b) = (c(from), c(to));
        if self.tell(what, START, &a, &b)? == Answer::Skip {
            return Ok(false);
        }
        if let Err(n) = self.one(from, to) {
            unsafe { *crate::darwin_error() = n };
            if self.state.told == 0 || n == ECANCELED {
                return Err(n);
            }
            self.tell(RECURSE_ERROR, ERR, &a, &b)?;
            return Ok(false);
        }
        Ok(self.tell(what, FINISH, &a, &b)? == Answer::GoOn)
    }
    fn tree(&mut self, from: &Path, to: &Path) -> Done<()> {
        let m = fs::symlink_metadata(from).map_err(e)?;
        if !m.is_dir() {
            return self.told_one(RECURSE_FILE, from, to).map(drop);
        }
        if !self.told_one(RECURSE_DIR, from, to)? {
            return Ok(());
        }
        // All that is there first: what is copied into itself has no end.
        let mut inside: Vec<PathBuf> = fs::read_dir(from).map_err(e)?.flatten().map(|f| f.path()).collect();
        inside.sort();
        for f in inside.iter().filter(|f| f.as_path() != to) {
            self.tree(f, &to.join(f.file_name().unwrap_or_default()))?;
        }
        let (a, b) = (c(from), c(to));
        if self.tell(RECURSE_DIR_CLEANUP, START, &a, &b)? == Answer::GoOn {
            if self.has(STAT) {
                self.stat(&m, &Place::Path(to.to_owned(), true))?;
            }
            self.tell(RECURSE_DIR_CLEANUP, FINISH, &a, &b)?;
        }
        Ok(())
    }
}
trait Borrowed {
    fn borrowed(self) -> std::os::fd::BorrowedFd<'static>;
}
impl Borrowed for c_int {
    fn borrowed(self) -> std::os::fd::BorrowedFd<'static> {
        unsafe { std::os::fd::BorrowedFd::borrow_raw(self) }
    }
}
enum Place {
    File(c_int),
    Path(PathBuf, bool),
}
impl Place {
    fn sized(f: impl Fn(*mut c_void, usize) -> isize) -> Option<Vec<u8>> {
        let n = f(std::ptr::null_mut(), 0);
        if n < 0 {
            return None;
        }
        let mut b = vec![0u8; n as usize];
        let n = f(b.as_mut_ptr() as *mut c_void, b.len());
        b.truncate(usize::try_from(n).ok()?);
        Some(b)
    }
    fn names(&self) -> Vec<CString> {
        let all = Place::sized(|at, n| unsafe {
            match self {
                Place::File(f) => flistxattr(*f, at.cast(), n),
                Place::Path(p, true) => listxattr(c(p).as_ptr(), at.cast(), n),
                Place::Path(p, false) => llistxattr(c(p).as_ptr(), at.cast(), n),
            }
        });
        all.unwrap_or_default().split(|b| *b == 0).filter(|n| !n.is_empty()).filter_map(|n| CString::new(n).ok()).collect()
    }
    fn value(&self, name: &CStr) -> Option<Vec<u8>> {
        Place::sized(|at, n| unsafe {
            match self {
                Place::File(f) => fgetxattr(*f, name.as_ptr(), at, n),
                Place::Path(p, true) => getxattr(c(p).as_ptr(), name.as_ptr(), at, n),
                Place::Path(p, false) => lgetxattr(c(p).as_ptr(), name.as_ptr(), at, n),
            }
        })
    }
    fn set(&self, name: &CStr, v: &[u8]) -> Done<()> {
        let (at, n) = (v.as_ptr() as *const c_void, v.len());
        let r = unsafe {
            match self {
                Place::File(f) => fsetxattr(*f, name.as_ptr(), at, n, 0),
                Place::Path(p, true) => setxattr(c(p).as_ptr(), name.as_ptr(), at, n, 0),
                Place::Path(p, false) => lsetxattr(c(p).as_ptr(), name.as_ptr(), at, n, 0),
            }
        };
        if r == 0 { Ok(()) } else { Err(last()) }
    }
    /// Which of what is asked for there is.
    fn check(&self, flags: u32) -> c_int {
        let names = self.names();
        let any = |start: &[u8]| names.iter().any(|n| n.to_bytes().starts_with(start));
        let there = (STAT | DATA) | if any(b"user.") { XATTR } else { 0 } | if any(b"system.posix_acl_") { ACL } else { 0 };
        (flags & there & ALL) as c_int
    }
}
fn begin<R>(state: *mut State, flags: u32, f: impl FnOnce(&mut Copy) -> R) -> R {
    let mut own = State::new();
    let handle = state as usize;
    let state = unsafe { state.as_mut() }.unwrap_or(&mut own);
    // A copy that shares takes all with it.
    let flags = if flags & (CLONE | CLONE_FORCE) != 0 { flags | ALL } else { flags };
    f(&mut Copy { state, flags, handle })
}

extern "C" fn copyfile(from: *const c_char, to: *const c_char, state: *mut State, flags: u32) -> c_int {
    // Names may be with what the app keeps about the copy.
    let kept = |i: usize| unsafe { state.as_ref() }.and_then(|s| s.names[i].as_ref()).map(|n| n.as_ptr());
    let name = |p: *const c_char, i: usize| path(if p.is_null() { kept(i).unwrap_or(p) } else { p });
    let Some(a) = name(from, 0) else { return give(Err(EINVAL)) };
    if flags & CHECK != 0 {
        return if a.exists() { Place::Path(a, flags & NOFOLLOW_SRC == 0).check(flags) } else { give(Err(2)) };
    }
    let Some(mut b) = name(to, 1) else { return give(Err(EINVAL)) };
    if flags & (PACK | UNPACK) != 0 {
        return give(Err(ENOTSUP));
    }
    let r = begin(state, flags, |copy| {
        if flags & RECURSIVE != 0 && a.is_dir() {
            // Into a folder that is there, unless only what is in it is meant.
            if b.is_dir() && !a.as_os_str().as_bytes().ends_with(b"/") {
                b.push(a.file_name().unwrap_or_default());
            }
            copy.flags |= NOFOLLOW_SRC;
            copy.tree(&a, &b)?;
        } else {
            copy.one(&a, &b)?;
        }
        if flags & MOVE != 0 {
            if fs::symlink_metadata(&a).is_ok_and(|m| m.is_dir()) { fs::remove_dir_all(&a) } else { fs::remove_file(&a) }.map_err(e)?;
        }
        Ok(0)
    });
    give(r)
}
extern "C" fn fcopyfile(from: c_int, to: c_int, state: *mut State, flags: u32) -> c_int {
    if flags & CHECK != 0 {
        return Place::File(from).check(flags);
    }
    if flags & (PACK | UNPACK) != 0 {
        return give(Err(ENOTSUP));
    }
    let own = |fd| ManuallyDrop::new(unsafe { File::from_raw_fd(fd) });
    let r = begin(state, flags, |copy| {
        let (mut a, mut b) = (own(from), own(to));
        let m = a.metadata().map_err(e)?;
        if copy.has(DATA) {
            copy.data(&mut a, &mut b, c"", c"")?;
        }
        copy.extras(&Place::File(from), &Place::File(to), c"", c"")?;
        if copy.has(STAT) {
            copy.stat(&m, &Place::File(to))?;
        }
        Ok(0)
    });
    give(r)
}
extern "C" fn state_alloc() -> *mut State {
    Box::into_raw(Box::new(State::new()))
}
extern "C" fn state_free(s: *mut State) -> c_int {
    if !s.is_null() {
        drop(unsafe { Box::from_raw(s) });
    }
    0
}
const SRC_FD: u32 = 1;
const SRC_FILENAME: u32 = 2;
const DST_FD: u32 = 3;
const DST_FILENAME: u32 = 4;
const STATUS_CB: u32 = 6;
const STATUS_CTX: u32 = 7;
const COPIED: u32 = 8;
const XATTRNAME: u32 = 9;
const WAS_CLONED: u32 = 10;
const SRC_BSIZE: u32 = 11;
const DST_BSIZE: u32 = 12;
const BSIZE: u32 = 13;
extern "C" fn state_get(s: *mut State, what: u32, out: *mut c_void) -> c_int {
    let Some(s) = (unsafe { s.as_ref() }).filter(|_| !out.is_null()) else { return give(Err(EINVAL)) };
    let name = |n: &Option<CString>| n.as_ref().map_or(std::ptr::null(), |n| n.as_ptr());
    unsafe {
        match what {
            SRC_FD => *(out as *mut c_int) = s.fds[0],
            DST_FD => *(out as *mut c_int) = s.fds[1],
            SRC_FILENAME => *(out as *mut *const c_char) = name(&s.names[0]),
            DST_FILENAME => *(out as *mut *const c_char) = name(&s.names[1]),
            XATTRNAME => *(out as *mut *const c_char) = name(&s.xattr),
            STATUS_CB => *(out as *mut usize) = s.told,
            STATUS_CTX => *(out as *mut usize) = s.context,
            COPIED => *(out as *mut i64) = s.copied,
            WAS_CLONED => *(out as *mut bool) = s.cloned,
            SRC_BSIZE | DST_BSIZE => *(out as *mut u32) = s.block,
            _ => return give(Err(EINVAL)),
        }
    }
    0
}
extern "C" fn state_set(s: *mut State, what: u32, v: *const c_void) -> c_int {
    let Some(s) = (unsafe { s.as_mut() }) else { return give(Err(EINVAL)) };
    let name = || (!v.is_null()).then(|| unsafe { CStr::from_ptr(v as *const c_char) }.to_owned());
    unsafe {
        match what {
            SRC_FD | DST_FD if !v.is_null() => s.fds[(what == DST_FD) as usize] = *(v as *const c_int),
            SRC_FILENAME => s.names[0] = name(),
            DST_FILENAME => s.names[1] = name(),
            STATUS_CB => s.told = v as usize,
            STATUS_CTX => s.context = v as usize,
            SRC_BSIZE | DST_BSIZE | BSIZE if !v.is_null() => s.block = *(v as *const u32),
            _ => return give(Err(EINVAL)),
        }
    }
    0
}

// ---------------------------------------------------------------- Marks

/// The marks that Linux has as well; of others it is told that they cannot be.
fn mark(f: Done<File>, flags: u32) -> c_int {
    const NO_DUMP: (u32, i32) = (1, 0x40);
    const IMMUTABLE: (u32, i32) = (2, 0x10);
    const APPEND: (u32, i32) = (4, 0x20);
    const GET: u64 = 0x8008_6601;
    const SET: u64 = 0x4008_6602;
    let all = [NO_DUMP, IMMUTABLE, APPEND];
    let r = f.and_then(|f| {
        let mut now = 0i64;
        let can = unsafe { ioctl(f.as_raw_fd(), GET, &raw mut now) } == 0;
        let ours = now as i32;
        let wanted = all.iter().fold(ours, |n, (mac, linux)| if flags & mac != 0 { n | linux } else { n & !linux });
        if flags & !(NO_DUMP.0 | IMMUTABLE.0 | APPEND.0) != 0 || !can && flags != 0 {
            return Err(ENOTSUP);
        }
        if wanted == ours {
            return Ok(0);
        }
        let v = wanted as i64;
        if unsafe { ioctl(f.as_raw_fd(), SET, &raw const v) } == 0 { Ok(0) } else { Err(if last() == EPERM { EPERM } else { last() }) }
    });
    give(r)
}
fn opened(p: *const c_char, extra: c_int) -> Done<File> {
    let p = path(p).ok_or(EINVAL)?;
    const NONBLOCK: c_int = 0o4000;
    OpenOptions::new().read(true).custom_flags(NONBLOCK | extra).open(p).map_err(e)
}
extern "C" fn chflags(p: *const c_char, flags: u32) -> c_int {
    mark(opened(p, 0), flags)
}
extern "C" fn lchflags(p: *const c_char, flags: u32) -> c_int {
    const O_NOFOLLOW: c_int = 0o400000;
    mark(opened(p, O_NOFOLLOW), flags)
}
extern "C" fn fchflags(fd: c_int, flags: u32) -> c_int {
    mark(ManuallyDrop::new(unsafe { File::from_raw_fd(fd) }).try_clone().map_err(e), flags)
}

pub fn register(syms: &mut HashMap<&'static str, usize>) {
    let functions: &[(&'static str, *const ())] = &[
        ("_copyfile", copyfile as *const ()),
        ("_fcopyfile", fcopyfile as *const ()),
        ("_copyfile_state_alloc", state_alloc as *const ()),
        ("_copyfile_state_free", state_free as *const ()),
        ("_copyfile_state_get", state_get as *const ()),
        ("_copyfile_state_set", state_set as *const ()),
        ("_chflags", chflags as *const ()),
        ("_lchflags", lchflags as *const ()),
        ("_fchflags", fchflags as *const ()),
    ];
    syms.extend(functions.iter().map(|&(n, f)| (n, f as usize)));
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    static HEARD: Mutex<Vec<(u64, u64, String)>> = Mutex::new(Vec::new());
    extern "C" fn hear(what: u64, stage: u64, s: *mut State, a: *const c_char, _b: *const c_char, context: usize) -> c_int {
        assert!(!s.is_null() && context == 7);
        let a = unsafe { CStr::from_ptr(a) }.to_string_lossy().rsplit('/').next().unwrap_or_default().to_owned();
        let skips = a == "not";
        HEARD.lock().unwrap().push((what, stage, a));
        skips as c_int
    }
    #[test]
    fn files_and_folders_are_copied_with_what_goes_with_them() {
        let d = std::env::temp_dir().join(format!("copyfile-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(d.join("a/in")).unwrap();
        fs::write(d.join("a/one"), b"hello").unwrap();
        fs::write(d.join("a/in/two"), b"two").unwrap();
        fs::write(d.join("a/not"), b"no").unwrap();
        std::os::unix::fs::symlink("one", d.join("a/link")).unwrap();
        fs::set_permissions(d.join("a/one"), fs::Permissions::from_mode(0o640)).unwrap();
        let at = |p: &str| c(&d.join(p));
        let null = std::ptr::null_mut();
        let marked = unsafe { setxattr(at("a/one").as_ptr(), c"user.colour".as_ptr(), b"red".as_ptr().cast(), 3, 0) } == 0;
        // One file, over one that is longer.
        fs::write(d.join("b"), b"much longer").unwrap();
        assert_eq!(copyfile(at("a/one").as_ptr(), at("b").as_ptr(), null, ALL), 0);
        assert_eq!((fs::read(d.join("b")).unwrap(), fs::metadata(d.join("b")).unwrap().mode() & 0o777), (b"hello".to_vec(), 0o640));
        assert_eq!(fs::metadata(d.join("b")).unwrap().modified().unwrap(), fs::metadata(d.join("a/one")).unwrap().modified().unwrap());
        if marked {
            assert_eq!(Place::Path(d.join("b"), true).value(c"user.colour").unwrap(), b"red");
            assert_eq!(copyfile(at("b").as_ptr(), std::ptr::null(), null, CHECK | XATTR | ACL), XATTR as c_int);
        }
        assert_eq!(copyfile(at("a/one").as_ptr(), at("b").as_ptr(), null, DATA | EXCL), -1);
        assert_eq!(unsafe { *crate::darwin_error() }, 17);
        // By what is open.
        let (x, y) = (File::open(d.join("a/one")).unwrap(), File::create(d.join("c")).unwrap());
        assert_eq!(fcopyfile(x.as_raw_fd(), y.as_raw_fd(), null, DATA), 0);
        assert_eq!(fs::read(d.join("c")).unwrap(), b"hello");
        // A folder, with one that the app does not want.
        let s = state_alloc();
        assert_eq!((state_set(s, STATUS_CB, hear as *const c_void), state_set(s, STATUS_CTX, 7 as *const c_void)), (0, 0));
        assert_eq!(copyfile(at("a").as_ptr(), at("new").as_ptr(), s, ALL | RECURSIVE), 0);
        let mut copied = 0i64;
        state_get(s, COPIED, (&raw mut copied).cast());
        state_free(s);
        assert_eq!((fs::read(d.join("new/in/two")).unwrap(), fs::read_link(d.join("new/link")).unwrap()), (b"two".to_vec(), "one".into()));
        assert!(!d.join("new/not").exists() && copied == 5, "{copied}");
        let h = HEARD.lock().unwrap().clone();
        assert!(h.contains(&(RECURSE_DIR, START, "a".into())) && h.contains(&(RECURSE_FILE, FINISH, "two".into())) && h.contains(&(COPY_DATA, PROGRESS, "one".into())));
        assert_eq!(h.last().unwrap(), &(RECURSE_DIR_CLEANUP, FINISH, "a".into()));
        assert_eq!(copyfile(at("b").as_ptr(), at("moved").as_ptr(), null, ALL | MOVE), 0);
        assert!(!d.join("b").exists() && d.join("moved").exists());
        assert_eq!((lchflags(at("c").as_ptr(), 0), lchflags(at("c").as_ptr(), 0x8000)), (0, -1));
        fs::remove_dir_all(&d).unwrap();
    }
}
