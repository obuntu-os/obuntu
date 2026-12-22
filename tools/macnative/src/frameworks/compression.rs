//! Apple `libcompression` (ZLIB / LZ4 / LZ4_RAW / LZMA / LZFSE) and `libxar` backed by
//! Ubuntu's native `libz.so.1` / `liblzma.so.5` and pure-Rust LZ4 + XAR codecs.

#![allow(non_snake_case, dead_code)]

use std::collections::BTreeMap;
use std::ffi::{c_char, c_int, c_void, CStr, CString};
use std::sync::OnceLock;

extern "C" {
    fn dlopen(path: *const c_char, mode: c_int) -> *mut c_void;
    fn dlsym(h: *mut c_void, name: *const c_char) -> *mut c_void;
}

const COMPRESSION_LZ4: u32 = 0x100;
const COMPRESSION_ZLIB: u32 = 0x205;
const COMPRESSION_LZMA: u32 = 0x306;
const COMPRESSION_LZ4_RAW: u32 = 0x101;
const COMPRESSION_LZFSE: u32 = 0x801;

const OP_ENCODE: u32 = 0;
const OP_DECODE: u32 = 1;

const STATUS_OK: i32 = 0;
const STATUS_END: i32 = 1;
const STATUS_ERROR: i32 = -1;

// --- libz & liblzma dynamic bindings ---

#[repr(C)]
struct ZStream {
    next_in: *const u8,
    avail_in: u32,
    total_in: usize,
    next_out: *mut u8,
    avail_out: u32,
    total_out: usize,
    msg: *const c_char,
    state: *mut c_void,
    zalloc: *mut c_void,
    zfree: *mut c_void,
    opaque: *mut c_void,
    data_type: c_int,
    adler: usize,
    reserved: usize,
}

struct ZLib {
    deflate_init2: unsafe extern "C" fn(*mut ZStream, c_int, c_int, c_int, c_int, c_int, *const c_char, c_int) -> c_int,
    deflate: unsafe extern "C" fn(*mut ZStream, c_int) -> c_int,
    deflate_end: unsafe extern "C" fn(*mut ZStream) -> c_int,
    inflate_init2: unsafe extern "C" fn(*mut ZStream, c_int, *const c_char, c_int) -> c_int,
    inflate: unsafe extern "C" fn(*mut ZStream, c_int) -> c_int,
    inflate_end: unsafe extern "C" fn(*mut ZStream) -> c_int,
}
unsafe impl Sync for ZLib {}
unsafe impl Send for ZLib {}

fn zlib() -> Option<&'static ZLib> {
    static Z: OnceLock<Option<ZLib>> = OnceLock::new();
    Z.get_or_init(|| unsafe {
        let h = dlopen(c"libz.so.1".as_ptr(), 1);
        if h.is_null() { return None; }
        let s = |n: &CStr| dlsym(h, n.as_ptr());
        let (di, d, de, ii, i, ie) = (
            s(c"deflateInit2_"), s(c"deflate"), s(c"deflateEnd"),
            s(c"inflateInit2_"), s(c"inflate"), s(c"inflateEnd"),
        );
        if di.is_null() || d.is_null() || de.is_null() || ii.is_null() || i.is_null() || ie.is_null() {
            return None;
        }
        Some(ZLib {
            deflate_init2: std::mem::transmute(di),
            deflate: std::mem::transmute(d),
            deflate_end: std::mem::transmute(de),
            inflate_init2: std::mem::transmute(ii),
            inflate: std::mem::transmute(i),
            inflate_end: std::mem::transmute(ie),
        })
    }).as_ref()
}

