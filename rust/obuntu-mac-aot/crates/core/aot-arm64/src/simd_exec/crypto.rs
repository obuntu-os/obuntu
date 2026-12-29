//! AES, SHA-1, SHA-2 and SHA-3 steps.

use super::{bits, build, lane, Done, Illegal};
use crate::context::Arm64Context;

const fn times(mut a: u8, mut b: u8) -> u8 {
    let mut out = 0;
    while b != 0 {
        if b & 1 != 0 {
            out ^= a;
        }
        a = a << 1 ^ if a & 0x80 != 0 { 0x1b } else { 0 };
        b >>= 1;
    }
    out
}

/// AES's substitution and its inverse, from their definition.
const BOXES: ([u8; 256], [u8; 256]) = {
    let (mut forward, mut back) = ([0u8; 256], [0u8; 256]);
    let mut i = 0;
    while i < 256 {
        // The inverse of a in this field is a to the power 254.
        let a = i as u8;
        let (mut inverse, mut n) = (1u8, 0);
        while n < 254 {
            inverse = times(inverse, a);
            n += 1;
        }
        let s = inverse ^ inverse.rotate_left(1) ^ inverse.rotate_left(2) ^ inverse.rotate_left(3) ^ inverse.rotate_left(4) ^ 0x63;
        forward[i] = s;
        back[s as usize] = a;
        i += 1;
    }
    (forward, back)
};

fn mix(v: u128, by: [u8; 4]) -> u128 {
    let b = v.to_le_bytes();
    u128::from_le_bytes(std::array::from_fn(|i| {
        let (column, row) = (i & !3, i & 3);
        (0..4).fold(0, |out, k| out ^ times(b[column + k], by[(k + 4 - row) & 3]))
    }))
}

fn words(v: u128) -> [u32; 4] {
    std::array::from_fn(|i| (v >> (32 * i)) as u32)
}
fn from_words(v: [u32; 4]) -> u128 {
    v.iter().rev().fold(0, |out, &x| out << 32 | x as u128)
}
fn choose(x: u32, y: u32, z: u32) -> u32 {
    (y ^ z) & x ^ z
}
fn majority(x: u32, y: u32, z: u32) -> u32 {
    x & y | (x | y) & z
}

/// Four rounds of SHA-256.
fn sha256(mut x: [u32; 4], mut y: [u32; 4], w: [u32; 4]) -> ([u32; 4], [u32; 4]) {
    for w in w {
        let big1 = y[0].rotate_right(6) ^ y[0].rotate_right(11) ^ y[0].rotate_right(25);
        let big0 = x[0].rotate_right(2) ^ x[0].rotate_right(13) ^ x[0].rotate_right(22);
        let t = y[3].wrapping_add(big1).wrapping_add(choose(y[0], y[1], y[2])).wrapping_add(w);
        let first = t.wrapping_add(big0).wrapping_add(majority(x[0], x[1], x[2]));
        let fifth = t.wrapping_add(x[3]);
        x = [first, x[0], x[1], x[2]];
        y = [fifth, y[0], y[1], y[2]];
    }
    (x, y)
}

