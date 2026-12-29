//! Additional Darwin system, CoreFoundation, sandbox extension, backup-exclusion,
//! BSD hash, and launchd-data symbols imported across macOS apps.

use crate::cf_extra::{
    cf_string_to_rust, new_cf_string_from_str, CfConstString, CF_CONSTANT_STRING_CLASS_REF,
};
use std::collections::HashMap;
use std::ffi::{c_char, c_int, c_void, CStr, CString};
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Mutex, OnceLock};

extern "C" {
    fn strdup(s: *const c_char) -> *mut c_char;
    fn setxattr(path: *const c_char, name: *const c_char, value: *const c_void, size: usize, flags: c_int) -> c_int;
    fn removexattr(path: *const c_char, name: *const c_char) -> c_int;
}

/// Exported Darwin `___mb_cur_max` integer global (`MB_CUR_MAX` = 4 for UTF-8).
static MB_CUR_MAX_VAL: c_int = 4;

// --- Sandbox extensions ---

static SANDBOX_NEXT: AtomicI64 = AtomicI64::new(1);
static SANDBOX_HANDLES: OnceLock<Mutex<HashMap<i64, String>>> = OnceLock::new();

fn sandbox_handles() -> &'static Mutex<HashMap<i64, String>> {
    SANDBOX_HANDLES.get_or_init(|| Mutex::new(HashMap::new()))
}

pub extern "C" fn sandbox_extension_issue_file(
    extension_class: *const c_char,
    path: *const c_char,
    _flags: u32,
) -> *mut c_char {
    if extension_class.is_null() || path.is_null() {
        return std::ptr::null_mut();
    }
    let cls = unsafe { CStr::from_ptr(extension_class) }.to_string_lossy();
    let p = unsafe { CStr::from_ptr(path) }.to_string_lossy();
    let tok = format!("obuntu-sbx-v1:{cls}:{p}");
    let Ok(c) = CString::new(tok) else { return std::ptr::null_mut() };
    unsafe { strdup(c.as_ptr()) }
}

pub extern "C" fn sandbox_extension_consume(token: *const c_char) -> i64 {
    if token.is_null() {
        return -1;
    }
    let s = unsafe { CStr::from_ptr(token) }.to_string_lossy().into_owned();
    if s.is_empty() {
        return -1;
    }
    let id = SANDBOX_NEXT.fetch_add(1, Ordering::Relaxed);
    sandbox_handles().lock().unwrap().insert(id, s);
    id
}

pub extern "C" fn sandbox_extension_release(handle: i64) -> c_int {
    if sandbox_handles().lock().unwrap().remove(&handle).is_some() { 0 } else { -1 }
}

// --- Time Machine / Backup exclusion (xattr) ---

pub extern "C" fn cs_backup_set_item_excluded(
    url: *const c_void,
    exclude: u8,
    _exclude_by_path: u8,
) -> i32 {
    if url.is_null() {
        return -50; // paramErr
    }
    let mut buf = [0u8; 4096];
    let ok = crate::cf::cf_url_get_fs_rep(url, true, buf.as_mut_ptr(), buf.len() as isize);
    if !ok {
        return -43; // fnfErr
    }
    let nul = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
    let Ok(cpath) = CString::new(&buf[..nul]) else { return -50 };
    let attr = c"user.obuntu.backup_excluded";
    let rc = if exclude != 0 {
        unsafe { setxattr(cpath.as_ptr(), attr.as_ptr(), b"1".as_ptr().cast(), 1, 0) }
    } else {
        unsafe { removexattr(cpath.as_ptr(), attr.as_ptr()) }
    };
    let _ = rc; // Filesystems without xattr support (e.g. tmpfs) still accept the request cleanly.
    0
}

// --- Misc dyld / os_activity / BSD hash ---

pub extern "C" fn dyld_shared_cache_contains_path(_path: *const c_char) -> bool {
    false
}

pub extern "C" fn os_activity_initiate(
    _dso: *mut c_void,
    _description: *const c_char,
    _flags: u32,
    activity_block: *mut c_void,
) {
    crate::work_blocks::run_block(activity_block);
}

#[repr(C)]
pub struct HashEntry {
    pub key: *mut c_char,
    pub data: *mut c_void,
}

struct HashTable {
    entries: HashMap<String, Box<HashEntry>>,
}

pub extern "C" fn hash_create(nel: usize) -> *mut c_void {
    Box::into_raw(Box::new(HashTable { entries: HashMap::with_capacity(nel.min(65536)) })).cast()
}

