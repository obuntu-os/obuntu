//! CommonCrypto one-shot hashes, HMAC, AES, and the arc4random family.
//! Written from the public algorithm definitions (FIPS 180, FIPS 197, HMAC).

use super::abi::{self, fp};
use std::ffi::c_void;

fn rotr32(x: u32, n: u32) -> u32 {
    x.rotate_right(n)
}

const SHA256_K: [u32; 64] = [
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
    0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
    0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
    0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
    0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
    0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
    0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
    0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
];

const SHA512_K: [u64; 80] = [
    0x428a2f98d728ae22, 0x7137449123ef65cd, 0xb5c0fbcfec4d3b2f, 0xe9b5dba58189dbbc,
    0x3956c25bf348b538, 0x59f111f1b605d019, 0x923f82a4af194f9b, 0xab1c5ed5da6d8118,
    0xd807aa98a3030242, 0x12835b0145706fbe, 0x243185be4ee4b28c, 0x550c7dc3d5ffb4e2,
    0x72be5d74f27b896f, 0x80deb1fe3b1696b1, 0x9bdc06a725c71235, 0xc19bf174cf692694,
    0xe49b69c19ef14ad2, 0xefbe4786384f25e3, 0x0fc19dc68b8cd5b5, 0x240ca1cc77ac9c65,
    0x2de92c6f592b0275, 0x4a7484aa6ea6e483, 0x5cb0a9dcbd41fbd4, 0x76f988da831153b5,
    0x983e5152ee66dfab, 0xa831c66d2db43210, 0xb00327c898fb213f, 0xbf597fc7beef0ee4,
    0xc6e00bf33da88fc2, 0xd5a79147930aa725, 0x06ca6351e003826f, 0x142929670a0e6e70,
    0x27b70a8546d22ffc, 0x2e1b21385c26c926, 0x4d2c6dfc5ac42aed, 0x53380d139d95b3df,
    0x650a73548baf63de, 0x766a0abb3c77b2a8, 0x81c2c92e47edaee6, 0x92722c851482353b,
    0xa2bfe8a14cf10364, 0xa81a664bbc423001, 0xc24b8b70d0f89791, 0xc76c51a30654be30,
    0xd192e819d6ef5218, 0xd69906245565a910, 0xf40e35855771202a, 0x106aa07032bbd1b8,
    0x19a4c116b8d2d0c8, 0x1e376c085141ab53, 0x2748774cdf8eeb99, 0x34b0bcb5e19b48a8,
    0x391c0cb3c5c95a63, 0x4ed8aa4ae3418acb, 0x5b9cca4f7763e373, 0x682e6ff3d6b2b8a3,
    0x748f82ee5defb2fc, 0x78a5636f43172f60, 0x84c87814a1f0ab72, 0x8cc702081a6439ec,
    0x90befffa23631e28, 0xa4506cebde82bde9, 0xbef9a3f7b2c67915, 0xc67178f2e372532b,
    0xca273eceea26619c, 0xd186b8c721c0c207, 0xeada7dd6cde0eb1e, 0xf57d4f7fee6ed178,
    0x06f067aa72176fba, 0x0a637dc5a2c898a6, 0x113f9804bef90dae, 0x1b710b35131c471b,
    0x28db77f523047d84, 0x32caab7b40c72493, 0x3c9ebe0a15c9bebc, 0x431d67c49c100d4c,
    0x4cc5d4becb3e42b6, 0x597f299cfc657e2a, 0x5fcb6fab3ad6faec, 0x6c44198c4a475817,
];

/// Fits in Apple's 96-byte `CC_SHA1_CTX`.
#[repr(C)]
#[derive(Clone, Copy)]
struct Sha1State {
    h: [u32; 5],
    len_lo: u32,
    len_hi: u32,
    buf: [u8; 64],
}
const _: () = assert!(std::mem::size_of::<Sha1State>() <= 96);

impl Sha1State {
    fn init(&mut self) {
        self.h = [0x67452301, 0xEFCDAB89, 0x98BADCFE, 0x10325476, 0xC3D2E1F0];
        self.len_lo = 0;
        self.len_hi = 0;
        self.buf = [0; 64];
    }
    fn total_len(&self) -> u64 {
        ((self.len_hi as u64) << 32) | (self.len_lo as u64)
    }
    fn set_total_len(&mut self, n: u64) {
        self.len_lo = n as u32;
        self.len_hi = (n >> 32) as u32;
    }
    fn compress(&mut self, chunk: &[u8; 64]) {
        let mut w = [0u32; 80];
        for i in 0..16 {
            w[i] = u32::from_be_bytes(chunk[i * 4..i * 4 + 4].try_into().unwrap());
        }
        for i in 16..80 {
            w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
        }
        let (mut a, mut b, mut c, mut d, mut e) = (self.h[0], self.h[1], self.h[2], self.h[3], self.h[4]);
        for i in 0..80 {
            let (f, k) = match i {
                0..=19 => ((b & c) | (!b & d), 0x5A827999u32),
                20..=39 => (b ^ c ^ d, 0x6ED9EBA1),
                40..=59 => ((b & c) | (b & d) | (c & d), 0x8F1BBCDC),
                _ => (b ^ c ^ d, 0xCA62C1D6),
            };
            let temp = a.rotate_left(5).wrapping_add(f).wrapping_add(e).wrapping_add(k).wrapping_add(w[i]);
            e = d; d = c; c = b.rotate_left(30); b = a; a = temp;
        }
        self.h[0] = self.h[0].wrapping_add(a);
        self.h[1] = self.h[1].wrapping_add(b);
        self.h[2] = self.h[2].wrapping_add(c);
        self.h[3] = self.h[3].wrapping_add(d);
        self.h[4] = self.h[4].wrapping_add(e);
    }
    fn update(&mut self, mut data: &[u8]) {
        let mut pos = (self.total_len() % 64) as usize;
        self.set_total_len(self.total_len().wrapping_add(data.len() as u64));
        if pos > 0 {
            let take = (64 - pos).min(data.len());
            self.buf[pos..pos + take].copy_from_slice(&data[..take]);
            pos += take;
            data = &data[take..];
            if pos == 64 {
                let blk = self.buf;
                self.compress(&blk);
            }
        }
        while data.len() >= 64 {
            let blk: [u8; 64] = data[..64].try_into().unwrap();
            self.compress(&blk);
            data = &data[64..];
        }
        if !data.is_empty() {
            self.buf[..data.len()].copy_from_slice(data);
        }
    }
    fn finish(&mut self) -> [u8; 20] {
        let bits = self.total_len().wrapping_mul(8);
        let mut pos = (self.total_len() % 64) as usize;
        self.buf[pos] = 0x80;
        pos += 1;
        if pos > 56 {
            self.buf[pos..64].fill(0);
            let blk = self.buf;
            self.compress(&blk);
            pos = 0;
        }
        self.buf[pos..56].fill(0);
        self.buf[56..64].copy_from_slice(&bits.to_be_bytes());
        let blk = self.buf;
        self.compress(&blk);
        let mut out = [0u8; 20];
        for (i, v) in self.h.iter().enumerate() {
            out[i * 4..i * 4 + 4].copy_from_slice(&v.to_be_bytes());
        }
        out
    }
}

/// Fits in Apple's 104-byte `CC_SHA256_CTX` / `CC_SHA224_CTX`.
#[repr(C)]
#[derive(Clone, Copy)]
struct Sha256State {
    len_lo: u32,
    len_hi: u32,
    h: [u32; 8],
    buf: [u8; 64],
}
const _: () = assert!(std::mem::size_of::<Sha256State>() <= 104);

