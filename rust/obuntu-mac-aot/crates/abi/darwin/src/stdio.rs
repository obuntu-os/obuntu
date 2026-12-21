//! Darwin `<stdio.h>` `struct __sFILE` (152 bytes) ABI bridge onto Linux glibc `FILE*`.
//!
//! Keeps `_p = NULL`, `_r = 0`, `_w = 0` so macOS inline `getc`/`putc` macros route cleanly
//! through `___srget`/`___swbuf` into glibc, while `_flags` (`__SEOF`/`__SERR`) and `_file`
//! stay synced for inline `feof`/`ferror`/`fileno`.

use std::ffi::{c_char, c_int, c_long, c_void};
use std::sync::atomic::{AtomicPtr, Ordering};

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

#[repr(C)]
pub struct DarwinFile {
    p: *mut u8,          // +0
    r: i32,              // +8
    w: i32,              // +12
    flags: i16,          // +16
    file: i16,           // +18
    _pad0: i32,          // +20
    bf: SBuf,            // +24
    lbfsize: i32,        // +40
    _pad1: i32,          // +44
    cookie: *mut c_void, // +48
    close: *mut c_void,  // +56
    read: *mut c_void,   // +64
    seek: *mut c_void,   // +72
    write: *mut c_void,  // +80
    ub: SBuf,            // +88
    extra: *mut c_void,  // +104
    ur: i32,             // +112
    ubuf: [u8; 3],       // +116
    nbuf: [u8; 1],       // +119
    lb: SBuf,            // +120
    blksize: i32,        // +136
    _pad2: i32,          // +140
    offset: i64,         // +144
    // Obuntu glibc trailer (+152)
    magic: u64,
    real: *mut c_void,
    owned: u8,
    _pad3: [u8; 7],
}

const _: () = assert!(std::mem::offset_of!(DarwinFile, magic) == 152);

mod glibc {
    use std::ffi::{c_char, c_int, c_long, c_void};
    extern "C" {
        pub static mut stdin: *mut c_void;
        pub static mut stdout: *mut c_void;
        pub static mut stderr: *mut c_void;
        pub fn fopen(path: *const c_char, mode: *const c_char) -> *mut c_void;
        pub fn fdopen(fd: c_int, mode: *const c_char) -> *mut c_void;
        pub fn fclose(fp: *mut c_void) -> c_int;
        pub fn fread(ptr: *mut c_void, size: usize, nmemb: usize, fp: *mut c_void) -> usize;
        pub fn fwrite(ptr: *const c_void, size: usize, nmemb: usize, fp: *mut c_void) -> usize;
        pub fn fgetc(fp: *mut c_void) -> c_int;
        pub fn fgets(s: *mut c_char, n: c_int, fp: *mut c_void) -> *mut c_char;
        pub fn ungetc(c: c_int, fp: *mut c_void) -> c_int;
        pub fn fputc(c: c_int, fp: *mut c_void) -> c_int;
        pub fn fputs(s: *const c_char, fp: *mut c_void) -> c_int;
        pub fn puts(s: *const c_char) -> c_int;
        pub fn fflush(fp: *mut c_void) -> c_int;
        pub fn fseek(fp: *mut c_void, offset: c_long, whence: c_int) -> c_int;
        pub fn ftell(fp: *mut c_void) -> c_long;
        pub fn fseeko(fp: *mut c_void, offset: i64, whence: c_int) -> c_int;
        pub fn ftello(fp: *mut c_void) -> i64;
        pub fn feof(fp: *mut c_void) -> c_int;
        pub fn ferror(fp: *mut c_void) -> c_int;
        pub fn clearerr(fp: *mut c_void);
        pub fn fileno(fp: *mut c_void) -> c_int;
        pub fn vfprintf(fp: *mut c_void, fmt: *const c_char, ap: *mut c_void) -> c_int;
    }
}

static DARWIN_STDIN: AtomicPtr<DarwinFile> = AtomicPtr::new(std::ptr::null_mut());
static DARWIN_STDOUT: AtomicPtr<DarwinFile> = AtomicPtr::new(std::ptr::null_mut());
static DARWIN_STDERR: AtomicPtr<DarwinFile> = AtomicPtr::new(std::ptr::null_mut());

/// Darwin global `FILE* __stdinp / __stdoutp / __stderrp` pointer slots for GOT data bindings.
pub static mut DARWIN_STDIN_SLOT: *mut c_void = std::ptr::null_mut();
pub static mut DARWIN_STDOUT_SLOT: *mut c_void = std::ptr::null_mut();
pub static mut DARWIN_STDERR_SLOT: *mut c_void = std::ptr::null_mut();

