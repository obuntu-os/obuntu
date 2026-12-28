//! What a Mac's system library tells of the computer: which processes there are, which file
//! systems, whose the other end of a socket is, where folders are; and some memory calls.

use crate::posix::{DarwinStatFs, darwin_statfs};
use std::collections::HashMap;
use std::ffi::{c_char, c_int, c_void, CStr, CString};
use std::sync::Mutex;

fn fail(why: c_int) -> c_int {
    unsafe { *crate::darwin_error() = why };
    -1
}
const INVALID: c_int = 22;

// ----- processes -----

/// Of a process: the one that started it, its group and its terminal.
fn origin(pid: u32) -> Option<[i64; 3]> {
    let s = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let mut f = s[s.rfind(')')? + 1..].split_whitespace().skip(1).map(|v| v.parse().unwrap_or(0));
    let (parent, group, _session, terminal) = (f.next()?, f.next()?, f.next()?, f.next()?);
    Some([parent, group, terminal])
}
/// The processes of a kind, as `proc_listpids` names them: 1 all, 2 of a group, 3 at a terminal,
/// 4 and 5 of a person, 6 started by one.
fn processes(kind: u32, which: u32) -> Vec<u32> {
    use std::os::unix::fs::MetadataExt;
    let all = std::fs::read_dir("/proc").into_iter().flatten().flatten().filter_map(|e| e.file_name().to_str()?.parse::<u32>().ok());
    let mut found: Vec<u32> = all
        .filter(|&p| match kind {
            1 => true,
            2 | 3 | 6 => origin(p).is_some_and(|o| o[match kind { 2 => 1, 3 => 2, _ => 0 }] == i64::from(which)),
            4 | 5 => std::fs::metadata(format!("/proc/{p}")).is_ok_and(|m| m.uid() == which),
            _ => false,
        })
        .collect();
    // The newest comes first.
    found.sort_unstable_by(|a, b| b.cmp(a));
    found
}
/// Fills in as many as there is room for; how many that were. Without room, how many there are.
fn hand_over(all: &[u32], to: *mut u32, bytes: c_int) -> c_int {
    if to.is_null() {
        // Some may come before the next question.
        const MORE: usize = 20;
        return (all.len() + MORE) as c_int;
    }
    let n = all.len().min(bytes.max(0) as usize / 4);
    unsafe { std::ptr::copy_nonoverlapping(all.as_ptr(), to, n) };
    n as c_int
}
pub(crate) extern "C" fn proc_listpids(kind: u32, which: u32, to: *mut u32, bytes: c_int) -> c_int {
    if !(1..=6).contains(&kind) {
        fail(INVALID);
        return 0;
    }
    hand_over(&processes(kind, which), to, bytes) * 4
}
extern "C" fn proc_listallpids(to: *mut u32, bytes: c_int) -> c_int {
    hand_over(&processes(1, 0), to, bytes)
}
extern "C" fn proc_listpgrppids(group: u32, to: *mut u32, bytes: c_int) -> c_int {
    hand_over(&processes(2, group), to, bytes)
}
extern "C" fn proc_listchildpids(parent: u32, to: *mut u32, bytes: c_int) -> c_int {
    hand_over(&processes(6, parent), to, bytes)
}