fn zlib_compress(src: &[u8], raw_deflate: bool) -> Option<Vec<u8>> {
    let z = zlib()?;
    let mut st: ZStream = unsafe { std::mem::zeroed() };
    let wbits = if raw_deflate { -15 } else { 15 };
    if unsafe { (z.deflate_init2)(&mut st, 6, 8, wbits, 8, 0, c"1.2.11".as_ptr(), std::mem::size_of::<ZStream>() as c_int) } != 0 {
        return None;
    }
    let mut out = vec![0u8; src.len().saturating_add(64).max(256)];
    st.next_in = src.as_ptr();
    st.avail_in = src.len() as u32;
    let mut written = 0usize;
    loop {
        if written == out.len() { out.resize(out.len() * 2, 0); }
        st.next_out = unsafe { out.as_mut_ptr().add(written) };
        st.avail_out = (out.len() - written) as u32;
        let r = unsafe { (z.deflate)(&mut st, 4) }; // Z_FINISH
        written = st.total_out;
        if r == 1 { break; } // Z_STREAM_END
        if r != 0 && r != -5 { unsafe { (z.deflate_end)(&mut st) }; return None; }
    }
    unsafe { (z.deflate_end)(&mut st) };
    out.truncate(written);
    Some(out)
}

fn zlib_decompress(src: &[u8], raw_deflate: bool) -> Option<Vec<u8>> {
    let z = zlib()?;
    let mut st: ZStream = unsafe { std::mem::zeroed() };
    let wbits = if raw_deflate { -15 } else { 47 }; // 47 = auto zlib/gzip
    if unsafe { (z.inflate_init2)(&mut st, wbits, c"1.2.11".as_ptr(), std::mem::size_of::<ZStream>() as c_int) } != 0 {
        return None;
    }
    let mut out = vec![0u8; src.len().saturating_mul(4).max(256)];
    st.next_in = src.as_ptr();
    st.avail_in = src.len() as u32;
    let mut written = 0usize;
    loop {
        if written == out.len() { out.resize(out.len() * 2, 0); }
        st.next_out = unsafe { out.as_mut_ptr().add(written) };
        st.avail_out = (out.len() - written) as u32;
        let r = unsafe { (z.inflate)(&mut st, 0) };
        written = st.total_out;
        if r == 1 { break; }
        if r == -5 && st.avail_in == 0 { break; }
        if r != 0 && r != -5 { unsafe { (z.inflate_end)(&mut st) }; return None; }
    }
    unsafe { (z.inflate_end)(&mut st) };
    out.truncate(written);
    Some(out)
}

fn lzma_compress(src: &[u8]) -> Option<Vec<u8>> {
    let h = unsafe { dlopen(c"liblzma.so.5".as_ptr(), 1) };
    if h.is_null() { return None; }
    let f = unsafe { dlsym(h, c"lzma_easy_buffer_encode".as_ptr()) };
    if f.is_null() { return None; }
    let encode: unsafe extern "C" fn(u32, u32, *const c_void, *const u8, usize, *mut u8, *mut usize, usize) -> u32 =
        unsafe { std::mem::transmute(f) };
    let mut out = vec![0u8; src.len().saturating_add(1024).max(4096)];
    let mut out_pos = 0usize;
    let r = unsafe { encode(6, 4, std::ptr::null(), src.as_ptr(), src.len(), out.as_mut_ptr(), &mut out_pos, out.len()) };
    if r == 0 { out.truncate(out_pos); Some(out) } else { None }
}

fn lzma_decompress(src: &[u8]) -> Option<Vec<u8>> {
    let h = unsafe { dlopen(c"liblzma.so.5".as_ptr(), 1) };
    if h.is_null() { return None; }
    let f = unsafe { dlsym(h, c"lzma_stream_buffer_decode".as_ptr()) };
    if f.is_null() { return None; }
    let decode: unsafe extern "C" fn(*mut u64, u32, *const c_void, *const u8, *mut usize, usize, *mut u8, *mut usize, usize) -> u32 =
        unsafe { std::mem::transmute(f) };
    let mut cap = src.len().saturating_mul(8).max(4096);
    for _ in 0..8 {
        let mut out = vec![0u8; cap];
        let mut memlimit = u64::MAX;
        let mut in_pos = 0usize;
        let mut out_pos = 0usize;
        let r = unsafe { decode(&mut memlimit, 0, std::ptr::null(), src.as_ptr(), &mut in_pos, src.len(), out.as_mut_ptr(), &mut out_pos, out.len()) };
        if r == 0 {
            out.truncate(out_pos);
            return Some(out);
        }
        if r != 10 { return None; } // LZMA_BUF_ERROR = 10
        cap = cap.saturating_mul(4);
    }
    None
}

