//! Maps for what is looked up all the time: addresses, and names that come from programs. The
//! usual ones are made so that nobody outside can choose keys that collide, which costs several
//! times what looking up does; an app that does that to itself is only slow.

use std::hash::{BuildHasherDefault, Hasher};

pub type HashMap<K, V> = std::collections::HashMap<K, V, BuildHasherDefault<Folded>>;
pub type HashSet<K> = std::collections::HashSet<K, BuildHasherDefault<Folded>>;

/// Multiplies and puts the halves over each other, so that every bit of a key counts in all.
#[derive(Default, Clone, Copy)]
pub struct Folded(u64);
impl Folded {
    #[inline]
    fn add(&mut self, v: u64) {
        const ODD: u64 = 0x9e37_79b9_7f4a_7c15;
        let wide = u128::from(self.0 ^ v ^ 0x2d35_8dcc_aa6c_78a5) * u128::from(ODD);
        self.0 = wide as u64 ^ (wide >> 64) as u64;
    }
}
impl Hasher for Folded {
    #[inline]
    fn write(&mut self, bytes: &[u8]) {
        let (words, rest) = bytes.as_chunks::<8>();
        for w in words {
            self.add(u64::from_le_bytes(*w));
        }
        if !rest.is_empty() {
            let mut last = [0u8; 8];
            last[..rest.len()].copy_from_slice(rest);
            // The length tells "a" from "a" with a zero after it.
            self.add(u64::from_le_bytes(last) ^ (rest.len() as u64) << 56);
        }
    }
    #[inline]
    fn write_u8(&mut self, v: u8) {
        self.add(v.into());
    }
    #[inline]
    fn write_u16(&mut self, v: u16) {
        self.add(v.into());
    }
    #[inline]
    fn write_u32(&mut self, v: u32) {
        self.add(v.into());
    }
    #[inline]
    fn write_u64(&mut self, v: u64) {
        self.add(v);
    }
    #[inline]
    fn write_usize(&mut self, v: usize) {
        self.add(v as u64);
    }
    #[inline]
    fn finish(&self) -> u64 {
        self.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_next_to_each_other_do_not_meet() {
        use std::hash::BuildHasher;
        let h = BuildHasherDefault::<Folded>::default();
        // A map picks a place by the low bits, and tells keys there apart by the high ones.
        for (shift, most) in [(0, 12), (57, 0)] {
            let mut places = vec![0u32; 4096];
            for i in 0..4096usize {
                let v = h.hash_one(0x7000_1234_0000 + i * 16) >> shift;
                places[(v % 4096) as usize] += 1;
            }
            assert!(most == 0 && places[..128].iter().all(|&n| n > 0) || most > 0 && *places.iter().max().unwrap() < most, "{places:?}");
        }
        let mut m = HashMap::default();
        for w in ["", "a", "a\0", "abcdefgh", "abcdefghi"] {
            m.insert(w.to_owned(), w.len());
        }
        assert!(m.len() == 5 && m["abcdefghi"] == 9);
    }
}
