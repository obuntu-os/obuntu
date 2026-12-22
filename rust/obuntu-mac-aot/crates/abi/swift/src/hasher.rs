//! `Hasher`: SipHash-1-3 over the bytes fed to it, keyed per process and by a seed.
//!
//! Compiled code holds the 72-byte struct but only touches it through these functions. It
//! does inline *how* standard types feed it, and mixes the one-shot `_hash(seed:…)` forms
//! with the streaming ones, so all of them must agree on every byte.

use crate::stdlib::SwiftString;
use crate::swiftcc::SwiftFrame;
use std::borrow::Cow;
use std::collections::HashMap;
use std::ffi::{c_char, c_void};
use std::hash::{BuildHasher, Hasher as _};
use std::sync::OnceLock;

/// `Swift.Hasher`.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct SwiftHasher {
    /// Bytes not compressed yet, lowest first, and the byte count (mod 256) in the top byte.
    tail: u64,
    v: [u64; 4],
    reserved: [u64; 4],
}

const TAIL_BITS: u64 = (1 << 56) - 1;

/// The process's random key.
fn process_key() -> [u64; 2] {
    static K: OnceLock<[u64; 2]> = OnceLock::new();
    *K.get_or_init(|| {
        let random = std::collections::hash_map::RandomState::new();
        [0u8, 1].map(|i| {
            let mut h = random.build_hasher();
            h.write_u8(i);
            h.finish()
        })
    })
}

fn round(v: &mut [u64; 4]) {
    v[0] = v[0].wrapping_add(v[1]);
    v[1] = v[1].rotate_left(13) ^ v[0];
    v[0] = v[0].rotate_left(32);
    v[2] = v[2].wrapping_add(v[3]);
    v[3] = v[3].rotate_left(16) ^ v[2];
    v[0] = v[0].wrapping_add(v[3]);
    v[3] = v[3].rotate_left(21) ^ v[0];
    v[2] = v[2].wrapping_add(v[1]);
    v[1] = v[1].rotate_left(17) ^ v[2];
    v[2] = v[2].rotate_left(32);
}

impl SwiftHasher {
    fn with_key(k0: u64, k1: u64) -> SwiftHasher {
        let v = [k0 ^ 0x736f_6d65_7073_6575, k1 ^ 0x646f_7261_6e64_6f6d, k0 ^ 0x6c79_6765_6e65_7261, k1 ^ 0x7465_6462_7974_6573];
        SwiftHasher { tail: 0, v, reserved: [0; 4] }
    }
    pub fn new(seed: u64) -> SwiftHasher {
        let [k0, k1] = process_key();
        SwiftHasher::with_key(k0 ^ seed, k1)
    }
    /// The hasher at `p`.
    pub fn at<'a>(p: u64) -> &'a mut SwiftHasher {
        unsafe { &mut *(p as *mut SwiftHasher) }
    }
    fn compress(&mut self, word: u64) {
        self.v[3] ^= word;
        round(&mut self.v);
        self.v[0] ^= word;
    }
    /// Feeds the low `size` (1 to 8) bytes of `bits`; the others are zero.
    fn feed(&mut self, bits: u64, size: u64) {
        let count = self.tail >> 56;
        let used = count & 7;
        let pending = self.tail & TAIL_BITS | bits << (8 * used);
        let rest = if used + size >= 8 {
            self.compress(pending);
            if used == 0 { 0 } else { bits >> (8 * (8 - used)) }
        } else {
            pending
        };
        self.tail = rest | (count + size) << 56;
    }
    pub fn u64(&mut self, v: u64) {
        self.feed(v, 8);
    }
    pub fn u32(&mut self, v: u32) {
        self.feed(v as u64, 4);
    }
    pub fn u16(&mut self, v: u16) {
        self.feed(v as u64, 2);
    }
    pub fn u8(&mut self, v: u8) {
        self.feed(v as u64, 1);
    }
    pub fn bytes(&mut self, bytes: &[u8]) {
        for chunk in bytes.chunks(8) {
            let mut word = [0; 8];
            word[..chunk.len()].copy_from_slice(chunk);
            self.feed(u64::from_le_bytes(word), chunk.len() as u64);
        }
    }
    /// A string's contents: canonically equivalent strings are equal, so they hash the same.
    pub fn string(&mut self, s: &str) {
        self.bytes(canonical(s).as_bytes());
        self.u8(0xff);
    }
    /// The hash of what was fed; the hasher is used up.
    pub fn finish(&mut self) -> u64 {
        self.compress(self.tail);
        self.v[2] ^= 0xff;
        for _ in 0..3 {
            round(&mut self.v);
        }
        self.v[0] ^ self.v[1] ^ self.v[2] ^ self.v[3]
    }
}