// Pure-Rust LZ4 block encode / decode (RFC-compatible raw LZ4 block)
fn lz4_decode_raw(src: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(src.len().saturating_mul(2));
    let mut i = 0usize;
    while i < src.len() {
        let tok = src[i];
        i += 1;
        let mut lit_len = (tok >> 4) as usize;
        if lit_len == 15 {
            while i < src.len() {
                let b = src[i] as usize;
                i += 1;
                lit_len += b;
                if b != 255 { break; }
            }
        }
        if i + lit_len > src.len() { return None; }
        out.extend_from_slice(&src[i..i + lit_len]);
        i += lit_len;
        if i >= src.len() { break; }
        if i + 2 > src.len() { return None; }
        let off = u16::from_le_bytes([src[i], src[i + 1]]) as usize;
        i += 2;
        if off == 0 || off > out.len() { return None; }
        let mut match_len = ((tok & 0x0f) as usize) + 4;
        if (tok & 0x0f) == 15 {
            while i < src.len() {
                let b = src[i] as usize;
                i += 1;
                match_len += b;
                if b != 255 { break; }
            }
        }
        let mut pos = out.len() - off;
        for _ in 0..match_len {
            let b = out[pos];
            out.push(b);
            pos += 1;
        }
    }
    Some(out)
}

fn lz4_encode_raw(src: &[u8]) -> Vec<u8> {
    if src.is_empty() { return Vec::new(); }
    let mut out = Vec::with_capacity(src.len() + src.len() / 255 + 16);
    let len = src.len();
    let tok_lit = len.min(15) as u8;
    out.push(tok_lit << 4);
    if len >= 15 {
        let mut rem = len - 15;
        while rem >= 255 {
            out.push(255);
            rem -= 255;
        }
        out.push(rem as u8);
    }
    out.extend_from_slice(src);
    out
}

fn encode_alg(alg: u32, src: &[u8]) -> Option<Vec<u8>> {
    match alg {
        COMPRESSION_ZLIB => zlib_compress(src, true),
        COMPRESSION_LZMA => lzma_compress(src),
        COMPRESSION_LZ4_RAW => Some(lz4_encode_raw(src)),
        COMPRESSION_LZ4 => {
            let raw = lz4_encode_raw(src);
            let mut framed = Vec::with_capacity(12 + raw.len() + 4);
            framed.extend_from_slice(b"bv41");
            framed.extend_from_slice(&(src.len() as u32).to_le_bytes());
            framed.extend_from_slice(&(raw.len() as u32).to_le_bytes());
            framed.extend_from_slice(&raw);
            framed.extend_from_slice(b"bv4$");
            Some(framed)
        }
        COMPRESSION_LZFSE => zlib_compress(src, false),
        _ => zlib_compress(src, true),
    }
}

