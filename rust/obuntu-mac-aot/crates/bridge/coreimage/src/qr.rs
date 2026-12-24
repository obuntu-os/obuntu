//! QR codes, of bytes: the smallest that fits, with the mask that is easiest to read.

/// Codewords for correction in each block, and how many blocks, by level (L, M, Q, H) and version.
const PER_BLOCK: [[u8; 40]; 4] = [
    [7, 10, 15, 20, 26, 18, 20, 24, 30, 18, 20, 24, 26, 30, 22, 24, 28, 30, 28, 28, 28, 28, 30, 30, 26, 28, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30],
    [10, 16, 26, 18, 24, 16, 18, 22, 22, 26, 30, 22, 22, 24, 24, 28, 28, 26, 26, 26, 26, 28, 28, 28, 28, 28, 28, 28, 28, 28, 28, 28, 28, 28, 28, 28, 28, 28, 28, 28],
    [13, 22, 18, 26, 18, 24, 18, 22, 20, 24, 28, 26, 24, 20, 30, 24, 28, 28, 26, 30, 28, 30, 30, 30, 30, 28, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30],
    [17, 28, 22, 16, 22, 28, 26, 26, 24, 28, 24, 28, 22, 24, 24, 30, 28, 28, 26, 28, 30, 24, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30],
];
const BLOCKS: [[u8; 40]; 4] = [
    [1, 1, 1, 1, 1, 2, 2, 2, 2, 4, 4, 4, 4, 4, 6, 6, 6, 6, 7, 8, 8, 9, 9, 10, 12, 12, 12, 13, 14, 15, 16, 17, 18, 19, 19, 20, 21, 22, 24, 25],
    [1, 1, 1, 2, 2, 4, 4, 4, 5, 5, 5, 8, 9, 9, 10, 10, 11, 13, 14, 16, 17, 17, 18, 20, 21, 23, 25, 26, 28, 29, 31, 33, 35, 37, 38, 40, 43, 45, 47, 49],
    [1, 1, 2, 2, 4, 4, 6, 6, 8, 8, 8, 10, 12, 16, 12, 17, 16, 18, 21, 20, 23, 23, 25, 27, 29, 34, 34, 35, 38, 40, 43, 45, 48, 51, 53, 56, 59, 62, 65, 68],
    [1, 1, 2, 4, 4, 4, 5, 6, 8, 8, 11, 11, 16, 16, 18, 16, 19, 21, 25, 25, 25, 34, 30, 32, 35, 37, 40, 42, 45, 48, 51, 54, 57, 60, 63, 66, 70, 74, 77, 81],
];
/// How many bits there is room for beside the marks.
fn room(v: usize) -> usize {
    let mut n = (16 * v + 128) * v + 64;
    if v >= 2 {
        let marks = v / 7 + 2;
        n -= (25 * marks - 10) * marks - 55;
        if v >= 7 {
            n -= 36;
        }
    }
    n
}
fn data_words(v: usize, level: usize) -> usize {
    room(v) / 8 - PER_BLOCK[level][v - 1] as usize * BLOCKS[level][v - 1] as usize
}
fn times(a: u8, b: u8) -> u8 {
    (0..8).rev().fold(0u8, |z, i| (z << 1) ^ ((z >> 7) * 0x1d) ^ (((b >> i) & 1) * a))
}
fn correction(data: &[u8], n: usize) -> Vec<u8> {
    let mut by = vec![0u8; n];
    by[n - 1] = 1;
    let mut root = 1;
    for _ in 0..n {
        for i in 0..n {
            by[i] = times(by[i], root) ^ by.get(i + 1).copied().unwrap_or(0);
        }
        root = times(root, 2);
    }
    let mut left = vec![0u8; n];
    for b in data {
        let f = b ^ left.remove(0);
        left.push(0);
        left.iter_mut().zip(&by).for_each(|(l, g)| *l ^= times(*g, f));
    }
    left
}

