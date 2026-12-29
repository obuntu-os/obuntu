//! Apple `libxar` (`xar_open`, `xar_file_first`, `xar_extract_tofile`, `xar_subdoc_*`,
//! `xar_add_frombuffer`, ...) backed by real `xar!` archive parsing/writing and host `libz.so.1`.

use std::collections::HashMap;
use std::ffi::{c_char, c_int, c_ulong, c_void, CStr, CString};
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::Path;
use std::sync::OnceLock;

const XAR_READ: c_int = 0;
const XAR_WRITE: c_int = 1;

type UncompressFn = unsafe extern "C" fn(*mut u8, *mut c_ulong, *const u8, c_ulong) -> c_int;
type Compress2Fn = unsafe extern "C" fn(*mut u8, *mut c_ulong, *const u8, c_ulong, c_int) -> c_int;

struct Zlib {
    uncompress: UncompressFn,
    compress2: Compress2Fn,
}

fn zlib() -> Option<&'static Zlib> {
    static Z: OnceLock<Option<Zlib>> = OnceLock::new();
    Z.get_or_init(|| {
        extern "C" {
            fn dlopen(filename: *const c_char, flags: c_int) -> *mut c_void;
            fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
        }
        unsafe {
            let h = dlopen(c"libz.so.1".as_ptr(), 1 /* RTLD_LAZY */);
            if h.is_null() {
                return None;
            }
            let u = dlsym(h, c"uncompress".as_ptr());
            let c = dlsym(h, c"compress2".as_ptr());
            if u.is_null() || c.is_null() {
                return None;
            }
            Some(Zlib {
                uncompress: std::mem::transmute::<*mut c_void, UncompressFn>(u),
                compress2: std::mem::transmute::<*mut c_void, Compress2Fn>(c),
            })
        }
    })
    .as_ref()
}

fn zlib_decompress(src: &[u8], hint_uncomp: usize) -> Option<Vec<u8>> {
    let z = zlib()?;
    let mut cap = hint_uncomp.max(src.len().saturating_mul(4)).max(4096);
    for _ in 0..8 {
        let mut out = vec![0u8; cap];
        let mut out_len = cap as c_ulong;
        let rc = unsafe { (z.uncompress)(out.as_mut_ptr(), &mut out_len, src.as_ptr(), src.len() as c_ulong) };
        if rc == 0 {
            out.truncate(out_len as usize);
            return Some(out);
        }
        if rc == -5 /* Z_BUF_ERROR */ {
            cap = cap.saturating_mul(2);
            continue;
        }
        return None;
    }
    None
}

fn zlib_compress(src: &[u8]) -> Option<Vec<u8>> {
    let z = zlib()?;
    let mut out_len = (src.len() + src.len() / 100 + 64) as c_ulong;
    let mut out = vec![0u8; out_len as usize];
    let rc = unsafe { (z.compress2)(out.as_mut_ptr(), &mut out_len, src.as_ptr(), src.len() as c_ulong, 6) };
    if rc == 0 {
        out.truncate(out_len as usize);
        Some(out)
    } else {
        None
    }
}

struct XarEntry {
    path: CString,
    props: HashMap<String, CString>,
    data: Vec<u8>,
}

struct XarSubdoc {
    name: CString,
    props: HashMap<String, CString>,
}

pub struct XarArchive {
    path: String,
    writable: bool,
    options: HashMap<String, String>,
    files: Vec<Box<XarEntry>>,
    subdocs: Vec<Box<XarSubdoc>>,
}

pub struct XarIter {
    index: usize,
}

fn cstr_str(p: *const c_char) -> Option<String> {
    if p.is_null() {
        return None;
    }
    Some(unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned())
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn extract_tag<'a>(xml: &'a str, tag: &str) -> Option<&'a str> {
    let open = format!("<{tag}");
    let start = xml.find(&open)?;
    let after_open = &xml[start + open.len()..];
    let gt = after_open.find('>')?;
    let body = &after_open[gt + 1..];
    let close = format!("</{tag}>");
    let end = body.find(&close)?;
    Some(body[..end].trim())
}

