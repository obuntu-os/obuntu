//! Native Linux shared-library decompression (`libz.so.1`, `libbz2.so.1.0`, `liblzma.so.5`, `libzstd.so.1`).
//! Zero pure-Rust codec bloat, C-speed hardware-optimized decompression.

use std::ffi::{c_char, c_int, c_uint, c_ulong, c_void};
use std::sync::OnceLock;

const RTLD_LAZY: c_int = 1;

extern "C" {
    fn dlopen(filename: *const c_char, flags: c_int) -> *mut c_void;
    fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
}

#[repr(C)]
struct ZStream {
    next_in: *const u8,
    avail_in: c_uint,
    total_in: c_ulong,
    next_out: *mut u8,
    avail_out: c_uint,
    total_out: c_ulong,
    msg: *const c_char,
    state: *mut c_void,
    zalloc: *mut c_void,
    zfree: *mut c_void,
    opaque: *mut c_void,
    data_type: c_int,
    adler: c_ulong,
    reserved: c_ulong,
}

struct ZlibFns {
    inflate_init2: extern "C" fn(*mut ZStream, c_int, *const c_char, c_int) -> c_int,
    inflate: extern "C" fn(*mut ZStream, c_int) -> c_int,
    inflate_end: extern "C" fn(*mut ZStream) -> c_int,
    compress2: extern "C" fn(*mut u8, *mut c_ulong, *const u8, c_ulong, c_int) -> c_int,
}

static ZLIB: OnceLock<ZlibFns> = OnceLock::new();

fn zlib() -> &'static ZlibFns {
    ZLIB.get_or_init(|| unsafe {
        let lib = dlopen(b"libz.so.1\0".as_ptr() as *const c_char, RTLD_LAZY);
        assert!(!lib.is_null(), "libz.so.1 required");
        ZlibFns {
            inflate_init2: std::mem::transmute(dlsym(lib, b"inflateInit2_\0".as_ptr() as *const c_char)),
            inflate: std::mem::transmute(dlsym(lib, b"inflate\0".as_ptr() as *const c_char)),
            inflate_end: std::mem::transmute(dlsym(lib, b"inflateEnd\0".as_ptr() as *const c_char)),
            compress2: std::mem::transmute(dlsym(lib, b"compress2\0".as_ptr() as *const c_char)),
        }
    })
}

fn inflate_with_wbits(input: &[u8], window_bits: c_int) -> Result<Vec<u8>, String> {
    let f = zlib();
    let mut zs: ZStream = unsafe { std::mem::zeroed() };
    zs.next_in = input.as_ptr();
    zs.avail_in = input.len() as c_uint;
    let ver = b"1.3\0".as_ptr() as *const c_char;
    let rc = (f.inflate_init2)(&mut zs, window_bits, ver, std::mem::size_of::<ZStream>() as c_int);
    if rc != 0 {
        return Err(format!("zlib inflateInit2 failed: {rc}"));
    }
    let mut out = Vec::with_capacity(input.len().saturating_mul(3).max(4096));
    let mut chunk = [0u8; 32768];
    loop {
        zs.next_out = chunk.as_mut_ptr();
        zs.avail_out = chunk.len() as c_uint;
        let ret = (f.inflate)(&mut zs, 0);
        let produced = chunk.len() - (zs.avail_out as usize);
        if produced > 0 {
            out.extend_from_slice(&chunk[..produced]);
        }
        if ret == 1 {
            // Z_STREAM_END
            break;
        }
        if ret != 0 {
            (f.inflate_end)(&mut zs);
            return Err(format!("zlib inflate failed: {ret}"));
        }
        if produced == 0 && zs.avail_in == 0 {
            break;
        }
    }
    (f.inflate_end)(&mut zs);
    Ok(out)
}

/// Decompress zlib-wrapped stream (e.g., xar TOC, UDIF zlib chunk, HFS+ decmpfs).
pub fn decompress_zlib(input: &[u8]) -> Result<Vec<u8>, String> {
    inflate_with_wbits(input, 15)
}

/// Decompress raw deflate stream (ZIP method 8).
pub fn decompress_raw_deflate(input: &[u8]) -> Result<Vec<u8>, String> {
    inflate_with_wbits(input, -15)
}

/// Decompress gzip stream (`.pkg` gzip Payload, `.gz`).
pub fn decompress_gzip(input: &[u8]) -> Result<Vec<u8>, String> {
    inflate_with_wbits(input, 16 + 15)
}

/// Compress bytes with zlib (useful for generating real test `.dmg`/`.pkg` archives).
pub fn compress_zlib(input: &[u8]) -> Result<Vec<u8>, String> {
    let f = zlib();
    let mut dst_len = (input.len() + input.len() / 100 + 64) as c_ulong;
    let mut dst = vec![0u8; dst_len as usize];
    let rc = (f.compress2)(dst.as_mut_ptr(), &mut dst_len, input.as_ptr(), input.len() as c_ulong, 6);
    if rc != 0 {
        return Err(format!("zlib compress2 failed: {rc}"));
    }
    dst.truncate(dst_len as usize);
    Ok(dst)
}

