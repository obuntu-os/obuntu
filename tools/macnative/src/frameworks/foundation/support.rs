//! Shared pieces for Foundation classes: registration, toll-free retain, and strings.

use super::super::corefoundation::cf::{self, bridge};
use super::super::objc;
use std::ffi::{CStr, VaList};
use std::sync::{LazyLock, Mutex};

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct NSRange {
    pub location: u64,
    pub length: u64,
}

impl NSRange {
    pub fn new(location: u64, length: u64) -> Self {
        Self { location, length }
    }
    pub fn not_found() -> Self {
        Self { location: i64::MAX as u64, length: 0 }
    }
    pub fn from_cf(loc: i64, len: i64) -> Self {
        if loc < 0 {
            Self::not_found()
        } else {
            Self { location: loc as u64, length: len.max(0) as u64 }
        }
    }
}

pub struct Class {
    pub cls: u64,
}

impl Class {
    pub fn new(name: &str, superclass: &str) -> Self {
        let sup = if superclass.is_empty() || superclass == "NSObject" { 0 } else { objc::class_by_name(superclass) };
        Self { cls: objc::define_class(name, sup, 0) }
    }
    pub fn inst(self, name: &str, imp: *const (), types: &str) -> Self {
        objc::add_method(self.cls, name, imp as u64, types, false);
        self
    }
    pub fn meta(self, name: &str, imp: *const (), types: &str) -> Self {
        objc::add_method(self.cls, name, imp as u64, types, true);
        self
    }
    /// Retain, release, equality and description go through CoreFoundation.
    pub fn toll(self) -> Self {
        self.inst("retain", toll_retain as *const (), "@@:")
            .inst("release", toll_release as *const (), "v@:")
            .inst("autorelease", toll_autorelease as *const (), "@@:")
            .inst("retainCount", toll_count as *const (), "Q@:")
            .inst("dealloc", toll_dealloc as *const (), "v@:")
            .inst("isEqual:", toll_equal as *const (), "B@:@")
            .inst("hash", toll_hash as *const (), "Q@:")
            .inst("description", toll_desc as *const (), "@@:")
            .inst("debugDescription", toll_desc as *const (), "@@:")
    }
}

pub fn class(name: &str) -> u64 {
    objc::class_by_name(name)
}

pub fn inherits(cls: u64, name: &str) -> bool {
    let want = class(name);
    if want == 0 {
        return false;
    }
    let mut c = cls;
    for _ in 0..64 {
        if c == 0 {
            return false;
        }
        if c == want {
            return true;
        }
        c = unsafe { objc::msg_send(c, "superclass", &[]) };
    }
    false
}

pub fn stamp(obj: u64, cls: u64) -> u64 {
    if obj != 0 && cls != 0 {
        unsafe { *(obj as *mut u64) = cls }
    }
    obj
}

/// `+new` for classes whose `+alloc` makes the storage (CF-backed strings, collections, data,
/// dates, UUIDs): `[[cls alloc] init]` by message, as Foundation does, so the class's own
/// `+alloc` runs instead of a bare instance with no storage.
pub unsafe extern "C" fn alloc_then_init(cls: u64, _: u64) -> u64 {
    let obj = objc::msg_send(cls, "alloc", &[]);
    if obj == 0 {
        return 0;
    }
    objc::msg_send(obj, "init", &[])
}

pub fn autorelease(obj: u64) -> u64 {
    if obj == 0 {
        return 0;
    }
    objc::push_autorelease(obj)
}

pub fn retain_msg(obj: u64) {
    if obj != 0 {
        unsafe { objc::msg_send(obj, "retain", &[]) };
    }
}

pub fn release_msg(obj: u64) {
    if obj != 0 {
        unsafe { objc::msg_send(obj, "release", &[]) };
    }
}

pub fn text(obj: u64) -> String {
    bridge::str_text(obj as _).unwrap_or_default()
}

pub fn cstr(p: u64) -> String {
    if p == 0 {
        return String::new();
    }
    unsafe { CStr::from_ptr(p as *const i8).to_string_lossy().into_owned() }
}

pub fn ns(s: &str) -> u64 {
    autorelease(bridge::str_new(s, false) as u64)
}

pub fn ns_kept(s: &str) -> u64 {
    bridge::str_new(s, false) as u64
}

