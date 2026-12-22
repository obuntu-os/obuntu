//! bzip2 decoder (used by .dmg chunks).

struct BitsBe<'a> {
    d: &'a [u8],
    pos: usize,
    bit: u64,
    n: u32,
}

impl<'a> BitsBe<'a> {
    #[inline]
    fn get(&mut self, k: u32) -> Result<u32, String> {
        while self.n < k {
            let b = *self.d.get(self.pos).ok_or("bzip2: unexpected end")? as u64;
            self.pos += 1;
            self.bit = (self.bit << 8) | b;
            self.n += 8;
        }
        self.n -= k;
        Ok(((self.bit >> self.n) & ((1u64 << k) - 1)) as u32)
    }
    fn eof(&self) -> bool {
        self.pos >= self.d.len() && self.n < 8
    }
}

struct Table {
    limit: [i32; 21],
    base: [i32; 21],
    perm: Vec<u16>,
    min: u32,
}

impl Table {
    fn new(lens: &[u8]) -> Table {
        let min = *lens.iter().min().unwrap() as u32;
        let max = *lens.iter().max().unwrap() as u32;
        let mut perm = Vec::new();
        for l in min..=max {
            for (s, &x) in lens.iter().enumerate() {
                if x as u32 == l {
                    perm.push(s as u16);
                }
            }
        }
        let mut limit = [-1i32; 21];
        let mut base = [0i32; 21];
        let (mut code, mut idx) = (0i32, 0i32);
        for l in min..=max {
            let c = lens.iter().filter(|&&x| x as u32 == l).count() as i32;
            base[l as usize] = idx - code;
            code += c;
            idx += c;
            limit[l as usize] = code - 1;
            code <<= 1;
        }
        Table { limit, base, perm, min }
    }
    fn decode(&self, b: &mut BitsBe) -> Result<usize, String> {
        let mut l = self.min;
        let mut v = b.get(l)? as i32;
        loop {
            if l > 20 {
                return Err("bzip2: bad code".into());
            }
            if v <= self.limit[l as usize] {
                return Ok(self.perm[(v + self.base[l as usize]) as usize] as usize);
            }
            v = (v << 1) | b.get(1)? as i32;
            l += 1;
        }
    }
}

pub fn decompress(d: &[u8]) -> Result<Vec<u8>, String> {
    let mut b = BitsBe { d, pos: 0, bit: 0, n: 0 };
    let mut out = Vec::new();
    loop {
        if b.get(8)? != b'B' as u32 || b.get(8)? != b'Z' as u32 || b.get(8)? != b'h' as u32 {
            return Err("bzip2: bad stream header".into());
        }
        let level = b.get(8)?;
        if !(b'1' as u32..=b'9' as u32).contains(&level) {
            return Err("bzip2: bad level".into());
        }
        let max = (level - b'0' as u32) as usize * 100_000;
        loop {
            let hi = b.get(24)? as u64;
            let lo = b.get(24)? as u64;
            let magic = (hi << 24) | lo;
            let _crc = b.get(32)?;
            if magic == 0x177245385090 {
                break;
            }
            if magic != 0x314159265359 {
                return Err("bzip2: bad block magic".into());
            }
            block(&mut b, &mut out, max)?;
        }
        // streams are byte-aligned; skip padding and look for another stream
        b.n -= b.n % 8;
        if b.eof() || b.d.len() - b.pos + (b.n / 8) as usize <= 4 {
            break;
        }
    }
    Ok(out)
}

