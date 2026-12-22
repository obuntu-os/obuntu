//! Darwin `<stdio.h>` `FILE` (`struct __sFILE`) ABI bridge onto Linux glibc `FILE*`.
//!
//! macOS headers expose inline macros (`getc`, `getc_unlocked`, `putc`, `putc_unlocked`,
//! `feof`, `ferror`, `clearerr`, `fileno`) that read and mutate Darwin's `struct __sFILE`
//! fields directly (`_p` at +0, `_r` at +8, `_w` at +12, `_flags` at +16, `_file` at +18).
//! Passing a raw Linux glibc `FILE*` to macOS code crashes whenever an inline macro
//! reads glibc's `_IO_FILE._flags` (`0xfbad2488`) as Darwin's `_p` pointer (e.g. CPython's
//! `__Py_UniversalNewlineFgetsWithSize` in Blender).
//!
//! Each `DarwinFile` starts with the exact 152-byte Darwin `struct __sFILE` layout with
//! `_p = NULL`, `_r = 0`, and `_w = 0`, so inline `getc`/`putc` always take the slow path
//! (`___srget` / `___swbuf`) directly into glibc, while `_flags` (`__SEOF`/`__SERR`) and
//! `_file` stay synced for inline `feof`/`ferror`/`fileno`.

use crate::frameworks::abi;
use std::ffi::{c_char, c_int, c_void, VaList};
use std::sync::atomic::{AtomicPtr, Ordering};
use std::sync::{Mutex, OnceLock};

const DARWIN_FILE_MAGIC: u64 = 0x4441_5257_4649_4c45; // "DARWFILE"
const DARWIN_SEOF: i16 = 0x0020;
const DARWIN_SERR: i16 = 0x0040;
const DARWIN_SRW: i16 = 0x0010;

#[repr(C)]
struct SBuf {
    base: *mut u8,
    size: i32,
    _pad: i32,
}

/// Exact 64-bit Darwin `struct __sFILE` (152 bytes) + Obuntu glibc `FILE*` trailer.
#[repr(C)]
struct DarwinFile {
    p: *mut u8,         // +0
    r: i32,             // +8
    w: i32,             // +12
    flags: i16,         // +16
    file: i16,          // +18
    _pad0: i32,         // +20
    bf: SBuf,           // +24 (16)
    lbfsize: i32,       // +40
    _pad1: i32,         // +44
    cookie: *mut c_void,// +48
    close: *mut c_void, // +56
    read: *mut c_void,  // +64
    seek: *mut c_void,  // +72
    write: *mut c_void, // +80
    ub: SBuf,           // +88 (16)
    extra: *mut c_void, // +104
    ur: i32,            // +112
    ubuf: [u8; 3],      // +116
    nbuf: [u8; 1],      // +119
    lb: SBuf,           // +120 (16)
    blksize: i32,       // +136
    _pad2: i32,         // +140
    offset: i64,        // +144
    // ---- Obuntu trailer (offset +152) ----
    magic: u64,         // +152
    real: *mut c_void,  // +160
    owned: u8,          // +168
    _pad3: [u8; 7],
}

const _: () = assert!(std::mem::offset_of!(DarwinFile, magic) == 152);

unsafe impl Send for DarwinFile {}
unsafe impl Sync for DarwinFile {}

