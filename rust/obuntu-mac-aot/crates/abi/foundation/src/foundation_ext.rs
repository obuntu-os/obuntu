//! Foundation methods apps use that the core classes lacked: Base64 and URL-file writes on
//! `NSData`, percent-encoding on `NSString`, `-[NSMutableArray initWithArray:]`,
//! `-[NSURL checkResourceIsReachableAndReturnError:]`, `NSProcessInfo` activities,
//! `-[NSBundle executableArchitectures]`, language direction and calendar identifiers on
//! `NSLocale`, `-[NSCalendar firstWeekday]`, and `NSObject` method signatures.

use crate::collections::{nsarray_from_vec, nsarray_to_vec, ArrayPayload};
use crate::payload::{define_class, get_class, override_class_method as add_class_method, override_method as add_method, payload_ref};
use crate::props::{load, store, Kind};
use crate::strings::{nsstring_from_str, nsstring_to_string};
use crate::url_date::nsurl_to_path;
use crate::values::{nsdata_from_bytes, nsdata_to_vec, nsnumber_int, DataPayload};
use obuntu_abi_objc::dispatch::{objc_autorelease, objc_msgSend, objc_release, objc_retain};
use obuntu_abi_objc::runtime::ObjcClass;
use obuntu_abi_objc::selector::intern_sel;
use std::ffi::{c_char, c_void, CStr};
use std::io::Write;
use std::sync::Mutex;

fn send(obj: *mut c_void, sel: &str, a: usize, b: usize) -> *mut c_void {
    objc_msgSend(obj, intern_sel(sel), a, b, 0, 0) as *mut c_void
}

// --- Files ---

/// Writes `bytes` to `path`; `atomic` writes a sibling temporary file and renames it over
/// the destination, as `NSDataWritingAtomic` does.
pub fn write_file(path: &str, bytes: &[u8], atomic: bool) -> std::io::Result<()> {
    if !atomic {
        return std::fs::write(path, bytes);
    }
    let p = std::path::Path::new(path);
    let dir = p.parent().filter(|d| !d.as_os_str().is_empty()).unwrap_or(std::path::Path::new("."));
    let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let tmp = dir.join(format!(".{name}.{}.tmp", std::process::id()));
    let res = (|| {
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
        std::fs::rename(&tmp, p)
    })();
    if res.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    res
}

/// Creates `NSError(domain, code)` with a description, autoreleased.
pub(crate) fn make_error(domain: &str, code: isize, desc: &str) -> *mut c_void {
    let cls = get_class("NSError") as *mut c_void;
    if cls.is_null() {
        return std::ptr::null_mut();
    }
    let dom = nsstring_from_str(domain);
    let key = nsstring_from_str("NSLocalizedDescription");
    let val = nsstring_from_str(desc);
    let info = send(get_class("NSDictionary") as *mut c_void, "dictionaryWithObject:forKey:", val as usize, key as usize);
    let err = objc_msgSend(cls, intern_sel("errorWithDomain:code:userInfo:"), dom as usize, code as usize, info as usize, 0)
        as *mut c_void;
    for o in [dom, key, val] {
        objc_release(o);
    }
    err
}

fn set_error_out(out: *mut *mut c_void, err: *mut c_void) {
    if !out.is_null() {
        unsafe { *out = err };
    }
}

extern "C" fn data_write_to_url(obj: *mut c_void, _: *const c_char, url: *mut c_void, atomic: bool) -> bool {
    let (Some(bytes), Some(path)) = (nsdata_to_vec(obj), nsurl_to_path(url)) else { return false };
    write_file(&path, &bytes, atomic).is_ok()
}

extern "C" fn data_write_to_file(obj: *mut c_void, _: *const c_char, path: *mut c_void, atomic: bool) -> bool {
    let (Some(bytes), Some(path)) = (nsdata_to_vec(obj), nsstring_to_string(path)) else { return false };
    write_file(&path, &bytes, atomic).is_ok()
}

const NS_DATA_WRITING_ATOMIC: usize = 1;
const NS_DATA_WRITING_WITHOUT_OVERWRITING: usize = 2;

fn write_with_options(bytes: &[u8], path: &str, opts: usize, err_out: *mut *mut c_void) -> bool {
    if opts & NS_DATA_WRITING_WITHOUT_OVERWRITING != 0 && std::path::Path::new(path).exists() {
        set_error_out(err_out, make_error("NSCocoaErrorDomain", 516, "The file already exists."));
        return false;
    }
    match write_file(path, bytes, opts & NS_DATA_WRITING_ATOMIC != 0) {
        Ok(()) => true,
        Err(e) => {
            let code = match e.kind() {
                std::io::ErrorKind::NotFound => 4,
                std::io::ErrorKind::PermissionDenied => 513,
                _ => 512,
            };
            set_error_out(err_out, make_error("NSCocoaErrorDomain", code, &e.to_string()));
            false
        }
    }
}

extern "C" fn data_write_to_url_opts(
    obj: *mut c_void,
    _: *const c_char,
    url: *mut c_void,
    opts: usize,
    err: *mut *mut c_void,
) -> bool {
    let (Some(bytes), Some(path)) = (nsdata_to_vec(obj), nsurl_to_path(url)) else { return false };
    write_with_options(&bytes, &path, opts, err)
}

extern "C" fn data_write_to_file_opts(
    obj: *mut c_void,
    _: *const c_char,
    path: *mut c_void,
    opts: usize,
    err: *mut *mut c_void,
) -> bool {
    let (Some(bytes), Some(path)) = (nsdata_to_vec(obj), nsstring_to_string(path)) else { return false };
    write_with_options(&bytes, &path, opts, err)
}

// --- Base64 ---

