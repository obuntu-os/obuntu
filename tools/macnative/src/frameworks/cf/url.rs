//! CFURL for file and http URLs, including path components.

use super::{alloc_obj, hash_bytes, header, release, retain, CFTypeRef, TYPE_URL};

#[derive(Clone)]
struct Parts {
    absolute: String,
    scheme: String,
    user: String,
    password: String,
    host: String,
    port: Option<u16>,
    path: String,
    query: String,
    fragment: String,
}

#[repr(C)]
struct Obj {
    _hdr: super::Header,
    parts: Parts,
    string: CFTypeRef,
}

fn percent_encode(path: &str) -> String {
    let mut out = String::new();
    for b in path.bytes() {
        let ok = matches!(b, b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' | b'/');
        if ok {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let (Some(h), Some(l)) = (hex(b[i + 1]), hex(b[i + 2])) {
                out.push((h << 4) | l);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex(c: u8) -> Option<u8> {
    match c {
        b'0'..=b'9' => Some(c - b'0'),
        b'a'..=b'f' => Some(c - b'a' + 10),
        b'A'..=b'F' => Some(c - b'A' + 10),
        _ => None,
    }
}

fn parse(input: &str, base: Option<&Parts>) -> Parts {
    let (input, fragment) = split_once_owned(input, '#');
    let (input, query) = split_once_owned(&input, '?');
    let (scheme, rest) = if let Some((sch, rest)) = split_scheme(&input) {
        (sch, rest)
    } else if let Some(base) = base {
        return resolve_relative(&input, query, fragment, base);
    } else {
        (String::new(), input)
    };
    let (user, password, host, port, path) = if let Some(rest) = rest.strip_prefix("//") {
        let (auth, path) = match rest.find('/') {
            Some(i) => (rest[..i].to_string(), rest[i..].to_string()),
            None => (rest.to_string(), String::new()),
        };
        let (user, password, hostport) = if let Some((userinfo, hp)) = auth.rsplit_once('@') {
            if let Some((u, p)) = userinfo.split_once(':') {
                (u.to_string(), p.to_string(), hp.to_string())
            } else {
                (userinfo.to_string(), String::new(), hp.to_string())
            }
        } else {
            (String::new(), String::new(), auth)
        };
        let (host, port) = split_host_port(&hostport);
        (user, password, host, port, if path.is_empty() { "/".into() } else { path })
    } else {
        (String::new(), String::new(), String::new(), None, rest)
    };
    let path = if path.is_empty() { "/".into() } else { path };
    let absolute = build(&scheme, &user, &password, &host, port, &path, &query, &fragment);
    Parts { absolute, scheme, user, password, host, port, path, query, fragment }
}

fn split_once_owned(s: &str, sep: char) -> (String, String) {
    match s.find(sep) {
        Some(i) => (s[..i].to_string(), s[i + 1..].to_string()),
        None => (s.to_string(), String::new()),
    }
}

fn split_scheme(s: &str) -> Option<(String, String)> {
    let bytes = s.as_bytes();
    if bytes.is_empty() || !bytes[0].is_ascii_alphabetic() {
        return None;
    }
    let mut i = 1;
    while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'+' || bytes[i] == b'-' || bytes[i] == b'.') {
        i += 1;
    }
    if i < bytes.len() && bytes[i] == b':' {
        Some((s[..i].to_string(), s[i + 1..].to_string()))
    } else {
        None
    }
}

fn split_host_port(auth: &str) -> (String, Option<u16>) {
    if let Some(rest) = auth.strip_prefix('[') {
        if let Some(end) = rest.find(']') {
            let host = rest[..end].to_string();
            let port = rest[end + 1..].strip_prefix(':').and_then(|p| p.parse().ok());
            return (host, port);
        }
    }
    if let Some((h, p)) = auth.rsplit_once(':') {
        if !h.contains(':') {
            if let Ok(port) = p.parse() {
                return (h.to_string(), Some(port));
            }
        }
    }
    (auth.to_string(), None)
}

fn resolve_relative(rel: &str, query: String, fragment: String, base: &Parts) -> Parts {
    let path = if rel.starts_with('/') {
        rel.to_string()
    } else {
        let dir = dir_of(&base.path);
        let joined = if dir.ends_with('/') { format!("{dir}{rel}") } else { format!("{dir}/{rel}") };
        normalize_path(&joined)
    };
    let query = if query.is_empty() && !rel.contains('?') { base.query.clone() } else { query };
    let absolute = build(&base.scheme, &base.user, &base.password, &base.host, base.port, &path, &query, &fragment);
    Parts { absolute, scheme: base.scheme.clone(), user: base.user.clone(), password: base.password.clone(), host: base.host.clone(), port: base.port, path, query, fragment }
}

fn dir_of(path: &str) -> String {
    if path.ends_with('/') {
        return path.to_string();
    }
    match path.rfind('/') {
        Some(i) => path[..=i].to_string(),
        None => "/".into(),
    }
}

fn normalize_path(path: &str) -> String {
    let abs = path.starts_with('/');
    let mut stack = Vec::new();
    for seg in path.split('/') {
        if seg.is_empty() || seg == "." {
            continue;
        }
        if seg == ".." {
            stack.pop();
        } else {
            stack.push(seg);
        }
    }
    let mut out = String::new();
    if abs {
        out.push('/');
    }
    out.push_str(&stack.join("/"));
    if path.ends_with('/') && !out.ends_with('/') {
        out.push('/');
    }
    if out.is_empty() { "/".into() } else { out }
}

fn build(scheme: &str, user: &str, password: &str, host: &str, port: Option<u16>, path: &str, query: &str, fragment: &str) -> String {
    let mut s = String::new();
    if !scheme.is_empty() {
        s.push_str(scheme);
        s.push(':');
    }
    if !scheme.is_empty() && (scheme == "file" || scheme == "http" || scheme == "https" || !host.is_empty()) {
        s.push_str("//");
        if scheme == "file" && host.is_empty() {
            // file:///path
        } else {
            if !user.is_empty() {
                s.push_str(user);
                if !password.is_empty() {
                    s.push(':');
                    s.push_str(password);
                }
                s.push('@');
            }
            s.push_str(host);
            if let Some(p) = port {
                s.push(':');
                s.push_str(&p.to_string());
            }
        }
    }
    if !path.is_empty() {
        if !path.starts_with('/') && s.ends_with("//") {
            s.push('/');
        }
        s.push_str(path);
    } else if s.ends_with("//") {
        s.push('/');
    }
    if !query.is_empty() {
        s.push('?');
        s.push_str(query);
    }
    if !fragment.is_empty() {
        s.push('#');
        s.push_str(fragment);
    }
    s
}

fn from_fs(path: &str, is_dir: bool) -> Parts {
    let mut path = path.to_string();
    if is_dir && !path.ends_with('/') && !path.is_empty() {
        path.push('/');
    }
    if !path.starts_with('/') {
        path.insert(0, '/');
    }
    let encoded = percent_encode(&path);
    let absolute = format!("file://{encoded}");
    Parts { absolute, scheme: "file".into(), user: String::new(), password: String::new(), host: String::new(), port: None, path: encoded, query: String::new(), fragment: String::new() }
}

fn make(parts: Parts) -> CFTypeRef {
    let string = super::string::from_str(&parts.absolute);
    alloc_obj(Obj { _hdr: header(TYPE_URL, false, false), parts, string }) as CFTypeRef
}

fn obj(p: CFTypeRef) -> Option<&'static Obj> {
    if super::type_id(p) != TYPE_URL as usize {
        return None;
    }
    Some(unsafe { &*(p as *const Obj) })
}

pub(crate) fn fs_path(p: CFTypeRef) -> Option<String> {
    let o = obj(p)?;
    let path = percent_decode(&o.parts.path);
    if o.parts.scheme == "file" || o.parts.scheme.is_empty() {
        Some(path)
    } else {
        Some(path)
    }
}

pub(super) fn equal(a: CFTypeRef, b: CFTypeRef) -> bool {
    match (obj(a), obj(b)) {
        (Some(x), Some(y)) => x.parts.absolute == y.parts.absolute,
        _ => false,
    }
}
pub(super) fn hash(p: CFTypeRef) -> u64 {
    obj(p).map(|o| hash_bytes(o.parts.absolute.as_bytes())).unwrap_or(0)
}
pub(super) fn describe(p: CFTypeRef) -> String {
    obj(p).map(|o| o.parts.absolute.clone()).unwrap_or_default()
}
pub(super) fn destroy(p: CFTypeRef) {
    let o = unsafe { Box::from_raw(p as *mut Obj) };
    release(o.string);
}

fn proxy_key(text: &'static str) -> u64 {
    use std::collections::HashMap;
    use std::sync::atomic::AtomicU64;
    use std::sync::{Mutex, OnceLock};
    static OBJS: OnceLock<Mutex<HashMap<&'static str, usize>>> = OnceLock::new();
    static CELLS: OnceLock<Mutex<HashMap<&'static str, &'static AtomicU64>>> = OnceLock::new();
    let obj = {
        let objs = OBJS.get_or_init(|| Mutex::new(HashMap::new()));
        let mut objs = objs.lock().unwrap_or_else(|e| e.into_inner());
        *objs.entry(text).or_insert_with(|| super::string::immortal(text) as usize) as CFTypeRef
    };
    let cells = CELLS.get_or_init(|| Mutex::new(HashMap::new()));
    let mut cells = cells.lock().unwrap_or_else(|e| e.into_inner());
    let cell = *cells.entry(text).or_insert_with(|| Box::leak(Box::new(AtomicU64::new(0))));
    super::export_cell(cell, obj)
}

fn copy_string(s: &str) -> CFTypeRef {
    if s.is_empty() { std::ptr::null() } else { super::string::from_str(s) }
}

fn last_component(path: &str) -> String {
    let trimmed = path.trim_end_matches('/');
    if trimmed.is_empty() {
        return "/".into();
    }
    let name = trimmed.rsplit('/').next().unwrap_or(trimmed);
    if path.ends_with('/') && path != "/" {
        format!("{name}/")
    } else {
        name.to_string()
    }
}

fn extension_of(path: &str) -> String {
    let name = last_component(path);
    let name = name.trim_end_matches('/');
    match name.rsplit_once('.') {
        Some((base, ext)) if !base.is_empty() && !ext.is_empty() => ext.to_string(),
        _ => String::new(),
    }
}

pub(super) fn lookup(n: &str) -> Option<u64> {
    match n {
        "CFURLGetTypeID" => Some(cf_url_get_type_id as u64),
        "CFURLCreateWithString" => Some(cf_url_create_with_string as u64),
        "CFURLCreateWithBytes" => Some(cf_url_create_with_bytes as u64),
        "CFURLCreateStringByReplacingPercentEscapes" => Some(cf_url_replace_percent_escapes as u64),
        "CFURLCreateStringByReplacingPercentEscapesUsingEncoding" => Some(cf_url_replace_percent_escapes_enc as u64),
        "CFURLCreateWithFileSystemPath" => Some(cf_url_create_with_fs_path as u64),
        "CFURLCreateWithFileSystemPathRelativeToBase" => Some(cf_url_create_with_fs_path_relative as u64),
        "CFURLCreateFromFileSystemRepresentation" => Some(cf_url_create_from_fs_rep as u64),
        "CFURLCopyAbsoluteURL" => Some(cf_url_copy_absolute as u64),
        "CFURLGetString" => Some(cf_url_get_string as u64),
        "CFURLCopyPath" => Some(cf_url_copy_path as u64),
        "CFURLCopyScheme" => Some(cf_url_copy_scheme as u64),
        "CFURLCopyFileSystemPath" => Some(cf_url_copy_fs_path as u64),
        "CFURLCopyHostName" => Some(cf_url_copy_host as u64),
        "CFURLCopyUserName" => Some(cf_url_copy_user as u64),
        "CFURLCopyPassword" => Some(cf_url_copy_password as u64),
        "CFURLCopyQueryString" => Some(cf_url_copy_query as u64),
        "CFURLCopyFragment" => Some(cf_url_copy_fragment as u64),
        "CFURLCopyLastPathComponent" => Some(cf_url_copy_last as u64),
        "CFURLCopyPathExtension" => Some(cf_url_copy_extension as u64),
        "CFURLCreateCopyDeletingLastPathComponent" => Some(cf_url_delete_last as u64),
        "CFURLCreateCopyAppendingPathComponent" => Some(cf_url_append_component as u64),
        "CFURLCreateCopyAppendingPathExtension" => Some(cf_url_append_extension as u64),
        "CFURLCreateCopyDeletingPathExtension" => Some(cf_url_delete_extension as u64),
        "CFURLGetFileSystemRepresentation" => Some(cf_url_get_fs_rep as u64),
        "CFURLGetPortNumber" => Some(cf_url_get_port as u64),
        "CFURLCopyResourcePropertyForKey" => Some(cf_url_copy_resource_property as u64),
        "CFURLEnumeratorCreateForMountedVolumes" => Some(cf_url_enum_volumes as u64),
        "CFURLEnumeratorCreateForDirectoryURL" => Some(cf_url_enum_dir as u64),
        "CFURLEnumeratorGetNextURL" => Some(cf_url_enum_next as u64),
        "CFURLEnumeratorSkipDescendents" => Some(cf_url_enum_skip as u64),
        "CFURLEnumeratorGetDescendentLevel" => Some(cf_url_enum_level as u64),
        "CFURLEnumeratorGetSourceDidChange" => Some(cf_url_enum_changed as u64),
        "kCFURLIsPackageKey" => Some(proxy_key("NSURLIsPackageKey")),
        "kCFURLLocalizedNameKey" => Some(proxy_key("NSURLLocalizedNameKey")),
        "kCFURLNameKey" => Some(proxy_key("NSURLNameKey")),
        "kCFURLIsDirectoryKey" => Some(proxy_key("NSURLIsDirectoryKey")),
        "kCFURLIsRegularFileKey" => Some(proxy_key("NSURLIsRegularFileKey")),
        "kCFURLIsSymbolicLinkKey" => Some(proxy_key("NSURLIsSymbolicLinkKey")),
        "kCFURLFileSizeKey" => Some(proxy_key("NSURLFileSizeKey")),
        "kCFURLContentModificationDateKey" => Some(proxy_key("NSURLContentModificationDateKey")),
        "kCFURLIsHiddenKey" => Some(proxy_key("NSURLIsHiddenKey")),
        "kCFURLVolumeIsEjectableKey" => Some(proxy_key("NSURLVolumeIsEjectableKey")),
        "kCFURLVolumeIsLocalKey" => Some(proxy_key("NSURLVolumeIsLocalKey")),
        "kCFURLVolumeIsRemovableKey" => Some(proxy_key("NSURLVolumeIsRemovableKey")),
        "kCFURLVolumeIsInternalKey" => Some(proxy_key("NSURLVolumeIsInternalKey")),
        "kCFURLVolumeLocalizedNameKey" => Some(proxy_key("NSURLVolumeLocalizedNameKey")),
        "kCFURLVolumeNameKey" => Some(proxy_key("NSURLVolumeNameKey")),
        "_CFURLCopyPropertyListRepresentation" => Some(cf_url_copy_plist_rep as u64),
        "_CFURLCreateFromPropertyListRepresentation" => Some(cf_url_from_plist_rep as u64),
        "kCFNetworkProxiesHTTPEnable" => Some(proxy_key("HTTPEnable")),
        "kCFNetworkProxiesHTTPPort" => Some(proxy_key("HTTPPort")),
        "kCFNetworkProxiesHTTPProxy" => Some(proxy_key("HTTPProxy")),
        "kCFNetworkProxiesHTTPSEnable" => Some(proxy_key("HTTPSEnable")),
        "kCFNetworkProxiesHTTPSPort" => Some(proxy_key("HTTPSPort")),
        "kCFNetworkProxiesHTTPSProxy" => Some(proxy_key("HTTPSProxy")),
        "kCFNetworkProxiesSOCKSEnable" => Some(proxy_key("SOCKSEnable")),
        "kCFNetworkProxiesSOCKSPort" => Some(proxy_key("SOCKSPort")),
        "kCFNetworkProxiesSOCKSProxy" => Some(proxy_key("SOCKSProxy")),
        _ => None,
    }
}

pub(super) unsafe extern "C" fn cf_url_get_type_id() -> usize {
    TYPE_URL as usize
}

// --- CFURLEnumerator (mounted volumes & directory iteration) ---
struct UrlEnumState {
    urls: Vec<CFTypeRef>,
    idx: usize,
}
unsafe impl Send for UrlEnumState {}

static URL_ENUMS: std::sync::Mutex<Option<std::collections::HashMap<usize, UrlEnumState>>> = std::sync::Mutex::new(None);
static NEXT_URL_ENUM: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0x5545_0001);

unsafe extern "C" fn cf_url_enum_volumes(_alloc: CFTypeRef, _opts: usize, _keys: CFTypeRef) -> CFTypeRef {
    let mut paths = Vec::new();
    if let Ok(mounts) = std::fs::read_to_string("/proc/mounts") {
        for line in mounts.lines() {
            let mut it = line.split_whitespace();
            let Some(dev) = it.next() else { continue };
            let Some(mp) = it.next() else { continue };
            let Some(fstype) = it.next() else { continue };
            if dev.starts_with('/') && !matches!(fstype, "proc" | "sysfs" | "devtmpfs" | "tmpfs" | "cgroup2" | "overlay" | "squashfs") {
                let decoded = mp.replace("\\040", " ");
                if !paths.contains(&decoded) {
                    paths.push(decoded);
                }
            }
        }
    }
    if paths.is_empty() {
        paths.push("/".into());
    }
    let urls: Vec<CFTypeRef> = paths.iter().map(|p| {
        let s = super::string::from_str(p);
        let u = cf_url_create_with_fs_path(std::ptr::null(), s, 0, 1);
        release(s);
        u
    }).collect();
    let id = NEXT_URL_ENUM.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    URL_ENUMS.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(Default::default).insert(id, UrlEnumState { urls, idx: 0 });
    id as CFTypeRef
}

unsafe extern "C" fn cf_url_enum_dir(_alloc: CFTypeRef, dir_url: CFTypeRef, _opts: usize, _keys: CFTypeRef) -> CFTypeRef {
    let mut urls = Vec::new();
    if let Some(p) = fs_path(dir_url) {
        if let Ok(rd) = std::fs::read_dir(&p) {
            for e in rd.flatten() {
                let full = e.path().display().to_string();
                let is_dir = e.file_type().map(|t| t.is_dir()).unwrap_or(false);
                let s = super::string::from_str(&full);
                let u = cf_url_create_with_fs_path(std::ptr::null(), s, 0, is_dir as u8);
                release(s);
                urls.push(u);
            }
        }
    }
    let id = NEXT_URL_ENUM.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    URL_ENUMS.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(Default::default).insert(id, UrlEnumState { urls, idx: 0 });
    id as CFTypeRef
}

unsafe extern "C" fn cf_url_enum_next(en: CFTypeRef, out_url: *mut CFTypeRef, out_err: *mut CFTypeRef) -> i64 {
    if !out_err.is_null() {
        *out_err = std::ptr::null();
    }
    let mut g = URL_ENUMS.lock().unwrap_or_else(|e| e.into_inner());
    let Some(st) = g.as_mut().and_then(|m| m.get_mut(&(en as usize))) else {
        return 2; // kCFURLEnumeratorEnd
    };
    if st.idx < st.urls.len() {
        let u = st.urls[st.idx];
        st.idx += 1;
        if !out_url.is_null() {
            *out_url = u;
        }
        1 // kCFURLEnumeratorSuccess
    } else {
        if !out_url.is_null() {
            *out_url = std::ptr::null();
        }
        2 // kCFURLEnumeratorEnd
    }
}

unsafe extern "C" fn cf_url_enum_skip(_en: CFTypeRef) {}
unsafe extern "C" fn cf_url_enum_level(_en: CFTypeRef) -> i64 { 1 }
unsafe extern "C" fn cf_url_enum_changed(_en: CFTypeRef) -> u8 { 0 }
pub(super) unsafe extern "C" fn cf_url_create_with_string(_a: CFTypeRef, s: CFTypeRef, base: CFTypeRef) -> CFTypeRef {
    let Some(text) = super::string::to_string(s) else { return std::ptr::null() };
    let base = obj(base).map(|o| o.parts.clone());
    make(parse(&text, base.as_ref()))
}
pub(super) unsafe extern "C" fn cf_url_create_with_bytes(
    a: CFTypeRef,
    bytes: *const u8,
    len: i64,
    enc: u32,
    base: CFTypeRef,
) -> CFTypeRef {
    if len < 0 || (len > 0 && bytes.is_null()) {
        return std::ptr::null();
    }
    let s = super::string::cf_string_create_with_bytes(a, bytes, len, enc, 0);
    if s.is_null() {
        return std::ptr::null();
    }
    let url = cf_url_create_with_string(a, s, base);
    release(s);
    url
}
fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}
pub(super) unsafe extern "C" fn cf_url_replace_percent_escapes(
    a: CFTypeRef,
    orig: CFTypeRef,
    leave_escaped: CFTypeRef,
) -> CFTypeRef {
    cf_url_replace_percent_escapes_enc(a, orig, leave_escaped, super::string::ENC_UTF8)
}
pub(super) unsafe extern "C" fn cf_url_replace_percent_escapes_enc(
    a: CFTypeRef,
    orig: CFTypeRef,
    leave_escaped: CFTypeRef,
    enc: u32,
) -> CFTypeRef {
    if orig.is_null() || leave_escaped.is_null() {
        return std::ptr::null();
    }
    let Some(src) = super::string::to_string(orig) else { return std::ptr::null() };
    let leave = super::string::to_string(leave_escaped).unwrap_or_default();
    let bytes = src.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(hi), Some(lo)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2])) {
                let decoded = (hi << 4) | lo;
                if !leave.as_bytes().contains(&decoded) {
                    out.push(decoded);
                    i += 3;
                    continue;
                }
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    super::string::cf_string_create_with_bytes(a, out.as_ptr(), out.len() as i64, enc, 0)
}
pub(super) unsafe extern "C" fn cf_url_create_with_fs_path(_a: CFTypeRef, path: CFTypeRef, _style: i64, is_dir: u8) -> CFTypeRef {
    let Some(text) = super::string::to_string(path) else { return std::ptr::null() };
    make(from_fs(&text, is_dir != 0))
}
pub(super) unsafe extern "C" fn cf_url_create_with_fs_path_relative(a: CFTypeRef, path: CFTypeRef, style: i64, is_dir: u8, base: CFTypeRef) -> CFTypeRef {
    let Some(text) = super::string::to_string(path) else { return std::ptr::null() };
    if text.starts_with('/') || obj(base).is_none() {
        return cf_url_create_with_fs_path(a, path, style, is_dir);
    }
    let Some(base_o) = obj(base) else { return std::ptr::null() };
    let dir = fs_path(base).unwrap_or_else(|| "/".into());
    let dir = if dir.ends_with('/') { dir } else { dir_of(&dir) };
    let joined = format!("{dir}{text}");
    make(from_fs(&joined, is_dir != 0))
}
pub(super) unsafe extern "C" fn cf_url_create_from_fs_rep(_a: CFTypeRef, buf: *const u8, len: i64, is_dir: u8) -> CFTypeRef {
    if len < 0 || (len > 0 && buf.is_null()) {
        return std::ptr::null();
    }
    let s = if len == 0 { "" } else { std::str::from_utf8(std::slice::from_raw_parts(buf, len as usize)).unwrap_or("") };
    make(from_fs(s, is_dir != 0))
}
pub(super) unsafe extern "C" fn cf_url_copy_absolute(_a: CFTypeRef, url: CFTypeRef) -> CFTypeRef {
    let Some(o) = obj(url) else { return std::ptr::null() };
    make(o.parts.clone())
}
pub(super) unsafe extern "C" fn cf_url_get_string(url: CFTypeRef) -> CFTypeRef {
    let Some(o) = obj(url) else { return std::ptr::null() };
    retain(o.string);
    // Get rule: do not transfer ownership. The extra retain above would leak one per call.
    release(o.string);
    o.string
}
pub(super) unsafe extern "C" fn cf_url_copy_path(url: CFTypeRef) -> CFTypeRef {
    obj(url).map(|o| copy_string(&o.parts.path)).unwrap_or(std::ptr::null())
}
/// CFURLCopyFileSystemPath(url, style): the path as a CFString (POSIX style; the
/// legacy HFS/Windows styles get the POSIX path too). NULL for non-file URLs.
pub(super) unsafe extern "C" fn cf_url_copy_fs_path(url: CFTypeRef, _style: i64) -> CFTypeRef {
    match fs_path(url) {
        Some(p) => {
            // CF drops a trailing slash except for the root directory
            let t = if p.len() > 1 { p.trim_end_matches('/') } else { p.as_str() };
            super::string::from_str(t)
        }
        None => std::ptr::null(),
    }
}
pub(super) unsafe extern "C" fn cf_url_copy_scheme(url: CFTypeRef) -> CFTypeRef {
    obj(url).map(|o| copy_string(&o.parts.scheme)).unwrap_or(std::ptr::null())
}
pub(super) unsafe extern "C" fn cf_url_copy_host(url: CFTypeRef) -> CFTypeRef {
    obj(url).map(|o| copy_string(&o.parts.host)).unwrap_or(std::ptr::null())
}
pub(super) unsafe extern "C" fn cf_url_copy_user(url: CFTypeRef) -> CFTypeRef {
    obj(url).map(|o| copy_string(&o.parts.user)).unwrap_or(std::ptr::null())
}
pub(super) unsafe extern "C" fn cf_url_copy_password(url: CFTypeRef) -> CFTypeRef {
    obj(url).map(|o| copy_string(&o.parts.password)).unwrap_or(std::ptr::null())
}
pub(super) unsafe extern "C" fn cf_url_copy_query(url: CFTypeRef) -> CFTypeRef {
    obj(url).map(|o| copy_string(&o.parts.query)).unwrap_or(std::ptr::null())
}
pub(super) unsafe extern "C" fn cf_url_copy_fragment(url: CFTypeRef) -> CFTypeRef {
    obj(url).map(|o| copy_string(&o.parts.fragment)).unwrap_or(std::ptr::null())
}
pub(super) unsafe extern "C" fn cf_url_copy_last(url: CFTypeRef) -> CFTypeRef {
    obj(url).map(|o| super::string::from_str(&percent_decode(&last_component(&o.parts.path)))).unwrap_or(std::ptr::null())
}
pub(super) unsafe extern "C" fn cf_url_copy_extension(url: CFTypeRef) -> CFTypeRef {
    let Some(o) = obj(url) else { return std::ptr::null() };
    let ext = extension_of(&percent_decode(&o.parts.path));
    if ext.is_empty() { std::ptr::null() } else { super::string::from_str(&ext) }
}
pub(super) unsafe extern "C" fn cf_url_delete_last(_a: CFTypeRef, url: CFTypeRef) -> CFTypeRef {
    let Some(o) = obj(url) else { return std::ptr::null() };
    let mut parts = o.parts.clone();
    let path = percent_decode(&parts.path);
    let parent = dir_of(path.trim_end_matches('/'));
    parts.path = percent_encode(&parent);
    parts.absolute = build(&parts.scheme, &parts.user, &parts.password, &parts.host, parts.port, &parts.path, &parts.query, &parts.fragment);
    make(parts)
}
pub(super) unsafe extern "C" fn cf_url_append_component(_a: CFTypeRef, url: CFTypeRef, component: CFTypeRef, is_dir: u8) -> CFTypeRef {
    let (Some(o), Some(comp)) = (obj(url), super::string::to_string(component)) else { return std::ptr::null() };
    let mut parts = o.parts.clone();
    let mut path = percent_decode(&parts.path);
    if !path.ends_with('/') {
        path.push('/');
    }
    path.push_str(comp.trim_matches('/'));
    if is_dir != 0 {
        path.push('/');
    }
    parts.path = percent_encode(&path);
    parts.absolute = build(&parts.scheme, &parts.user, &parts.password, &parts.host, parts.port, &parts.path, &parts.query, &parts.fragment);
    make(parts)
}
pub(super) unsafe extern "C" fn cf_url_append_extension(_a: CFTypeRef, url: CFTypeRef, ext: CFTypeRef) -> CFTypeRef {
    let (Some(o), Some(ext)) = (obj(url), super::string::to_string(ext)) else { return std::ptr::null() };
    let mut parts = o.parts.clone();
    let mut path = percent_decode(&parts.path);
    let dir = path.ends_with('/');
    if dir {
        path.pop();
    }
    if path.ends_with('.') {
        path.pop();
    }
    path.push('.');
    path.push_str(ext.trim_start_matches('.'));
    if dir {
        path.push('/');
    }
    parts.path = percent_encode(&path);
    parts.absolute = build(&parts.scheme, &parts.user, &parts.password, &parts.host, parts.port, &parts.path, &parts.query, &parts.fragment);
    make(parts)
}
pub(super) unsafe extern "C" fn cf_url_delete_extension(_a: CFTypeRef, url: CFTypeRef) -> CFTypeRef {
    let Some(o) = obj(url) else { return std::ptr::null() };
    let mut parts = o.parts.clone();
    let mut path = percent_decode(&parts.path);
    let dir = path.ends_with('/');
    if dir {
        path.pop();
    }
    if let Some(dot) = path.rfind('.') {
        if path[dot + 1..].chars().all(|c| c != '/') && dot > 0 && !path[..dot].ends_with('/') {
            path.truncate(dot);
        }
    }
    if dir {
        path.push('/');
    }
    parts.path = percent_encode(&path);
    parts.absolute = build(&parts.scheme, &parts.user, &parts.password, &parts.host, parts.port, &parts.path, &parts.query, &parts.fragment);
    make(parts)
}
pub(super) unsafe extern "C" fn cf_url_get_fs_rep(url: CFTypeRef, _resolve: u8, buf: *mut u8, max: i64) -> u8 {
    if buf.is_null() || max <= 0 {
        return 0;
    }
    let Some(path) = fs_path(url) else { return 0 };
    let bytes = path.as_bytes();
    if bytes.len() + 1 > max as usize {
        return 0;
    }
    std::ptr::copy_nonoverlapping(bytes.as_ptr(), buf, bytes.len());
    *buf.add(bytes.len()) = 0;
    1
}
/// `_CFURLCopyPropertyListRepresentation`: `{_CFURLStringType: 15, _CFURLString: <absolute URL>}`
/// (15 = full URL representation, as CFURL writes it), readable by the inverse below.
pub(super) unsafe extern "C" fn cf_url_copy_plist_rep(url: CFTypeRef) -> CFTypeRef {
    let Some(o) = obj(url) else { return std::ptr::null() };
    let k1 = super::string::from_str("_CFURLStringType");
    let k2 = super::string::from_str("_CFURLString");
    let v1 = super::bridge::num_i64(15);
    let v2 = super::string::from_str(&o.parts.absolute);
    let d = super::bridge::dict_from(&[k1, k2], &[v1, v2], false);
    for x in [k1, k2, v1, v2] {
        release(x);
    }
    d
}
pub(super) unsafe extern "C" fn cf_url_from_plist_rep(_a: CFTypeRef, plist: CFTypeRef) -> CFTypeRef {
    let k1 = super::string::from_str("_CFURLStringType");
    let k2 = super::string::from_str("_CFURLString");
    let kind = super::bridge::num_as_i64(super::bridge::dict_get(plist, k1)).unwrap_or(15);
    let s = super::bridge::dict_get(plist, k2);
    release(k1);
    release(k2);
    if super::string::to_string(s).is_none() {
        return std::ptr::null();
    }
    match kind {
        // POSIX / HFS / Windows path styles: a file-system path.
        0..=2 => unsafe { cf_url_create_with_fs_path(std::ptr::null(), s, 0, 0) },
        _ => unsafe { cf_url_create_with_string(std::ptr::null(), s, std::ptr::null()) },
    }
}
pub(super) unsafe extern "C" fn cf_url_copy_resource_property(url: CFTypeRef, key: CFTypeRef, out: *mut CFTypeRef, _err: *mut CFTypeRef) -> u8 {
    if out.is_null() {
        return 0;
    }
    let Some(path) = fs_path(url) else { return 0 };
    let key_s = super::string::to_string(key).unwrap_or_default();
    let p = std::path::Path::new(&path);
    let meta = std::fs::symlink_metadata(p).ok();
    let boolean = |b: bool| {
        let v = if b { super::prim::true_obj() } else { super::prim::false_obj() };
        super::retain(v)
    };
    let name = || p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| path.clone());
    let simple: Option<CFTypeRef> = match key_s.as_str() {
        "NSURLNameKey" => Some(super::string::from_str(&name())),
        // Finder hides .app; Obuntu shows names as they are, minus a bundle's extension.
        "NSURLLocalizedNameKey" => {
            let n = name();
            let shown = if p.is_dir() && (n.ends_with(".app")) { n.trim_end_matches(".app").to_string() } else { n };
            Some(super::string::from_str(&shown))
        }
        "NSURLIsDirectoryKey" => meta.as_ref().map(|m| boolean(m.is_dir())),
        "NSURLIsRegularFileKey" => meta.as_ref().map(|m| boolean(m.is_file())),
        "NSURLIsSymbolicLinkKey" => meta.as_ref().map(|m| boolean(m.file_type().is_symlink())),
        "NSURLIsHiddenKey" => Some(boolean(name().starts_with('.'))),
        "NSURLFileSizeKey" => meta.as_ref().filter(|m| m.is_file()).map(|m| super::bridge::num_i64(m.len() as i64)),
        "NSURLContentModificationDateKey" => meta.as_ref().and_then(|m| m.modified().ok()).map(|t| {
            let secs = t.duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0);
            super::bridge::date_new(secs - 978_307_200.0)
        }),
        _ => None,
    };
    if let Some(v) = simple {
        unsafe { *out = v };
        return 1;
    }
    if key_s == "NSURLIsPackageKey" || key_s == "kCFURLIsPackageKey" {
        let p = std::path::Path::new(&path);
        let is_pkg = p.is_dir() && (path.ends_with(".app") || path.ends_with(".framework") || p.join("Contents").is_dir());
        let value = if is_pkg { super::prim::true_obj() } else { super::prim::false_obj() };
        super::retain(value);
        unsafe { *out = value };
        return 1;
    }
    0
}
pub(super) unsafe extern "C" fn cf_url_get_port(url: CFTypeRef) -> i32 {
    obj(url).and_then(|o| o.parts.port).map(|p| p as i32).unwrap_or(-1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_and_http_components() {
        let file = unsafe { cf_url_create_with_fs_path(std::ptr::null(), super::super::string::from_str("/tmp/a/b.txt"), 0, 0) };
        assert_eq!(super::super::string::to_string(unsafe { cf_url_get_string(file) }).as_deref(), Some("file:///tmp/a/b.txt"));
        assert_eq!(super::super::string::to_string(unsafe { cf_url_copy_scheme(file) }).as_deref(), Some("file"));
        assert_eq!(super::super::string::to_string(unsafe { cf_url_copy_last(file) }).as_deref(), Some("b.txt"));
        assert_eq!(super::super::string::to_string(unsafe { cf_url_copy_extension(file) }).as_deref(), Some("txt"));
        let parent = unsafe { cf_url_delete_last(std::ptr::null(), file) };
        assert!(super::super::string::to_string(unsafe { cf_url_get_string(parent) }).unwrap().ends_with("/tmp/a/"));
        let http = unsafe {
            cf_url_create_with_string(std::ptr::null(), super::super::string::from_str("http://example.com:8080/a/b?x=1#y"), std::ptr::null())
        };
        assert_eq!(super::super::string::to_string(unsafe { cf_url_copy_host(http) }).as_deref(), Some("example.com"));
        assert_eq!(unsafe { cf_url_get_port(http) }, 8080);
        assert_eq!(super::super::string::to_string(unsafe { cf_url_copy_query(http) }).as_deref(), Some("x=1"));
        assert_eq!(super::super::string::to_string(unsafe { cf_url_copy_fragment(http) }).as_deref(), Some("y"));
        let mut buf = [0u8; 64];
        assert_eq!(unsafe { cf_url_get_fs_rep(file, 1, buf.as_mut_ptr(), 64) }, 1);
        assert_eq!(unsafe { std::ffi::CStr::from_ptr(buf.as_ptr() as *const i8) }.to_str().unwrap(), "/tmp/a/b.txt");
        super::super::release(file);
        super::super::release(parent);
        super::super::release(http);
    }

    #[test]
    fn url_parses_user_and_password_authority() {
        let s = super::super::string::from_str("https://abc123:secret@o33249.ingest.us.sentry.io:443/4504301");
        let u = unsafe { cf_url_create_with_string(std::ptr::null(), s, std::ptr::null()) };
        super::super::release(s);
        let user = unsafe { cf_url_copy_user(u) };
        let pass = unsafe { cf_url_copy_password(u) };
        let host = unsafe { cf_url_copy_host(u) };
        assert_eq!(super::super::string::to_string(user).as_deref(), Some("abc123"));
        assert_eq!(super::super::string::to_string(pass).as_deref(), Some("secret"));
        assert_eq!(super::super::string::to_string(host).as_deref(), Some("o33249.ingest.us.sentry.io"));
        assert_eq!(unsafe { cf_url_get_port(u) }, 443);
        super::super::release(user);
        super::super::release(pass);
        super::super::release(host);
        super::super::release(u);
    }
}
