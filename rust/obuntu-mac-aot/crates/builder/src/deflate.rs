//! Ultra-fast pure-Rust compression, decompression & encoding primitives (zero third-party crates,
//! Linux & Windows native):
//! - Slice-by-8 IEEE 802.3 CRC-32 (`crc32` / `crc32_update`)
//! - Fast Adler-32
//! - Adaptive ring-buffered LZ77 + **True Dynamic Huffman (`BTYPE=10`)** + fast RLE DEFLATE
//!   compressor (`deflate_compress`, `zlib_compress`, `gzip_compress`)
//! - **Parallel multi-block DEFLATE** (`zlib_compress_parallel`, `gzip_compress_parallel`) emitting
//!   a single 100% RFC 1950/1951/1952 compliant stream across CPU cores
//! - Full RFC 1951 / RFC 1950 DEFLATE / zlib decompressor (`zlib_decompress`)
//! - FIPS 180-4 SHA-1 (for Apple `CodeResources` v2)
//! - Base64 encoder & decoder

const fn make_crc32_tables() -> [[u32; 256]; 8] {
    let mut t = [[0u32; 256]; 8];
    let mut i = 0usize;
    while i < 256 {
        let mut c = i as u32;
        let mut k = 0;
        while k < 8 {
            if (c & 1) != 0 {
                c = (c >> 1) ^ 0xedb8_8320;
            } else {
                c >>= 1;
            }
            k += 1;
        }
        t[0][i] = c;
        i += 1;
    }
    let mut s = 1usize;
    while s < 8 {
        let mut i = 0usize;
        while i < 256 {
            let prev = t[s - 1][i];
            t[s][i] = (prev >> 8) ^ t[0][(prev & 0xff) as usize];
            i += 1;
        }
        s += 1;
    }
    t
}

static CRC32_TABLES: [[u32; 256]; 8] = make_crc32_tables();

/// Ultra-fast slice-by-8 IEEE 802.3 CRC-32.
#[inline]
pub fn crc32(data: &[u8]) -> u32 {
    crc32_update(0xffff_ffff, data) ^ 0xffff_ffff
}

/// Streaming slice-by-8 CRC-32 update.
pub fn crc32_update(mut crc: u32, data: &[u8]) -> u32 {
    let t = &CRC32_TABLES;
    let mut chunks = data.chunks_exact(8);
    for c in &mut chunks {
        let lo = crc ^ u32::from_le_bytes([c[0], c[1], c[2], c[3]]);
        let hi = u32::from_le_bytes([c[4], c[5], c[6], c[7]]);
        crc = t[7][(lo & 0xff) as usize]
            ^ t[6][((lo >> 8) & 0xff) as usize]
            ^ t[5][((lo >> 16) & 0xff) as usize]
            ^ t[4][(lo >> 24) as usize]
            ^ t[3][(hi & 0xff) as usize]
            ^ t[2][((hi >> 8) & 0xff) as usize]
            ^ t[1][((hi >> 16) & 0xff) as usize]
            ^ t[0][(hi >> 24) as usize];
    }
    for &b in chunks.remainder() {
        crc = t[0][((crc ^ (b as u32)) & 0xff) as usize] ^ (crc >> 8);
    }
    crc
}

/// Fast Adler-32 checksum used by zlib streams (unrolled 8-byte loop).
pub fn adler32(data: &[u8]) -> u32 {
    const MOD: u32 = 65521;
    let mut s1 = 1u32;
    let mut s2 = 0u32;
    for chunk in data.chunks(5552) {
        let mut c8 = chunk.chunks_exact(8);
        for b in &mut c8 {
            s1 += b[0] as u32; s2 += s1;
            s1 += b[1] as u32; s2 += s1;
            s1 += b[2] as u32; s2 += s1;
            s1 += b[3] as u32; s2 += s1;
            s1 += b[4] as u32; s2 += s1;
            s1 += b[5] as u32; s2 += s1;
            s1 += b[6] as u32; s2 += s1;
            s1 += b[7] as u32; s2 += s1;
        }
        for &b in c8.remainder() {
            s1 += b as u32;
            s2 += s1;
        }
        s1 %= MOD;
        s2 %= MOD;
    }
    (s2 << 16) | s1
}

/// Pure-Rust FIPS 180-4 SHA-1 (used by Apple `CodeResources` v2 `files` dict alongside SHA-256).
pub fn sha1(data: &[u8]) -> [u8; 20] {
    let mut h: [u32; 5] = [
        0x6745_2301,
        0xefcd_ab89,
        0x98ba_dcfe,
        0x1032_5476,
        0xc3d2_e1f0,
    ];
    let bit_len = (data.len() as u64).wrapping_mul(8);

    let mut chunks = data.chunks_exact(64);
    for block in &mut chunks {
        sha1_compress(&mut h, block);
    }
    let rem = chunks.remainder();
    let mut tail = [0u8; 128];
    tail[..rem.len()].copy_from_slice(rem);
    tail[rem.len()] = 0x80;
    let pad_blocks = if rem.len() < 56 { 1 } else { 2 };
    let total = pad_blocks * 64;
    tail[total - 8..total].copy_from_slice(&bit_len.to_be_bytes());
    sha1_compress(&mut h, &tail[..64]);
    if pad_blocks == 2 {
        sha1_compress(&mut h, &tail[64..128]);
    }
    let mut out = [0u8; 20];
    for (i, w) in h.iter().enumerate() {
        out[i * 4..i * 4 + 4].copy_from_slice(&w.to_be_bytes());
    }
    out
}

