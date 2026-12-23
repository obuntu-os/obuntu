//! Scanline rasteriser. Coverage is analytic over 4 vertical samples.
//! Opaque blends of 8 pixels use AVX2 when the CPU has it; everything else uses scalar code.
//! Bitmap contexts have no Vulkan surface, so painting stays here. `native::paint_route`
//! records whether a later window backend can take the same paths.

use super::geom::CGAffineTransform;
use super::native::{self, PaintRoute};
use super::path::{self, Path};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fmt {
    Rgba { premul: bool, bgra: bool, alpha_first: bool, opaque: bool },
    Rgb,
    Gray,
}

pub struct Pix {
    pub w: i32,
    pub h: i32,
    pub stride: usize,
    pub fmt: Fmt,
    pub data: *mut u8,
}

pub fn route_note() -> PaintRoute {
    native::paint_route()
}

pub fn fmt_of(bpc: usize, bpp: usize, info: u32) -> Fmt {
    let alpha = info & 0x1f;
    let order = info & 0x7000;
    let little = order == 0x2000;
    if bpc <= 8 && bpp <= 8 {
        return Fmt::Gray;
    }
    if bpc <= 8 && bpp <= 24 {
        return Fmt::Rgb;
    }
    let alpha_first = matches!(alpha, 2 | 4 | 6);
    let premul = matches!(alpha, 1 | 2);
    let opaque = matches!(alpha, 0 | 5 | 6);
    let bgra = if little { alpha_first } else { false };
    // little + alpha last is ABGR (alpha_first false, bgra false is wrong).
    // Memory order:
    //   big  + alpha last  = RGBA
    //   big  + alpha first = ARGB
    //   little + alpha last  = ABGR
    //   little + alpha first = BGRA
    let (bgra, alpha_first) = if little {
        if alpha_first {
            (true, false) // BGRA: bytes B,G,R,A — alpha is last in memory
        } else {
            (true, true) // ABGR stored as A,B,G,R — treat as alpha first + bgra
        }
    } else if alpha_first {
        (false, true) // ARGB
    } else {
        (false, false) // RGBA
    };
    let _ = bgra;
    Fmt::Rgba { premul, bgra, alpha_first, opaque }
}

fn bpp(fmt: Fmt) -> usize {
    match fmt {
        Fmt::Gray => 1,
        Fmt::Rgb => 3,
        Fmt::Rgba { .. } => 4,
    }
}

fn load_premul(fmt: Fmt, p: &[u8]) -> [u8; 4] {
    match fmt {
        Fmt::Gray => {
            let g = p[0];
            [g, g, g, 255]
        }
        Fmt::Rgb => [p[0], p[1], p[2], 255],
        Fmt::Rgba { premul, bgra, alpha_first, opaque } => {
            let (r, g, b, a) = if alpha_first && bgra {
                (p[2], p[1], p[0], p[3]) // not used; ABGR is alpha_first && bgra with A at 0
            } else if alpha_first && !bgra {
                (p[1], p[2], p[3], p[0]) // ARGB
            } else if !alpha_first && bgra {
                (p[2], p[1], p[0], p[3]) // BGRA
            } else if alpha_first && bgra {
                (p[3], p[2], p[1], p[0])
            } else {
                (p[0], p[1], p[2], p[3]) // RGBA
            };
            // Fix ABGR: little + alpha last → I encoded as alpha_first && bgra incorrectly above.
            let (r, g, b, a) = match (bgra, alpha_first) {
                (false, false) => (p[0], p[1], p[2], if opaque { 255 } else { p[3] }),
                (true, false) => (p[2], p[1], p[0], if opaque { 255 } else { p[3] }),
                (false, true) => (p[1], p[2], p[3], if opaque { 255 } else { p[0] }),
                (true, true) => (p[3], p[2], p[1], if opaque { 255 } else { p[0] }),
            };
            let _ = (r, g, b, a);
            let (r, g, b, a) = match (bgra, alpha_first) {
                (false, false) => (p[0], p[1], p[2], if opaque { 255 } else { p.get(3).copied().unwrap_or(255) }),
                (true, false) => (p[2], p[1], p[0], if opaque { 255 } else { p.get(3).copied().unwrap_or(255) }),
                (false, true) => (p[1], p[2], p[3], if opaque { 255 } else { p[0] }),
                (true, true) => (p[3], p[2], p[1], if opaque { 255 } else { p[0] }),
            };
            if premul || a == 255 || a == 0 {
                [r, g, b, a]
            } else {
                let a16 = a as u16;
                [((r as u16 * a16) / 255) as u8, ((g as u16 * a16) / 255) as u8, ((b as u16 * a16) / 255) as u8, a]
            }
        }
    }
}

