//! The rest of Darwin `<stdio.h>` / `<wchar.h>` stream I/O on top of the `FILE` bridge in
//! `stdio.rs`: buffering, locking, line reading, wide characters, positioning, and every
//! function that creates a stream (so guests always receive a Darwin-layout `FILE`).

use crate::stdio::{forget_darwin_file, sync_file, unwrap_file, wrap_file};
use std::collections::HashMap;
use std::ffi::{c_char, c_int, c_void};
use std::sync::Mutex;

/// Darwin `BUFSIZ` (glibc's is 8192).
const DARWIN_BUFSIZ: usize = 1024;
const IOFBF: c_int = 0;
const IOLBF: c_int = 1;
const IONBF: c_int = 2;

mod glibc {
    use std::ffi::{c_char, c_int, c_void};
    extern "C" {
        pub fn setvbuf(fp: *mut c_void, buf: *mut c_char, mode: c_int, size: usize) -> c_int;
        pub fn flockfile(fp: *mut c_void);
        pub fn funlockfile(fp: *mut c_void);
        pub fn ftrylockfile(fp: *mut c_void) -> c_int;
        pub fn getc_unlocked(fp: *mut c_void) -> c_int;
        pub fn putc_unlocked(c: c_int, fp: *mut c_void) -> c_int;
        pub fn fputs_unlocked(s: *const c_char, fp: *mut c_void) -> c_int;
        pub fn fwrite_unlocked(p: *const c_void, s: usize, n: usize, fp: *mut c_void) -> usize;
        pub fn fread_unlocked(p: *mut c_void, s: usize, n: usize, fp: *mut c_void) -> usize;
        pub fn getdelim(line: *mut *mut c_char, n: *mut usize, delim: c_int, fp: *mut c_void) -> isize;
        pub fn fgetwc(fp: *mut c_void) -> u32;
        pub fn fputwc(wc: i32, fp: *mut c_void) -> u32;
        pub fn ungetwc(wc: u32, fp: *mut c_void) -> u32;
        pub fn fgetws(ws: *mut i32, n: c_int, fp: *mut c_void) -> *mut i32;
        pub fn fputws(ws: *const i32, fp: *mut c_void) -> c_int;
        pub fn fwide(fp: *mut c_void, mode: c_int) -> c_int;
        pub fn getw(fp: *mut c_void) -> c_int;
        pub fn putw(w: c_int, fp: *mut c_void) -> c_int;
        pub fn __fpurge(fp: *mut c_void);
        pub fn ftello(fp: *mut c_void) -> i64;
        pub fn fseeko(fp: *mut c_void, off: i64, whence: c_int) -> c_int;
        pub fn freopen(path: *const c_char, mode: *const c_char, fp: *mut c_void) -> *mut c_void;
        pub fn popen(cmd: *const c_char, mode: *const c_char) -> *mut c_void;
        pub fn pclose(fp: *mut c_void) -> c_int;
        pub fn tmpfile() -> *mut c_void;
        pub fn fmemopen(buf: *mut c_void, size: usize, mode: *const c_char) -> *mut c_void;
        pub fn open_memstream(ptr: *mut *mut c_char, size: *mut usize) -> *mut c_void;
        pub fn fopencookie(cookie: *mut c_void, mode: *const c_char, funcs: super::CookieIo) -> *mut c_void;
        pub fn vfscanf(fp: *mut c_void, fmt: *const c_char, ap: *mut c_void) -> c_int;
        pub fn vfwprintf(fp: *mut c_void, fmt: *const i32, ap: *mut c_void) -> c_int;
        pub fn vfwscanf(fp: *mut c_void, fmt: *const i32, ap: *mut c_void) -> c_int;
        pub fn free(p: *mut c_void);
    }
}

// --- Buffering and locking ---

pub extern "C" fn darwin_setvbuf(fp: *mut c_void, buf: *mut c_char, mode: c_int, size: usize) -> c_int {
    unsafe { glibc::setvbuf(unwrap_file(fp), buf, mode, size) }
}
pub extern "C" fn darwin_setbuf(fp: *mut c_void, buf: *mut c_char) {
    let mode = if buf.is_null() { IONBF } else { IOFBF };
    darwin_setvbuf(fp, buf, mode, DARWIN_BUFSIZ);
}
pub extern "C" fn darwin_setbuffer(fp: *mut c_void, buf: *mut c_char, size: c_int) {
    let mode = if buf.is_null() { IONBF } else { IOFBF };
    darwin_setvbuf(fp, buf, mode, size.max(0) as usize);
}
pub extern "C" fn darwin_setlinebuf(fp: *mut c_void) -> c_int {
    darwin_setvbuf(fp, std::ptr::null_mut(), IOLBF, 0)
}
pub extern "C" fn darwin_flockfile(fp: *mut c_void) {
    unsafe { glibc::flockfile(unwrap_file(fp)) }
}
pub extern "C" fn darwin_funlockfile(fp: *mut c_void) {
    unsafe { glibc::funlockfile(unwrap_file(fp)) }
}
pub extern "C" fn darwin_ftrylockfile(fp: *mut c_void) -> c_int {
    unsafe { glibc::ftrylockfile(unwrap_file(fp)) }
}

