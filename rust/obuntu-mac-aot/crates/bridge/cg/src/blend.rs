//! What pixels do to each other: `CGBlendMode`s, blurring, and reading images between pixels.

use crate::types::CGImage;

type Color = [f32; 4];

fn luminance(c: [f32; 3]) -> f32 {
    0.3 * c[0] + 0.59 * c[1] + 0.11 * c[2]
}
/// `c` with luminance `l`, brought back into range without changing its hue.
fn with_luminance(c: [f32; 3], l: f32) -> [f32; 3] {
    let d = l - luminance(c);
    let c = c.map(|v| v + d);
    let (low, high) = (c[0].min(c[1]).min(c[2]), c[0].max(c[1]).max(c[2]));
    if low < 0.0 {
        c.map(|v| l + (v - l) * l / (l - low))
    } else if high > 1.0 {
        c.map(|v| l + (v - l) * (1.0 - l) / (high - l))
    } else {
        c
    }
}
fn saturation(c: [f32; 3]) -> f32 {
    c[0].max(c[1]).max(c[2]) - c[0].min(c[1]).min(c[2])
}
fn with_saturation(c: [f32; 3], s: f32) -> [f32; 3] {
    let (low, range) = (c[0].min(c[1]).min(c[2]), saturation(c));
    if range <= 0.0 { [0.0; 3] } else { c.map(|v| (v - low) / range * s) }
}

/// One channel of the modes that treat channels apart: `s` over `d`.
fn channel(mode: i32, s: f32, d: f32) -> f32 {
    match mode {
        1 => s * d,
        2 => s + d - s * d,
        3 => channel(8, d, s),
        4 => s.min(d),
        5 => s.max(d),
        6 => if d <= 0.0 { 0.0 } else if s >= 1.0 { 1.0 } else { (d / (1.0 - s)).min(1.0) },
        7 => if d >= 1.0 { 1.0 } else if s <= 0.0 { 0.0 } else { 1.0 - ((1.0 - d) / s).min(1.0) },
        8 => if s <= 0.5 { 2.0 * s * d } else { channel(2, 2.0 * s - 1.0, d) },
        9 => {
            // Soft light.
            if s <= 0.5 {
                d - (1.0 - 2.0 * s) * d * (1.0 - d)
            } else {
                let g = if d <= 0.25 { ((16.0 * d - 12.0) * d + 4.0) * d } else { d.sqrt() };
                d + (2.0 * s - 1.0) * (g - d)
            }
        }
        10 => (s - d).abs(),
        11 => s + d - 2.0 * s * d,
        _ => s,
    }
}

/// Puts `s` on `d` as `CGBlendMode` `mode` says; both are colours times their opacity.
pub fn blend(mode: i32, s: Color, d: Color) -> Color {
    let (sa, da) = (s[3], d[3]);
    // Modes from 16 on say how much of each is kept.
    let keep = |fs: f32, fd: f32| -> Color { std::array::from_fn(|i| s[i] * fs + d[i] * fd) };
    match mode {
        0 => keep(1.0, 1.0 - sa),
        16 => [0.0; 4],
        17 => s,
        18 => keep(da, 0.0),
        19 => keep(1.0 - da, 0.0),
        20 => keep(da, 1.0 - sa),
        21 => keep(1.0 - da, 1.0),
        22 => keep(0.0, sa),
        23 => keep(0.0, 1.0 - sa),
        24 => keep(1.0 - da, sa),
        25 => keep(1.0 - da, 1.0 - sa),
        26 => {
            // Plus darker: the darknesses add up.
            let a = (sa + da).min(1.0);
            let c = |i: usize| (a - ((sa - s[i]) + (da - d[i]))).max(0.0);
            [c(0), c(1), c(2), a]
        }
        27 => std::array::from_fn(|i| (s[i] + d[i]).min(1.0)),
        _ => {
            let own = |c: Color| if c[3] > 0.0 { [c[0] / c[3], c[1] / c[3], c[2] / c[3]] } else { [0.0; 3] };
            let (cs, cd) = (own(s), own(d));
            let mixed = match mode {
                12 => with_luminance(with_saturation(cs, saturation(cd)), luminance(cd)),
                13 => with_luminance(with_saturation(cd, saturation(cs)), luminance(cd)),
                14 => with_luminance(cs, luminance(cd)),
                15 => with_luminance(cd, luminance(cs)),
                _ => std::array::from_fn(|i| channel(mode, cs[i], cd[i])),
            };
            let c = |i: usize| s[i] * (1.0 - da) + d[i] * (1.0 - sa) + sa * da * mixed[i];
            [c(0), c(1), c(2), sa + da - sa * da]
        }
    }
}