/// Decompress bzip2 stream via `libbz2.so.1.0` (UDIF bzip2 chunks, `.tar.bz2`).
pub fn decompress_bzip2(input: &[u8]) -> Result<Vec<u8>, String> {
    let lib = unsafe { dlopen(b"libbz2.so.1.0\0".as_ptr() as *const c_char, RTLD_LAZY) };
    if lib.is_null() {
        return Err("libbz2.so.1.0 not found".into());
    }
    let sym = unsafe { dlsym(lib, b"BZ2_bzBuffToBuffDecompress\0".as_ptr() as *const c_char) };
    if sym.is_null() {
        return Err("BZ2_bzBuffToBuffDecompress missing".into());
    }
    let bz2: extern "C" fn(*mut u8, *mut c_uint, *const u8, c_uint, c_int, c_int) -> c_int =
        unsafe { std::mem::transmute(sym) };
    let mut cap = input.len().saturating_mul(6).max(65536);
    for _ in 0..8 {
        let mut out = vec![0u8; cap];
        let mut out_len = cap as c_uint;
        let rc = bz2(out.as_mut_ptr(), &mut out_len, input.as_ptr(), input.len() as c_uint, 0, 0);
        if rc == 0 {
            out.truncate(out_len as usize);
            return Ok(out);
        }
        if rc == -8 {
            // BZ_OUTBUFF_FULL
            cap *= 2;
            continue;
        }
        return Err(format!("bzip2 decompress failed: {rc}"));
    }
    Err("bzip2 output buffer limit exceeded".into())
}

/// Decompress XZ / LZMA2 stream via `liblzma.so.5` (`.pkg` pbzx chunks, UDIF LZMA chunks).
pub fn decompress_xz(input: &[u8]) -> Result<Vec<u8>, String> {
    let lib = unsafe { dlopen(b"liblzma.so.5\0".as_ptr() as *const c_char, RTLD_LAZY) };
    if lib.is_null() {
        return Err("liblzma.so.5 not found".into());
    }
    let sym = unsafe { dlsym(lib, b"lzma_stream_buffer_decode\0".as_ptr() as *const c_char) };
    if sym.is_null() {
        return Err("lzma_stream_buffer_decode missing".into());
    }
    let decode: extern "C" fn(
        *mut u64,
        u32,
        *const c_void,
        *const u8,
        *mut usize,
        usize,
        *mut u8,
        *mut usize,
        usize,
    ) -> c_int = unsafe { std::mem::transmute(sym) };

    let mut cap = input.len().saturating_mul(8).max(65536);
    for _ in 0..10 {
        let mut memlimit = 512u64 * 1024 * 1024;
        let mut in_pos = 0usize;
        let mut out_pos = 0usize;
        let mut out = vec![0u8; cap];
        let rc = decode(
            &mut memlimit,
            0,
            std::ptr::null(),
            input.as_ptr(),
            &mut in_pos,
            input.len(),
            out.as_mut_ptr(),
            &mut out_pos,
            out.len(),
        );
        if rc == 0 {
            out.truncate(out_pos);
            return Ok(out);
        }
        if rc == 10 {
            // LZMA_BUF_ERROR -> grow output buffer
            cap *= 2;
            continue;
        }
        return Err(format!("liblzma decode failed: {rc}"));
    }
    Err("xz output buffer limit exceeded".into())
}

/// Decompress Zstandard stream via `libzstd.so.1` (`.tar.zst`).
pub fn decompress_zstd(input: &[u8]) -> Result<Vec<u8>, String> {
    let lib = unsafe { dlopen(b"libzstd.so.1\0".as_ptr() as *const c_char, RTLD_LAZY) };
    if lib.is_null() {
        return Err("libzstd.so.1 not found".into());
    }
    let get_sz: extern "C" fn(*const u8, usize) -> u64 =
        unsafe { std::mem::transmute(dlsym(lib, b"ZSTD_getFrameContentSize\0".as_ptr() as *const c_char)) };
    let decomp: extern "C" fn(*mut u8, usize, *const u8, usize) -> usize =
        unsafe { std::mem::transmute(dlsym(lib, b"ZSTD_decompress\0".as_ptr() as *const c_char)) };
    let is_err: extern "C" fn(usize) -> c_uint =
        unsafe { std::mem::transmute(dlsym(lib, b"ZSTD_isError\0".as_ptr() as *const c_char)) };

    let hint = get_sz(input.as_ptr(), input.len());
    let cap = if hint == u64::MAX || hint == u64::MAX - 1 || hint == 0 {
        input.len().saturating_mul(8).max(65536)
    } else {
        hint as usize
    };
    let mut out = vec![0u8; cap];
    let rc = decomp(out.as_mut_ptr(), out.len(), input.as_ptr(), input.len());
    if is_err(rc) != 0 {
        return Err(format!("zstd decompress error code {rc}"));
    }
    out.truncate(rc);
    Ok(out)
}
