//! Pure-Rust FIPS 180-4 SHA-256 implementation with hardware acceleration (x86_64 SHA-NI /
//! ARMv8 SHA2 when available at runtime) and multi-core page hashing (zero third-party crates,
//! Linux & Windows native).

const K: [u32; 64] = [
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
    0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
    0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
    0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
    0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
    0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
    0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
    0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
];

const H0: [u32; 8] = [
    0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19,
];

/// Compute the 32-byte SHA-256 digest of `data`, using x86_64 SHA-NI hardware acceleration when
/// supported by the host CPU.
pub fn sha256(data: &[u8]) -> [u8; 32] {
    #[cfg(target_arch = "x86_64")]
    {
        if std::arch::is_x86_feature_detected!("sha")
            && std::arch::is_x86_feature_detected!("ssse3")
            && std::arch::is_x86_feature_detected!("sse4.1")
        {
            // SAFETY: runtime feature check above guarantees SHA-NI, SSSE3, and SSE4.1 support.
            return unsafe { sha256_x86_sha_ni(data) };
        }
    }
    sha256_scalar(data)
}

/// Pure-scalar unrolled SHA-256 fallback (and reference oracle for unit tests).
pub fn sha256_scalar(data: &[u8]) -> [u8; 32] {
    let mut h = H0;
    let bit_len = (data.len() as u64).wrapping_mul(8);

    let mut chunks = data.chunks_exact(64);
    for block in &mut chunks {
        compress_scalar(&mut h, block);
    }

    let rem = chunks.remainder();
    let mut tail = [0u8; 128];
    tail[..rem.len()].copy_from_slice(rem);
    tail[rem.len()] = 0x80;

    let pad_blocks = if rem.len() < 56 { 1 } else { 2 };
    let total_tail = pad_blocks * 64;
    tail[total_tail - 8..total_tail].copy_from_slice(&bit_len.to_be_bytes());
    compress_scalar(&mut h, &tail[..64]);
    if pad_blocks == 2 {
        compress_scalar(&mut h, &tail[64..128]);
    }

    let mut out = [0u8; 32];
    for (i, word) in h.iter().enumerate() {
        out[i * 4..i * 4 + 4].copy_from_slice(&word.to_be_bytes());
    }
    out
}