/// Feeds one word to the hasher at `hasher`.
pub fn hasher_mix_u64(hasher: *mut SwiftHasher, val: u64) {
    SwiftHasher::at(hasher as u64).u64(val);
}

/// `Hasher._hash(seed:_:)`: the hash of one word.
pub fn hash_u64(seed: u64, v: u64) -> u64 {
    let mut h = SwiftHasher::new(seed);
    h.u64(v);
    h.finish()
}

// --- Canonical equivalence ---

/// `s` in Normalization Form C, whose bytes decide equality, order and hash of strings.
pub fn canonical(s: &str) -> Cow<'_, str> {
    // Nothing below U+0300 composes, decomposes to something else, or reorders.
    if s.chars().all(|c| c < '\u{300}') {
        return Cow::Borrowed(s);
    }
    match normalize(s) {
        Some(n) => Cow::Owned(n),
        None => Cow::Borrowed(s),
    }
}

/// NFC by GLib's Unicode tables.
fn normalize(s: &str) -> Option<String> {
    extern "C" {
        fn dlopen(name: *const c_char, flags: i32) -> *mut c_void;
        fn dlsym(handle: *mut c_void, name: *const c_char) -> *mut c_void;
    }
    const RTLD_NOW: i32 = 2;
    /// `G_NORMALIZE_NFC`.
    const NFC: i32 = 1;
    type Normalize = unsafe extern "C" fn(*const c_char, isize, i32) -> *mut c_char;
    type Free = unsafe extern "C" fn(*mut c_char);
    static FUNCTIONS: OnceLock<Option<(Normalize, Free)>> = OnceLock::new();
    let &(normalize, free) = FUNCTIONS
        .get_or_init(|| unsafe {
            let glib = dlopen(c"libglib-2.0.so.0".as_ptr(), RTLD_NOW);
            let find = |name: &std::ffi::CStr| if glib.is_null() { std::ptr::null_mut() } else { dlsym(glib, name.as_ptr()) };
            let (n, f) = (find(c"g_utf8_normalize"), find(c"g_free"));
            if n.is_null() || f.is_null() {
                eprintln!("[swift] libglib-2.0.so.0 is missing: strings are compared without canonical equivalence");
                return None;
            }
            Some((std::mem::transmute::<*mut c_void, Normalize>(n), std::mem::transmute::<*mut c_void, Free>(f)))
        })
        .as_ref()?;
    // GLib stops at a NUL, which a Swift string may contain.
    let parts: Option<Vec<String>> = s
        .split('\0')
        .map(|part| unsafe {
            let out = normalize(part.as_ptr() as *const c_char, part.len() as isize, NFC);
            if out.is_null() {
                return None;
            }
            let text = std::ffi::CStr::from_ptr(out).to_string_lossy().into_owned();
            free(out);
            Some(text)
        })
        .collect();
    Some(parts?.join("\0"))
}

/// The order of two strings, equal when they are canonically equivalent.
pub fn compare_strings(a: &str, b: &str) -> std::cmp::Ordering {
    canonical(a).as_bytes().cmp(canonical(b).as_bytes())
}

// --- Symbols ---