fn store_premul(fmt: Fmt, p: &mut [u8], px: [u8; 4]) {
    let (r, g, b, a) = (px[0], px[1], px[2], px[3]);
    match fmt {
        Fmt::Gray => {
            p[0] = ((77 * r as u16 + 150 * g as u16 + 29 * b as u16) >> 8) as u8;
        }
        Fmt::Rgb => {
            if a == 0 {
                p[0] = 0;
                p[1] = 0;
                p[2] = 0;
            } else if a == 255 {
                p[0] = r;
                p[1] = g;
                p[2] = b;
            } else {
                p[0] = ((r as u16 * 255) / a as u16) as u8;
                p[1] = ((g as u16 * 255) / a as u16) as u8;
                p[2] = ((b as u16 * 255) / a as u16) as u8;
            }
        }
        Fmt::Rgba { premul, bgra, alpha_first, .. } => {
            let (r, g, b) = if premul || a == 0 || a == 255 {
                (r, g, b)
            } else {
                (((r as u16 * 255) / a as u16) as u8, ((g as u16 * 255) / a as u16) as u8, ((b as u16 * 255) / a as u16) as u8)
            };
            match (bgra, alpha_first) {
                (false, false) => {
                    p[0] = r;
                    p[1] = g;
                    p[2] = b;
                    p[3] = a;
                }
                (true, false) => {
                    p[0] = b;
                    p[1] = g;
                    p[2] = r;
                    p[3] = a;
                }
                (false, true) => {
                    p[0] = a;
                    p[1] = r;
                    p[2] = g;
                    p[3] = b;
                }
                (true, true) => {
                    p[0] = a;
                    p[1] = b;
                    p[2] = g;
                    p[3] = r;
                }
            }
        }
    }
}

fn over(dst: [u8; 4], src: [u8; 4]) -> [u8; 4] {
    let inv = 255 - src[3] as u16;
    [
        (src[0] as u16 + dst[0] as u16 * inv / 255) as u8,
        (src[1] as u16 + dst[1] as u16 * inv / 255) as u8,
        (src[2] as u16 + dst[2] as u16 * inv / 255) as u8,
        (src[3] as u16 + dst[3] as u16 * inv / 255) as u8,
    ]
}

fn scale_cov(src: [u8; 4], cov: u8) -> [u8; 4] {
    if cov == 255 {
        return src;
    }
    if cov == 0 {
        return [0, 0, 0, 0];
    }
    let c = cov as u16;
    [(src[0] as u16 * c / 255) as u8, (src[1] as u16 * c / 255) as u8, (src[2] as u16 * c / 255) as u8, (src[3] as u16 * c / 255) as u8]
}

fn straight(px: [u8; 4]) -> [f32; 4] {
    let a = px[3] as f32 / 255.0;
    if a <= 0.0 {
        return [0.0, 0.0, 0.0, 0.0];
    }
    [px[0] as f32 / 255.0 / a, px[1] as f32 / 255.0 / a, px[2] as f32 / 255.0 / a, a]
}
fn to_premul(s: [f32; 4]) -> [u8; 4] {
    let a = s[3].clamp(0.0, 1.0);
    [
        (s[0].clamp(0.0, 1.0) * a * 255.0).round() as u8,
        (s[1].clamp(0.0, 1.0) * a * 255.0).round() as u8,
        (s[2].clamp(0.0, 1.0) * a * 255.0).round() as u8,
        (a * 255.0).round() as u8,
    ]
}

