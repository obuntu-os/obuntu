//! Darwin directory iteration (`opendir`/`readdir`/`closedir` translating Linux `struct dirent`
//! to Darwin's 1048-byte `$INODE64` `struct dirent`), Darwin/BSD signal translation
//! (`sigaction`/`signal`), and `NXGetLocalArchInfo`.

use std::collections::HashMap;
use std::ffi::{c_char, c_int, c_void, CStr};

// --- Darwin 64-bit `$INODE64` struct dirent (1048 bytes) ---

/// Exact 64-bit Darwin `struct dirent` (`__DARWIN_64_BIT_INO_T == 1`, 1048 bytes).
#[repr(C)]
pub struct DarwinDirent {
    pub d_ino: u64,
    pub d_seekoff: u64,
    pub d_reclen: u16,
    pub d_namlen: u16,
    pub d_type: u8,
    pub d_name: [c_char; 1024],
}

const _: () = assert!(std::mem::size_of::<DarwinDirent>() == 1048);
const _: () = assert!(std::mem::offset_of!(DarwinDirent, d_name) == 21);

/// Exact Linux x86_64 glibc `struct dirent` (280 bytes).
#[repr(C)]
struct LinuxDirent {
    d_ino: u64,
    d_off: i64,
    d_reclen: u16,
    d_type: u8,
    d_name: [c_char; 256],
}

const _: () = assert!(std::mem::size_of::<LinuxDirent>() == 280);

const DARWIN_DIR_MAGIC: u64 = 0x4441_5257_4449_5231; // "DARWDIR1"

struct DarwinDir {
    magic: u64,
    real: *mut c_void,
    entry: DarwinDirent,
}

// --- Darwin vs Linux `struct sigaction` ---

/// Exact 64-bit Darwin `struct sigaction` (16 bytes).
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct DarwinSigaction {
    pub sa_handler: usize,
    pub sa_mask: u32,
    pub sa_flags: c_int,
}

const _: () = assert!(std::mem::size_of::<DarwinSigaction>() == 16);

/// Exact Linux x86_64 glibc `struct sigaction` (152 bytes).
#[repr(C)]
#[derive(Clone, Copy)]
struct LinuxSigaction {
    sa_handler: usize,
    sa_mask: [u64; 16],
    sa_flags: c_int,
    _pad: c_int,
    sa_restorer: usize,
}

const _: () = assert!(std::mem::size_of::<LinuxSigaction>() == 152);

impl Default for LinuxSigaction {
    fn default() -> Self {
        Self {
            sa_handler: 0,
            sa_mask: [0; 16],
            sa_flags: 0,
            _pad: 0,
            sa_restorer: 0,
        }
    }
}

extern "C" {
    fn opendir(name: *const c_char) -> *mut c_void;
    fn fdopendir(fd: c_int) -> *mut c_void;
    fn dirfd(dirp: *mut c_void) -> c_int;
    fn readdir(dirp: *mut c_void) -> *mut LinuxDirent;
    fn rewinddir(dirp: *mut c_void);
    fn telldir(dirp: *mut c_void) -> isize;
    fn seekdir(dirp: *mut c_void, loc: isize);
    fn closedir(dirp: *mut c_void) -> c_int;
    fn sigaction(signum: c_int, act: *const LinuxSigaction, oldact: *mut LinuxSigaction) -> c_int;
    fn signal(signum: c_int, handler: usize) -> usize;
}

fn wrap_linux_dir(real: *mut c_void) -> *mut c_void {
    if real.is_null() {
        return std::ptr::null_mut();
    }
    let dir = Box::new(DarwinDir {
        magic: DARWIN_DIR_MAGIC,
        real,
        entry: DarwinDirent {
            d_ino: 0,
            d_seekoff: 0,
            d_reclen: 0,
            d_namlen: 0,
            d_type: 0,
            d_name: [0; 1024],
        },
    });
    Box::into_raw(dir) as *mut c_void
}

pub extern "C" fn darwin_opendir(path: *const c_char) -> *mut c_void {
    if path.is_null() {
        return std::ptr::null_mut();
    }
    wrap_linux_dir(unsafe { opendir(path) })
}

