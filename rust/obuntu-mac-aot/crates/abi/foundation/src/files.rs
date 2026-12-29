//! Reading and writing whole files, for data and text: one place, so that what goes wrong is
//! always reported in the same way.

use crate::payload::{override_class_method, override_method, payload_init_if_null};
use crate::support::*;
use crate::url::{url_data, UrlData};
use crate::values::{nsdata_from_bytes, nsdata_to_vec, DataPayload};
use obuntu_abi_objc::runtime::{objc_release, ObjcClass};
use std::io::{Error, ErrorKind};
use std::path::Path;

/// Cocoa's error for a failed file operation, with where it happened.
pub fn problem(e: &Error, path: Option<&str>, writing: bool) -> Id {
    let code = match (e.kind(), writing) {
        (ErrorKind::NotFound, false) => 260,
        (ErrorKind::NotFound, true) => 4,
        (ErrorKind::PermissionDenied, false) => 257,
        (ErrorKind::PermissionDenied, true) => 513,
        (ErrorKind::AlreadyExists, _) => 516,
        (ErrorKind::StorageFull, _) => 640,
        (ErrorKind::ReadOnlyFilesystem, _) => 642,
        (_, false) => 256,
        (_, true) => 512,
    };
    let name = path.and_then(|p| Path::new(p).file_name()).map(|n| n.to_string_lossy().into_owned());
    let what = match (name, writing) {
        (Some(n), false) => format!("The file “{n}” couldn’t be opened: {e}."),
        (Some(n), true) => format!("The file “{n}” couldn’t be saved: {e}."),
        (None, _) => e.to_string(),
    };
    let info = send(class("NSMutableDictionary"), "dictionary", &[]);
    send(info, "setObject:forKey:", &[text(&what) as usize, text("NSLocalizedDescription") as usize]);
    if let Some(p) = path {
        send(info, "setObject:forKey:", &[text(p) as usize, text("NSFilePath") as usize]);
    }
    if let Some(n) = e.raw_os_error() {
        let under = objc_autorelease(crate::extras::nserror_new("NSPOSIXErrorDomain", n as isize, &e.to_string()));
        send(info, "setObject:forKey:", &[under as usize, text("NSUnderlyingError") as usize]);
    }
    send(class("NSError"), "errorWithDomain:code:userInfo:", &[text("NSCocoaErrorDomain") as usize, code, info as usize])
}
/// Leaves an error where a caller asked for it.
fn report<T>(r: Result<T, Id>, out: *mut Id) -> Option<T> {
    match r {
        Ok(v) => Some(v),
        Err(e) => {
            if !out.is_null() {
                unsafe { *out = e };
            }
            None
        }
    }
}

