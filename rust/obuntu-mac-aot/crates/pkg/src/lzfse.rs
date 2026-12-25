//! Apple LZFSE streams (`bvx-`, `bvx1`, `bvx2`, `bvxn` blocks ending in `bvx$`) and the LZVN
//! payload inside them. Used by disk images and compiled asset catalogs.
//!
//! An FSE block holds literals coded with four interleaved states, then (literal count,
//! match length, match distance) triples coded with three more. Both bit streams are read
//! backwards from the end of their payload. Damaged input gives `None`, never a panic.

const END_OF_STREAM: &[u8; 4] = b"bvx$";

const L_STATES: usize = 64;
const M_STATES: usize = 64;
const D_STATES: usize = 256;
const LITERAL_STATES: usize = 1024;

const L_SYMBOLS: usize = 20;
const M_SYMBOLS: usize = 20;
const D_SYMBOLS: usize = 64;
const LITERAL_SYMBOLS: usize = 256;
const SYMBOLS: usize = L_SYMBOLS + M_SYMBOLS + D_SYMBOLS + LITERAL_SYMBOLS;

/// The most an encoder puts in one block.
const MAX_MATCHES: usize = 10_000;
const MAX_LITERALS: usize = 4 * MAX_MATCHES;

/// A version 1 header: ten words and three states, then every frequency as 16 bits, padded
/// to a multiple of four.
const V1_HEADER: usize = 772;
const V2_FIXED_HEADER: usize = 32;

const L_EXTRA_BITS: [u8; L_SYMBOLS] = [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 2, 3, 5, 8];
const L_BASE: [u32; L_SYMBOLS] = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 20, 28, 60];
const M_EXTRA_BITS: [u8; M_SYMBOLS] = [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 3, 5, 8, 11];
const M_BASE: [u32; M_SYMBOLS] = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 24, 56, 312];
const D_EXTRA_BITS: [u8; D_SYMBOLS] = [
    0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 6, 6, 6, 6, 7, 7, 7, 7, //
    8, 8, 8, 8, 9, 9, 9, 9, 10, 10, 10, 10, 11, 11, 11, 11, 12, 12, 12, 12, 13, 13, 13, 13, 14, 14, 14, 14, 15, 15, 15, 15,
];
#[rustfmt::skip]
const D_BASE: [u32; D_SYMBOLS] = [
    0, 1, 2, 3, 4, 6, 8, 10, 12, 16, 20, 24, 28, 36, 44, 52,
    60, 76, 92, 108, 124, 156, 188, 220, 252, 316, 380, 444, 508, 636, 764, 892,
    1020, 1276, 1532, 1788, 2044, 2556, 3068, 3580, 4092, 5116, 6140, 7164, 8188, 10236, 12284, 14332,
    16380, 20476, 24572, 28668, 32764, 40956, 49148, 57340, 65532, 81916, 98300, 114684, 131068, 163836, 196604, 229372,
];

/// Decompresses a whole stream.
pub fn decompress(src: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    decompress_into(src, &mut out)?;
    Some(out)
}

/// Appends a whole stream to `out`. Matches never reach before what this stream produced.
/// Bytes after the end-of-stream block are ignored.
pub fn decompress_into(src: &[u8], out: &mut Vec<u8>) -> Option<()> {
    let start = out.len();
    let mut at = 0;
    loop {
        let block = src.get(at..)?;
        let magic = block.get(..4)?;
        if magic == END_OF_STREAM {
            return Some(());
        }
        let raw = word(block, 4)? as usize;
        at += match magic {
            b"bvx-" => {
                out.extend_from_slice(block.get(8..8usize.checked_add(raw)?)?);
                8 + raw
            }
            b"bvxn" => {
                let payload = word(block, 8)? as usize;
                lzvn(block.get(12..12usize.checked_add(payload)?)?, raw, start, out)?;
                12 + payload
            }
            b"bvx1" => fse_block(block, &v1_header(block)?, start, out)?,
            b"bvx2" => fse_block(block, &v2_header(block)?, start, out)?,
            _ => return None,
        };
    }
}

/// Decompresses an LZVN payload that has no block header, to exactly `expected` bytes.
pub fn decompress_lzvn(src: &[u8], expected: usize) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    lzvn(src, expected, 0, &mut out)?;
    Some(out)
}

