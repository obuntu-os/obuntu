//! macOS `/usr/lib/libsqlite3.dylib` forwarded directly to Ubuntu's system `libsqlite3.so.0`.
//! Both expose the identical C ABI (x86_64 SysV), so `dlsym` provides the full, real SQLite engine.

use std::ffi::{c_char, c_void, CString};
use std::sync::OnceLock;

extern "C" {
    fn dlopen(path: *const c_char, flags: i32) -> *mut c_void;
    fn dlsym(handle: *mut c_void, sym: *const c_char) -> *mut c_void;
}

const RTLD_LAZY: i32 = 1;
const RTLD_LOCAL: i32 = 0;

struct Lib(*mut c_void);
unsafe impl Send for Lib {}
unsafe impl Sync for Lib {}

static LIB: OnceLock<Option<Lib>> = OnceLock::new();
static LIBZ: OnceLock<Option<Lib>> = OnceLock::new();
static LIBXML: OnceLock<Option<Lib>> = OnceLock::new();
static LIBCURL: OnceLock<Option<Lib>> = OnceLock::new();

fn load_any(slot: &OnceLock<Option<Lib>>, paths: &[&str]) -> *mut c_void {
    slot.get_or_init(|| {
        for path in paths {
            if let Ok(c) = CString::new(*path) {
                let h = unsafe { dlopen(c.as_ptr(), RTLD_LAZY | RTLD_LOCAL) };
                if !h.is_null() {
                    return Some(Lib(h));
                }
            }
        }
        None
    })
    .as_ref()
    .map(|l| l.0)
    .unwrap_or(std::ptr::null_mut())
}

fn dlsym_in(h: *mut c_void, bare: &str) -> Option<u64> {
    if h.is_null() {
        return None;
    }
    let c = CString::new(bare).ok()?;
    let p = unsafe { dlsym(h, c.as_ptr()) };
    if p.is_null() { None } else { Some(p as u64) }
}

pub fn resolve(name: &str) -> Option<u64> {
    let bare = name.strip_prefix('_').unwrap_or(name);
    if bare.starts_with("sqlite3_") {
        let h = load_any(&LIB, &["libsqlite3.so.0", "libsqlite3.so", "/usr/lib/x86_64-linux-gnu/libsqlite3.so.0"]);
        return dlsym_in(h, bare);
    }
    if bare.starts_with("curl_") {
        let h = load_any(&LIBCURL, &["libcurl.so.4", "libcurl-gnutls.so.4", "/usr/lib/x86_64-linux-gnu/libcurl.so.4"]);
        return dlsym_in(h, bare);
    }
    if bare.starts_with("xml") || bare.starts_with("html") || bare.starts_with("UTF8Toisolat") {
        let h = load_any(&LIBXML, &["libxml2.so.16", "libxml2.so.2", "/usr/lib/x86_64-linux-gnu/libxml2.so.16"]);
        return dlsym_in(h, bare);
    }
    if matches!(
        bare,
        "zlibVersion" | "deflate" | "deflateInit_" | "deflateInit2_" | "deflateEnd" | "deflateReset" | "deflateBound"
        | "deflateSetHeader" | "deflateParams" | "deflateSetDictionary" | "deflateCopy"
        | "inflate" | "inflateInit_" | "inflateInit2_" | "inflateEnd" | "inflateReset" | "inflateReset2"
        | "inflateGetHeader" | "inflateSetDictionary" | "inflateSync" | "inflateCopy"
        | "compress" | "compress2" | "compressBound" | "uncompress" | "uncompress2"
        | "crc32" | "crc32_z" | "crc32_combine" | "adler32" | "adler32_z" | "adler32_combine"
        | "gzopen" | "gzdopen" | "gzread" | "gzwrite" | "gzclose" | "gzflush" | "gzseek" | "gztell" | "gzeof" | "gzerror"
    ) {
        let h = load_any(&LIBZ, &["libz.so.1", "/usr/lib/x86_64-linux-gnu/libz.so.1"]);
        return dlsym_in(h, bare);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sqlite3_resolves_and_opens_memory_db() {
        let open = resolve("_sqlite3_open_v2").expect("libsqlite3.so.0 present");
        let close = resolve("_sqlite3_close").unwrap();
        let open_fn: extern "C" fn(*const c_char, *mut *mut c_void, i32, *const c_char) -> i32 =
            unsafe { std::mem::transmute(open) };
        let close_fn: extern "C" fn(*mut c_void) -> i32 = unsafe { std::mem::transmute(close) };
        let mut db: *mut c_void = std::ptr::null_mut();
        let rc = open_fn(b":memory:\0".as_ptr() as *const c_char, &mut db, 6, std::ptr::null());
        assert_eq!(rc, 0);
        assert!(!db.is_null());
        assert_eq!(close_fn(db), 0);
    }
}
