//! LZMA / LZMA2 decoder and the .xz container (used by .pkg pbzx payloads).

struct Rc<'a> {
    d: &'a [u8],
    pos: usize,
    range: u32,
    code: u32,
}

impl<'a> Rc<'a> {
    fn new(d: &'a [u8]) -> Result<Self, String> {
        if d.len() < 5 {
            return Err("lzma: short range coder init".into());
        }
        let code = u32::from_be_bytes([d[1], d[2], d[3], d[4]]);
        Ok(Rc { d, pos: 5, range: 0xffff_ffff, code })
    }
    #[inline]
    fn norm(&mut self) {
        if self.range < 1 << 24 {
            self.range <<= 8;
            self.code = (self.code << 8) | *self.d.get(self.pos).unwrap_or(&0) as u32;
            self.pos += 1;
        }
    }
    #[inline]
    fn bit(&mut self, p: &mut u16) -> u32 {
        let bound = (self.range >> 11) * *p as u32;
        let r = if self.code < bound {
            self.range = bound;
            *p += (2048 - *p) >> 5;
            0
        } else {
            self.range -= bound;
            self.code -= bound;
            *p -= *p >> 5;
            1
        };
        self.norm();
        r
    }
    fn direct(&mut self, n: u32) -> u32 {
        let mut r = 0;
        for _ in 0..n {
            self.range >>= 1;
            let b = if self.code >= self.range {
                self.code -= self.range;
                1
            } else {
                0
            };
            r = (r << 1) | b;
            self.norm();
        }
        r
    }
    fn tree(&mut self, p: &mut [u16], bits: u32) -> u32 {
        let mut m = 1usize;
        for _ in 0..bits {
            m = (m << 1) | self.bit(&mut p[m]) as usize;
        }
        (m - (1 << bits)) as u32
    }
    /// Reverse bit tree. `base` is a signed offset into `p`: the first prob is
    /// at `base + 1`, which is 0 for the shortest pos-slot (slot 4).
    fn rtree(&mut self, p: &mut [u16], base: isize, bits: u32) -> Result<u32, String> {
        let (mut m, mut s) = (1isize, 0u32);
        for i in 0..bits {
            let idx = base + m;
            if idx < 0 || idx as usize >= p.len() {
                return Err("lzma: pos-slot distance underflow".into());
            }
            let b = self.bit(&mut p[idx as usize]);
            m = (m << 1) | b as isize;
            s |= b << i;
        }
        Ok(s)
    }
}

#[derive(Clone)]
struct LenDec {
    choice: u16,
    choice2: u16,
    low: [[u16; 8]; 16],
    mid: [[u16; 8]; 16],
    high: [u16; 256],
}

impl LenDec {
    fn new() -> Self {
        LenDec { choice: 1024, choice2: 1024, low: [[1024; 8]; 16], mid: [[1024; 8]; 16], high: [1024; 256] }
    }
    fn decode(&mut self, rc: &mut Rc, ps: usize) -> u32 {
        if rc.bit(&mut self.choice) == 0 {
            rc.tree(&mut self.low[ps], 3)
        } else if rc.bit(&mut self.choice2) == 0 {
            8 + rc.tree(&mut self.mid[ps], 3)
        } else {
            16 + rc.tree(&mut self.high, 8)
        }
    }
}

pub struct Lzma {
    lc: u32,
    lp: u32,
    pb: u32,
    lit: Vec<u16>,
    is_match: [u16; 192],
    is_rep: [u16; 12],
    g0: [u16; 12],
    g1: [u16; 12],
    g2: [u16; 12],
    rep0_long: [u16; 192],
    slot: [[u16; 64]; 4],
    spec: [u16; 114],
    align: [u16; 16],
    len: LenDec,
    rep_len: LenDec,
    state: usize,
    reps: [u32; 4],
}

impl Lzma {
    pub fn new(props: u8) -> Result<Self, String> {
        let mut l = Lzma {
            lc: 0, lp: 0, pb: 0, lit: Vec::new(), is_match: [1024; 192], is_rep: [1024; 12], g0: [1024; 12],
            g1: [1024; 12], g2: [1024; 12], rep0_long: [1024; 192], slot: [[1024; 64]; 4], spec: [1024; 114],
            align: [1024; 16], len: LenDec::new(), rep_len: LenDec::new(), state: 0, reps: [0; 4],
        };
        l.set_props(props)?;
        Ok(l)
    }
    fn set_props(&mut self, p: u8) -> Result<(), String> {
        if p >= 225 {
            return Err("lzma: bad properties".into());
        }
        self.lc = (p % 9) as u32;
        self.lp = ((p / 9) % 5) as u32;
        self.pb = (p / 45) as u32;
        self.reset();
        Ok(())
    }
    fn reset(&mut self) {
        let n = 0x300usize << (self.lc + self.lp);
        self.lit = vec![1024; n];
        self.is_match = [1024; 192];
        self.is_rep = [1024; 12];
        self.g0 = [1024; 12];
        self.g1 = [1024; 12];
        self.g2 = [1024; 12];
        self.rep0_long = [1024; 192];
        self.slot = [[1024; 64]; 4];
        self.spec = [1024; 114];
        self.align = [1024; 16];
        self.len = LenDec::new();
        self.rep_len = LenDec::new();
        self.state = 0;
        self.reps = [0; 4];
    }

