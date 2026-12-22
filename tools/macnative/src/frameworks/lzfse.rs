//! Pure-Rust Apple LZFSE (`bvx1`, `bvx2`, `bvxn`, `bvx-`, `bvx$`) and LZVN decoder.
//!
//! Follows Apple's public BSD-3 LZFSE bitstream specification so both `libcompression`
//! (`COMPRESSION_LZFSE`) and CoreUI `Assets.car` (`MLEC` / `dmp2` Deepmap2) bitmaps
//! decode natively with zero external dependencies.

#![allow(dead_code)]

const MAGIC_EOS: u32 = 0x24787662;  // "bvx$"
const MAGIC_RAW: u32 = 0x2d787662;  // "bvx-"
const MAGIC_V1: u32 = 0x31787662;   // "bvx1"
const MAGIC_V2: u32 = 0x32787662;   // "bvx2"
const MAGIC_LZVN: u32 = 0x6e787662; // "bvxn"

const NUM_L_STATES: usize = 64;
const NUM_M_STATES: usize = 64;
const NUM_D_STATES: usize = 256;
const NUM_LIT_STATES: usize = 1024;

const NUM_L_SYMS: usize = 20;
const NUM_M_SYMS: usize = 20;
const NUM_D_SYMS: usize = 64;
const NUM_LIT_SYMS: usize = 256;
const TOTAL_FREQS: usize = NUM_L_SYMS + NUM_M_SYMS + NUM_D_SYMS + NUM_LIT_SYMS; // 360

const L_EXTRA_BITS: [u8; NUM_L_SYMS] = [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 2, 3, 5, 8];
const L_BASE_VALUE: [i32; NUM_L_SYMS] = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 20, 28, 60];

const M_EXTRA_BITS: [u8; NUM_M_SYMS] = [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 3, 5, 8, 11];
const M_BASE_VALUE: [i32; NUM_M_SYMS] = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 24, 56, 312];

const D_EXTRA_BITS: [u8; NUM_D_SYMS] = [
    0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3,
    4, 4, 4, 4, 5, 5, 5, 5, 6, 6, 6, 6, 7, 7, 7, 7,
    8, 8, 8, 8, 9, 9, 9, 9, 10, 10, 10, 10, 11, 11, 11, 11,
    12, 12, 12, 12, 13, 13, 13, 13, 14, 14, 14, 14, 15, 15, 15, 15,
];
const D_BASE_VALUE: [i32; NUM_D_SYMS] = [
    0, 1, 2, 3, 4, 6, 8, 10, 12, 16, 20, 24, 28, 36, 44, 52,
    60, 76, 92, 108, 124, 156, 188, 220, 252, 316, 380, 444, 508, 636, 764, 892,
    1020, 1276, 1532, 1788, 2044, 2556, 3068, 3580, 4092, 5116, 6140, 7164, 8188, 10236, 12284, 14332,
    16380, 20476, 24572, 28668, 32764, 40956, 49148, 57340, 65532, 81916, 98300, 114684, 131068, 163836, 196604, 229372,
];

fn rd_u32(b: &[u8], off: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(off..off + 4)?.try_into().ok()?))
}
fn rd_u16(b: &[u8], off: usize) -> Option<u16> {
    Some(u16::from_le_bytes(b.get(off..off + 2)?.try_into().ok()?))
}
fn rd_u64(b: &[u8], off: usize) -> Option<u64> {
    Some(u64::from_le_bytes(b.get(off..off + 8)?.try_into().ok()?))
}

fn bits(v: u64, offset: u32, width: u32) -> u64 {
    (v >> offset) & ((1u64 << width) - 1)
}

#[derive(Clone, Copy, Default)]
struct LitEntry {
    k: i8,
    symbol: u8,
    delta: i16,
}

#[derive(Clone, Copy, Default)]
struct ValueEntry {
    total_bits: u8,
    value_bits: u8,
    delta: i16,
    vbase: i32,
}

struct BackBitStream<'a> {
    buf: &'a [u8],
    /// Byte offset of the next byte to consume (moves backward toward 0).
    pos: usize,
    accum: u64,
    accum_nbits: i32,
}