fn make(f: &mut SwiftFrame, seed: u64) {
    unsafe { *(f.indirect as *mut SwiftHasher) = SwiftHasher::new(seed) };
}
// Hasher.init(_seed:): arg0 = seed, indirect result
extern "C" fn body_init_seed(f: &mut SwiftFrame) {
    make(f, f.arg(0));
}
crate::swift_entry!(obuntu_aot_hasher_init_seed, body_init_seed);
// Hasher.init()
extern "C" fn body_init(f: &mut SwiftFrame) {
    make(f, 0);
}
crate::swift_entry!(obuntu_aot_hasher_init, body_init);
// Hasher._combine(_:): self = &hasher, arg0 = the integer, SIZE bytes wide
extern "C" fn body_combine<const SIZE: u64>(f: &mut SwiftFrame) {
    let bits = f.arg(0) & (u64::MAX >> (64 - 8 * SIZE));
    SwiftHasher::at(f.self_).feed(bits, SIZE);
}
crate::swift_entry!(obuntu_aot_hasher_combine_8, body_combine::<1>);
crate::swift_entry!(obuntu_aot_hasher_combine_16, body_combine::<2>);
crate::swift_entry!(obuntu_aot_hasher_combine_32, body_combine::<4>);
crate::swift_entry!(obuntu_aot_hasher_combine_64, body_combine::<8>);
/// The bytes between `start` and `end`, as an `UnsafeRawBufferPointer` holds them.
fn raw_buffer<'a>(start: u64, end: u64) -> &'a [u8] {
    if start == 0 {
        return &[];
    }
    unsafe { std::slice::from_raw_parts(start as *const u8, (end - start) as usize) }
}
// Hasher._combine(bytes:) / combine(bytes:): self = &hasher, arg0/1 = start and end
extern "C" fn body_combine_bytes(f: &mut SwiftFrame) {
    SwiftHasher::at(f.self_).bytes(raw_buffer(f.arg(0), f.arg(1)));
}
crate::swift_entry!(obuntu_aot_hasher_combine_bytes, body_combine_bytes);
// Hasher._finalize() / finalize(): self = &hasher
extern "C" fn body_finalize(f: &mut SwiftFrame) {
    f.ret1(SwiftHasher::at(f.self_).finish());
}
crate::swift_entry!(obuntu_aot_hasher_finalize, body_finalize);
// static Hasher._hash(seed:_:): arg0 = seed, arg1 = a UInt or UInt64
extern "C" fn body_hash_word(f: &mut SwiftFrame) {
    f.ret1(hash_u64(f.arg(0), f.arg(1)));
}
crate::swift_entry!(obuntu_aot_hasher_hash_word, body_hash_word);
// static Hasher._hash(seed:bytes:count:): arg0 = seed, arg1 = up to 7 bytes, arg2 = how many
extern "C" fn body_hash_bytes(f: &mut SwiftFrame) {
    let mut h = SwiftHasher::new(f.arg(0));
    h.bytes(&f.arg(1).to_le_bytes()[..(f.arg(2) as usize).min(8)]);
    f.ret1(h.finish());
}
crate::swift_entry!(obuntu_aot_hasher_hash_bytes, body_hash_bytes);
// static Hasher._hash(seed:bytes:): arg0 = seed, arg1/2 = start and end
extern "C" fn body_hash_buffer(f: &mut SwiftFrame) {
    let mut h = SwiftHasher::new(f.arg(0));
    h.bytes(raw_buffer(f.arg(1), f.arg(2)));
    f.ret1(h.finish());
}
crate::swift_entry!(obuntu_aot_hasher_hash_buffer, body_hash_buffer);

/// `String.==`.
pub extern "C" fn swift_string_equal(a: SwiftString, b: SwiftString) -> bool {
    // Identical words are the same string, whatever it is.
    (a.count_and_flags, a.object) == (b.count_and_flags, b.object)
        || compare_strings(&a.to_utf8_string(), &b.to_utf8_string()).is_eq()
}