// ----- file systems -----

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Mount {
    pub at: String,
    pub kind: String,
    pub from: String,
    pub read_only: bool,
    /// The kernel's numbers of the disk it is on, as `8:1`.
    pub device: String,
}
pub fn mounts() -> Vec<Mount> {
    mounts_in(&std::fs::read_to_string("/proc/self/mountinfo").unwrap_or_default())
}
pub(crate) fn mounts_in(list: &str) -> Vec<Mount> {
    // Spaces and the like are written as `\040`.
    let plain = |s: &str| {
        let b = s.as_bytes();
        let (mut out, mut i) = (Vec::new(), 0);
        while i < b.len() {
            match b.get(i + 1..i + 4).filter(|_| b[i] == b'\\').and_then(|d| u8::from_str_radix(std::str::from_utf8(d).ok()?, 8).ok()) {
                Some(c) => {
                    out.push(c);
                    i += 4;
                }
                None => {
                    out.push(b[i]);
                    i += 1;
                }
            }
        }
        String::from_utf8_lossy(&out).into_owned()
    };
    let one = |l: &str| {
        let (first, second) = l.split_once(" - ")?;
        let (f, s): (Vec<_>, Vec<_>) = (first.split(' ').collect(), second.split(' ').collect());
        Some(Mount { at: plain(f.get(4)?), kind: s.first()?.to_string(), from: plain(s.get(1)?), read_only: f.get(5)?.split(',').any(|o| o == "ro"), device: f.get(2)?.to_string() })
    };
    list.lines().filter_map(one).collect()
}
/// What a Mac calls a file system. A disk of this computer is what an app expects of a Mac's.
pub fn kind_of(kind: &str) -> &str {
    match kind {
        "ext4" | "ext3" | "ext2" | "btrfs" | "xfs" | "zfs" | "f2fs" | "overlay" | "bcachefs" => "apfs",
        "vfat" => "msdos",
        "ntfs3" | "fuseblk" | "ntfs" => "ntfs",
        "nfs4" => "nfs",
        "cifs" | "smb3" => "smbfs",
        "iso9660" => "cd9660",
        "hfsplus" => "hfs",
        other => other,
    }
}
pub(crate) const NETWORK: [&str; 6] = ["nfs", "nfs4", "cifs", "smb3", "fuse.sshfs", "9p"];
/// Fills in what `statvfs` does not tell: which file system it is, and where.
pub(crate) fn name_file_system(out: &mut DarwinStatFs, path: &std::path::Path) {
    let all = mounts();
    // The last that is mounted at the longest of the places above it is the one that is seen.
    let Some(m) = all.iter().enumerate().filter(|(_, m)| path.starts_with(&m.at)).max_by_key(|(i, m)| (m.at.len(), *i)).map(|m| m.1) else { return };
    describe(out, m);
}
fn describe(out: &mut DarwinStatFs, m: &Mount) {
    fn put(to: &mut [u8], s: &str) {
        to.fill(0);
        let n = s.len().min(to.len() - 1);
        to[..n].copy_from_slice(&s.as_bytes()[..n]);
    }
    const READ_ONLY: u32 = 1;
    const LOCAL: u32 = 0x1000;
    const ROOT: u32 = 0x4000;
    put(&mut out.f_fstypename, kind_of(&m.kind));
    put(&mut out.f_mntonname, &m.at);
    put(&mut out.f_mntfromname, &m.from);
    let is = |yes: bool, flag: u32| if yes { flag } else { 0 };
    out.f_flags = is(m.read_only, READ_ONLY) | is(!NETWORK.contains(&m.kind.as_str()), LOCAL) | is(m.at == "/", ROOT);
}
/// Those a person has files on: not the kernel's own.
fn file_systems() -> Vec<DarwinStatFs> {
    let mut all: Vec<DarwinStatFs> = Vec::new();
    for m in mounts().iter().filter(|m| m.at == "/" || m.from.starts_with("/dev/") || NETWORK.contains(&m.kind.as_str())) {
        // Snaps are packages, not disks.
        if m.kind == "squashfs" {
            continue;
        }
        let Ok(at) = CString::new(m.at.as_str()) else { continue };
        let mut s: std::mem::MaybeUninit<DarwinStatFs> = std::mem::MaybeUninit::zeroed();
        if darwin_statfs(at.as_ptr(), s.as_mut_ptr()) == 0 {
            // SAFETY: zeroes are one, and it was filled in.
            let mut s = unsafe { s.assume_init() };
            describe(&mut s, m);
            all.push(s);
        }
    }
    all
}
extern "C" fn getfsstat(to: *mut DarwinStatFs, bytes: c_int, _flags: c_int) -> c_int {
    let all = file_systems();
    if to.is_null() {
        return all.len() as c_int;
    }
    let n = all.len().min(bytes.max(0) as usize / size_of::<DarwinStatFs>());
    unsafe { std::ptr::copy_nonoverlapping(all.as_ptr(), to, n) };
    n as c_int
}
/// The list stays until the next call.
extern "C" fn getmntinfo(to: *mut *mut DarwinStatFs, _flags: c_int) -> c_int {
    static LAST: Mutex<Vec<DarwinStatFs>> = Mutex::new(Vec::new());
    if to.is_null() {
        fail(INVALID);
        return 0;
    }
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    *last = file_systems();
    unsafe { *to = last.as_mut_ptr() };
    last.len() as c_int
}
/// Questions to one kind of file system. Those of Linux answer none of a Mac's.
extern "C" fn fsctl(path: *const c_char, _request: u64, _data: *mut c_void, _options: u32) -> c_int {
    const NOT_FOUND: c_int = 2;
    const NOT_FOR_THIS: c_int = 25;
    let there = !path.is_null() && std::fs::symlink_metadata(unsafe { CStr::from_ptr(path) }.to_string_lossy().as_ref()).is_ok();
    fail(if there { NOT_FOR_THIS } else { NOT_FOUND })
}