fn word(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

fn half(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(b.get(at..at + 2)?.try_into().ok()?))
}

/// Appends `length` bytes starting `distance` back; the two ranges may overlap.
fn copy_match(out: &mut Vec<u8>, start: usize, distance: usize, length: usize) -> Option<()> {
    if distance == 0 || distance > out.len() - start {
        return None;
    }
    let from = out.len() - distance;
    if distance >= length {
        out.extend_from_within(from..from + length);
    } else {
        for i in from..from + length {
            out.push(out[i]);
        }
    }
    Some(())
}

/// One LZVN payload, appending exactly `expected` bytes and ending at its end marker.
fn lzvn(src: &[u8], expected: usize, start: usize, out: &mut Vec<u8>) -> Option<()> {
    let first = out.len();
    // Two input bytes give at most 271 output bytes, which bounds a damaged size.
    out.reserve(expected.min(src.len().saturating_mul(136)));
    let (mut at, mut distance) = (0, 0);
    loop {
        if out.len() - first > expected {
            return None;
        }
        let op = *src.get(at)?;
        let next = |i: usize| src.get(at + i).map(|&b| b as usize);
        // (opcode bytes, literal count, match length)
        let (size, literals, length) = match op {
            // End of payload: the marker is eight bytes and nothing follows it.
            0x06 => return (at + 8 == src.len() && out.len() - first == expected).then_some(()),
            0x0e | 0x16 => (1, 0, 0),
            0x1e | 0x26 | 0x2e | 0x36 | 0x3e | 0x70..=0x7f | 0xd0..=0xdf => return None,
            0xe0 => (2, next(1)? + 16, 0),
            0xe1..=0xef => (1, (op & 0x0f) as usize, 0),
            0xf0 => (2, 0, next(1)? + 16),
            0xf1..=0xff => (1, 0, (op & 0x0f) as usize),
            // Medium distance: 101LLMMM DDDDDDMM DDDDDDDD.
            0xa0..=0xbf => {
                let (low, high) = (next(1)?, next(2)?);
                distance = (high << 6) | (low >> 2);
                (3, ((op >> 3) & 3) as usize, ((((op & 7) as usize) << 2) | (low & 3)) + 3)
            }
            // LLMMMDDD: previous distance, two distance bytes, or one.
            _ => {
                let literals = (op >> 6) as usize;
                let length = ((op >> 3) & 7) as usize + 3;
                let size = match op & 7 {
                    6 => 1,
                    7 => {
                        distance = next(1)? | (next(2)? << 8);
                        3
                    }
                    high => {
                        distance = ((high as usize) << 8) | next(1)?;
                        2
                    }
                };
                (size, literals, length)
            }
        };
        at += size;
        out.extend_from_slice(src.get(at..at + literals)?);
        at += literals;
        if length > 0 {
            copy_match(out, start, distance, length)?;
        }
    }
}

struct Header {
    header: usize,
    raw: usize,
    literals: usize,
    matches: usize,
    literal_payload: usize,
    lmd_payload: usize,
    literal_bits: i32,
    literal_states: [u16; 4],
    lmd_bits: i32,
    l_state: u16,
    m_state: u16,
    d_state: u16,
    freqs: [u16; SYMBOLS],
}

fn v1_header(b: &[u8]) -> Option<Header> {
    let mut freqs = [0; SYMBOLS];
    for (i, f) in freqs.iter_mut().enumerate() {
        *f = half(b, 50 + i * 2)?;
    }
    Some(Header {
        header: V1_HEADER,
        raw: word(b, 4)? as usize,
        literals: word(b, 12)? as usize,
        matches: word(b, 16)? as usize,
        literal_payload: word(b, 20)? as usize,
        lmd_payload: word(b, 24)? as usize,
        literal_bits: word(b, 28)? as i32,
        literal_states: [half(b, 32)?, half(b, 34)?, half(b, 36)?, half(b, 38)?],
        lmd_bits: word(b, 40)? as i32,
        l_state: half(b, 44)?,
        m_state: half(b, 46)?,
        d_state: half(b, 48)?,
        freqs,
    })
}

