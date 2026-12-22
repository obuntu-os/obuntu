//! DEFLATE (RFC 1951) decoder plus zlib (RFC 1950) and gzip (RFC 1952) wrappers.

pub struct Bits<'a> {
    d: &'a [u8],
    pos: usize,
    bit: u64,
    n: u32,
}

impl<'a> Bits<'a> {
    pub fn new(d: &'a [u8]) -> Self {
        Bits { d, pos: 0, bit: 0, n: 0 }
    }
    #[inline]
    fn need(&mut self, k: u32) -> Result<(), String> {
        while self.n < k {
            let b = *self.d.get(self.pos).ok_or("deflate: unexpected end")? as u64;
            self.pos += 1;
            self.bit |= b << self.n;
            self.n += 8;
        }
        Ok(())
    }
    #[inline]
    fn get(&mut self, k: u32) -> Result<u32, String> {
        if k == 0 {
            return Ok(0);
        }
        self.need(k)?;
        let v = (self.bit & ((1u64 << k) - 1)) as u32;
        self.bit >>= k;
        self.n -= k;
        Ok(v)
    }
    fn align(&mut self) {
        let r = self.n % 8;
        self.bit >>= r;
        self.n -= r;
    }
    /// Bytes consumed so far (rounded to whole bytes).
    pub fn consumed(&self) -> usize {
        self.pos - (self.n / 8) as usize
    }
}

/// Canonical Huffman decoder (code lengths -> symbols), LSB-first bit order.
struct Huff {
    count: [u16; 16],
    sym: Vec<u16>,
}

impl Huff {
    fn new(lens: &[u8]) -> Huff {
        let mut count = [0u16; 16];
        for &l in lens {
            count[l as usize] += 1;
        }
        count[0] = 0;
        let mut offs = [0u16; 16];
        for i in 1..16 {
            offs[i] = offs[i - 1] + count[i - 1];
        }
        let mut sym = vec![0u16; lens.len()];
        for (s, &l) in lens.iter().enumerate() {
            if l != 0 {
                sym[offs[l as usize] as usize] = s as u16;
                offs[l as usize] += 1;
            }
        }
        Huff { count, sym }
    }
    fn decode(&self, b: &mut Bits) -> Result<u16, String> {
        let (mut code, mut first, mut index) = (0i32, 0i32, 0i32);
        for len in 1..16 {
            code |= b.get(1)? as i32;
            let c = self.count[len] as i32;
            if code - c < first {
                return Ok(self.sym[(index + (code - first)) as usize]);
            }
            index += c;
            first += c;
            first <<= 1;
            code <<= 1;
        }
        Err("deflate: bad huffman code".into())
    }
}

const LBASE: [u16; 29] = [3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115, 131, 163, 195, 227, 258];
const LEXT: [u8; 29] = [0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0];
const DBASE: [u16; 30] = [1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537, 2049, 3073, 4097, 6145, 8193, 12289, 16385, 24577];
const DEXT: [u8; 30] = [0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12, 13, 13];

/// Decode one raw DEFLATE stream; returns (output, bytes consumed).
pub fn inflate_raw(d: &[u8]) -> Result<(Vec<u8>, usize), String> {
    let mut b = Bits::new(d);
    let mut out: Vec<u8> = Vec::with_capacity(d.len() * 3);
    loop {
        let last = b.get(1)?;
        match b.get(2)? {
            0 => {
                b.align();
                let len = b.get(16)? as usize;
                let _nlen = b.get(16)?;
                for _ in 0..len {
                    out.push(b.get(8)? as u8);
                }
            }
            1 => {
                let mut l = [0u8; 288];
                l[..144].fill(8);
                l[144..256].fill(9);
                l[256..280].fill(7);
                l[280..].fill(8);
                let lit = Huff::new(&l);
                let dist = Huff::new(&[5u8; 30]);
                codes(&mut b, &mut out, &lit, &dist)?;
            }
            2 => {
                let hlit = b.get(5)? as usize + 257;
                let hdist = b.get(5)? as usize + 1;
                let hclen = b.get(4)? as usize + 4;
                const ORD: [usize; 19] = [16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15];
                let mut cl = [0u8; 19];
                for &o in ORD.iter().take(hclen) {
                    cl[o] = b.get(3)? as u8;
                }
                let clh = Huff::new(&cl);
                let mut lens = vec![0u8; hlit + hdist];
                let mut i = 0;
                while i < hlit + hdist {
                    let s = clh.decode(&mut b)?;
                    match s {
                        0..=15 => {
                            lens[i] = s as u8;
                            i += 1;
                        }
                        16 => {
                            let prev = *lens.get(i.wrapping_sub(1)).ok_or("deflate: repeat at start")?;
                            for _ in 0..3 + b.get(2)? {
                                *lens.get_mut(i).ok_or("deflate: too many lengths")? = prev;
                                i += 1;
                            }
                        }
                        17 => i += 3 + b.get(3)? as usize,
                        _ => i += 11 + b.get(7)? as usize,
                    }
                }
                if i > hlit + hdist {
                    return Err("deflate: lengths overflow".into());
                }
                let lit = Huff::new(&lens[..hlit]);
                let dist = Huff::new(&lens[hlit..]);
                codes(&mut b, &mut out, &lit, &dist)?;
            }
            _ => return Err("deflate: bad block type".into()),
        }
        if last == 1 {
            break;
        }
    }
    Ok((out, b.consumed()))
}

fn codes(b: &mut Bits, out: &mut Vec<u8>, lit: &Huff, dist: &Huff) -> Result<(), String> {
    loop {
        let s = lit.decode(b)? as usize;
        if s < 256 {
            out.push(s as u8);
        } else if s == 256 {
            return Ok(());
        } else {
            let s = s - 257;
            if s >= 29 {
                return Err("deflate: bad length symbol".into());
            }
            let len = LBASE[s] as usize + b.get(LEXT[s] as u32)? as usize;
            let ds = dist.decode(b)? as usize;
            if ds >= 30 {
                return Err("deflate: bad distance symbol".into());
            }
            let d = DBASE[ds] as usize + b.get(DEXT[ds] as u32)? as usize;
            if d > out.len() {
                return Err("deflate: distance too far".into());
            }
            let start = out.len() - d;
            for k in 0..len {
                let c = out[start + k];
                out.push(c);
            }
        }
    }
}

pub fn zlib(d: &[u8]) -> Result<Vec<u8>, String> {
    if d.len() < 2 || d[0] & 0x0f != 8 {
        return Err("zlib: bad header".into());
    }
    Ok(inflate_raw(&d[2..])?.0)
}

pub fn gzip(d: &[u8]) -> Result<Vec<u8>, String> {
    if d.len() < 18 || d[0] != 0x1f || d[1] != 0x8b {
        return Err("gzip: bad header".into());
    }
    let flg = d[3];
    let mut p = 10;
    if flg & 4 != 0 {
        p += 2 + u16::from_le_bytes([d[p], d[p + 1]]) as usize;
    }
    for bit in [8u8, 16] {
        if flg & bit != 0 {
            while d[p] != 0 {
                p += 1;
            }
            p += 1;
        }
    }
    if flg & 2 != 0 {
        p += 2;
    }
    Ok(inflate_raw(&d[p..])?.0)
}