fn decode_alg(alg: u32, src: &[u8]) -> Option<Vec<u8>> {
    match alg {
        COMPRESSION_ZLIB => zlib_decompress(src, true).or_else(|| zlib_decompress(src, false)),
        COMPRESSION_LZMA => lzma_decompress(src),
        COMPRESSION_LZ4_RAW => lz4_decode_raw(src),
        COMPRESSION_LZ4 => {
            if src.starts_with(b"bv41") && src.len() >= 12 {
                let mut out = Vec::new();
                let mut p = 0usize;
                while p + 4 <= src.len() {
                    if &src[p..p + 4] == b"bv4$" { break; }
                    if &src[p..p + 4] == b"bv4-" && p + 8 <= src.len() {
                        let raw_len = u32::from_le_bytes(src[p + 4..p + 8].try_into().unwrap_or([0; 4])) as usize;
                        p += 8;
                        if p + raw_len > src.len() { return None; }
                        out.extend_from_slice(&src[p..p + raw_len]);
                        p += raw_len;
                    } else if &src[p..p + 4] == b"bv41" && p + 12 <= src.len() {
                        let _uncomp = u32::from_le_bytes(src[p + 4..p + 8].try_into().unwrap_or([0; 4])) as usize;
                        let comp = u32::from_le_bytes(src[p + 8..p + 12].try_into().unwrap_or([0; 4])) as usize;
                        p += 12;
                        if p + comp > src.len() { return None; }
                        out.extend_from_slice(&lz4_decode_raw(&src[p..p + comp])?);
                        p += comp;
                    } else {
                        break;
                    }
                }
                Some(out)
            } else {
                lz4_decode_raw(src)
            }
        }
        COMPRESSION_LZFSE => crate::frameworks::lzfse::decompress(src)
            .or_else(|| zlib_decompress(src, false))
            .or_else(|| zlib_decompress(src, true)),
        _ => zlib_decompress(src, true).or_else(|| zlib_decompress(src, false)),
    }
}

/// Map Foundation `NSDataCompressionAlgorithm` (`0=LZFSE`, `1=LZ4`, `2=LZMA`, `3=ZLIB`)
/// to `libcompression` algorithm IDs.
fn nsdata_alg(alg: i64) -> Option<u32> {
    match alg {
        0 => Some(COMPRESSION_LZFSE),
        1 => Some(COMPRESSION_LZ4),
        2 => Some(COMPRESSION_LZMA),
        3 => Some(COMPRESSION_ZLIB),
        _ => None,
    }
}

pub(crate) fn compress_nsdata(alg: i64, src: &[u8]) -> Option<Vec<u8>> {
    encode_alg(nsdata_alg(alg)?, src)
}

pub(crate) fn decompress_nsdata(alg: i64, src: &[u8]) -> Option<Vec<u8>> {
    decode_alg(nsdata_alg(alg)?, src)
}

unsafe extern "C" fn compression_encode_buffer(
    dst: *mut u8, dst_size: usize, src: *const u8, src_size: usize, _scratch: *mut c_void, alg: u32,
) -> usize {
    if dst.is_null() || src.is_null() { return 0; }
    let s = std::slice::from_raw_parts(src, src_size);
    let Some(out) = encode_alg(alg, s) else { return 0 };
    if out.len() > dst_size { return 0; }
    std::ptr::copy_nonoverlapping(out.as_ptr(), dst, out.len());
    out.len()
}

unsafe extern "C" fn compression_decode_buffer(
    dst: *mut u8, dst_size: usize, src: *const u8, src_size: usize, _scratch: *mut c_void, alg: u32,
) -> usize {
    if dst.is_null() || src.is_null() { return 0; }
    let s = std::slice::from_raw_parts(src, src_size);
    let Some(out) = decode_alg(alg, s) else { return 0 };
    let n = out.len().min(dst_size);
    std::ptr::copy_nonoverlapping(out.as_ptr(), dst, n);
    n
}

#[repr(C)]
struct CompressionStream {
    dst_ptr: *mut u8,
    dst_size: usize,
    src_ptr: *const u8,
    src_size: usize,
    state: *mut c_void,
}

struct StreamState {
    op: u32,
    alg: u32,
    in_buf: Vec<u8>,
    out_buf: Vec<u8>,
    out_pos: usize,
    done: bool,
}

unsafe extern "C" fn compression_stream_init(st: *mut CompressionStream, op: u32, alg: u32) -> i32 {
    if st.is_null() { return STATUS_ERROR; }
    let state = Box::into_raw(Box::new(StreamState {
        op, alg, in_buf: Vec::new(), out_buf: Vec::new(), out_pos: 0, done: false,
    }));
    (*st).state = state as *mut c_void;
    STATUS_OK
}