/// Version 2 packs the fields into three 64-bit words and codes the frequencies.
fn v2_header(b: &[u8]) -> Option<Header> {
    let packed = |at: usize| Some(u64::from_le_bytes(b.get(at..at + 8)?.try_into().ok()?));
    let (a, c, e) = (packed(8)?, packed(16)?, packed(24)?);
    let field = |v: u64, at: u32, width: u32| (v >> at) & ((1u64 << width) - 1);
    let header = field(e, 0, 32) as usize;
    let freqs = frequencies(b.get(V2_FIXED_HEADER..header)?)?;
    Some(Header {
        header,
        raw: word(b, 4)? as usize,
        literals: field(a, 0, 20) as usize,
        matches: field(a, 40, 20) as usize,
        literal_payload: field(a, 20, 20) as usize,
        lmd_payload: field(c, 40, 20) as usize,
        literal_bits: field(a, 60, 3) as i32 - 7,
        literal_states: std::array::from_fn(|i| field(c, i as u32 * 10, 10) as u16),
        lmd_bits: field(c, 60, 3) as i32 - 7,
        l_state: field(e, 32, 10) as u16,
        m_state: field(e, 42, 10) as u16,
        d_state: field(e, 52, 10) as u16,
        freqs,
    })
}

/// The variable-length codes of the version 2 frequency table: the low five bits give the
/// length (and the value of the short codes). No table at all means all zero.
fn frequencies(src: &[u8]) -> Option<[u16; SYMBOLS]> {
    #[rustfmt::skip]
    const LENGTH: [u8; 32] = [
        2, 3, 2, 5, 2, 3, 2, 8, 2, 3, 2, 5, 2, 3, 2, 14,
        2, 3, 2, 5, 2, 3, 2, 8, 2, 3, 2, 5, 2, 3, 2, 14,
    ];
    #[rustfmt::skip]
    const SHORT: [u8; 32] = [
        0, 2, 1, 4, 0, 3, 1, 0, 0, 2, 1, 5, 0, 3, 1, 0,
        0, 2, 1, 6, 0, 3, 1, 0, 0, 2, 1, 7, 0, 3, 1, 0,
    ];
    let mut freqs = [0; SYMBOLS];
    if src.is_empty() {
        return Some(freqs);
    }
    let (mut accum, mut count, mut at) = (0u32, 0u32, 0usize);
    for f in freqs.iter_mut() {
        while count <= 24 && at < src.len() {
            accum |= (src[at] as u32) << count;
            count += 8;
            at += 1;
        }
        let code = (accum & 31) as usize;
        let length = LENGTH[code] as u32;
        if length > count {
            return None;
        }
        *f = match length {
            8 => 8 + ((accum >> 4) & 0xf) as u16,
            14 => 24 + ((accum >> 4) & 0x3ff) as u16,
            _ => SHORT[code] as u16,
        };
        accum >>= length;
        count -= length;
    }
    Some(freqs)
}

/// A bit stream read from its end towards its start.
struct Bits<'a> {
    data: &'a [u8],
    at: usize,
    accum: u64,
    count: u32,
}