impl<'a> BackBitStream<'a> {
    fn init(buf: &'a [u8], nbits: i32) -> Option<Self> {
        // Apple FSE in_init_stream: pos starts at buf.len(), pull initial chunk based on nbits (<= 0).
        let mut s = Self {
            buf,
            pos: buf.len(),
            accum: 0,
            accum_nbits: 0,
        };
        if nbits > 0 || nbits < -64 {
            return None;
        }
        if nbits != 0 {
            if s.pos < 8 {
                // Handle streams shorter than 8 bytes cleanly.
                let avail = s.pos;
                let mut tmp = [0u8; 8];
                tmp[8 - avail..8].copy_from_slice(&s.buf[..avail]);
                let raw = u64::from_le_bytes(tmp);
                s.accum = raw >> (-nbits as u32);
                s.accum_nbits = (avail as i32) * 8 + nbits;
                s.pos = 0;
            } else {
                s.pos -= 8;
                let raw = rd_u64(s.buf, s.pos)?;
                s.accum = raw;
                s.accum_nbits = 64 + nbits;
            }
        } else {
            if s.pos >= 7 {
                s.pos -= 7;
                let mut tmp = [0u8; 8];
                tmp[..7].copy_from_slice(&s.buf[s.pos..s.pos + 7]);
                s.accum = u64::from_le_bytes(tmp);
                s.accum_nbits = 56;
            } else {
                let avail = s.pos;
                let mut tmp = [0u8; 8];
                tmp[..avail].copy_from_slice(&s.buf[..avail]);
                s.accum = u64::from_le_bytes(tmp);
                s.accum_nbits = (avail as i32) * 8;
                s.pos = 0;
            }
        }
        Some(s)
    }

    #[inline(always)]
    fn flush(&mut self) {
        let nbytes = ((63 - self.accum_nbits) >> 3).max(0) as usize;
        if nbytes == 0 || self.pos == 0 {
            return;
        }
        let take = nbytes.min(self.pos);
        self.pos -= take;
        let mut word = 0u64;
        for i in 0..take {
            word |= (self.buf[self.pos + i] as u64) << (i * 8);
        }
        let shift = (take * 8) as u32;
        if shift < 64 {
            self.accum = (self.accum << shift) | word;
        } else {
            self.accum = word;
        }
        self.accum_nbits += (take * 8) as i32;
    }

    #[inline(always)]
    fn pull(&mut self, n: u32) -> u64 {
        if n == 0 {
            return 0;
        }
        self.accum_nbits -= n as i32;
        if self.accum_nbits < 0 {
            // Pull remaining bits safely (clamped to 0 if slightly past end on final symbol).
            let res = if self.accum_nbits + (n as i32) > 0 {
                self.accum & ((1u64 << n) - 1)
            } else {
                0
            };
            self.accum = 0;
            return res;
        }
        let shift = self.accum_nbits as u32;
        let mask = if n >= 64 { u64::MAX } else { (1u64 << n) - 1 };
        (self.accum >> shift) & mask
    }
}

fn init_lit_table(nstates: usize, freqs: &[u16]) -> Option<Vec<LitEntry>> {
    let mut table = vec![LitEntry::default(); nstates];
    let mut pos = 0usize;
    let mut sum = 0usize;
    for (sym, &f_u16) in freqs.iter().enumerate() {
        let f = f_u16 as usize;
        sum += f;
        if f == 0 {
            continue;
        }
        if sum > nstates {
            return None;
        }
        // k = clz(f) - clz(nstates)
        let k = (f.leading_zeros() as i32) - (nstates.leading_zeros() as i32);
        let j0 = ((2 * nstates) >> k) - f;
        for j in 0..f {
            let e = if j < j0 {
                LitEntry {
                    k: k as i8,
                    symbol: sym as u8,
                    delta: (((f + j) << k) as i32 - nstates as i32) as i16,
                }
            } else {
                LitEntry {
                    k: (k - 1) as i8,
                    symbol: sym as u8,
                    delta: ((j - j0) << (k - 1)) as i16,
                }
            };
            table[pos] = e;
            pos += 1;
        }
    }
    if sum != nstates {
        return None;
    }
    Some(table)
}