mod glibc {
    use std::ffi::{c_char, c_int, c_long, c_void, VaList};
    extern "C" {
        pub static mut stdin: *mut c_void;
        pub static mut stdout: *mut c_void;
        pub static mut stderr: *mut c_void;
        pub fn fopen(path: *const c_char, mode: *const c_char) -> *mut c_void;
        pub fn fdopen(fd: c_int, mode: *const c_char) -> *mut c_void;
        pub fn freopen(path: *const c_char, mode: *const c_char, stream: *mut c_void) -> *mut c_void;
        pub fn tmpfile() -> *mut c_void;
        pub fn popen(cmd: *const c_char, mode: *const c_char) -> *mut c_void;
        pub fn fmemopen(buf: *mut c_void, size: usize, mode: *const c_char) -> *mut c_void;
        pub fn open_memstream(ptr: *mut *mut c_char, sizeloc: *mut usize) -> *mut c_void;
        pub fn fclose(fp: *mut c_void) -> c_int;
        pub fn pclose(fp: *mut c_void) -> c_int;
        pub fn fread(ptr: *mut c_void, size: usize, nmemb: usize, fp: *mut c_void) -> usize;
        pub fn fwrite(ptr: *const c_void, size: usize, nmemb: usize, fp: *mut c_void) -> usize;
        pub fn fgetc(fp: *mut c_void) -> c_int;
        pub fn fgets(s: *mut c_char, size: c_int, fp: *mut c_void) -> *mut c_char;
        pub fn fputc(c: c_int, fp: *mut c_void) -> c_int;
        pub fn fputs(s: *const c_char, fp: *mut c_void) -> c_int;
        pub fn ungetc(c: c_int, fp: *mut c_void) -> c_int;
        pub fn fgetwc(fp: *mut c_void) -> u32;
        pub fn fputwc(wc: u32, fp: *mut c_void) -> u32;
        pub fn ungetwc(wc: u32, fp: *mut c_void) -> u32;
        pub fn fgetws(ws: *mut u32, n: c_int, fp: *mut c_void) -> *mut u32;
        pub fn fputws(ws: *const u32, fp: *mut c_void) -> c_int;
        pub fn fwide(fp: *mut c_void, mode: c_int) -> c_int;
        pub fn fflush(fp: *mut c_void) -> c_int;
        pub fn fseek(fp: *mut c_void, offset: c_long, whence: c_int) -> c_int;
        pub fn fseeko(fp: *mut c_void, offset: i64, whence: c_int) -> c_int;
        pub fn ftell(fp: *mut c_void) -> c_long;
        pub fn ftello(fp: *mut c_void) -> i64;
        pub fn fgetpos(fp: *mut c_void, pos: *mut c_void) -> c_int;
        pub fn fsetpos(fp: *mut c_void, pos: *const c_void) -> c_int;
        pub fn rewind(fp: *mut c_void);
        pub fn feof(fp: *mut c_void) -> c_int;
        pub fn ferror(fp: *mut c_void) -> c_int;
        pub fn clearerr(fp: *mut c_void);
        pub fn fileno(fp: *mut c_void) -> c_int;
        pub fn flockfile(fp: *mut c_void);
        pub fn ftrylockfile(fp: *mut c_void) -> c_int;
        pub fn funlockfile(fp: *mut c_void);
        pub fn setvbuf(fp: *mut c_void, buf: *mut c_char, mode: c_int, size: usize) -> c_int;
        pub fn setbuf(fp: *mut c_void, buf: *mut c_char);
        pub fn setbuffer(fp: *mut c_void, buf: *mut c_char, size: usize);
        pub fn setlinebuf(fp: *mut c_void);
        pub fn vfprintf(fp: *mut c_void, fmt: *const c_char, ap: VaList) -> c_int;
        pub fn vfscanf(fp: *mut c_void, fmt: *const c_char, ap: VaList) -> c_int;
        pub fn getline(lineptr: *mut *mut c_char, n: *mut usize, fp: *mut c_void) -> isize;
        pub fn getdelim(lineptr: *mut *mut c_char, n: *mut usize, delim: c_int, fp: *mut c_void) -> isize;
        pub fn __fpurge(fp: *mut c_void);
    }
}

#[inline]
fn is_darwin_file(fp: *mut c_void) -> bool {
    if (fp as usize) < 0x1000 || (fp as usize) & 7 != 0 {
        return false;
    }
    unsafe { (*(fp as *const DarwinFile)).magic == DARWIN_FILE_MAGIC }
}