/// Coverage blurred by about a Gaussian of deviation `sigma` pixels.
pub fn blur(shape: &[u8], w: usize, h: usize, sigma: f64) -> Vec<u8> {
    if sigma < 0.3 || w == 0 {
        return shape.to_vec();
    }
    // Three averages in a row come close to a Gaussian.
    let radius = ((sigma * sigma * 4.0 + 1.0).sqrt() * 0.5 - 0.5).round().max(1.0) as usize;
    let average = |from: &[u8], to: &mut [u8], n: usize, stride: usize, start: usize| {
        let at = |i: usize| from[start + i * stride] as u32;
        let size = 2 * radius as u32 + 1;
        let mut sum: u32 = (0..=radius.min(n - 1)).map(at).sum();
        for i in 0..n {
            to[start + i * stride] = ((sum + size / 2) / size) as u8;
            if i + radius + 1 < n {
                sum += at(i + radius + 1);
            }
            if i >= radius {
                sum -= at(i - radius);
            }
        }
    };
    let (mut a, mut b) = (shape.to_vec(), vec![0u8; shape.len()]);
    for _ in 0..3 {
        (0..h).for_each(|y| average(&a, &mut b, w, 1, y * w));
        (0..w).for_each(|x| average(&b, &mut a, h, w, x));
    }
    a
}

/// The image's pixel at a column and row, or the nearest there is.
pub fn pixel(img: &CGImage, x: isize, y: isize) -> Color {
    let (x, y) = (x.clamp(0, img.width as isize - 1) as usize, y.clamp(0, img.height as isize - 1) as usize);
    let p = &img.rgba[(y * img.width as usize + x) * 4..][..4];
    [0, 1, 2, 3].map(|i| p[i] as f32 / 255.0)
}
/// The image around `(u, v)`, over `sx` by `sy` of its pixels.
pub fn sample(img: &CGImage, u: f64, v: f64, sx: f64, sy: f64) -> Color {
    // Each pixel counts for how much of it the area covers; at one by one that is what lies
    // between the four nearest.
    let (l, t, r, b) = (u - sx * 0.5, v - sy * 0.5, u + sx * 0.5, v + sy * 0.5);
    let mut sum = [0f32; 4];
    let mut weight = 0f32;
    for y in t.floor() as isize..b.ceil() as isize {
        let wy = (b.min(y as f64 + 1.0) - t.max(y as f64)) as f32;
        for x in l.floor() as isize..r.ceil() as isize {
            let w = wy * (r.min(x as f64 + 1.0) - l.max(x as f64)) as f32;
            if w > 1e-6 {
                let p = pixel(img, x, y);
                (0..3).for_each(|i| sum[i] += p[i] * p[3] * w);
                sum[3] += p[3] * w;
                weight += w;
            }
        }
    }
    if sum[3] <= 0.0 {
        return [0.0; 4];
    }
    [sum[0] / sum[3], sum[1] / sum[3], sum[2] / sum[3], sum[3] / weight]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn modes_follow_their_definitions() {
        let close = |a: Color, b: Color| assert!(a.iter().zip(b).all(|(x, y)| (x - y).abs() < 0.01), "{a:?} is not {b:?}");
        let (red, gray) = ([1.0, 0.0, 0.0, 1.0], [0.5, 0.5, 0.5, 1.0]);
        close(blend(0, red, gray), red);
        close(blend(1, red, gray), [0.5, 0.0, 0.0, 1.0]);
        close(blend(2, red, gray), [1.0, 0.5, 0.5, 1.0]);
        close(blend(10, red, gray), [0.5; 3].iter().copied().chain([1.0]).collect::<Vec<_>>().try_into().unwrap());
        close(blend(15, gray, red), [1.0, 0.286, 0.286, 1.0]);
        close(blend(16, red, gray), [0.0; 4]);
        close(blend(18, red, [0.0, 0.0, 0.0, 0.5]), [0.5, 0.0, 0.0, 0.5]);
        close(blend(23, [0.5, 0.0, 0.0, 0.5], gray), [0.25, 0.25, 0.25, 0.5]);
        close(blend(27, red, gray), [1.0, 0.5, 0.5, 1.0]);
        // Where nothing is below, every separable mode leaves the colour as it is.
        (1..16).for_each(|m| close(blend(m, red, [0.0; 4]), red));
    }

    #[test]
    fn blurring_spreads_and_keeps_the_sum() {
        let mut dot = vec![0u8; 41 * 41];
        for y in 16..25 {
            dot[y * 41 + 16..y * 41 + 25].fill(255);
        }
        let soft = blur(&dot, 41, 41, 3.0);
        assert!(soft[20 * 41 + 20] < 255 && soft[20 * 41 + 12] > 10 && soft[0] == 0);
        let sum = |v: &[u8]| v.iter().map(|&x| x as f64).sum::<f64>();
        assert!((sum(&soft) / sum(&dot) - 1.0).abs() < 0.05);
    }
}