    /// Decode until `out` grows by `want` bytes (or an end marker when want is None).
    /// `dict_start` bounds how far back matches may reach.
    fn run(&mut self, rc: &mut Rc, out: &mut Vec<u8>, want: Option<usize>, dict_start: usize) -> Result<(), String> {
        let target = want.map(|w| out.len() + w);
        let pbm = (1usize << self.pb) - 1;
        let lpm = (1usize << self.lp) - 1;
        loop {
            if let Some(t) = target {
                if out.len() >= t {
                    return Ok(());
                }
            }
            if rc.pos > rc.d.len() + 4 {
                return Err("lzma: input overrun".into());
            }
            let pos = out.len();
            let ps = pos & pbm;
            let st = self.state;
            if rc.bit(&mut self.is_match[(st << 4) | ps]) == 0 {
                let prev = if pos > dict_start { out[pos - 1] as usize } else { 0 };
                let base = 0x300 * (((pos & lpm) << self.lc) + (prev >> (8 - self.lc)));
                let p = &mut self.lit[base..base + 0x300];
                let mut sym = 1usize;
                if st >= 7 {
                    let back = self.reps[0] as usize + 1;
                    let mut mb = if pos - dict_start >= back { out[pos - back] as usize } else { 0 };
                    while sym < 0x100 {
                        let mbit = (mb >> 7) & 1;
                        mb <<= 1;
                        let b = rc.bit(&mut p[((1 + mbit) << 8) + sym]) as usize;
                        sym = (sym << 1) | b;
                        if mbit != b {
                            break;
                        }
                    }
                }
                while sym < 0x100 {
                    sym = (sym << 1) | rc.bit(&mut p[sym]) as usize;
                }
                out.push(sym as u8);
                self.state = if st < 4 { 0 } else if st < 10 { st - 3 } else { st - 6 };
                continue;
            }
            let len;
            if rc.bit(&mut self.is_rep[st]) == 0 {
                self.reps = [0, self.reps[0], self.reps[1], self.reps[2]];
                len = self.len.decode(rc, ps);
                self.state = if st < 7 { 7 } else { 10 };
                let ls = len.min(3) as usize;
                let slot = rc.tree(&mut self.slot[ls], 6);
                let dist = if slot < 4 {
                    slot
                } else {
                    let nd = (slot >> 1) - 1;
                    let mut d = (2 | (slot & 1)) << nd;
                    if slot < 14 {
                        // Index is `dist - slot - 1`. Slot 4 yields -1; the tree
                        // then reads prob 0. Unsigned subtraction wraps and the
                        // decoder walks off the pos-slot table.
                        let spec_base = d as isize - slot as isize - 1;
                        d += rc.rtree(&mut self.spec, spec_base, nd)?;
                    } else {
                        d += rc.direct(nd - 4) << 4;
                        d += rc.rtree(&mut self.align, 0, 4)?;
                    }
                    d
                };
                if dist == 0xffff_ffff {
                    return Ok(()); // end marker
                }
                self.reps[0] = dist;
            } else {
                if rc.bit(&mut self.g0[st]) == 0 {
                    if rc.bit(&mut self.rep0_long[(st << 4) | ps]) == 0 {
                        self.state = if st < 7 { 9 } else { 11 };
                        let back = self.reps[0] as usize + 1;
                        if back > pos - dict_start {
                            return Err("lzma: bad short rep".into());
                        }
                        out.push(out[pos - back]);
                        continue;
                    }
                } else {
                    let d;
                    if rc.bit(&mut self.g1[st]) == 0 {
                        d = self.reps[1];
                    } else {
                        if rc.bit(&mut self.g2[st]) == 0 {
                            d = self.reps[2];
                        } else {
                            d = self.reps[3];
                            self.reps[3] = self.reps[2];
                        }
                        self.reps[2] = self.reps[1];
                    }
                    self.reps[1] = self.reps[0];
                    self.reps[0] = d;
                }
                len = self.rep_len.decode(rc, ps);
                self.state = if st < 7 { 8 } else { 11 };
            }
            let back = self.reps[0] as usize + 1;
            if back > pos - dict_start {
                return Err("lzma: distance beyond dictionary".into());
            }
            let mut n = len as usize + 2;
            if let Some(t) = target {
                n = n.min(t - out.len());
            }
            let s = out.len() - back;
            for k in 0..n {
                let c = out[s + k];
                out.push(c);
            }
        }
    }
}