pub extern "C" fn darwin_fdopendir(fd: c_int) -> *mut c_void {
    if fd < 0 {
        unsafe { *crate::darwin_error() = 9; } // EBADF
        return std::ptr::null_mut();
    }
    wrap_linux_dir(unsafe { fdopendir(fd) })
}

pub extern "C" fn darwin_dirfd(dirp: *mut c_void) -> c_int {
    if dirp.is_null() {
        unsafe { *crate::darwin_error() = 22; } // EINVAL
        return -1;
    }
    let dir = unsafe { &*(dirp as *const DarwinDir) };
    let raw = if dir.magic == DARWIN_DIR_MAGIC { dir.real } else { dirp };
    unsafe { dirfd(raw) }
}

pub extern "C" fn darwin_rewinddir(dirp: *mut c_void) {
    if dirp.is_null() {
        return;
    }
    let dir = unsafe { &*(dirp as *const DarwinDir) };
    let raw = if dir.magic == DARWIN_DIR_MAGIC { dir.real } else { dirp };
    unsafe { rewinddir(raw); }
}

pub extern "C" fn darwin_telldir(dirp: *mut c_void) -> isize {
    if dirp.is_null() {
        return -1;
    }
    let dir = unsafe { &*(dirp as *const DarwinDir) };
    let raw = if dir.magic == DARWIN_DIR_MAGIC { dir.real } else { dirp };
    unsafe { telldir(raw) }
}

pub extern "C" fn darwin_seekdir(dirp: *mut c_void, loc: isize) {
    if dirp.is_null() {
        return;
    }
    let dir = unsafe { &*(dirp as *const DarwinDir) };
    let raw = if dir.magic == DARWIN_DIR_MAGIC { dir.real } else { dirp };
    unsafe { seekdir(raw, loc); }
}

pub extern "C" fn darwin_readdir_r(
    dirp: *mut c_void,
    entry: *mut DarwinDirent,
    result: *mut *mut DarwinDirent,
) -> c_int {
    if dirp.is_null() || entry.is_null() || result.is_null() {
        return 22; // EINVAL
    }
    unsafe { *crate::darwin_error() = 0; }
    let de = darwin_readdir(dirp);
    if de.is_null() {
        unsafe { *result = std::ptr::null_mut(); }
        let e = unsafe { *crate::darwin_error() };
        if e == 0 { 0 } else { crate::sysctl::linux_to_darwin_errno(e) }
    } else {
        unsafe {
            std::ptr::copy_nonoverlapping(de, entry, 1);
            *result = entry;
        }
        0
    }
}

pub extern "C" fn darwin_readdir(dirp: *mut c_void) -> *mut DarwinDirent {
    if dirp.is_null() {
        return std::ptr::null_mut();
    }
    let dir = unsafe { &mut *(dirp as *mut DarwinDir) };
    if dir.magic != DARWIN_DIR_MAGIC || dir.real.is_null() {
        return std::ptr::null_mut();
    }
    let ld = unsafe { readdir(dir.real) };
    if ld.is_null() {
        return std::ptr::null_mut();
    }
    let ld_ref = unsafe { &*ld };
    let name_bytes = unsafe { CStr::from_ptr(ld_ref.d_name.as_ptr()).to_bytes() };
    let namlen = name_bytes.len().min(1023);

    dir.entry.d_ino = ld_ref.d_ino;
    dir.entry.d_seekoff = ld_ref.d_off as u64;
    dir.entry.d_namlen = namlen as u16;
    dir.entry.d_type = ld_ref.d_type;
    // Aligned record length matching Darwin's __DARWIN_STRUCT_DIRENTRY layout (offset 21 + namlen + NUL).
    dir.entry.d_reclen = ((21 + namlen + 1 + 7) & !7) as u16;
    unsafe {
        std::ptr::copy_nonoverlapping(name_bytes.as_ptr(), dir.entry.d_name.as_mut_ptr() as *mut u8, namlen);
    }
    dir.entry.d_name[namlen] = 0;

    &mut dir.entry as *mut DarwinDirent
}

pub extern "C" fn darwin_closedir(dirp: *mut c_void) -> c_int {
    if dirp.is_null() {
        return -1;
    }
    let dir = unsafe { &*(dirp as *const DarwinDir) };
    if dir.magic != DARWIN_DIR_MAGIC {
        return unsafe { closedir(dirp) };
    }
    let boxed = unsafe { Box::from_raw(dirp as *mut DarwinDir) };
    unsafe { closedir(boxed.real) }
}