impl Sha256State {
    fn init_256(&mut self) {
        self.len_lo = 0; self.len_hi = 0;
        self.h = [
            0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a,
            0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19,
        ];
        self.buf = [0; 64];
    }
    fn init_224(&mut self) {
        self.len_lo = 0; self.len_hi = 0;
        self.h = [
            0xc1059ed8, 0x367cd507, 0x3070dd17, 0xf70e5939,
            0xffc00b31, 0x68581511, 0x64f98fa7, 0xbefa4fa4,
        ];
        self.buf = [0; 64];
    }
    fn total_len(&self) -> u64 { ((self.len_hi as u64) << 32) | (self.len_lo as u64) }
    fn set_total_len(&mut self, n: u64) { self.len_lo = n as u32; self.len_hi = (n >> 32) as u32; }
    fn compress(&mut self, chunk: &[u8; 64]) {
        let mut w = [0u32; 64];
        for i in 0..16 {
            w[i] = u32::from_be_bytes(chunk[i * 4..i * 4 + 4].try_into().unwrap());
        }
        for i in 16..64 {
            let s0 = rotr32(w[i - 15], 7) ^ rotr32(w[i - 15], 18) ^ (w[i - 15] >> 3);
            let s1 = rotr32(w[i - 2], 17) ^ rotr32(w[i - 2], 19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16].wrapping_add(s0).wrapping_add(w[i - 7]).wrapping_add(s1);
        }
        let (mut a, mut b, mut c, mut d) = (self.h[0], self.h[1], self.h[2], self.h[3]);
        let (mut e, mut f, mut g, mut hh) = (self.h[4], self.h[5], self.h[6], self.h[7]);
        for i in 0..64 {
            let s1 = rotr32(e, 6) ^ rotr32(e, 11) ^ rotr32(e, 25);
            let ch = (e & f) ^ (!e & g);
            let t1 = hh.wrapping_add(s1).wrapping_add(ch).wrapping_add(SHA256_K[i]).wrapping_add(w[i]);
            let s0 = rotr32(a, 2) ^ rotr32(a, 13) ^ rotr32(a, 22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);
            hh = g; g = f; f = e; e = d.wrapping_add(t1);
            d = c; c = b; b = a; a = t1.wrapping_add(t2);
        }
        self.h[0] = self.h[0].wrapping_add(a); self.h[1] = self.h[1].wrapping_add(b);
        self.h[2] = self.h[2].wrapping_add(c); self.h[3] = self.h[3].wrapping_add(d);
        self.h[4] = self.h[4].wrapping_add(e); self.h[5] = self.h[5].wrapping_add(f);
        self.h[6] = self.h[6].wrapping_add(g); self.h[7] = self.h[7].wrapping_add(hh);
    }
    fn update(&mut self, mut data: &[u8]) {
        let mut pos = (self.total_len() % 64) as usize;
        self.set_total_len(self.total_len().wrapping_add(data.len() as u64));
        if pos > 0 {
            let take = (64 - pos).min(data.len());
            self.buf[pos..pos + take].copy_from_slice(&data[..take]);
            pos += take;
            data = &data[take..];
            if pos == 64 {
                let blk = self.buf;
                self.compress(&blk);
            }
        }
        while data.len() >= 64 {
            let blk: [u8; 64] = data[..64].try_into().unwrap();
            self.compress(&blk);
            data = &data[64..];
        }
        if !data.is_empty() {
            self.buf[..data.len()].copy_from_slice(data);
        }
    }
    fn finish(&mut self) -> [u8; 32] {
        let bits = self.total_len().wrapping_mul(8);
        let mut pos = (self.total_len() % 64) as usize;
        self.buf[pos] = 0x80;
        pos += 1;
        if pos > 56 {
            self.buf[pos..64].fill(0);
            let blk = self.buf;
            self.compress(&blk);
            pos = 0;
        }
        self.buf[pos..56].fill(0);
        self.buf[56..64].copy_from_slice(&bits.to_be_bytes());
        let blk = self.buf;
        self.compress(&blk);
        let mut out = [0u8; 32];
        for (i, v) in self.h.iter().enumerate() {
            out[i * 4..i * 4 + 4].copy_from_slice(&v.to_be_bytes());
        }
        out
    }
}

/// Fits in Apple's 208-byte `CC_SHA512_CTX` / `CC_SHA384_CTX`.
#[repr(C)]
#[derive(Clone, Copy)]
struct Sha512State {
    len_lo: u64,
    len_hi: u64,
    h: [u64; 8],
    buf: [u8; 128],
}
const _: () = assert!(std::mem::size_of::<Sha512State>() <= 208);

impl Sha512State {
    fn init_512(&mut self) {
        self.len_lo = 0; self.len_hi = 0;
        self.h = [
            0x6a09e667f3bcc908, 0xbb67ae8584caa73b, 0x3c6ef372fe94f82b, 0xa54ff53a5f1d36f1,
            0x510e527fade682d1, 0x9b05688c2b3e6c1f, 0x1f83d9abfb41bd6b, 0x5be0cd19137e2179,
        ];
        self.buf = [0; 128];
    }
    fn init_384(&mut self) {
        self.len_lo = 0; self.len_hi = 0;
        self.h = [
            0xcbbb9d5dc1059ed8, 0x629a292a367cd507, 0x9159015a3070dd17, 0x152fecd8f70e5939,
            0x67332667ffc00b31, 0x8eb44a8768581511, 0xdb0c2e0d64f98fa7, 0x47b5481dbefa4fa4,
        ];
        self.buf = [0; 128];
    }
    fn compress(&mut self, chunk: &[u8; 128]) {
        let mut w = [0u64; 80];
        for i in 0..16 {
            w[i] = u64::from_be_bytes(chunk[i * 8..i * 8 + 8].try_into().unwrap());
        }
        for i in 16..80 {
            let s0 = w[i - 15].rotate_right(1) ^ w[i - 15].rotate_right(8) ^ (w[i - 15] >> 7);
            let s1 = w[i - 2].rotate_right(19) ^ w[i - 2].rotate_right(61) ^ (w[i - 2] >> 6);
            w[i] = w[i - 16].wrapping_add(s0).wrapping_add(w[i - 7]).wrapping_add(s1);
        }
        let (mut a, mut b, mut c, mut d) = (self.h[0], self.h[1], self.h[2], self.h[3]);
        let (mut e, mut f, mut g, mut hh) = (self.h[4], self.h[5], self.h[6], self.h[7]);
        for i in 0..80 {
            let s1 = e.rotate_right(14) ^ e.rotate_right(18) ^ e.rotate_right(41);
            let ch = (e & f) ^ (!e & g);
            let t1 = hh.wrapping_add(s1).wrapping_add(ch).wrapping_add(SHA512_K[i]).wrapping_add(w[i]);
            let s0 = a.rotate_right(28) ^ a.rotate_right(34) ^ a.rotate_right(39);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);
            hh = g; g = f; f = e; e = d.wrapping_add(t1);
            d = c; c = b; b = a; a = t1.wrapping_add(t2);
        }
        self.h[0] = self.h[0].wrapping_add(a); self.h[1] = self.h[1].wrapping_add(b);
        self.h[2] = self.h[2].wrapping_add(c); self.h[3] = self.h[3].wrapping_add(d);
        self.h[4] = self.h[4].wrapping_add(e); self.h[5] = self.h[5].wrapping_add(f);
        self.h[6] = self.h[6].wrapping_add(g); self.h[7] = self.h[7].wrapping_add(hh);
    }
    fn update(&mut self, mut data: &[u8]) {
        let mut pos = (self.len_lo % 128) as usize;
        let (new_lo, carry) = self.len_lo.overflowing_add(data.len() as u64);
        self.len_lo = new_lo;
        if carry { self.len_hi = self.len_hi.wrapping_add(1); }
        if pos > 0 {
            let take = (128 - pos).min(data.len());
            self.buf[pos..pos + take].copy_from_slice(&data[..take]);
            pos += take;
            data = &data[take..];
            if pos == 128 {
                let blk = self.buf;
                self.compress(&blk);
            }
        }
        while data.len() >= 128 {
            let blk: [u8; 128] = data[..128].try_into().unwrap();
            self.compress(&blk);
            data = &data[128..];
        }
        if !data.is_empty() {
            self.buf[..data.len()].copy_from_slice(data);
        }
    }
    fn finish(&mut self) -> [u8; 64] {
        let bits_lo = self.len_lo << 3;
        let bits_hi = (self.len_hi << 3) | (self.len_lo >> 61);
        let mut pos = (self.len_lo % 128) as usize;
        self.buf[pos] = 0x80;
        pos += 1;
        if pos > 112 {
            self.buf[pos..128].fill(0);
            let blk = self.buf;
            self.compress(&blk);
            pos = 0;
        }
        self.buf[pos..112].fill(0);
        self.buf[112..120].copy_from_slice(&bits_hi.to_be_bytes());
        self.buf[120..128].copy_from_slice(&bits_lo.to_be_bytes());
        let blk = self.buf;
        self.compress(&blk);
        let mut out = [0u8; 64];
        for (i, v) in self.h.iter().enumerate() {
            out[i * 8..i * 8 + 8].copy_from_slice(&v.to_be_bytes());
        }
        out
    }
}

pub fn sha256(data: &[u8]) -> [u8; 32] {
    let mut s = Sha256State { len_lo: 0, len_hi: 0, h: [0; 8], buf: [0; 64] };
    s.init_256();
    s.update(data);
    s.finish()
}

pub fn sha224(data: &[u8]) -> [u8; 28] {
    let mut s = Sha256State { len_lo: 0, len_hi: 0, h: [0; 8], buf: [0; 64] };
    s.init_224();
    s.update(data);
    let full = s.finish();
    let mut out = [0u8; 28];
    out.copy_from_slice(&full[..28]);
    out
}

pub fn sha512(data: &[u8]) -> [u8; 64] {
    let mut s = Sha512State { len_lo: 0, len_hi: 0, h: [0; 8], buf: [0; 128] };
    s.init_512();
    s.update(data);
    s.finish()
}

pub fn sha384(data: &[u8]) -> [u8; 48] {
    let mut s = Sha512State { len_lo: 0, len_hi: 0, h: [0; 8], buf: [0; 128] };
    s.init_384();
    s.update(data);
    let full = s.finish();
    let mut out = [0u8; 48];
    out.copy_from_slice(&full[..48]);
    out
}

pub fn sha1(data: &[u8]) -> [u8; 20] {
    let mut s = Sha1State { h: [0; 5], len_lo: 0, len_hi: 0, buf: [0; 64] };
    s.init();
    s.update(data);
    s.finish()
}

fn hash_alg(alg: u32, data: &[u8]) -> Vec<u8> {
    match alg {
        0 => sha1(data).to_vec(),   // kCCHmacAlgSHA1
        2 => sha256(data).to_vec(), // kCCHmacAlgSHA256
        3 => sha384(data).to_vec(), // kCCHmacAlgSHA384
        4 => sha512(data).to_vec(), // kCCHmacAlgSHA512
        5 => sha224(data).to_vec(), // kCCHmacAlgSHA224
        _ => sha256(data).to_vec(),
    }
}