/// Unwrap a `DarwinFile*` into its underlying Linux glibc `FILE*`.
/// Passes raw glibc `FILE*` or `NULL` through untouched.
#[inline]
pub fn unwrap_file(fp: *mut c_void) -> *mut c_void {
    if is_darwin_file(fp) {
        unsafe { (*(fp as *const DarwinFile)).real }
    } else {
        fp
    }
}

/// Sync Darwin `_r`, `_w`, `_flags` (`__SEOF`/`__SERR`), and `_file` from glibc `FILE*`.
#[inline]
pub fn sync_file(fp: *mut c_void) {
    if !is_darwin_file(fp) {
        return;
    }
    unsafe {
        let df = &mut *(fp as *mut DarwinFile);
        df.p = std::ptr::null_mut();
        df.r = 0;
        df.w = 0;
        if !df.real.is_null() {
            let mut fl = DARWIN_SRW;
            if glibc::feof(df.real) != 0 {
                fl |= DARWIN_SEOF;
            }
            if glibc::ferror(df.real) != 0 {
                fl |= DARWIN_SERR;
            }
            df.flags = fl;
            df.file = glibc::fileno(df.real) as i16;
        }
    }
}

fn make_darwin_file(real: *mut c_void, owned: bool) -> *mut c_void {
    if real.is_null() {
        return std::ptr::null_mut();
    }
    let fd = unsafe { glibc::fileno(real) } as i16;
    let b = Box::new(DarwinFile {
        p: std::ptr::null_mut(),
        r: 0,
        w: 0,
        flags: DARWIN_SRW,
        file: fd,
        _pad0: 0,
        bf: SBuf { base: std::ptr::null_mut(), size: 0, _pad: 0 },
        lbfsize: 0,
        _pad1: 0,
        cookie: std::ptr::null_mut(),
        close: std::ptr::null_mut(),
        read: std::ptr::null_mut(),
        seek: std::ptr::null_mut(),
        write: std::ptr::null_mut(),
        ub: SBuf { base: std::ptr::null_mut(), size: 0, _pad: 0 },
        extra: std::ptr::null_mut(),
        ur: 0,
        ubuf: [0; 3],
        nbuf: [0; 1],
        lb: SBuf { base: std::ptr::null_mut(), size: 0, _pad: 0 },
        blksize: 0,
        _pad2: 0,
        offset: 0,
        magic: DARWIN_FILE_MAGIC,
        real,
        owned: u8::from(owned),
        _pad3: [0; 7],
    });
    Box::into_raw(b) as *mut c_void
}

/// Wrap a newly opened glibc `FILE*` in an owned `DarwinFile`.
pub fn wrap_file(real: *mut c_void) -> *mut c_void {
    make_darwin_file(real, true)
}

static STDIN_SLOT: AtomicPtr<c_void> = AtomicPtr::new(std::ptr::null_mut());
static STDOUT_SLOT: AtomicPtr<c_void> = AtomicPtr::new(std::ptr::null_mut());
static STDERR_SLOT: AtomicPtr<c_void> = AtomicPtr::new(std::ptr::null_mut());
static STD_INIT: OnceLock<()> = OnceLock::new();

fn ensure_std_streams() {
    STD_INIT.get_or_init(|| unsafe {
        STDIN_SLOT.store(make_darwin_file(glibc::stdin, false), Ordering::Release);
        STDOUT_SLOT.store(make_darwin_file(glibc::stdout, false), Ordering::Release);
        STDERR_SLOT.store(make_darwin_file(glibc::stderr, false), Ordering::Release);
    });
}

/// Address of Darwin `FILE *__stdinp` variable.
pub fn stdinp_ptr() -> u64 {
    ensure_std_streams();
    &STDIN_SLOT as *const AtomicPtr<c_void> as u64
}