pub extern "C" fn darwin_scandir(
    dirname: *const c_char,
    namelist: *mut *mut *mut DarwinDirent,
    select: Option<extern "C" fn(*const DarwinDirent) -> c_int>,
    compar: Option<extern "C" fn(*const *const DarwinDirent, *const *const DarwinDirent) -> c_int>,
) -> c_int {
    if dirname.is_null() || namelist.is_null() {
        return -1;
    }
    let dp = darwin_opendir(dirname);
    if dp.is_null() {
        return -1;
    }
    unsafe extern "C" { fn malloc(sz: usize) -> *mut c_void; }
    let mut entries: Vec<*mut DarwinDirent> = Vec::new();
    loop {
        let de = darwin_readdir(dp);
        if de.is_null() { break; }
        if let Some(f) = select {
            if f(de) == 0 { continue; }
        }
        let sz = std::mem::size_of::<DarwinDirent>();
        let copy = unsafe { malloc(sz) } as *mut DarwinDirent;
        if !copy.is_null() {
            unsafe { std::ptr::copy_nonoverlapping(de, copy, 1); }
            entries.push(copy);
        }
    }
    darwin_closedir(dp);
    if let Some(cmp) = compar {
        entries.sort_by(|a, b| {
            let pa = a as *const *mut DarwinDirent as *const *const DarwinDirent;
            let pb = b as *const *mut DarwinDirent as *const *const DarwinDirent;
            cmp(pa, pb).cmp(&0)
        });
    }
    let count = entries.len();
    let arr = unsafe { malloc(count.max(1) * std::mem::size_of::<*mut DarwinDirent>()) } as *mut *mut DarwinDirent;
    if arr.is_null() { return -1; }
    if count > 0 {
        unsafe { std::ptr::copy_nonoverlapping(entries.as_ptr(), arr, count); }
    }
    unsafe { *namelist = arr; }
    count as c_int
}

// --- Signal number, mask, and flag translation ---

/// Translate a Darwin signal number to the corresponding Linux signal number.
pub fn darwin_to_linux_sig(sig: c_int) -> c_int {
    match sig {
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
        other => other,
    }
}

/// Translate a Linux signal number back to the corresponding Darwin signal number.
pub fn linux_to_darwin_sig(sig: c_int) -> c_int {
    match sig {
        7 => 10,  // SIGBUS
        10 => 30, // SIGUSR1
        12 => 31, // SIGUSR2
        17 => 20, // SIGCHLD
        18 => 19, // SIGCONT
        19 => 17, // SIGSTOP
        20 => 18, // SIGTSTP
        23 => 16, // SIGURG
        29 => 23, // SIGIO
        31 => 12, // SIGSYS
        other => other,
    }
}

fn darwin_to_linux_sa_flags(df: c_int) -> c_int {
    let mut lf: u32 = 0;
    let d = df as u32;
    if (d & 0x0001) != 0 { lf |= 0x0800_0000; } // SA_ONSTACK
    if (d & 0x0002) != 0 { lf |= 0x1000_0000; } // SA_RESTART
    if (d & 0x0004) != 0 { lf |= 0x8000_0000; } // SA_RESETHAND
    if (d & 0x0008) != 0 { lf |= 0x0000_0001; } // SA_NOCLDSTOP
    if (d & 0x0010) != 0 { lf |= 0x4000_0000; } // SA_NODEFER
    if (d & 0x0020) != 0 { lf |= 0x0000_0002; } // SA_NOCLDWAIT
    if (d & 0x0040) != 0 { lf |= 0x0000_0004; } // SA_SIGINFO
    lf as c_int
}