// ----- sockets -----

extern "C" fn getpeereid(fd: c_int, user: *mut u32, group: *mut u32) -> c_int {
    unsafe extern "C" {
        fn getsockopt(fd: c_int, level: c_int, what: c_int, to: *mut c_void, len: *mut u32) -> c_int;
    }
    const SOCKET: c_int = 1;
    const PEER: c_int = 17;
    let (mut who, mut n) = ([0u32; 3], 12u32);
    if unsafe { getsockopt(fd, SOCKET, PEER, who.as_mut_ptr().cast(), &mut n) } != 0 {
        const NOT_CONNECTED: c_int = 57;
        return fail(NOT_CONNECTED);
    }
    unsafe {
        if !user.is_null() {
            *user = who[1];
        }
        if !group.is_null() {
            *group = who[2];
        }
    }
    0
}

// ----- memory -----

extern "C" fn reallocf(p: *mut c_void, n: usize) -> *mut c_void {
    unsafe extern "C" {
        fn free(p: *mut c_void);
    }
    let new = crate::mach_sys::darwin_realloc(p, n);
    if new.is_null() && !p.is_null() {
        unsafe { free(p) };
    }
    new
}

const NO_SPACE: c_int = 3;
const BAD_ARGUMENT: c_int = 4;
const BAD_ADDRESS: c_int = 1;
const NOT_SUPPORTED: c_int = 46;
/// What may be done with memory, and whether changes are seen by others: from the kernel's list.
fn rights_at(at: u64) -> Option<(c_int, bool, u64)> {
    std::fs::read_to_string("/proc/self/maps").ok()?.lines().find_map(|l| {
        let mut f = l.split(' ');
        let (from, to) = f.next()?.split_once('-')?;
        let (from, to) = (u64::from_str_radix(from, 16).ok()?, u64::from_str_radix(to, 16).ok()?);
        let r = f.next()?.as_bytes();
        (from..to).contains(&at).then(|| (c_int::from(r[0] == b'r') | c_int::from(r[1] == b'w') << 1 | c_int::from(r[2] == b'x') << 2, r[3] == b's', to))
    })
}
/// The same memory at a second address, or a copy of it.
#[allow(clippy::too_many_arguments)]
extern "C" fn vm_remap(_to_task: u32, to: *mut u64, size: u64, _mask: u64, flags: c_int, _from_task: u32, from: u64, copy: c_int, now: *mut c_int, most: *mut c_int, _inherit: u32) -> c_int {
    unsafe extern "C" {
        fn mremap(old: *mut c_void, old_len: usize, len: usize, flags: c_int, ...) -> *mut c_void;
        fn mmap(at: *mut c_void, len: usize, prot: c_int, flags: c_int, fd: c_int, from: i64) -> *mut c_void;
        fn mprotect(at: *mut c_void, len: usize, prot: c_int) -> c_int;
        fn munmap(at: *mut c_void, len: usize) -> c_int;
    }
    const PAGE: u64 = 4096;
    const ANYWHERE: c_int = 1;
    const OVERWRITE: c_int = 0x4000;
    if to.is_null() || size == 0 || from % PAGE != 0 {
        return BAD_ARGUMENT;
    }
    let len = size.next_multiple_of(PAGE) as usize;
    let Some((rights, shared, end)) = rights_at(from) else { return BAD_ADDRESS };
    let mut known = end;
    while known < from + len as u64 {
        let Some((.., next)) = rights_at(known) else { return BAD_ADDRESS };
        known = next;
    }
    let want = unsafe { *to };
    let anywhere = flags & ANYWHERE != 0;
    let failed = usize::MAX as *mut c_void;
    let at = if shared && copy == 0 && from + len as u64 <= end {
        const MAY_MOVE: c_int = 1;
        const TO_THERE: c_int = 2;
        // An old length of nothing makes a second view of shared memory.
        unsafe { if anywhere { mremap(from as *mut c_void, 0, len, MAY_MOVE) } else { mremap(from as *mut c_void, 0, len, MAY_MOVE | TO_THERE, want as *mut c_void) } }
    } else if copy != 0 || rights & 2 == 0 {
        // What cannot be written to is as good as the same.
        const PRIVATE: c_int = 0x22;
        const THERE: c_int = 0x10;
        const THERE_IF_FREE: c_int = 0x10_0000;
        let how = PRIVATE | if anywhere { 0 } else if flags & OVERWRITE != 0 { THERE } else { THERE_IF_FREE };
        let at = unsafe { mmap(if anywhere { std::ptr::null_mut() } else { want as *mut c_void }, len, 3, how, -1, 0) };
        if at != failed && !anywhere && at as u64 != want {
            unsafe { munmap(at, len) };
            return NO_SPACE;
        }
        if at != failed {
            unsafe {
                std::ptr::copy_nonoverlapping(from as *const u8, at.cast::<u8>(), len);
                mprotect(at, len, rights);
            }
        }
        at
    } else {
        // Memory of one's own that is written to cannot be seen at two places on Linux.
        return NOT_SUPPORTED;
    };
    if at == failed {
        return NO_SPACE;
    }
    unsafe {
        *to = at as u64;
        if !now.is_null() {
            *now = rights;
        }
        if !most.is_null() {
            *most = 7;
        }
    }
    0
}
/// Whether memory may be taken back when there is little. It never is, which a program has to
/// reckon with too; what was asked for is remembered.
extern "C" fn purgable_control(_task: u32, at: u64, what: c_int, state: *mut c_int) -> c_int {
    const SET: c_int = 0;
    const GET: c_int = 1;
    const TAKE_ALL: c_int = 2;
    static STATES: Mutex<Option<HashMap<u64, c_int>>> = Mutex::new(None);
    if what == TAKE_ALL {
        return 0;
    }
    if state.is_null() || !(SET..=GET).contains(&what) {
        return BAD_ARGUMENT;
    }
    let mut all = STATES.lock().unwrap_or_else(|e| e.into_inner());
    let all = all.get_or_insert_default();
    let was = all.get(&at).copied().unwrap_or(0);
    if what == SET {
        const KIND: c_int = 3;
        match unsafe { *state } & KIND {
            0 => all.remove(&at),
            s => all.insert(at, s),
        };
    }
    unsafe { *state = was };
    0
}