const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// `NSDataBase64EncodingOptions`: line length 64 (1) or 76 (2); line endings CR (16) and/or
/// LF (32), CRLF when a length is set without an ending.
pub fn base64_encode(bytes: &[u8], opts: usize) -> String {
    let mut raw = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b = [chunk[0], *chunk.get(1).unwrap_or(&0), *chunk.get(2).unwrap_or(&0)];
        let n = (b[0] as u32) << 16 | (b[1] as u32) << 8 | b[2] as u32;
        raw.push(B64[(n >> 18) as usize & 63] as char);
        raw.push(B64[(n >> 12) as usize & 63] as char);
        raw.push(if chunk.len() > 1 { B64[(n >> 6) as usize & 63] as char } else { '=' });
        raw.push(if chunk.len() > 2 { B64[n as usize & 63] as char } else { '=' });
    }
    let line = if opts & 1 != 0 {
        64
    } else if opts & 2 != 0 {
        76
    } else {
        return raw;
    };
    let eol = match (opts & 16 != 0, opts & 32 != 0) {
        (true, false) => "\r",
        (false, true) => "\n",
        _ => "\r\n",
    };
    let parts: Vec<&str> = raw.as_bytes().chunks(line).map(|c| std::str::from_utf8(c).unwrap_or("")).collect();
    parts.join(eol)
}

/// Decodes Base64; `ignore_unknown` (`NSDataBase64DecodingIgnoreUnknownCharacters`) skips
/// characters outside the alphabet, otherwise they make the input invalid.
pub fn base64_decode(s: &[u8], ignore_unknown: bool) -> Option<Vec<u8>> {
    let mut vals = Vec::with_capacity(s.len());
    let mut pad = 0;
    for &c in s {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            b'=' => {
                pad += 1;
                continue;
            }
            _ if ignore_unknown => continue,
            _ => return None,
        };
        if pad > 0 {
            return None;
        }
        vals.push(v);
    }
    if (vals.len() + pad) % 4 != 0 || vals.len() % 4 == 1 {
        return None;
    }
    let mut out = Vec::with_capacity(vals.len() * 3 / 4);
    for chunk in vals.chunks(4) {
        let mut n = 0u32;
        for (i, v) in chunk.iter().enumerate() {
            n |= (*v as u32) << (18 - 6 * i);
        }
        out.push((n >> 16) as u8);
        if chunk.len() > 2 {
            out.push((n >> 8) as u8);
        }
        if chunk.len() > 3 {
            out.push(n as u8);
        }
    }
    Some(out)
}

extern "C" fn data_b64_string(obj: *mut c_void, _: *const c_char, opts: usize) -> *mut c_void {
    let bytes = nsdata_to_vec(obj).unwrap_or_default();
    objc_autorelease(nsstring_from_str(&base64_encode(&bytes, opts)))
}

extern "C" fn data_b64_data(obj: *mut c_void, _: *const c_char, opts: usize) -> *mut c_void {
    let bytes = nsdata_to_vec(obj).unwrap_or_default();
    objc_autorelease(nsdata_from_bytes(base64_encode(&bytes, opts).as_bytes()))
}

extern "C" fn data_init_b64_string(obj: *mut c_void, _: *const c_char, s: *mut c_void, opts: usize) -> *mut c_void {
    let text = nsstring_to_string(s).unwrap_or_default();
    init_data_from_b64(obj, text.as_bytes(), opts)
}

extern "C" fn data_init_b64_data(obj: *mut c_void, _: *const c_char, d: *mut c_void, opts: usize) -> *mut c_void {
    let raw = nsdata_to_vec(d).unwrap_or_default();
    init_data_from_b64(obj, &raw, opts)
}

fn init_data_from_b64(obj: *mut c_void, text: &[u8], opts: usize) -> *mut c_void {
    let Some(bytes) = base64_decode(text, opts & 1 != 0) else {
        objc_release(obj);
        return std::ptr::null_mut();
    };
    let p = bytes.as_ptr() as usize;
    objc_msgSend(obj, intern_sel("initWithBytes:length:"), p, bytes.len(), 0, 0) as *mut c_void
}

// --- Strings ---

/// Percent-encodes every UTF-8 byte of characters the set does not contain.
fn percent_encode(s: &str, set: *mut c_void) -> String {
    let member = intern_sel("characterIsMember:");
    let long_member = intern_sel("longCharacterIsMember:");
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        let c = ch as u32;
        let keep = if c <= 0xFFFF {
            objc_msgSend(set, member, c as usize, 0, 0, 0) as usize & 0xff != 0
        } else {
            objc_msgSend(set, long_member, c as usize, 0, 0, 0) as usize & 0xff != 0
        };
        if keep {
            out.push(ch);
        } else {
            let mut buf = [0u8; 4];
            for b in ch.encode_utf8(&mut buf).bytes() {
                out.push_str(&format!("%{b:02X}"));
            }
        }
    }
    out
}

extern "C" fn str_add_percent(obj: *mut c_void, _: *const c_char, set: *mut c_void) -> *mut c_void {
    let Some(s) = nsstring_to_string(obj) else { return std::ptr::null_mut() };
    if set.is_null() {
        return std::ptr::null_mut();
    }
    objc_autorelease(nsstring_from_str(&percent_encode(&s, set)))
}

/// Decodes `%XX` escapes; returns `None` if an escape is malformed or the bytes are not
/// UTF-8, as `-stringByRemovingPercentEncoding` returns nil then.
pub fn percent_decode(s: &str) -> Option<String> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            let hex = std::str::from_utf8(b.get(i + 1..i + 3)?).ok()?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

extern "C" fn str_remove_percent(obj: *mut c_void, _: *const c_char) -> *mut c_void {
    let Some(s) = nsstring_to_string(obj) else { return std::ptr::null_mut() };
    match percent_decode(&s) {
        Some(d) => objc_autorelease(nsstring_from_str(&d)),
        None => std::ptr::null_mut(),
    }
}

// --- Arrays ---

extern "C" fn arr_init_with_array(obj: *mut c_void, _: *const c_char, other: *mut c_void) -> *mut c_void {
    let obj = send(obj, "init", 0, 0);
    let items = nsarray_to_vec(other).unwrap_or_default();
    if let Some(a) = unsafe { payload_ref::<ArrayPayload>(obj) } {
        let mut g = a.0.lock().unwrap();
        g.extend(items.into_iter().map(|p| objc_retain(p) as usize));
    }
    obj
}