fn linux_to_darwin_sa_flags(lf: c_int) -> c_int {
    let mut df: u32 = 0;
    let l = lf as u32;
    if (l & 0x0800_0000) != 0 { df |= 0x0001; } // SA_ONSTACK
    if (l & 0x1000_0000) != 0 { df |= 0x0002; } // SA_RESTART
    if (l & 0x8000_0000) != 0 { df |= 0x0004; } // SA_RESETHAND
    if (l & 0x0000_0001) != 0 { df |= 0x0008; } // SA_NOCLDSTOP
    if (l & 0x4000_0000) != 0 { df |= 0x0010; } // SA_NODEFER
    if (l & 0x0000_0002) != 0 { df |= 0x0020; } // SA_NOCLDWAIT
    if (l & 0x0000_0004) != 0 { df |= 0x0040; } // SA_SIGINFO
    df as c_int
}

pub(crate) fn darwin_to_linux_sigmask(dmask: u32) -> [u64; 16] {
    let mut lmask = [0u64; 16];
    for dsig in 1..=31 {
        if (dmask & (1u32 << (dsig - 1))) != 0 {
            let lsig = darwin_to_linux_sig(dsig);
            if (1..=64).contains(&lsig) {
                lmask[0] |= 1u64 << (lsig - 1);
            }
        }
    }
    lmask
}

pub(crate) fn linux_to_darwin_sigmask(lmask: &[u64; 16]) -> u32 {
    let mut dmask = 0u32;
    for lsig in 1..=64 {
        if (lmask[0] & (1u64 << (lsig - 1))) != 0 {
            let dsig = linux_to_darwin_sig(lsig);
            if (1..=31).contains(&dsig) {
                dmask |= 1u32 << (dsig - 1);
            }
        }
    }
    dmask
}

pub extern "C" fn darwin_sigaction(
    sig: c_int,
    act: *const DarwinSigaction,
    oldact: *mut DarwinSigaction,
) -> c_int {
    let lsig = darwin_to_linux_sig(sig);
    if ((lsig == 11 || lsig == 5 || lsig == 4) && std::env::var_os("OBUNTU_MAC_KEEP_CRASH_HANDLER").is_some()
        || lsig == 6 && std::env::var_os("OBUNTU_MAC_TRACE_ABORT").is_some())
        && !act.is_null()
    {
        return 0;
    }
    let mut lact = LinuxSigaction::default();
    let lact_ptr = if act.is_null() {
        std::ptr::null()
    } else {
        let da = unsafe { *act };
        lact.sa_handler = da.sa_handler;
        lact.sa_mask = darwin_to_linux_sigmask(da.sa_mask);
        lact.sa_flags = darwin_to_linux_sa_flags(da.sa_flags);
        &lact as *const LinuxSigaction
    };
    let mut lold = LinuxSigaction::default();
    let lold_ptr = if oldact.is_null() {
        std::ptr::null_mut()
    } else {
        &mut lold as *mut LinuxSigaction
    };
    let rc = unsafe { sigaction(lsig, lact_ptr, lold_ptr) };
    if rc == 0 && !oldact.is_null() {
        unsafe {
            *oldact = DarwinSigaction {
                sa_handler: lold.sa_handler,
                sa_mask: linux_to_darwin_sigmask(&lold.sa_mask),
                sa_flags: linux_to_darwin_sa_flags(lold.sa_flags),
            };
        }
    }
    rc
}

pub extern "C" fn darwin_signal(sig: c_int, handler: usize) -> usize {
    let lsig = darwin_to_linux_sig(sig);
    if (lsig == 11 || lsig == 5 || lsig == 4) && std::env::var_os("OBUNTU_MAC_KEEP_CRASH_HANDLER").is_some()
        || lsig == 6 && std::env::var_os("OBUNTU_MAC_TRACE_ABORT").is_some()
    {
        return 0;
    }
    unsafe { signal(lsig, handler) }
}

fn darwin_to_linux_how(how: c_int) -> c_int {
    match how {
        1 => 0, // Darwin SIG_BLOCK(1) -> Linux SIG_BLOCK(0)
        2 => 1, // Darwin SIG_UNBLOCK(2) -> Linux SIG_UNBLOCK(1)
        3 => 2, // Darwin SIG_SETMASK(3) -> Linux SIG_SETMASK(2)
        other => other,
    }
}