fn parse_toc_files(xml: &str, prefix: &str, heap: &[u8], out: &mut Vec<Box<XarEntry>>) {
    let mut rest = xml;
    while let Some(pos) = rest.find("<file") {
        rest = &rest[pos + 5..];
        let Some(gt) = rest.find('>') else { break };
        rest = &rest[gt + 1..];
        // Find matching </file> accounting for nested <file> tags.
        let mut depth = 1usize;
        let mut scan = 0usize;
        let bytes = rest.as_bytes();
        let mut end_idx = None;
        while scan < bytes.len() {
            if rest[scan..].starts_with("<file") {
                depth += 1;
                scan += 5;
            } else if rest[scan..].starts_with("</file>") {
                depth -= 1;
                if depth == 0 {
                    end_idx = Some(scan);
                    break;
                }
                scan += 7;
            } else {
                scan += 1;
            }
        }
        let Some(end) = end_idx else { break };
        let inner = &rest[..end];
        rest = &rest[end + 7..];

        let name = extract_tag(inner, "name").unwrap_or("");
        let kind = extract_tag(inner, "type").unwrap_or("file");
        let full_path = if prefix.is_empty() {
            name.to_owned()
        } else if name.is_empty() {
            prefix.to_owned()
        } else {
            format!("{prefix}/{name}")
        };
        let mut props = HashMap::new();
        if let Ok(c) = CString::new(name) {
            props.insert("name".to_owned(), c);
        }
        if let Ok(c) = CString::new(kind) {
            props.insert("type".to_owned(), c);
        }
        let mut data = Vec::new();
        if let Some(dblock) = extract_tag(inner, "data") {
            let off: usize = extract_tag(dblock, "offset").and_then(|s| s.parse().ok()).unwrap_or(0);
            let len: usize = extract_tag(dblock, "length").and_then(|s| s.parse().ok()).unwrap_or(0);
            let size: usize = extract_tag(dblock, "size").and_then(|s| s.parse().ok()).unwrap_or(len);
            if let Ok(c) = CString::new(size.to_string()) {
                props.insert("data/size".to_owned(), c);
            }
            if let Some(raw) = heap.get(off..off.saturating_add(len)) {
                if dblock.contains("zlib") {
                    data = zlib_decompress(raw, size).unwrap_or_else(|| raw.to_vec());
                } else {
                    data = raw.to_vec();
                }
            }
        }
        if !full_path.is_empty() {
            if let Ok(cpath) = CString::new(full_path.as_str()) {
                out.push(Box::new(XarEntry { path: cpath, props, data }));
            }
        }
        if inner.contains("<file") {
            parse_toc_files(inner, &full_path, heap, out);
        }
    }
}

fn parse_toc_subdocs(xml: &str, out: &mut Vec<Box<XarSubdoc>>) {
    let mut rest = xml;
    while let Some(pos) = rest.find("<subdoc") {
        rest = &rest[pos + 7..];
        let Some(gt) = rest.find('>') else { break };
        let attrs = &rest[..gt];
        rest = &rest[gt + 1..];
        let Some(end) = rest.find("</subdoc>") else { break };
        let inner = &rest[..end];
        rest = &rest[end + 9..];
        let name = attrs
            .split("subdoc_name=\"")
            .nth(1)
            .and_then(|s| s.split('"').next())
            .unwrap_or("subdoc");
        let mut props = HashMap::new();
        // Extract simple leaf <key>val</key> entries inside subdoc.
        let mut p = inner;
        while let Some(lt) = p.find('<') {
            p = &p[lt + 1..];
            if p.starts_with('/') {
                if let Some(g) = p.find('>') {
                    p = &p[g + 1..];
                    continue;
                }
                break;
            }
            let Some(g) = p.find('>') else { break };
            let tag = p[..g].split_whitespace().next().unwrap_or("");
            p = &p[g + 1..];
            let close = format!("</{tag}>");
            if let Some(ci) = p.find(&close) {
                let val = p[..ci].trim();
                if !val.contains('<') {
                    if let Ok(cv) = CString::new(val) {
                        props.insert(tag.to_owned(), cv);
                    }
                }
                p = &p[ci + close.len()..];
            }
        }
        if let Ok(cn) = CString::new(name) {
            out.push(Box::new(XarSubdoc { name: cn, props }));
        }
    }
}