#[inline]
fn sha1_compress(state: &mut [u32; 5], block: &[u8]) {
    let mut w = [0u32; 80];
    for i in 0..16 {
        w[i] = u32::from_be_bytes([
            block[i * 4],
            block[i * 4 + 1],
            block[i * 4 + 2],
            block[i * 4 + 3],
        ]);
    }
    for i in 16..80 {
        w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
    }
    let [mut a, mut b, mut c, mut d, mut e] = *state;
    for (i, &wi) in w.iter().enumerate() {
        let (f, k) = match i {
            0..=19 => ((b & c) | ((!b) & d), 0x5a82_7999u32),
            20..=39 => (b ^ c ^ d, 0x6ed9_eba1u32),
            40..=59 => ((b & c) | (b & d) | (c & d), 0x8f1b_bcdc_u32),
            _ => (b ^ c ^ d, 0xca62_c1d6u32),
        };
        let temp = a
            .rotate_left(5)
            .wrapping_add(f)
            .wrapping_add(e)
            .wrapping_add(k)
            .wrapping_add(wi);
        e = d;
        d = c;
        c = b.rotate_left(30);
        b = a;
        a = temp;
    }
    state[0] = state[0].wrapping_add(a);
    state[1] = state[1].wrapping_add(b);
    state[2] = state[2].wrapping_add(c);
    state[3] = state[3].wrapping_add(d);
    state[4] = state[4].wrapping_add(e);
}

/// Standard RFC 4648 Base64 encoder (optional line-wrapping at `wrap_cols`).
pub fn base64_encode(data: &[u8], wrap_cols: Option<usize>) -> String {
    const TBL: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut raw = Vec::with_capacity(data.len().div_ceil(3) * 4);
    let mut i = 0;
    while i + 3 <= data.len() {
        let n = ((data[i] as u32) << 16) | ((data[i + 1] as u32) << 8) | (data[i + 2] as u32);
        raw.push(TBL[((n >> 18) & 63) as usize]);
        raw.push(TBL[((n >> 12) & 63) as usize]);
        raw.push(TBL[((n >> 6) & 63) as usize]);
        raw.push(TBL[(n & 63) as usize]);
        i += 3;
    }
    match data.len() - i {
        1 => {
            let n = (data[i] as u32) << 16;
            raw.push(TBL[((n >> 18) & 63) as usize]);
            raw.push(TBL[((n >> 12) & 63) as usize]);
            raw.push(b'=');
            raw.push(b'=');
        }
        2 => {
            let n = ((data[i] as u32) << 16) | ((data[i + 1] as u32) << 8);
            raw.push(TBL[((n >> 18) & 63) as usize]);
            raw.push(TBL[((n >> 12) & 63) as usize]);
            raw.push(TBL[((n >> 6) & 63) as usize]);
            raw.push(b'=');
        }
        _ => {}
    }
    let s = String::from_utf8(raw).unwrap();
    if let Some(cols) = wrap_cols {
        if cols > 0 && s.len() > cols {
            let mut wrapped = String::with_capacity(s.len() + s.len() / cols + 2);
            for (idx, chunk) in s.as_bytes().chunks(cols).enumerate() {
                if idx > 0 {
                    wrapped.push('\n');
                }
                wrapped.push_str(std::str::from_utf8(chunk).unwrap());
            }
            return wrapped;
        }
    }
    s
}

/// Standard RFC 4648 Base64 decoder (ignores ASCII whitespace).
pub fn base64_decode(s: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(s.len() * 3 / 4);
    let mut acc = 0u32;
    let mut bits = 0u32;
    for b in s.bytes() {
        let v = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => continue,
        } as u32;
        acc = (acc << 6) | v;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
        }
    }
    out
}

// ================================================================================================
// High-Speed Adaptive LZ77 + True Dynamic Huffman (`BTYPE=10`) + Parallel Multi-Block DEFLATE
// ================================================================================================

const fn reverse_bits(mut code: u32, len: u8) -> u16 {
    let mut rev = 0u16;
    let mut i = 0u8;
    while i < len {
        rev = (rev << 1) | ((code & 1) as u16);
        code >>= 1;
        i += 1;
    }
    rev
}

const fn make_fixed_litlen_table() -> [(u16, u8); 288] {
    let mut tbl = [(0u16, 0u8); 288];
    let mut sym = 0usize;
    while sym < 288 {
        let (code, len): (u32, u8) = if sym <= 143 {
            (0b0011_0000 + sym as u32, 8)
        } else if sym <= 255 {
            (0b1_1001_0000 + (sym - 144) as u32, 9)
        } else if sym <= 279 {
            ((sym - 256) as u32, 7)
        } else {
            (0b1100_0000 + (sym - 280) as u32, 8)
        };
        tbl[sym] = (reverse_bits(code, len), len);
        sym += 1;
    }
    tbl
}

const fn make_rev5_table() -> [u8; 32] {
    let mut tbl = [0u8; 32];
    let mut i = 0usize;
    while i < 32 {
        tbl[i] = reverse_bits(i as u32, 5) as u8;
        i += 1;
    }
    tbl
}

static FIXED_LITLEN: [(u16, u8); 288] = make_fixed_litlen_table();
static REV5: [u8; 32] = make_rev5_table();

const LEN_BASE: [u16; 29] = [
    3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115,
    131, 163, 195, 227, 258,
];
const LEN_EXTRA: [u8; 29] = [
    0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0,
];
const DIST_BASE: [u16; 30] = [
    1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537,
    2049, 3073, 4097, 6145, 8193, 12289, 16385, 24577,
];
const DIST_EXTRA: [u8; 30] = [
    0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12, 13,
    13,
];
const CL_ORDER: [usize; 19] = [
    16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15,
];

const fn make_len_code_lut() -> [u8; 259] {
    let mut lut = [0u8; 259];
    let mut idx = 0usize;
    while idx < 29 {
        let start = LEN_BASE[idx] as usize;
        let end = if idx + 1 < 29 {
            LEN_BASE[idx + 1] as usize
        } else {
            259
        };
        let mut l = start;
        while l < end {
            lut[l] = idx as u8;
            l += 1;
        }
        idx += 1;
    }
    lut
}

static LEN_LUT: [u8; 259] = make_len_code_lut();

struct BitWriter {
    out: Vec<u8>,
    acc: u64,
    bits: u32,
}

impl BitWriter {
    fn with_capacity(cap: usize) -> Self {
        Self {
            out: Vec::with_capacity(cap),
            acc: 0,
            bits: 0,
        }
    }

    #[inline(always)]
    fn write_bits(&mut self, val: u32, count: u32) {
        self.acc |= (val as u64) << self.bits;
        self.bits += count;
        if self.bits >= 32 {
            self.out.extend_from_slice(&(self.acc as u32).to_le_bytes());
            self.acc >>= 32;
            self.bits -= 32;
        }
    }