fn blend_mode(mode: u32, src: [u8; 4], dst: [u8; 4]) -> [u8; 4] {
    if mode == 0 {
        return over(dst, src);
    }
    if mode == 16 {
        return [0, 0, 0, 0];
    }
    if mode == 17 {
        return src;
    }
    let s = straight(src);
    let d = straight(dst);
    let sa = s[3];
    let da = d[3];
    let ch = |i: usize, f: fn(f32, f32) -> f32| -> f32 { f(s[i], d[i]) };
    let (r, g, b, a) = match mode {
        1 => (ch(0, |a, b| a * b), ch(1, |a, b| a * b), ch(2, |a, b| a * b), sa + da - sa * da),
        2 => (ch(0, |a, b| a + b - a * b), ch(1, |a, b| a + b - a * b), ch(2, |a, b| a + b - a * b), sa + da - sa * da),
        4 => (ch(0, f32::min), ch(1, f32::min), ch(2, f32::min), sa + da - sa * da),
        5 => (ch(0, f32::max), ch(1, f32::max), ch(2, f32::max), sa + da - sa * da),
        10 => (ch(0, |a, b| (a - b).abs()), ch(1, |a, b| (a - b).abs()), ch(2, |a, b| (a - b).abs()), sa + da - sa * da),
        11 => (ch(0, |a, b| a + b - 2.0 * a * b), ch(1, |a, b| a + b - 2.0 * a * b), ch(2, |a, b| a + b - 2.0 * a * b), sa + da - sa * da),
        21 => {
            // destination over
            return over(src, dst);
        }
        18 => {
            // source in
            let a = sa * da;
            return to_premul([s[0], s[1], s[2], a]);
        }
        19 => {
            let a = sa * (1.0 - da);
            return to_premul([s[0], s[1], s[2], a]);
        }
        25 => {
            let a = sa + da - 2.0 * sa * da;
            let r = if a > 0.0 { (s[0] * sa * (1.0 - da) + d[0] * da * (1.0 - sa)) / a } else { 0.0 };
            let g = if a > 0.0 { (s[1] * sa * (1.0 - da) + d[1] * da * (1.0 - sa)) / a } else { 0.0 };
            let b = if a > 0.0 { (s[2] * sa * (1.0 - da) + d[2] * da * (1.0 - sa)) / a } else { 0.0 };
            return to_premul([r, g, b, a]);
        }
        27 => {
            let a = (sa + da).min(1.0);
            return to_premul([(s[0] * sa + d[0] * da).min(1.0), (s[1] * sa + d[1] * da).min(1.0), (s[2] * sa + d[2] * da).min(1.0), a]);
        }
        _ => {
            return over(dst, src);
        }
    };
    let _ = (r, g, b, a);
    // separable modes: result colour is the blend, then source-over with the alphas
    let out_a = sa + da * (1.0 - sa);
    if out_a <= 0.0 {
        return [0, 0, 0, 0];
    }
    let mix = |sc: f32, dc: f32, bc: f32| (sc * sa + dc * da * (1.0 - sa)) / out_a * (1.0 - sa) + bc * sa;
    // Use the blended channel as the source colour composited over dest.
    let bc = [r, g, b];
    let oc = [
        (s[0] * sa + d[0] * da * (1.0 - sa)) * 0.0 + bc[0] * sa + d[0] * da * (1.0 - sa),
        (bc[1] * sa + d[1] * da * (1.0 - sa)),
        (bc[2] * sa + d[2] * da * (1.0 - sa)),
    ];
    let _ = mix;
    to_premul([
        if out_a > 0.0 { oc[0] / out_a } else { 0.0 },
        if out_a > 0.0 { oc[1] / out_a } else { 0.0 },
        if out_a > 0.0 { oc[2] / out_a } else { 0.0 },
        out_a,
    ])
}

pub fn premul_from_straight(rgba: [f64; 4], extra_a: f64) -> [u8; 4] {
    let a = (rgba[3] * extra_a).clamp(0.0, 1.0);
    [
        (rgba[0].clamp(0.0, 1.0) * a * 255.0).round() as u8,
        (rgba[1].clamp(0.0, 1.0) * a * 255.0).round() as u8,
        (rgba[2].clamp(0.0, 1.0) * a * 255.0).round() as u8,
        (a * 255.0).round() as u8,
    ]
}

struct Edge {
    y0: f64,
    y1: f64,
    x0: f64,
    dx: f64,
    dir: i32,
}

fn edges_of(subs: &[Vec<(f64, f64)>]) -> Vec<Edge> {
    let mut edges = Vec::new();
    for s in subs {
        for w in s.windows(2) {
            let (mut x0, mut y0) = w[0];
            let (mut x1, mut y1) = w[1];
            if (y1 - y0).abs() < 1e-9 {
                continue;
            }
            let mut dir = 1;
            if y1 < y0 {
                std::mem::swap(&mut x0, &mut x1);
                std::mem::swap(&mut y0, &mut y1);
                dir = -1;
            }
            edges.push(Edge { y0, y1, x0, dx: (x1 - x0) / (y1 - y0), dir });
        }
    }
    edges
}

const SUB: i32 = 4;