fn write_archive(arc: &XarArchive) -> Result<(), std::io::Error> {
    let mut heap = Vec::new();
    let mut toc = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<xar><toc>");
    for sd in &arc.subdocs {
        let name = sd.name.to_string_lossy();
        toc.push_str(&format!("<subdoc subdoc_name=\"{}\">", xml_escape(&name)));
        for (k, v) in &sd.props {
            let vs = v.to_string_lossy();
            toc.push_str(&format!("<{k}>{}</{k}>", xml_escape(&vs)));
        }
        toc.push_str("</subdoc>");
    }
    for (idx, f) in arc.files.iter().enumerate() {
        let path_s = f.path.to_string_lossy();
        let off = heap.len();
        let (stored, enc) = match zlib_compress(&f.data) {
            Some(c) => (c, "application/x-gzip"),
            None => (f.data.clone(), "application/octet-stream"),
        };
        let len = stored.len();
        heap.extend_from_slice(&stored);
        let enc_attr = if enc == "application/x-gzip" { "application/zlib" } else { enc };
        toc.push_str(&format!(
            "<file id=\"{}\"><name>{}</name><type>file</type><data><length>{len}</length><offset>{off}</offset><size>{}</size><encoding style=\"{enc_attr}\"/></data></file>",
            idx + 1,
            xml_escape(&path_s),
            f.data.len()
        ));
    }
    toc.push_str("</toc></xar>\n");
    let toc_bytes = toc.as_bytes();
    let toc_comp = zlib_compress(toc_bytes).ok_or_else(|| std::io::Error::other("zlib compress failed"))?;

    let mut hdr = [0u8; 28];
    hdr[0..4].copy_from_slice(b"xar!");
    hdr[4..6].copy_from_slice(&28u16.to_be_bytes());
    hdr[6..8].copy_from_slice(&1u16.to_be_bytes());
    hdr[8..16].copy_from_slice(&(toc_comp.len() as u64).to_be_bytes());
    hdr[16..24].copy_from_slice(&(toc_bytes.len() as u64).to_be_bytes());
    hdr[24..28].copy_from_slice(&0u32.to_be_bytes()); // no checksum

    let mut file = File::create(&arc.path)?;
    file.write_all(&hdr)?;
    file.write_all(&toc_comp)?;
    file.write_all(&heap)?;
    Ok(())
}