fn block(b: &mut BitsBe, out: &mut Vec<u8>, max: usize) -> Result<(), String> {
    if b.get(1)? != 0 {
        return Err("bzip2: randomised blocks unsupported".into());
    }
    let orig = b.get(24)? as usize;
    let used = b.get(16)?;
    let mut seq = Vec::new();
    for i in 0..16 {
        if used & (0x8000 >> i) != 0 {
            let m = b.get(16)?;
            for j in 0..16 {
                if m & (0x8000 >> j) != 0 {
                    seq.push((i * 16 + j) as u8);
                }
            }
        }
    }
    if seq.is_empty() {
        return Err("bzip2: no symbols".into());
    }
    let alpha = seq.len() + 2;
    let ngroups = b.get(3)? as usize;
    if !(2..=6).contains(&ngroups) {
        return Err("bzip2: bad group count".into());
    }
    let nsel = b.get(15)? as usize;
    let mut mtf: Vec<u8> = (0..ngroups as u8).collect();
    let mut sel = Vec::with_capacity(nsel);
    for _ in 0..nsel {
        let mut j = 0;
        while b.get(1)? == 1 {
            j += 1;
            if j >= ngroups {
                return Err("bzip2: bad selector".into());
            }
        }
        let v = mtf.remove(j);
        mtf.insert(0, v);
        sel.push(v);
    }
    let mut tables = Vec::new();
    for _ in 0..ngroups {
        let mut lens = vec![0u8; alpha];
        let mut cur = b.get(5)? as i32;
        for l in lens.iter_mut() {
            loop {
                if !(1..=20).contains(&cur) {
                    return Err("bzip2: bad code length".into());
                }
                if b.get(1)? == 0 {
                    break;
                }
                cur += if b.get(1)? == 0 { 1 } else { -1 };
            }
            *l = cur as u8;
        }
        tables.push(Table::new(&lens));
    }
    // Huffman + MTF + RUNA/RUNB
    let mut tt: Vec<u32> = Vec::with_capacity(max);
    let mut counts = [0u32; 256];
    let mut mtf: Vec<u8> = seq.clone();
    let (mut gi, mut left) = (0usize, 0);
    let (mut run, mut runw) = (0usize, 1usize);
    loop {
        if left == 0 {
            let g = *sel.get(gi).ok_or("bzip2: out of selectors")? as usize;
            gi += 1;
            left = 50;
            let _ = g;
        }
        left -= 1;
        let t = &tables[sel[gi - 1] as usize];
        let s = t.decode(b)?;
        if s <= 1 {
            run += runw << s;
            runw <<= 1;
            continue;
        }
        if run > 0 {
            let c = mtf[0];
            if tt.len() + run > max {
                return Err("bzip2: block overflow".into());
            }
            counts[c as usize] += run as u32;
            tt.extend(std::iter::repeat(c as u32).take(run));
            run = 0;
            runw = 1;
        }
        if s == alpha - 1 {
            break;
        }
        let v = mtf.remove(s - 1);
        mtf.insert(0, v);
        counts[v as usize] += 1;
        if tt.len() >= max {
            return Err("bzip2: block overflow".into());
        }
        tt.push(v as u32);
    }
    if orig >= tt.len() {
        return Err("bzip2: bad origin pointer".into());
    }
    // inverse BWT
    let mut sum = 0u32;
    let mut start = [0u32; 256];
    for i in 0..256 {
        start[i] = sum;
        sum += counts[i];
    }
    let n = tt.len();
    for i in 0..n {
        let c = (tt[i] & 0xff) as usize;
        let p = start[c] as usize;
        tt[p] |= (i as u32) << 8;
        start[c] += 1;
    }
    // RLE1 decode
    let mut pos = tt[orig] >> 8;
    let (mut last, mut rep) = (-1i32, 0);
    let mut i = 0;
    while i < n {
        let e = tt[pos as usize];
        let c = (e & 0xff) as u8;
        pos = e >> 8;
        i += 1;
        if rep == 4 {
            for _ in 0..c {
                out.push(last as u8);
            }
            rep = 0;
            last = -1;
            continue;
        }
        if c as i32 == last {
            rep += 1;
        } else {
            rep = 1;
            last = c as i32;
        }
        out.push(c);
    }
    Ok(())
}