pub fn read_path(path: &str) -> Result<Vec<u8>, Id> {
    std::fs::read(path).map_err(|e| problem(&e, Some(path), false))
}
/// What a URL leads to: a file, or something fetched while the caller waits.
pub fn read_url(u: &UrlData) -> Result<Vec<u8>, Id> {
    if u.is_file() {
        return read_path(&u.path().unwrap_or_default());
    }
    let request = crate::http_client::Request { url: u.absolute(), method: "GET".into(), timeout: 60.0, ..Default::default() };
    let failed = |code: i64, message: &str| objc_autorelease(crate::extras::nserror_new("NSURLErrorDomain", code as isize, message));
    match crate::http_client::fetch(&request, &Default::default()) {
        // A page that says something is not there is not what was asked for.
        Ok((r, _)) if r.status >= 400 => Err(problem(&Error::from(ErrorKind::NotFound), Some(&u.absolute()), false)),
        Ok((_, body)) => Ok(body),
        Err(e) => Err(failed(e.code, &e.message)),
    }
}
const ATOMIC: usize = 1;
const WITHOUT_OVERWRITING: usize = 2;
/// Writes a file, `options` being `NSDataWritingOptions`.
pub fn write_path(path: &str, bytes: &[u8], options: usize) -> Result<(), Id> {
    use std::io::Write;
    let write = || -> Result<(), Error> {
        if options & WITHOUT_OVERWRITING != 0 {
            return std::fs::OpenOptions::new().write(true).create_new(true).open(path)?.write_all(bytes);
        }
        if options & ATOMIC == 0 {
            return std::fs::write(path, bytes);
        }
        // The new file takes the old one's place once it is whole; links are followed.
        let to = std::fs::canonicalize(path).unwrap_or_else(|_| path.into());
        let mut name = to.file_name().unwrap_or_default().to_os_string();
        name.push(format!(".{}.tmp", std::process::id()));
        let beside = to.with_file_name(name);
        let done = std::fs::File::create(&beside).and_then(|mut f| {
            f.write_all(bytes)?;
            if let Ok(old) = std::fs::metadata(&to) {
                f.set_permissions(old.permissions())?;
            }
            f.sync_all()
        });
        let done = done.and_then(|()| std::fs::rename(&beside, &to));
        if done.is_err() {
            let _ = std::fs::remove_file(&beside);
        }
        done
    };
    write().map_err(|e| problem(&e, Some(path), true))
}
pub fn write_url(u: &UrlData, bytes: &[u8], options: usize) -> Result<(), Id> {
    if !u.is_file() {
        return Err(problem(&Error::new(ErrorKind::Unsupported, "only files can be written to"), Some(&u.absolute()), true));
    }
    write_path(&u.path().unwrap_or_default(), bytes, options)
}
fn from_path(o: Id) -> Result<Vec<u8>, Id> {
    read_path(&string(o).unwrap_or_default())
}
fn from_url(o: Id) -> Result<Vec<u8>, Id> {
    read_url(&url_data(o).unwrap_or_default())
}

// ---------------------------------------------------------------- NSData

/// A new object of `class`, which may be `NSMutableData`.
fn new_data(class: Id, b: Vec<u8>) -> Id {
    objc_autorelease(crate::payload::alloc_with_payload(class as *const ObjcClass, DataPayload(b.into())))
}
fn fill(this: Id, b: Option<Vec<u8>>) -> Id {
    match b {
        Some(b) => {
            if let Some(d) = unsafe { payload_init_if_null::<DataPayload>(this) } {
                *d.0.lock().unwrap() = b;
            }
            this
        }
        None => {
            objc_release(this);
            NIL
        }
    }
}
extern "C-unwind" fn d_file(class: Id, _: Sel, p: Id) -> Id {
    from_path(p).map_or(NIL, |b| new_data(class, b))
}
extern "C-unwind" fn d_url(class: Id, _: Sel, u: Id) -> Id {
    from_url(u).map_or(NIL, |b| new_data(class, b))
}
extern "C-unwind" fn d_file_error(class: Id, _: Sel, p: Id, _options: usize, error: *mut Id) -> Id {
    report(from_path(p), error).map_or(NIL, |b| new_data(class, b))
}
extern "C-unwind" fn d_url_error(class: Id, _: Sel, u: Id, _options: usize, error: *mut Id) -> Id {
    report(from_url(u), error).map_or(NIL, |b| new_data(class, b))
}
extern "C-unwind" fn d_init_file(this: Id, _: Sel, p: Id) -> Id {
    fill(this, from_path(p).ok())
}
extern "C-unwind" fn d_init_url(this: Id, _: Sel, u: Id) -> Id {
    fill(this, from_url(u).ok())
}
extern "C-unwind" fn d_init_file_error(this: Id, _: Sel, p: Id, _options: usize, error: *mut Id) -> Id {
    fill(this, report(from_path(p), error))
}
extern "C-unwind" fn d_init_url_error(this: Id, _: Sel, u: Id, _options: usize, error: *mut Id) -> Id {
    fill(this, report(from_url(u), error))
}
unsafe extern "C" {
    fn free(p: Id);
}
fn bytes_at(p: *const u8, n: usize) -> Vec<u8> {
    if p.is_null() || n == 0 { Vec::new() } else { unsafe { std::slice::from_raw_parts(p, n) }.to_vec() }
}
extern "C-unwind" fn d_init_bytes(this: Id, _: Sel, p: *const u8, n: usize) -> Id {
    fill(this, Some(bytes_at(p, n)))
}
extern "C-unwind" fn d_init_own_bytes(this: Id, _: Sel, p: *mut u8, n: usize, give_away: bool) -> Id {
    let b = bytes_at(p, n);
    if give_away {
        unsafe { free(p as Id) };
    }
    fill(this, Some(b))
}
extern "C-unwind" fn d_bytes(class: Id, _: Sel, p: *const u8, n: usize) -> Id {
    new_data(class, bytes_at(p, n))
}
fn contents(this: Id) -> Vec<u8> {
    nsdata_to_vec(this).unwrap_or_default()
}
extern "C-unwind" fn d_write_file(this: Id, _: Sel, p: Id, atomic: bool) -> bool {
    write_path(&string(p).unwrap_or_default(), &contents(this), atomic as usize).is_ok()
}
extern "C-unwind" fn d_write_url(this: Id, _: Sel, u: Id, atomic: bool) -> bool {
    write_url(&url_data(u).unwrap_or_default(), &contents(this), atomic as usize).is_ok()
}
extern "C-unwind" fn d_write_file_error(this: Id, _: Sel, p: Id, options: usize, error: *mut Id) -> bool {
    report(write_path(&string(p).unwrap_or_default(), &contents(this), options), error).is_some()
}
extern "C-unwind" fn d_write_url_error(this: Id, _: Sel, u: Id, options: usize, error: *mut Id) -> bool {
    report(write_url(&url_data(u).unwrap_or_default(), &contents(this), options), error).is_some()
}