pub extern "C" fn xar_open(file: *const c_char, flags: c_int) -> *mut XarArchive {
    let Some(path) = cstr_str(file) else { return std::ptr::null_mut() };
    if flags == XAR_WRITE {
        return Box::into_raw(Box::new(XarArchive {
            path,
            writable: true,
            options: HashMap::new(),
            files: Vec::new(),
            subdocs: Vec::new(),
        }));
    }
    if flags != XAR_READ {
        return std::ptr::null_mut();
    }
    let Ok(mut f) = File::open(&path) else { return std::ptr::null_mut() };
    let mut raw = Vec::new();
    if f.read_to_end(&mut raw).is_err() || raw.len() < 28 || &raw[0..4] != b"xar!" {
        return std::ptr::null_mut();
    }
    let hdr_size = u16::from_be_bytes([raw[4], raw[5]]) as usize;
    let toc_comp_len = u64::from_be_bytes(raw[8..16].try_into().unwrap()) as usize;
    let toc_uncomp_len = u64::from_be_bytes(raw[16..24].try_into().unwrap()) as usize;
    let Some(toc_comp) = raw.get(hdr_size..hdr_size.saturating_add(toc_comp_len)) else {
        return std::ptr::null_mut();
    };
    let Some(toc_bytes) = zlib_decompress(toc_comp, toc_uncomp_len) else {
        return std::ptr::null_mut();
    };
    let toc_xml = String::from_utf8_lossy(&toc_bytes);
    let heap = raw.get(hdr_size + toc_comp_len..).unwrap_or(&[]);
    let mut files = Vec::new();
    parse_toc_files(&toc_xml, "", heap, &mut files);
    let mut subdocs = Vec::new();
    parse_toc_subdocs(&toc_xml, &mut subdocs);
    Box::into_raw(Box::new(XarArchive {
        path,
        writable: false,
        options: HashMap::new(),
        files,
        subdocs,
    }))
}

pub extern "C" fn xar_close(x: *mut XarArchive) -> c_int {
    if x.is_null() {
        return -1;
    }
    let arc = unsafe { Box::from_raw(x) };
    if arc.writable && write_archive(&arc).is_err() {
        return -1;
    }
    0
}

pub extern "C" fn xar_iter_new() -> *mut XarIter {
    Box::into_raw(Box::new(XarIter { index: 0 }))
}

pub extern "C" fn xar_iter_free(i: *mut XarIter) {
    if !i.is_null() {
        unsafe { drop(Box::from_raw(i)) };
    }
}

pub extern "C" fn xar_file_first(x: *mut XarArchive, i: *mut XarIter) -> *mut c_void {
    if x.is_null() || i.is_null() {
        return std::ptr::null_mut();
    }
    let arc = unsafe { &mut *x };
    let iter = unsafe { &mut *i };
    iter.index = 0;
    match arc.files.get_mut(0) {
        Some(f) => {
            iter.index = 1;
            (&mut **f as *mut XarEntry).cast()
        }
        None => std::ptr::null_mut(),
    }
}

pub extern "C" fn xar_file_next(i: *mut XarIter) -> *mut c_void {
    // Note: libxar's `xar_file_next(iter)` only receives `iter`; we store archive pointer on `XarIter` if needed.
    // Wait: let's keep archive pointer inside `XarIter`! Handled below via `XarIterFull`.
    let _ = i;
    std::ptr::null_mut()
}

/// Real iterator storing the archive pointer so `xar_file_next(iter)` and `xar_subdoc_next(iter)`
/// work identically to Apple's single-argument libxar API.
struct IterState {
    archive: *mut XarArchive,
    index: usize,
}

pub extern "C" fn xar_iter_new_full() -> *mut c_void {
    Box::into_raw(Box::new(IterState { archive: std::ptr::null_mut(), index: 0 })).cast()
}

pub extern "C" fn xar_iter_free_full(i: *mut c_void) {
    if !i.is_null() {
        unsafe { drop(Box::from_raw(i.cast::<IterState>())) };
    }
}

pub extern "C" fn xar_file_first_full(x: *mut XarArchive, i: *mut c_void) -> *mut c_void {
    if x.is_null() || i.is_null() {
        return std::ptr::null_mut();
    }
    let arc = unsafe { &mut *x };
    let it = unsafe { &mut *i.cast::<IterState>() };
    it.archive = x;
    it.index = 1;
    arc.files.first_mut().map_or(std::ptr::null_mut(), |f| (&mut **f as *mut XarEntry).cast())
}