pub struct Code {
    pub size: usize,
    /// Row by row from the top: whether each is dark.
    pub dark: Vec<bool>,
    fixed: Vec<bool>,
}
impl Code {
    /// `level` is 0 to 3, for L, M, Q and H. `None` for what is too long.
    pub fn new(data: &[u8], level: usize) -> Option<Code> {
        let v = (1..=40).find(|&v| 4 + if v < 10 { 8 } else { 16 } + data.len() * 8 <= data_words(v, level) * 8)?;
        let mut bits: Vec<bool> = Vec::new();
        let mut put = |v: usize, n: usize| bits.extend((0..n).rev().map(|i| v >> i & 1 != 0));
        const BYTES: usize = 4;
        put(BYTES, 4);
        put(data.len(), if v < 10 { 8 } else { 16 });
        data.iter().for_each(|b| put(*b as usize, 8));
        let most = data_words(v, level) * 8;
        bits.resize((bits.len() + 4).min(most).next_multiple_of(8), false);
        let mut words: Vec<u8> = bits.chunks(8).map(|b| b.iter().fold(0, |n, b| n << 1 | *b as u8)).collect();
        words.extend([0xec, 0x11].into_iter().cycle().take(data_words(v, level) - words.len()));
        let all = woven(&words, v, level);

        let size = v * 4 + 17;
        let mut c = Code { size, dark: vec![false; size * size], fixed: vec![false; size * size] };
        c.marks(v);
        c.fill(&all);
        // The one with the least that is hard to read.
        let mask = (0..8).min_by_key(|&m| {
            c.turn(m);
            c.format(level, m);
            let p = c.penalty();
            c.turn(m);
            p
        })?;
        c.turn(mask);
        c.format(level, mask);
        Some(c)
    }
    fn set(&mut self, x: usize, y: usize, dark: bool) {
        let i = y * self.size + x;
        (self.dark[i], self.fixed[i]) = (dark, true);
    }
    fn marks(&mut self, v: usize) {
        let n = self.size;
        for i in 0..n {
            self.set(6, i, i % 2 == 0);
            self.set(i, 6, i % 2 == 0);
        }
        for (cx, cy) in [(3, 3), (n as i32 - 4, 3), (3, n as i32 - 4)] {
            for dy in -4i32..=4 {
                for dx in -4i32..=4 {
                    let (x, y, far) = (cx + dx, cy + dy, dx.abs().max(dy.abs()));
                    if (0..n as i32).contains(&x) && (0..n as i32).contains(&y) {
                        self.set(x as usize, y as usize, far != 2 && far != 4);
                    }
                }
            }
        }
        let places = small_marks(v);
        let last = places.len().wrapping_sub(1);
        for (i, &x) in places.iter().enumerate() {
            for (j, &y) in places.iter().enumerate() {
                if (i, j) == (0, 0) || (i, j) == (0, last) || (i, j) == (last, 0) {
                    continue;
                }
                for dy in 0..5 {
                    for dx in 0..5usize {
                        self.set(x + dx - 2, y + dy - 2, dx.abs_diff(2).max(dy.abs_diff(2)) != 1);
                    }
                }
            }
        }
        // Room for the format, which is put in with the mask.
        self.format(0, 0);
        if v >= 7 {
            let rest = (0..12).fold(v, |r, _| (r << 1) ^ ((r >> 11) * 0x1f25));
            let all = v << 12 | rest;
            for i in 0..18 {
                let (a, b) = (n - 11 + i % 3, i / 3);
                self.set(a, b, all >> i & 1 != 0);
                self.set(b, a, all >> i & 1 != 0);
            }
        }
    }
    fn format(&mut self, level: usize, mask: usize) {
        let data = [1, 0, 3, 2][level] << 3 | mask;
        let rest = (0..10).fold(data, |r: usize, _| (r << 1) ^ ((r >> 9) * 0x537));
        let all = (data << 10 | rest) ^ 0x5412;
        let bit = |i: usize| all >> i & 1 != 0;
        let n = self.size;
        for i in 0..6 {
            self.set(8, i, bit(i));
        }
        self.set(8, 7, bit(6));
        self.set(8, 8, bit(7));
        self.set(7, 8, bit(8));
        for i in 9..15 {
            self.set(14 - i, 8, bit(i));
        }
        for i in 0..8 {
            self.set(n - 1 - i, 8, bit(i));
        }
        for i in 8..15 {
            self.set(8, n - 15 + i, bit(i));
        }
        self.set(8, n - 8, true);
    }
    /// Two columns at a time from the right, up and down in turn.
    fn fill(&mut self, all: &[u8]) {
        let n = self.size;
        let mut i = 0;
        let mut right = n as i32 - 1;
        while right >= 1 {
            if right == 6 {
                right = 5;
            }
            for step in 0..n {
                for x in [right as usize, right as usize - 1] {
                    let up = (right + 1) & 2 == 0;
                    let y = if up { n - 1 - step } else { step };
                    let at = y * n + x;
                    if !self.fixed[at] && i < all.len() * 8 {
                        self.dark[at] = all[i / 8] >> (7 - i % 8) & 1 != 0;
                        i += 1;
                    }
                }
            }
            right -= 2;
        }
    }
    fn turn(&mut self, mask: usize) {
        for y in 0..self.size {
            for x in 0..self.size {
                let other = match mask {
                    0 => (x + y) % 2,
                    1 => y % 2,
                    2 => x % 3,
                    3 => (x + y) % 3,
                    4 => (x / 3 + y / 2) % 2,
                    5 => x * y % 2 + x * y % 3,
                    6 => (x * y % 2 + x * y % 3) % 2,
                    _ => ((x + y) % 2 + x * y % 3) % 2,
                } == 0;
                let i = y * self.size + x;
                self.dark[i] ^= other && !self.fixed[i];
            }
        }
    }
    fn penalty(&self) -> usize {
        let n = self.size;
        let at = |x: usize, y: usize| self.dark[y * n + x];
        let mut p = 0;
        for line in 0..n {
            for down in [false, true] {
                let get = |i: usize| if down { at(line, i) } else { at(i, line) };
                let mut long = 1;
                for i in 1..=n {
                    if i < n && get(i) == get(i - 1) {
                        long += 1;
                    } else {
                        p += if long >= 5 { long - 2 } else { 0 };
                        long = 1;
                    }
                }
                // What looks like a corner's mark: dark, light, three dark, light, dark, with room beside it.
                let light = |a: i32, b: i32| (a..b).all(|i| i < 0 || i >= n as i32 || !get(i as usize));
                for i in 0..n.saturating_sub(6) {
                    if [true, false, true, true, true, false, true].iter().enumerate().all(|(k, d)| get(i + k) == *d) {
                        let i = i as i32;
                        p += if light(i - 4, i) { 40 } else { 0 } + if light(i + 7, i + 11) { 40 } else { 0 };
                    }
                }
            }
        }
        for y in 1..n {
            for x in 1..n {
                let c = at(x, y);
                if c == at(x - 1, y) && c == at(x, y - 1) && c == at(x - 1, y - 1) {
                    p += 3;
                }
            }
        }
        let dark = self.dark.iter().filter(|d| **d).count();
        p + (dark * 20).abs_diff(n * n * 10) / (n * n) * 10
    }
}
fn small_marks(v: usize) -> Vec<usize> {
    if v == 1 {
        return Vec::new();
    }
    let n = v / 7 + 2;
    let step = if v == 32 { 26 } else { (v * 4 + 4).div_ceil(n * 2 - 2) * 2 };
    let mut all: Vec<usize> = (0..n - 1).map(|i| v * 4 + 10 - i * step).collect();
    all.push(6);
    all.reverse();
    all
}
/// The words of all blocks in turn, and then what corrects them.
fn woven(words: &[u8], v: usize, level: usize) -> Vec<u8> {
    let (blocks, fix) = (BLOCKS[level][v - 1] as usize, PER_BLOCK[level][v - 1] as usize);
    let whole = room(v) / 8;
    let short = blocks - whole % blocks;
    let long = whole / blocks - fix;
    let mut at = 0;
    let all: Vec<(&[u8], Vec<u8>)> = (0..blocks)
        .map(|i| {
            let n = long + (i >= short) as usize;
            let d = &words[at..at + n];
            at += n;
            (d, correction(d, fix))
        })
        .collect();
    let data = (0..=long).flat_map(|i| all.iter().filter_map(move |b| b.0.get(i)));
    let rest = (0..fix).flat_map(|i| all.iter().map(move |b| &b.1[i]));
    data.chain(rest).copied().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_code_is_as_another_maker_has_it() {
        // Its dark parts beside the marks say it is one; the rest is compared where there is another.
        for (n, level) in [(1usize, 1usize), (17, 0), (60, 1), (100, 3), (230, 2), (700, 1), (2300, 0)] {
            let data: Vec<u8> = (0..n).map(|i| b'a' + (i * i % 26) as u8).collect();
            let c = Code::new(&data, level).unwrap();
            assert!(c.dark[0] && c.dark[c.size - 1] && !c.dark[c.size * 7]);
            let asked = std::process::Command::new("qrencode").args(["-8", "-m", "0", "-t", "ASCII", "-l", ["L", "M", "Q", "H"][level], "-o", "-", "--"]).arg(String::from_utf8(data).unwrap()).output();
            let Ok(o) = asked.as_ref().map(|o| String::from_utf8_lossy(&o.stdout).into_owned()) else { continue };
            let theirs: Vec<bool> = o.lines().flat_map(|l| l.as_bytes().chunks(2).map(|p| p[0] == b'#').collect::<Vec<_>>()).collect();
            assert_eq!(theirs.len(), c.dark.len(), "{n} bytes");
            // Which mask is chosen may differ where two are as good; the marks and the size may not.
            let same = theirs.iter().zip(&c.dark).filter(|(a, b)| a == b).count();
            if same != c.dark.len() {
                let fits = (0..8).any(|m| {
                    let mut o = Code::new(&(0..n).map(|i| b'a' + (i * i % 26) as u8).collect::<Vec<_>>(), level).unwrap();
                    let own = (0..8).find(|&k| {
                        o.turn(k);
                        o.turn(m);
                        o.format(level, m);
                        let is = o.dark == theirs;
                        if !is {
                            o.turn(m);
                            o.turn(k);
                        }
                        is
                    });
                    own.is_some()
                });
                assert!(fits, "{n} bytes at level {level}: {same} of {}", c.dark.len());
            }
        }
        assert!(Code::new(&[0; 3000], 0).is_none());
    }
}