impl<'a> Bits<'a> {
    /// `data` ends where the stream's payload ends and may begin before the payload: the
    /// first read takes eight bytes even when the payload is shorter. `spare` (-7 to 0) is
    /// the unused top bits of the last byte, negated.
    fn new(data: &'a [u8], spare: i32) -> Option<Bits<'a>> {
        if !(-7..=0).contains(&spare) {
            return None;
        }
        let bytes = if spare == 0 { 7 } else { 8 };
        let at = data.len().checked_sub(bytes)?;
        let mut first = [0; 8];
        first[..bytes].copy_from_slice(&data[at..]);
        let bits = Bits { data, at, accum: u64::from_le_bytes(first), count: (bytes as i32 * 8 + spare) as u32 };
        (bits.count >= 56 && bits.accum >> bits.count == 0).then_some(bits)
    }

    /// Tops the reserve up to at least 56 bits, while there is input.
    fn refill(&mut self) {
        let take = (((63 - self.count) >> 3) as usize).min(self.at);
        if take == 0 {
            return;
        }
        self.at -= take;
        let mut bytes = [0; 8];
        bytes[..take].copy_from_slice(&self.data[self.at..self.at + take]);
        self.accum = (self.accum << (take * 8)) | u64::from_le_bytes(bytes);
        self.count += take as u32 * 8;
    }

    fn pull(&mut self, bits: u32) -> Option<u64> {
        self.count = self.count.checked_sub(bits)?;
        let value = self.accum >> self.count;
        self.accum &= (1u64 << self.count) - 1;
        Some(value)
    }
}

#[derive(Clone, Copy, Default)]
struct Entry {
    /// Bits read to reach the next state, plus the value's own bits.
    bits: u8,
    value_bits: u8,
    delta: i16,
    base: u32,
}

/// The decoding table of one alphabet. `extra` and `base` are empty for literals, whose
/// value is the symbol itself.
fn table(states: usize, freqs: &[u16], extra: &[u8], base: &[u32]) -> Option<Vec<Entry>> {
    let mut table = Vec::with_capacity(states);
    for (symbol, &f) in freqs.iter().enumerate() {
        let f = f as usize;
        if f == 0 {
            continue;
        }
        if f > states - table.len() {
            return None;
        }
        let k = f.leading_zeros() - states.leading_zeros();
        let long = ((2 * states) >> k) - f;
        let value_bits = extra.get(symbol).copied().unwrap_or(0);
        let base = base.get(symbol).copied().unwrap_or(symbol as u32);
        for j in 0..f {
            let (read, delta) = if j < long {
                (k, ((f + j) << k) as i32 - states as i32)
            } else {
                (k - 1, ((j - long) << (k - 1)) as i32)
            };
            table.push(Entry { bits: read as u8 + value_bits, value_bits, delta: delta as i16, base });
        }
    }
    table.resize(states, Entry::default());
    Some(table)
}

/// Reads one symbol's value and moves `state` on.
fn step(table: &[Entry], state: &mut usize, bits: &mut Bits<'_>) -> Option<usize> {
    let e = *table.get(*state)?;
    let v = bits.pull(e.bits as u32)?;
    *state = usize::try_from(e.delta as i64 + (v >> e.value_bits) as i64).ok()?;
    Some(e.base as usize + (v & ((1u64 << e.value_bits) - 1)) as usize)
}

/// Decodes one FSE block and returns the bytes it occupies.
fn fse_block(block: &[u8], h: &Header, start: usize, out: &mut Vec<u8>) -> Option<usize> {
    if h.literals > MAX_LITERALS || !h.literals.is_multiple_of(4) || h.matches > MAX_MATCHES {
        return None;
    }
    let literal_end = h.header.checked_add(h.literal_payload)?;
    let end = literal_end.checked_add(h.lmd_payload)?;
    let block = block.get(..end)?;

    let (l, rest) = h.freqs.split_at(L_SYMBOLS);
    let (m, rest) = rest.split_at(M_SYMBOLS);
    let (d, literal) = rest.split_at(D_SYMBOLS);
    let l = table(L_STATES, l, &L_EXTRA_BITS, &L_BASE)?;
    let m = table(M_STATES, m, &M_EXTRA_BITS, &M_BASE)?;
    let d = table(D_STATES, d, &D_EXTRA_BITS, &D_BASE)?;
    let literal = table(LITERAL_STATES, literal, &[], &[])?;

    let mut literals = vec![0u8; h.literals];
    if !literals.is_empty() {
        let mut bits = Bits::new(&block[..literal_end], h.literal_bits)?;
        let mut states = h.literal_states.map(usize::from);
        for four in literals.chunks_exact_mut(4) {
            bits.refill();
            for (slot, state) in four.iter_mut().zip(states.iter_mut()) {
                *slot = step(&literal, state, &mut bits)? as u8;
            }
        }
    }

    let first = out.len();
    if h.matches == 0 {
        return (h.raw == 0).then_some(end);
    }
    let mut bits = Bits::new(block, h.lmd_bits)?;
    let (mut ls, mut ms, mut ds) = (h.l_state as usize, h.m_state as usize, h.d_state as usize);
    let (mut distance, mut used) = (0, 0);
    for _ in 0..h.matches {
        bits.refill();
        let count = step(&l, &mut ls, &mut bits)?;
        let length = step(&m, &mut ms, &mut bits)?;
        // A distance of zero repeats the previous one.
        match step(&d, &mut ds, &mut bits)? {
            0 => {}
            new => distance = new,
        }
        out.extend_from_slice(literals.get(used..used + count)?);
        used += count;
        if length > 0 {
            copy_match(out, start, distance, length)?;
        }
        if out.len() - first > h.raw {
            return None;
        }
    }
    (out.len() - first == h.raw).then_some(end)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The words the test streams hold, drawn by a small generator.
    fn text(n: usize) -> Vec<u8> {
        let words = ["alpha ", "bravo ", "charlie ", "delta ", "echo ", "foxtrot "];
        let (mut out, mut x) = (Vec::new(), 1u32);
        while out.len() < n {
            x = x.wrapping_mul(48271) % 0x7fff_ffff;
            out.extend_from_slice(words[(x % 6) as usize].as_bytes());
        }
        out.truncate(n);
        out
    }

    fn bytes(parts: &[&str]) -> Vec<u8> {
        let hex: String = parts.concat();
        (0..hex.len()).step_by(2).map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap()).collect()
    }