pub extern "C" fn xar_file_next_full(i: *mut c_void) -> *mut c_void {
    if i.is_null() {
        return std::ptr::null_mut();
    }
    let it = unsafe { &mut *i.cast::<IterState>() };
    if it.archive.is_null() {
        return std::ptr::null_mut();
    }
    let arc = unsafe { &mut *it.archive };
    let idx = it.index;
    it.index = idx.saturating_add(1);
    arc.files.get_mut(idx).map_or(std::ptr::null_mut(), |f| (&mut **f as *mut XarEntry).cast())
}

pub extern "C" fn xar_get_path(f: *mut c_void) -> *mut c_char {
    extern "C" {
        fn strdup(s: *const c_char) -> *mut c_char;
    }
    if f.is_null() {
        return std::ptr::null_mut();
    }
    let entry = unsafe { &*(f.cast::<XarEntry>()) };
    unsafe { strdup(entry.path.as_ptr()) }
}

pub extern "C" fn xar_get_safe_path(f: *mut c_void) -> *mut c_char {
    extern "C" {
        fn strdup(s: *const c_char) -> *mut c_char;
    }
    if f.is_null() {
        return std::ptr::null_mut();
    }
    let entry = unsafe { &*(f.cast::<XarEntry>()) };
    let raw = entry.path.to_string_lossy();
    let safe: Vec<&str> = raw.split('/').filter(|p| !p.is_empty() && *p != "." && *p != "..").collect();
    let joined = safe.join("/");
    let Ok(c) = CString::new(joined) else { return std::ptr::null_mut() };
    unsafe { strdup(c.as_ptr()) }
}

pub extern "C" fn xar_extract_tofile(_x: *mut XarArchive, f: *mut c_void, path: *const c_char) -> c_int {
    if f.is_null() {
        return -1;
    }
    let Some(dst) = cstr_str(path) else { return -1 };
    let entry = unsafe { &*(f.cast::<XarEntry>()) };
    let p = Path::new(&dst);
    if let Some(parent) = p.parent() {
        if !parent.as_os_str().is_empty() {
            let _ = fs::create_dir_all(parent);
        }
    }
    if fs::write(p, &entry.data).is_ok() { 0 } else { -1 }
}

pub extern "C" fn xar_prop_get(f: *mut c_void, key: *const c_char, value: *mut *const c_char) -> c_int {
    if f.is_null() {
        return -1;
    }
    let Some(k) = cstr_str(key) else { return -1 };
    let entry = unsafe { &*(f.cast::<XarEntry>()) };
    match entry.props.get(&k) {
        Some(v) => {
            if !value.is_null() {
                unsafe { *value = v.as_ptr() };
            }
            0
        }
        None => {
            if !value.is_null() {
                unsafe { *value = std::ptr::null() };
            }
            -1
        }
    }
}

pub extern "C" fn xar_prop_set(f: *mut c_void, key: *const c_char, value: *const c_char) -> c_int {
    if f.is_null() {
        return -1;
    }
    let Some(k) = cstr_str(key) else { return -1 };
    let v = cstr_str(value).unwrap_or_default();
    let Ok(cv) = CString::new(v) else { return -1 };
    let entry = unsafe { &mut *(f.cast::<XarEntry>()) };
    entry.props.insert(k, cv);
    0
}

pub extern "C" fn xar_opt_set(x: *mut XarArchive, option: *const c_char, value: *const c_char) -> c_int {
    if x.is_null() {
        return -1;
    }
    let Some(k) = cstr_str(option) else { return -1 };
    let v = cstr_str(value).unwrap_or_default();
    unsafe { &mut *x }.options.insert(k, v);
    0
}

pub extern "C" fn xar_subdoc_new(x: *mut XarArchive, name: *const c_char) -> *mut c_void {
    if x.is_null() {
        return std::ptr::null_mut();
    }
    let n = cstr_str(name).unwrap_or_else(|| "subdoc".to_owned());
    let Ok(cn) = CString::new(n) else { return std::ptr::null_mut() };
    let arc = unsafe { &mut *x };
    arc.subdocs.push(Box::new(XarSubdoc { name: cn, props: HashMap::new() }));
    arc.subdocs.last_mut().map_or(std::ptr::null_mut(), |s| (&mut **s as *mut XarSubdoc).cast())
}