/// `action`: 0 = FIND, 1 = ENTER.
pub extern "C" fn hash_search(table: *mut c_void, item: HashEntry, action: c_int) -> *mut HashEntry {
    if table.is_null() || item.key.is_null() {
        return std::ptr::null_mut();
    }
    let tbl = unsafe { &mut *(table.cast::<HashTable>()) };
    let key = unsafe { CStr::from_ptr(item.key) }.to_string_lossy().into_owned();
    if let Some(existing) = tbl.entries.get_mut(&key) {
        return &mut **existing;
    }
    if action == 1 {
        tbl.entries.insert(key.clone(), Box::new(item));
        return tbl.entries.get_mut(&key).map_or(std::ptr::null_mut(), |e| &mut **e);
    }
    std::ptr::null_mut()
}

// --- CoreFoundation extras ---

pub const CF_TYPE_ID_BAG: usize = 55;

pub extern "C" fn cf_bag_get_type_id() -> usize {
    CF_TYPE_ID_BAG
}

pub extern "C" fn cf_url_create_file_reference_url(
    _alloc: *const c_void,
    url: *const c_void,
    error: *mut *const c_void,
) -> *const c_void {
    if !error.is_null() {
        unsafe { *error = std::ptr::null() };
    }
    if url.is_null() {
        return std::ptr::null();
    }
    crate::sysctl::cf_retain(url as *mut c_void) as *const c_void
}

pub extern "C" fn cf_url_copy_plist_rep(url: *const c_void) -> *const c_void {
    if url.is_null() {
        return std::ptr::null();
    }
    let s = crate::cf_extra::cf_url_get_string(url);
    if s.is_null() {
        return std::ptr::null();
    }
    crate::sysctl::cf_retain(s as *mut c_void) as *const c_void
}

pub extern "C" fn cf_url_create_from_plist_rep(alloc: *const c_void, rep: *const c_void) -> *const c_void {
    if rep.is_null() {
        return std::ptr::null();
    }
    if let Some(s) = cf_string_to_rust(rep) {
        let cfs = new_cf_string_from_str(&s);
        let url = crate::cf_extra::cf_url_create_with_string(alloc, cfs, std::ptr::null());
        crate::sysctl::cf_release(cfs as *mut c_void);
        return url;
    }
    std::ptr::null()
}

static CONST_STRINGS: OnceLock<Mutex<HashMap<String, usize>>> = OnceLock::new();

pub extern "C" fn cf_string_make_constant_string(cstr: *const c_char) -> *const c_void {
    if cstr.is_null() {
        return std::ptr::null();
    }
    let s = unsafe { CStr::from_ptr(cstr) }.to_string_lossy().into_owned();
    let map = CONST_STRINGS.get_or_init(|| Mutex::new(HashMap::new()));
    let mut guard = map.lock().unwrap();
    if let Some(&ptr) = guard.get(&s) {
        return ptr as *const c_void;
    }
    let owned: &'static CString = Box::leak(Box::new(CString::new(s.as_str()).unwrap_or_default()));
    let obj: &'static CfConstString = Box::leak(Box::new(CfConstString {
        isa: &CF_CONSTANT_STRING_CLASS_REF,
        flags: 0x0000_07c8,
        _pad: 0,
        data: owned.as_ptr() as *const c_void,
        length: s.len() as isize,
    }));
    let ptr = obj as *const CfConstString as usize;
    guard.insert(s, ptr);
    ptr as *const c_void
}

struct FileSecurity {
    mode: Option<u16>,
    owner: Option<u32>,
    group: Option<u32>,
}

static FILE_SECS: OnceLock<Mutex<HashMap<usize, FileSecurity>>> = OnceLock::new();

fn file_secs() -> &'static Mutex<HashMap<usize, FileSecurity>> {
    FILE_SECS.get_or_init(|| Mutex::new(HashMap::new()))
}

pub extern "C" fn cf_file_security_get_mode(fs_ref: *const c_void, mode: *mut u16) -> u8 {
    if fs_ref.is_null() || mode.is_null() {
        return 0;
    }
    if let Some(m) = file_secs().lock().unwrap().get(&(fs_ref as usize)).and_then(|s| s.mode) {
        unsafe { *mode = m };
        1
    } else {
        0
    }
}

pub extern "C" fn cf_file_security_set_mode(fs_ref: *mut c_void, mode: u16) -> u8 {
    if fs_ref.is_null() {
        return 0;
    }
    file_secs()
        .lock()
        .unwrap()
        .entry(fs_ref as usize)
        .or_insert(FileSecurity { mode: None, owner: None, group: None })
        .mode = Some(mode);
    1
}