pub fn register_symbols(syms: &mut HashMap<&'static str, usize>) {
    use crate::swift_entry_addr as addr;
    syms.extend([
        ("_$ss6HasherV5_seedABSi_tcfC", addr!(obuntu_aot_hasher_init_seed)),
        ("_$ss6HasherVABycfC", addr!(obuntu_aot_hasher_init)),
        ("_$ss6HasherV8_combineyySuF", addr!(obuntu_aot_hasher_combine_64)),
        ("_$ss6HasherV8_combineyys5UInt8VF", addr!(obuntu_aot_hasher_combine_8)),
        ("_$ss6HasherV8_combineyys6UInt16VF", addr!(obuntu_aot_hasher_combine_16)),
        ("_$ss6HasherV8_combineyys6UInt32VF", addr!(obuntu_aot_hasher_combine_32)),
        ("_$ss6HasherV8_combineyys6UInt64VF", addr!(obuntu_aot_hasher_combine_64)),
        ("_$ss6HasherV8_combine5bytesySW_tF", addr!(obuntu_aot_hasher_combine_bytes)),
        ("_$ss6HasherV7combine5bytesySW_tF", addr!(obuntu_aot_hasher_combine_bytes)),
        ("_$ss6HasherV9_finalizeSiyF", addr!(obuntu_aot_hasher_finalize)),
        ("_$ss6HasherV8finalizeSiyF", addr!(obuntu_aot_hasher_finalize)),
        ("_$ss6HasherV5_hash4seed_S2i_SutFZ", addr!(obuntu_aot_hasher_hash_word)),
        ("_$ss6HasherV5_hash4seed_S2i_s6UInt64VtFZ", addr!(obuntu_aot_hasher_hash_word)),
        ("_$ss6HasherV5_hash4seed5bytes5countS2i_s6UInt64VSitFZ", addr!(obuntu_aot_hasher_hash_bytes)),
        ("_$ss6HasherV5_hash4seed5bytesS2i_SWtFZ", addr!(obuntu_aot_hasher_hash_buffer)),
    ]);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_is_siphash_1_3() {
        // Rust's (deprecated) `SipHasher13` predecessor is 2-4, but `DefaultHasher` is
        // SipHash-1-3 with a zero key.
        let bytes: Vec<u8> = (0..40).collect();
        for n in 0..bytes.len() {
            let mut reference = std::collections::hash_map::DefaultHasher::new();
            reference.write(&bytes[..n]);
            let mut h = SwiftHasher::with_key(0, 0);
            h.bytes(&bytes[..n]);
            assert_eq!(h.finish(), reference.finish(), "{n} bytes");
        }
    }

    #[test]
    fn pieces_of_any_size_make_the_same_stream() {
        let mut whole = SwiftHasher::new(5);
        whole.bytes(&[1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17]);
        let mut pieces = SwiftHasher::new(5);
        pieces.u8(1);
        pieces.u16(0x0302);
        pieces.u64(0x0b0a_0908_0706_0504);
        pieces.u32(0x0f0e_0d0c);
        pieces.bytes(&[16, 17]);
        assert_eq!(whole.finish(), pieces.finish());
        assert_ne!(hash_u64(1, 7), hash_u64(2, 7), "the seed matters");
        assert_eq!(std::mem::size_of::<SwiftHasher>(), 72);
    }

    #[test]
    fn strings_compare_and_hash_by_canonical_equivalence() {
        let hash = |s: &str| {
            let mut h = SwiftHasher::new(0);
            h.string(s);
            h.finish()
        };
        // é, composed and decomposed; Å and the ångström sign; Hangul; a NUL in between
        for (a, b) in [("caf\u{e9}", "cafe\u{301}"), ("\u{c5}", "\u{212b}"), ("\u{ac00}", "\u{1100}\u{1161}"), ("a\0\u{e9}", "a\0e\u{301}")] {
            assert!(compare_strings(a, b).is_eq(), "{a:?}");
            assert_eq!(hash(a), hash(b));
            assert!(swift_string_equal(SwiftString::from_bytes(a.as_bytes()), SwiftString::from_bytes(b.as_bytes())));
        }
        assert!(compare_strings("a", "b").is_lt());
        assert_ne!(hash("ab"), hash("ba"));
    }
}