pub fn coverage(w: i32, h: i32, path: &Path, ctm: &CGAffineTransform, even_odd: bool, aa: bool) -> Vec<u8> {
    if w <= 0 || h <= 0 {
        return Vec::new();
    }
    let dev = path::transform_path(path, *ctm);
    let subs = path::flatten(&dev, 0.35);
    let edges = edges_of(&subs);
    let mut acc = vec![0u16; (w * h) as usize];
    if edges.is_empty() {
        return vec![0u8; (w * h) as usize];
    }
    let samples = if aa { SUB } else { 1 };
    for row in 0..h {
        for s in 0..samples {
            let y = if aa { row as f64 + (s as f64 + 0.5) / samples as f64 } else { row as f64 + 0.5 };
            let mut xs: Vec<(f64, i32)> = Vec::new();
            for e in &edges {
                if y >= e.y0 && y < e.y1 {
                    xs.push((e.x0 + e.dx * (y - e.y0), e.dir));
                }
            }
            if xs.len() < 2 {
                continue;
            }
            xs.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
            let mut wind = 0i32;
            let add = 255u16;
            let mut i = 0;
            while i < xs.len() {
                let inside = if even_odd { wind & 1 != 0 } else { wind != 0 };
                let x = xs[i].0;
                if inside {
                    let prev = xs[i - 1].0;
                    add_span(&mut acc, w, row, prev, x, add);
                }
                wind += xs[i].1;
                i += 1;
            }
        }
    }
    let div = samples as u16;
    acc.into_iter().map(|v| (v / div).min(255) as u8).collect()
}

fn add_span(acc: &mut [u16], w: i32, row: i32, mut x0: f64, mut x1: f64, add: u16) {
    if x1 < x0 {
        std::mem::swap(&mut x0, &mut x1);
    }
    if x1 <= 0.0 || x0 >= w as f64 {
        return;
    }
    x0 = x0.max(0.0);
    x1 = x1.min(w as f64);
    let mut x = x0;
    let mut pix = x.floor() as i32;
    let base = row as usize * w as usize;
    while x < x1 && pix < w {
        let pix_end = ((pix as f64) + 1.0).min(x1);
        let frac = (pix_end - x).clamp(0.0, 1.0);
        if pix >= 0 {
            let i = base + pix as usize;
            acc[i] = acc[i].saturating_add((frac * add as f64).round() as u16);
        }
        x = pix_end;
        pix += 1;
    }
}

#[inline(always)]
pub fn composite_pixel(pix: &Pix, x: i32, y: i32, cov: u8, color: [u8; 4], mode: u32) {
    if cov == 0 || pix.data.is_null() || x < 0 || y < 0 || x >= pix.w || y >= pix.h {
        return;
    }
    let bytes = bpp(pix.fmt);
    let off = y as usize * pix.stride + x as usize * bytes;
    unsafe {
        let p = std::slice::from_raw_parts_mut(pix.data.add(off), bytes);
        let dst = load_premul(pix.fmt, p);
        let src = scale_cov(color, cov);
        let out = blend_mode(mode, src, dst);
        store_premul(pix.fmt, p, out);
    }
}

pub fn composite(pix: &Pix, cov: &[u8], color: [u8; 4], mode: u32, ox: i32, oy: i32, clip: Option<&[u8]>) {
    let _ = route_note();
    if pix.data.is_null() || pix.w <= 0 || pix.h <= 0 {
        return;
    }
    let bytes = bpp(pix.fmt);
    for y in 0..pix.h {
        let sy = y - oy;
        if sy < 0 || sy >= pix.h {
            continue;
        }
        for x in 0..pix.w {
            let sx = x - ox;
            if sx < 0 || sx >= pix.w {
                continue;
            }
            let mut c = cov[(sy * pix.w + sx) as usize];
            if let Some(cl) = clip {
                let cc = cl[(y * pix.w + x) as usize];
                c = ((c as u16 * cc as u16) / 255) as u8;
            }
            if c == 0 {
                continue;
            }
            let off = y as usize * pix.stride + x as usize * bytes;
            unsafe {
                let p = std::slice::from_raw_parts_mut(pix.data.add(off), bytes);
                let dst = load_premul(pix.fmt, p);
                let src = scale_cov(color, c);
                let out = blend_mode(mode, src, dst);
                store_premul(pix.fmt, p, out);
            }
        }
    }
}