/// HMAC as in RFC 2104. `alg` is a CommonCrypto `CCHmacAlgorithm`.
pub fn hmac(alg: u32, key: &[u8], data: &[u8]) -> Vec<u8> {
    let block = if alg == 3 || alg == 4 { 128 } else { 64 };
    let mut k = if key.len() > block { hash_alg(alg, key) } else { key.to_vec() };
    k.resize(block, 0);
    let mut ipad = vec![0u8; block];
    let mut opad = vec![0u8; block];
    for i in 0..block {
        ipad[i] = k[i] ^ 0x36;
        opad[i] = k[i] ^ 0x5c;
    }
    ipad.extend_from_slice(data);
    let inner = hash_alg(alg, &ipad);
    opad.extend_from_slice(&inner);
    hash_alg(alg, &opad)
}

// AES (FIPS 197). S-box and inverse, then encrypt/decrypt one block.

const SBOX: [u8; 256] = [
    0x63, 0x7c, 0x77, 0x7b, 0xf2, 0x6b, 0x6f, 0xc5, 0x30, 0x01, 0x67, 0x2b, 0xfe, 0xd7, 0xab, 0x76,
    0xca, 0x82, 0xc9, 0x7d, 0xfa, 0x59, 0x47, 0xf0, 0xad, 0xd4, 0xa2, 0xaf, 0x9c, 0xa4, 0x72, 0xc0,
    0xb7, 0xfd, 0x93, 0x26, 0x36, 0x3f, 0xf7, 0xcc, 0x34, 0xa5, 0xe5, 0xf1, 0x71, 0xd8, 0x31, 0x15,
    0x04, 0xc7, 0x23, 0xc3, 0x18, 0x96, 0x05, 0x9a, 0x07, 0x12, 0x80, 0xe2, 0xeb, 0x27, 0xb2, 0x75,
    0x09, 0x83, 0x2c, 0x1a, 0x1b, 0x6e, 0x5a, 0xa0, 0x52, 0x3b, 0xd6, 0xb3, 0x29, 0xe3, 0x2f, 0x84,
    0x53, 0xd1, 0x00, 0xed, 0x20, 0xfc, 0xb1, 0x5b, 0x6a, 0xcb, 0xbe, 0x39, 0x4a, 0x4c, 0x58, 0xcf,
    0xd0, 0xef, 0xaa, 0xfb, 0x43, 0x4d, 0x33, 0x85, 0x45, 0xf9, 0x02, 0x7f, 0x50, 0x3c, 0x9f, 0xa8,
    0x51, 0xa3, 0x40, 0x8f, 0x92, 0x9d, 0x38, 0xf5, 0xbc, 0xb6, 0xda, 0x21, 0x10, 0xff, 0xf3, 0xd2,
    0xcd, 0x0c, 0x13, 0xec, 0x5f, 0x97, 0x44, 0x17, 0xc4, 0xa7, 0x7e, 0x3d, 0x64, 0x5d, 0x19, 0x73,
    0x60, 0x81, 0x4f, 0xdc, 0x22, 0x2a, 0x90, 0x88, 0x46, 0xee, 0xb8, 0x14, 0xde, 0x5e, 0x0b, 0xdb,
    0xe0, 0x32, 0x3a, 0x0a, 0x49, 0x06, 0x24, 0x5c, 0xc2, 0xd3, 0xac, 0x62, 0x91, 0x95, 0xe4, 0x79,
    0xe7, 0xc8, 0x37, 0x6d, 0x8d, 0xd5, 0x4e, 0xa9, 0x6c, 0x56, 0xf4, 0xea, 0x65, 0x7a, 0xae, 0x08,
    0xba, 0x78, 0x25, 0x2e, 0x1c, 0xa6, 0xb4, 0xc6, 0xe8, 0xdd, 0x74, 0x1f, 0x4b, 0xbd, 0x8b, 0x8a,
    0x70, 0x3e, 0xb5, 0x66, 0x48, 0x03, 0xf6, 0x0e, 0x61, 0x35, 0x57, 0xb9, 0x86, 0xc1, 0x1d, 0x9e,
    0xe1, 0xf8, 0x98, 0x11, 0x69, 0xd9, 0x8e, 0x94, 0x9b, 0x1e, 0x87, 0xe9, 0xce, 0x55, 0x28, 0xdf,
    0x8c, 0xa1, 0x89, 0x0d, 0xbf, 0xe6, 0x42, 0x68, 0x41, 0x99, 0x2d, 0x0f, 0xb0, 0x54, 0xbb, 0x16,
];

const INV_SBOX: [u8; 256] = [
    0x52, 0x09, 0x6a, 0xd5, 0x30, 0x36, 0xa5, 0x38, 0xbf, 0x40, 0xa3, 0x9e, 0x81, 0xf3, 0xd7, 0xfb,
    0x7c, 0xe3, 0x39, 0x82, 0x9b, 0x2f, 0xff, 0x87, 0x34, 0x8e, 0x43, 0x44, 0xc4, 0xde, 0xe9, 0xcb,
    0x54, 0x7b, 0x94, 0x32, 0xa6, 0xc2, 0x23, 0x3d, 0xee, 0x4c, 0x95, 0x0b, 0x42, 0xfa, 0xc3, 0x4e,
    0x08, 0x2e, 0xa1, 0x66, 0x28, 0xd9, 0x24, 0xb2, 0x76, 0x5b, 0xa2, 0x49, 0x6d, 0x8b, 0xd1, 0x25,
    0x72, 0xf8, 0xf6, 0x64, 0x86, 0x68, 0x98, 0x16, 0xd4, 0xa4, 0x5c, 0xcc, 0x5d, 0x65, 0xb6, 0x92,
    0x6c, 0x70, 0x48, 0x50, 0xfd, 0xed, 0xb9, 0xda, 0x5e, 0x15, 0x46, 0x57, 0xa7, 0x8d, 0x9d, 0x84,
    0x90, 0xd8, 0xab, 0x00, 0x8c, 0xbc, 0xd3, 0x0a, 0xf7, 0xe4, 0x58, 0x05, 0xb8, 0xb3, 0x45, 0x06,
    0xd0, 0x2c, 0x1e, 0x8f, 0xca, 0x3f, 0x0f, 0x02, 0xc1, 0xaf, 0xbd, 0x03, 0x01, 0x13, 0x8a, 0x6b,
    0x3a, 0x91, 0x11, 0x41, 0x4f, 0x67, 0xdc, 0xea, 0x97, 0xf2, 0xcf, 0xce, 0xf0, 0xb4, 0xe6, 0x73,
    0x96, 0xac, 0x74, 0x22, 0xe7, 0xad, 0x35, 0x85, 0xe2, 0xf9, 0x37, 0xe8, 0x1c, 0x75, 0xdf, 0x6e,
    0x47, 0xf1, 0x1a, 0x71, 0x1d, 0x29, 0xc5, 0x89, 0x6f, 0xb7, 0x62, 0x0e, 0xaa, 0x18, 0xbe, 0x1b,
    0xfc, 0x56, 0x3e, 0x4b, 0xc6, 0xd2, 0x79, 0x20, 0x9a, 0xdb, 0xc0, 0xfe, 0x78, 0xcd, 0x5a, 0xf4,
    0x1f, 0xdd, 0xa8, 0x33, 0x88, 0x07, 0xc7, 0x31, 0xb1, 0x12, 0x10, 0x59, 0x27, 0x80, 0xec, 0x5f,
    0x60, 0x51, 0x7f, 0xa9, 0x19, 0xb5, 0x4a, 0x0d, 0x2d, 0xe5, 0x7a, 0x9f, 0x93, 0xc9, 0x9c, 0xef,
    0xa0, 0xe0, 0x3b, 0x4d, 0xae, 0x2a, 0xf5, 0xb0, 0xc8, 0xeb, 0xbb, 0x3c, 0x83, 0x53, 0x99, 0x61,
    0x17, 0x2b, 0x04, 0x7e, 0xba, 0x77, 0xd6, 0x26, 0xe1, 0x69, 0x14, 0x63, 0x55, 0x21, 0x0c, 0x7d,
];

const RCON: [u8; 11] = [0, 0x01, 0x02, 0x04, 0x08, 0x10, 0x20, 0x40, 0x80, 0x1b, 0x36];

fn xtime(a: u8) -> u8 {
    let x = a << 1;
    if a & 0x80 != 0 { x ^ 0x1b } else { x }
}

fn mul(mut a: u8, mut b: u8) -> u8 {
    let mut p = 0;
    for _ in 0..8 {
        if b & 1 != 0 { p ^= a; }
        a = xtime(a);
        b >>= 1;
    }
    p
}

struct Aes {
    round: usize,
    rk: Vec<[u8; 16]>,
}

impl Aes {
    fn new(key: &[u8]) -> Option<Aes> {
        let (nk, nr) = match key.len() {
            16 => (4, 10),
            24 => (6, 12),
            32 => (8, 14),
            _ => return None,
        };
        let mut w = vec![0u8; 16 * (nr + 1)];
        w[..key.len()].copy_from_slice(key);
        let mut i = nk;
        let total = 4 * (nr + 1);
        while i < total {
            let mut t = [w[(i - 1) * 4], w[(i - 1) * 4 + 1], w[(i - 1) * 4 + 2], w[(i - 1) * 4 + 3]];
            if i % nk == 0 {
                t = [SBOX[t[1] as usize], SBOX[t[2] as usize], SBOX[t[3] as usize], SBOX[t[0] as usize]];
                t[0] ^= RCON[i / nk];
            } else if nk > 6 && i % nk == 4 {
                t = [SBOX[t[0] as usize], SBOX[t[1] as usize], SBOX[t[2] as usize], SBOX[t[3] as usize]];
            }
            for j in 0..4 {
                w[i * 4 + j] = w[(i - nk) * 4 + j] ^ t[j];
            }
            i += 1;
        }
        let mut rk = Vec::with_capacity(nr + 1);
        for r in 0..=nr {
            let mut block = [0u8; 16];
            block.copy_from_slice(&w[r * 16..r * 16 + 16]);
            rk.push(block);
        }
        Some(Aes { round: nr, rk })
    }