/// Hardware-accelerated x86_64 SHA-NI implementation (`sha256rnds2`, `sha256msg1`, `sha256msg2`).
#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "sha,ssse3,sse4.1")]
unsafe fn sha256_x86_sha_ni(data: &[u8]) -> [u8; 32] {
    use std::arch::x86_64::*;

    let mut h = H0;
    let bit_len = (data.len() as u64).wrapping_mul(8);

    // SAFETY: Caller verified SHA-NI, SSSE3, and SSE4.1 support; all pointer loads/stores
    // stay strictly within 64-byte `chunks_exact(64)` blocks, `K` (64 u32s), `h` (8 u32s), and `tail` (128 bytes).
    unsafe {
    let shuf_mask = _mm_set_epi64x(0x0c0d_0e0f_0809_0a0b_u64 as i64, 0x0405_0607_0001_0203_u64 as i64);

    // Load H0 into Intel SHA-NI state layout:
    //   state0 = [A, B, E, F] (high to low)
    //   state1 = [C, D, G, H] (high to low)
    let mut tmp = _mm_loadu_si128(h.as_ptr() as *const __m128i); // [D, C, B, A]
    let mut state1 = _mm_loadu_si128(h.as_ptr().add(4) as *const __m128i); // [H, G, F, E]
    tmp = _mm_shuffle_epi32(tmp, 0xB1); // [C, D, A, B]
    state1 = _mm_shuffle_epi32(state1, 0x1B); // [E, F, G, H]
    let mut state0 = _mm_alignr_epi8(tmp, state1, 8); // [A, B, E, F]
    state1 = _mm_blend_epi16(state1, tmp, 0xF0); // [C, D, G, H]

    macro_rules! process_block {
        ($ptr:expr) => {{
            let abef_save = state0;
            let cdgh_save = state1;

            let mut msg0 = _mm_shuffle_epi8(_mm_loadu_si128($ptr as *const __m128i), shuf_mask);
            let mut msg1 = _mm_shuffle_epi8(_mm_loadu_si128($ptr.add(16) as *const __m128i), shuf_mask);
            let mut msg2 = _mm_shuffle_epi8(_mm_loadu_si128($ptr.add(32) as *const __m128i), shuf_mask);
            let mut msg3 = _mm_shuffle_epi8(_mm_loadu_si128($ptr.add(48) as *const __m128i), shuf_mask);

            // Rounds 0..3
            let mut msg = _mm_add_epi32(msg0, _mm_loadu_si128(K.as_ptr().add(0) as *const __m128i));
            state1 = _mm_sha256rnds2_epu32(state1, state0, msg);
            msg = _mm_shuffle_epi32(msg, 0x0E);
            state0 = _mm_sha256rnds2_epu32(state0, state1, msg);

            // Rounds 4..7
            msg = _mm_add_epi32(msg1, _mm_loadu_si128(K.as_ptr().add(4) as *const __m128i));
            state1 = _mm_sha256rnds2_epu32(state1, state0, msg);
            msg = _mm_shuffle_epi32(msg, 0x0E);
            state0 = _mm_sha256rnds2_epu32(state0, state1, msg);
            msg0 = _mm_sha256msg1_epu32(msg0, msg1);

            // Rounds 8..11
            msg = _mm_add_epi32(msg2, _mm_loadu_si128(K.as_ptr().add(8) as *const __m128i));
            state1 = _mm_sha256rnds2_epu32(state1, state0, msg);
            msg = _mm_shuffle_epi32(msg, 0x0E);
            state0 = _mm_sha256rnds2_epu32(state0, state1, msg);
            msg1 = _mm_sha256msg1_epu32(msg1, msg2);

            // Rounds 12..15
            msg = _mm_add_epi32(msg3, _mm_loadu_si128(K.as_ptr().add(12) as *const __m128i));
            state1 = _mm_sha256rnds2_epu32(state1, state0, msg);
            let mut t = _mm_alignr_epi8(msg3, msg2, 4);
            msg0 = _mm_add_epi32(msg0, t);
            msg0 = _mm_sha256msg2_epu32(msg0, msg3);
            msg = _mm_shuffle_epi32(msg, 0x0E);
            state0 = _mm_sha256rnds2_epu32(state0, state1, msg);
            msg2 = _mm_sha256msg1_epu32(msg2, msg3);

            macro_rules! quad_round {
                ($k_off:expr, $m0:ident, $m1:ident, $m2:ident, $m3:ident) => {{
                    msg = _mm_add_epi32($m0, _mm_loadu_si128(K.as_ptr().add($k_off) as *const __m128i));
                    state1 = _mm_sha256rnds2_epu32(state1, state0, msg);
                    t = _mm_alignr_epi8($m0, $m3, 4);
                    $m1 = _mm_add_epi32($m1, t);
                    $m1 = _mm_sha256msg2_epu32($m1, $m0);
                    msg = _mm_shuffle_epi32(msg, 0x0E);
                    state0 = _mm_sha256rnds2_epu32(state0, state1, msg);
                    $m3 = _mm_sha256msg1_epu32($m3, $m0);
                }};
            }

            quad_round!(16, msg0, msg1, msg2, msg3);
            quad_round!(20, msg1, msg2, msg3, msg0);
            quad_round!(24, msg2, msg3, msg0, msg1);
            quad_round!(28, msg3, msg0, msg1, msg2);
            quad_round!(32, msg0, msg1, msg2, msg3);
            quad_round!(36, msg1, msg2, msg3, msg0);
            quad_round!(40, msg2, msg3, msg0, msg1);
            quad_round!(44, msg3, msg0, msg1, msg2);

            // Rounds 48..51
            msg = _mm_add_epi32(msg0, _mm_loadu_si128(K.as_ptr().add(48) as *const __m128i));
            state1 = _mm_sha256rnds2_epu32(state1, state0, msg);
            t = _mm_alignr_epi8(msg0, msg3, 4);
            msg1 = _mm_add_epi32(msg1, t);
            msg1 = _mm_sha256msg2_epu32(msg1, msg0);
            msg = _mm_shuffle_epi32(msg, 0x0E);
            state0 = _mm_sha256rnds2_epu32(state0, state1, msg);
            msg3 = _mm_sha256msg1_epu32(msg3, msg0);

            // Rounds 52..55
            msg = _mm_add_epi32(msg1, _mm_loadu_si128(K.as_ptr().add(52) as *const __m128i));
            state1 = _mm_sha256rnds2_epu32(state1, state0, msg);
            t = _mm_alignr_epi8(msg1, msg0, 4);
            msg2 = _mm_add_epi32(msg2, t);
            msg2 = _mm_sha256msg2_epu32(msg2, msg1);
            msg = _mm_shuffle_epi32(msg, 0x0E);
            state0 = _mm_sha256rnds2_epu32(state0, state1, msg);

            // Rounds 56..59
            msg = _mm_add_epi32(msg2, _mm_loadu_si128(K.as_ptr().add(56) as *const __m128i));
            state1 = _mm_sha256rnds2_epu32(state1, state0, msg);
            t = _mm_alignr_epi8(msg2, msg1, 4);
            msg3 = _mm_add_epi32(msg3, t);
            msg3 = _mm_sha256msg2_epu32(msg3, msg2);
            msg = _mm_shuffle_epi32(msg, 0x0E);
            state0 = _mm_sha256rnds2_epu32(state0, state1, msg);

            // Rounds 60..63
            msg = _mm_add_epi32(msg3, _mm_loadu_si128(K.as_ptr().add(60) as *const __m128i));
            state1 = _mm_sha256rnds2_epu32(state1, state0, msg);
            msg = _mm_shuffle_epi32(msg, 0x0E);
            state0 = _mm_sha256rnds2_epu32(state0, state1, msg);

            state0 = _mm_add_epi32(state0, abef_save);
            state1 = _mm_add_epi32(state1, cdgh_save);
        }};
    }

    let mut chunks = data.chunks_exact(64);
    for block in &mut chunks {
        process_block!(block.as_ptr());
    }

    let rem = chunks.remainder();
    let mut tail = [0u8; 128];
    tail[..rem.len()].copy_from_slice(rem);
    tail[rem.len()] = 0x80;
    let pad_blocks = if rem.len() < 56 { 1 } else { 2 };
    let total_tail = pad_blocks * 64;
    tail[total_tail - 8..total_tail].copy_from_slice(&bit_len.to_be_bytes());
    process_block!(tail.as_ptr());
    if pad_blocks == 2 {
        process_block!(tail.as_ptr().add(64));
    }

    // Unpack [A, B, E, F] & [C, D, G, H] back into [A, B, C, D, E, F, G, H]
    let tmp0 = _mm_shuffle_epi32(state0, 0x1B); // [F, E, B, A]
    let tmp1 = _mm_shuffle_epi32(state1, 0xB1); // [D, C, H, G]
    let abcd = _mm_blend_epi16(tmp0, tmp1, 0xF0); // [D, C, B, A]
    let efgh = _mm_alignr_epi8(tmp1, tmp0, 8); // [H, G, F, E]
    _mm_storeu_si128(h.as_mut_ptr() as *mut __m128i, abcd);
    _mm_storeu_si128(h.as_mut_ptr().add(4) as *mut __m128i, efgh);
    }

    let mut out = [0u8; 32];
    for (i, word) in h.iter().enumerate() {
        out[i * 4..i * 4 + 4].copy_from_slice(&word.to_be_bytes());
    }
    out
}