extern "C" fn arr_init_with_array_copy(obj: *mut c_void, _: *const c_char, other: *mut c_void, copy: bool) -> *mut c_void {
    let obj = send(obj, "init", 0, 0);
    let items = nsarray_to_vec(other).unwrap_or_default();
    if let Some(a) = unsafe { payload_ref::<ArrayPayload>(obj) } {
        let copied: Vec<usize> = items
            .into_iter()
            .map(|p| if copy { send(p, "copy", 0, 0) as usize } else { objc_retain(p) as usize })
            .collect();
        a.0.lock().unwrap().extend(copied);
    }
    obj
}

// --- URLs ---

extern "C" fn url_check_reachable(obj: *mut c_void, _: *const c_char, err: *mut *mut c_void) -> bool {
    match nsurl_to_path(obj) {
        Some(p) if std::path::Path::new(&p).exists() => true,
        Some(p) => {
            set_error_out(err, make_error("NSCocoaErrorDomain", 260, &format!("The file “{p}” couldn’t be opened because there is no such file.")));
            false
        }
        None => {
            set_error_out(err, make_error("NSCocoaErrorDomain", 262, "The operation couldn’t be completed. Only file URLs can be checked for reachability."));
            false
        }
    }
}

/// `NSURL` path accessors computed from the URL's path, as `NSString`'s path methods.
fn url_path_string(url: *mut c_void) -> String {
    nsstring_to_string(send(url, "path", 0, 0)).unwrap_or_default()
}

extern "C" fn url_path_extension(obj: *mut c_void, _: *const c_char) -> *mut c_void {
    let p = url_path_string(obj);
    let ext = std::path::Path::new(&p).extension().map(|e| e.to_string_lossy().into_owned()).unwrap_or_default();
    objc_autorelease(nsstring_from_str(&ext))
}

extern "C" fn url_path_components(obj: *mut c_void, _: *const c_char) -> *mut c_void {
    let p = url_path_string(obj);
    if p.is_empty() {
        return std::ptr::null_mut();
    }
    let mut comps: Vec<*mut c_void> = Vec::new();
    if p.starts_with('/') {
        comps.push(nsstring_from_str("/"));
    }
    comps.extend(p.split('/').filter(|c| !c.is_empty()).map(nsstring_from_str));
    let arr = nsarray_from_vec(comps.clone());
    for c in comps {
        objc_release(c);
    }
    objc_autorelease(arr)
}

extern "C" fn url_deleting_path_extension(obj: *mut c_void, _: *const c_char) -> *mut c_void {
    let abs = nsstring_to_string(send(obj, "absoluteString", 0, 0)).unwrap_or_default();
    let p = url_path_string(obj);
    let Some(ext) = std::path::Path::new(&p).extension().map(|e| e.to_string_lossy().into_owned()) else {
        return obj;
    };
    let new_abs = match abs.rfind(&format!(".{ext}")) {
        Some(i) => format!("{}{}", &abs[..i], &abs[i + ext.len() + 1..]),
        None => abs,
    };
    let s = nsstring_from_str(&new_abs);
    let url = send(get_class("NSURL") as *mut c_void, "URLWithString:", s as usize, 0);
    objc_release(s);
    url
}

extern "C" fn url_appending_path_extension(obj: *mut c_void, _: *const c_char, ext: *mut c_void) -> *mut c_void {
    let ext = nsstring_to_string(ext).unwrap_or_default();
    if ext.is_empty() {
        return obj;
    }
    if let Some(path) = nsurl_to_path(obj) {
        let p = format!("{}.{ext}", path.trim_end_matches('/'));
        return objc_autorelease(crate::url_date::nsurl_file_path(&p));
    }
    let abs = nsstring_to_string(send(obj, "absoluteString", 0, 0)).unwrap_or_default();
    let (head, tail) = match abs.find(['?', '#']) {
        Some(i) => abs.split_at(i),
        None => (abs.as_str(), ""),
    };
    let s = nsstring_from_str(&format!("{}.{ext}{tail}", head.trim_end_matches('/')));
    let url = send(get_class("NSURL") as *mut c_void, "URLWithString:", s as usize, 0);
    objc_release(s);
    url
}

// --- NSMutableData ---

/// `-replaceBytesInRange:withBytes:length:`: replaces `range` with `len` bytes, growing
/// or shrinking the data.
extern "C" fn mdata_replace_bytes(obj: *mut c_void, _: *const c_char, loc: usize, rlen: usize, bytes: *const u8, len: usize) {
    let Some(d) = (unsafe { payload_ref::<DataPayload>(obj) }) else { return };
    let mut g = d.0.lock().unwrap();
    let start = loc.min(g.len());
    let end = loc.saturating_add(rlen).min(g.len());
    let new: Vec<u8> = if bytes.is_null() || len == 0 { Vec::new() } else { unsafe { std::slice::from_raw_parts(bytes, len) }.to_vec() };
    if loc > g.len() {
        g.resize(loc, 0);
    }
    g.splice(start..end, new);
}

extern "C" fn mdata_replace_bytes_short(obj: *mut c_void, sel: *const c_char, loc: usize, rlen: usize, bytes: *const u8) {
    mdata_replace_bytes(obj, sel, loc, rlen, bytes, rlen);
}

extern "C" fn mdata_reset_bytes(obj: *mut c_void, _: *const c_char, loc: usize, rlen: usize) {
    let Some(d) = (unsafe { payload_ref::<DataPayload>(obj) }) else { return };
    let mut g = d.0.lock().unwrap();
    let end = loc.saturating_add(rlen);
    if end > g.len() {
        g.resize(end, 0);
    }
    g[loc..end].fill(0);
}

// --- NSFileManager ---