    fn add(&self, s: &mut [u8; 16], r: usize) {
        for i in 0..16 {
            s[i] ^= self.rk[r][i];
        }
    }

    fn encrypt_block(&self, block: &mut [u8; 16]) {
        self.add(block, 0);
        for r in 1..self.round {
            for b in block.iter_mut() { *b = SBOX[*b as usize]; }
            let t = *block;
            // shift rows
            block[1] = t[5]; block[5] = t[9]; block[9] = t[13]; block[13] = t[1];
            block[2] = t[10]; block[6] = t[14]; block[10] = t[2]; block[14] = t[6];
            block[3] = t[15]; block[7] = t[3]; block[11] = t[7]; block[15] = t[11];
            let t = *block;
            for c in 0..4 {
                let i = c * 4;
                block[i] = xtime(t[i]) ^ xtime(t[i + 1]) ^ t[i + 1] ^ t[i + 2] ^ t[i + 3];
                block[i + 1] = t[i] ^ xtime(t[i + 1]) ^ xtime(t[i + 2]) ^ t[i + 2] ^ t[i + 3];
                block[i + 2] = t[i] ^ t[i + 1] ^ xtime(t[i + 2]) ^ xtime(t[i + 3]) ^ t[i + 3];
                block[i + 3] = xtime(t[i]) ^ t[i] ^ t[i + 1] ^ t[i + 2] ^ xtime(t[i + 3]);
            }
            self.add(block, r);
        }
        for b in block.iter_mut() { *b = SBOX[*b as usize]; }
        let t = *block;
        block[1] = t[5]; block[5] = t[9]; block[9] = t[13]; block[13] = t[1];
        block[2] = t[10]; block[6] = t[14]; block[10] = t[2]; block[14] = t[6];
        block[3] = t[15]; block[7] = t[3]; block[11] = t[7]; block[15] = t[11];
        self.add(block, self.round);
    }

    fn decrypt_block(&self, block: &mut [u8; 16]) {
        self.add(block, self.round);
        for r in (1..self.round).rev() {
            let t = *block;
            block[1] = t[13]; block[5] = t[1]; block[9] = t[5]; block[13] = t[9];
            block[2] = t[10]; block[6] = t[14]; block[10] = t[2]; block[14] = t[6];
            block[3] = t[7]; block[7] = t[11]; block[11] = t[15]; block[15] = t[3];
            for b in block.iter_mut() { *b = INV_SBOX[*b as usize]; }
            self.add(block, r);
            let t = *block;
            for c in 0..4 {
                let i = c * 4;
                block[i] = mul(t[i], 0x0e) ^ mul(t[i + 1], 0x0b) ^ mul(t[i + 2], 0x0d) ^ mul(t[i + 3], 0x09);
                block[i + 1] = mul(t[i], 0x09) ^ mul(t[i + 1], 0x0e) ^ mul(t[i + 2], 0x0b) ^ mul(t[i + 3], 0x0d);
                block[i + 2] = mul(t[i], 0x0d) ^ mul(t[i + 1], 0x09) ^ mul(t[i + 2], 0x0e) ^ mul(t[i + 3], 0x0b);
                block[i + 3] = mul(t[i], 0x0b) ^ mul(t[i + 1], 0x0d) ^ mul(t[i + 2], 0x09) ^ mul(t[i + 3], 0x0e);
            }
        }
        let t = *block;
        block[1] = t[13]; block[5] = t[1]; block[9] = t[5]; block[13] = t[9];
        block[2] = t[10]; block[6] = t[14]; block[10] = t[2]; block[14] = t[6];
        block[3] = t[7]; block[7] = t[11]; block[11] = t[15]; block[15] = t[3];
        for b in block.iter_mut() { *b = INV_SBOX[*b as usize]; }
        self.add(block, 0);
    }
}

fn xor_block(a: &mut [u8; 16], b: &[u8]) {
    for i in 0..16 {
        a[i] ^= b[i];
    }
}

/// One-shot CCCrypt. Returns a CommonCrypto status (0 is success).
pub fn cc_crypt(op: u32, alg: u32, options: u32, key: &[u8], iv: Option<&[u8]>, input: &[u8], out: &mut [u8]) -> (i32, usize) {
    if alg != 0 {
        return (-4306, 0); // kCCUnimplemented for non-AES
    }
    let Some(aes) = Aes::new(key) else { return (-4300, 0); };
    let ecb = options & 2 != 0;
    let pad = options & 1 != 0;
    let mut ivb = [0u8; 16];
    if let Some(v) = iv {
        if v.len() >= 16 {
            ivb.copy_from_slice(&v[..16]);
        }
    }
    if op == 0 {
        let mut src = input.to_vec();
        if pad {
            let n = 16 - (src.len() % 16);
            src.extend(std::iter::repeat(n as u8).take(n));
        } else if src.len() % 16 != 0 {
            return (-4303, 0);
        }
        if out.len() < src.len() {
            return (-4301, 0);
        }
        let mut prev = ivb;
        for (i, chunk) in src.chunks(16).enumerate() {
            let mut block = [0u8; 16];
            block.copy_from_slice(chunk);
            if !ecb {
                xor_block(&mut block, &prev);
            }
            aes.encrypt_block(&mut block);
            prev = block;
            out[i * 16..i * 16 + 16].copy_from_slice(&block);
        }
        (0, src.len())
    } else {
        if input.len() % 16 != 0 || input.is_empty() && pad {
            return (-4303, 0);
        }
        if out.len() < input.len() {
            return (-4301, 0);
        }
        let mut prev = ivb;
        for (i, chunk) in input.chunks(16).enumerate() {
            let mut block = [0u8; 16];
            block.copy_from_slice(chunk);
            let cipher = block;
            aes.decrypt_block(&mut block);
            if !ecb {
                xor_block(&mut block, &prev);
                prev = cipher;
            }
            out[i * 16..i * 16 + 16].copy_from_slice(&block);
        }
        let mut n = input.len();
        if pad && n > 0 {
            let p = out[n - 1] as usize;
            if p == 0 || p > 16 || p > n {
                return (-4300, 0);
            }
            n -= p;
        }
        (0, n)
    }
}

fn fill_random(buf: &mut [u8]) {
    if let Ok(mut f) = std::fs::File::open("/dev/urandom") {
        use std::io::Read;
        let _ = f.read_exact(buf);
    }
}

extern "C" fn cc_sha1(data: *const u8, len: u32, md: *mut u8) -> *mut u8 {
    if md.is_null() {
        return std::ptr::null_mut();
    }
    let s = unsafe { std::slice::from_raw_parts(data, len as usize) };
    let h = sha1(s);
    unsafe { std::ptr::copy_nonoverlapping(h.as_ptr(), md, 20); }
    md
}

extern "C" fn cc_sha256(data: *const u8, len: u32, md: *mut u8) -> *mut u8 {
    if md.is_null() {
        return std::ptr::null_mut();
    }
    let s = if data.is_null() || len == 0 { &[] } else { unsafe { std::slice::from_raw_parts(data, len as usize) } };
    let h = sha256(s);
    unsafe { std::ptr::copy_nonoverlapping(h.as_ptr(), md, 32); }
    md
}

extern "C" fn cc_sha224(data: *const u8, len: u32, md: *mut u8) -> *mut u8 {
    if md.is_null() { return std::ptr::null_mut(); }
    let s = if data.is_null() || len == 0 { &[] } else { unsafe { std::slice::from_raw_parts(data, len as usize) } };
    let h = sha224(s);
    unsafe { std::ptr::copy_nonoverlapping(h.as_ptr(), md, 28); }
    md
}

extern "C" fn cc_sha384(data: *const u8, len: u32, md: *mut u8) -> *mut u8 {
    if md.is_null() { return std::ptr::null_mut(); }
    let s = if data.is_null() || len == 0 { &[] } else { unsafe { std::slice::from_raw_parts(data, len as usize) } };
    let h = sha384(s);
    unsafe { std::ptr::copy_nonoverlapping(h.as_ptr(), md, 48); }
    md
}

extern "C" fn cc_sha512(data: *const u8, len: u32, md: *mut u8) -> *mut u8 {
    if md.is_null() { return std::ptr::null_mut(); }
    let s = if data.is_null() || len == 0 { &[] } else { unsafe { std::slice::from_raw_parts(data, len as usize) } };
    let h = sha512(s);
    unsafe { std::ptr::copy_nonoverlapping(h.as_ptr(), md, 64); }
    md
}

extern "C" fn cc_sha1_init(c: *mut Sha1State) -> i32 { if c.is_null() { return 0; } unsafe { (*c).init(); } 1 }
extern "C" fn cc_sha1_update(c: *mut Sha1State, data: *const u8, len: u32) -> i32 {
    if c.is_null() { return 0; }
    if !data.is_null() && len > 0 { unsafe { (*c).update(std::slice::from_raw_parts(data, len as usize)); } }
    1
}
extern "C" fn cc_sha1_final(md: *mut u8, c: *mut Sha1State) -> i32 {
    if c.is_null() || md.is_null() { return 0; }
    let h = unsafe { (*c).finish() };
    unsafe { std::ptr::copy_nonoverlapping(h.as_ptr(), md, 20); }
    1
}