/// Address of Darwin `FILE *__stdoutp` variable.
pub fn stdoutp_ptr() -> u64 {
    ensure_std_streams();
    &STDOUT_SLOT as *const AtomicPtr<c_void> as u64
}

/// Address of Darwin `FILE *__stderrp` variable.
pub fn stderrp_ptr() -> u64 {
    ensure_std_streams();
    &STDERR_SLOT as *const AtomicPtr<c_void> as u64
}

#[inline]
fn capture_if_neg(r: c_int) -> c_int {
    if r < 0 { abi::capture_errno(); }
    r
}

extern "C" fn w_fopen(path: *const c_char, mode: *const c_char) -> *mut c_void {
    let r = unsafe { glibc::fopen(path, mode) };
    if r.is_null() { abi::capture_errno(); }
    wrap_file(r)
}

extern "C" fn w_fdopen(fd: c_int, mode: *const c_char) -> *mut c_void {
    let r = unsafe { glibc::fdopen(fd, mode) };
    if r.is_null() { abi::capture_errno(); }
    wrap_file(r)
}

extern "C" fn w_freopen(path: *const c_char, mode: *const c_char, fp: *mut c_void) -> *mut c_void {
    let real = unwrap_file(fp);
    let r = unsafe { glibc::freopen(path, mode, real) };
    if r.is_null() {
        abi::capture_errno();
        return std::ptr::null_mut();
    }
    if is_darwin_file(fp) {
        unsafe { (*(fp as *mut DarwinFile)).real = r; }
        sync_file(fp);
        fp
    } else {
        wrap_file(r)
    }
}

extern "C" fn w_tmpfile() -> *mut c_void {
    let r = unsafe { glibc::tmpfile() };
    if r.is_null() { abi::capture_errno(); }
    wrap_file(r)
}

extern "C" fn w_popen(cmd: *const c_char, mode: *const c_char) -> *mut c_void {
    let r = unsafe { glibc::popen(cmd, mode) };
    if r.is_null() { abi::capture_errno(); }
    wrap_file(r)
}

extern "C" fn w_fmemopen(buf: *mut c_void, size: usize, mode: *const c_char) -> *mut c_void {
    let r = unsafe { glibc::fmemopen(buf, size, mode) };
    if r.is_null() { abi::capture_errno(); }
    wrap_file(r)
}

extern "C" fn w_open_memstream(ptr: *mut *mut c_char, sizeloc: *mut usize) -> *mut c_void {
    let r = unsafe { glibc::open_memstream(ptr, sizeloc) };
    if r.is_null() { abi::capture_errno(); }
    wrap_file(r)
}

fn close_darwin(fp: *mut c_void, is_pipe: bool) -> c_int {
    if fp.is_null() {
        return -1;
    }
    let wrapped = is_darwin_file(fp);
    let real = if wrapped {
        unsafe { (*(fp as *const DarwinFile)).real }
    } else {
        fp
    };
    let r = unsafe {
        if is_pipe { glibc::pclose(real) } else { glibc::fclose(real) }
    };
    if r != 0 {
        abi::capture_errno();
    }
    if wrapped {
        unsafe {
            let df = &mut *(fp as *mut DarwinFile);
            if df.owned != 0 {
                df.magic = 0;
                df.real = std::ptr::null_mut();
                drop(Box::from_raw(fp as *mut DarwinFile));
            } else {
                df.real = std::ptr::null_mut();
            }
        }
    }
    r
}

extern "C" fn w_fclose(fp: *mut c_void) -> c_int { close_darwin(fp, false) }
extern "C" fn w_pclose(fp: *mut c_void) -> c_int { close_darwin(fp, true) }

extern "C" fn w_fread(ptr: *mut c_void, size: usize, nmemb: usize, fp: *mut c_void) -> usize {
    let r = unsafe { glibc::fread(ptr, size, nmemb, unwrap_file(fp)) };
    sync_file(fp);
    r
}