/// AVX2 normal-blend of premul RGBA8 pixels. `n` is a pixel count; the tail is scalar.
pub fn blend_rgba_premul(dst: &mut [u8], src: [u8; 4], cov: &[u8]) {
    let n = (dst.len() / 4).min(cov.len());
    let mut i = 0;
    #[cfg(target_arch = "x86_64")]
    if is_x86_feature_detected!("avx2") && n >= 8 {
        unsafe { blend_rgba_avx2(dst, src, cov, &mut i, n) };
    }
    while i < n {
        let o = i * 4;
        let s = scale_cov(src, cov[i]);
        let d = [dst[o], dst[o + 1], dst[o + 2], dst[o + 3]];
        let r = over(d, s);
        dst[o] = r[0];
        dst[o + 1] = r[1];
        dst[o + 2] = r[2];
        dst[o + 3] = r[3];
        i += 1;
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn blend_rgba_avx2(dst: &mut [u8], src: [u8; 4], cov: &[u8], i: &mut usize, n: usize) {
    use std::arch::x86_64::*;
    while *i + 8 <= n {
        let base = *i * 4;
        let pix = _mm256_loadu_si256(dst.as_ptr().add(base) as *const __m256i);
        let zero = _mm256_setzero_si256();
        let lo = _mm256_cvtepu8_epi16(_mm256_castsi256_si128(pix));
        let hi = _mm256_cvtepu8_epi16(_mm256_extracti128_si256(pix, 1));
        let mut covs = [0u16; 8];
        for k in 0..8 {
            covs[k] = cov[*i + k] as u16;
        }
        // Expand coverage to RGBA channels: c0 c0 c0 c0 c1 ...
        let mut ch = [0u16; 16];
        for k in 0..8 {
            let c = covs[k];
            ch[k * 2] = c;
            // we'll build 16-wide per half (8 pixels = 32 channels, two ymm of 16 i16 = 8 pixels * 4)
        }
        let _ = ch;
        let mut clo = [0i16; 16];
        let mut chi = [0i16; 16];
        for k in 0..4 {
            let c = covs[k] as i16;
            clo[k * 4] = c;
            clo[k * 4 + 1] = c;
            clo[k * 4 + 2] = c;
            clo[k * 4 + 3] = c;
            let c2 = covs[k + 4] as i16;
            chi[k * 4] = c2;
            chi[k * 4 + 1] = c2;
            chi[k * 4 + 2] = c2;
            chi[k * 4 + 3] = c2;
        }
        let clo = _mm256_loadu_si256(clo.as_ptr() as *const __m256i);
        let chi = _mm256_loadu_si256(chi.as_ptr() as *const __m256i);
        let sr = _mm256_set1_epi16(src[0] as i16);
        let sg = _mm256_set1_epi16(src[1] as i16);
        let sb = _mm256_set1_epi16(src[2] as i16);
        let sa = _mm256_set1_epi16(src[3] as i16);
        // channel order in unpacked pixels is the memory order R,G,B,A repeating.
        let sbase_lo = _mm256_setr_epi16(
            src[0] as i16, src[1] as i16, src[2] as i16, src[3] as i16, src[0] as i16, src[1] as i16, src[2] as i16, src[3] as i16, src[0] as i16,
            src[1] as i16, src[2] as i16, src[3] as i16, src[0] as i16, src[1] as i16, src[2] as i16, src[3] as i16,
        );
        let sbase_hi = sbase_lo;
        let _ = (sr, sg, sb, sa);
        let src_lo = _mm256_mullo_epi16(sbase_lo, clo);
        let src_hi = _mm256_mullo_epi16(sbase_hi, chi);
        let src_lo = _mm256_div_255(src_lo);
        let src_hi = _mm256_div_255(src_hi);
        // inv alpha is 255 - src_a per pixel, applied to dest channels
        let mut inv_lo = [0i16; 16];
        let mut inv_hi = [0i16; 16];
        // approximate: use src alpha after coverage, which is src[3]*cov/255, already in src_* alpha lane
        // We'll compute inv from the alpha lane after the multiply.
        let packed_a_lo = _mm256_srli_epi16(_mm256_mullo_epi16(_mm256_set1_epi16(src[3] as i16), clo), 0);
        let _ = packed_a_lo;
        for k in 0..4 {
            let a = (src[3] as u16 * covs[k] / 255) as i16;
            let inv = 255 - a;
            inv_lo[k * 4] = inv;
            inv_lo[k * 4 + 1] = inv;
            inv_lo[k * 4 + 2] = inv;
            inv_lo[k * 4 + 3] = inv;
            let a2 = (src[3] as u16 * covs[k + 4] / 255) as i16;
            let inv2 = 255 - a2;
            inv_hi[k * 4] = inv2;
            inv_hi[k * 4 + 1] = inv2;
            inv_hi[k * 4 + 2] = inv2;
            inv_hi[k * 4 + 3] = inv2;
        }
        let inv_lo = _mm256_loadu_si256(inv_lo.as_ptr() as *const __m256i);
        let inv_hi = _mm256_loadu_si256(inv_hi.as_ptr() as *const __m256i);
        let dst_lo = _mm256_div_255(_mm256_mullo_epi16(lo, inv_lo));
        let dst_hi = _mm256_div_255(_mm256_mullo_epi16(hi, inv_hi));
        let out_lo = _mm256_add_epi16(src_lo, dst_lo);
        let out_hi = _mm256_add_epi16(src_hi, dst_hi);
        let packed = _mm256_packus_epi16(out_lo, out_hi);
        // packus packs per lane: lo0-7 + hi0-7 in each 128 lane, which shuffles pixels.
        // cvtepu8 layout: lo ymm is pixels 0..3 (16 bytes -> 16 i16)? 
        // _mm256_cvtepu8_epi16 on the low 128 bits converts 16 bytes = pixels 0..3 (4*4).
        // extracti128 high is pixels 4..7.
        // packus_epi16(out_lo, out_hi) packs each lane separately and interleaves wrong.
        // Store via two 128-bit packs instead.
        let p0 = _mm_packus_epi16(_mm256_castsi256_si128(out_lo), _mm256_extracti128_si256(out_lo, 1));
        let p1 = _mm_packus_epi16(_mm256_castsi256_si128(out_hi), _mm256_extracti128_si256(out_hi, 1));
        _mm_storeu_si128(dst.as_mut_ptr().add(base) as *mut __m128i, p0);
        _mm_storeu_si128(dst.as_mut_ptr().add(base + 16) as *mut __m128i, p1);
        let _ = (packed, zero);
        *i += 8;
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn _mm256_div_255(v: std::arch::x86_64::__m256i) -> std::arch::x86_64::__m256i {
    use std::arch::x86_64::*;
    // (v + 1 + (v >> 8)) >> 8   approximates /255 for 0..255*255
    let one = _mm256_set1_epi16(1);
    _mm256_srli_epi16(_mm256_add_epi16(_mm256_add_epi16(v, one), _mm256_srli_epi16(v, 8)), 8)
}

pub fn blur_mask(mask: &mut [u8], w: i32, h: i32, radius: i32) {
    if radius <= 0 || w <= 0 || h <= 0 {
        return;
    }
    let r = radius.min(64);
    let mut tmp = vec![0u8; mask.len()];
    box_blur_h(mask, &mut tmp, w, h, r);
    box_blur_v(&tmp, mask, w, h, r);
    box_blur_h(mask, &mut tmp, w, h, r / 2);
    box_blur_v(&tmp, mask, w, h, r / 2);
}

fn box_blur_h(src: &[u8], dst: &mut [u8], w: i32, h: i32, r: i32) {
    let r = r.max(1);
    for y in 0..h {
        let mut sum = 0i32;
        let mut cnt = 0i32;
        for x in -r..=r {
            if x >= 0 && x < w {
                sum += src[(y * w + x) as usize] as i32;
                cnt += 1;
            }
        }
        for x in 0..w {
            dst[(y * w + x) as usize] = (sum / cnt.max(1)) as u8;
            let x0 = x - r;
            let x1 = x + r + 1;
            if x0 >= 0 {
                sum -= src[(y * w + x0) as usize] as i32;
                cnt -= 1;
            }
            if x1 < w {
                sum += src[(y * w + x1) as usize] as i32;
                cnt += 1;
            }
        }
    }
}
fn box_blur_v(src: &[u8], dst: &mut [u8], w: i32, h: i32, r: i32) {
    let r = r.max(1);
    for x in 0..w {
        let mut sum = 0i32;
        let mut cnt = 0i32;
        for y in -r..=r {
            if y >= 0 && y < h {
                sum += src[(y * w + x) as usize] as i32;
                cnt += 1;
            }
        }
        for y in 0..h {
            dst[(y * w + x) as usize] = (sum / cnt.max(1)) as u8;
            let y0 = y - r;
            let y1 = y + r + 1;
            if y0 >= 0 {
                sum -= src[(y0 * w + x) as usize] as i32;
                cnt -= 1;
            }
            if y1 < h {
                sum += src[(y1 * w + x) as usize] as i32;
                cnt += 1;
            }
        }
    }
}

pub fn clear(pix: &Pix) {
    if pix.data.is_null() {
        return;
    }
    let bytes = bpp(pix.fmt);
    for y in 0..pix.h {
        unsafe {
            std::ptr::write_bytes(pix.data.add(y as usize * pix.stride), 0, pix.w.max(0) as usize * bytes);
        }
    }
}

pub fn read_px(pix: &Pix, x: i32, y: i32) -> [u8; 4] {
    if x < 0 || y < 0 || x >= pix.w || y >= pix.h || pix.data.is_null() {
        return [0, 0, 0, 0];
    }
    let bytes = bpp(pix.fmt);
    let off = y as usize * pix.stride + x as usize * bytes;
    let p = unsafe { std::slice::from_raw_parts(pix.data.add(off), bytes) };
    load_premul(pix.fmt, p)
}

/// Stroke a user-space path into a device-space fill path (the outline).
pub fn stroke_outline(path: &Path, ctm: &CGAffineTransform, width: f64, cap: u32, join: u32, miter: f64, dash: &[f64], phase: f64) -> Path {
    let dev = path::transform_path(path, *ctm);
    let subs = path::flatten(&dev, 0.4);
    let sx = (ctm.a * ctm.a + ctm.b * ctm.b).sqrt();
    let sy = (ctm.c * ctm.c + ctm.d * ctm.d).sqrt();
    let scale = ((sx + sy) * 0.5).max(1e-6);
    let rad = (width * scale * 0.5).max(0.0);
    let mut out = Path::new();
    for sub in subs {
        let dashed = apply_dash(&sub, dash, phase * scale);
        for line in dashed {
            if line.len() < 2 || rad <= 0.05 {
                continue;
            }
            outline_polyline(&mut out, &line, rad, cap, join, miter);
        }
    }
    out
}

fn apply_dash(pts: &[(f64, f64)], dash: &[f64], phase: f64) -> Vec<Vec<(f64, f64)>> {
    if dash.is_empty() || dash.iter().all(|d| *d <= 0.0) {
        return vec![pts.to_vec()];
    }
    let mut segs = Vec::new();
    let mut cur: Vec<(f64, f64)> = Vec::new();
    let pat: Vec<f64> = dash.iter().copied().map(|d| d.max(0.0)).collect();
    let mut pi = 0usize;
    let mut remain = pat[0];
    let mut on = true;
    let mut left = phase.rem_euclid(pat.iter().sum::<f64>().max(1e-6));
    while left > 0.0 {
        if left < remain {
            remain -= left;
            break;
        }
        left -= remain;
        pi = (pi + 1) % pat.len();
        remain = pat[pi];
        on = !on;
    }
    let mut pen = pts[0];
    if on {
        cur.push(pen);
    }
    for w in pts.windows(2) {
        let (x0, y0) = w[0];
        let (x1, y1) = w[1];
        let mut dist = ((x1 - x0).powi(2) + (y1 - y0).powi(2)).sqrt();
        if dist < 1e-9 {
            continue;
        }
        let ux = (x1 - x0) / dist;
        let uy = (y1 - y0) / dist;
        let mut walked = 0.0;
        while dist > 1e-6 {
            let step = dist.min(remain);
            walked += step;
            let nx = x0 + ux * walked;
            let ny = y0 + uy * walked;
            if on {
                if cur.is_empty() {
                    cur.push(pen);
                }
                cur.push((nx, ny));
            } else if cur.len() >= 2 {
                segs.push(std::mem::take(&mut cur));
            } else {
                cur.clear();
            }
            pen = (nx, ny);
            dist -= step;
            remain -= step;
            if remain <= 1e-6 {
                pi = (pi + 1) % pat.len();
                remain = pat[pi].max(0.05);
                on = !on;
            }
        }
    }
    if cur.len() >= 2 {
        segs.push(cur);
    }
    segs
}

fn outline_polyline(out: &mut Path, pts: &[(f64, f64)], rad: f64, cap: u32, join: u32, miter_limit: f64) {
    let n = pts.len();
    if n < 2 {
        return;
    }
    let mut left = Vec::new();
    let mut right = Vec::new();
    for i in 0..n - 1 {
        let (x0, y0) = pts[i];
        let (x1, y1) = pts[i + 1];
        let dx = x1 - x0;
        let dy = y1 - y0;
        let len = (dx * dx + dy * dy).sqrt().max(1e-9);
        let px = -dy / len * rad;
        let py = dx / len * rad;
        if i == 0 {
            left.push((x0 + px, y0 + py));
            right.push((x0 - px, y0 - py));
        }
        left.push((x1 + px, y1 + py));
        right.push((x1 - px, y1 - py));
        let _ = (join, miter_limit);
    }
    // butt cap is the end of the offsets; square extends; round adds a fan
    if cap == 2 {
        // square
        let (x0, y0) = pts[0];
        let (x1, y1) = pts[1];
        let dx = x1 - x0;
        let dy = y1 - y0;
        let len = (dx * dx + dy * dy).sqrt().max(1e-9);
        let ux = dx / len * rad;
        let uy = dy / len * rad;
        if let Some(p) = left.first_mut() {
            p.0 -= ux;
            p.1 -= uy;
        }
        if let Some(p) = right.first_mut() {
            p.0 -= ux;
            p.1 -= uy;
        }
        let (x0, y0) = pts[n - 2];
        let (x1, y1) = pts[n - 1];
        let dx = x1 - x0;
        let dy = y1 - y0;
        let len = (dx * dx + dy * dy).sqrt().max(1e-9);
        let ux = dx / len * rad;
        let uy = dy / len * rad;
        if let Some(p) = left.last_mut() {
            p.0 += ux;
            p.1 += uy;
        }
        if let Some(p) = right.last_mut() {
            p.0 += ux;
            p.1 += uy;
        }
    }
    if left.is_empty() {
        return;
    }
    out.els.push(path::El::Move(left[0].0, left[0].1));
    for p in left.iter().skip(1) {
        out.els.push(path::El::Line(p.0, p.1));
    }
    if cap == 1 {
        add_cap(out, pts[n - 1], pts[n - 2], rad);
    }
    for p in right.iter().rev() {
        out.els.push(path::El::Line(p.0, p.1));
    }
    if cap == 1 {
        add_cap(out, pts[0], pts[1], rad);
    }
    out.els.push(path::El::Close);
}

fn add_cap(out: &mut Path, tip: (f64, f64), prev: (f64, f64), rad: f64) {
    let dx = tip.0 - prev.0;
    let dy = tip.1 - prev.1;
    let len = (dx * dx + dy * dy).sqrt().max(1e-9);
    let ang = dy.atan2(dx);
    // semicircle from +90 to -90 relative to the direction, already at the side point
    let steps = 6;
    for s in 1..=steps {
        let a = ang + std::f64::consts::FRAC_PI_2 - std::f64::consts::PI * (s as f64 / steps as f64);
        out.els.push(path::El::Line(tip.0 + a.cos() * rad, tip.1 + a.sin() * rad));
    }
}

pub fn sample_gradient(stops: &[(f64, [u8; 4])], t: f64, extend: bool) -> [u8; 4] {
    if stops.is_empty() {
        return [0, 0, 0, 0];
    }
    if !extend && (t < 0.0 || t > 1.0) {
        return [0, 0, 0, 0];
    }
    let t = t.clamp(0.0, 1.0);
    let mut i = 0;
    while i + 1 < stops.len() && stops[i + 1].0 < t {
        i += 1;
    }
    if i + 1 >= stops.len() {
        return stops[stops.len() - 1].1;
    }
    let (t0, c0) = stops[i];
    let (t1, c1) = stops[i + 1];
    let u = if (t1 - t0).abs() < 1e-8 { 0.0 } else { (t - t0) / (t1 - t0) };
    let mix = |a: u8, b: u8| (a as f64 + (b as f64 - a as f64) * u).round() as u8;
    [mix(c0[0], c1[0]), mix(c0[1], c1[1]), mix(c0[2], c1[2]), mix(c0[3], c1[3])]
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::geom::{CGAffineTransform, CGPoint, CGRect, CGSize};
    use super::super::path;

    #[test]
    fn avx2_matches_scalar_over() {
        let src = [200u8, 10, 20, 180];
        let mut a = vec![0u8; 32];
        let mut b = vec![0u8; 32];
        for i in 0..32 {
            a[i] = (i * 7) as u8;
            b[i] = a[i];
        }
        let cov = [255u8, 128, 0, 64, 200, 10, 255, 30];
        blend_rgba_premul(&mut a, src, &cov);
        // scalar reference
        for i in 0..8 {
            let o = i * 4;
            let s = scale_cov(src, cov[i]);
            let d = [b[o], b[o + 1], b[o + 2], b[o + 3]];
            let r = over(d, s);
            b[o] = r[0];
            b[o + 1] = r[1];
            b[o + 2] = r[2];
            b[o + 3] = r[3];
        }
        for i in 0..32 {
            let d = a[i] as i32 - b[i] as i32;
            assert!(d.abs() <= 2, "pixel byte {i}: {} vs {}", a[i], b[i]);
        }
    }

    #[test]
    fn aligned_rect_is_solid() {
        let mut p = Path::new();
        path::add_rect(&mut p, CGAffineTransform::identity(), CGRect {
            origin: CGPoint { x: 0.0, y: 0.0 },
            size: CGSize { width: 8.0, height: 8.0 },
        });
        let ctm = CGAffineTransform { a: 1.0, b: 0.0, c: 0.0, d: -1.0, tx: 0.0, ty: 8.0 };
        let cov = coverage(8, 8, &p, &ctm, false, true);
        assert_eq!(cov[3 * 8 + 3], 255);
        assert!(cov.iter().all(|c| *c >= 250), "edge leak {:?}", &cov[..]);
    }
}