/// LZMA2 raw stream -> bytes; returns (output, bytes consumed).
pub fn lzma2(d: &[u8]) -> Result<(Vec<u8>, usize), String> {
    let mut out = Vec::new();
    let mut dict_start = 0usize;
    let mut lz: Option<Lzma> = None;
    let mut p = 0usize;
    loop {
        let c = *d.get(p).ok_or("lzma2: unexpected end")?;
        p += 1;
        if c == 0 {
            return Ok((out, p));
        }
        if c == 1 || c == 2 {
            if c == 1 {
                dict_start = out.len();
            }
            let n = u16::from_be_bytes([d[p], d[p + 1]]) as usize + 1;
            p += 2;
            out.extend_from_slice(d.get(p..p + n).ok_or("lzma2: short stored chunk")?);
            p += n;
            continue;
        }
        if c < 0x80 {
            return Err("lzma2: bad control byte".into());
        }
        let usize_ = (((c & 0x1f) as usize) << 16) + u16::from_be_bytes([d[p], d[p + 1]]) as usize + 1;
        let psize = u16::from_be_bytes([d[p + 2], d[p + 3]]) as usize + 1;
        p += 4;
        let mode = (c >> 5) & 3;
        if mode == 3 {
            dict_start = out.len();
        }
        if mode >= 2 {
            let props = d[p];
            p += 1;
            match lz.as_mut() {
                Some(l) => l.set_props(props)?,
                None => lz = Some(Lzma::new(props)?),
            }
        } else if mode == 1 {
            lz.as_mut().ok_or("lzma2: state reset before props")?.reset();
        }
        let l = lz.as_mut().ok_or("lzma2: no properties")?;
        let chunk = d.get(p..p + psize).ok_or("lzma2: short chunk")?;
        let mut rc = Rc::new(chunk)?;
        l.run(&mut rc, &mut out, Some(usize_), dict_start)?;
        p += psize;
    }
}

fn varint(d: &[u8], p: &mut usize) -> Result<u64, String> {
    let mut v = 0u64;
    for i in 0..9 {
        let b = *d.get(*p).ok_or("xz: short varint")?;
        *p += 1;
        v |= ((b & 0x7f) as u64) << (7 * i);
        if b & 0x80 == 0 {
            return Ok(v);
        }
    }
    Err("xz: varint too long".into())
}

/// Decode a whole .xz stream (LZMA2 filter only).
pub fn xz(d: &[u8]) -> Result<Vec<u8>, String> {
    if d.len() < 24 || &d[..6] != b"\xfd7zXZ\x00" {
        return Err("xz: bad magic".into());
    }
    let check = (d[7] & 0x0f) as usize;
    let check_len = match check {
        0 => 0,
        1 => 4,
        4 => 8,
        10 => 32,
        _ => 4 << ((check - 1) / 3),
    };
    let mut p = 12;
    let mut out = Vec::new();
    loop {
        let hs = *d.get(p).ok_or("xz: truncated")? as usize;
        if hs == 0 {
            break; // index follows
        }
        let hend = p + (hs + 1) * 4;
        let flags = d[p + 1];
        let mut q = p + 2;
        if flags & 0x40 != 0 {
            varint(d, &mut q)?;
        }
        if flags & 0x80 != 0 {
            varint(d, &mut q)?;
        }
        for _ in 0..((flags & 3) + 1) {
            let id = varint(d, &mut q)?;
            let n = varint(d, &mut q)? as usize;
            if id != 0x21 {
                return Err(format!("xz: filter {:#x} not supported", id));
            }
            q += n;
        }
        p = hend;
        let (mut chunk, used) = lzma2(&d[p..])?;
        out.append(&mut chunk);
        p += used;
        p = (p + 3) & !3;
        p += check_len;
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::xz;

    fn xz_compress(raw: &[u8]) -> Vec<u8> {
        let mut child = std::process::Command::new("xz")
            .args(["-c", "-6", "--format=xz", "--check=crc32"])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .spawn()
            .expect("xz");
        {
            use std::io::Write;
            child.stdin.take().unwrap().write_all(raw).unwrap();
        }
        let out = child.wait_with_output().unwrap();
        assert!(out.status.success(), "xz compress failed");
        out.stdout
    }

    #[test]
    fn roundtrip_short_distances() {
        // Repeated bytes force pos-slot 4, the case that used to underflow.
        let raw = vec![b'A'; 80_000];
        let got = xz(&xz_compress(&raw)).expect("decode");
        assert_eq!(got, raw);
    }

    #[test]
    fn roundtrip_mixed() {
        let mut raw = Vec::with_capacity(50_000);
        let mut x = 0x1234_5678u32;
        for i in 0..50_000 {
            x = x.wrapping_mul(1664525).wrapping_add(1013904223);
            raw.push((x >> 24) as u8);
            if i % 17 == 0 {
                raw.extend_from_slice(b"Microsoft Teams payload");
            }
        }
        let got = xz(&xz_compress(&raw)).expect("decode");
        assert_eq!(got, raw);
    }
}