pub extern "C" fn darwin_sigprocmask(how: c_int, set: *const u32, oldset: *mut u32) -> c_int {
    unsafe extern "C" {
        fn sigprocmask(how: c_int, set: *const [u64; 16], oldset: *mut [u64; 16]) -> c_int;
    }
    let lset = if set.is_null() { None } else { Some(darwin_to_linux_sigmask(unsafe { *set })) };
    let mut lold = [0u64; 16];
    let rc = unsafe {
        sigprocmask(
            darwin_to_linux_how(how),
            lset.as_ref().map_or(std::ptr::null(), |s| s as *const [u64; 16]),
            if oldset.is_null() { std::ptr::null_mut() } else { &mut lold as *mut [u64; 16] },
        )
    };
    if rc == 0 && !oldset.is_null() {
        unsafe { *oldset = linux_to_darwin_sigmask(&lold); }
    }
    rc
}

pub extern "C" fn darwin_pthread_sigmask(how: c_int, set: *const u32, oldset: *mut u32) -> c_int {
    unsafe extern "C" {
        fn pthread_sigmask(how: c_int, set: *const [u64; 16], oldset: *mut [u64; 16]) -> c_int;
    }
    let lset = if set.is_null() { None } else { Some(darwin_to_linux_sigmask(unsafe { *set })) };
    let mut lold = [0u64; 16];
    let rc = unsafe {
        pthread_sigmask(
            darwin_to_linux_how(how),
            lset.as_ref().map_or(std::ptr::null(), |s| s as *const [u64; 16]),
            if oldset.is_null() { std::ptr::null_mut() } else { &mut lold as *mut [u64; 16] },
        )
    };
    if rc == 0 && !oldset.is_null() {
        unsafe { *oldset = linux_to_darwin_sigmask(&lold); }
    }
    rc
}

// --- Mach-O `<mach-o/arch.h>` NXArchInfo ---

/// Exact 64-bit Darwin `NXArchInfo` (32 bytes).
#[repr(C)]
pub struct NXArchInfo {
    pub name: *const c_char,
    pub cputype: i32,
    pub cpusubtype: i32,
    pub byteorder: i32,
    pub description: *const c_char,
}

unsafe impl Sync for NXArchInfo {}

const _: () = assert!(std::mem::size_of::<NXArchInfo>() == 32);

#[cfg(target_arch = "aarch64")]
static LOCAL_ARCH_INFO: NXArchInfo = NXArchInfo {
    name: b"arm64\0".as_ptr() as *const c_char,
    cputype: 0x0100_000c, // CPU_TYPE_ARM64
    cpusubtype: 0,        // CPU_SUBTYPE_ARM64_ALL
    byteorder: 1,         // NX_LittleEndian
    description: b"ARM64\0".as_ptr() as *const c_char,
};

#[cfg(not(target_arch = "aarch64"))]
static LOCAL_ARCH_INFO: NXArchInfo = NXArchInfo {
    name: b"x86_64\0".as_ptr() as *const c_char,
    cputype: 0x0100_0007, // CPU_TYPE_X86_64
    cpusubtype: 3,        // CPU_SUBTYPE_X86_64_ALL
    byteorder: 1,         // NX_LittleEndian
    description: b"Intel x86-64\0".as_ptr() as *const c_char,
};

pub extern "C" fn darwin_nx_get_local_arch_info() -> *const NXArchInfo {
    &LOCAL_ARCH_INFO as *const NXArchInfo
}