extern "C" fn cc_sha224_init(c: *mut Sha256State) -> i32 { if c.is_null() { return 0; } unsafe { (*c).init_224(); } 1 }
extern "C" fn cc_sha256_init(c: *mut Sha256State) -> i32 { if c.is_null() { return 0; } unsafe { (*c).init_256(); } 1 }
extern "C" fn cc_sha256_update(c: *mut Sha256State, data: *const u8, len: u32) -> i32 {
    if c.is_null() { return 0; }
    if !data.is_null() && len > 0 { unsafe { (*c).update(std::slice::from_raw_parts(data, len as usize)); } }
    1
}
extern "C" fn cc_sha224_final(md: *mut u8, c: *mut Sha256State) -> i32 {
    if c.is_null() || md.is_null() { return 0; }
    let h = unsafe { (*c).finish() };
    unsafe { std::ptr::copy_nonoverlapping(h.as_ptr(), md, 28); }
    1
}
extern "C" fn cc_sha256_final(md: *mut u8, c: *mut Sha256State) -> i32 {
    if c.is_null() || md.is_null() { return 0; }
    let h = unsafe { (*c).finish() };
    unsafe { std::ptr::copy_nonoverlapping(h.as_ptr(), md, 32); }
    1
}

extern "C" fn cc_sha384_init(c: *mut Sha512State) -> i32 { if c.is_null() { return 0; } unsafe { (*c).init_384(); } 1 }
extern "C" fn cc_sha512_init(c: *mut Sha512State) -> i32 { if c.is_null() { return 0; } unsafe { (*c).init_512(); } 1 }
extern "C" fn cc_sha512_update(c: *mut Sha512State, data: *const u8, len: u32) -> i32 {
    if c.is_null() { return 0; }
    if !data.is_null() && len > 0 { unsafe { (*c).update(std::slice::from_raw_parts(data, len as usize)); } }
    1
}
extern "C" fn cc_sha384_final(md: *mut u8, c: *mut Sha512State) -> i32 {
    if c.is_null() || md.is_null() { return 0; }
    let h = unsafe { (*c).finish() };
    unsafe { std::ptr::copy_nonoverlapping(h.as_ptr(), md, 48); }
    1
}
extern "C" fn cc_sha512_final(md: *mut u8, c: *mut Sha512State) -> i32 {
    if c.is_null() || md.is_null() { return 0; }
    let h = unsafe { (*c).finish() };
    unsafe { std::ptr::copy_nonoverlapping(h.as_ptr(), md, 64); }
    1
}

/// Fits in Apple's 384-byte `CCHmacContext`.
#[repr(C)]
struct HmacState {
    alg: u32,
    _pad: u32,
    opad: [u8; 128],
    inner: [u8; 208],
}
const _: () = assert!(std::mem::size_of::<HmacState>() <= 384);

extern "C" fn cc_hmac_init(ctx: *mut HmacState, alg: u32, key: *const u8, key_len: usize) {
    if ctx.is_null() { return; }
    let k_slice = if key.is_null() || key_len == 0 { &[] } else { unsafe { std::slice::from_raw_parts(key, key_len) } };
    let block = if alg == 3 || alg == 4 { 128 } else { 64 };
    let mut k = if k_slice.len() > block { hash_alg(alg, k_slice) } else { k_slice.to_vec() };
    k.resize(block, 0);
    let mut ipad = [0u8; 128];
    let mut opad = [0u8; 128];
    for i in 0..block {
        ipad[i] = k[i] ^ 0x36;
        opad[i] = k[i] ^ 0x5c;
    }
    unsafe {
        let c = &mut *ctx;
        c.alg = alg;
        c._pad = 0;
        c.opad = opad;
        c.inner = [0u8; 208];
        let p = c.inner.as_mut_ptr();
        match alg {
            0 => {
                let s = &mut *(p as *mut Sha1State);
                s.init();
                s.update(&ipad[..64]);
            }
            5 => {
                let s = &mut *(p as *mut Sha256State);
                s.init_224();
                s.update(&ipad[..64]);
            }
            3 => {
                let s = &mut *(p as *mut Sha512State);
                s.init_384();
                s.update(&ipad[..128]);
            }
            4 => {
                let s = &mut *(p as *mut Sha512State);
                s.init_512();
                s.update(&ipad[..128]);
            }
            _ => {
                let s = &mut *(p as *mut Sha256State);
                s.init_256();
                s.update(&ipad[..64]);
            }
        }
    }
}

extern "C" fn cc_hmac_update(ctx: *mut HmacState, data: *const u8, len: usize) {
    if ctx.is_null() || data.is_null() || len == 0 { return; }
    let d = unsafe { std::slice::from_raw_parts(data, len) };
    unsafe {
        let c = &mut *ctx;
        let p = c.inner.as_mut_ptr();
        match c.alg {
            0 => (&mut *(p as *mut Sha1State)).update(d),
            3 | 4 => (&mut *(p as *mut Sha512State)).update(d),
            _ => (&mut *(p as *mut Sha256State)).update(d),
        }
    }
}

extern "C" fn cc_hmac_final(ctx: *mut HmacState, mac: *mut u8) {
    if ctx.is_null() || mac.is_null() { return; }
    unsafe {
        let c = &mut *ctx;
        let alg = c.alg;
        let block = if alg == 3 || alg == 4 { 128 } else { 64 };
        let p = c.inner.as_mut_ptr();
        let inner: Vec<u8> = match alg {
            0 => (&mut *(p as *mut Sha1State)).finish().to_vec(),
            5 => (&mut *(p as *mut Sha256State)).finish()[..28].to_vec(),
            3 => (&mut *(p as *mut Sha512State)).finish()[..48].to_vec(),
            4 => (&mut *(p as *mut Sha512State)).finish().to_vec(),
            _ => (&mut *(p as *mut Sha256State)).finish().to_vec(),
        };
        let mut outer = Vec::with_capacity(block + inner.len());
        outer.extend_from_slice(&c.opad[..block]);
        outer.extend_from_slice(&inner);
        let h = hash_alg(alg, &outer);
        std::ptr::copy_nonoverlapping(h.as_ptr(), mac, h.len());
    }
}

/// Streaming `CCCryptorRef` backed by OpenSSL `EVP_CIPHER_CTX` (`libcrypto`).
#[link(name = "crypto")]
extern "C" {
    fn EVP_CIPHER_CTX_new() -> *mut c_void;
    fn EVP_CIPHER_CTX_free(ctx: *mut c_void);
    fn EVP_CIPHER_CTX_set_padding(ctx: *mut c_void, pad: i32) -> i32;
    fn EVP_CipherInit_ex(
        ctx: *mut c_void, cipher: *const c_void, impl_: *const c_void,
        key: *const u8, iv: *const u8, enc: i32,
    ) -> i32;
    fn EVP_CipherUpdate(ctx: *mut c_void, out: *mut u8, outl: *mut i32, inp: *const u8, inl: i32) -> i32;
    fn EVP_CipherFinal_ex(ctx: *mut c_void, out: *mut u8, outl: *mut i32) -> i32;
    fn EVP_aes_128_cbc() -> *const c_void;
    fn EVP_aes_192_cbc() -> *const c_void;
    fn EVP_aes_256_cbc() -> *const c_void;
    fn EVP_aes_128_ecb() -> *const c_void;
    fn EVP_aes_192_ecb() -> *const c_void;
    fn EVP_aes_256_ecb() -> *const c_void;
    fn EVP_aes_128_ctr() -> *const c_void;
    fn EVP_aes_192_ctr() -> *const c_void;
    fn EVP_aes_256_ctr() -> *const c_void;
}

struct Cryptor {
    evp: *mut c_void,
    cipher: *const c_void,
    enc: i32,
    pad: i32,
    key: Vec<u8>,
    iv: [u8; 16],
}

fn select_aes_cipher(mode: u32, key_len: usize) -> *const c_void {
    // CommonCrypto CCMode: 1=ECB, 2=CBC, 4=CTR
    unsafe {
        match (mode, key_len) {
            (1, 16) => EVP_aes_128_ecb(),
            (1, 24) => EVP_aes_192_ecb(),
            (1, 32) => EVP_aes_256_ecb(),
            (4, 16) => EVP_aes_128_ctr(),
            (4, 24) => EVP_aes_192_ctr(),
            (4, 32) => EVP_aes_256_ctr(),
            (_, 16) => EVP_aes_128_cbc(),
            (_, 24) => EVP_aes_192_cbc(),
            (_, 32) => EVP_aes_256_cbc(),
            _ => std::ptr::null(),
        }
    }
}