pub fn init_std_streams() {
    unsafe {
        DARWIN_STDIN_SLOT = stdinp_ptr();
        DARWIN_STDOUT_SLOT = stdoutp_ptr();
        DARWIN_STDERR_SLOT = stderrp_ptr();
    }
}

// Lossless variadic `fprintf(DarwinFile*, fmt, ...)` shim: unwraps `rdi` in 4 instructions
// without disturbing `rsi..r9`, `xmm0..xmm7`, `al`, or stack varargs, then tail-jumps to glibc `fprintf`.
#[cfg(target_arch = "x86_64")]
std::arch::global_asm!(
    ".globl obuntu_darwin_fprintf",
    ".type obuntu_darwin_fprintf, @function",
    "obuntu_darwin_fprintf:",
    "cmp rdi, 0x1000",
    "jb 2f",
    "test dil, 7",
    "jnz 2f",
    "movabs r11, 0x4441525746494c45",
    "cmp qword ptr [rdi + 152], r11",
    "jne 2f",
    "mov rdi, qword ptr [rdi + 160]",
    "2:",
    "jmp fprintf@PLT",
);

extern "C" {
    pub fn obuntu_darwin_fprintf(fp: *mut c_void, fmt: *const c_char, ...) -> c_int;
}

pub extern "C" fn darwin_fgets(s: *mut c_char, n: c_int, fp: *mut c_void) -> *mut c_char {
    let r = unsafe { glibc::fgets(s, n, unwrap_file(fp)) };
    sync_file(fp);
    r
}

pub extern "C" fn darwin_ungetc(c: c_int, fp: *mut c_void) -> c_int {
    let r = unsafe { glibc::ungetc(c, unwrap_file(fp)) };
    sync_file(fp);
    r
}

pub(crate) fn wrap_file(real: *mut c_void, owned: bool) -> *mut DarwinFile {
    if real.is_null() {
        return std::ptr::null_mut();
    }
    let fd = unsafe { glibc::fileno(real) };
    let boxed = Box::new(DarwinFile {
        p: std::ptr::null_mut(),
        r: 0,
        w: 0,
        flags: DARWIN_SRW,
        file: fd as i16,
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
        blksize: 4096,
        _pad2: 0,
        offset: 0,
        magic: DARWIN_FILE_MAGIC,
        real,
        owned: owned as u8,
        _pad3: [0; 7],
    });
    Box::into_raw(boxed)
}

#[inline]
fn is_darwin_file(fp: *mut c_void) -> bool {
    let addr = fp as usize;
    addr >= 0x1000 && (addr & 7) == 0 && unsafe { (*(fp as *const DarwinFile)).magic == DARWIN_FILE_MAGIC }
}

#[inline]
pub fn unwrap_file(fp: *mut c_void) -> *mut c_void {
    if is_darwin_file(fp) {
        unsafe { (*(fp as *const DarwinFile)).real }
    } else {
        fp
    }
}

#[inline]
pub(crate) fn sync_file(fp: *mut c_void) {
    if !is_darwin_file(fp) {
        return;
    }
    unsafe {
        let df = &mut *(fp as *mut DarwinFile);
        df.p = std::ptr::null_mut();
        df.r = 0;
        df.w = 0;
        let mut flags = DARWIN_SRW;
        if glibc::feof(df.real) != 0 {
            flags |= DARWIN_SEOF;
        }
        if glibc::ferror(df.real) != 0 {
            flags |= DARWIN_SERR;
        }
        df.flags = flags;
        df.file = glibc::fileno(df.real) as i16;
    }
}

fn ensure_std_slot(slot: &AtomicPtr<DarwinFile>, real: *mut c_void) -> *mut DarwinFile {
    let p = slot.load(Ordering::Acquire);
    if !p.is_null() {
        return p;
    }
    let wrapped = wrap_file(real, false);
    match slot.compare_exchange(std::ptr::null_mut(), wrapped, Ordering::AcqRel, Ordering::Acquire) {
        Ok(_) => wrapped,
        Err(existing) => {
            unsafe { drop(Box::from_raw(wrapped)); }
            existing
        }
    }
}

pub fn stdinp_ptr() -> *mut c_void {
    ensure_std_slot(&DARWIN_STDIN, unsafe { glibc::stdin }) as *mut c_void
}
pub fn stdoutp_ptr() -> *mut c_void {
    ensure_std_slot(&DARWIN_STDOUT, unsafe { glibc::stdout }) as *mut c_void
}
pub fn stderrp_ptr() -> *mut c_void {
    ensure_std_slot(&DARWIN_STDERR, unsafe { glibc::stderr }) as *mut c_void
}

pub extern "C" fn darwin_fopen(path: *const c_char, mode: *const c_char) -> *mut c_void {
    wrap_file(unsafe { glibc::fopen(path, mode) }, true) as *mut c_void
}