pub fn yes(v: bool) -> u64 {
    u64::from(v)
}

pub fn format_obj(fmt: u64, ap: &mut VaList) -> u64 {
    let made = bridge::str_format(fmt as _, ap);
    autorelease(made as u64)
}

static UTF8: LazyLock<Mutex<std::collections::HashMap<u64, Vec<u8>>>> = LazyLock::new(|| Mutex::new(std::collections::HashMap::new()));

pub fn utf8_ptr(obj: u64) -> u64 {
    let direct = bridge::str_utf8(obj as _);
    if !direct.is_null() {
        return direct as u64;
    }
    let mut bytes = text(obj).into_bytes();
    bytes.push(0);
    let mut g = UTF8.lock().unwrap_or_else(|e| e.into_inner());
    let e = g.entry(obj).or_default();
    if e.as_slice() != bytes.as_slice() {
        e.clear();
        e.extend_from_slice(&bytes);
    }
    e.as_ptr() as u64
}

fn clear_utf8(obj: u64) {
    UTF8.lock().unwrap_or_else(|e| e.into_inner()).remove(&obj);
}

unsafe extern "C" fn toll_retain(this: u64, _: u64) -> u64 {
    if cf::type_id(this as _) != 0 {
        bridge::retain(this as _) as u64
    } else {
        objc::root_retain(this)
    }
}
unsafe extern "C" fn toll_release(this: u64, _: u64) {
    if cf::type_id(this as _) != 0 {
        if bridge::retains(this as _) <= 1 {
            clear_utf8(this);
        }
        bridge::release(this as _);
    } else {
        objc::root_release(this);
    }
}
unsafe extern "C" fn toll_autorelease(this: u64, _: u64) -> u64 {
    autorelease(this)
}
unsafe extern "C" fn toll_count(this: u64, _: u64) -> u64 {
    if cf::type_id(this as _) != 0 {
        bridge::retains(this as _) as u64
    } else {
        1
    }
}
unsafe extern "C" fn toll_dealloc(this: u64, _: u64) {
    if cf::type_id(this as _) != 0 {
        clear_utf8(this);
        if bridge::retains(this as _) > 0 {
            bridge::release(this as _);
        }
    } else {
        objc::destruct_and_free_object(this);
    }
}
unsafe extern "C" fn toll_equal(this: u64, _: u64, other: u64) -> u64 {
    if this == other {
        return 1;
    }
    if let (Some(a), Some(b)) = (bridge::num_as_f64(this as _), bridge::num_as_f64(other as _)) {
        return yes(a == b);
    }
    yes(bridge::equal(this as _, other as _))
}
unsafe extern "C" fn toll_hash(this: u64, _: u64) -> u64 {
    bridge::hash(this as _)
}
unsafe extern "C" fn toll_desc(this: u64, _: u64) -> u64 {
    ns(&cf::describe(this as _))
}

pub fn write_ns_error(slot: *mut u64, domain: u64, code: i64, msg: &str) {
    if slot.is_null() {
        return;
    }
    let s = bridge::str_new(msg, false);
    let info = bridge::dict_from(&[bridge::err_key_desc()], &[s], false);
    bridge::release(s);
    let err = bridge::err_new(domain as _, code, info);
    bridge::release(info);
    unsafe { *slot = autorelease(err as u64) };
}

pub fn write_io(slot: *mut u64, err: &std::io::Error) {
    let code = err.raw_os_error().unwrap_or(libc_eio()) as i64;
    write_ns_error(slot, bridge::err_posix() as u64, code, &err.to_string());
}

fn libc_eio() -> i32 {
    5
}

pub unsafe fn call_block3(block: u64, a: u64, b: u64, c: u64) {
    if block == 0 {
        return;
    }
    let invoke = *((block + 16) as *const u64);
    if invoke == 0 {
        return;
    }
    let invoke = crate::rosetta::bridge::ensure_host_callable(invoke);
    let f: extern "C" fn(u64, u64, u64, u64) = std::mem::transmute(invoke);
    f(block, a, b, c);
}

pub fn bundle_id() -> String {
    bridge::bundle_identifier_string().unwrap_or_else(|| "unknown".into())
}