/// Runs a glibc stream operation on the real stream, then refreshes the Darwin flags.
fn on<T>(fp: *mut c_void, op: impl FnOnce(*mut c_void) -> T) -> T {
    let r = op(unwrap_file(fp));
    sync_file(fp);
    r
}

pub extern "C" fn darwin_getc_unlocked(fp: *mut c_void) -> c_int {
    on(fp, |f| unsafe { glibc::getc_unlocked(f) })
}
pub extern "C" fn darwin_putc_unlocked(c: c_int, fp: *mut c_void) -> c_int {
    on(fp, |f| unsafe { glibc::putc_unlocked(c, f) })
}
pub extern "C" fn darwin_fputs_unlocked(s: *const c_char, fp: *mut c_void) -> c_int {
    on(fp, |f| unsafe { glibc::fputs_unlocked(s, f) })
}
pub extern "C" fn darwin_fwrite_unlocked(p: *const c_void, s: usize, n: usize, fp: *mut c_void) -> usize {
    on(fp, |f| unsafe { glibc::fwrite_unlocked(p, s, n, f) })
}
pub extern "C" fn darwin_fread_unlocked(p: *mut c_void, s: usize, n: usize, fp: *mut c_void) -> usize {
    on(fp, |f| unsafe { glibc::fread_unlocked(p, s, n, f) })
}

// --- Lines ---

pub extern "C" fn darwin_getdelim(line: *mut *mut c_char, n: *mut usize, delim: c_int, fp: *mut c_void) -> isize {
    on(fp, |f| unsafe { glibc::getdelim(line, n, delim, f) })
}
pub extern "C" fn darwin_getline(line: *mut *mut c_char, n: *mut usize, fp: *mut c_void) -> isize {
    darwin_getdelim(line, n, b'\n' as c_int, fp)
}

/// Per-stream `fgetln` buffers, keyed by the real stream (freed in `fclose`).
static FGETLN_BUFS: Mutex<Option<HashMap<usize, (usize, usize)>>> = Mutex::new(None);

/// BSD `fgetln`: returns the next line (including `\n`, not NUL-terminated) and its length.
/// The buffer stays valid until the next read or `fclose` on the stream.
pub extern "C" fn darwin_fgetln(fp: *mut c_void, len: *mut usize) -> *mut c_char {
    let real = unwrap_file(fp) as usize;
    let mut guard = FGETLN_BUFS.lock().unwrap();
    let map = guard.get_or_insert_with(HashMap::new);
    let (mut buf, mut cap) = map.get(&real).copied().unwrap_or((0, 0));
    let mut bp = buf as *mut c_char;
    let n = unsafe { glibc::getdelim(&mut bp, &mut cap, b'\n' as c_int, real as *mut c_void) };
    buf = bp as usize;
    map.insert(real, (buf, cap));
    drop(guard);
    sync_file(fp);
    if n <= 0 {
        return std::ptr::null_mut();
    }
    if !len.is_null() {
        unsafe { *len = n as usize };
    }
    bp
}

/// Frees per-stream state when the real stream is closed.
pub fn forget_stream(real: *mut c_void) {
    if let Some(map) = FGETLN_BUFS.lock().unwrap().as_mut() {
        if let Some((buf, _)) = map.remove(&(real as usize)) {
            unsafe { glibc::free(buf as *mut c_void) };
        }
    }
}

// --- Wide characters (wchar_t and wint_t are 32-bit on both systems) ---