fn init_value_table(nstates: usize, freqs: &[u16], extra_bits: &[u8], base_val: &[i32]) -> Option<Vec<ValueEntry>> {
    let mut table = vec![ValueEntry::default(); nstates];
    let mut pos = 0usize;
    let mut sum = 0usize;
    for (sym, &f_u16) in freqs.iter().enumerate() {
        let f = f_u16 as usize;
        sum += f;
        if f == 0 {
            continue;
        }
        if sum > nstates {
            return None;
        }
        let k = (f.leading_zeros() as i32) - (nstates.leading_zeros() as i32);
        let j0 = ((2 * nstates) >> k) - f;
        let vbits = extra_bits[sym];
        let vbase = base_val[sym];
        for j in 0..f {
            let (kk, delta) = if j < j0 {
                (k as u8, (((f + j) << k) as i32 - nstates as i32) as i16)
            } else {
                ((k - 1) as u8, ((j - j0) << (k - 1)) as i16)
            };
            table[pos] = ValueEntry {
                total_bits: kk + vbits,
                value_bits: vbits,
                delta,
                vbase,
            };
            pos += 1;
        }
    }
    if sum != nstates {
        return None;
    }
    Some(table)
}

/// Decode V2 compressed frequency table (`freq_nbits_table` + `freq_value_table` from Apple LZFSE).
fn decode_v2_freq_table(src: &[u8]) -> Option<[u16; TOTAL_FREQS]> {
    const NBITS_TBL: [u8; 32] = [
        2, 3, 2, 5, 2, 3, 2, 8, 2, 3, 2, 5, 2, 3, 2, 14,
        2, 3, 2, 5, 2, 3, 2, 8, 2, 3, 2, 5, 2, 3, 2, 14,
    ];
    const VALUE_TBL: [i16; 32] = [
        0, 2, 1, 4, 0, 3, 1, -1, 0, 2, 1, 5, 0, 3, 1, -1,
        0, 2, 1, 6, 0, 3, 1, -1, 0, 2, 1, 7, 0, 3, 1, -1,
    ];
    let mut freqs = [0u16; TOTAL_FREQS];
    let mut accum: u32 = 0;
    let mut accum_nbits: u32 = 0;
    let mut p = 0usize;
    for f in freqs.iter_mut() {
        while accum_nbits < 16 && p < src.len() {
            accum |= (src[p] as u32) << accum_nbits;
            accum_nbits += 8;
            p += 1;
        }
        let idx = (accum & 31) as usize;
        let n = NBITS_TBL[idx] as u32;
        if n > accum_nbits {
            return None;
        }
        let val = if n == 8 {
            8 + ((accum >> 4) & 0xf) as u16
        } else if n == 14 {
            24 + ((accum >> 4) & 0x3ff) as u16
        } else {
            VALUE_TBL[idx] as u16
        };
        *f = val;
        accum >>= n;
        accum_nbits -= n;
    }
    Some(freqs)
}

struct BlockHeader {
    n_raw_bytes: usize,
    n_payload_bytes: usize,
    n_literals: usize,
    n_matches: usize,
    n_literal_payload_bytes: usize,
    n_lmd_payload_bytes: usize,
    literal_bits: i32,
    literal_state: [u16; 4],
    lmd_bits: i32,
    l_state: u16,
    m_state: u16,
    d_state: u16,
    freqs: [u16; TOTAL_FREQS],
}

fn decode_v1_header(src: &[u8]) -> Option<(BlockHeader, usize)> {
    // V1 header is 770 bytes (50 bytes fixed + 360 * 2 bytes freqs)
    if src.len() < 770 {
        return None;
    }
    let mut h = BlockHeader {
        n_raw_bytes: rd_u32(src, 4)? as usize,
        n_payload_bytes: rd_u32(src, 8)? as usize,
        n_literals: rd_u32(src, 12)? as usize,
        n_matches: rd_u32(src, 16)? as usize,
        n_literal_payload_bytes: rd_u32(src, 20)? as usize,
        n_lmd_payload_bytes: rd_u32(src, 24)? as usize,
        literal_bits: rd_u32(src, 28)? as i32,
        literal_state: [rd_u16(src, 32)?, rd_u16(src, 34)?, rd_u16(src, 36)?, rd_u16(src, 38)?],
        lmd_bits: rd_u32(src, 40)? as i32,
        l_state: rd_u16(src, 44)?,
        m_state: rd_u16(src, 46)?,
        d_state: rd_u16(src, 48)?,
        freqs: [0u16; TOTAL_FREQS],
    };
    for i in 0..TOTAL_FREQS {
        h.freqs[i] = rd_u16(src, 50 + i * 2)?;
    }
    Some((h, 770))
}