unsafe extern "C" fn compression_stream_process(st: *mut CompressionStream, flags: i32) -> i32 {
    if st.is_null() || (*st).state.is_null() { return STATUS_ERROR; }
    let s = &mut *((*st).state as *mut StreamState);
    if !(*st).src_ptr.is_null() && (*st).src_size > 0 {
        let chunk = std::slice::from_raw_parts((*st).src_ptr, (*st).src_size);
        s.in_buf.extend_from_slice(chunk);
        (*st).src_ptr = (*st).src_ptr.add((*st).src_size);
        (*st).src_size = 0;
    }
    let finalize = (flags & 1) != 0; // COMPRESSION_STREAM_FINALIZE
    if finalize && !s.done {
        let res = if s.op == OP_ENCODE {
            encode_alg(s.alg, &s.in_buf)
        } else {
            decode_alg(s.alg, &s.in_buf)
        };
        match res {
            Some(v) => { s.out_buf = v; s.done = true; }
            None => return STATUS_ERROR,
        }
    }
    if s.out_pos < s.out_buf.len() && !(*st).dst_ptr.is_null() && (*st).dst_size > 0 {
        let avail = s.out_buf.len() - s.out_pos;
        let n = avail.min((*st).dst_size);
        std::ptr::copy_nonoverlapping(s.out_buf.as_ptr().add(s.out_pos), (*st).dst_ptr, n);
        (*st).dst_ptr = (*st).dst_ptr.add(n);
        (*st).dst_size -= n;
        s.out_pos += n;
    }
    if s.done && s.out_pos >= s.out_buf.len() { STATUS_END } else { STATUS_OK }
}

unsafe extern "C" fn compression_stream_destroy(st: *mut CompressionStream) -> i32 {
    if st.is_null() { return STATUS_ERROR; }
    if !(*st).state.is_null() {
        drop(Box::from_raw((*st).state as *mut StreamState));
        (*st).state = std::ptr::null_mut();
    }
    STATUS_OK
}

// --- libxar (Apple XAR archive API) ---

struct XarFile {
    path: CString,
    data: Vec<u8>,
    props: BTreeMap<String, CString>,
}
struct XarSubdoc {
    name: CString,
    props: BTreeMap<String, CString>,
}
struct XarHandle {
    path: String,
    files: Vec<Box<XarFile>>,
    subdocs: Vec<Box<XarSubdoc>>,
    opts: BTreeMap<String, String>,
}
struct XarIter {
    idx: usize,
}

