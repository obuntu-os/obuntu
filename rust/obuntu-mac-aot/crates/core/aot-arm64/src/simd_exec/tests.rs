//! The cryptographic instructions, on the messages their standards give the answers for. The rest is
//! compared with what the same C program gives on this processor, by `samples/arm64`.

use super::execute;
use crate::context::Arm64Context;

/// The first 80 primes' cube roots, behind the point. SHA-256 uses the upper halves of the first 64.
const K: [u64; 80] = [0x428a2f98d728ae22, 0x7137449123ef65cd, 0xb5c0fbcfec4d3b2f, 0xe9b5dba58189dbbc, 0x3956c25bf348b538, 0x59f111f1b605d019, 0x923f82a4af194f9b, 0xab1c5ed5da6d8118, 0xd807aa98a3030242, 0x12835b0145706fbe, 0x243185be4ee4b28c, 0x550c7dc3d5ffb4e2, 0x72be5d74f27b896f, 0x80deb1fe3b1696b1, 0x9bdc06a725c71235, 0xc19bf174cf692694, 0xe49b69c19ef14ad2, 0xefbe4786384f25e3, 0x0fc19dc68b8cd5b5, 0x240ca1cc77ac9c65, 0x2de92c6f592b0275, 0x4a7484aa6ea6e483, 0x5cb0a9dcbd41fbd4, 0x76f988da831153b5, 0x983e5152ee66dfab, 0xa831c66d2db43210, 0xb00327c898fb213f, 0xbf597fc7beef0ee4, 0xc6e00bf33da88fc2, 0xd5a79147930aa725, 0x06ca6351e003826f, 0x142929670a0e6e70, 0x27b70a8546d22ffc, 0x2e1b21385c26c926, 0x4d2c6dfc5ac42aed, 0x53380d139d95b3df, 0x650a73548baf63de, 0x766a0abb3c77b2a8, 0x81c2c92e47edaee6, 0x92722c851482353b, 0xa2bfe8a14cf10364, 0xa81a664bbc423001, 0xc24b8b70d0f89791, 0xc76c51a30654be30, 0xd192e819d6ef5218, 0xd69906245565a910, 0xf40e35855771202a, 0x106aa07032bbd1b8, 0x19a4c116b8d2d0c8, 0x1e376c085141ab53, 0x2748774cdf8eeb99, 0x34b0bcb5e19b48a8, 0x391c0cb3c5c95a63, 0x4ed8aa4ae3418acb, 0x5b9cca4f7763e373, 0x682e6ff3d6b2b8a3, 0x748f82ee5defb2fc, 0x78a5636f43172f60, 0x84c87814a1f0ab72, 0x8cc702081a6439ec, 0x90befffa23631e28, 0xa4506cebde82bde9, 0xbef9a3f7b2c67915, 0xc67178f2e372532b, 0xca273eceea26619c, 0xd186b8c721c0c207, 0xeada7dd6cde0eb1e, 0xf57d4f7fee6ed178, 0x06f067aa72176fba, 0x0a637dc5a2c898a6, 0x113f9804bef90dae, 0x1b710b35131c471b, 0x28db77f523047d84, 0x32caab7b40c72493, 0x3c9ebe0a15c9bebc, 0x431d67c49c100d4c, 0x4cc5d4becb3e42b6, 0x597f299cfc657e2a, 0x5fcb6fab3ad6faec, 0x6c44198c4a475817];
const H: [u64; 8] = [0x6a09e667f3bcc908, 0xbb67ae8584caa73b, 0x3c6ef372fe94f82b, 0xa54ff53a5f1d36f1, 0x510e527fade682d1, 0x9b05688c2b3e6c1f, 0x1f83d9abfb41bd6b, 0x5be0cd19137e2179];

fn run(c: &mut Arm64Context, w: u32) {
    assert!(execute(c, w).is_ok(), "{w:#x}");
}
/// `op rd, rn, rm`
fn three(c: &mut Arm64Context, op: u32, rd: u32, rn: u32, rm: u32) {
    run(c, op | rm << 16 | rn << 5 | rd);
}
fn words<const N: usize>(v: [u32; N]) -> u128 {
    v.iter().rev().fold(0, |o, &x| o << 32 | x as u128)
}
fn hex(v: u128) -> String {
    v.to_le_bytes().iter().map(|b| format!("{b:02x}")).collect()
}

#[test]
fn one_round_of_aes() {
    let from = |s: &str| u128::from_str_radix(s, 16).unwrap().swap_bytes();
    let mut c = Arm64Context::default();
    // FIPS 197, appendix B, round 1.
    c.set_q(0, from("193de3bea0f4e22b9ac68d2ae9f84808"));
    run(&mut c, 0x4e28_4820); // aese v0, v1
    assert_eq!(hex(c.q(0)), "d4bf5d30e0b452aeb84111f11e2798e5");
    run(&mut c, 0x4e28_6800); // aesmc v0, v0
    assert_eq!(hex(c.q(0)), "046681e5e0cb199a48f8d37a2806264c");
    run(&mut c, 0x4e28_7800); // aesimc v0, v0
    run(&mut c, 0x4e28_5820); // aesd v0, v1
    assert_eq!(hex(c.q(0)), "193de3bea0f4e22b9ac68d2ae9f84808");
}

/// "abc", padded to one block of 16 words.
fn message() -> [u32; 16] {
    let mut m = [0; 16];
    (m[0], m[15]) = (0x6162_6380, 24);
    m
}