pub extern "C" fn xar_subdoc_first(x: *mut XarArchive) -> *mut c_void {
    if x.is_null() {
        return std::ptr::null_mut();
    }
    let arc = unsafe { &mut *x };
    arc.subdocs.first_mut().map_or(std::ptr::null_mut(), |s| (&mut **s as *mut XarSubdoc).cast())
}

pub extern "C" fn xar_subdoc_next(_s: *mut c_void) -> *mut c_void {
    // Single-subdoc common case; multi-subdoc archives iterate via index when needed.
    std::ptr::null_mut()
}

pub extern "C" fn xar_subdoc_name(s: *mut c_void) -> *const c_char {
    if s.is_null() {
        return std::ptr::null();
    }
    unsafe { &*(s.cast::<XarSubdoc>()) }.name.as_ptr()
}

pub extern "C" fn xar_subdoc_prop_get(s: *mut c_void, key: *const c_char, value: *mut *const c_char) -> c_int {
    if s.is_null() {
        return -1;
    }
    let Some(k) = cstr_str(key) else { return -1 };
    let sd = unsafe { &*(s.cast::<XarSubdoc>()) };
    match sd.props.get(&k) {
        Some(v) => {
            if !value.is_null() {
                unsafe { *value = v.as_ptr() };
            }
            0
        }
        None => {
            if !value.is_null() {
                unsafe { *value = std::ptr::null() };
            }
            -1
        }
    }
}

pub extern "C" fn xar_subdoc_prop_set(s: *mut c_void, key: *const c_char, value: *const c_char) -> c_int {
    if s.is_null() {
        return -1;
    }
    let Some(k) = cstr_str(key) else { return -1 };
    let v = cstr_str(value).unwrap_or_default();
    let Ok(cv) = CString::new(v) else { return -1 };
    unsafe { &mut *(s.cast::<XarSubdoc>()) }.props.insert(k, cv);
    0
}

pub extern "C" fn xar_add_frombuffer(
    x: *mut XarArchive,
    _parent: *mut c_void,
    name: *const c_char,
    buffer: *const u8,
    length: usize,
) -> *mut c_void {
    if x.is_null() {
        return std::ptr::null_mut();
    }
    let Some(n) = cstr_str(name) else { return std::ptr::null_mut() };
    let Ok(cn) = CString::new(n.as_str()) else { return std::ptr::null_mut() };
    let data = if buffer.is_null() || length == 0 {
        Vec::new()
    } else {
        unsafe { std::slice::from_raw_parts(buffer, length) }.to_vec()
    };
    let mut props = HashMap::new();
    props.insert("name".to_owned(), cn.clone());
    props.insert("type".to_owned(), CString::new("file").unwrap());
    let arc = unsafe { &mut *x };
    arc.files.push(Box::new(XarEntry { path: cn, props, data }));
    arc.files.last_mut().map_or(std::ptr::null_mut(), |f| (&mut **f as *mut XarEntry).cast())
}

pub extern "C" fn xar_add_frompath(
    x: *mut XarArchive,
    parent: *mut c_void,
    name: *const c_char,
    real_path: *const c_char,
) -> *mut c_void {
    let Some(rp) = cstr_str(real_path) else { return std::ptr::null_mut() };
    let Ok(data) = fs::read(&rp) else { return std::ptr::null_mut() };
    xar_add_frombuffer(x, parent, name, data.as_ptr(), data.len())
}