pub extern "C" fn darwin_fgetwc(fp: *mut c_void) -> u32 {
    on(fp, |f| unsafe { glibc::fgetwc(f) })
}
pub extern "C" fn darwin_fputwc(wc: i32, fp: *mut c_void) -> u32 {
    on(fp, |f| unsafe { glibc::fputwc(wc, f) })
}
pub extern "C" fn darwin_ungetwc(wc: u32, fp: *mut c_void) -> u32 {
    on(fp, |f| unsafe { glibc::ungetwc(wc, f) })
}
pub extern "C" fn darwin_fgetws(ws: *mut i32, n: c_int, fp: *mut c_void) -> *mut i32 {
    on(fp, |f| unsafe { glibc::fgetws(ws, n, f) })
}
pub extern "C" fn darwin_fputws(ws: *const i32, fp: *mut c_void) -> c_int {
    on(fp, |f| unsafe { glibc::fputws(ws, f) })
}
pub extern "C" fn darwin_fwide(fp: *mut c_void, mode: c_int) -> c_int {
    on(fp, |f| unsafe { glibc::fwide(f, mode) })
}
pub extern "C" fn darwin_getw(fp: *mut c_void) -> c_int {
    on(fp, |f| unsafe { glibc::getw(f) })
}
pub extern "C" fn darwin_putw(w: c_int, fp: *mut c_void) -> c_int {
    on(fp, |f| unsafe { glibc::putw(w, f) })
}

// --- Formatted I/O with a va_list (x86_64 SysV va_list on both sides) ---

pub extern "C" fn darwin_vfscanf(fp: *mut c_void, fmt: *const c_char, ap: *mut c_void) -> c_int {
    on(fp, |f| unsafe { glibc::vfscanf(f, fmt, ap) })
}
pub extern "C" fn darwin_vfwprintf(fp: *mut c_void, fmt: *const i32, ap: *mut c_void) -> c_int {
    on(fp, |f| unsafe { glibc::vfwprintf(f, fmt, ap) })
}
pub extern "C" fn darwin_vfwscanf(fp: *mut c_void, fmt: *const i32, ap: *mut c_void) -> c_int {
    on(fp, |f| unsafe { glibc::vfwscanf(f, fmt, ap) })
}

// Variadic entry points: replace a Darwin `FILE*` in `rdi` with the real stream and tail-jump,
// leaving every other argument register, `al` and stack arguments untouched.
#[cfg(target_arch = "x86_64")]
macro_rules! file_tailcall {
    ($name:literal, $target:literal) => {
        std::arch::global_asm!(
            concat!(".globl ", $name),
            concat!(".type ", $name, ", @function"),
            concat!($name, ":"),
            "cmp rdi, 0x1000",
            "jb 2f",
            "test dil, 7",
            "jnz 2f",
            "movabs r11, 0x4441525746494c45",
            "cmp qword ptr [rdi + 152], r11",
            "jne 2f",
            "mov rdi, qword ptr [rdi + 160]",
            "2:",
            concat!("jmp ", $target, "@PLT"),
        );
    };
}
#[cfg(target_arch = "x86_64")]
file_tailcall!("obuntu_darwin_fscanf", "fscanf");
#[cfg(target_arch = "x86_64")]
file_tailcall!("obuntu_darwin_fwprintf", "fwprintf");
#[cfg(target_arch = "x86_64")]
file_tailcall!("obuntu_darwin_fwscanf", "fwscanf");

extern "C" {
    fn obuntu_darwin_fscanf(fp: *mut c_void, fmt: *const c_char, ...) -> c_int;
    fn obuntu_darwin_fwprintf(fp: *mut c_void, fmt: *const i32, ...) -> c_int;
    fn obuntu_darwin_fwscanf(fp: *mut c_void, fmt: *const i32, ...) -> c_int;
}

// --- Positioning and purging (Darwin fpos_t is a 64-bit offset) ---

pub extern "C" fn darwin_fgetpos(fp: *mut c_void, pos: *mut i64) -> c_int {
    let off = unsafe { glibc::ftello(unwrap_file(fp)) };
    if off < 0 || pos.is_null() {
        return -1;
    }
    unsafe { *pos = off };
    0
}
pub extern "C" fn darwin_fsetpos(fp: *mut c_void, pos: *const i64) -> c_int {
    if pos.is_null() {
        return -1;
    }
    on(fp, |f| unsafe { glibc::fseeko(f, *pos, 0) })
}
pub extern "C" fn darwin_fpurge(fp: *mut c_void) -> c_int {
    on(fp, |f| unsafe { glibc::__fpurge(f) });
    0
}

// --- Stream creation ---