extern "C" fn w_fwrite(ptr: *const c_void, size: usize, nmemb: usize, fp: *mut c_void) -> usize {
    let r = unsafe { glibc::fwrite(ptr, size, nmemb, unwrap_file(fp)) };
    sync_file(fp);
    r
}

extern "C" fn w_fgetc(fp: *mut c_void) -> c_int {
    let r = unsafe { glibc::fgetc(unwrap_file(fp)) };
    sync_file(fp);
    r
}

extern "C" fn w_srget(fp: *mut c_void) -> c_int {
    let r = unsafe { glibc::fgetc(unwrap_file(fp)) };
    sync_file(fp);
    r
}

extern "C" fn w_fgets(s: *mut c_char, size: c_int, fp: *mut c_void) -> *mut c_char {
    let r = unsafe { glibc::fgets(s, size, unwrap_file(fp)) };
    sync_file(fp);
    r
}

extern "C" fn w_fgetln(fp: *mut c_void, len: *mut usize) -> *mut c_char {
    static BUF: Mutex<Vec<u8>> = Mutex::new(Vec::new());
    let real = unwrap_file(fp);
    let mut buf = BUF.lock().unwrap_or_else(|e| e.into_inner());
    buf.clear();
    loop {
        let c = unsafe { glibc::fgetc(real) };
        if c < 0 { break; }
        buf.push(c as u8);
        if c == b'\n' as i32 { break; }
    }
    sync_file(fp);
    if buf.is_empty() { return std::ptr::null_mut(); }
    if !len.is_null() { unsafe { *len = buf.len() }; }
    buf.as_mut_ptr() as *mut c_char
}

extern "C" fn w_fputc(c: c_int, fp: *mut c_void) -> c_int {
    let r = unsafe { glibc::fputc(c, unwrap_file(fp)) };
    sync_file(fp);
    r
}

extern "C" fn w_swbuf(c: c_int, fp: *mut c_void) -> c_int {
    let r = unsafe { glibc::fputc(c, unwrap_file(fp)) };
    sync_file(fp);
    r
}

extern "C" fn w_fputs(s: *const c_char, fp: *mut c_void) -> c_int {
    let r = unsafe { glibc::fputs(s, unwrap_file(fp)) };
    sync_file(fp);
    r
}

extern "C" fn w_ungetc(c: c_int, fp: *mut c_void) -> c_int {
    let r = unsafe { glibc::ungetc(c, unwrap_file(fp)) };
    sync_file(fp);
    r
}

extern "C" fn w_fgetwc(fp: *mut c_void) -> u32 {
    let r = unsafe { glibc::fgetwc(unwrap_file(fp)) };
    sync_file(fp);
    r
}

extern "C" fn w_fputwc(wc: u32, fp: *mut c_void) -> u32 {
    let r = unsafe { glibc::fputwc(wc, unwrap_file(fp)) };
    sync_file(fp);
    r
}

extern "C" fn w_ungetwc(wc: u32, fp: *mut c_void) -> u32 {
    let r = unsafe { glibc::ungetwc(wc, unwrap_file(fp)) };
    sync_file(fp);
    r
}

extern "C" fn w_fgetws(ws: *mut u32, n: c_int, fp: *mut c_void) -> *mut u32 {
    let r = unsafe { glibc::fgetws(ws, n, unwrap_file(fp)) };
    sync_file(fp);
    r
}

extern "C" fn w_fputws(ws: *const u32, fp: *mut c_void) -> c_int {
    let r = unsafe { glibc::fputws(ws, unwrap_file(fp)) };
    sync_file(fp);
    r
}

extern "C" fn w_fwide(fp: *mut c_void, mode: c_int) -> c_int {
    unsafe { glibc::fwide(unwrap_file(fp), mode) }
}

extern "C" fn w_fflush(fp: *mut c_void) -> c_int {
    let r = capture_if_neg(unsafe { glibc::fflush(unwrap_file(fp)) });
    sync_file(fp);
    r
}