// ----- threads -----

static CLASSES: Mutex<Option<HashMap<usize, (u32, c_int)>>> = Mutex::new(None);
extern "C" fn attr_set_qos(attr: usize, class: u32, relative: c_int) -> c_int {
    if attr == 0 || !matches!(class, 0x21 | 0x19 | 0x15 | 0x11 | 0x09 | 0) || !(-15..=0).contains(&relative) {
        return INVALID;
    }
    CLASSES.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_default().insert(attr, (class, relative));
    0
}
extern "C" fn attr_get_qos(attr: usize, class: *mut u32, relative: *mut c_int) -> c_int {
    let (c, r) = CLASSES.lock().unwrap_or_else(|e| e.into_inner()).as_ref().and_then(|a| a.get(&attr).copied()).unwrap_or((0, 0));
    unsafe {
        if !class.is_null() {
            *class = c;
        }
        if !relative.is_null() {
            *relative = r;
        }
    }
    0
}

// ----- folders -----

const USERS: u32 = 1;
const LOCAL: u32 = 2;
const NETWORK_DOMAIN: u32 = 4;
const SYSTEM: u32 = 8;
/// The folder of a kind in one place; that of a person begins with `~`, as on a Mac.
fn folder(kind: u32, domain: u32) -> Option<String> {
    let base = match domain {
        USERS => "~",
        LOCAL => "",
        NETWORK_DOMAIN => "/Network",
        _ => "/System",
    };
    let of_person = |s: &str| (domain == USERS).then(|| s.to_owned());
    let name = match kind {
        1 => "Applications".into(),
        3 => "Developer/Applications".into(),
        4 => "Applications/Utilities".into(),
        5 => "Library".into(),
        6 => "Developer".into(),
        7 => return (domain == LOCAL).then(|| "/Users".into()),
        8 => "Library/Documentation".into(),
        9 => of_person("Documents")?,
        10 => "Library/CoreServices".into(),
        11 => of_person("Library/Autosave Information")?,
        12 => of_person("Desktop")?,
        13 => "Library/Caches".into(),
        14 => "Library/Application Support".into(),
        15 => of_person("Downloads")?,
        16 => "Library/Input Methods".into(),
        17 => of_person("Movies")?,
        18 => of_person("Music")?,
        19 => of_person("Pictures")?,
        20 => "Library/Printers/PPDs".into(),
        21 => of_person("Public")?,
        22 => "Library/PreferencePanes".into(),
        _ => return None,
    };
    Some(format!("{base}/{name}"))
}
/// The kind in the high half, the places that are left in the low.
extern "C" fn sysdir_start(kind: u32, domains: u32) -> u32 {
    kind << 16 | domains & (USERS | LOCAL | NETWORK_DOMAIN | SYSTEM)
}
extern "C" fn sysdir_next(state: u32, to: *mut c_char) -> u32 {
    /// `PATH_MAX`, which the caller has room for.
    const LONGEST: usize = 1024;
    /// So that it is not zero while there may be more.
    const MORE: u32 = 0x8000;
    let (kind, mut left) = (state >> 16, state & 0x7fff);
    while left != 0 && !to.is_null() {
        let one = left & left.wrapping_neg();
        left &= !one;
        if let Some(p) = folder(kind, one).filter(|p| p.len() < LONGEST) {
            unsafe {
                std::ptr::copy_nonoverlapping(p.as_ptr(), to.cast::<u8>(), p.len());
                *to.add(p.len()) = 0;
            }
            // One more call is needed to learn that there are no others.
            return kind << 16 | left | MORE;
        }
    }
    0
}