// ---------------------------------------------------------------- NSString

const UTF8: usize = 4;
/// Text in an encoding; bytes that are not in it are an error of their own.
fn decode(this: Id, b: Vec<u8>, encoding: usize, error: *mut Id) -> Id {
    let d = objc_autorelease(nsdata_from_bytes(&b));
    let s = send(this, "initWithData:encoding:", &[d as usize, encoding]);
    if s.is_null() && !error.is_null() {
        unsafe { *error = objc_autorelease(crate::extras::nserror_new("NSCocoaErrorDomain", 261, "The file couldn’t be opened using the text encoding given.")) };
    }
    s
}
fn init_text(this: Id, b: Result<Vec<u8>, Id>, encoding: usize, error: *mut Id) -> Id {
    match report(b, error) {
        Some(b) => decode(this, b, encoding, error),
        None => {
            objc_release(this);
            NIL
        }
    }
}
extern "C-unwind" fn s_init_file(this: Id, _: Sel, p: Id, encoding: usize, error: *mut Id) -> Id {
    init_text(this, from_path(p), encoding, error)
}
extern "C-unwind" fn s_init_url(this: Id, _: Sel, u: Id, encoding: usize, error: *mut Id) -> Id {
    init_text(this, from_url(u), encoding, error)
}
fn kept(o: Id) -> Id {
    if o.is_null() { NIL } else { objc_autorelease(o) }
}
extern "C-unwind" fn s_file(class: Id, s: Sel, p: Id, encoding: usize, error: *mut Id) -> Id {
    kept(s_init_file(send(class, "alloc", &[]), s, p, encoding, error))
}
extern "C-unwind" fn s_url(class: Id, s: Sel, u: Id, encoding: usize, error: *mut Id) -> Id {
    kept(s_init_url(send(class, "alloc", &[]), s, u, encoding, error))
}
fn encoded(this: Id, encoding: usize) -> Result<Vec<u8>, Id> {
    let d = send(this, "dataUsingEncoding:", &[if encoding == 0 { UTF8 } else { encoding }]);
    if d.is_null() {
        return Err(objc_autorelease(crate::extras::nserror_new("NSCocoaErrorDomain", 517, "The text has characters the encoding given cannot write.")));
    }
    Ok(contents(d))
}
extern "C-unwind" fn s_write_file(this: Id, _: Sel, p: Id, atomic: bool, encoding: usize, error: *mut Id) -> bool {
    let r = encoded(this, encoding).and_then(|b| write_path(&string(p).unwrap_or_default(), &b, atomic as usize));
    report(r, error).is_some()
}
extern "C-unwind" fn s_write_url(this: Id, _: Sel, u: Id, atomic: bool, encoding: usize, error: *mut Id) -> bool {
    let r = encoded(this, encoding).and_then(|b| write_url(&url_data(u).unwrap_or_default(), &b, atomic as usize));
    report(r, error).is_some()
}