/// Real `<mach-o/getsect.h>` `getsectiondata(mhp, segname, sectname, &size)`.
pub extern "C" fn darwin_getsectiondata(
    mhp: *const u8,
    segname: *const c_char,
    sectname: *const c_char,
    size_out: *mut usize,
) -> *mut u8 {
    if !size_out.is_null() { unsafe { *size_out = 0; } }
    if mhp.is_null() || segname.is_null() || sectname.is_null() { return std::ptr::null_mut(); }
    let want_seg = unsafe { std::ffi::CStr::from_ptr(segname).to_bytes() };
    let want_sect = unsafe { std::ffi::CStr::from_ptr(sectname).to_bytes() };
    unsafe {
        let magic = *(mhp as *const u32);
        if magic != 0xfeed_facf { return std::ptr::null_mut(); }
        let ncmds = *(mhp.add(16) as *const u32);
        let mut p = mhp.add(32);
        let mut slide: isize = 0;
        let mut found_text = false;
        for _ in 0..ncmds {
            let cmd = *(p as *const u32);
            let cmdsize = *(p.add(4) as *const u32) as usize;
            if cmdsize < 8 { break; }
            if cmd == 0x19 {
                let sname = std::slice::from_raw_parts(p.add(8), 16);
                let sname_trim = sname.split(|&b| b == 0).next().unwrap_or(b"");
                let vmaddr = *(p.add(24) as *const u64);
                if !found_text && sname_trim == b"__TEXT" {
                    slide = (mhp as isize).wrapping_sub(vmaddr as isize);
                    found_text = true;
                }
                if sname_trim == want_seg {
                    let nsects = *(p.add(64) as *const u32) as usize;
                    for si in 0..nsects {
                        let sp = p.add(72 + si * 80);
                        let sec_n = std::slice::from_raw_parts(sp, 16).split(|&b| b == 0).next().unwrap_or(b"");
                        if sec_n == want_sect {
                            let addr = *(sp.add(32) as *const u64);
                            let sz = *(sp.add(40) as *const u64) as usize;
                            if !size_out.is_null() { *size_out = sz; }
                            return (addr as isize).wrapping_add(slide) as *mut u8;
                        }
                    }
                }
            }
            p = p.add(cmdsize);
        }
    }
    std::ptr::null_mut()
}

// --- Signal sandbox: an app may only signal itself and the processes it started ---

/// `(ppid, pgid)` of a live process.
fn proc_parent_and_group(pid: c_int) -> Option<(c_int, c_int)> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let rest: Vec<&str> = stat[stat.rfind(')')? + 1..].split_whitespace().collect();
    Some((rest.get(1)?.parse().ok()?, rest.get(2)?.parse().ok()?))
}

/// True when `pid` is this process or one of its descendants.
fn is_self_or_descendant(pid: c_int) -> bool {
    let me = std::process::id() as c_int;
    let mut cur = pid;
    for _ in 0..128 {
        if cur == me {
            return true;
        }
        match proc_parent_and_group(cur) {
            Some((ppid, _)) if ppid > 1 => cur = ppid,
            _ => return false,
        }
    }
    false
}

/// True when process group `pgid` is this process's group or contains one of its descendants.
fn group_is_ours(pgid: c_int) -> bool {
    unsafe extern "C" {
        fn getpgrp() -> c_int;
    }
    if pgid == unsafe { getpgrp() } {
        return true;
    }
    let Ok(dir) = std::fs::read_dir("/proc") else { return false };
    dir.flatten()
        .filter_map(|e| e.file_name().to_str()?.parse::<c_int>().ok())
        .any(|p| proc_parent_and_group(p).is_some_and(|(_, g)| g == pgid) && is_self_or_descendant(p))
}

/// Whether a guest `kill(pid, ...)` may proceed. Mac apps run as ordinary Linux processes, so
/// without this a buggy or hostile `kill(-1, ...)` would reach every process of the user.
fn kill_target_allowed(pid: c_int) -> bool {
    match pid {
        0 => true,                    // own process group
        -1 => false,                  // every process of the user
        p if p > 0 => is_self_or_descendant(p),
        p => group_is_ours(-p),       // another process group
    }
}

fn refuse_signal(what: &str, target: c_int, sig: c_int) -> c_int {
    eprintln!("[obuntu-mac-aot] refused {what}({target}, signal {sig}): not this app or a process it started");
    unsafe extern "C" {
        fn __errno_location() -> *mut c_int;
    }
    unsafe { *__errno_location() = 1 }; // EPERM (same number on Darwin)
    -1
}

pub extern "C" fn darwin_kill(pid: c_int, sig: c_int) -> c_int {
    unsafe extern "C" {
        fn kill(pid: c_int, sig: c_int) -> c_int;
    }
    if !kill_target_allowed(pid) {
        return refuse_signal("kill", pid, sig);
    }
    let lsig = if sig == 0 { 0 } else { darwin_to_linux_sig(sig) };
    unsafe { kill(pid, lsig) }
}

pub extern "C" fn darwin_killpg(pgrp: c_int, sig: c_int) -> c_int {
    unsafe extern "C" {
        fn killpg(pgrp: c_int, sig: c_int) -> c_int;
    }
    if pgrp != 0 && (pgrp < 0 || !group_is_ours(pgrp)) {
        return refuse_signal("killpg", pgrp, sig);
    }
    let lsig = if sig == 0 { 0 } else { darwin_to_linux_sig(sig) };
    unsafe { killpg(pgrp, lsig) }
}