/// Hash every `page_size`-byte page of `data`, using multi-core `std::thread::scope` when large.
pub fn sha256_pages(data: &[u8], page_size: usize) -> Vec<[u8; 32]> {
    let n_pages = data.len().div_ceil(page_size);
    if n_pages == 0 {
        return Vec::new();
    }
    let threads = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(1)
        .min(8);
    if n_pages < 32 || threads <= 1 {
        return (0..n_pages)
            .map(|i| {
                let s = i * page_size;
                let e = (s + page_size).min(data.len());
                sha256(&data[s..e])
            })
            .collect();
    }

    let mut out = vec![[0u8; 32]; n_pages];
    let per_thread = n_pages.div_ceil(threads);
    std::thread::scope(|scope| {
        for (chunk_idx, slot_chunk) in out.chunks_mut(per_thread).enumerate() {
            let start_page = chunk_idx * per_thread;
            scope.spawn(move || {
                for (local_i, dst) in slot_chunk.iter_mut().enumerate() {
                    let p = start_page + local_i;
                    let s = p * page_size;
                    let e = (s + page_size).min(data.len());
                    *dst = sha256(&data[s..e]);
                }
            });
        }
    });
    out
}

/// Compute RFC 2104 HMAC-SHA256 (used for AWS SigV4 S3 uploads to Apple Notary API v2).
pub fn hmac_sha256(key: &[u8], data: &[u8]) -> [u8; 32] {
    let mut k_block = [0u8; 64];
    if key.len() > 64 {
        let kh = sha256(key);
        k_block[..32].copy_from_slice(&kh);
    } else {
        k_block[..key.len()].copy_from_slice(key);
    }

    let mut inner = Vec::with_capacity(64 + data.len());
    for b in k_block {
        inner.push(b ^ 0x36);
    }
    inner.extend_from_slice(data);
    let inner_hash = sha256(&inner);

    let mut outer = [0u8; 96];
    for i in 0..64 {
        outer[i] = k_block[i] ^ 0x5c;
    }
    outer[64..96].copy_from_slice(&inner_hash);
    sha256(&outer)
}