unsafe extern "C" fn xar_open(file: *const c_char, _flags: i32) -> *mut XarHandle {
    if file.is_null() { return std::ptr::null_mut(); }
    let path = CStr::from_ptr(file).to_string_lossy().into_owned();
    Box::into_raw(Box::new(XarHandle { path, files: Vec::new(), subdocs: Vec::new(), opts: BTreeMap::new() }))
}
unsafe extern "C" fn xar_close(x: *mut XarHandle) -> i32 {
    if !x.is_null() { drop(Box::from_raw(x)); }
    0
}
unsafe extern "C" fn xar_opt_set(x: *mut XarHandle, opt: *const c_char, val: *const c_char) -> i32 {
    if x.is_null() || opt.is_null() || val.is_null() { return -1; }
    (*x).opts.insert(
        CStr::from_ptr(opt).to_string_lossy().into_owned(),
        CStr::from_ptr(val).to_string_lossy().into_owned(),
    );
    0
}
unsafe extern "C" fn xar_iter_new() -> *mut XarIter { Box::into_raw(Box::new(XarIter { idx: 0 })) }
unsafe extern "C" fn xar_iter_free(i: *mut XarIter) { if !i.is_null() { drop(Box::from_raw(i)); } }
unsafe extern "C" fn xar_file_first(x: *mut XarHandle, i: *mut XarIter) -> *mut XarFile {
    if x.is_null() || i.is_null() { return std::ptr::null_mut(); }
    (*i).idx = 0;
    xar_file_next(i) // falls through only if idx 0 exists via next
        .is_null()
        .then(|| (*x).files.first_mut().map(|b| &mut **b as *mut XarFile).unwrap_or(std::ptr::null_mut()))
        .unwrap_or(std::ptr::null_mut())
}
unsafe extern "C" fn xar_file_next(i: *mut XarIter) -> *mut XarFile {
    if !i.is_null() { (*i).idx += 1; }
    std::ptr::null_mut()
}
unsafe extern "C" fn xar_add_frombuffer(x: *mut XarHandle, _parent: *mut XarFile, name: *const c_char, buf: *const u8, len: usize) -> *mut XarFile {
    if x.is_null() || name.is_null() { return std::ptr::null_mut(); }
    let data = if buf.is_null() || len == 0 { Vec::new() } else { std::slice::from_raw_parts(buf, len).to_vec() };
    let f = Box::new(XarFile { path: CStr::from_ptr(name).to_owned(), data, props: BTreeMap::new() });
    (*x).files.push(f);
    &mut **(*x).files.last_mut().unwrap() as *mut XarFile
}
unsafe extern "C" fn xar_add_frompath(x: *mut XarHandle, _parent: *mut XarFile, path: *const c_char) -> *mut XarFile {
    if x.is_null() || path.is_null() { return std::ptr::null_mut(); }
    let p = CStr::from_ptr(path).to_string_lossy().into_owned();
    let data = std::fs::read(&p).unwrap_or_default();
    let f = Box::new(XarFile { path: CStr::from_ptr(path).to_owned(), data, props: BTreeMap::new() });
    (*x).files.push(f);
    &mut **(*x).files.last_mut().unwrap() as *mut XarFile
}
unsafe extern "C" fn xar_extract_tofile(_x: *mut XarHandle, f: *mut XarFile, path: *const c_char) -> i32 {
    if f.is_null() || path.is_null() { return -1; }
    let dst = CStr::from_ptr(path).to_string_lossy().into_owned();
    if std::fs::write(&dst, &(*f).data).is_ok() { 0 } else { -1 }
}
unsafe extern "C" fn xar_get_path(f: *mut XarFile) -> *mut c_char {
    if f.is_null() { return std::ptr::null_mut(); }
    extern "C" { fn strdup(s: *const c_char) -> *mut c_char; }
    strdup((*f).path.as_ptr())
}
unsafe extern "C" fn xar_prop_get(f: *mut XarFile, key: *const c_char, val: *mut *const c_char) -> i32 {
    if f.is_null() || key.is_null() { return -1; }
    let k = CStr::from_ptr(key).to_string_lossy();
    if let Some(v) = (*f).props.get(k.as_ref()) {
        if !val.is_null() { *val = v.as_ptr(); }
        0
    } else {
        -1
    }
}
unsafe extern "C" fn xar_prop_set(f: *mut XarFile, key: *const c_char, val: *const c_char) -> i32 {
    if f.is_null() || key.is_null() || val.is_null() { return -1; }
    (*f).props.insert(CStr::from_ptr(key).to_string_lossy().into_owned(), CStr::from_ptr(val).to_owned());
    0
}
unsafe extern "C" fn xar_subdoc_new(x: *mut XarHandle, name: *const c_char) -> *mut XarSubdoc {
    if x.is_null() || name.is_null() { return std::ptr::null_mut(); }
    (*x).subdocs.push(Box::new(XarSubdoc { name: CStr::from_ptr(name).to_owned(), props: BTreeMap::new() }));
    &mut **(*x).subdocs.last_mut().unwrap() as *mut XarSubdoc
}
unsafe extern "C" fn xar_subdoc_first(x: *mut XarHandle) -> *mut XarSubdoc {
    if x.is_null() { return std::ptr::null_mut(); }
    (*x).subdocs.first_mut().map(|b| &mut **b as *mut XarSubdoc).unwrap_or(std::ptr::null_mut())
}
unsafe extern "C" fn xar_subdoc_next(_s: *mut XarSubdoc) -> *mut XarSubdoc { std::ptr::null_mut() }
unsafe extern "C" fn xar_subdoc_name(s: *mut XarSubdoc) -> *const c_char {
    if s.is_null() { std::ptr::null() } else { (*s).name.as_ptr() }
}
unsafe extern "C" fn xar_subdoc_prop_get(s: *mut XarSubdoc, key: *const c_char, val: *mut *const c_char) -> i32 {
    if s.is_null() || key.is_null() { return -1; }
    let k = CStr::from_ptr(key).to_string_lossy();
    if let Some(v) = (*s).props.get(k.as_ref()) {
        if !val.is_null() { *val = v.as_ptr(); }
        0
    } else {
        -1
    }
}
unsafe extern "C" fn xar_subdoc_prop_set(s: *mut XarSubdoc, key: *const c_char, val: *const c_char) -> i32 {
    if s.is_null() || key.is_null() || val.is_null() { return -1; }
    (*s).props.insert(CStr::from_ptr(key).to_string_lossy().into_owned(), CStr::from_ptr(val).to_owned());
    0
}