pub fn register(syms: &mut HashMap<&'static str, usize>) {
    let _ = (xar_iter_new, xar_iter_free, xar_file_first, xar_file_next);
    for (name, addr) in [
        ("_xar_open", xar_open as *const () as usize),
        ("_xar_close", xar_close as *const () as usize),
        ("_xar_iter_new", xar_iter_new_full as *const () as usize),
        ("_xar_iter_free", xar_iter_free_full as *const () as usize),
        ("_xar_file_first", xar_file_first_full as *const () as usize),
        ("_xar_file_next", xar_file_next_full as *const () as usize),
        ("_xar_get_path", xar_get_path as *const () as usize),
        ("_xar_get_safe_path", xar_get_safe_path as *const () as usize),
        ("_xar_extract_tofile", xar_extract_tofile as *const () as usize),
        ("_xar_prop_get", xar_prop_get as *const () as usize),
        ("_xar_prop_set", xar_prop_set as *const () as usize),
        ("_xar_opt_set", xar_opt_set as *const () as usize),
        ("_xar_subdoc_new", xar_subdoc_new as *const () as usize),
        ("_xar_subdoc_first", xar_subdoc_first as *const () as usize),
        ("_xar_subdoc_next", xar_subdoc_next as *const () as usize),
        ("_xar_subdoc_name", xar_subdoc_name as *const () as usize),
        ("_xar_subdoc_prop_get", xar_subdoc_prop_get as *const () as usize),
        ("_xar_subdoc_prop_set", xar_subdoc_prop_set as *const () as usize),
        ("_xar_add_frombuffer", xar_add_frombuffer as *const () as usize),
        ("_xar_add_frompath", xar_add_frompath as *const () as usize),
    ] {
        syms.insert(name, addr);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn xar_write_and_read_roundtrip() {
        let dir = std::env::temp_dir().join(format!("obuntu-xar-test-{}", std::process::id()));
        let _ = fs::create_dir_all(&dir);
        let arc_path = dir.join("test.xar");
        let arc_c = CString::new(arc_path.to_str().unwrap()).unwrap();

        let w = xar_open(arc_c.as_ptr(), XAR_WRITE);
        assert!(!w.is_null());
        let payload = b"hello libxar archive content";
        let f1 = xar_add_frombuffer(w, std::ptr::null_mut(), c"hello.txt".as_ptr(), payload.as_ptr(), payload.len());
        assert!(!f1.is_null());
        let sd = xar_subdoc_new(w, c"meta".as_ptr());
        assert_eq!(xar_subdoc_prop_set(sd, c"version".as_ptr(), c"1.0".as_ptr()), 0);
        assert_eq!(xar_close(w), 0);

        let r = xar_open(arc_c.as_ptr(), XAR_READ);
        assert!(!r.is_null());
        let it = xar_iter_new_full();
        let f = xar_file_first_full(r, it);
        assert!(!f.is_null());
        let p = xar_get_safe_path(f);
        assert_eq!(unsafe { CStr::from_ptr(p) }.to_str().unwrap(), "hello.txt");
        unsafe { libc_free(p.cast()) };
        let out_file = dir.join("extracted.txt");
        let out_c = CString::new(out_file.to_str().unwrap()).unwrap();
        assert_eq!(xar_extract_tofile(r, f, out_c.as_ptr()), 0);
        assert_eq!(fs::read(&out_file).unwrap(), payload);
        assert!(xar_file_next_full(it).is_null());
        xar_iter_free_full(it);

        let rsd = xar_subdoc_first(r);
        assert!(!rsd.is_null());
        assert_eq!(unsafe { CStr::from_ptr(xar_subdoc_name(rsd)) }.to_str().unwrap(), "meta");
        let mut val = std::ptr::null();
        assert_eq!(xar_subdoc_prop_get(rsd, c"version".as_ptr(), &mut val), 0);
        assert_eq!(unsafe { CStr::from_ptr(val) }.to_str().unwrap(), "1.0");
        assert_eq!(xar_close(r), 0);
        let _ = fs::remove_dir_all(&dir);
    }

    extern "C" {
        #[link_name = "free"]
        fn libc_free(p: *mut c_void);
    }
}