// ----- old ways to a section -----

/// Where a section wants to be, which is not where it is: callers add how far that is.
extern "C" fn section_in(header: *const u8, segment: *const c_char, section: *const c_char, size: *mut u64) -> *mut u8 {
    let mut n = 0usize;
    let at = crate::dir_sig::darwin_getsectiondata(header, segment, section, &mut n);
    if !size.is_null() {
        unsafe { *size = n as u64 };
    }
    if at.is_null() {
        return at;
    }
    at.wrapping_sub(header as usize).wrapping_add(wanted_place(header) as usize)
}
/// Where a library wants its first segment to be.
fn wanted_place(header: *const u8) -> u64 {
    const SEGMENT: u32 = 0x19;
    unsafe {
        let count = header.add(16).cast::<u32>().read();
        let mut at = header.add(32);
        for _ in 0..count {
            let size = at.add(4).cast::<u32>().read() as usize;
            if at.cast::<u32>().read() == SEGMENT && at.add(8).cast::<[u8; 7]>().read() == *b"__TEXT\0" {
                return at.add(24).cast::<u64>().read();
            }
            if size < 8 {
                break;
            }
            at = at.add(size);
        }
    }
    0
}

// ----- passwords -----

/// `crypt`, from the C library's own library for it.
extern "C" fn crypt(word: *const c_char, salt: *const c_char) -> *mut c_char {
    unsafe extern "C" {
        fn dlopen(name: *const c_char, how: c_int) -> *mut c_void;
        fn dlsym(of: *mut c_void, name: *const c_char) -> *mut c_void;
    }
    static FUNCTION: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    let f = *FUNCTION.get_or_init(|| unsafe {
        let l = dlopen(c"libcrypt.so.1".as_ptr(), 2);
        if l.is_null() { 0 } else { dlsym(l, c"crypt".as_ptr()) as usize }
    });
    if f == 0 {
        const NOT_IMPLEMENTED: c_int = 78;
        fail(NOT_IMPLEMENTED);
        return std::ptr::null_mut();
    }
    unsafe { std::mem::transmute::<usize, extern "C" fn(*const c_char, *const c_char) -> *mut c_char>(f)(word, salt) }
}