/// `-subpathsOfDirectoryAtPath:error:`: every path below the directory, relative to it,
/// without following symbolic links.
extern "C" fn fm_subpaths(_: *mut c_void, _: *const c_char, path: *mut c_void, err: *mut *mut c_void) -> *mut c_void {
    let root = nsstring_to_string(path).unwrap_or_default();
    fn walk(dir: &std::path::Path, rel: &str, out: &mut Vec<String>) -> std::io::Result<()> {
        let mut entries: Vec<_> = std::fs::read_dir(dir)?.flatten().collect();
        entries.sort_by_key(|e| e.file_name());
        for e in entries {
            let name = e.file_name().to_string_lossy().into_owned();
            let r = if rel.is_empty() { name.clone() } else { format!("{rel}/{name}") };
            out.push(r.clone());
            if e.file_type().map(|t| t.is_dir()).unwrap_or(false) {
                let _ = walk(&e.path(), &r, out);
            }
        }
        Ok(())
    }
    let mut out = Vec::new();
    if let Err(e) = walk(std::path::Path::new(&root), "", &mut out) {
        let code = if e.kind() == std::io::ErrorKind::NotFound { 260 } else { 256 };
        set_error_out(err, make_error("NSCocoaErrorDomain", code, &e.to_string()));
        return std::ptr::null_mut();
    }
    let items: Vec<*mut c_void> = out.iter().map(|p| nsstring_from_str(p)).collect();
    let arr = nsarray_from_vec(items.clone());
    for i in items {
        objc_release(i);
    }
    objc_autorelease(arr)
}

extern "C" fn fm_subpaths_noerr(obj: *mut c_void, sel: *const c_char, path: *mut c_void) -> *mut c_void {
    fm_subpaths(obj, sel, path, std::ptr::null_mut())
}

// --- NSURL / NSString file contents ---

extern "C" fn url_resolving_symlinks(obj: *mut c_void, _: *const c_char) -> *mut c_void {
    match nsurl_to_path(obj).and_then(|p| std::fs::canonicalize(&p).ok()) {
        Some(p) => objc_autorelease(crate::url_date::nsurl_file_path(&p.to_string_lossy())),
        None => obj,
    }
}

/// Reads text guessing its encoding as Foundation does: a UTF-16 BOM, else UTF-8, else
/// Latin-1. Reports the encoding used (`NSUTF8StringEncoding` 4, `NSUnicodeStringEncoding`
/// 10, `NSISOLatin1StringEncoding` 5).
fn read_text_guessing(bytes: &[u8]) -> (String, usize) {
    if bytes.len() >= 2 && (bytes[..2] == [0xff, 0xfe] || bytes[..2] == [0xfe, 0xff]) {
        let le = bytes[0] == 0xff;
        let units: Vec<u16> = bytes[2..]
            .chunks_exact(2)
            .map(|c| if le { u16::from_le_bytes([c[0], c[1]]) } else { u16::from_be_bytes([c[0], c[1]]) })
            .collect();
        return (String::from_utf16_lossy(&units), 10);
    }
    let body = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes);
    match std::str::from_utf8(body) {
        Ok(s) => (s.to_string(), 4),
        Err(_) => (body.iter().map(|&b| b as char).collect(), 5),
    }
}

fn init_string_from_path(obj: *mut c_void, path: Option<String>, enc_out: *mut usize, err: *mut *mut c_void) -> *mut c_void {
    let Some(path) = path else {
        set_error_out(err, make_error("NSCocoaErrorDomain", 262, "The file couldn’t be opened."));
        objc_release(obj);
        return std::ptr::null_mut();
    };
    match std::fs::read(&path) {
        Ok(bytes) => {
            let (text, enc) = read_text_guessing(&bytes);
            if !enc_out.is_null() {
                unsafe { *enc_out = enc };
            }
            let s = nsstring_from_str(&text);
            objc_msgSend(obj, intern_sel("initWithString:"), s as usize, 0, 0, 0) as *mut c_void
        }
        Err(e) => {
            let code = if e.kind() == std::io::ErrorKind::NotFound { 260 } else { 256 };
            set_error_out(err, make_error("NSCocoaErrorDomain", code, &format!("The file “{path}” couldn’t be opened.")));
            objc_release(obj);
            std::ptr::null_mut()
        }
    }
}

extern "C" fn str_init_url_used_enc(obj: *mut c_void, _: *const c_char, url: *mut c_void, enc: *mut usize, err: *mut *mut c_void) -> *mut c_void {
    init_string_from_path(obj, nsurl_to_path(url), enc, err)
}

extern "C" fn str_init_file_used_enc(obj: *mut c_void, _: *const c_char, path: *mut c_void, enc: *mut usize, err: *mut *mut c_void) -> *mut c_void {
    init_string_from_path(obj, nsstring_to_string(path), enc, err)
}

extern "C" fn str_cls_url_used_enc(cls: *mut c_void, _: *const c_char, url: *mut c_void, enc: *mut usize, err: *mut *mut c_void) -> *mut c_void {
    let obj = send(cls, "alloc", 0, 0);
    let r = init_string_from_path(obj, nsurl_to_path(url), enc, err);
    if r.is_null() { r } else { objc_autorelease(r) }
}

// --- NSError ---

fn error_info_value(err: *mut c_void, key: &str) -> *mut c_void {
    let info = send(err, "userInfo", 0, 0);
    if info.is_null() {
        return std::ptr::null_mut();
    }
    let k = nsstring_from_str(key);
    let v = send(info, "objectForKey:", k as usize, 0);
    objc_release(k);
    v
}

extern "C" fn err_failure_reason(err: *mut c_void, _: *const c_char) -> *mut c_void {
    error_info_value(err, "NSLocalizedFailureReason")
}
extern "C" fn err_recovery_suggestion(err: *mut c_void, _: *const c_char) -> *mut c_void {
    error_info_value(err, "NSLocalizedRecoverySuggestion")
}
extern "C" fn err_recovery_options(err: *mut c_void, _: *const c_char) -> *mut c_void {
    error_info_value(err, "NSLocalizedRecoveryOptions")
}
extern "C" fn err_recovery_attempter(err: *mut c_void, _: *const c_char) -> *mut c_void {
    error_info_value(err, "NSRecoveryAttempter")
}
extern "C" fn err_help_anchor(err: *mut c_void, _: *const c_char) -> *mut c_void {
    error_info_value(err, "NSHelpAnchor")
}