pub fn register() {
    let put = |c: Id, class_side: bool, list: &[(&str, P)]| {
        for &(s, f) in list {
            if class_side { override_class_method(c as *mut _, s, f) } else { override_method(c as *mut _, s, f) }
        }
    };
    let d = class("NSData");
    put(d, true, &[
        ("dataWithContentsOfFile:", d_file as P),
        ("dataWithContentsOfURL:", d_url as P),
        ("dataWithContentsOfFile:options:error:", d_file_error as P),
        ("dataWithContentsOfURL:options:error:", d_url_error as P),
        ("dataWithBytes:length:", d_bytes as P),
    ]);
    put(d, false, &[
        ("initWithContentsOfFile:", d_init_file as P),
        ("initWithContentsOfURL:", d_init_url as P),
        ("initWithContentsOfFile:options:error:", d_init_file_error as P),
        ("initWithContentsOfURL:options:error:", d_init_url_error as P),
        ("initWithBytes:length:", d_init_bytes as P),
        ("initWithBytesNoCopy:length:freeWhenDone:", d_init_own_bytes as P),
        ("writeToFile:atomically:", d_write_file as P),
        ("writeToURL:atomically:", d_write_url as P),
        ("writeToFile:options:error:", d_write_file_error as P),
        ("writeToURL:options:error:", d_write_url_error as P),
    ]);
    let s = class("NSString");
    put(s, true, &[("stringWithContentsOfFile:encoding:error:", s_file as P), ("stringWithContentsOfURL:encoding:error:", s_url as P)]);
    put(s, false, &[
        ("initWithContentsOfFile:encoding:error:", s_init_file as P),
        ("initWithContentsOfURL:encoding:error:", s_init_url as P),
        ("writeToFile:atomically:encoding:error:", s_write_file as P),
        ("writeToURL:atomically:encoding:error:", s_write_url as P),
    ]);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failures_are_told_and_files_are_whole() {
        crate::init_foundation_classes();
        let dir = std::env::temp_dir().join(format!("obuntu-files-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let place = dir.join("a ü.txt");
        let path = text(place.to_str().unwrap());
        let mut error = NIL;
        let e = &mut error as *mut Id as usize;
        assert!(send(class("NSData"), "dataWithContentsOfFile:options:error:", &[path as usize, 0, e]).is_null());
        assert_eq!((send(error, "code", &[]) as usize, string(send(error, "domain", &[])).unwrap()), (260, "NSCocoaErrorDomain".into()));
        assert_eq!(send(send(send(error, "userInfo", &[]), "objectForKey:", &[text("NSUnderlyingError") as usize]), "code", &[]) as usize, 2);

        assert!(asks(text("héllo"), "writeToFile:atomically:encoding:error:", &[path as usize, 1, UTF8]));
        assert_eq!(std::fs::read(&place).unwrap(), "héllo".as_bytes());
        let url = send(class("NSURL"), "fileURLWithPath:", &[path as usize]);
        let m = send(class("NSMutableData"), "dataWithContentsOfURL:", &[url as usize]);
        assert!(is_a(m, "NSMutableData") && contents(m) == "héllo".as_bytes());
        let read = send(class("NSString"), "stringWithContentsOfURL:encoding:error:", &[url as usize, UTF8, e]);
        assert_eq!(string(read).unwrap(), "héllo");
        const NOT_OVER: usize = WITHOUT_OVERWRITING;
        assert!(!asks(m, "writeToURL:options:error:", &[url as usize, NOT_OVER, e]) && send(error, "code", &[]) as usize == 516);
        let nowhere = text("/no/such/folder/x");
        assert!(!asks(m, "writeToFile:options:error:", &[nowhere as usize, 1, e]) && send(error, "code", &[]) as usize == 4);
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1, "nothing is left behind");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