pub(super) fn run(c: &mut Arm64Context, w: u32) -> Done {
    let (rd, rn, rm, ra) = (bits(w, 0, 5), bits(w, 5, 5), bits(w, 16, 5), bits(w, 10, 5));
    let (n, m, d) = (c.q(rn), c.q(rm), c.q(rd));
    let out = if w >> 24 == 0xce {
        let (nl, nh, ml, mh) = (n as u64, (n >> 64) as u64, m as u64, (m >> 64) as u64);
        let (dl, dh) = (d as u64, (d >> 64) as u64);
        let pair = |low: u64, high: u64| (high as u128) << 64 | low as u128;
        let turn = |v: u64, a, b, c| v.rotate_right(a) ^ v.rotate_right(b) ^ v.rotate_right(c);
        match bits(w, 21, 3) {
            0 if bits(w, 15, 1) == 0 => n ^ m ^ c.q(ra),
            1 if bits(w, 15, 1) == 0 => n ^ m & !c.q(ra),
            3 => match bits(w, 10, 6) {
                0x20 => {
                    let high = (mh & nl ^ !mh & nh).wrapping_add(turn(mh, 14, 18, 41)).wrapping_add(dh);
                    let t = high.wrapping_add(ml);
                    pair((t & mh ^ !t & nl).wrapping_add(turn(t, 14, 18, 41)).wrapping_add(dl), high)
                }
                0x21 => {
                    let high = (nl & mh ^ nl & ml ^ mh & ml).wrapping_add(turn(ml, 28, 34, 39)).wrapping_add(dh);
                    pair((high & ml ^ high & mh ^ mh & ml).wrapping_add(turn(high, 28, 34, 39)).wrapping_add(dl), high)
                }
                0x22 => {
                    let small = |v: u64| v.rotate_right(19) ^ v.rotate_right(61) ^ v >> 6;
                    pair(dl.wrapping_add(small(nl)).wrapping_add(ml), dh.wrapping_add(small(nh)).wrapping_add(mh))
                }
                0x23 => pair(nl ^ ml.rotate_left(1), nh ^ mh.rotate_left(1)),
                _ => return Err(Illegal),
            },
            4 => {
                let by = bits(w, 10, 6);
                pair((nl ^ ml).rotate_right(by), (nh ^ mh).rotate_right(by))
            }
            6 if w & 0x001f_fc00 == 0x8000 => {
                let small = |v: u64| v.rotate_right(1) ^ v.rotate_right(8) ^ v >> 7;
                pair(dl.wrapping_add(small(dh)), dh.wrapping_add(small(nl)))
            }
            _ => return Err(Illegal),
        }
    } else if w >> 24 == 0x4e {
        match bits(w, 12, 5) {
            4 | 5 => {
                let decrypt = bits(w, 12, 1) != 0;
                let b = (d ^ n).to_le_bytes();
                let substitution = if decrypt { &BOXES.1 } else { &BOXES.0 };
                // Row r moves r columns.
                let from = |i: usize| (i + if decrypt { 16 - 4 * (i & 3) } else { 4 * (i & 3) }) & 15;
                u128::from_le_bytes(std::array::from_fn(|i| substitution[b[from(i)] as usize]))
            }
            6 => mix(n, [2, 3, 1, 1]),
            7 => mix(n, [14, 11, 13, 9]),
            _ => return Err(Illegal),
        }
    } else if w & 0x003e_0c00 == 0x0028_0800 {
        match bits(w, 12, 5) {
            0 => (n as u32).rotate_left(30) as u128,
            1 => {
                let t = words(d ^ n >> 32);
                let mut out = t.map(|v| v.rotate_left(1));
                out[3] ^= t[0].rotate_left(2);
                from_words(out)
            }
            2 => build(4, 32, |i| {
                let next = if i < 3 { lane(d, 32, i + 1) } else { lane(n, 32, 0) } as u32;
                let small = next.rotate_right(7) ^ next.rotate_right(18) ^ next >> 3;
                small.wrapping_add(lane(d, 32, i) as u32) as u64
            }),
            _ => return Err(Illegal),
        }
    } else {
        match bits(w, 12, 3) {
            op @ 0..=2 => {
                let mut x = words(d);
                let mut y = n as u32;
                for w in words(m) {
                    let f = match op {
                        0 => choose(x[1], x[2], x[3]),
                        1 => x[1] ^ x[2] ^ x[3],
                        _ => majority(x[1], x[2], x[3]),
                    };
                    let first = y.wrapping_add(x[0].rotate_left(5)).wrapping_add(f).wrapping_add(w);
                    y = x[3];
                    x = [first, x[0], x[1].rotate_left(30), x[2]];
                }
                from_words(x)
            }
            3 => (n << 64 | d >> 64) ^ d ^ m,
            4 => from_words(sha256(words(d), words(n), words(m)).0),
            5 => from_words(sha256(words(n), words(d), words(m)).1),
            6 => {
                let (n, m, d) = (words(n), words(m), words(d));
                let before = [n[1], n[2], n[3], m[0]];
                let mut out = [0u32; 4];
                for i in 0..4 {
                    let last = if i < 2 { m[i + 2] } else { out[i - 2] };
                    let small = last.rotate_right(17) ^ last.rotate_right(19) ^ last >> 10;
                    out[i] = small.wrapping_add(d[i]).wrapping_add(before[i]);
                }
                from_words(out)
            }
            _ => return Err(Illegal),
        }
    };
    c.set_q(rd, out);
    Ok(())
}