// --- NSThread call stacks ---

/// Return addresses of the calling thread's frames (frame-pointer chain), as NSNumbers.
fn return_addresses() -> Vec<usize> {
    let mut out = Vec::new();
    let mut fp: usize;
    unsafe { std::arch::asm!("mov {}, rbp", out(reg) fp, options(nomem, nostack)) };
    for _ in 0..128 {
        if fp < 0x1000 || fp & 7 != 0 {
            break;
        }
        let (next, ret) = unsafe { (*(fp as *const usize), *((fp + 8) as *const usize)) };
        if ret == 0 {
            break;
        }
        out.push(ret);
        if next <= fp || next - fp > 8 << 20 {
            break;
        }
        fp = next;
    }
    out
}

extern "C" fn thread_return_addresses(_: *mut c_void, _: *const c_char) -> *mut c_void {
    let nums: Vec<*mut c_void> = return_addresses().into_iter().map(|a| crate::values::nsnumber_int(a as i64)).collect();
    let arr = nsarray_from_vec(nums.clone());
    for n in nums {
        objc_release(n);
    }
    objc_autorelease(arr)
}

extern "C" fn thread_call_stack_symbols(_: *mut c_void, _: *const c_char) -> *mut c_void {
    let lines: Vec<*mut c_void> = return_addresses()
        .into_iter()
        .enumerate()
        .map(|(i, a)| nsstring_from_str(&format!("{i:<4}??? 0x{a:016x}")))
        .collect();
    let arr = nsarray_from_vec(lines.clone());
    for l in lines {
        objc_release(l);
    }
    objc_autorelease(arr)
}

// --- NSProcessInfo termination ---

/// Automatic/sudden termination are macOS's "may kill this app when idle" opt-ins; apps
/// here are never terminated behind their back, so only the counters are kept.
static AUTO_TERMINATION_DISABLED: std::sync::atomic::AtomicIsize = std::sync::atomic::AtomicIsize::new(0);
static SUDDEN_TERMINATION_DISABLED: std::sync::atomic::AtomicIsize = std::sync::atomic::AtomicIsize::new(0);

extern "C" fn pi_disable_auto_termination(_: *mut c_void, _: *const c_char, _reason: *mut c_void) {
    AUTO_TERMINATION_DISABLED.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
}
extern "C" fn pi_enable_auto_termination(_: *mut c_void, _: *const c_char, _reason: *mut c_void) {
    AUTO_TERMINATION_DISABLED.fetch_sub(1, std::sync::atomic::Ordering::AcqRel);
}
extern "C" fn pi_disable_sudden_termination(_: *mut c_void, _: *const c_char) {
    SUDDEN_TERMINATION_DISABLED.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
}
extern "C" fn pi_enable_sudden_termination(_: *mut c_void, _: *const c_char) {
    SUDDEN_TERMINATION_DISABLED.fetch_sub(1, std::sync::atomic::Ordering::AcqRel);
}
extern "C" fn pi_automatic_termination_support(_: *mut c_void, _: *const c_char) -> bool {
    false
}

// --- NSProcessInfo activities ---

const NS_ACTIVITY_IDLE_DISPLAY_SLEEP_DISABLED: u64 = 1 << 40;
const NS_ACTIVITY_IDLE_SYSTEM_SLEEP_DISABLED: u64 = 1 << 20;

/// Activity tokens hold a `systemd-inhibit` lock for as long as the activity runs when
/// the options ask to keep the system or display awake; logind releases it when the
/// holder exits.
#[derive(Default)]
struct ActivityData {
    inhibitor: Mutex<Option<std::process::Child>>,
}

impl Drop for ActivityData {
    fn drop(&mut self) {
        end_inhibit(self);
    }
}

fn end_inhibit(d: &ActivityData) {
    if let Some(mut c) = d.inhibitor.lock().unwrap().take() {
        let _ = c.kill();
        let _ = c.wait();
    }
}

fn activity_class() -> *const ObjcClass {
    define_class::<ActivityData>("_NSActivityAssertion", get_class("NSObject"))
}

extern "C" fn pi_begin_activity(_: *mut c_void, _: *const c_char, opts: u64, reason: *mut c_void) -> *mut c_void {
    let token = obuntu_abi_objc::runtime::objc_alloc_init(activity_class());
    let what = match (opts & NS_ACTIVITY_IDLE_SYSTEM_SLEEP_DISABLED != 0, opts & NS_ACTIVITY_IDLE_DISPLAY_SLEEP_DISABLED != 0) {
        (true, true) => Some("idle:sleep"),
        (true, false) => Some("sleep"),
        (false, true) => Some("idle"),
        _ => None,
    };
    if let (Some(what), Some(d)) = (what, unsafe { crate::payload::payload_init_if_null::<ActivityData>(token) }) {
        let why = nsstring_to_string(reason).unwrap_or_else(|| "Application activity".into());
        let who = std::env::args().next().unwrap_or_default();
        let child = std::process::Command::new("systemd-inhibit")
            .args([format!("--what={what}"), format!("--who={who}"), format!("--why={why}"), "--mode=block".into()])
            .args(["sleep", "infinity"])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .ok();
        *d.inhibitor.lock().unwrap() = child;
    }
    objc_autorelease(token)
}

extern "C" fn pi_end_activity(_: *mut c_void, _: *const c_char, token: *mut c_void) {
    if let Some(d) = unsafe { payload_ref::<ActivityData>(token) } {
        end_inhibit(d);
    }
}

extern "C" fn pi_perform_activity(obj: *mut c_void, sel: *const c_char, opts: u64, reason: *mut c_void, block: *mut c_void) {
    let token = objc_retain(pi_begin_activity(obj, sel, opts, reason));
    if (block as usize) >= 0x1000 {
        let invoke = unsafe { *((block as *const usize).add(2)) };
        if invoke >= 0x1000 {
            obuntu_abi_darwin::guest_call::call_c(invoke, &[block as u64]);
        }
    }
    pi_end_activity(obj, sel, token);
    objc_release(token);
}