extern "C" fn w_fseek(fp: *mut c_void, offset: i64, whence: c_int) -> c_int {
    let r = capture_if_neg(unsafe { glibc::fseek(unwrap_file(fp), offset, whence) });
    sync_file(fp);
    r
}

extern "C" fn w_fseeko(fp: *mut c_void, offset: i64, whence: c_int) -> c_int {
    let r = capture_if_neg(unsafe { glibc::fseeko(unwrap_file(fp), offset, whence) });
    sync_file(fp);
    r
}

extern "C" fn w_ftell(fp: *mut c_void) -> i64 {
    let r = unsafe { glibc::ftell(unwrap_file(fp)) };
    if r < 0 { abi::capture_errno(); }
    r
}

extern "C" fn w_ftello(fp: *mut c_void) -> i64 {
    let r = unsafe { glibc::ftello(unwrap_file(fp)) };
    if r < 0 { abi::capture_errno(); }
    r
}

extern "C" fn w_fgetpos(fp: *mut c_void, pos: *mut c_void) -> c_int {
    capture_if_neg(unsafe { glibc::fgetpos(unwrap_file(fp), pos) })
}

extern "C" fn w_fsetpos(fp: *mut c_void, pos: *const c_void) -> c_int {
    let r = capture_if_neg(unsafe { glibc::fsetpos(unwrap_file(fp), pos) });
    sync_file(fp);
    r
}

extern "C" fn w_rewind(fp: *mut c_void) {
    unsafe { glibc::rewind(unwrap_file(fp)) };
    sync_file(fp);
}

extern "C" fn w_feof(fp: *mut c_void) -> c_int {
    let r = unsafe { glibc::feof(unwrap_file(fp)) };
    sync_file(fp);
    r
}

extern "C" fn w_ferror(fp: *mut c_void) -> c_int {
    let r = unsafe { glibc::ferror(unwrap_file(fp)) };
    sync_file(fp);
    r
}

extern "C" fn w_clearerr(fp: *mut c_void) {
    unsafe { glibc::clearerr(unwrap_file(fp)) };
    sync_file(fp);
}

extern "C" fn w_fileno(fp: *mut c_void) -> c_int {
    capture_if_neg(unsafe { glibc::fileno(unwrap_file(fp)) })
}

extern "C" fn w_flockfile(fp: *mut c_void) {
    unsafe { glibc::flockfile(unwrap_file(fp)) };
}

extern "C" fn w_ftrylockfile(fp: *mut c_void) -> c_int {
    unsafe { glibc::ftrylockfile(unwrap_file(fp)) }
}

extern "C" fn w_funlockfile(fp: *mut c_void) {
    unsafe { glibc::funlockfile(unwrap_file(fp)) };
}

extern "C" fn w_setvbuf(fp: *mut c_void, buf: *mut c_char, mode: c_int, size: usize) -> c_int {
    unsafe { glibc::setvbuf(unwrap_file(fp), buf, mode, size) }
}

extern "C" fn w_setbuf(fp: *mut c_void, buf: *mut c_char) {
    unsafe { glibc::setbuf(unwrap_file(fp), buf) };
}

extern "C" fn w_setbuffer(fp: *mut c_void, buf: *mut c_char, size: usize) {
    unsafe { glibc::setbuffer(unwrap_file(fp), buf, size) };
}

extern "C" fn w_setlinebuf(fp: *mut c_void) {
    unsafe { glibc::setlinebuf(unwrap_file(fp)) };
}

extern "C" fn w_fpurge(fp: *mut c_void) -> c_int {
    unsafe { glibc::__fpurge(unwrap_file(fp)) };
    sync_file(fp);
    0
}

unsafe extern "C" fn w_fprintf(fp: *mut c_void, fmt: *const c_char, args: ...) -> c_int {
    let r = unsafe { glibc::vfprintf(unwrap_file(fp), fmt, args) };
    sync_file(fp);
    r
}