pub extern "C" fn darwin_fdopen(fd: c_int, mode: *const c_char) -> *mut c_void {
    wrap_file(unsafe { glibc::fdopen(fd, mode) }, true) as *mut c_void
}

/// Releases a Darwin `FILE` wrapper (if this layer owns it) and returns the real stream.
pub(crate) fn forget_darwin_file(fp: *mut c_void) -> *mut c_void {
    if !is_darwin_file(fp) {
        return fp;
    }
    let df = unsafe { &mut *(fp as *mut DarwinFile) };
    let real = df.real;
    if df.owned != 0 {
        unsafe { drop(Box::from_raw(fp as *mut DarwinFile)); }
    }
    real
}

pub extern "C" fn darwin_fclose(fp: *mut c_void) -> c_int {
    let real = forget_darwin_file(fp);
    crate::stdio_ext::forget_stream(real);
    unsafe { glibc::fclose(real) }
}

pub extern "C" fn darwin_fread(ptr: *mut c_void, size: usize, nmemb: usize, fp: *mut c_void) -> usize {
    let r = unsafe { glibc::fread(ptr, size, nmemb, unwrap_file(fp)) };
    sync_file(fp);
    r
}

pub extern "C" fn darwin_fwrite(ptr: *const c_void, size: usize, nmemb: usize, fp: *mut c_void) -> usize {
    let r = unsafe { glibc::fwrite(ptr, size, nmemb, unwrap_file(fp)) };
    sync_file(fp);
    r
}

pub extern "C" fn darwin_srget(fp: *mut c_void) -> c_int {
    let r = unsafe { glibc::fgetc(unwrap_file(fp)) };
    sync_file(fp);
    r
}

pub extern "C" fn darwin_swbuf(c: c_int, fp: *mut c_void) -> c_int {
    let r = unsafe { glibc::fputc(c, unwrap_file(fp)) };
    sync_file(fp);
    r
}

pub extern "C" fn darwin_fputs(s: *const c_char, fp: *mut c_void) -> c_int {
    let r = unsafe { glibc::fputs(s, unwrap_file(fp)) };
    sync_file(fp);
    r
}

pub extern "C" fn darwin_puts(s: *const c_char) -> c_int {
    unsafe { glibc::puts(s) }
}

pub extern "C" fn darwin_fflush(fp: *mut c_void) -> c_int {
    let r = unsafe { glibc::fflush(if fp.is_null() { std::ptr::null_mut() } else { unwrap_file(fp) }) };
    if !fp.is_null() {
        sync_file(fp);
    }
    r
}

pub extern "C" fn darwin_fseek(fp: *mut c_void, offset: c_long, whence: c_int) -> c_int {
    let r = unsafe { glibc::fseek(unwrap_file(fp), offset, whence) };
    sync_file(fp);
    r
}

pub extern "C" fn darwin_ftell(fp: *mut c_void) -> c_long {
    unsafe { glibc::ftell(unwrap_file(fp)) }
}

pub extern "C" fn darwin_rewind(fp: *mut c_void) {
    let real = unwrap_file(fp);
    if !real.is_null() {
        unsafe {
            glibc::fseek(real, 0, 0);
            glibc::clearerr(real);
        }
        sync_file(fp);
    }
}

pub extern "C" fn darwin_fseeko(fp: *mut c_void, offset: i64, whence: c_int) -> c_int {
    let r = unsafe { glibc::fseeko(unwrap_file(fp), offset, whence) };
    sync_file(fp);
    r
}

pub extern "C" fn darwin_ftello(fp: *mut c_void) -> i64 {
    unsafe { glibc::ftello(unwrap_file(fp)) }
}

pub extern "C" fn darwin_feof(fp: *mut c_void) -> c_int {
    sync_file(fp);
    unsafe { glibc::feof(unwrap_file(fp)) }
}

pub extern "C" fn darwin_ferror(fp: *mut c_void) -> c_int {
    sync_file(fp);
    unsafe { glibc::ferror(unwrap_file(fp)) }
}

pub extern "C" fn darwin_clearerr(fp: *mut c_void) {
    unsafe { glibc::clearerr(unwrap_file(fp)) };
    sync_file(fp);
}

pub extern "C" fn darwin_fileno(fp: *mut c_void) -> c_int {
    unsafe { glibc::fileno(unwrap_file(fp)) }
}

pub extern "C" fn darwin_vfprintf(fp: *mut c_void, fmt: *const c_char, ap: *mut c_void) -> c_int {
    let r = unsafe { glibc::vfprintf(unwrap_file(fp), fmt, ap) };
    sync_file(fp);
    r
}