// --- NSBundle architectures ---

pub const CPU_TYPE_X86_64: i64 = 0x0100_0007;
pub const CPU_TYPE_ARM64: i64 = 0x0100_000c;

/// CPU types in a Mach-O file: every slice of a universal binary, or the thin header.
pub fn macho_cpu_types(path: &str) -> Vec<i64> {
    let Ok(mut f) = std::fs::File::open(path) else { return Vec::new() };
    let mut head = vec![0u8; 4096];
    let n = std::io::Read::read(&mut f, &mut head).unwrap_or(0);
    head.truncate(n);
    if head.len() < 8 {
        return Vec::new();
    }
    let be = |o: usize| u32::from_be_bytes(head[o..o + 4].try_into().unwrap());
    let le = |o: usize| u32::from_le_bytes(head[o..o + 4].try_into().unwrap());
    match be(0) {
        0xcafe_babe | 0xcafe_babf => {
            let wide = be(0) == 0xcafe_babf;
            let stride = if wide { 32 } else { 20 };
            (0..be(4) as usize)
                .map(|i| 8 + i * stride)
                .take_while(|o| o + 4 <= head.len())
                .map(|o| be(o) as i32 as i64)
                .collect()
        }
        _ if matches!(le(0), 0xfeed_facf | 0xfeed_face) => vec![le(4) as i32 as i64],
        _ => Vec::new(),
    }
}

extern "C" fn bundle_exec_archs(obj: *mut c_void, _: *const c_char) -> *mut c_void {
    let path = nsstring_to_string(send(obj, "executablePath", 0, 0)).unwrap_or_default();
    let types = macho_cpu_types(&path);
    if types.is_empty() {
        return std::ptr::null_mut();
    }
    let nums: Vec<*mut c_void> = types.into_iter().map(nsnumber_int).collect();
    let arr = nsarray_from_vec(nums.clone());
    for n in nums {
        objc_release(n);
    }
    objc_autorelease(arr)
}

// --- NSLocale / NSCalendar ---

/// `NSLocaleLanguageDirection`: unknown 0, left-to-right 1, right-to-left 2,
/// top-to-bottom 3.
pub fn character_direction(lang: &str) -> usize {
    const RTL: &[&str] = &[
        "ar", "arc", "azb", "ckb", "dv", "fa", "glk", "he", "iw", "ks", "lrc", "mzn", "nqo", "pnb", "ps", "sd", "syr",
        "ug", "ur", "yi",
    ];
    let base = lang.split(['-', '_']).next().unwrap_or("").to_ascii_lowercase();
    if base.is_empty() {
        return 0;
    }
    let script = lang.split(['-', '_']).nth(1).unwrap_or("");
    if script.eq_ignore_ascii_case("Arab") || script.eq_ignore_ascii_case("Hebr") {
        return 2;
    }
    if script.eq_ignore_ascii_case("Latn") || script.eq_ignore_ascii_case("Cyrl") {
        return 1;
    }
    if RTL.contains(&base.as_str()) {
        2
    } else {
        1
    }
}

extern "C" fn locale_char_direction(_: *mut c_void, _: *const c_char, lang: *mut c_void) -> usize {
    character_direction(&nsstring_to_string(lang).unwrap_or_default())
}

extern "C" fn locale_line_direction(_: *mut c_void, _: *const c_char, lang: *mut c_void) -> usize {
    // Every script Foundation knows lays lines out top to bottom.
    if nsstring_to_string(lang).is_some_and(|l| !l.is_empty()) {
        3
    } else {
        0
    }
}

/// The calendar a locale identifier selects (`@calendar=` keyword), else Gregorian.
pub fn calendar_for_locale(id: &str) -> String {
    id.split('@')
        .nth(1)
        .and_then(|kw| kw.split(';').find_map(|kv| kv.strip_prefix("calendar=")))
        .map(|c| c.to_string())
        .unwrap_or_else(|| "gregorian".into())
}

extern "C" fn locale_calendar_id(obj: *mut c_void, _: *const c_char) -> *mut c_void {
    let id = nsstring_to_string(send(obj, "localeIdentifier", 0, 0)).unwrap_or_default();
    objc_autorelease(nsstring_from_str(&calendar_for_locale(&id)))
}

/// CLDR first day of the week by region (1 = Sunday, 2 = Monday, 6 = Friday, 7 = Saturday).
pub fn first_weekday_for_region(region: &str) -> usize {
    const SUN: &[&str] = &[
        "AG", "AS", "BD", "BR", "BS", "BT", "BW", "BZ", "CA", "CN", "CO", "DM", "DO", "ET", "GT", "GU", "HK", "HN", "ID",
        "IL", "IN", "JM", "JP", "KE", "KH", "KR", "LA", "MH", "MM", "MO", "MT", "MX", "MZ", "NI", "NP", "PA", "PE", "PH",
        "PK", "PR", "PT", "PY", "SA", "SG", "SV", "TH", "TT", "TW", "UM", "US", "VE", "VI", "WS", "YE", "ZA", "ZW",
    ];
    const SAT: &[&str] = &["AE", "AF", "BH", "DJ", "DZ", "EG", "IQ", "IR", "JO", "KW", "LY", "OM", "QA", "SD", "SY"];
    let r = region.to_ascii_uppercase();
    if SUN.contains(&r.as_str()) {
        1
    } else if SAT.contains(&r.as_str()) {
        7
    } else if r == "MV" {
        6
    } else {
        2
    }
}

extern "C" fn calendar_first_weekday(obj: *mut c_void, _: *const c_char) -> usize {
    let stored = load(obj, "firstWeekday");
    if stored != 0 {
        return stored as usize;
    }
    let loc = calendar_locale(obj, std::ptr::null());
    let region = nsstring_to_string(send(loc, "countryCode", 0, 0)).unwrap_or_default();
    first_weekday_for_region(&region)
}