    /// Flush buffered bits cleanly into `out` and return `(bytes, trailing_valid_bits_in_last_byte)`.
    fn finish_bits(mut self) -> (Vec<u8>, u32) {
        while self.bits >= 8 {
            self.out.push((self.acc & 0xff) as u8);
            self.acc >>= 8;
            self.bits -= 8;
        }
        let rem = self.bits;
        if rem > 0 {
            self.out.push((self.acc & 0xff) as u8);
        }
        (self.out, rem)
    }
}

#[inline(always)]
fn hash4_masked(data: &[u8], pos: usize, shift: u32) -> usize {
    let v = u32::from_le_bytes([data[pos], data[pos + 1], data[pos + 2], data[pos + 3]]);
    (v.wrapping_mul(0x1e35_a7bd) >> shift) as usize
}

#[inline(always)]
fn dist_code(dist: usize) -> usize {
    if dist <= 4 {
        dist - 1
    } else {
        let d = (dist - 1) as u32;
        let msb = 31 - d.leading_zeros();
        ((msb << 1) + ((d >> (msb - 1)) & 1)) as usize
    }
}

/// Build length-limited canonical Huffman code lengths (`<= max_bits`, strictly Kraft-valid).
fn build_huffman_lengths(freqs: &[u32], max_bits: u8) -> Vec<u8> {
    let n = freqs.len();
    let mut lengths = vec![0u8; n];
    let mut syms: Vec<(u32, usize)> = freqs
        .iter()
        .enumerate()
        .filter_map(|(i, &f)| if f > 0 { Some((f, i)) } else { None })
        .collect();

    if syms.is_empty() {
        return lengths;
    }
    if syms.len() == 1 {
        lengths[syms[0].1] = 1;
        return lengths;
    }

    // Build standard Huffman tree over active symbols using sorted merge
    let m = syms.len();
    // Node: (weight, left, right, sym)
    let mut weight = Vec::with_capacity(2 * m);
    let mut left = Vec::with_capacity(2 * m);
    let mut right = Vec::with_capacity(2 * m);
    let mut node_sym = Vec::with_capacity(2 * m);

    syms.sort_unstable();
    let mut leaves: Vec<usize> = Vec::with_capacity(m);
    for &(f, s) in &syms {
        let id = weight.len();
        weight.push(f as u64);
        left.push(usize::MAX);
        right.push(usize::MAX);
        node_sym.push(s);
        leaves.push(id);
    }

    let mut internals: Vec<usize> = Vec::with_capacity(m);
    let mut li = 0usize;
    let mut ii = 0usize;
    let pop_min = |li: &mut usize, ii: &mut usize, internals: &[usize], weight: &[u64]| -> usize {
        if *li < leaves.len() && (*ii >= internals.len() || weight[leaves[*li]] <= weight[internals[*ii]]) {
            let v = leaves[*li];
            *li += 1;
            v
        } else {
            let v = internals[*ii];
            *ii += 1;
            v
        }
    };

    for _ in 0..(m - 1) {
        let a = pop_min(&mut li, &mut ii, &internals, &weight);
        let b = pop_min(&mut li, &mut ii, &internals, &weight);
        let id = weight.len();
        weight.push(weight[a] + weight[b]);
        left.push(a);
        right.push(b);
        node_sym.push(usize::MAX);
        internals.push(id);
    }

    let root = *internals.last().unwrap();
    let mut depths = vec![0u8; weight.len()];
    for id in (0..=root).rev() {
        let d = depths[id];
        if left[id] != usize::MAX {
            depths[left[id]] = d + 1;
            depths[right[id]] = d + 1;
        }
    }

    let mut overflow = false;
    for &leaf in &leaves {
        let d = depths[leaf];
        if d > max_bits {
            overflow = true;
            lengths[node_sym[leaf]] = max_bits;
        } else {
            lengths[node_sym[leaf]] = d.max(1);
        }
    }

    // If any code exceeded `max_bits`, rebalance lengths to satisfy Kraft equality exactly.
    if overflow {
        let max_b = max_bits as usize;
        let mut bl_count = [0i32; 16];
        for &l in &lengths {
            if l > 0 {
                bl_count[l as usize] += 1;
            }
        }
        let mut kraft: i64 = 0;
        let target: i64 = 1i64 << max_b;
        for b in 1..=max_b {
            kraft += (bl_count[b] as i64) << (max_b - b);
        }
        // Reduce oversubscribed Kraft sum by lengthening shorter codes
        while kraft > target {
            let mut b = max_b - 1;
            while b >= 1 && bl_count[b] == 0 {
                b -= 1;
            }
            if b == 0 {
                break;
            }
            bl_count[b] -= 1;
            bl_count[b + 1] += 2;
            bl_count[max_b] -= 1;
            kraft -= 1;
        }
        // Assign lengths in descending frequency order (shortest codes to most frequent symbols)
        syms.reverse();
        let mut cur_len = 1usize;
        for &(_, sym) in &syms {
            while cur_len <= max_b && bl_count[cur_len] == 0 {
                cur_len += 1;
            }
            lengths[sym] = cur_len as u8;
            bl_count[cur_len] -= 1;
        }
    }

    lengths
}

fn build_canonical_codes(lengths: &[u8]) -> Vec<(u16, u8)> {
    let mut bl_count = [0u16; 16];
    for &l in lengths {
        if l > 0 {
            bl_count[l as usize] += 1;
        }
    }
    let mut next_code = [0u32; 16];
    let mut code = 0u32;
    for bits in 1..16 {
        code = (code + bl_count[bits - 1] as u32) << 1;
        next_code[bits] = code;
    }
    let mut out = vec![(0u16, 0u8); lengths.len()];
    for (sym, &l) in lengths.iter().enumerate() {
        if l > 0 {
            let c = next_code[l as usize];
            next_code[l as usize] += 1;
            out[sym] = (reverse_bits(c, l), l);
        }
    }
    out
}