unsafe extern "C" fn w_vfprintf(fp: *mut c_void, fmt: *const c_char, ap: VaList) -> c_int {
    let r = unsafe { glibc::vfprintf(unwrap_file(fp), fmt, ap) };
    sync_file(fp);
    r
}

unsafe extern "C" fn w_fprintf_l(fp: *mut c_void, _loc: *mut c_void, fmt: *const c_char, args: ...) -> c_int {
    let r = unsafe { glibc::vfprintf(unwrap_file(fp), fmt, args) };
    sync_file(fp);
    r
}

unsafe extern "C" fn w_fscanf(fp: *mut c_void, fmt: *const c_char, args: ...) -> c_int {
    let r = unsafe { glibc::vfscanf(unwrap_file(fp), fmt, args) };
    sync_file(fp);
    r
}

unsafe extern "C" fn w_vfscanf(fp: *mut c_void, fmt: *const c_char, ap: VaList) -> c_int {
    let r = unsafe { glibc::vfscanf(unwrap_file(fp), fmt, ap) };
    sync_file(fp);
    r
}

unsafe extern "C" fn w_fscanf_l(fp: *mut c_void, _loc: *mut c_void, fmt: *const c_char, args: ...) -> c_int {
    let r = unsafe { glibc::vfscanf(unwrap_file(fp), fmt, args) };
    sync_file(fp);
    r
}

extern "C" fn w_getline(lineptr: *mut *mut c_char, n: *mut usize, fp: *mut c_void) -> isize {
    let r = unsafe { glibc::getline(lineptr, n, unwrap_file(fp)) };
    sync_file(fp);
    r
}

extern "C" fn w_getdelim(lineptr: *mut *mut c_char, n: *mut usize, delim: c_int, fp: *mut c_void) -> isize {
    let r = unsafe { glibc::getdelim(lineptr, n, delim, unwrap_file(fp)) };
    sync_file(fp);
    r
}

#[inline]
fn fp(p: *const ()) -> u64 { p as u64 }