extern "C" fn calendar_locale(obj: *mut c_void, _: *const c_char) -> *mut c_void {
    let l = load(obj, "locale") as *mut c_void;
    if l.is_null() {
        send(get_class("NSLocale") as *mut c_void, "currentLocale", 0, 0)
    } else {
        l
    }
}

extern "C" fn calendar_set_locale(obj: *mut c_void, _: *const c_char, loc: *mut c_void) {
    store(obj, "locale", Kind::Strong, loc as u64);
}

extern "C" fn calendar_set_first_weekday(obj: *mut c_void, _: *const c_char, day: usize) {
    store(obj, "firstWeekday", Kind::Int, day.clamp(1, 7) as u64);
}

extern "C" fn calendar_min_days(obj: *mut c_void, _: *const c_char) -> usize {
    match load(obj, "minimumDaysInFirstWeek") {
        0 => {
            // ISO 8601 regions (Monday-first Europe) need 4 days; others count any day.
            if calendar_first_weekday(obj, std::ptr::null()) == 2 {
                4
            } else {
                1
            }
        }
        v => v as usize,
    }
}

extern "C" fn calendar_set_min_days(obj: *mut c_void, _: *const c_char, n: usize) {
    store(obj, "minimumDaysInFirstWeek", Kind::Int, n.clamp(1, 7) as u64);
}

// --- NSObject method signatures ---

pub(crate) fn signature_for(cls: *const c_void, sel: *const c_char, instance: bool) -> *mut c_void {
    if cls.is_null() || sel.is_null() {
        return std::ptr::null_mut();
    }
    let m = if instance {
        obuntu_abi_objc::method::class_getInstanceMethod(cls as *const ObjcClass, sel)
    } else {
        obuntu_abi_objc::method::class_getClassMethod(cls as *const ObjcClass, sel)
    };
    if m.is_null() {
        return std::ptr::null_mut();
    }
    let types = obuntu_abi_objc::method::recorded_type_encoding(m).filter(|&t| !unsafe { CStr::from_ptr(t) }.is_empty());
    let Some(types) = types else { return crate::invocation::untyped_signature(sel) };
    send(get_class("NSMethodSignature") as *mut c_void, "signatureWithObjCTypes:", types as usize, 0)
}

extern "C" fn obj_method_signature(obj: *mut c_void, _: *const c_char, sel: *const c_char) -> *mut c_void {
    let cls = obuntu_abi_objc::runtime::object_getClass(obj) as *const c_void;
    signature_for(cls, sel, true)
}

extern "C" fn cls_method_signature(cls: *mut c_void, _: *const c_char, sel: *const c_char) -> *mut c_void {
    signature_for(cls, sel, false)
}

extern "C" fn cls_instance_method_signature(cls: *mut c_void, _: *const c_char, sel: *const c_char) -> *mut c_void {
    signature_for(cls, sel, true)
}