/// Compact token stream from LZ77 pass:
/// - `lit_or_len < 256`: literal byte
/// - `lit_or_len >= 257`: match length `lit_or_len - 254` (`3..=258`) with `dist` (`1..=32768`)
#[derive(Clone, Copy)]
struct Token {
    lit_or_len: u16,
    dist: u16,
}

enum EncodedBlock<'a> {
    Bits(Vec<u8>, u32),
    Stored(&'a [u8], bool),
}

/// Compress a single block (`<= 256 KiB` recommended) into a raw DEFLATE block (`bfinal` flag
/// controls BFINAL bit). Chooses automatically between Dynamic Huffman (`BTYPE=10`), Fixed
/// Huffman (`BTYPE=01`), and Stored (`BTYPE=00`) for optimal speed & compression ratio!
fn compress_deflate_block<'a>(data: &'a [u8], bfinal: bool) -> EncodedBlock<'a> {
    let n = data.len();
    if n == 0 {
        let mut bw = BitWriter::with_capacity(4);
        bw.write_bits(if bfinal { 0b011 } else { 0b010 }, 3);
        let (code, len) = FIXED_LITLEN[256];
        bw.write_bits(code as u32, len as u32);
        let (b, r) = bw.finish_bits();
        return EncodedBlock::Bits(b, r);
    }

    // Adaptive hash table size avoids 256 KiB allocation/zeroing on small blocks!
    let hash_bits: u32 = if n <= 1024 {
        9
    } else if n <= 4096 {
        11
    } else if n <= 16384 {
        13
    } else {
        15
    };
    let hash_size = 1usize << hash_bits;
    let hash_shift = 32 - hash_bits;
    let win_size = hash_size.min(32768);
    let win_mask = win_size - 1;
    const MAX_DIST: usize = 32768;
    const MAX_LEN: usize = 258;

    let mut head = vec![u32::MAX; hash_size];
    let mut prev = vec![u32::MAX; win_size];

    let mut tokens: Vec<Token> = Vec::with_capacity(n / 2 + 16);
    let mut lit_freqs = [0u32; 286];
    let mut dist_freqs = [0u32; 30];
    let mut matched_bytes = 0usize;
    let mut miss_streak = 0usize;
    let mut checked_incompressible = false;

    let mut pos = 0usize;
    while pos < n {
        // Fast incompressibility bailout: if the first 8 KiB yielded < 3% matched bytes
        // (e.g., already-compressed PNG/AppIcon.icns/JPEG/encrypted blocks), emit Stored immediately!
        if !checked_incompressible && pos >= 8192 && n >= 16384 {
            checked_incompressible = true;
            if matched_bytes * 32 < pos {
                return EncodedBlock::Stored(data, bfinal);
            }
        }

        // Fast RLE scanner: if the current byte equals the previous byte and repeats >= 4 times,
        // emit distance-1 matches directly at full u64 bandwidth without touching the hash table!
        if pos > 0 && pos + 4 <= n {
            let b = data[pos - 1];
            if data[pos] == b && data[pos + 1] == b && data[pos + 2] == b && data[pos + 3] == b {
                let max_m = (n - pos).min(MAX_LEN);
                let fill8 = u64::from_ne_bytes([b; 8]);
                let mut m = 4;
                while m + 8 <= max_m
                    && u64::from_ne_bytes([
                        data[pos + m],
                        data[pos + m + 1],
                        data[pos + m + 2],
                        data[pos + m + 3],
                        data[pos + m + 4],
                        data[pos + m + 5],
                        data[pos + m + 6],
                        data[pos + m + 7],
                    ]) == fill8
                {
                    m += 8;
                }
                while m < max_m && data[pos + m] == b {
                    m += 1;
                }
                let l_idx = LEN_LUT[m] as usize;
                lit_freqs[257 + l_idx] += 1;
                dist_freqs[0] += 1;
                tokens.push(Token {
                    lit_or_len: (254 + m) as u16,
                    dist: 1,
                });
                matched_bytes += m;
                miss_streak = 0;
                pos += m;
                continue;
            }
        }

        let mut best_len = 0usize;
        let mut best_dist = 0usize;

        if pos + 4 <= n {
            let h = hash4_masked(data, pos, hash_shift);
            let mut cur = head[h];
            prev[pos & win_mask] = cur;
            head[h] = pos as u32;

            let target4 = u32::from_le_bytes([
                data[pos],
                data[pos + 1],
                data[pos + 2],
                data[pos + 3],
            ]);
            let max_m = (n - pos).min(MAX_LEN);
            let max_chain = if miss_streak >= 32 { 2 } else { 8 };
            let mut chain = 0usize;

            while cur != u32::MAX && chain < max_chain {
                let cand = cur as usize;
                let dist = pos.wrapping_sub(cand);
                if dist == 0 || dist > MAX_DIST || cand >= pos {
                    break;
                }
                if best_len == 0 || data[cand + best_len] == data[pos + best_len] {
                    let cand4 = u32::from_le_bytes([
                        data[cand],
                        data[cand + 1],
                        data[cand + 2],
                        data[cand + 3],
                    ]);
                    if cand4 == target4 {
                        let mut m = 4;
                        while m + 8 <= max_m
                            && data[cand + m..cand + m + 8] == data[pos + m..pos + m + 8]
                        {
                            m += 8;
                        }
                        while m < max_m && data[cand + m] == data[pos + m] {
                            m += 1;
                        }
                        if m > best_len {
                            best_len = m;
                            best_dist = dist;
                            if best_len >= 32 || best_len == max_m {
                                break;
                            }
                        }
                    }
                }
                let next = prev[cand & win_mask];
                if next >= cur {
                    break;
                }
                cur = next;
                chain += 1;
            }
        }

        if best_len >= 4 {
            let l_idx = LEN_LUT[best_len] as usize;
            let d_idx = dist_code(best_dist);
            lit_freqs[257 + l_idx] += 1;
            dist_freqs[d_idx] += 1;
            tokens.push(Token {
                lit_or_len: (254 + best_len) as u16,
                dist: best_dist as u16,
            });
            matched_bytes += best_len;
            miss_streak = 0;
            if best_len <= 16 {
                let end_skip = (pos + best_len).min(n.saturating_sub(3));
                for p in (pos + 1)..end_skip {
                    let h = hash4_masked(data, p, hash_shift);
                    prev[p & win_mask] = head[h];
                    head[h] = p as u32;
                }
            }
            pos += best_len;
        } else {
            let b = data[pos];
            lit_freqs[b as usize] += 1;
            tokens.push(Token {
                lit_or_len: b as u16,
                dist: 0,
            });
            miss_streak += 1;
            pos += 1;
        }
    }
    lit_freqs[256] = 1; // EOB

    // Choose Dynamic Huffman (`BTYPE=10`) when block has enough tokens to pay for the ~40-byte header
    let use_dynamic = tokens.len() >= 192;
    let mut bw = BitWriter::with_capacity(n / 2 + 64);

    if use_dynamic {
        let lit_lens = build_huffman_lengths(&lit_freqs, 15);
        // Ensure at least 1 distance code exists (RFC 1951 requires HDIST >= 1)
        if dist_freqs.iter().all(|&f| f == 0) {
            dist_freqs[0] = 1;
        }
        let dist_lens = build_huffman_lengths(&dist_freqs, 15);
        let lit_codes = build_canonical_codes(&lit_lens);
        let dist_codes = build_canonical_codes(&dist_lens);

        let mut hlit = 286usize;
        while hlit > 257 && lit_lens[hlit - 1] == 0 {
            hlit -= 1;
        }
        let mut hdist = 30usize;
        while hdist > 1 && dist_lens[hdist - 1] == 0 {
            hdist -= 1;
        }

        // RLE-encode combined litlen + dist code lengths using RFC 1951 symbols 16, 17, 18
        let mut combined = Vec::with_capacity(hlit + hdist);
        combined.extend_from_slice(&lit_lens[..hlit]);
        combined.extend_from_slice(&dist_lens[..hdist]);

        let mut cl_syms: Vec<(u8, u8, u8)> = Vec::with_capacity(combined.len()); // (sym, extra_val, extra_bits)
        let mut cl_freqs = [0u32; 19];
        let mut i = 0usize;
        while i < combined.len() {
            let v = combined[i];
            let mut run = 1usize;
            while i + run < combined.len() && combined[i + run] == v {
                run += 1;
            }
            if v == 0 {
                while run >= 11 {
                    let take = run.min(138);
                    cl_syms.push((18, (take - 11) as u8, 7));
                    cl_freqs[18] += 1;
                    run -= take;
                }
                if run >= 3 {
                    cl_syms.push((17, (run - 3) as u8, 3));
                    cl_freqs[17] += 1;
                    run = 0;
                }
                while run > 0 {
                    cl_syms.push((0, 0, 0));
                    cl_freqs[0] += 1;
                    run -= 1;
                }
            } else {
                cl_syms.push((v, 0, 0));
                cl_freqs[v as usize] += 1;
                run -= 1;
                while run >= 3 {
                    let take = run.min(6);
                    cl_syms.push((16, (take - 3) as u8, 2));
                    cl_freqs[16] += 1;
                    run -= take;
                }
                while run > 0 {
                    cl_syms.push((v, 0, 0));
                    cl_freqs[v as usize] += 1;
                    run -= 1;
                }
            }
            i += combined[i..].iter().take_while(|&&x| x == v).count();
        }

        let cl_lens = build_huffman_lengths(&cl_freqs, 7);
        let cl_codes = build_canonical_codes(&cl_lens);
        let mut hclen = 19usize;
        while hclen > 4 && cl_lens[CL_ORDER[hclen - 1]] == 0 {
            hclen -= 1;
        }

        // Write Dynamic Huffman header (BTYPE = 10)
        bw.write_bits(if bfinal { 0b101 } else { 0b100 }, 3);
        bw.write_bits((hlit - 257) as u32, 5);
        bw.write_bits((hdist - 1) as u32, 5);
        bw.write_bits((hclen - 4) as u32, 4);
        for &sym in &CL_ORDER[..hclen] {
            bw.write_bits(cl_lens[sym] as u32, 3);
        }
        for &(sym, extra, ebits) in &cl_syms {
            let (c, l) = cl_codes[sym as usize];
            bw.write_bits(c as u32, l as u32);
            if ebits > 0 {
                bw.write_bits(extra as u32, ebits as u32);
            }
        }

        // Emit compressed tokens
        for t in &tokens {
            if t.dist == 0 {
                let (c, l) = lit_codes[t.lit_or_len as usize];
                bw.write_bits(c as u32, l as u32);
            } else {
                let mlen = (t.lit_or_len - 254) as usize;
                let l_idx = LEN_LUT[mlen] as usize;
                let (lc, ll) = lit_codes[257 + l_idx];
                bw.write_bits(lc as u32, ll as u32);
                let le = LEN_EXTRA[l_idx] as u32;
                if le > 0 {
                    bw.write_bits((mlen as u32) - (LEN_BASE[l_idx] as u32), le);
                }
                let d_idx = dist_code(t.dist as usize);
                let (dc, dl) = dist_codes[d_idx];
                bw.write_bits(dc as u32, dl as u32);
                let de = DIST_EXTRA[d_idx] as u32;
                if de > 0 {
                    bw.write_bits((t.dist as u32) - (DIST_BASE[d_idx] as u32), de);
                }
            }
        }
        let (eob_c, eob_l) = lit_codes[256];
        bw.write_bits(eob_c as u32, eob_l as u32);
    } else {
        bw.write_bits(if bfinal { 0b011 } else { 0b010 }, 3);
        for t in &tokens {
            if t.dist == 0 {
                let (c, l) = FIXED_LITLEN[t.lit_or_len as usize];
                bw.write_bits(c as u32, l as u32);
            } else {
                let mlen = (t.lit_or_len - 254) as usize;
                let l_idx = LEN_LUT[mlen] as usize;
                let (lc, ll) = FIXED_LITLEN[257 + l_idx];
                bw.write_bits(lc as u32, ll as u32);
                let le = LEN_EXTRA[l_idx] as u32;
                if le > 0 {
                    bw.write_bits((mlen as u32) - (LEN_BASE[l_idx] as u32), le);
                }
                let d_idx = dist_code(t.dist as usize);
                bw.write_bits(REV5[d_idx] as u32, 5);
                let de = DIST_EXTRA[d_idx] as u32;
                if de > 0 {
                    bw.write_bits((t.dist as u32) - (DIST_BASE[d_idx] as u32), de);
                }
            }
        }
        let (eob_c, eob_l) = FIXED_LITLEN[256];
        bw.write_bits(eob_c as u32, eob_l as u32);
    }

    let (compressed, rem_bits) = bw.finish_bits();
    let stored_size = n + n.div_ceil(65535) * 5;
    if compressed.len() >= stored_size {
        return EncodedBlock::Stored(data, bfinal);
    }
    EncodedBlock::Bits(compressed, rem_bits)
}