    /// `text(6000)` as one version 2 block.
    fn v2() -> Vec<u8> {
        bytes(&[
            "627678327017000024001001003d0270cb345d0bf8290330a70000003e50a0003f82a000080820c03af306c7ec050702c23adbe3f0e4eaea",
            "faf2e8eaf0ecf0e201b83bc80800000000000000000000000000000000007c0800000000000000000000000000000000afc713f0213c01df",
            "c387c0f7f004c0f700afc513c0f7c0f7c013c013000000000000000000000000000000000000000000000000000000000000000000000000",
            "007a8d83c6589e563fc3404c02534b0200000000000000000000800230cd8a93d606d9c912b20704df4cbad2b3ef99b2d95e62cc64437102",
            "9f9b3b56b00096278b9e0115ba5cb57e45e1a01c6d14b3c79243154f4d0644a5671b2a3537ccfb907ce02b67991a614287941112da10c23e",
            "3369d5cc165c61d6b24515218a69698503e030274dbc5c40d6bc8bb83d079cda5660a8404f92290b2218a9491d03fc01051121f918cc7027",
            "7dd46acf2753c9fb8c3a50cc5755c29ae55e2a726a58a056f0dfdf6a02d50f72596589da21bb96df93f5db0a4d0565d44001a0d61f4c7030",
            "300129812fab439120ef9a4d96f75224910c44ec870497cbdd3807b3b9811dd0c3c4c188001151d214a8e592d41fd7c3811ccefae290c04f",
            "74170b182bb9a061230b8fa6f813cd71d7a553a85d0c44d9100f301d3958c58469df129f21ce4edb18acd69a6928bdb2cb2d3607fc38b24e",
            "548fd18fc6b0dde96278954d4648d1ce082533152acf591b2137183b27f751206f2f91ba13f0e668160747a309512c2dd834872a5170c051",
            "400bbd1960eaa67037156893093420429a3147537069eea49042d23efe4f9cb47752ba73d715f7915190ebc84373dc2c4c654ec768f47668",
            "52dc3e61e95828ec9239271d663a755276f0e1eb64743b3161a90a3ab5321b50a07bdec5a75fbce515a651ef0aae8f289fc578f2c2fb1af5",
            "86a2640430bd09b6e966c4299956ab68736293b5025e773541e4ed049562d5ff5d56be6860c961de9516c4687422a30a83f21f40db0ee360",
            "90b1c847e39bcde36b3fafef3ea8a1f2036974600d23aa78824c6d147668b4e6e7e03e2dda44eb2f5115f4c2b33427bb7764c19383f729e1",
            "6502479b1bbc9bd83ba3db698cbb28bb4576b37962fb227eb6482af93094d289b6cabee68c7e8d3ccf4d28493729d3072baec544db62eea5",
            "abefc515029cb1cdd778f436e6524f454cdde781655b3f4cc15e8a5db976f56e6c98243f61f6766493a3427b738f2224e205b212b2731977",
            "038815cc900185f830508adf351991839a9a70c4f4c9a93d2601a82f5d65f3af9093df6549ba517f25de04eb2370b6694335625b46edea37",
            "95d31e5f9d328a586e2e45dc48a50f09691f81fb2cc9a3522ac0c58c38769a743f414ec3ebe9f76d0f62767824",
        ])
    }

