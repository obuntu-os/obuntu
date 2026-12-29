//! SHA-2 with its state in the layout of Apple's `CC_SHA256_CTX` (104 bytes) and
//! `CC_SHA512_CTX` (208 bytes). OpenSSL's own SHA-2 state does not fit those, and apps copy
//! and abandon contexts freely, so the state must live entirely in the app's memory.

const K256: [u32; 64] = [
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
    0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
    0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
    0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
    0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
    0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
    0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
    0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
];

const K512: [u64; 80] = [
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

/// Defines one word size: the state, its compression function, and streaming over it.
macro_rules! sha2 {
    ($name:ident, $word:ty, $block:literal, $rounds:literal, $k:ident, $big:expr, $small:expr) => {
        /// `count[2]` (bytes hashed, low word first), `hash[8]`, `buffer[16]`.
        #[repr(C)]
        #[derive(Clone, Copy)]
        pub struct $name {
            count: [$word; 2],
            hash: [$word; 8],
            buffer: [u8; $block],
        }

        impl $name {
            pub fn new(initial: [$word; 8]) -> $name {
                $name { count: [0; 2], hash: initial, buffer: [0; $block] }
            }

            fn compress(hash: &mut [$word; 8], block: &[u8; $block]) {
                const WORD: usize = std::mem::size_of::<$word>();
                let mut w = [0 as $word; $rounds];
                for (i, chunk) in block.chunks_exact(WORD).enumerate() {
                    w[i] = <$word>::from_be_bytes(chunk.try_into().expect("a word"));
                }
                let (s0, s1) = ($small[0], $small[1]);
                for i in 16..$rounds {
                    let a = w[i - 15].rotate_right(s0[0]) ^ w[i - 15].rotate_right(s0[1]) ^ (w[i - 15] >> s0[2]);
                    let b = w[i - 2].rotate_right(s1[0]) ^ w[i - 2].rotate_right(s1[1]) ^ (w[i - 2] >> s1[2]);
                    w[i] = w[i - 16].wrapping_add(a).wrapping_add(w[i - 7]).wrapping_add(b);
                }
                let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = *hash;
                let (big0, big1) = ($big[0], $big[1]);
                for i in 0..$rounds {
                    let s1 = e.rotate_right(big1[0]) ^ e.rotate_right(big1[1]) ^ e.rotate_right(big1[2]);
                    let choose = (e & f) ^ (!e & g);
                    let t1 = h.wrapping_add(s1).wrapping_add(choose).wrapping_add($k[i]).wrapping_add(w[i]);
                    let s0 = a.rotate_right(big0[0]) ^ a.rotate_right(big0[1]) ^ a.rotate_right(big0[2]);
                    let majority = (a & b) ^ (a & c) ^ (b & c);
                    let t2 = s0.wrapping_add(majority);
                    (h, g, f, e, d, c, b, a) = (g, f, e, d.wrapping_add(t1), c, b, a, t1.wrapping_add(t2));
                }
                for (slot, v) in hash.iter_mut().zip([a, b, c, d, e, f, g, h]) {
                    *slot = slot.wrapping_add(v);
                }
            }

            pub fn update(&mut self, mut data: &[u8]) {
                let used = self.count[0] as usize % $block;
                let (low, carry) = self.count[0].overflowing_add(data.len() as $word);
                self.count[0] = low;
                // Lengths above one word (only the 32-bit state can see them in one call).
                let high = (data.len() as u64).checked_shr(<$word>::BITS).unwrap_or(0) as $word;
                self.count[1] = self.count[1].wrapping_add(high).wrapping_add(carry as $word);
                if used > 0 {
                    let take = ($block - used).min(data.len());
                    self.buffer[used..used + take].copy_from_slice(&data[..take]);
                    data = &data[take..];
                    if used + take < $block {
                        return;
                    }
                    Self::compress(&mut self.hash, &self.buffer);
                }
                let mut blocks = data.chunks_exact($block);
                for block in &mut blocks {
                    Self::compress(&mut self.hash, block.try_into().expect("a block"));
                }
                let rest = blocks.remainder();
                self.buffer[..rest.len()].copy_from_slice(rest);
            }

            /// Writes the first `out.len()` bytes of the digest.
            pub fn finish(&mut self, out: &mut [u8]) {
                const WORD: usize = std::mem::size_of::<$word>();
                let bits_low = self.count[0] << 3;
                let bits_high = (self.count[1] << 3) | (self.count[0] >> (<$word>::BITS - 3));
                let used = self.count[0] as usize % $block;
                let mut tail = [0u8; 2 * $block];
                tail[..used].copy_from_slice(&self.buffer[..used]);
                tail[used] = 0x80;
                let end = if used < $block - 2 * WORD { $block } else { 2 * $block };
                tail[end - 2 * WORD..end - WORD].copy_from_slice(&bits_high.to_be_bytes());
                tail[end - WORD..end].copy_from_slice(&bits_low.to_be_bytes());
                for block in tail[..end].chunks_exact($block) {
                    Self::compress(&mut self.hash, block.try_into().expect("a block"));
                }
                for (chunk, word) in out.chunks_mut(WORD).zip(self.hash) {
                    chunk.copy_from_slice(&word.to_be_bytes()[..chunk.len()]);
                }
            }
        }
    };
}

sha2!(Sha256, u32, 64, 64, K256, [[2u32, 13, 22], [6, 11, 25]], [[7u32, 18, 3], [17, 19, 10]]);
sha2!(Sha512, u64, 128, 80, K512, [[28u32, 34, 39], [14, 18, 41]], [[1u32, 8, 7], [19, 61, 6]]);

pub const SHA224_INITIAL: [u32; 8] = [0xc1059ed8, 0x367cd507, 0x3070dd17, 0xf70e5939, 0xffc00b31, 0x68581511, 0x64f98fa7, 0xbefa4fa4];
pub const SHA256_INITIAL: [u32; 8] = [0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19];
pub const SHA384_INITIAL: [u64; 8] = [
    0xcbbb9d5dc1059ed8, 0x629a292a367cd507, 0x9159015a3070dd17, 0x152fecd8f70e5939,
    0x67332667ffc00b31, 0x8eb44a8768581511, 0xdb0c2e0d64f98fa7, 0x47b5481dbefa4fa4,
];
pub const SHA512_INITIAL: [u64; 8] = [
    0x6a09e667f3bcc908, 0xbb67ae8584caa73b, 0x3c6ef372fe94f82b, 0xa54ff53a5f1d36f1,
    0x510e527fade682d1, 0x9b05688c2b3e6c1f, 0x1f83d9abfb41bd6b, 0x5be0cd19137e2179,
];

const _: () = assert!(std::mem::size_of::<Sha256>() == 104);
const _: () = assert!(std::mem::size_of::<Sha512>() == 208);
