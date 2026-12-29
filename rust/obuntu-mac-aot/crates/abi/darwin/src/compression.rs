//! Apple's Compression library. ZLIB (raw deflate), LZMA (xz) and Brotli are the system's own
//! libraries, loaded when first needed; LZ4 and LZFSE are framed the way Apple frames them.

use std::collections::HashMap;
use std::ffi::{c_char, c_int, c_void, CStr};

#[path = "../../../pkg/src/lzfse.rs"]
#[allow(dead_code)]
mod lzfse;

const LZ4: u32 = 0x100;
const LZ4_RAW: u32 = 0x101;
const ZLIB: u32 = 0x205;
const LZMA: u32 = 0x306;
const LZFSE: u32 = 0x801;
const LZBITMAP: u32 = 0x702;
const BROTLI: u32 = 0xb02;

unsafe extern "C" {
    fn dlopen(name: *const c_char, flags: c_int) -> *mut c_void;
    fn dlsym(h: *mut c_void, name: *const c_char) -> *mut c_void;
}
fn function(library: &CStr, name: &CStr) -> Option<usize> {
    const NOW: c_int = 2;
    // SAFETY: names of a library and of a function in it.
    let f = unsafe {
        let h = dlopen(library.as_ptr(), NOW);
        if h.is_null() { h } else { dlsym(h, name.as_ptr()) }
    };
    (!f.is_null()).then_some(f as usize)
}
macro_rules! call {
    ($lib:literal $name:literal ($($t:ty),*) -> $r:ty) => {
        // SAFETY: the function's own declaration.
        function($lib, $name).map(|f| {
            #[allow(unused_unsafe)]
            unsafe {
                std::mem::transmute::<usize, unsafe extern "C" fn($($t),*) -> $r>(f)
            }
        })
    };
}

// ---------------------------------------------------------------- A bit at a time