/// Stitch multiple pre-compressed independent DEFLATE blocks (Dynamic, Fixed, or Stored) into
/// one bit-exact RFC 1951 stream, respecting RFC 1951 byte-alignment for any Stored blocks.
fn stitch_deflate_blocks(blocks: &[EncodedBlock<'_>]) -> Vec<u8> {
    let total_bytes: usize = blocks
        .iter()
        .map(|blk| match blk {
            EncodedBlock::Bits(b, _) => b.len(),
            EncodedBlock::Stored(d, _) => d.len() + d.len().div_ceil(65535) * 5 + 1,
        })
        .sum();
    let mut out = Vec::with_capacity(total_bytes + 4);
    let mut acc = 0u64;
    let mut bits = 0u32;

    for blk in blocks {
        match blk {
            EncodedBlock::Bits(bytes, rem_bits) => {
                if bytes.is_empty() {
                    continue;
                }
                let full_bytes = if *rem_bits == 0 {
                    bytes.len()
                } else {
                    bytes.len() - 1
                };
                if bits == 0 {
                    out.extend_from_slice(&bytes[..full_bytes]);
                } else {
                    for &b in &bytes[..full_bytes] {
                        acc |= (b as u64) << bits;
                        out.push((acc & 0xff) as u8);
                        acc >>= 8;
                    }
                }
                if *rem_bits > 0 {
                    let last = *bytes.last().unwrap() as u64;
                    acc |= (last & ((1u64 << rem_bits) - 1)) << bits;
                    bits += *rem_bits;
                    while bits >= 8 {
                        out.push((acc & 0xff) as u8);
                        acc >>= 8;
                        bits -= 8;
                    }
                }
            }
            EncodedBlock::Stored(data, bfinal) => {
                let mut pos = 0usize;
                while pos < data.len() {
                    let take = (data.len() - pos).min(65535);
                    let is_last = *bfinal && (pos + take == data.len());
                    // Write 3-bit stored block header: BFINAL + BTYPE=00
                    acc |= (if is_last { 1u64 } else { 0u64 }) << bits;
                    bits += 3;
                    while bits >= 8 {
                        out.push((acc & 0xff) as u8);
                        acc >>= 8;
                        bits -= 8;
                    }
                    // Flush remaining bits to exact byte boundary before LEN/NLEN
                    if bits > 0 {
                        out.push((acc & 0xff) as u8);
                        acc = 0;
                        bits = 0;
                    }
                    let len = take as u16;
                    out.extend_from_slice(&len.to_le_bytes());
                    out.extend_from_slice(&(!len).to_le_bytes());
                    out.extend_from_slice(&data[pos..pos + take]);
                    pos += take;
                }
            }
        }
    }
    if bits > 0 {
        out.push((acc & 0xff) as u8);
    }
    out
}

/// Compress `data` using Dynamic Huffman + fast RLE/LZ77 RFC 1951 DEFLATE.
pub fn deflate_compress(data: &[u8]) -> Vec<u8> {
    if data.is_empty() {
        return vec![0x03, 0x00];
    }
    const BLOCK_SIZE: usize = 256 * 1024;
    if data.len() <= BLOCK_SIZE {
        let blk = compress_deflate_block(data, true);
        return match blk {
            EncodedBlock::Bits(b, _) => b,
            other => stitch_deflate_blocks(&[other]),
        };
    }
    let chunks: Vec<&[u8]> = data.chunks(BLOCK_SIZE).collect();
    let last_idx = chunks.len() - 1;
    let blocks: Vec<EncodedBlock<'_>> = chunks
        .iter()
        .enumerate()
        .map(|(i, c)| compress_deflate_block(c, i == last_idx))
        .collect();
    stitch_deflate_blocks(&blocks)
}

/// Compress `data` in parallel across CPU cores into ONE standard RFC 1951 DEFLATE stream.
pub fn deflate_compress_parallel(data: &[u8]) -> Vec<u8> {
    const BLOCK_SIZE: usize = 64 * 1024;
    let threads = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(1)
        .min(8);
    if data.len() < BLOCK_SIZE * 2 || threads <= 1 {
        return deflate_compress(data);
    }
    let chunks: Vec<&[u8]> = data.chunks(BLOCK_SIZE).collect();
    let last_idx = chunks.len() - 1;
    let per = chunks.len().div_ceil(threads);
    let blocks: Vec<EncodedBlock<'_>> = std::thread::scope(|scope| {
        let handles: Vec<_> = chunks
            .chunks(per)
            .enumerate()
            .map(|(bi, batch)| {
                let base = bi * per;
                scope.spawn(move || {
                    batch
                        .iter()
                        .enumerate()
                        .map(|(li, c)| compress_deflate_block(c, base + li == last_idx))
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        handles
            .into_iter()
            .flat_map(|h| h.join().unwrap())
            .collect()
    });
    stitch_deflate_blocks(&blocks)
}

/// Standard RFC 1950 zlib wrapper around DEFLATE (`0x78 0x9c` + deflate + Adler-32).
pub fn zlib_compress(data: &[u8]) -> Vec<u8> {
    let body = deflate_compress(data);
    let mut out = Vec::with_capacity(body.len() + 6);
    out.push(0x78);
    out.push(0x9c);
    out.extend_from_slice(&body);
    out.extend_from_slice(&adler32(data).to_be_bytes());
    out
}

/// Multi-core parallel RFC 1950 zlib compressor (runs DEFLATE + Adler-32 concurrently).
pub fn zlib_compress_parallel(data: &[u8]) -> Vec<u8> {
    if data.len() < 128 * 1024 {
        return zlib_compress(data);
    }
    let (body, cksum) = std::thread::scope(|scope| {
        let h_adler = scope.spawn(|| adler32(data));
        let body = deflate_compress_parallel(data);
        (body, h_adler.join().unwrap())
    });
    let mut out = Vec::with_capacity(body.len() + 6);
    out.push(0x78);
    out.push(0x9c);
    out.extend_from_slice(&body);
    out.extend_from_slice(&cksum.to_be_bytes());
    out
}

/// Standard RFC 1952 gzip wrapper around DEFLATE (used for Apple `.pkg` CPIO `Payload`).
pub fn gzip_compress(data: &[u8]) -> Vec<u8> {
    let body = deflate_compress(data);
    let mut out = Vec::with_capacity(body.len() + 18);
    out.extend_from_slice(&[0x1f, 0x8b, 0x08, 0x00, 0, 0, 0, 0, 0x00, 0x03]);
    out.extend_from_slice(&body);
    out.extend_from_slice(&crc32(data).to_le_bytes());
    out.extend_from_slice(&(data.len() as u32).to_le_bytes());
    out
}

/// Multi-core parallel RFC 1952 gzip compressor (single standard gzip stream, parallel blocks + CRC-32).
pub fn gzip_compress_parallel(data: &[u8]) -> Vec<u8> {
    if data.len() < 128 * 1024 {
        return gzip_compress(data);
    }
    let (body, cksum) = std::thread::scope(|scope| {
        let h_crc = scope.spawn(|| crc32(data));
        let body = deflate_compress_parallel(data);
        (body, h_crc.join().unwrap())
    });
    let mut out = Vec::with_capacity(body.len() + 18);
    out.extend_from_slice(&[0x1f, 0x8b, 0x08, 0x00, 0, 0, 0, 0, 0x00, 0x03]);
    out.extend_from_slice(&body);
    out.extend_from_slice(&cksum.to_le_bytes());
    out.extend_from_slice(&(data.len() as u32).to_le_bytes());
    out
}

// ================================================================================================
// Pure-Rust RFC 1950 / RFC 1951 Zlib Decompressor (for deep `.pkg` TOC & `.dmg` verification)
// ================================================================================================

struct BitReader<'a> {
    data: &'a [u8],
    pos: usize,
    acc: u64,
    bits: u32,
}

impl<'a> BitReader<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self {
            data,
            pos: 0,
            acc: 0,
            bits: 0,
        }
    }

    fn ensure(&mut self, n: u32) -> Result<(), String> {
        while self.bits < n {
            if self.pos >= self.data.len() {
                return Err("unexpected EOF in deflate stream".into());
            }
            self.acc |= (self.data[self.pos] as u64) << self.bits;
            self.pos += 1;
            self.bits += 8;
        }
        Ok(())
    }

    fn read_bits(&mut self, n: u32) -> Result<u32, String> {
        if n == 0 {
            return Ok(0);
        }
        self.ensure(n)?;
        let v = (self.acc & ((1u64 << n) - 1)) as u32;
        self.acc >>= n;
        self.bits -= n;
        Ok(v)
    }

    fn align_byte(&mut self) {
        let drop = self.bits % 8;
        self.acc >>= drop;
        self.bits -= drop;
    }

    fn read_u16_le(&mut self) -> Result<u16, String> {
        self.align_byte();
        let lo = self.read_bits(8)? as u16;
        let hi = self.read_bits(8)? as u16;
        Ok(lo | (hi << 8))
    }
}