// ----- access lists -----

/// Files here have none of a Mac's kind, which is what these say of one without.
extern "C" fn acl_get(path: *const c_char, _kind: c_int) -> *mut c_void {
    const NONE: c_int = 2;
    let _ = path;
    fail(NONE);
    std::ptr::null_mut()
}
extern "C" fn acl_get_of(_fd: c_int, _kind: c_int) -> *mut c_void {
    acl_get(std::ptr::null(), 0)
}
extern "C" fn acl_set(_path: *const c_char, _kind: c_int, _list: *const c_void) -> c_int {
    const NOT_HERE: c_int = 45;
    fail(NOT_HERE)
}
/// None was ever given, so there is nothing to let go of.
extern "C" fn acl_free(_list: *mut c_void) -> c_int {
    0
}

pub fn register(syms: &mut HashMap<&'static str, usize>) {
    let all: [(&'static str, *const ()); 36] = [
        ("_proc_listpids", proc_listpids as _),
        ("_proc_listallpids", proc_listallpids as _),
        ("_proc_listpgrppids", proc_listpgrppids as _),
        ("_proc_listchildpids", proc_listchildpids as _),
        ("_getfsstat", getfsstat as _),
        ("_getfsstat$INODE64", getfsstat as _),
        ("_getfsstat64", getfsstat as _),
        ("_getmntinfo", getmntinfo as _),
        ("_getmntinfo$INODE64", getmntinfo as _),
        ("_getmntinfo64", getmntinfo as _),
        ("_fsctl", fsctl as _),
        ("_getpeereid", getpeereid as _),
        ("_reallocf", reallocf as _),
        ("_mach_vm_remap", vm_remap as _),
        ("_vm_remap", vm_remap as _),
        ("_mach_vm_purgable_control", purgable_control as _),
        ("_vm_purgable_control", purgable_control as _),
        ("_pthread_attr_set_qos_class_np", attr_set_qos as _),
        ("_pthread_attr_get_qos_class_np", attr_get_qos as _),
        ("_sysdir_start_search_path_enumeration", sysdir_start as _),
        ("_sysdir_get_next_search_path_enumeration", sysdir_next as _),
        ("_sysdir_start_search_path_enumeration_private", sysdir_start as _),
        ("_getsectdatafromheader_64", section_in as _),
        ("_getsectdatafromheader", section_in as _),
        ("_crypt", crypt as _),
        ("_acl_get_file", acl_get as _),
        ("_acl_get_link_np", acl_get as _),
        ("_acl_get_fd", acl_get_of as _),
        ("_acl_get_fd_np", acl_get_of as _),
        ("_acl_set_file", acl_set as _),
        ("_acl_set_link_np", acl_set as _),
        ("_acl_free", acl_free as _),
        ("____mb_cur_max", mb_cur_max as _),
        ("____mb_cur_max_func", mb_cur_max as _),
        ("__c_locale", std::ptr::addr_of!(crate::locale::C_LOCALE).cast()),
        ("_h_errno", unsafe { __h_errno_location() }.cast()),
    ];
    syms.extend(all.map(|(n, f)| (n, f as usize)));
}
unsafe extern "C" {
    fn __h_errno_location() -> *mut c_int;
    fn __ctype_get_mb_cur_max() -> usize;
}
extern "C" fn mb_cur_max() -> c_int {
    unsafe { __ctype_get_mb_cur_max() as c_int }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_child_is_listed_with_its_parent() {
        let mut child = std::process::Command::new("sleep").arg("5").spawn().unwrap();
        let mut all = [0u32; 64];
        let n = proc_listchildpids(std::process::id(), all.as_mut_ptr(), 256);
        assert!(all[..n as usize].contains(&child.id()));
        let room = proc_listallpids(std::ptr::null_mut(), 0) as usize;
        let mut every = vec![0u32; room];
        let n = proc_listpids(1, 0, every.as_mut_ptr(), (room * 4) as c_int) as usize / 4;
        assert!(every[..n].contains(&child.id()) && every[..n].contains(&std::process::id()));
        child.kill().unwrap();
        child.wait().unwrap();
        assert_eq!(proc_listpids(9, 0, all.as_mut_ptr(), 256), 0);
    }

    #[test]
    fn the_root_file_system_is_among_them() {
        let mut list = std::ptr::null_mut();
        let n = getmntinfo(&mut list, 2);
        let all = unsafe { std::slice::from_raw_parts(list, n as usize) };
        let text = |b: &[u8]| CStr::from_bytes_until_nul(b).unwrap().to_string_lossy().into_owned();
        let root = all.iter().find(|m| text(&m.f_mntonname) == "/").expect("a root");
        assert!(root.f_flags & 0x4000 != 0 && root.f_blocks > 0 && !text(&root.f_mntfromname).is_empty());
        let mut proc_ = std::mem::MaybeUninit::<DarwinStatFs>::zeroed();
        assert_eq!(darwin_statfs(c"/proc/self".as_ptr(), proc_.as_mut_ptr()), 0);
        let p = unsafe { proc_.assume_init() };
        assert_eq!((text(&p.f_fstypename), text(&p.f_mntonname)), ("proc".into(), "/proc".into()));
    }

    #[test]
    fn memory_is_seen_twice() {
        let len = 8192u64;
        let mut at = 0u64;
        let fixed = [7u8; 8192];
        let from = crate::posix::darwin_mmap(std::ptr::null_mut(), len as usize, 3, 0x1002, -1, 0) as u64;
        unsafe { std::ptr::copy_nonoverlapping(fixed.as_ptr(), from as *mut u8, 8192) };
        let (mut now, mut most) = (0, 0);
        assert_eq!(vm_remap(0, &mut at, len, 0, 1, 0, from, 0, &mut now, &mut most, 0), NOT_SUPPORTED);
        assert_eq!(vm_remap(0, &mut at, len, 0, 1, 0, from, 1, &mut now, &mut most, 0), 0);
        assert!(at != from && now == 3 && unsafe { *(at as *const [u8; 8192]) } == fixed);
        let shared = crate::posix::darwin_mmap(std::ptr::null_mut(), len as usize, 3, 0x1001, -1, 0) as u64;
        assert_eq!(vm_remap(0, &mut at, len, 0, 1, 0, shared, 0, &mut now, &mut most, 0), 0);
        unsafe { *(shared as *mut u8).add(5000) = 42 };
        assert_eq!(unsafe { *(at as *const u8).add(5000) }, 42);
    }

    #[test]
    fn folders_come_one_after_another() {
        let mut b = [0 as c_char; 1024];
        let mut s = sysdir_start(13, USERS | LOCAL);
        let mut all = Vec::new();
        loop {
            s = sysdir_next(s, b.as_mut_ptr());
            if s == 0 {
                break;
            }
            all.push(unsafe { CStr::from_ptr(b.as_ptr()) }.to_string_lossy().into_owned());
        }
        assert_eq!(all, ["~/Library/Caches", "/Library/Caches"]);
    }

    #[test]
    fn the_other_end_is_ours() {
        let (a, _b) = std::os::unix::net::UnixStream::pair().unwrap();
        let (mut u, mut g) = (u32::MAX, u32::MAX);
        use std::os::fd::AsRawFd;
        assert_eq!(getpeereid(a.as_raw_fd(), &mut u, &mut g), 0);
        assert!(u != u32::MAX && g != u32::MAX);
    }
}