/// Both libraries have the same shape of state: what is left to read, and where to write.
enum Engine {
    Zlib(Box<Zlib>, bool),
    Xz(Box<Xz>),
    Brotli(usize),
    /// Kinds that are done in one go: all that came so far, and what is left to give.
    Whole { kind: u32, back: bool, came: Vec<u8>, made: Option<(Vec<u8>, usize)> },
}
#[repr(C)]
struct Zlib {
    next_in: *const u8,
    avail_in: u32,
    total_in: u64,
    next_out: *mut u8,
    avail_out: u32,
    total_out: u64,
    rest: [usize; 8],
}
#[repr(C)]
struct Xz {
    next_in: *const u8,
    avail_in: usize,
    total_in: u64,
    next_out: *mut u8,
    avail_out: usize,
    total_out: u64,
    rest: [usize; 16],
}
#[derive(PartialEq, Debug)]
enum Step {
    More,
    End,
    Wrong,
}
impl Engine {
    fn new(kind: u32, back: bool) -> Option<Engine> {
        const RAW: c_int = -15;
        match kind {
            ZLIB => {
                // SAFETY: a stream of zeros is how one begins.
                let mut z: Box<Zlib> = Box::new(unsafe { std::mem::zeroed() });
                let at: *mut Zlib = &mut *z;
                let size = std::mem::size_of::<Zlib>() as c_int;
                let ok = unsafe {
                    if back {
                        call!(c"libz.so.1" c"inflateInit2_" (*mut Zlib, c_int, *const c_char, c_int) -> c_int)?(at, RAW, c"1".as_ptr(), size)
                    } else {
                        call!(c"libz.so.1" c"deflateInit2_" (*mut Zlib, c_int, c_int, c_int, c_int, c_int, *const c_char, c_int) -> c_int)?(at, 5, 8, RAW, 8, 0, c"1".as_ptr(), size)
                    }
                };
                (ok == 0).then_some(Engine::Zlib(z, back))
            }
            LZMA => {
                let mut x: Box<Xz> = Box::new(unsafe { std::mem::zeroed() });
                let at: *mut Xz = &mut *x;
                let ok = unsafe {
                    if back {
                        call!(c"liblzma.so.5" c"lzma_stream_decoder" (*mut Xz, u64, u32) -> c_int)?(at, u64::MAX, 0)
                    } else {
                        const CRC32: c_int = 1;
                        call!(c"liblzma.so.5" c"lzma_easy_encoder" (*mut Xz, u32, c_int) -> c_int)?(at, 6, CRC32)
                    }
                };
                (ok == 0).then_some(Engine::Xz(x))
            }
            BROTLI if back => {
                let s = unsafe { call!(c"libbrotlidec.so.1" c"BrotliDecoderCreateInstance" (usize, usize, usize) -> usize)?(0, 0, 0) };
                (s != 0).then_some(Engine::Brotli(s))
            }
            LZ4 | LZ4_RAW | LZFSE | LZBITMAP => Some(Engine::Whole { kind: if kind == LZBITMAP { return None } else { kind }, back, came: Vec::new(), made: None }),
            _ => None,
        }
    }
    /// Takes from `from` and puts in `to` what it can, moving both along.
    fn step(&mut self, from: &mut &[u8], to: &mut &mut [u8], last: bool) -> Step {
        let (had, room) = (from.len(), to.len());
        let (step, left, free) = match self {
            Engine::Zlib(z, back) => {
                const FINISH: c_int = 4;
                let most = u32::MAX as usize;
                (z.next_in, z.avail_in) = (from.as_ptr(), had.min(most) as u32);
                (z.next_out, z.avail_out) = (to.as_mut_ptr(), room.min(most) as u32);
                let all = had <= most;
                let (took, gave) = (z.avail_in, z.avail_out);
                let f = if *back { call!(c"libz.so.1" c"inflate" (*mut Zlib, c_int) -> c_int) } else { call!(c"libz.so.1" c"deflate" (*mut Zlib, c_int) -> c_int) };
                let Some(f) = f else { return Step::Wrong };
                // SAFETY: a stream that was begun, over the caller's memory.
                let r = unsafe { f(&mut **z, if last && all && !*back { FINISH } else { 0 }) };
                const NO_PROGRESS: c_int = -5;
                let step = match r {
                    1 => Step::End,
                    0 | NO_PROGRESS => Step::More,
                    _ => Step::Wrong,
                };
                (step, had - (took - z.avail_in) as usize, room - (gave - z.avail_out) as usize)
            }
            Engine::Xz(x) => {
                (x.next_in, x.avail_in, x.next_out, x.avail_out) = (from.as_ptr(), had, to.as_mut_ptr(), room);
                let Some(f) = call!(c"liblzma.so.5" c"lzma_code" (*mut Xz, c_int) -> c_int) else { return Step::Wrong };
                const FINISH: c_int = 3;
                // SAFETY: as above.
                let r = unsafe { f(&mut **x, if last { FINISH } else { 0 }) };
                const NO_PROGRESS: c_int = 10;
                (match r { 1 => Step::End, 0 | NO_PROGRESS => Step::More, _ => Step::Wrong }, x.avail_in, x.avail_out)
            }
            Engine::Brotli(s) => {
                let (mut left, mut free, mut a, mut b) = (had, room, from.as_ptr(), to.as_mut_ptr());
                let Some(f) = call!(c"libbrotlidec.so.1" c"BrotliDecoderDecompressStream" (usize, *mut usize, *mut *const u8, *mut usize, *mut *mut u8, *mut usize) -> c_int) else { return Step::Wrong };
                // SAFETY: as above.
                let r = unsafe { f(*s, &mut left, &mut a, &mut free, &mut b, std::ptr::null_mut()) };
                (match r { 0 => Step::Wrong, 1 => Step::End, _ => Step::More }, left, free)
            }
            Engine::Whole { kind, back, came, made } => {
                came.extend_from_slice(from);
                let ends = || match *kind {
                    LZFSE => came.ends_with(b"bvx$"),
                    LZ4 => came.ends_with(b"bv4$"),
                    _ => false,
                };
                if made.is_none() && (last || *back && ends()) {
                    let Some(r) = at_once(came, *kind, *back) else {
                        // It may have ended with what only looks like an end.
                        return if last { Step::Wrong } else { *from = &[]; Step::More };
                    };
                    *made = Some((r, 0));
                }
                let mut free = room;
                let mut step = Step::More;
                if let Some((all, at)) = made {
                    let n = room.min(all.len() - *at);
                    to[..n].copy_from_slice(&all[*at..*at + n]);
                    *at += n;
                    free -= n;
                    if *at == all.len() {
                        step = Step::End;
                    }
                }
                (step, 0, free)
            }
        };
        *from = &from[had - left..];
        *to = &mut std::mem::take(to)[room - free..];
        step
    }
}
impl Drop for Engine {
    fn drop(&mut self) {
        // SAFETY: each was begun by the library that ends it.
        unsafe {
            match self {
                Engine::Zlib(z, true) => drop(call!(c"libz.so.1" c"inflateEnd" (*mut Zlib) -> c_int).map(|f| f(&mut **z))),
                Engine::Zlib(z, false) => drop(call!(c"libz.so.1" c"deflateEnd" (*mut Zlib) -> c_int).map(|f| f(&mut **z))),
                Engine::Xz(x) => drop(call!(c"liblzma.so.5" c"lzma_end" (*mut Xz) -> ()).map(|f| f(&mut **x))),
                Engine::Brotli(s) => drop(call!(c"libbrotlidec.so.1" c"BrotliDecoderDestroyInstance" (usize) -> ()).map(|f| f(*s))),
                Engine::Whole { .. } => {}
            }
        }
    }
}