struct HuffTable {
    counts: [u16; 16],
    symbols: Vec<u16>,
}

impl HuffTable {
    fn build(lengths: &[u8]) -> Result<Self, String> {
        let mut counts = [0u16; 16];
        for &l in lengths {
            if (l as usize) >= 16 {
                return Err("invalid Huffman code length".into());
            }
            if l > 0 {
                counts[l as usize] += 1;
            }
        }
        let mut offsets = [0u16; 16];
        let mut sum = 0u16;
        for bits in 1..16 {
            offsets[bits] = sum;
            sum += counts[bits];
        }
        let mut symbols = vec![0u16; sum as usize];
        for (sym, &l) in lengths.iter().enumerate() {
            if l > 0 {
                let idx = offsets[l as usize] as usize;
                symbols[idx] = sym as u16;
                offsets[l as usize] += 1;
            }
        }
        Ok(Self { counts, symbols })
    }

    fn decode(&self, br: &mut BitReader<'_>) -> Result<u16, String> {
        let mut code = 0i32;
        let mut first = 0i32;
        let mut index = 0i32;
        for len in 1..16 {
            code |= br.read_bits(1)? as i32;
            let count = self.counts[len] as i32;
            if code - count < first {
                return Ok(self.symbols[(index + (code - first)) as usize]);
            }
            index += count;
            first = (first + count) << 1;
            code <<= 1;
        }
        Err("invalid Huffman code in deflate stream".into())
    }
}