pub extern "C" fn darwin_pthread_kill(thread: usize, sig: c_int) -> c_int {
    unsafe extern "C" {
        fn pthread_kill(thread: usize, sig: c_int) -> c_int;
    }
    let lsig = if sig == 0 { 0 } else { darwin_to_linux_sig(sig) };
    unsafe { pthread_kill(thread, lsig) }
}

pub extern "C" fn darwin_raise(sig: c_int) -> c_int {
    unsafe extern "C" {
        fn raise(sig: c_int) -> c_int;
    }
    let lsig = if sig == 0 { 0 } else { darwin_to_linux_sig(sig) };
    unsafe { raise(lsig) }
}

pub fn register_dir_sig_symbols(syms: &mut HashMap<&'static str, usize>) {
    syms.insert("_opendir", darwin_opendir as *const () as usize);
    syms.insert("_opendir$INODE64", darwin_opendir as *const () as usize);
    syms.insert("_opendir$INODE64$UNIX2003", darwin_opendir as *const () as usize);
    syms.insert("_fdopendir", darwin_fdopendir as *const () as usize);
    syms.insert("_fdopendir$INODE64", darwin_fdopendir as *const () as usize);
    syms.insert("_dirfd", darwin_dirfd as *const () as usize);
    syms.insert("_readdir", darwin_readdir as *const () as usize);
    syms.insert("_readdir$INODE64", darwin_readdir as *const () as usize);
    syms.insert("_readdir_r", darwin_readdir_r as *const () as usize);
    syms.insert("_readdir_r$INODE64", darwin_readdir_r as *const () as usize);
    syms.insert("_rewinddir", darwin_rewinddir as *const () as usize);
    syms.insert("_rewinddir$INODE64", darwin_rewinddir as *const () as usize);
    syms.insert("_telldir", darwin_telldir as *const () as usize);
    syms.insert("_telldir$INODE64", darwin_telldir as *const () as usize);
    syms.insert("_seekdir", darwin_seekdir as *const () as usize);
    syms.insert("_seekdir$INODE64", darwin_seekdir as *const () as usize);
    syms.insert("_closedir", darwin_closedir as *const () as usize);
    syms.insert("_scandir", darwin_scandir as *const () as usize);
    syms.insert("_scandir$INODE64", darwin_scandir as *const () as usize);
    syms.insert("_sigaction", darwin_sigaction as *const () as usize);
    syms.insert("_sigprocmask", darwin_sigprocmask as *const () as usize);
    syms.insert("_pthread_sigmask", darwin_pthread_sigmask as *const () as usize);
    syms.insert("_signal", darwin_signal as *const () as usize);
    syms.insert("_kill", darwin_kill as *const () as usize);
    syms.insert("_killpg", darwin_killpg as *const () as usize);
    syms.insert("_pthread_kill", darwin_pthread_kill as *const () as usize);
    syms.insert("_raise", darwin_raise as *const () as usize);
    syms.insert("_NXGetLocalArchInfo", darwin_nx_get_local_arch_info as *const () as usize);
    syms.insert("_getsectiondata", darwin_getsectiondata as *const () as usize);
}

#[cfg(test)]
mod signal_sandbox_tests {
    use super::*;

    #[test]
    fn apps_may_only_signal_themselves_and_their_children() {
        let me = std::process::id() as c_int;
        assert!(kill_target_allowed(me));
        assert!(kill_target_allowed(0));
        assert!(!kill_target_allowed(-1));
        let parent = std::os::unix::process::parent_id() as c_int;
        assert!(!kill_target_allowed(parent), "the parent is not ours");
        assert!(!kill_target_allowed(1));
        let mut child = std::process::Command::new("sleep").arg("5").spawn().unwrap();
        assert!(kill_target_allowed(child.id() as c_int));
        assert_eq!(darwin_kill(child.id() as c_int, 9), 0); // Darwin SIGKILL is 9
        child.wait().unwrap();
        assert_eq!(darwin_kill(-1, 0), -1);
        assert_eq!(darwin_kill(1, 0), -1);
    }
}