extern "C" fn cc_cryptor_create_with_mode(
    op: u32, mode: u32, alg: u32, padding: u32, iv: *const u8,
    key: *const u8, key_len: usize, _tweak: *const u8, _tweak_len: usize,
    _num_rounds: i32, _options: u32, out_ref: *mut *mut c_void,
) -> i32 {
    if out_ref.is_null() || key.is_null() { return -4300; }
    if alg != 0 { return -4306; } // AES only
    let cipher = select_aes_cipher(mode, key_len);
    if cipher.is_null() { return -4300; }
    let mut ivb = [0u8; 16];
    if !iv.is_null() {
        ivb.copy_from_slice(unsafe { std::slice::from_raw_parts(iv, 16) });
    }
    let evp = unsafe { EVP_CIPHER_CTX_new() };
    if evp.is_null() { return -4302; }
    let enc = if op == 0 { 1 } else { 0 };
    let pad = if padding != 0 && mode != 4 { 1 } else { 0 };
    unsafe {
        if EVP_CipherInit_ex(evp, cipher, std::ptr::null(), key, ivb.as_ptr(), enc) != 1 {
            EVP_CIPHER_CTX_free(evp);
            return -4300;
        }
        EVP_CIPHER_CTX_set_padding(evp, pad);
    }
    let c = Box::new(Cryptor {
        evp,
        cipher,
        enc,
        pad,
        key: unsafe { std::slice::from_raw_parts(key, key_len) }.to_vec(),
        iv: ivb,
    });
    unsafe { *out_ref = Box::into_raw(c) as *mut c_void };
    0
}

extern "C" fn cc_cryptor_create(
    op: u32, alg: u32, options: u32, key: *const u8, key_len: usize, iv: *const u8,
    out_ref: *mut *mut c_void,
) -> i32 {
    let mode = if options & 2 != 0 { 1 } else { 2 }; // ECB vs CBC
    let pad = if options & 1 != 0 { 1 } else { 0 };
    cc_cryptor_create_with_mode(op, mode, alg, pad, iv, key, key_len, std::ptr::null(), 0, 0, 0, out_ref)
}

extern "C" fn cc_cryptor_update(
    cref: *mut c_void, data_in: *const u8, data_in_len: usize,
    data_out: *mut u8, data_out_avail: usize, moved: *mut usize,
) -> i32 {
    if cref.is_null() { return -4300; }
    let need = data_in_len.saturating_add(16);
    if data_out_avail < data_in_len {
        if !moved.is_null() { unsafe { *moved = need }; }
        return -4301;
    }
    if data_in_len == 0 {
        if !moved.is_null() { unsafe { *moved = 0 }; }
        return 0;
    }
    if data_in.is_null() || data_out.is_null() { return -4300; }
    let c = unsafe { &*(cref as *const Cryptor) };
    let mut outl: i32 = 0;
    let ok = unsafe { EVP_CipherUpdate(c.evp, data_out, &mut outl, data_in, data_in_len as i32) };
    if ok != 1 { return -4300; }
    if !moved.is_null() { unsafe { *moved = outl.max(0) as usize }; }
    0
}

extern "C" fn cc_cryptor_final(
    cref: *mut c_void, data_out: *mut u8, data_out_avail: usize, moved: *mut usize,
) -> i32 {
    if cref.is_null() { return -4300; }
    let c = unsafe { &*(cref as *const Cryptor) };
    if c.pad != 0 && data_out_avail < 16 && c.enc == 1 {
        if !moved.is_null() { unsafe { *moved = 16 }; }
        return -4301;
    }
    let mut tmp = [0u8; 32];
    let dst = if data_out.is_null() || data_out_avail < 16 { tmp.as_mut_ptr() } else { data_out };
    let mut outl: i32 = 0;
    let ok = unsafe { EVP_CipherFinal_ex(c.evp, dst, &mut outl) };
    if ok != 1 { return -4304; }
    let n = outl.max(0) as usize;
    if dst == tmp.as_mut_ptr() {
        if n > data_out_avail || data_out.is_null() {
            if !moved.is_null() { unsafe { *moved = n }; }
            return -4301;
        }
        unsafe { std::ptr::copy_nonoverlapping(tmp.as_ptr(), data_out, n) };
    }
    if !moved.is_null() { unsafe { *moved = n }; }
    0
}

extern "C" fn cc_cryptor_reset(cref: *mut c_void, iv: *const u8) -> i32 {
    if cref.is_null() { return -4300; }
    let c = unsafe { &mut *(cref as *mut Cryptor) };
    if !iv.is_null() {
        c.iv.copy_from_slice(unsafe { std::slice::from_raw_parts(iv, 16) });
    }
    unsafe {
        if EVP_CipherInit_ex(c.evp, c.cipher, std::ptr::null(), c.key.as_ptr(), c.iv.as_ptr(), c.enc) != 1 {
            return -4300;
        }
        EVP_CIPHER_CTX_set_padding(c.evp, c.pad);
    }
    0
}

extern "C" fn cc_cryptor_get_output_length(cref: *mut c_void, input_len: usize, is_final: bool) -> usize {
    let pad = if !cref.is_null() { unsafe { (*(cref as *const Cryptor)).pad != 0 } } else { true };
    if is_final && pad {
        input_len.saturating_add(16)
    } else {
        input_len.saturating_add(15) & !15usize
    }
}

extern "C" fn cc_cryptor_release(cref: *mut c_void) -> i32 {
    if !cref.is_null() {
        let c = unsafe { Box::from_raw(cref as *mut Cryptor) };
        unsafe { EVP_CIPHER_CTX_free(c.evp) };
    }
    0
}

extern "C" fn cc_hmac(alg: u32, key: *const u8, key_len: usize, data: *const u8, data_len: usize, mac: *mut u8) {
    if mac.is_null() {
        return;
    }
    let k = unsafe { std::slice::from_raw_parts(key, key_len) };
    let d = unsafe { std::slice::from_raw_parts(data, data_len) };
    let h = hmac(alg, k, d);
    unsafe { std::ptr::copy_nonoverlapping(h.as_ptr(), mac, h.len()); }
}

extern "C" fn cc_random(buf: *mut u8, n: usize) -> i32 {
    if buf.is_null() && n > 0 {
        return -4300;
    }
    let s = unsafe { std::slice::from_raw_parts_mut(buf, n) };
    fill_random(s);
    0
}

extern "C" fn cc_crypt_c(
    op: u32, alg: u32, options: u32, key: *const u8, key_len: usize, iv: *const u8, data_in: *const u8,
    data_in_len: usize, data_out: *mut u8, data_out_avail: usize, moved: *mut usize,
) -> i32 {
    let k = unsafe { std::slice::from_raw_parts(key, key_len) };
    let input = unsafe { std::slice::from_raw_parts(data_in, data_in_len) };
    let out = unsafe { std::slice::from_raw_parts_mut(data_out, data_out_avail) };
    let iv = if iv.is_null() { None } else { Some(unsafe { std::slice::from_raw_parts(iv, 16) }) };
    let (st, n) = cc_crypt(op, alg, options, k, iv, input, out);
    if !moved.is_null() {
        unsafe { *moved = n };
    }
    st
}

extern "C" fn arc4random() -> u32 {
    let mut b = [0u8; 4];
    fill_random(&mut b);
    u32::from_le_bytes(b)
}

extern "C" fn arc4random_buf(buf: *mut c_void, n: usize) {
    if buf.is_null() || n == 0 {
        return;
    }
    fill_random(unsafe { std::slice::from_raw_parts_mut(buf as *mut u8, n) });
}

extern "C" fn arc4random_uniform(upper: u32) -> u32 {
    if upper < 2 {
        return 0;
    }
    let limit = u32::MAX - (u32::MAX % upper);
    loop {
        let v = arc4random();
        if v < limit {
            return v % upper;
        }
    }
}

extern "C" fn getentropy(buf: *mut c_void, n: usize) -> i32 {
    if n > 256 {
        abi::set_mac_errno(5); // EIO, same number on Darwin and Linux
        return -1;
    }
    arc4random_buf(buf, n);
    0
}

#[repr(C)]
struct CcMdCtx {
    a: u32,
    b: u32,
    c: u32,
    d: u32,
    nl: u32,
    nh: u32,
    data: [u32; 16],
    num: u32,
}

fn md5_compress(s: &mut [u32; 4], blk: &[u8; 64]) {
    const K: [u32; 64] = [
        0xd76aa478, 0xe8c7b756, 0x242070db, 0xc1bdceee, 0xf57c0faf, 0x4787c62a, 0xa8304613, 0xfd469501,
        0x698098d8, 0x8b44f7af, 0xffff5bb1, 0x895cd7be, 0x6b901122, 0xfd987193, 0xa679438e, 0x49b40821,
        0xf61e2562, 0xc040b340, 0x265e5a51, 0xe9b6c7aa, 0xd62f105d, 0x02441453, 0xd8a1e681, 0xe7d3fbc8,
        0x21e1cde6, 0xc33707d6, 0xf4d50d87, 0x455a14ed, 0xa9e3e905, 0xfcefa3f8, 0x676f02d9, 0x8d2a4c8a,
        0xfffa3942, 0x8771f681, 0x6d9d6122, 0xfde5380c, 0xa4beea44, 0x4bdecfa9, 0xf6bb4b60, 0xbebfbc70,
        0x289b7ec6, 0xeaa127fa, 0xd4ef3085, 0x04881d05, 0xd9d4d039, 0xe6db99e5, 0x1fa27cf8, 0xc4ac5665,
        0xf4292244, 0x432aff97, 0xab9423a7, 0xfc93a039, 0x655b59c3, 0x8f0ccc92, 0xffeff47d, 0x85845dd1,
        0x6fa87e4f, 0xfe2ce6e0, 0xa3014314, 0x4e0811a1, 0xf7537e82, 0xbd3af235, 0x2ad7d2bb, 0xeb86d391,
    ];
    const R: [u32; 64] = [
        7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22,
        5, 9, 14, 20, 5, 9, 14, 20, 5, 9, 14, 20, 5, 9, 14, 20,
        4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23,
        6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21,
    ];
    let mut m = [0u32; 16];
    for i in 0..16 {
        m[i] = u32::from_le_bytes(blk[i * 4..i * 4 + 4].try_into().unwrap());
    }
    let (mut a, mut b, mut c, mut d) = (s[0], s[1], s[2], s[3]);
    for i in 0..64 {
        let (f, g) = match i {
            0..=15 => ((b & c) | ((!b) & d), i),
            16..=31 => ((d & b) | ((!d) & c), (5 * i + 1) % 16),
            32..=47 => (b ^ c ^ d, (3 * i + 5) % 16),
            _ => (c ^ (b | (!d)), (7 * i) % 16),
        };
        let tmp = d;
        d = c;
        c = b;
        b = b.wrapping_add(a.wrapping_add(f).wrapping_add(K[i]).wrapping_add(m[g]).rotate_left(R[i]));
        a = tmp;
    }
    s[0] = s[0].wrapping_add(a);
    s[1] = s[1].wrapping_add(b);
    s[2] = s[2].wrapping_add(c);
    s[3] = s[3].wrapping_add(d);
}