pub extern "C" fn cf_file_security_set_owner(fs_ref: *mut c_void, owner: u32) -> u8 {
    if fs_ref.is_null() {
        return 0;
    }
    file_secs()
        .lock()
        .unwrap()
        .entry(fs_ref as usize)
        .or_insert(FileSecurity { mode: None, owner: None, group: None })
        .owner = Some(owner);
    1
}

pub extern "C" fn cf_file_security_set_group(fs_ref: *mut c_void, group: u32) -> u8 {
    if fs_ref.is_null() {
        return 0;
    }
    file_secs()
        .lock()
        .unwrap()
        .entry(fs_ref as usize)
        .or_insert(FileSecurity { mode: None, owner: None, group: None })
        .group = Some(group);
    1
}

// --- launch_data_* (legacy launchd C API) ---

const LAUNCH_DATA_DICTIONARY: c_int = 1;
const LAUNCH_DATA_ARRAY: c_int = 2;
const LAUNCH_DATA_FD: c_int = 3;
const LAUNCH_DATA_INTEGER: c_int = 4;
const LAUNCH_DATA_REAL: c_int = 5;
const LAUNCH_DATA_BOOL: c_int = 6;
const LAUNCH_DATA_STRING: c_int = 7;
const LAUNCH_DATA_OPAQUE: c_int = 8;
const LAUNCH_DATA_ERRNO: c_int = 9;

enum LaunchVal {
    Dict(HashMap<String, *mut LaunchData>),
    Array(Vec<*mut LaunchData>),
    Int(i64),
    String(CString),
    Errno(c_int),
    Empty,
}

pub struct LaunchData {
    kind: c_int,
    val: LaunchVal,
}

pub extern "C" fn launch_data_alloc(kind: c_int) -> *mut LaunchData {
    let val = match kind {
        LAUNCH_DATA_DICTIONARY => LaunchVal::Dict(HashMap::new()),
        LAUNCH_DATA_ARRAY => LaunchVal::Array(Vec::new()),
        LAUNCH_DATA_INTEGER | LAUNCH_DATA_FD | LAUNCH_DATA_BOOL => LaunchVal::Int(0),
        LAUNCH_DATA_STRING => LaunchVal::String(CString::default()),
        LAUNCH_DATA_ERRNO => LaunchVal::Errno(0),
        _ => LaunchVal::Empty,
    };
    Box::into_raw(Box::new(LaunchData { kind, val }))
}

pub extern "C" fn launch_data_get_string(d: *const LaunchData) -> *const c_char {
    if d.is_null() {
        return std::ptr::null();
    }
    match unsafe { &(*d).val } {
        LaunchVal::String(s) => s.as_ptr(),
        _ => std::ptr::null(),
    }
}

pub extern "C" fn launch_data_new_string(s: *const c_char) -> *mut LaunchData {
    let cs = if s.is_null() {
        CString::default()
    } else {
        unsafe { CStr::from_ptr(s) }.to_owned()
    };
    Box::into_raw(Box::new(LaunchData { kind: LAUNCH_DATA_STRING, val: LaunchVal::String(cs) }))
}

pub extern "C" fn launch_data_free(d: *mut LaunchData) {
    if d.is_null() {
        return;
    }
    let b = unsafe { Box::from_raw(d) };
    match b.val {
        LaunchVal::Dict(m) => {
            for (_, v) in m {
                launch_data_free(v);
            }
        }
        LaunchVal::Array(a) => {
            for v in a {
                launch_data_free(v);
            }
        }
        _ => {}
    }
}

pub extern "C" fn launch_data_get_type(d: *const LaunchData) -> c_int {
    if d.is_null() { 0 } else { unsafe { (*d).kind } }
}

pub extern "C" fn launch_data_get_integer(d: *const LaunchData) -> i64 {
    if d.is_null() {
        return 0;
    }
    match unsafe { &(*d).val } {
        LaunchVal::Int(v) => *v,
        _ => 0,
    }
}

pub extern "C" fn launch_data_get_errno(d: *const LaunchData) -> c_int {
    if d.is_null() {
        return 0;
    }
    match unsafe { &(*d).val } {
        LaunchVal::Errno(e) => *e,
        _ => 0,
    }
}

pub extern "C" fn launch_data_dict_insert(dict: *mut LaunchData, val: *mut LaunchData, key: *const c_char) -> bool {
    if dict.is_null() || val.is_null() || key.is_null() {
        return false;
    }
    let k = unsafe { CStr::from_ptr(key) }.to_string_lossy().into_owned();
    if let LaunchVal::Dict(m) = unsafe { &mut (*dict).val } {
        if let Some(old) = m.insert(k, val) {
            if old != val {
                launch_data_free(old);
            }
        }
        true
    } else {
        false
    }
}