pub fn register() {
    let data = get_class("NSData") as *mut ObjcClass;
    add_method(data, "writeToURL:atomically:", data_write_to_url as *const c_void);
    add_method(data, "writeToFile:atomically:", data_write_to_file as *const c_void);
    add_method(data, "writeToURL:options:error:", data_write_to_url_opts as *const c_void);
    add_method(data, "writeToFile:options:error:", data_write_to_file_opts as *const c_void);
    add_method(data, "base64EncodedStringWithOptions:", data_b64_string as *const c_void);
    add_method(data, "base64EncodedDataWithOptions:", data_b64_data as *const c_void);
    add_method(data, "initWithBase64EncodedString:options:", data_init_b64_string as *const c_void);
    add_method(data, "initWithBase64EncodedData:options:", data_init_b64_data as *const c_void);

    let string = get_class("NSString") as *mut ObjcClass;
    add_method(string, "stringByAddingPercentEncodingWithAllowedCharacters:", str_add_percent as *const c_void);
    add_method(string, "stringByRemovingPercentEncoding", str_remove_percent as *const c_void);

    let arr = get_class("NSArray") as *mut ObjcClass;
    add_method(arr, "initWithArray:", arr_init_with_array as *const c_void);
    add_method(arr, "initWithArray:copyItems:", arr_init_with_array_copy as *const c_void);

    let url = get_class("NSURL") as *mut ObjcClass;
    add_method(url, "checkResourceIsReachableAndReturnError:", url_check_reachable as *const c_void);
    add_method(url, "pathExtension", url_path_extension as *const c_void);
    add_method(url, "pathComponents", url_path_components as *const c_void);
    add_method(url, "URLByDeletingPathExtension", url_deleting_path_extension as *const c_void);
    add_method(url, "URLByAppendingPathExtension:", url_appending_path_extension as *const c_void);

    let mdata = get_class("NSMutableData") as *mut ObjcClass;
    add_method(mdata, "replaceBytesInRange:withBytes:length:", mdata_replace_bytes as *const c_void);
    add_method(mdata, "replaceBytesInRange:withBytes:", mdata_replace_bytes_short as *const c_void);
    add_method(mdata, "resetBytesInRange:", mdata_reset_bytes as *const c_void);

    let fm = get_class("NSFileManager") as *mut ObjcClass;
    add_method(fm, "subpathsOfDirectoryAtPath:error:", fm_subpaths as *const c_void);
    add_method(fm, "subpathsAtPath:", fm_subpaths_noerr as *const c_void);

    add_method(url, "URLByResolvingSymlinksInPath", url_resolving_symlinks as *const c_void);
    add_method(string, "initWithContentsOfURL:usedEncoding:error:", str_init_url_used_enc as *const c_void);
    add_method(string, "initWithContentsOfFile:usedEncoding:error:", str_init_file_used_enc as *const c_void);
    add_class_method(string, "stringWithContentsOfURL:usedEncoding:error:", str_cls_url_used_enc as *const c_void);

    let err = get_class("NSError") as *mut ObjcClass;
    add_method(err, "localizedFailureReason", err_failure_reason as *const c_void);
    add_method(err, "localizedRecoverySuggestion", err_recovery_suggestion as *const c_void);
    add_method(err, "localizedRecoveryOptions", err_recovery_options as *const c_void);
    add_method(err, "recoveryAttempter", err_recovery_attempter as *const c_void);
    add_method(err, "helpAnchor", err_help_anchor as *const c_void);

    let thread = get_class("NSThread") as *mut ObjcClass;
    add_class_method(thread, "callStackReturnAddresses", thread_return_addresses as *const c_void);
    add_class_method(thread, "callStackSymbols", thread_call_stack_symbols as *const c_void);

    let pi = get_class("NSProcessInfo") as *mut ObjcClass;
    add_method(pi, "disableAutomaticTermination:", pi_disable_auto_termination as *const c_void);
    add_method(pi, "enableAutomaticTermination:", pi_enable_auto_termination as *const c_void);
    add_method(pi, "disableSuddenTermination", pi_disable_sudden_termination as *const c_void);
    add_method(pi, "enableSuddenTermination", pi_enable_sudden_termination as *const c_void);
    add_method(pi, "automaticTerminationSupportEnabled", pi_automatic_termination_support as *const c_void);
    add_method(pi, "beginActivityWithOptions:reason:", pi_begin_activity as *const c_void);
    add_method(pi, "endActivity:", pi_end_activity as *const c_void);
    add_method(pi, "performActivityWithOptions:reason:usingBlock:", pi_perform_activity as *const c_void);

    let bundle = get_class("NSBundle") as *mut ObjcClass;
    add_method(bundle, "executableArchitectures", bundle_exec_archs as *const c_void);

    let loc = get_class("NSLocale") as *mut ObjcClass;
    add_class_method(loc, "characterDirectionForLanguage:", locale_char_direction as *const c_void);
    add_class_method(loc, "lineDirectionForLanguage:", locale_line_direction as *const c_void);
    add_method(loc, "calendarIdentifier", locale_calendar_id as *const c_void);

    let cal = get_class("NSCalendar") as *mut ObjcClass;
    add_method(cal, "firstWeekday", calendar_first_weekday as *const c_void);
    add_method(cal, "locale", calendar_locale as *const c_void);
    add_method(cal, "setLocale:", calendar_set_locale as *const c_void);
    add_method(cal, "setFirstWeekday:", calendar_set_first_weekday as *const c_void);
    add_method(cal, "minimumDaysInFirstWeek", calendar_min_days as *const c_void);
    add_method(cal, "setMinimumDaysInFirstWeek:", calendar_set_min_days as *const c_void);

    let obj = get_class("NSObject") as *mut ObjcClass;
    add_method(obj, "methodSignatureForSelector:", obj_method_signature as *const c_void);
    add_class_method(obj, "methodSignatureForSelector:", cls_method_signature as *const c_void);
    add_class_method(obj, "instanceMethodSignatureForSelector:", cls_instance_method_signature as *const c_void);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_round_trips_with_line_options() {
        assert_eq!(base64_encode(b"hello", 0), "aGVsbG8=");
        assert_eq!(base64_decode(b"aGVsbG8=", false).unwrap(), b"hello");
        assert!(base64_decode(b"aGV*sbG8=", false).is_none());
        assert_eq!(base64_decode(b"aGV*sbG8=", true).unwrap(), b"hello");
        let long = vec![0u8; 60];
        let enc = base64_encode(&long, 1);
        assert!(enc.contains("\r\n"));
        assert_eq!(base64_decode(enc.as_bytes(), true).unwrap(), long);
    }

    #[test]
    fn percent_and_locale_rules() {
        assert_eq!(percent_decode("a%20b%C3%A9").as_deref(), Some("a bé"));
        assert!(percent_decode("%G1").is_none());
        assert_eq!(character_direction("ar"), 2);
        assert_eq!(character_direction("he-IL"), 2);
        assert_eq!(character_direction("en"), 1);
        assert_eq!(character_direction(""), 0);
        assert_eq!(first_weekday_for_region("US"), 1);
        assert_eq!(first_weekday_for_region("GB"), 2);
        assert_eq!(first_weekday_for_region("EG"), 7);
        assert_eq!(calendar_for_locale("th_TH@calendar=buddhist"), "buddhist");
        assert_eq!(calendar_for_locale("en_US"), "gregorian");
    }

    #[test]
    fn foundation_methods_work_through_objc() {
        crate::init_foundation_classes();
        let d = nsdata_from_bytes(b"hi there");
        let s = objc_msgSend(d, intern_sel("base64EncodedStringWithOptions:"), 0, 0, 0, 0) as *mut c_void;
        assert_eq!(nsstring_to_string(s).as_deref(), Some("aGkgdGhlcmU="));
        let cs = objc_msgSend(get_class("NSCharacterSet") as *mut c_void, intern_sel("URLQueryAllowedCharacterSet"), 0, 0, 0, 0);
        let raw = nsstring_from_str("a b&c");
        let enc = objc_msgSend(raw, intern_sel("stringByAddingPercentEncodingWithAllowedCharacters:"), cs as usize, 0, 0, 0);
        assert_eq!(nsstring_to_string(enc as *mut c_void).as_deref(), Some("a%20b&c"));
        let alloced = obuntu_abi_objc::dispatch::objc_alloc(get_class("NSString"));
        let fmt = nsstring_from_str("n=%d");
        let inited = objc_msgSend(alloced, intern_sel("initWithFormat:"), fmt as usize, 42, 0, 0) as *mut c_void;
        assert_eq!(nsstring_to_string(inited).as_deref(), Some("n=42"));
        let src = nsarray_from_vec(vec![nsstring_from_str("x"), nsstring_from_str("y")]);
        let m = obuntu_abi_objc::dispatch::objc_alloc(get_class("NSMutableArray"));
        let m = objc_msgSend(m, intern_sel("initWithArray:"), src as usize, 0, 0, 0) as *mut c_void;
        assert_eq!(objc_msgSend(m, intern_sel("count"), 0, 0, 0, 0) as usize, 2);
    }
}