pub extern "C" fn darwin_freopen(path: *const c_char, mode: *const c_char, fp: *mut c_void) -> *mut c_void {
    let real = unwrap_file(fp);
    let r = unsafe { glibc::freopen(path, mode, real) };
    if r.is_null() {
        forget_stream(real);
        return std::ptr::null_mut();
    }
    sync_file(fp);
    fp
}
pub extern "C" fn darwin_popen(cmd: *const c_char, mode: *const c_char) -> *mut c_void {
    wrap_file(unsafe { glibc::popen(cmd, mode) }, true) as *mut c_void
}
pub extern "C" fn darwin_pclose(fp: *mut c_void) -> c_int {
    let real = forget_darwin_file(fp);
    forget_stream(real);
    unsafe { glibc::pclose(real) }
}
pub extern "C" fn darwin_tmpfile() -> *mut c_void {
    wrap_file(unsafe { glibc::tmpfile() }, true) as *mut c_void
}
pub extern "C" fn darwin_fmemopen(buf: *mut c_void, size: usize, mode: *const c_char) -> *mut c_void {
    wrap_file(unsafe { glibc::fmemopen(buf, size, mode) }, true) as *mut c_void
}
pub extern "C" fn darwin_open_memstream(ptr: *mut *mut c_char, size: *mut usize) -> *mut c_void {
    wrap_file(unsafe { glibc::open_memstream(ptr, size) }, true) as *mut c_void
}

/// glibc `cookie_io_functions_t`.
#[repr(C)]
pub struct CookieIo {
    read: Option<extern "C" fn(*mut c_void, *mut c_char, usize) -> isize>,
    write: Option<extern "C" fn(*mut c_void, *const c_char, usize) -> isize>,
    seek: Option<extern "C" fn(*mut c_void, *mut i64, c_int) -> c_int>,
    close: Option<extern "C" fn(*mut c_void) -> c_int>,
}

/// The app's `funopen` callbacks (Darwin signatures use `int` sizes and `fpos_t` offsets).
struct FunopenCookie {
    cookie: u64,
    read: usize,
    write: usize,
    seek: usize,
    close: usize,
}

fn fc<'a>(c: *mut c_void) -> &'a FunopenCookie {
    unsafe { &*(c as *const FunopenCookie) }
}

extern "C" fn funopen_read(c: *mut c_void, buf: *mut c_char, size: usize) -> isize {
    let f = fc(c);
    let n = crate::guest_call::call_c(f.read, &[f.cookie, buf as u64, size.min(i32::MAX as usize) as u64]) as i32;
    if n < 0 { -1 } else { n as isize }
}
extern "C" fn funopen_write(c: *mut c_void, buf: *const c_char, size: usize) -> isize {
    let f = fc(c);
    let n = crate::guest_call::call_c(f.write, &[f.cookie, buf as u64, size.min(i32::MAX as usize) as u64]) as i32;
    if n < 0 { -1 } else { n as isize }
}
extern "C" fn funopen_seek(c: *mut c_void, pos: *mut i64, whence: c_int) -> c_int {
    let f = fc(c);
    let r = crate::guest_call::call_c(f.seek, &[f.cookie, unsafe { *pos } as u64, whence as u64]) as i64;
    if r < 0 {
        return -1;
    }
    unsafe { *pos = r };
    0
}
extern "C" fn funopen_close(c: *mut c_void) -> c_int {
    let f = unsafe { Box::from_raw(c as *mut FunopenCookie) };
    if f.close == 0 {
        return 0;
    }
    crate::guest_call::call_c(f.close, &[f.cookie]) as i32
}

/// Darwin `funopen(cookie, readfn, writefn, seekfn, closefn)` via glibc `fopencookie`.
pub extern "C" fn darwin_funopen(cookie: *const c_void, read: usize, write: usize, seek: usize, close: usize) -> *mut c_void {
    if read == 0 && write == 0 {
        unsafe { *crate::libc_extra::errno_ptr() = 22 }; // EINVAL
        return std::ptr::null_mut();
    }
    let mode: &[u8] = match (read != 0, write != 0) {
        (true, true) => b"r+\0",
        (true, false) => b"r\0",
        _ => b"w\0",
    };
    let state = Box::into_raw(Box::new(FunopenCookie { cookie: cookie as u64, read, write, seek, close }));
    let io = CookieIo {
        read: (read != 0).then_some(funopen_read as _),
        write: (write != 0).then_some(funopen_write as _),
        seek: (seek != 0).then_some(funopen_seek as _),
        close: Some(funopen_close as _),
    };
    let real = unsafe { glibc::fopencookie(state.cast(), mode.as_ptr().cast(), io) };
    if real.is_null() {
        drop(unsafe { Box::from_raw(state) });
        return std::ptr::null_mut();
    }
    wrap_file(real, true) as *mut c_void
}