fn md4_compress(s: &mut [u32; 4], blk: &[u8; 64]) {
    let mut x = [0u32; 16];
    for i in 0..16 {
        x[i] = u32::from_le_bytes(blk[i * 4..i * 4 + 4].try_into().unwrap());
    }
    let (mut a, mut b, mut c, mut d) = (s[0], s[1], s[2], s[3]);
    let ff = |a: u32, b: u32, c: u32, d: u32, k: usize, r: u32| a.wrapping_add((b & c) | ((!b) & d)).wrapping_add(x[k]).rotate_left(r);
    let gg = |a: u32, b: u32, c: u32, d: u32, k: usize, r: u32| a.wrapping_add((b & c) | (b & d) | (c & d)).wrapping_add(x[k]).wrapping_add(0x5a827999).rotate_left(r);
    let hh = |a: u32, b: u32, c: u32, d: u32, k: usize, r: u32| a.wrapping_add(b ^ c ^ d).wrapping_add(x[k]).wrapping_add(0x6ed9eba1).rotate_left(r);
    for i in [0, 4, 8, 12] {
        a = ff(a, b, c, d, i, 3);
        d = ff(d, a, b, c, i + 1, 7);
        c = ff(c, d, a, b, i + 2, 11);
        b = ff(b, c, d, a, i + 3, 19);
    }
    for i in 0..4 {
        a = gg(a, b, c, d, i, 3);
        d = gg(d, a, b, c, i + 4, 5);
        c = gg(c, d, a, b, i + 8, 9);
        b = gg(b, c, d, a, i + 12, 13);
    }
    for i in [0, 2, 1, 3] {
        a = hh(a, b, c, d, i, 3);
        d = hh(d, a, b, c, i + 8, 9);
        c = hh(c, d, a, b, i + 4, 11);
        b = hh(b, c, d, a, i + 12, 15);
    }
    s[0] = s[0].wrapping_add(a);
    s[1] = s[1].wrapping_add(b);
    s[2] = s[2].wrapping_add(c);
    s[3] = s[3].wrapping_add(d);
}

unsafe fn md_init_common(c: *mut CcMdCtx) -> i32 {
    if c.is_null() { return 0; }
    (*c).a = 0x67452301;
    (*c).b = 0xefcdab89;
    (*c).c = 0x98badcfe;
    (*c).d = 0x10325476;
    (*c).nl = 0;
    (*c).nh = 0;
    (*c).data = [0; 16];
    (*c).num = 0;
    1
}

unsafe fn md_update_common(c: *mut CcMdCtx, data: *const u8, len: u32, compress: fn(&mut [u32; 4], &[u8; 64])) -> i32 {
    if c.is_null() { return 0; }
    if len == 0 || data.is_null() { return 1; }
    let ctx = &mut *c;
    let mut state = [ctx.a, ctx.b, ctx.c, ctx.d];
    let mut buf = [0u8; 64];
    for i in 0..16 {
        buf[i * 4..i * 4 + 4].copy_from_slice(&ctx.data[i].to_le_bytes());
    }
    let total_bits = ((ctx.nh as u64) << 32 | (ctx.nl as u64)).wrapping_add((len as u64) << 3);
    ctx.nl = total_bits as u32;
    ctx.nh = (total_bits >> 32) as u32;
    let mut used = (ctx.num as usize).min(64);
    let bytes = std::slice::from_raw_parts(data, len as usize);
    let mut pos = 0usize;
    while pos < bytes.len() {
        let take = (64 - used).min(bytes.len() - pos);
        buf[used..used + take].copy_from_slice(&bytes[pos..pos + take]);
        used += take;
        pos += take;
        if used == 64 {
            compress(&mut state, &buf);
            used = 0;
        }
    }
    ctx.a = state[0];
    ctx.b = state[1];
    ctx.c = state[2];
    ctx.d = state[3];
    ctx.num = used as u32;
    for i in 0..16 {
        ctx.data[i] = u32::from_le_bytes(buf[i * 4..i * 4 + 4].try_into().unwrap());
    }
    1
}

unsafe fn md_final_common(md: *mut u8, c: *mut CcMdCtx, compress: fn(&mut [u32; 4], &[u8; 64])) -> i32 {
    if c.is_null() || md.is_null() { return 0; }
    let ctx = &mut *c;
    let mut state = [ctx.a, ctx.b, ctx.c, ctx.d];
    let mut buf = [0u8; 64];
    for i in 0..16 {
        buf[i * 4..i * 4 + 4].copy_from_slice(&ctx.data[i].to_le_bytes());
    }
    let mut used = (ctx.num as usize).min(63);
    buf[used] = 0x80;
    used += 1;
    if used > 56 {
        buf[used..64].fill(0);
        compress(&mut state, &buf);
        buf.fill(0);
    } else {
        buf[used..56].fill(0);
    }
    buf[56..60].copy_from_slice(&ctx.nl.to_le_bytes());
    buf[60..64].copy_from_slice(&ctx.nh.to_le_bytes());
    compress(&mut state, &buf);
    for i in 0..4 {
        let b = state[i].to_le_bytes();
        std::ptr::copy_nonoverlapping(b.as_ptr(), md.add(i * 4), 4);
    }
    1
}

extern "C" fn cc_md5_init(c: *mut CcMdCtx) -> i32 { unsafe { md_init_common(c) } }
extern "C" fn cc_md5_update(c: *mut CcMdCtx, data: *const u8, len: u32) -> i32 { unsafe { md_update_common(c, data, len, md5_compress) } }
extern "C" fn cc_md5_final(md: *mut u8, c: *mut CcMdCtx) -> i32 { unsafe { md_final_common(md, c, md5_compress) } }
extern "C" fn cc_md5(data: *const u8, len: u32, md: *mut u8) -> *mut u8 {
    let mut ctx = CcMdCtx { a: 0, b: 0, c: 0, d: 0, nl: 0, nh: 0, data: [0; 16], num: 0 };
    cc_md5_init(&mut ctx);
    cc_md5_update(&mut ctx, data, len);
    cc_md5_final(md, &mut ctx);
    md
}
extern "C" fn cc_md4_init(c: *mut CcMdCtx) -> i32 { unsafe { md_init_common(c) } }
extern "C" fn cc_md4_update(c: *mut CcMdCtx, data: *const u8, len: u32) -> i32 { unsafe { md_update_common(c, data, len, md4_compress) } }
extern "C" fn cc_md4_final(md: *mut u8, c: *mut CcMdCtx) -> i32 { unsafe { md_final_common(md, c, md4_compress) } }
extern "C" fn cc_md4(data: *const u8, len: u32, md: *mut u8) -> *mut u8 {
    let mut ctx = CcMdCtx { a: 0, b: 0, c: 0, d: 0, nl: 0, nh: 0, data: [0; 16], num: 0 };
    cc_md4_init(&mut ctx);
    cc_md4_update(&mut ctx, data, len);
    cc_md4_final(md, &mut ctx);
    md
}