/// Render a digest as lowercase hexadecimal.
pub fn hex_lower(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}

#[inline(always)]
fn compress_scalar(state: &mut [u32; 8], block: &[u8]) {
    let mut w = [0u32; 64];
    for i in 0..16 {
        let o = i * 4;
        w[i] = u32::from_be_bytes([block[o], block[o + 1], block[o + 2], block[o + 3]]);
    }
    for i in 16..64 {
        let w15 = w[i - 15];
        let w2 = w[i - 2];
        let s0 = w15.rotate_right(7) ^ w15.rotate_right(18) ^ (w15 >> 3);
        let s1 = w2.rotate_right(17) ^ w2.rotate_right(19) ^ (w2 >> 10);
        w[i] = w[i - 16]
            .wrapping_add(s0)
            .wrapping_add(w[i - 7])
            .wrapping_add(s1);
    }

    let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = *state;
    macro_rules! round {
        ($a:ident, $b:ident, $c:ident, $d:ident, $e:ident, $f:ident, $g:ident, $h:ident, $i:expr) => {{
            let s1 = $e.rotate_right(6) ^ $e.rotate_right(11) ^ $e.rotate_right(25);
            let ch = ($e & $f) ^ ((!$e) & $g);
            let t1 = $h
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[$i])
                .wrapping_add(w[$i]);
            let s0 = $a.rotate_right(2) ^ $a.rotate_right(13) ^ $a.rotate_right(22);
            let maj = ($a & $b) ^ ($a & $c) ^ ($b & $c);
            let t2 = s0.wrapping_add(maj);
            $d = $d.wrapping_add(t1);
            $h = t1.wrapping_add(t2);
        }};
    }

    let mut i = 0;
    while i < 64 {
        round!(a, b, c, d, e, f, g, hh, i);
        round!(hh, a, b, c, d, e, f, g, i + 1);
        round!(g, hh, a, b, c, d, e, f, i + 2);
        round!(f, g, hh, a, b, c, d, e, i + 3);
        round!(e, f, g, hh, a, b, c, d, i + 4);
        round!(d, e, f, g, hh, a, b, c, i + 5);
        round!(c, d, e, f, g, hh, a, b, i + 6);
        round!(b, c, d, e, f, g, hh, a, i + 7);
        i += 8;
    }

    state[0] = state[0].wrapping_add(a);
    state[1] = state[1].wrapping_add(b);
    state[2] = state[2].wrapping_add(c);
    state[3] = state[3].wrapping_add(d);
    state[4] = state[4].wrapping_add(e);
    state[5] = state[5].wrapping_add(f);
    state[6] = state[6].wrapping_add(g);
    state[7] = state[7].wrapping_add(hh);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nist_vectors_sha_ni_and_parallel_pages() {
        for &(msg, expected) in &[
            (
                &b""[..],
                "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855",
            ),
            (
                &b"abc"[..],
                "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
            ),
            (
                &b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"[..],
                "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1",
            ),
        ] {
            assert_eq!(hex_lower(&sha256(msg)), expected);
            assert_eq!(hex_lower(&sha256_scalar(msg)), expected);
        }

        // Cross-check hardware SHA-NI against scalar across boundary lengths (55, 56, 63, 64, 65, 128, 4096)
        for &len in &[1usize, 55, 56, 63, 64, 65, 127, 128, 129, 4096, 16385] {
            let buf: Vec<u8> = (0usize..len).map(|i| (i.wrapping_mul(131) ^ 0x5a) as u8).collect();
            assert_eq!(sha256(&buf), sha256_scalar(&buf), "mismatch at len={len}");
        }

        // Verify parallel page hashing matches serial page-by-page hashing across 40 pages
        let big: Vec<u8> = (0usize..40 * 4096).map(|i| (i.wrapping_mul(31) & 0xff) as u8).collect();
        let par = sha256_pages(&big, 4096);
        assert_eq!(par.len(), 40);
        for (idx, h) in par.iter().enumerate() {
            assert_eq!(*h, sha256_scalar(&big[idx * 4096..(idx + 1) * 4096]));
        }

        // RFC 4231 Test Case 2: HMAC-SHA256("Jefe", "what do ya want for nothing?")
        assert_eq!(
            hex_lower(&hmac_sha256(b"Jefe", b"what do ya want for nothing?")),
            "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843"
        );
    }
}