pub fn register(syms: &mut HashMap<&'static str, usize>) {
    let table: &[(&'static str, usize)] = &[
        ("_setvbuf", darwin_setvbuf as *const () as usize),
        ("_setbuf", darwin_setbuf as *const () as usize),
        ("_setbuffer", darwin_setbuffer as *const () as usize),
        ("_setlinebuf", darwin_setlinebuf as *const () as usize),
        ("_flockfile", darwin_flockfile as *const () as usize),
        ("_funlockfile", darwin_funlockfile as *const () as usize),
        ("_ftrylockfile", darwin_ftrylockfile as *const () as usize),
        ("_getc_unlocked", darwin_getc_unlocked as *const () as usize),
        ("_putc_unlocked", darwin_putc_unlocked as *const () as usize),
        ("_fputs_unlocked", darwin_fputs_unlocked as *const () as usize),
        ("_fwrite_unlocked", darwin_fwrite_unlocked as *const () as usize),
        ("_fread_unlocked", darwin_fread_unlocked as *const () as usize),
        ("_getline", darwin_getline as *const () as usize),
        ("_getdelim", darwin_getdelim as *const () as usize),
        ("_fgetln", darwin_fgetln as *const () as usize),
        ("_fgetwc", darwin_fgetwc as *const () as usize),
        ("_getwc", darwin_fgetwc as *const () as usize),
        ("_fputwc", darwin_fputwc as *const () as usize),
        ("_putwc", darwin_fputwc as *const () as usize),
        ("_ungetwc", darwin_ungetwc as *const () as usize),
        ("_fgetws", darwin_fgetws as *const () as usize),
        ("_fputws", darwin_fputws as *const () as usize),
        ("_fwide", darwin_fwide as *const () as usize),
        ("_getw", darwin_getw as *const () as usize),
        ("_putw", darwin_putw as *const () as usize),
        ("_vfscanf", darwin_vfscanf as *const () as usize),
        ("_vfwprintf", darwin_vfwprintf as *const () as usize),
        ("_vfwscanf", darwin_vfwscanf as *const () as usize),
        ("_fscanf", obuntu_darwin_fscanf as *const () as usize),
        ("_fwprintf", obuntu_darwin_fwprintf as *const () as usize),
        ("_fwscanf", obuntu_darwin_fwscanf as *const () as usize),
        ("_fgetpos", darwin_fgetpos as *const () as usize),
        ("_fsetpos", darwin_fsetpos as *const () as usize),
        ("_fpurge", darwin_fpurge as *const () as usize),
        ("_freopen", darwin_freopen as *const () as usize),
        ("_popen", darwin_popen as *const () as usize),
        ("_pclose", darwin_pclose as *const () as usize),
        ("_tmpfile", darwin_tmpfile as *const () as usize),
        ("_fmemopen", darwin_fmemopen as *const () as usize),
        ("_open_memstream", darwin_open_memstream as *const () as usize),
        ("_funopen", darwin_funopen as *const () as usize),
    ];
    for &(n, a) in table {
        syms.insert(n, a);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn memory_streams_lines_positions_and_funopen() {
        let mut data = *b"alpha\nbeta\n";
        let fp = darwin_fmemopen(data.as_mut_ptr().cast(), data.len(), c"r".as_ptr());
        assert!(!fp.is_null());
        let mut len = 0usize;
        let line = darwin_fgetln(fp, &mut len);
        assert_eq!(unsafe { std::slice::from_raw_parts(line as *const u8, len) }, b"alpha\n");
        let mut pos = 0i64;
        assert_eq!(darwin_fgetpos(fp, &mut pos), 0);
        assert_eq!(pos, 6);
        let line = darwin_fgetln(fp, &mut len);
        assert_eq!(unsafe { std::slice::from_raw_parts(line as *const u8, len) }, b"beta\n");
        assert!(darwin_fgetln(fp, &mut len).is_null());
        assert_eq!(darwin_fsetpos(fp, &0), 0);
        let mut word = [0u8; 16];
        assert_eq!(unsafe { obuntu_darwin_fscanf(fp, c"%15s".as_ptr(), word.as_mut_ptr()) }, 1);
        assert_eq!(&word[..5], b"alpha");
        crate::stdio::darwin_fclose(fp);

        extern "C" fn rd(cookie: *mut c_void, buf: *mut c_char, n: c_int) -> c_int {
            let left = unsafe { &mut *(cookie as *mut usize) };
            let k = (*left).min(n as usize);
            unsafe { std::ptr::write_bytes(buf, b'z', k) };
            *left -= k;
            k as c_int
        }
        let mut remaining = 3usize;
        let fp = darwin_funopen((&mut remaining as *mut usize).cast(), rd as *const () as usize, 0, 0, 0);
        let mut out = [0u8; 8];
        let got = crate::stdio::darwin_fread(out.as_mut_ptr().cast(), 1, 8, fp);
        assert_eq!((got, &out[..3]), (3, &b"zzz"[..]));
        crate::stdio::darwin_fclose(fp);
    }
}