    /// `text(300)` as one LZVN block.
    fn small() -> Vec<u8> {
        bytes(&[
            "6276786e2c01000070000000eb627261766f20616c7068612006e564656c74613812f3ef636861726c696520666f7874726f742022e46563",
            "686f1805281828281820281618443824fc280e2808188e280e383af4386bf3387d3817f3185638d4f2281a18141820181a380cf83846f438",
            "06f21865060000000000000062767824",
        ])
    }

    /// The same block with the header rewritten as version 1.
    fn as_v1(s: &[u8]) -> Vec<u8> {
        let h = v2_header(s).unwrap();
        let mut out = b"bvx1".to_vec();
        let words = [h.raw, h.literal_payload + h.lmd_payload, h.literals, h.matches, h.literal_payload, h.lmd_payload];
        out.extend(words.iter().flat_map(|&w| (w as u32).to_le_bytes()));
        out.extend(h.literal_bits.to_le_bytes());
        out.extend(h.literal_states.iter().flat_map(|v| v.to_le_bytes()));
        out.extend(h.lmd_bits.to_le_bytes());
        out.extend([h.l_state, h.m_state, h.d_state].iter().chain(&h.freqs).flat_map(|v| v.to_le_bytes()));
        out.resize(V1_HEADER, 0);
        out.extend_from_slice(&s[h.header..]);
        out
    }

    #[test]
    fn decodes_every_block_type() {
        assert_eq!(decompress(&v2()).unwrap(), text(6000));
        assert_eq!(decompress(&as_v1(&v2())).unwrap(), text(6000));
        assert_eq!(decompress(&small()).unwrap(), text(300));
        assert_eq!(decompress(&bytes(&["6276782d0300000061626362767824"])).unwrap(), b"abc");
        let small = small();
        assert_eq!(decompress_lzvn(&small[12..small.len() - 4], 300).unwrap(), text(300));
    }

    #[test]
    fn appends_several_blocks_after_existing_bytes() {
        // Two streams' blocks joined under one end marker.
        let (a, b) = (v2(), small());
        let joined = [&a[..a.len() - 4], &b[..]].concat();
        let mut out = b"kept".to_vec();
        decompress_into(&joined, &mut out).unwrap();
        assert_eq!(out, [&b"kept"[..], &text(6000), &text(300)].concat());
        // Bytes that were there before the stream are not part of its window.
        let mut out = b"abcdefgh".to_vec();
        assert!(copy_match(&mut out, 8, 1, 3).is_none());
        copy_match(&mut out, 6, 2, 5).unwrap();
        assert_eq!(out, b"abcdefghghghg");
    }

    #[test]
    fn lzvn_opcodes() {
        // Literal "ab", match 4 at distance 2, literal "c" with 3 at the previous distance,
        // then a match of 2 more and the end marker.
        let stream = [0xe2, b'a', b'b', 0x08, 0x02, 0x46, b'c', 0xf2, 0x06, 0, 0, 0, 0, 0, 0, 0];
        assert_eq!(decompress_lzvn(&stream, 12).unwrap(), b"abababcbcbcb");
        assert!(decompress_lzvn(&stream, 11).is_none(), "longer than stated");
        assert!(decompress_lzvn(&stream, 13).is_none(), "shorter than stated");
        for undefined in [0x1e, 0x26, 0x3e, 0x70, 0x77, 0x7f, 0xd0, 0xd7, 0xdf] {
            let stream = [0xe2, b'a', b'b', 0x08, 0x02, undefined, 2, 0, 0x06, 0, 0, 0, 0, 0, 0, 0];
            assert!(decompress_lzvn(&stream, 6).is_none(), "{undefined:#x}");
        }
    }

    #[test]
    fn damaged_streams_fail_without_panicking() {
        for stream in [v2(), as_v1(&v2()), small()] {
            for end in 0..stream.len() {
                assert!(decompress(&stream[..end]).is_none(), "cut at {end}");
            }
            for at in 0..stream.len() {
                for flip in [0x01, 0x80, 0xff] {
                    let mut bad = stream.clone();
                    bad[at] ^= flip;
                    let _ = decompress(&bad);
                }
            }
        }
    }
}