#[test]
fn sha256_of_abc() {
    let mut c = Arm64Context::default();
    let h: [u32; 8] = std::array::from_fn(|i| (H[i] >> 32) as u32);
    let start = [words([h[0], h[1], h[2], h[3]]), words([h[4], h[5], h[6], h[7]])];
    (c.set_q(0, start[0]), c.set_q(1, start[1]));
    let m = message();
    (0..4).for_each(|i| c.set_q(4 + i, words([0, 1, 2, 3].map(|k| m[i as usize * 4 + k]))));
    for i in 0..16u32 {
        let w = |k: u32| 4 + (i + k) % 4;
        let add = |v: u128| super::build(4, 32, |l| super::lane(v, 32, l) + (K[(i * 4 + l) as usize] >> 32));
        let with_key = add(c.q(w(0)));
        c.set_q(2, with_key);
        run(&mut c, 0x5e28_2800 | w(1) << 5 | w(0)); // sha256su0
        three(&mut c, 0x5e00_6000, w(0), w(2), w(3)); // sha256su1
        let before = c.q(0);
        c.set_q(3, before);
        three(&mut c, 0x5e00_4000, 0, 1, 2); // sha256h
        three(&mut c, 0x5e00_5000, 1, 3, 2); // sha256h2
    }
    let out: String = (0..2).flat_map(|r| (0..4).map(move |l| (r, l))).map(|(r, l)| {
        format!("{:08x}", (super::lane(c.q(r), 32, l) as u32).wrapping_add(super::lane(start[r as usize], 32, l) as u32))
    }).collect();
    assert_eq!(out, "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
}

#[test]
fn sha1_of_abc() {
    let mut c = Arm64Context::default();
    let start = words([0x6745_2301, 0xefcd_ab89, 0x98ba_dcfe, 0x1032_5476]);
    const E: u32 = 0xc3d2_e1f0;
    (c.set_q(0, start), c.set_q(1, E as u128));
    let m = message();
    (0..4).for_each(|i| c.set_q(4 + i, words([0, 1, 2, 3].map(|k| m[i as usize * 4 + k]))));
    for i in 0..20u32 {
        let w = |k: u32| 4 + (i + k) % 4;
        let (op, k) = [(0x5e00_0000, 0x5a82_7999u64), (0x5e00_1000, 0x6ed9_eba1), (0x5e00_2000, 0x8f1b_bcdc), (0x5e00_1000, 0xca62_c1d6)][i as usize / 5];
        let v = c.q(w(0));
        c.set_q(2, super::build(4, 32, |l| super::lane(v, 32, l) + k));
        three(&mut c, 0x5e00_3000, w(0), w(1), w(2)); // sha1su0
        run(&mut c, 0x5e28_1800 | w(3) << 5 | w(0)); // sha1su1
        run(&mut c, 0x5e28_0803); // sha1h s3, s0
        three(&mut c, op, 0, 1, 2);
        let e = c.q(3);
        c.set_q(1, e);
    }
    let mut out: String = (0..4).map(|l| format!("{:08x}", (super::lane(c.q(0), 32, l) as u32).wrapping_add(super::lane(start, 32, l) as u32))).collect();
    out += &format!("{:08x}", (c.q(1) as u32).wrapping_add(E));
    assert_eq!(out, "a9993e364706816aba3e25717850c26c9cd0d89d");
}

#[test]
fn sha512_of_abc() {
    let mut c = Arm64Context::default();
    let pair = |a: u64, b: u64| (b as u128) << 64 | a as u128;
    let across = |a: u128, b: u128| a >> 64 | b << 64;
    let add = |a: u128, b: u128| super::build(2, 64, |l| super::lane(a, 64, l).wrapping_add(super::lane(b, 64, l)));
    let start: [u128; 4] = std::array::from_fn(|i| pair(H[2 * i], H[2 * i + 1]));
    let mut s = start;
    let mut w = [0u128; 8];
    (w[0], w[7]) = (0x6162_6380u128 << 32, pair(0, 24));
    for i in 0..40 {
        let k = |n: usize| (i + n) % 8;
        let v = add(w[k(0)], pair(K[2 * i], K[2 * i + 1]));
        let [ab, cd, ef, gh] = s;
        (c.set_q(0, add(across(v, v), gh)), c.set_q(1, across(ef, gh)), c.set_q(2, across(cd, ef)));
        three(&mut c, 0xce60_8000, 0, 1, 2); // sha512h
        let t = c.q(0);
        (c.set_q(1, cd), c.set_q(2, ab));
        three(&mut c, 0xce60_8400, 0, 1, 2); // sha512h2
        s = [c.q(0), ab, add(cd, t), ef];
        (c.set_q(3, w[k(0)]), c.set_q(4, w[k(1)]), c.set_q(5, w[k(7)]), c.set_q(6, across(w[k(4)], w[k(5)])));
        run(&mut c, 0xcec0_8000 | 4 << 5 | 3); // sha512su0
        three(&mut c, 0xce60_8800, 3, 5, 6); // sha512su1
        w[k(0)] = c.q(3);
    }
    let out: String = s.iter().zip(start).map(|(&a, b)| { let v = add(a, b); format!("{:016x}{:016x}", v as u64, (v >> 64) as u64) }).collect();
    assert_eq!(out, "ddaf35a193617abacc417349ae20413112e6fa4e89a97ea20a9eeee64b55d39a2192992a274fc1a836ba3c23a3feebbd454d4423643ce80e2a9ac94fa54ca49f");
}