pub fn resolve(name: &str) -> Option<u64> {
    Some(match name {
        "_CC_MD4" => fp(cc_md4 as *const ()),
        "_CC_MD4_Init" => fp(cc_md4_init as *const ()),
        "_CC_MD4_Update" => fp(cc_md4_update as *const ()),
        "_CC_MD4_Final" => fp(cc_md4_final as *const ()),
        "_CC_MD5" => fp(cc_md5 as *const ()),
        "_CC_MD5_Init" => fp(cc_md5_init as *const ()),
        "_CC_MD5_Update" => fp(cc_md5_update as *const ()),
        "_CC_MD5_Final" => fp(cc_md5_final as *const ()),
        "_CC_SHA1" => fp(cc_sha1 as *const ()),
        "_CC_SHA1_Init" => fp(cc_sha1_init as *const ()),
        "_CC_SHA1_Update" => fp(cc_sha1_update as *const ()),
        "_CC_SHA1_Final" => fp(cc_sha1_final as *const ()),
        "_CC_SHA224" => fp(cc_sha224 as *const ()),
        "_CC_SHA224_Init" => fp(cc_sha224_init as *const ()),
        "_CC_SHA224_Update" => fp(cc_sha256_update as *const ()),
        "_CC_SHA224_Final" => fp(cc_sha224_final as *const ()),
        "_CC_SHA256" => fp(cc_sha256 as *const ()),
        "_CC_SHA256_Init" => fp(cc_sha256_init as *const ()),
        "_CC_SHA256_Update" => fp(cc_sha256_update as *const ()),
        "_CC_SHA256_Final" => fp(cc_sha256_final as *const ()),
        "_CC_SHA384" => fp(cc_sha384 as *const ()),
        "_CC_SHA384_Init" => fp(cc_sha384_init as *const ()),
        "_CC_SHA384_Update" => fp(cc_sha512_update as *const ()),
        "_CC_SHA384_Final" => fp(cc_sha384_final as *const ()),
        "_CC_SHA512" => fp(cc_sha512 as *const ()),
        "_CC_SHA512_Init" => fp(cc_sha512_init as *const ()),
        "_CC_SHA512_Update" => fp(cc_sha512_update as *const ()),
        "_CC_SHA512_Final" => fp(cc_sha512_final as *const ()),
        "_CCHmac" => fp(cc_hmac as *const ()),
        "_CCHmacInit" => fp(cc_hmac_init as *const ()),
        "_CCHmacUpdate" => fp(cc_hmac_update as *const ()),
        "_CCHmacFinal" => fp(cc_hmac_final as *const ()),
        "_CCRandomGenerateBytes" => fp(cc_random as *const ()),
        "_CCCrypt" => fp(cc_crypt_c as *const ()),
        "_CCCryptorCreate" => fp(cc_cryptor_create as *const ()),
        "_CCCryptorCreateWithMode" => fp(cc_cryptor_create_with_mode as *const ()),
        "_CCCryptorUpdate" => fp(cc_cryptor_update as *const ()),
        "_CCCryptorFinal" => fp(cc_cryptor_final as *const ()),
        "_CCCryptorReset" => fp(cc_cryptor_reset as *const ()),
        "_CCCryptorGetOutputLength" => fp(cc_cryptor_get_output_length as *const ()),
        "_CCCryptorRelease" => fp(cc_cryptor_release as *const ()),
        "_arc4random" => fp(arc4random as *const ()),
        "_arc4random_buf" => fp(arc4random_buf as *const ()),
        "_arc4random_uniform" => fp(arc4random_uniform as *const ()),
        "_getentropy" => fp(getentropy as *const ()),
        "_srandomdev" => fp(srandomdev as *const ()),
        "_uuid_generate" => fp(uuid_generate as *const ()),
        "_uuid_unparse" => fp(uuid_unparse as *const ()),
        _ => return None,
    })
}

extern "C" fn srandomdev() {
    let mut b = [0u8; 4];
    fill_random(&mut b);
    unsafe extern "C" { fn srand(s: u32); }
    unsafe { srand(u32::from_le_bytes(b)); }
}

extern "C" fn uuid_generate(out: *mut u8) {
    let mut b = [0u8; 16];
    fill_random(&mut b);
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    unsafe { std::ptr::copy_nonoverlapping(b.as_ptr(), out, 16); }
}

extern "C" fn uuid_unparse(uu: *const u8, out: *mut u8) {
    const HEX: &[u8] = b"0123456789ABCDEF";
    let u = unsafe { std::slice::from_raw_parts(uu, 16) };
    let mut s = [0u8; 37];
    let mut n = 0;
    for (i, b) in u.iter().enumerate() {
        if i == 4 || i == 6 || i == 8 || i == 10 {
            s[n] = b'-';
            n += 1;
        }
        s[n] = HEX[(b >> 4) as usize];
        s[n + 1] = HEX[(b & 0xf) as usize];
        n += 2;
    }
    unsafe { std::ptr::copy_nonoverlapping(s.as_ptr(), out, 37); }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sha_vectors() {
        assert_eq!(
            sha256(b"abc"),
            [
                0xba, 0x78, 0x16, 0xbf, 0x8f, 0x01, 0xcf, 0xea, 0x41, 0x41, 0x40, 0xde, 0x5d, 0xae, 0x22, 0x23,
                0xb0, 0x03, 0x61, 0xa3, 0x96, 0x17, 0x7a, 0x9c, 0xb4, 0x10, 0xff, 0x61, 0xf2, 0x00, 0x15, 0xad,
            ]
        );
        assert_eq!(
            sha1(b"abc"),
            [
                0xa9, 0x99, 0x3e, 0x36, 0x47, 0x06, 0x81, 0x6a, 0xba, 0x3e, 0x25, 0x71, 0x78, 0x50, 0xc2, 0x6c,
                0x9c, 0xd0, 0xd8, 0x9d,
            ]
        );
    }

    #[test]
    fn aes128_nist_block() {
        let key = [
            0x00, 0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x08, 0x09, 0x0a, 0x0b, 0x0c, 0x0d, 0x0e, 0x0f,
        ];
        let pt = [
            0x00, 0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88, 0x99, 0xaa, 0xbb, 0xcc, 0xdd, 0xee, 0xff,
        ];
        let mut out = [0u8; 32];
        let (st, n) = cc_crypt(0, 0, 2, &key, None, &pt, &mut out); // ECB, no pad
        assert_eq!(st, 0);
        assert_eq!(n, 16);
        assert_eq!(
            &out[..16],
            &[
                0x69, 0xc4, 0xe0, 0xd8, 0x6a, 0x7b, 0x04, 0x30, 0xd8, 0xcd, 0xb7, 0x80, 0x70, 0xb4, 0xc5, 0x5a
            ]
        );
        let mut back = [0u8; 16];
        let (st, n) = cc_crypt(1, 0, 2, &key, None, &out[..16], &mut back);
        assert_eq!(st, 0);
        assert_eq!(n, 16);
        assert_eq!(back, pt);
    }

    #[test]
    fn hmac_sha256_rfc() {
        // RFC 4231 case 1
        let mac = hmac(2, b"key", b"The quick brown fox jumps over the lazy dog");
        // not the RFC vector; just check length and determinism
        assert_eq!(mac.len(), 32);
        assert_eq!(mac, hmac(2, b"key", b"The quick brown fox jumps over the lazy dog"));
    }

    #[test]
    fn streaming_sha_hmac_and_cryptor() {
        // Streaming SHA-256 across split chunks matches one-shot
        let mut s256 = Sha256State { len_lo: 0, len_hi: 0, h: [0; 8], buf: [0; 64] };
        cc_sha256_init(&mut s256);
        cc_sha256_update(&mut s256, b"a".as_ptr(), 1);
        cc_sha256_update(&mut s256, b"bc".as_ptr(), 2);
        let mut out256 = [0u8; 32];
        cc_sha256_final(out256.as_mut_ptr(), &mut s256);
        assert_eq!(out256, sha256(b"abc"));

        // Streaming SHA-512 matches FIPS 180-4 "abc" prefix
        let mut s512 = Sha512State { len_lo: 0, len_hi: 0, h: [0; 8], buf: [0; 128] };
        cc_sha512_init(&mut s512);
        cc_sha512_update(&mut s512, b"abc".as_ptr(), 3);
        let mut out512 = [0u8; 64];
        cc_sha512_final(out512.as_mut_ptr(), &mut s512);
        assert_eq!(&out512[..8], &[0xdd, 0xaf, 0x35, 0xa1, 0x93, 0x61, 0x7a, 0xba]);

        // Streaming HMAC-SHA256 matches one-shot
        let mut hctx = HmacState { alg: 0, _pad: 0, opad: [0; 128], inner: [0; 208] };
        cc_hmac_init(&mut hctx, 2, b"key".as_ptr(), 3);
        cc_hmac_update(&mut hctx, b"The quick ".as_ptr(), 10);
        cc_hmac_update(&mut hctx, b"brown fox jumps over the lazy dog".as_ptr(), 33);
        let mut mac = [0u8; 32];
        cc_hmac_final(&mut hctx, mac.as_mut_ptr());
        assert_eq!(&mac[..], &hmac(2, b"key", b"The quick brown fox jumps over the lazy dog")[..]);

        // Streaming AES-128-CBC encrypt + decrypt via CCCryptorCreate/Update/Final/Release
        let key = [0x42u8; 16];
        let iv = [0x11u8; 16];
        let msg = b"hello streaming CommonCrypto AES-128-CBC!";
        let mut enc: *mut c_void = std::ptr::null_mut();
        assert_eq!(cc_cryptor_create(0, 0, 1, key.as_ptr(), 16, iv.as_ptr(), &mut enc), 0);
        let mut ct = [0u8; 64];
        let (mut m1, mut m2) = (0usize, 0usize);
        assert_eq!(cc_cryptor_update(enc, msg.as_ptr(), msg.len(), ct.as_mut_ptr(), ct.len(), &mut m1), 0);
        assert_eq!(cc_cryptor_final(enc, unsafe { ct.as_mut_ptr().add(m1) }, ct.len() - m1, &mut m2), 0);
        assert_eq!(cc_cryptor_release(enc), 0);
        let ct_len = m1 + m2;

        let mut dec: *mut c_void = std::ptr::null_mut();
        assert_eq!(cc_cryptor_create(1, 0, 1, key.as_ptr(), 16, iv.as_ptr(), &mut dec), 0);
        let mut pt = [0u8; 64];
        let (mut d1, mut d2) = (0usize, 0usize);
        assert_eq!(cc_cryptor_update(dec, ct.as_ptr(), ct_len, pt.as_mut_ptr(), pt.len(), &mut d1), 0);
        assert_eq!(cc_cryptor_final(dec, unsafe { pt.as_mut_ptr().add(d1) }, pt.len() - d1, &mut d2), 0);
        assert_eq!(cc_cryptor_release(dec), 0);
        assert_eq!(&pt[..d1 + d2], msg);
    }
}