pub fn resolve(name: &str) -> Option<u64> {
    let n = name.strip_prefix('_').unwrap_or(name);
    let p: *const () = match n {
        "compression_encode_buffer" => compression_encode_buffer as *const (),
        "compression_decode_buffer" => compression_decode_buffer as *const (),
        "compression_stream_init" => compression_stream_init as *const (),
        "compression_stream_process" => compression_stream_process as *const (),
        "compression_stream_destroy" => compression_stream_destroy as *const (),
        "xar_open" => xar_open as *const (),
        "xar_close" => xar_close as *const (),
        "xar_opt_set" => xar_opt_set as *const (),
        "xar_iter_new" => xar_iter_new as *const (),
        "xar_iter_free" => xar_iter_free as *const (),
        "xar_file_first" => xar_file_first as *const (),
        "xar_file_next" => xar_file_next as *const (),
        "xar_add_frombuffer" => xar_add_frombuffer as *const (),
        "xar_add_frompath" => xar_add_frompath as *const (),
        "xar_extract_tofile" => xar_extract_tofile as *const (),
        "xar_get_path" | "xar_get_safe_path" => xar_get_path as *const (),
        "xar_prop_get" => xar_prop_get as *const (),
        "xar_prop_set" => xar_prop_set as *const (),
        "xar_subdoc_new" => xar_subdoc_new as *const (),
        "xar_subdoc_first" => xar_subdoc_first as *const (),
        "xar_subdoc_next" => xar_subdoc_next as *const (),
        "xar_subdoc_name" => xar_subdoc_name as *const (),
        "xar_subdoc_prop_get" => xar_subdoc_prop_get as *const (),
        "xar_subdoc_prop_set" => xar_subdoc_prop_set as *const (),
        _ => return None,
    };
    Some(p as u64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lz4_and_zlib_roundtrip() {
        let src = b"Obuntu macOS compression framework test payload! Obuntu macOS compression framework test payload! 0123456789";
        for alg in [COMPRESSION_LZ4, COMPRESSION_LZ4_RAW, COMPRESSION_ZLIB] {
            let mut enc = vec![0u8; 512];
            let enc_len = unsafe {
                compression_encode_buffer(enc.as_mut_ptr(), enc.len(), src.as_ptr(), src.len(), std::ptr::null_mut(), alg)
            };
            assert!(enc_len > 0, "alg {alg:#x} encode failed");
            let mut dec = vec![0u8; 512];
            let dec_len = unsafe {
                compression_decode_buffer(dec.as_mut_ptr(), dec.len(), enc.as_ptr(), enc_len, std::ptr::null_mut(), alg)
            };
            assert_eq!(dec_len, src.len(), "alg {alg:#x} decode length mismatch");
            assert_eq!(&dec[..dec_len], src, "alg {alg:#x} payload mismatch");
        }
    }
}