// ---------------------------------------------------------------- All at once

fn lz4(src: &[u8], back: bool, room: usize) -> Option<Vec<u8>> {
    let mut out = vec![0u8; room];
    let (n, m) = (c_int::try_from(src.len()).ok()?, c_int::try_from(room).ok()?);
    let f = if back { call!(c"liblz4.so.1" c"LZ4_decompress_safe" (*const u8, *mut u8, c_int, c_int) -> c_int)? } else { call!(c"liblz4.so.1" c"LZ4_compress_default" (*const u8, *mut u8, c_int, c_int) -> c_int)? };
    // SAFETY: both of the length given.
    let r = unsafe { f(src.as_ptr(), out.as_mut_ptr(), n, m) };
    out.truncate(usize::try_from(r).ok()?);
    Some(out)
}
fn word(b: &[u8], at: usize) -> Option<usize> {
    Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?) as usize)
}
/// Blocks of `bv41` (packed) and `bv4-` (as it is), then `bv4$`.
fn lz4_frames(mut src: &[u8], back: bool) -> Option<Vec<u8>> {
    let mut out: Vec<u8> = Vec::new();
    if !back {
        for part in src.chunks(64 << 10) {
            match lz4(part, false, part.len() + part.len() / 200 + 64).filter(|p| p.len() < part.len()) {
                Some(p) => {
                    out.extend(b"bv41");
                    out.extend((part.len() as u32).to_le_bytes());
                    out.extend((p.len() as u32).to_le_bytes());
                    out.extend(p);
                }
                None => {
                    out.extend(b"bv4-");
                    out.extend((part.len() as u32).to_le_bytes());
                    out.extend(part);
                }
            }
        }
        out.extend(b"bv4$");
        return Some(out);
    }
    loop {
        match src.get(..4)? {
            b"bv4$" => return Some(out),
            b"bv4-" => {
                let n = word(src, 4)?;
                out.extend(src.get(8..8 + n)?);
                src = &src[8 + n..];
            }
            b"bv41" => {
                let (n, m) = (word(src, 4)?, word(src, 8)?);
                let packed = src.get(12..12 + m)?;
                // A block may look back into the ones before it.
                let f = call!(c"liblz4.so.1" c"LZ4_decompress_safe_usingDict" (*const u8, *mut u8, c_int, c_int, *const u8, c_int) -> c_int)?;
                let past = out[out.len().saturating_sub(64 << 10)..].to_vec();
                let from = out.len();
                out.resize(from + n, 0);
                // SAFETY: each of the length given.
                let r = unsafe { f(packed.as_ptr(), out[from..].as_mut_ptr(), m as c_int, n as c_int, past.as_ptr(), past.len() as c_int) };
                if r != n as c_int {
                    return None;
                }
                src = &src[12 + m..];
            }
            _ => return None,
        }
    }
}
/// LZFSE's simplest packed blocks, which hold back references without a second coding.
fn lzvn_blocks(src: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    for part in src.chunks(1 << 20) {
        let packed = lzvn(part);
        if packed.len() + 12 < part.len() + 8 {
            out.extend(b"bvxn");
            out.extend((part.len() as u32).to_le_bytes());
            out.extend((packed.len() as u32).to_le_bytes());
            out.extend(packed);
        } else {
            out.extend(b"bvx-");
            out.extend((part.len() as u32).to_le_bytes());
            out.extend(part);
        }
    }
    out.extend(b"bvx$");
    out
}
fn lzvn(b: &[u8]) -> Vec<u8> {
    fn literals(out: &mut Vec<u8>, mut l: &[u8]) {
        while !l.is_empty() {
            let n = l.len().min(271);
            if n < 16 {
                out.push(0xe0 | n as u8);
            } else {
                out.extend([0xe0, (n - 16) as u8]);
            }
            out.extend(&l[..n]);
            l = &l[n..];
        }
    }
    let mut out = Vec::new();
    let mut seen = vec![usize::MAX; 1 << 14];
    let (mut at, mut from) = (0, 0);
    while at + 4 <= b.len() {
        let four = u32::from_le_bytes(b[at..at + 4].try_into().unwrap());
        let slot = (four.wrapping_mul(0x9e37_79b1) >> 18) as usize;
        let before = std::mem::replace(&mut seen[slot], at);
        if before == usize::MAX || at - before > 0xffff || b[before..before + 4] != b[at..at + 4] {
            at += 1;
            continue;
        }
        let mut n = 4;
        while at + n < b.len() && b[before + n] == b[at + n] {
            n += 1;
        }
        // Up to three literals go with the match itself.
        let l = &b[from..at];
        let own = l.len() % 4;
        literals(&mut out, &l[..l.len() - own]);
        // The more literals, the shorter the match can be: the other codes mean other things.
        let first = n.min([10, 8, 6, 4][own]);
        out.push((own as u8) << 6 | ((first - 3) as u8) << 3 | 7);
        out.extend(((at - before) as u16).to_le_bytes());
        out.extend(&l[l.len() - own..]);
        let mut more = n - first;
        while more > 0 {
            let m = more.min(271);
            if m < 16 {
                out.push(0xf0 | m as u8);
            } else {
                out.extend([0xf0, (m - 16) as u8]);
            }
            more -= m;
        }
        at += n;
        from = at;
    }
    literals(&mut out, &b[from..]);
    out.extend([6, 0, 0, 0, 0, 0, 0, 0]);
    out
}
fn at_once(src: &[u8], kind: u32, back: bool) -> Option<Vec<u8>> {
    match (kind, back) {
        (LZFSE, true) => lzfse::decompress(src),
        (LZFSE, false) => Some(lzvn_blocks(src)),
        (LZ4, _) => lz4_frames(src, back),
        (LZ4_RAW, false) => lz4(src, false, src.len() + src.len() / 200 + 64),
        (LZ4_RAW, true) => (0..12).find_map(|n| lz4(src, true, (src.len() * 4 + 256) << n)),
        _ => None,
    }
}
/// Packs or unpacks all of something; `None` if it cannot be.
pub fn whole(src: &[u8], kind: u32, back: bool) -> Option<Vec<u8>> {
    let mut e = Engine::new(kind, back)?;
    if let Engine::Whole { .. } = e {
        return at_once(src, kind, back);
    }
    let (mut from, mut out) = (src, Vec::new());
    let mut buffer = vec![0u8; 64 << 10];
    loop {
        let (left, room) = (from.len(), buffer.len());
        let mut to = &mut buffer[..];
        let step = e.step(&mut from, &mut to, true);
        let made = room - to.len();
        out.extend(&buffer[..made]);
        match step {
            Step::End => return Some(out),
            Step::Wrong => return None,
            // It ends before what it began does.
            Step::More if made == 0 && from.len() == left => return None,
            Step::More => {}
        }
    }
}

