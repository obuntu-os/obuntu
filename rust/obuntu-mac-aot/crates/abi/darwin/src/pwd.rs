//! `<pwd.h>` with Darwin's `struct passwd`.
//!
//! Darwin's record has `pw_change`, `pw_class` and `pw_expire` (72 bytes) where glibc's
//! has none (48 bytes), so `pw_gecos`, `pw_dir` and `pw_shell` sit at different offsets.
//! Lookups go to glibc (NSS: files, systemd, LDAP, ...) and are converted.

use std::cell::UnsafeCell;
use std::collections::HashMap;
use std::ffi::{c_char, c_int};

#[repr(C)]
struct GlibcPasswd {
    name: *mut c_char,
    passwd: *mut c_char,
    uid: u32,
    gid: u32,
    gecos: *mut c_char,
    dir: *mut c_char,
    shell: *mut c_char,
}

#[repr(C)]
pub struct DarwinPasswd {
    pub pw_name: *mut c_char,
    pub pw_passwd: *mut c_char,
    pub pw_uid: u32,
    pub pw_gid: u32,
    pub pw_change: i64,
    pub pw_class: *mut c_char,
    pub pw_gecos: *mut c_char,
    pub pw_dir: *mut c_char,
    pub pw_shell: *mut c_char,
    pub pw_expire: i64,
}

extern "C" {
    fn getpwuid_r(uid: u32, pwd: *mut GlibcPasswd, buf: *mut c_char, len: usize, out: *mut *mut GlibcPasswd) -> c_int;
    fn getpwnam_r(name: *const c_char, pwd: *mut GlibcPasswd, buf: *mut c_char, len: usize, out: *mut *mut GlibcPasswd) -> c_int;
    fn getpwent() -> *mut GlibcPasswd;
    fn setpwent();
    fn endpwent();
}

/// `pw_class` is the login class; Linux has none, so it is the empty string.
static EMPTY: [c_char; 1] = [0];

fn to_darwin(g: &GlibcPasswd) -> DarwinPasswd {
    DarwinPasswd {
        pw_name: g.name,
        pw_passwd: g.passwd,
        pw_uid: g.uid,
        pw_gid: g.gid,
        pw_change: 0,
        pw_class: EMPTY.as_ptr() as *mut c_char,
        pw_gecos: g.gecos,
        pw_dir: g.dir,
        pw_shell: g.shell,
        pw_expire: 0,
    }
}

const EMPTY_GLIBC: GlibcPasswd = GlibcPasswd {
    name: std::ptr::null_mut(),
    passwd: std::ptr::null_mut(),
    uid: 0,
    gid: 0,
    gecos: std::ptr::null_mut(),
    dir: std::ptr::null_mut(),
    shell: std::ptr::null_mut(),
};

/// Re-entrant lookup into the caller's Darwin record and string buffer.
fn lookup_r(
    lookup: impl FnOnce(*mut GlibcPasswd, *mut c_char, usize, *mut *mut GlibcPasswd) -> c_int,
    pwd: *mut DarwinPasswd,
    buf: *mut c_char,
    len: usize,
    out: *mut *mut DarwinPasswd,
) -> c_int {
    if !out.is_null() {
        unsafe { *out = std::ptr::null_mut() };
    }
    if pwd.is_null() || out.is_null() {
        return 22; // EINVAL
    }
    let mut g = EMPTY_GLIBC;
    let mut found: *mut GlibcPasswd = std::ptr::null_mut();
    let rc = lookup(&mut g, buf, len, &mut found);
    if rc == 0 && !found.is_null() {
        unsafe {
            pwd.write(to_darwin(&g));
            *out = pwd;
        }
    }
    rc
}

pub extern "C" fn darwin_getpwuid_r(uid: u32, pwd: *mut DarwinPasswd, buf: *mut c_char, len: usize, out: *mut *mut DarwinPasswd) -> c_int {
    lookup_r(|g, b, l, f| unsafe { getpwuid_r(uid, g, b, l, f) }, pwd, buf, len, out)
}

pub extern "C" fn darwin_getpwnam_r(name: *const c_char, pwd: *mut DarwinPasswd, buf: *mut c_char, len: usize, out: *mut *mut DarwinPasswd) -> c_int {
    if name.is_null() {
        return 22;
    }
    lookup_r(|g, b, l, f| unsafe { getpwnam_r(name, g, b, l, f) }, pwd, buf, len, out)
}