fn decode_v2_header(src: &[u8]) -> Option<(BlockHeader, usize)> {
    // V2 header: 4B magic + 4B n_raw_bytes + 3x8B packed fields (32 bytes) + compressed freq table
    if src.len() < 32 {
        return None;
    }
    let n_raw_bytes = rd_u32(src, 4)? as usize;
    let v0 = rd_u64(src, 8)?;
    let v1 = rd_u64(src, 16)?;
    let v2 = rd_u64(src, 24)?;
    let n_literals = bits(v0, 0, 20) as usize;
    let n_literal_payload_bytes = bits(v0, 20, 20) as usize;
    let n_matches = bits(v0, 40, 20) as usize;
    let literal_bits = (bits(v0, 60, 3) as i32) - 7;
    let literal_state = [
        bits(v1, 0, 10) as u16,
        bits(v1, 10, 10) as u16,
        bits(v1, 20, 10) as u16,
        bits(v1, 30, 10) as u16,
    ];
    let n_lmd_payload_bytes = bits(v1, 40, 20) as usize;
    let lmd_bits = (bits(v1, 60, 3) as i32) - 7;
    let header_size = bits(v2, 0, 32) as usize;
    let l_state = bits(v2, 32, 10) as u16;
    let m_state = bits(v2, 42, 10) as u16;
    let d_state = bits(v2, 52, 10) as u16;
    if header_size < 32 || header_size > src.len() {
        return None;
    }
    let freqs = decode_v2_freq_table(&src[32..header_size])?;
    let h = BlockHeader {
        n_raw_bytes,
        n_payload_bytes: n_literal_payload_bytes.checked_add(n_lmd_payload_bytes)?,
        n_literals,
        n_matches,
        n_literal_payload_bytes,
        n_lmd_payload_bytes,
        literal_bits,
        literal_state,
        lmd_bits,
        l_state,
        m_state,
        d_state,
        freqs,
    };
    Some((h, header_size))
}

fn decode_fse_block(h: &BlockHeader, lit_payload: &[u8], lmd_payload: &[u8], out: &mut Vec<u8>) -> Option<()> {
    let l_tbl = init_value_table(NUM_L_STATES, &h.freqs[0..20], &L_EXTRA_BITS, &L_BASE_VALUE)?;
    let m_tbl = init_value_table(NUM_M_STATES, &h.freqs[20..40], &M_EXTRA_BITS, &M_BASE_VALUE)?;
    let d_tbl = init_value_table(NUM_D_STATES, &h.freqs[40..104], &D_EXTRA_BITS, &D_BASE_VALUE)?;
    let lit_tbl = init_lit_table(NUM_LIT_STATES, &h.freqs[104..360])?;

    // 1. Decode all literals (4 interleaved FSE streams)
    let n_lits = h.n_literals;
    let mut literals = vec![0u8; n_lits + 4];
    let mut lits_stream = BackBitStream::init(lit_payload, h.literal_bits)?;
    let mut st = h.literal_state;
    let mut li = 0usize;
    while li < n_lits {
        lits_stream.flush();
        for lane in 0..4 {
            let e = *lit_tbl.get(st[lane] as usize)?;
            let k = e.k as u32;
            let b = lits_stream.pull(k) as i32;
            st[lane] = (e.delta as i32 + b) as u16;
            if li + lane < n_lits {
                literals[li + lane] = e.symbol;
            }
        }
        li += 4;
    }

    // 2. Decode LMD stream and replay literals + back-references into `out`
    let mut lmd_stream = BackBitStream::init(lmd_payload, h.lmd_bits)?;
    let mut ls = h.l_state as usize;
    let mut ms = h.m_state as usize;
    let mut ds = h.d_state as usize;
    let mut prev_d: usize = 0;
    let mut lit_pos: usize = 0;
    let start_out = out.len();
    out.reserve(h.n_raw_bytes);

    for _ in 0..h.n_matches {
        lmd_stream.flush();
        let le = *l_tbl.get(ls)?;
        let lb = lmd_stream.pull(le.total_bits as u32);
        let l_val = (le.vbase + (lb & ((1u64 << le.value_bits) - 1)) as i32) as usize;
        ls = (le.delta as i32 + (lb >> le.value_bits) as i32) as usize;

        let me = *m_tbl.get(ms)?;
        let mb = lmd_stream.pull(me.total_bits as u32);
        let m_val = (me.vbase + (mb & ((1u64 << me.value_bits) - 1)) as i32) as usize;
        ms = (me.delta as i32 + (mb >> me.value_bits) as i32) as usize;

        let de = *d_tbl.get(ds)?;
        let db = lmd_stream.pull(de.total_bits as u32);
        let d_raw = (de.vbase + (db & ((1u64 << de.value_bits) - 1)) as i32) as usize;
        ds = (de.delta as i32 + (db >> de.value_bits) as i32) as usize;

        let d_val = if d_raw != 0 {
            prev_d = d_raw;
            d_raw
        } else {
            prev_d
        };

        if l_val > 0 {
            if lit_pos + l_val > n_lits {
                return None;
            }
            out.extend_from_slice(&literals[lit_pos..lit_pos + l_val]);
            lit_pos += l_val;
        }
        if m_val > 0 {
            if d_val == 0 || d_val > out.len() {
                return None;
            }
            for _ in 0..m_val {
                let b = out[out.len() - d_val];
                out.push(b);
            }
        }
    }

    if out.len() - start_out != h.n_raw_bytes {
        // Tolerate trailing literals if encoder placed remaining bytes without final match.
        if lit_pos < n_lits && out.len() - start_out < h.n_raw_bytes {
            let rem = (h.n_raw_bytes - (out.len() - start_out)).min(n_lits - lit_pos);
            out.extend_from_slice(&literals[lit_pos..lit_pos + rem]);
        }
    }
    Some(())
}