pub fn resolve(name: &str) -> Option<u64> {
    let a = match name {
        "___stdinp" => stdinp_ptr(),
        "___stdoutp" => stdoutp_ptr(),
        "___stderrp" => stderrp_ptr(),
        "___srget" => fp(w_srget as *const ()),
        "___swbuf" => fp(w_swbuf as *const ()),
        "_fopen" | "_fopen$DARWIN_EXTSN" => fp(w_fopen as *const ()),
        "_fdopen" | "_fdopen$DARWIN_EXTSN" => fp(w_fdopen as *const ()),
        "_freopen" | "_freopen$DARWIN_EXTSN" => fp(w_freopen as *const ()),
        "_tmpfile" => fp(w_tmpfile as *const ()),
        "_popen" => fp(w_popen as *const ()),
        "_fmemopen" => fp(w_fmemopen as *const ()),
        "_open_memstream" => fp(w_open_memstream as *const ()),
        "_fclose" => fp(w_fclose as *const ()),
        "_pclose" => fp(w_pclose as *const ()),
        "_fread" => fp(w_fread as *const ()),
        "_fwrite" => fp(w_fwrite as *const ()),
        "_fgetc" | "_getc" | "_getc_unlocked" => fp(w_fgetc as *const ()),
        "_fgets" => fp(w_fgets as *const ()),
        "_fgetln" => fp(w_fgetln as *const ()),
        "_fputc" | "_putc" | "_putc_unlocked" => fp(w_fputc as *const ()),
        "_fputs" => fp(w_fputs as *const ()),
        "_ungetc" => fp(w_ungetc as *const ()),
        "_fgetwc" | "_getwc" => fp(w_fgetwc as *const ()),
        "_fputwc" | "_putwc" => fp(w_fputwc as *const ()),
        "_ungetwc" => fp(w_ungetwc as *const ()),
        "_fgetws" => fp(w_fgetws as *const ()),
        "_fputws" => fp(w_fputws as *const ()),
        "_fwide" => fp(w_fwide as *const ()),
        "_fflush" => fp(w_fflush as *const ()),
        "_fseek" => fp(w_fseek as *const ()),
        "_fseeko" => fp(w_fseeko as *const ()),
        "_ftell" => fp(w_ftell as *const ()),
        "_ftello" => fp(w_ftello as *const ()),
        "_fgetpos" => fp(w_fgetpos as *const ()),
        "_fsetpos" => fp(w_fsetpos as *const ()),
        "_rewind" => fp(w_rewind as *const ()),
        "_feof" => fp(w_feof as *const ()),
        "_ferror" => fp(w_ferror as *const ()),
        "_clearerr" => fp(w_clearerr as *const ()),
        "_fileno" => fp(w_fileno as *const ()),
        "_flockfile" => fp(w_flockfile as *const ()),
        "_ftrylockfile" => fp(w_ftrylockfile as *const ()),
        "_funlockfile" => fp(w_funlockfile as *const ()),
        "_setvbuf" => fp(w_setvbuf as *const ()),
        "_setbuf" => fp(w_setbuf as *const ()),
        "_setbuffer" => fp(w_setbuffer as *const ()),
        "_setlinebuf" => fp(w_setlinebuf as *const ()),
        "_fpurge" => fp(w_fpurge as *const ()),
        "_fprintf" => fp(w_fprintf as *const ()),
        "_vfprintf" => fp(w_vfprintf as *const ()),
        "_fprintf_l" => fp(w_fprintf_l as *const ()),
        "_fscanf" => fp(w_fscanf as *const ()),
        "_vfscanf" => fp(w_vfscanf as *const ()),
        "_fscanf_l" => fp(w_fscanf_l as *const ()),
        "_getline" => fp(w_getline as *const ()),
        "_getdelim" => fp(w_getdelim as *const ()),
        _ => return None,
    };
    Some(a)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inline_darwin_getc_and_putc_roundtrip() {
        let f = w_tmpfile();
        assert!(!f.is_null());
        assert!(is_darwin_file(f));

        // Simulate macOS inline putc_unlocked macro: (--fp->_w < 0 ? __swbuf(c, fp) : ...)
        let msg = b"hello\nworld";
        for &b in msg {
            let df = unsafe { &mut *(f as *mut DarwinFile) };
            df.w -= 1;
            let res = if df.w < 0 {
                w_swbuf(b as i32, f)
            } else {
                panic!("_w must never allow inline buffer write on DarwinFile")
            };
            assert_eq!(res, b as i32);
        }
        w_rewind(f);

        // Simulate macOS inline getc_unlocked macro (CPython __Py_UniversalNewlineFgetsWithSize):
        let mut out = Vec::new();
        loop {
            let df = unsafe { &mut *(f as *mut DarwinFile) };
            df.r -= 1;
            let c = if df.r < 0 {
                w_srget(f)
            } else {
                panic!("_r must never allow inline buffer read on DarwinFile")
            };
            if c < 0 { break; }
            out.push(c as u8);
        }
        assert_eq!(out, msg);
        assert_ne!(unsafe { (*(f as *const DarwinFile)).flags } & DARWIN_SEOF, 0);
        assert_eq!(w_fclose(f), 0);
    }

    #[test]
    fn std_streams_are_wrapped_darwin_files() {
        let out_fp = unsafe { *(stdoutp_ptr() as *const *mut c_void) };
        let err_fp = unsafe { *(stderrp_ptr() as *const *mut c_void) };
        assert!(is_darwin_file(out_fp));
        assert!(is_darwin_file(err_fp));
        assert_eq!(w_fileno(out_fp), 1);
        assert_eq!(w_fileno(err_fp), 2);
    }
}