/// Decompress a standard RFC 1950 zlib stream and verify its Adler-32 checksum.
pub fn zlib_decompress(data: &[u8]) -> Result<Vec<u8>, String> {
    if data.len() < 6 {
        return Err("zlib stream too short".into());
    }
    let cmf = data[0];
    let flg = data[1];
    if (cmf & 0x0f) != 8 || (((cmf as u16) * 256 + (flg as u16)) % 31) != 0 {
        return Err("invalid zlib header".into());
    }
    let start = if (flg & 0x20) != 0 { 6 } else { 2 };
    let out = deflate_decompress(&data[start..data.len() - 4])?;
    let expected = u32::from_be_bytes(data[data.len() - 4..].try_into().unwrap());
    let actual = adler32(&out);
    if actual != expected {
        return Err(format!("zlib Adler-32 mismatch: got {actual:#x}, want {expected:#x}"));
    }
    Ok(out)
}

/// Decompress a raw RFC 1951 DEFLATE stream (stored, fixed Huffman, and dynamic Huffman).
pub fn deflate_decompress(data: &[u8]) -> Result<Vec<u8>, String> {
    let mut br = BitReader::new(data);
    let mut out = Vec::new();
    let fixed_lit = {
        let mut l = [0u8; 288];
        l[0..144].fill(8);
        l[144..256].fill(9);
        l[256..280].fill(7);
        l[280..288].fill(8);
        HuffTable::build(&l)?
    };
    let fixed_dist = HuffTable::build(&[5u8; 32])?;

    loop {
        let bfinal = br.read_bits(1)?;
        let btype = br.read_bits(2)?;
        match btype {
            0 => {
                let len = br.read_u16_le()? as usize;
                let nlen = br.read_u16_le()?;
                if (len as u16) != !nlen {
                    return Err("corrupt stored deflate block length".into());
                }
                for _ in 0..len {
                    out.push(br.read_bits(8)? as u8);
                }
            }
            1 | 2 => {
                let (dyn_lit, dyn_dist);
                let (lit_tbl, dist_tbl) = if btype == 1 {
                    (&fixed_lit, &fixed_dist)
                } else {
                    let hlit = br.read_bits(5)? as usize + 257;
                    let hdist = br.read_bits(5)? as usize + 1;
                    let hclen = br.read_bits(4)? as usize + 4;
                    let mut cl_lens = [0u8; 19];
                    for i in 0..hclen {
                        cl_lens[CL_ORDER[i]] = br.read_bits(3)? as u8;
                    }
                    let cl_tbl = HuffTable::build(&cl_lens)?;
                    let mut all_lens = Vec::with_capacity(hlit + hdist);
                    while all_lens.len() < hlit + hdist {
                        let sym = cl_tbl.decode(&mut br)?;
                        match sym {
                            0..=15 => all_lens.push(sym as u8),
                            16 => {
                                let rep = br.read_bits(2)? as usize + 3;
                                let prev = *all_lens.last().ok_or("invalid RLE 16")?;
                                all_lens.resize(all_lens.len() + rep, prev);
                            }
                            17 => {
                                let rep = br.read_bits(3)? as usize + 3;
                                all_lens.resize(all_lens.len() + rep, 0);
                            }
                            18 => {
                                let rep = br.read_bits(7)? as usize + 11;
                                all_lens.resize(all_lens.len() + rep, 0);
                            }
                            _ => return Err("invalid code length symbol".into()),
                        }
                    }
                    dyn_lit = HuffTable::build(&all_lens[..hlit])?;
                    dyn_dist = HuffTable::build(&all_lens[hlit..hlit + hdist])?;
                    (&dyn_lit, &dyn_dist)
                };

                loop {
                    let sym = lit_tbl.decode(&mut br)? as usize;
                    if sym < 256 {
                        out.push(sym as u8);
                    } else if sym == 256 {
                        break;
                    } else {
                        let l_idx = sym - 257;
                        if l_idx >= 29 {
                            return Err("invalid deflate length code".into());
                        }
                        let len = (LEN_BASE[l_idx] as usize)
                            + (br.read_bits(LEN_EXTRA[l_idx] as u32)? as usize);
                        let d_idx = dist_tbl.decode(&mut br)? as usize;
                        if d_idx >= 30 {
                            return Err("invalid deflate distance code".into());
                        }
                        let dist = (DIST_BASE[d_idx] as usize)
                            + (br.read_bits(DIST_EXTRA[d_idx] as u32)? as usize);
                        if dist == 0 || dist > out.len() {
                            return Err("deflate distance out of range".into());
                        }
                        for _ in 0..len {
                            let b = out[out.len() - dist];
                            out.push(b);
                        }
                    }
                }
            }
            _ => return Err("reserved deflate block type".into()),
        }
        if bfinal != 0 {
            break;
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sha256::hex_lower;

    #[test]
    fn sha1_crc32_and_base64_vectors() {
        assert_eq!(
            hex_lower(&sha1(b"abc")),
            "a9993e364706816aba3e25717850c26c9cd0d89d"
        );
        assert_eq!(crc32(b"123456789"), 0xcbf4_3926);
        assert_eq!(base64_encode(b"Obuntu", None), "T2J1bnR1");
        assert_eq!(base64_decode("T2J1bnR1"), b"Obuntu");
    }

    #[test]
    fn zlib_dynamic_huffman_and_parallel_roundtrip() {
        let mut input = b"Obuntu Apple-Free macOS UDIF DMG compression test! ".repeat(200);
        input.extend((0u8..=255).cycle().take(4096));
        let z = zlib_compress(&input);
        assert_eq!(&z[0..2], &[0x78, 0x9c]);
        assert!(z.len() < input.len() / 4);
        let round = zlib_decompress(&z).expect("zlib dynamic Huffman roundtrip must succeed");
        assert_eq!(round, input);

        // Multi-block parallel compression (> 512 KiB with skewed PNG-like residuals + RLE runs)
        let mut big = Vec::with_capacity(600_000);
        for i in 0usize..600_000 {
            let b = if (i % 512) < 400 {
                0u8
            } else if (i % 17) == 0 {
                1u8
            } else {
                ((i.wrapping_mul(37)) & 7) as u8
            };
            big.push(b);
        }
        let zp = zlib_compress_parallel(&big);
        assert!(zp.len() < big.len() / 10, "expected >10x ratio, got {} / {}", zp.len(), big.len());
        let round_big = zlib_decompress(&zp).expect("parallel multi-block zlib roundtrip must succeed");
        assert_eq!(round_big, big);

        // Mixed compressible + incompressible pseudo-random + compressible blocks (verifies Stored alignment!)
        let mut mixed = vec![0x42u8; 140_000];
        let mut x = 0x1234_5678_9abc_def0u64;
        for _ in 0..140_000 {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            mixed.push((x & 0xff) as u8);
        }
        mixed.extend_from_slice(&vec![0x00u8; 140_000]);
        let zm = zlib_compress_parallel(&mixed);
        let round_mixed = zlib_decompress(&zm).expect("mixed stored+dynamic parallel zlib roundtrip");
        assert_eq!(round_mixed, mixed);
    }
}