pub extern "C" fn launch_data_dict_lookup(dict: *const LaunchData, key: *const c_char) -> *mut LaunchData {
    if dict.is_null() || key.is_null() {
        return std::ptr::null_mut();
    }
    let k = unsafe { CStr::from_ptr(key) }.to_string_lossy();
    if let LaunchVal::Dict(m) = unsafe { &(*dict).val } {
        m.get(k.as_ref()).copied().unwrap_or(std::ptr::null_mut())
    } else {
        std::ptr::null_mut()
    }
}

pub extern "C" fn launch_msg(_request: *const LaunchData) -> *mut LaunchData {
    let _ = (LAUNCH_DATA_REAL, LAUNCH_DATA_OPAQUE);
    Box::into_raw(Box::new(LaunchData {
        kind: LAUNCH_DATA_ERRNO,
        val: LaunchVal::Errno(3 /* ESRCH: no launchd job */),
    }))
}

pub fn register(syms: &mut HashMap<&'static str, usize>) {
    for (name, addr) in [
        ("___mb_cur_max", &raw const MB_CUR_MAX_VAL as usize),
        ("_sandbox_extension_issue_file", sandbox_extension_issue_file as *const () as usize),
        ("_sandbox_extension_consume", sandbox_extension_consume as *const () as usize),
        ("_sandbox_extension_release", sandbox_extension_release as *const () as usize),
        ("_CSBackupSetItemExcluded", cs_backup_set_item_excluded as *const () as usize),
        ("__dyld_shared_cache_contains_path", dyld_shared_cache_contains_path as *const () as usize),
        ("__os_activity_initiate", os_activity_initiate as *const () as usize),
        ("_hash_create", hash_create as *const () as usize),
        ("_hash_search", hash_search as *const () as usize),
        ("_CFBagGetTypeID", cf_bag_get_type_id as *const () as usize),
        ("_CFURLCreateFileReferenceURL", cf_url_create_file_reference_url as *const () as usize),
        ("__CFURLCopyPropertyListRepresentation", cf_url_copy_plist_rep as *const () as usize),
        ("__CFURLCreateFromPropertyListRepresentation", cf_url_create_from_plist_rep as *const () as usize),
        ("___CFStringMakeConstantString", cf_string_make_constant_string as *const () as usize),
        ("_CFFileSecurityGetMode", cf_file_security_get_mode as *const () as usize),
        ("_CFFileSecuritySetMode", cf_file_security_set_mode as *const () as usize),
        ("_CFFileSecuritySetOwner", cf_file_security_set_owner as *const () as usize),
        ("_CFFileSecuritySetGroup", cf_file_security_set_group as *const () as usize),
        ("_launch_data_alloc", launch_data_alloc as *const () as usize),
        ("_launch_data_new_string", launch_data_new_string as *const () as usize),
        ("_launch_data_get_string", launch_data_get_string as *const () as usize),
        ("_launch_data_free", launch_data_free as *const () as usize),
        ("_launch_data_get_type", launch_data_get_type as *const () as usize),
        ("_launch_data_get_integer", launch_data_get_integer as *const () as usize),
        ("_launch_data_get_errno", launch_data_get_errno as *const () as usize),
        ("_launch_data_dict_insert", launch_data_dict_insert as *const () as usize),
        ("_launch_data_dict_lookup", launch_data_dict_lookup as *const () as usize),
        ("_launch_msg", launch_msg as *const () as usize),
    ] {
        syms.insert(name, addr);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sandbox_extension_and_launch_data_roundtrip() {
        let tok = sandbox_extension_issue_file(c"com.apple.app-sandbox.read".as_ptr(), c"/tmp/demo".as_ptr(), 0);
        assert!(!tok.is_null());
        let h = sandbox_extension_consume(tok);
        assert!(h > 0);
        assert_eq!(sandbox_extension_release(h), 0);
        assert_eq!(sandbox_extension_release(h), -1);

        let d = launch_data_alloc(LAUNCH_DATA_DICTIONARY);
        let s = launch_data_new_string(c"demo".as_ptr());
        assert!(launch_data_dict_insert(d, s, c"Label".as_ptr()));
        assert_eq!(launch_data_dict_lookup(d, c"Label".as_ptr()), s);
        let rep = launch_msg(d);
        assert_eq!(launch_data_get_type(rep), LAUNCH_DATA_ERRNO);
        assert_eq!(launch_data_get_errno(rep), 3);
        launch_data_free(rep);
        launch_data_free(d);
    }
}