/// Decode a raw LZVN payload into `out` (appending `expected` bytes).
pub fn decode_lzvn(src: &[u8], expected: usize, out: &mut Vec<u8>) -> Option<()> {
    let mut p = 0usize;
    let mut d: usize = 0;
    let start = out.len();
    out.reserve(expected);
    while p < src.len() {
        let opc = src[p];
        match opc {
            0x06 => {
                // EOS
                break;
            }
            0x0e | 0x16 => {
                // NOP
                p += 1;
            }
            0xe0 => {
                // lrg_l: literal len = next_byte + 16
                if p + 2 > src.len() {
                    return None;
                }
                let l = src[p + 1] as usize + 16;
                p += 2;
                if p + l > src.len() {
                    return None;
                }
                out.extend_from_slice(&src[p..p + l]);
                p += l;
            }
            0xe1..=0xef => {
                // sml_l: literal len = opc & 0x0f
                let l = (opc & 0x0f) as usize;
                p += 1;
                if p + l > src.len() {
                    return None;
                }
                out.extend_from_slice(&src[p..p + l]);
                p += l;
            }
            0xf0 => {
                // lrg_m: match len = next_byte + 16 (uses previous distance)
                if p + 2 > src.len() {
                    return None;
                }
                let m = src[p + 1] as usize + 16;
                p += 2;
                if d == 0 || d > out.len() {
                    return None;
                }
                for _ in 0..m {
                    let b = out[out.len() - d];
                    out.push(b);
                }
            }
            0xf1..=0xff => {
                // sml_m: match len = opc & 0x0f (uses previous distance)
                let m = (opc & 0x0f) as usize;
                p += 1;
                if d == 0 || d > out.len() {
                    return None;
                }
                for _ in 0..m {
                    let b = out[out.len() - d];
                    out.push(b);
                }
            }
            0x07 | 0x0f | 0x17 | 0x1f | 0x27 | 0x2f | 0x37 | 0x3f
            | 0x47 | 0x4f | 0x57 | 0x5f | 0x67 | 0x6f | 0x77 | 0x7f
            | 0x87 | 0x8f | 0x97 | 0x9f | 0xa7 | 0xaf | 0xb7 | 0xbf
            | 0xc7 | 0xcf | 0xd7 | 0xdf => {
                // lrg_d (low 3 bits == 7): 2-byte distance
                if p + 3 > src.len() {
                    return None;
                }
                let l = ((opc >> 6) & 3) as usize;
                let m = (((opc >> 3) & 7) + 3) as usize;
                d = u16::from_le_bytes([src[p + 1], src[p + 2]]) as usize;
                p += 3;
                if p + l > src.len() {
                    return None;
                }
                out.extend_from_slice(&src[p..p + l]);
                p += l;
                if d == 0 || d > out.len() {
                    return None;
                }
                for _ in 0..m {
                    let b = out[out.len() - d];
                    out.push(b);
                }
            }
            0x46 | 0x4e | 0x56 | 0x5e | 0x66 | 0x6e | 0x76 | 0x7e
            | 0x86 | 0x8e | 0x96 | 0x9e | 0xa6 | 0xae | 0xb6 | 0xbe
            | 0xc6 | 0xce | 0xd6 | 0xde | 0x1e | 0x26 | 0x2e | 0x36 | 0x3e => {
                // pre_d (low 3 bits == 6, excluding 0x06/0x0e/0x16)
                let l = ((opc >> 6) & 3) as usize;
                let m = (((opc >> 3) & 7) + 3) as usize;
                p += 1;
                if p + l > src.len() {
                    return None;
                }
                out.extend_from_slice(&src[p..p + l]);
                p += l;
                if d == 0 || d > out.len() {
                    return None;
                }
                for _ in 0..m {
                    let b = out[out.len() - d];
                    out.push(b);
                }
            }
            0xa0..=0xbf => {
                // med_d (top 3 bits == 101): 3-byte op
                if p + 3 > src.len() {
                    return None;
                }
                let b1 = src[p + 1] as usize;
                let b2 = src[p + 2] as usize;
                let l = ((opc >> 3) & 3) as usize;
                let m = ((((opc & 7) as usize) << 2) | (b1 & 3)) + 3;
                d = (b2 << 6) | (b1 >> 2);
                p += 3;
                if p + l > src.len() {
                    return None;
                }
                out.extend_from_slice(&src[p..p + l]);
                p += l;
                if d == 0 || d > out.len() {
                    return None;
                }
                for _ in 0..m {
                    let b = out[out.len() - d];
                    out.push(b);
                }
            }
            0x70..=0x75 | 0xd0..=0xd5 => return None,
            _ => {
                // sml_d: 2-byte op (L = opc>>6, M = ((opc>>3)&7)+3, D = ((opc&7)<<8) | src[p+1])
                if p + 2 > src.len() {
                    return None;
                }
                let l = ((opc >> 6) & 3) as usize;
                let m = (((opc >> 3) & 7) + 3) as usize;
                d = (((opc & 7) as usize) << 8) | (src[p + 1] as usize);
                p += 2;
                if p + l > src.len() {
                    return None;
                }
                out.extend_from_slice(&src[p..p + l]);
                p += l;
                if d == 0 || d > out.len() {
                    return None;
                }
                for _ in 0..m {
                    let b = out[out.len() - d];
                    out.push(b);
                }
            }
        }
    }
    if expected > 0 && out.len() < start + expected {
        return None;
    }
    Some(())
}