// ---------------------------------------------------------------- The functions

fn in_buffer(to: *mut u8, room: usize, from: *const u8, n: usize, kind: u32, back: bool) -> usize {
    if n == 0 || room == 0 {
        return 0;
    }
    // SAFETY: the caller's memory, of the lengths given.
    let (src, dst) = unsafe { (std::slice::from_raw_parts(from, n), std::slice::from_raw_parts_mut(to, room)) };
    // Raw LZ4 does not say how long it is.
    let out = if kind == LZ4_RAW && back { lz4(src, true, room) } else { whole(src, kind, back) };
    let Some(out) = out else { return 0 };
    if out.len() > room && !back {
        return 0;
    }
    let n = out.len().min(room);
    dst[..n].copy_from_slice(&out[..n]);
    n
}
extern "C" fn encode_buffer(to: *mut u8, room: usize, from: *const u8, n: usize, _scratch: *mut c_void, kind: u32) -> usize {
    in_buffer(to, room, from, n, kind, false)
}
extern "C" fn decode_buffer(to: *mut u8, room: usize, from: *const u8, n: usize, _scratch: *mut c_void, kind: u32) -> usize {
    in_buffer(to, room, from, n, kind, true)
}
/// No memory of the caller's is needed; asking for none is allowed.
extern "C" fn scratch_size(_kind: u32) -> usize {
    0
}
#[repr(C)]
struct Stream {
    to: *mut u8,
    room: usize,
    from: *const u8,
    n: usize,
    state: *mut Engine,
}
const OK: c_int = 0;
const ERROR: c_int = -1;
const END: c_int = 1;
extern "C" fn stream_init(s: *mut Stream, operation: c_int, kind: u32) -> c_int {
    let Some(e) = Engine::new(kind, operation != 0) else { return ERROR };
    // SAFETY: the caller's stream.
    unsafe { (*s).state = Box::into_raw(Box::new(e)) };
    OK
}
extern "C" fn stream_process(s: *mut Stream, flags: c_int) -> c_int {
    const FINALIZE: c_int = 1;
    // SAFETY: a stream `stream_init` began, with the caller's memory in it.
    unsafe {
        let s = &mut *s;
        if s.state.is_null() {
            return ERROR;
        }
        let mut from: &[u8] = if s.n == 0 { &[] } else { std::slice::from_raw_parts(s.from, s.n) };
        let mut to: &mut [u8] = if s.room == 0 { &mut [] } else { std::slice::from_raw_parts_mut(s.to, s.room) };
        let step = (*s.state).step(&mut from, &mut to, flags & FINALIZE != 0);
        (s.from, s.n) = (s.from.add(s.n - from.len()), from.len());
        (s.to, s.room) = (s.to.add(s.room - to.len()), to.len());
        match step {
            Step::More => OK,
            Step::End => END,
            Step::Wrong => ERROR,
        }
    }
}
extern "C" fn stream_destroy(s: *mut Stream) -> c_int {
    // SAFETY: as above; it is not used again.
    unsafe {
        let state = std::mem::replace(&mut (*s).state, std::ptr::null_mut());
        if state.is_null() {
            return ERROR;
        }
        drop(Box::from_raw(state));
    }
    OK
}