/// Per-thread storage for the non-reentrant calls (Darwin's are per-thread as well).
struct Slot {
    pwd: UnsafeCell<DarwinPasswd>,
    buf: UnsafeCell<Vec<c_char>>,
}

thread_local! {
    static SLOT: Slot = Slot {
        pwd: UnsafeCell::new(to_darwin(&EMPTY_GLIBC)),
        buf: UnsafeCell::new(vec![0; 4096]),
    };
}

fn lookup_static(mut call: impl FnMut(*mut DarwinPasswd, *mut c_char, usize, *mut *mut DarwinPasswd) -> c_int) -> *mut DarwinPasswd {
    SLOT.with(|s| {
        let buf = unsafe { &mut *s.buf.get() };
        loop {
            let mut out = std::ptr::null_mut();
            let rc = call(s.pwd.get(), buf.as_mut_ptr(), buf.len(), &mut out);
            if rc == 34 && buf.len() < (1 << 20) {
                // ERANGE: grow the string buffer and retry.
                let n = buf.len() * 4;
                buf.resize(n, 0);
                continue;
            }
            if rc != 0 {
                unsafe { *crate::darwin_error() = rc };
            }
            return out;
        }
    })
}

pub extern "C" fn darwin_getpwuid(uid: u32) -> *mut DarwinPasswd {
    lookup_static(|p, b, l, o| darwin_getpwuid_r(uid, p, b, l, o))
}

pub extern "C" fn darwin_getpwnam(name: *const c_char) -> *mut DarwinPasswd {
    lookup_static(|p, b, l, o| darwin_getpwnam_r(name, p, b, l, o))
}

pub extern "C" fn darwin_getpwent() -> *mut DarwinPasswd {
    let g = unsafe { getpwent() };
    if g.is_null() {
        return std::ptr::null_mut();
    }
    // glibc's getpwent storage stays valid until the next call, like Darwin's.
    SLOT.with(|s| unsafe {
        s.pwd.get().write(to_darwin(&*g));
        s.pwd.get()
    })
}

pub extern "C" fn darwin_setpwent() {
    unsafe { setpwent() }
}

pub extern "C" fn darwin_endpwent() {
    unsafe { endpwent() }
}

pub fn register(syms: &mut HashMap<&'static str, usize>) {
    let entries: &[(&'static str, usize)] = &[
        ("_getpwuid", darwin_getpwuid as *const () as usize),
        ("_getpwnam", darwin_getpwnam as *const () as usize),
        ("_getpwuid_r", darwin_getpwuid_r as *const () as usize),
        ("_getpwnam_r", darwin_getpwnam_r as *const () as usize),
        ("_getpwent", darwin_getpwent as *const () as usize),
        ("_setpwent", darwin_setpwent as *const () as usize),
        ("_endpwent", darwin_endpwent as *const () as usize),
    ];
    for &(name, addr) in entries {
        syms.insert(name, addr);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::CStr;

    #[test]
    fn passwd_records_use_the_darwin_layout() {
        assert_eq!(std::mem::size_of::<DarwinPasswd>(), 72);
        assert_eq!(std::mem::offset_of!(DarwinPasswd, pw_dir), 48);
        let uid = unsafe { libc_getuid() };
        let p = darwin_getpwuid(uid);
        assert!(!p.is_null(), "current user has a passwd entry");
        let p = unsafe { &*p };
        assert_eq!(p.pw_uid, uid);
        let dir = unsafe { CStr::from_ptr(p.pw_dir) }.to_str().unwrap();
        assert!(dir.starts_with('/'), "home directory is a path: {dir}");
        assert_eq!(unsafe { *p.pw_class }, 0);

        let mut rec = to_darwin(&EMPTY_GLIBC);
        let mut buf = vec![0 as c_char; 64 * 1024];
        let mut out = std::ptr::null_mut();
        assert_eq!(darwin_getpwnam_r(p.pw_name, &mut rec, buf.as_mut_ptr(), buf.len(), &mut out), 0);
        assert_eq!(out, &mut rec as *mut DarwinPasswd);
        assert_eq!(rec.pw_uid, uid);
        assert_eq!(unsafe { CStr::from_ptr(rec.pw_dir) }.to_str().unwrap(), dir);
    }

    extern "C" {
        #[link_name = "getuid"]
        fn libc_getuid() -> u32;
    }
}