/// Decompress a complete Apple LZFSE stream (`bvx2` / `bvx1` / `bvxn` / `bvx-` blocks terminated by `bvx$`).
pub fn decompress(src: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let mut p = 0usize;
    while p + 4 <= src.len() {
        let magic = rd_u32(src, p)?;
        match magic {
            MAGIC_EOS => {
                return Some(out);
            }
            MAGIC_RAW => {
                let n = rd_u32(src, p + 4)? as usize;
                p += 8;
                if p + n > src.len() {
                    return None;
                }
                out.extend_from_slice(&src[p..p + n]);
                p += n;
            }
            MAGIC_LZVN => {
                let n_raw = rd_u32(src, p + 4)? as usize;
                let n_pay = rd_u32(src, p + 8)? as usize;
                p += 12;
                if p + n_pay > src.len() {
                    return None;
                }
                decode_lzvn(&src[p..p + n_pay], n_raw, &mut out)?;
                p += n_pay;
            }
            MAGIC_V1 => {
                let (h, hlen) = decode_v1_header(&src[p..])?;
                let lit_start = p + hlen;
                let lmd_start = lit_start + h.n_literal_payload_bytes;
                let end = lmd_start + h.n_lmd_payload_bytes;
                if end > src.len() {
                    return None;
                }
                decode_fse_block(&h, &src[lit_start..lmd_start], &src[lmd_start..end], &mut out)?;
                p = end;
            }
            MAGIC_V2 => {
                let (h, hlen) = decode_v2_header(&src[p..])?;
                let lit_start = p + hlen;
                let lmd_start = lit_start + h.n_literal_payload_bytes;
                let end = lmd_start + h.n_lmd_payload_bytes;
                if end > src.len() {
                    return None;
                }
                decode_fse_block(&h, &src[lit_start..lmd_start], &src[lmd_start..end], &mut out)?;
                p = end;
            }
            _ => return None,
        }
    }
    if out.is_empty() { None } else { Some(out) }
}