pub fn home_dir() -> std::path::PathBuf {
    std::path::PathBuf::from(std::env::var("HOME").unwrap_or_else(|_| "/tmp".into()))
}

/// XDG roots for a Mac app's `~/Library/...` directories.
pub fn mac_support() -> std::path::PathBuf {
    home_dir().join(".local/share/obuntu-mac").join(bundle_id())
}
pub fn mac_cache() -> std::path::PathBuf {
    home_dir().join(".cache/obuntu-mac").join(bundle_id())
}
pub fn mac_tmp() -> std::path::PathBuf {
    std::env::temp_dir().join("obuntu-mac").join(bundle_id())
}

pub fn directory_path(which: u64) -> std::path::PathBuf {
    let home = home_dir();
    let support = mac_support();
    match which {
        5 => support.join("Library"),
        9 => support.join("Documents"),
        12 => home.join("Desktop"),
        13 => mac_cache(),
        14 => support.clone(),
        15 => home.join("Downloads"),
        17 => home.join("Movies"),
        18 => home.join("Music"),
        19 => home.join("Pictures"),
        99 | 102 => support.join("Trash"),
        _ => support.join("Library"),
    }
}

pub fn ensure_system_version_plist() -> String {
    use std::sync::OnceLock;
    static PATH: OnceLock<String> = OnceLock::new();
    PATH.get_or_init(|| {
        let dir = std::env::var_os("XDG_RUNTIME_DIR")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(std::env::temp_dir)
            .join("obuntu-mac");
        let _ = std::fs::create_dir_all(&dir);
        let p = dir.join("SystemVersion.plist");
        if !p.exists() {
            let xml = "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n\
<plist version=\"1.0\">\n<dict>\n\
\t<key>ProductBuildVersion</key>\n\t<string>24E248</string>\n\
\t<key>ProductCopyright</key>\n\t<string>1983-2025 Apple Inc.</string>\n\
\t<key>ProductName</key>\n\t<string>macOS</string>\n\
\t<key>ProductUserVisibleVersion</key>\n\t<string>15.4</string>\n\
\t<key>ProductVersion</key>\n\t<string>15.4</string>\n\
</dict>\n</plist>\n";
            let _ = std::fs::write(&p, xml);
        }
        p.display().to_string()
    })
    .clone()
}

/// Rewrite `~/Library/Application Support` and the other well-known Mac folders
/// onto the Obuntu XDG roots for this bundle.
pub fn rewrite_mac_path(path: &str) -> String {
    let expanded = if path == "~" {
        home_dir().display().to_string()
    } else if let Some(rest) = path.strip_prefix("~/") {
        format!("{}/{rest}", home_dir().display())
    } else if let Some(rest) = path.strip_prefix("~") {
        format!("{}{rest}", home_dir().display())
    } else {
        path.to_string()
    };
    if expanded == "/System/Library/CoreServices/SystemVersion.plist"
        || expanded == "/System/Library/CoreServices/ServerVersion.plist"
    {
        return ensure_system_version_plist();
    }
    let home = home_dir().display().to_string();
    let pairs = [
        (format!("{home}/Library/Application Support"), mac_support().display().to_string()),
        (format!("{home}/Library/Caches"), mac_cache().display().to_string()),
        (format!("{home}/Library/Preferences"), format!("{home}/.config/obuntu/mac-prefs")),
        (format!("{home}/Library"), mac_support().join("Library").display().to_string()),
    ];
    for (from, to) in pairs {
        if expanded == from {
            return to;
        }
        let prefix = format!("{from}/");
        if let Some(rest) = expanded.strip_prefix(&prefix) {
            return format!("{to}/{rest}");
        }
    }
    expanded
}

pub fn standardize(path: &str) -> String {
    let path = rewrite_mac_path(path);
    let mut out: Vec<&str> = Vec::new();
    let abs = path.starts_with('/');
    for c in path.split('/') {
        if c.is_empty() || c == "." {
            continue;
        }
        if c == ".." {
            out.pop();
        } else {
            out.push(c);
        }
    }
    if abs {
        format!("/{}", out.join("/"))
    } else if out.is_empty() {
        ".".into()
    } else {
        out.join("/")
    }
}

pub fn open_target(target: &str) {
    crate::desktop::open(target);
}