pub fn register(syms: &mut HashMap<&'static str, usize>) {
    let all: [(&'static str, *const ()); 7] = [
        ("_compression_encode_buffer", encode_buffer as *const ()),
        ("_compression_decode_buffer", decode_buffer as *const ()),
        ("_compression_encode_scratch_buffer_size", scratch_size as *const ()),
        ("_compression_decode_scratch_buffer_size", scratch_size as *const ()),
        ("_compression_stream_init", stream_init as *const ()),
        ("_compression_stream_process", stream_process as *const ()),
        ("_compression_stream_destroy", stream_destroy as *const ()),
    ];
    syms.extend(all.map(|(n, f)| (n, f as usize)));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_packed_comes_back() {
        let mut data = b"The quick brown fox. ".repeat(500);
        data.extend((0..20_000u32).map(|i| (i.wrapping_mul(2_654_435_761) >> 13) as u8));
        data.extend(vec![0; 3000]);
        for kind in [LZ4, LZ4_RAW, ZLIB, LZMA, LZFSE] {
            for d in [&data[..], &data[..5], b"", &data[..300]] {
                if d.is_empty() && kind == LZ4_RAW {
                    continue;
                }
                let small = whole(d, kind, false).unwrap_or_else(|| panic!("{kind:#x}"));
                assert!(d.len() < 100 || small.len() < d.len(), "{kind:#x}");
                assert!(whole(&small, kind, true).is_some_and(|b| b == d), "{kind:#x} {}", d.len());
            }
            // In bits, with little room.
            let small = whole(&data, kind, false).unwrap();
            let mut s = Stream { to: std::ptr::null_mut(), room: 0, from: small.as_ptr(), n: 0, state: std::ptr::null_mut() };
            assert_eq!(stream_init(&mut s, 1, kind), OK);
            let (mut out, mut given, mut buffer) = (Vec::<u8>::new(), 0, [0u8; 777]);
            loop {
                if s.n == 0 {
                    s.n = 1000.min(small.len() - given);
                    given += s.n;
                }
                (s.to, s.room) = (buffer.as_mut_ptr(), buffer.len());
                let r = stream_process(&mut s, (given == small.len()) as c_int);
                out.extend(&buffer[..buffer.len() - s.room]);
                assert_ne!(r, ERROR, "{kind:#x}");
                if r == END {
                    break;
                }
            }
            assert!(out == data, "{kind:#x}");
            stream_destroy(&mut s);
        }
    }
}
