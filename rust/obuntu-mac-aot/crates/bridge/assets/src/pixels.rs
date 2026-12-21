//! Bitmap content of a rendition (`CELM` blocks) as straight-alpha RGBA.
//!
//! Pixels are premultiplied, top row first, in the rendition's format: `ARGB` (stored
//! B, G, R, A), `GA8 ` (gray, alpha), or their 16-bit forms `RGBW` and `GA16` (half
//! floats). They are stored plain, LZFSE-compressed, or as a "deepmap 2" (`dmp2`):
//!
//! * version 3: LZFSE of the plain pixels;
//! * version 4: a palette and an LZFSE plane of 8-bit indices;
//! * version 2: LZFSE of an alpha plane, one filter byte per row, and the colour residuals
//!   as a plane of high bytes then one of low bytes, channels interleaved. A residual keeps
//!   its sign in bit 0. The filters predict from the left and upper pixels; the choice made
//!   by the select filter comes from the first channel. Colour is reversible YCoCg.
//!
//! Large images come as several blocks of whole rows.

use crate::bom::{u16le, u32le};

const COMPRESSION_NONE: u32 = 0;
const COMPRESSION_LZFSE: u32 = 4;
const COMPRESSION_DEEPMAP2: u32 = 11;
const MAX_PIXELS: usize = 1 << 28;

#[derive(Clone, Copy, PartialEq)]
enum Format {
    Bgra8,
    GrayAlpha8,
    Rgba16F,
    GrayAlpha16F,
}

impl Format {
    fn of(tag: &[u8; 4]) -> Option<Format> {
        Some(match tag {
            b"ARGB" => Format::Bgra8,
            b"GA8 " => Format::GrayAlpha8,
            b"RGBW" => Format::Rgba16F,
            b"GA16" => Format::GrayAlpha16F,
            _ => return None,
        })
    }
    fn channels(self) -> usize {
        if matches!(self, Format::Bgra8 | Format::Rgba16F) { 4 } else { 2 }
    }
    fn bytes(self) -> usize {
        self.channels() * if matches!(self, Format::Rgba16F | Format::GrayAlpha16F) { 2 } else { 1 }
    }
}

/// Decodes a rendition's bitmap content.
pub fn decode(content: &[u8], width: usize, height: usize, format: &[u8; 4]) -> Option<Vec<u8>> {
    let format = Format::of(format)?;
    if width == 0 || height == 0 || width.checked_mul(height)? > MAX_PIXELS || content.get(..4)? != b"MLEC" {
        return None;
    }
    let compression = u32le(content, 8)?;
    if compression == COMPRESSION_DEEPMAP2 {
        let at = content.windows(4).take(64).position(|w| w == b"dmp2")?;
        return deepmap2(&content[at..], width, height, format);
    }
    let mut raw = Vec::new();
    let mut add = |bytes: &[u8]| -> Option<()> {
        match compression {
            COMPRESSION_NONE => raw.extend_from_slice(bytes),
            COMPRESSION_LZFSE => {
                lzfse_rust::decode_bytes(bytes, &mut raw).ok()?;
            }
            _ => return None,
        }
        Some(())
    };
    if u32le(content, 4)? & 1 != 0 {
        let mut at = 16;
        while content.get(at..at + 4) == Some(b"KCBC") {
            let len = u32le(content, at + 16)? as usize;
            add(content.get(at + 20..(at + 20).checked_add(len)?)?)?;
            at += 20 + len;
        }
    } else {
        add(content.get(16..)?)?;
    }
    plain(&raw, width, height, format)
}

/// Rows of plain pixels, possibly padded, as RGBA.
fn plain(raw: &[u8], width: usize, height: usize, format: Format) -> Option<Vec<u8>> {
    let row = width * format.bytes();
    let stride = raw.len() / height;
    if stride < row {
        return None;
    }
    let mut out = Vec::with_capacity(width * height * 4);
    for line in raw.chunks_exact(stride).take(height) {
        for px in line[..row].chunks_exact(format.bytes()) {
            let half = |i: usize| (half_to_f32(u16::from_le_bytes([px[i * 2], px[i * 2 + 1]])).clamp(0.0, 1.0) * 255.0).round() as u8;
            out.extend_from_slice(&match format {
                Format::Bgra8 => straight([px[2], px[1], px[0], px[3]]),
                Format::GrayAlpha8 => straight([px[0], px[0], px[0], px[1]]),
                Format::Rgba16F => straight([half(0), half(1), half(2), half(3)]),
                Format::GrayAlpha16F => straight([half(0), half(0), half(0), half(1)]),
            });
        }
    }
    Some(out)
}

fn straight(p: [u8; 4]) -> [u8; 4] {
    match p[3] {
        0 => [0; 4],
        255 => p,
        a => {
            let un = |c: u8| ((c as u32 * 255 + a as u32 / 2) / a as u32).min(255) as u8;
            [un(p[0]), un(p[1]), un(p[2]), a]
        }
    }
}

fn half_to_f32(h: u16) -> f32 {
    let (sign, exp, frac) = (if h & 0x8000 != 0 { -1.0f32 } else { 1.0 }, (h >> 10) & 0x1f, (h & 0x3ff) as f32);
    match exp {
        0 => sign * frac * 2f32.powi(-24),
        31 => sign,
        e => sign * (1.0 + frac / 1024.0) * 2f32.powi(e as i32 - 15),
    }
}

/// An LZFSE stream, or the bare LZVN payload used for very small images.
fn decompress(bytes: &[u8], expected: usize) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    if bytes.starts_with(b"bvx") {
        lzfse_rust::decode_bytes(bytes, &mut out).ok()?;
        return Some(out);
    }
    let mut framed = b"bvxn".to_vec();
    framed.extend((expected as u32).to_le_bytes());
    framed.extend((bytes.len() as u32).to_le_bytes());
    framed.extend_from_slice(bytes);
    framed.extend(b"bvx$");
    lzfse_rust::decode_bytes(&framed, &mut out).ok()?;
    Some(out)
}

fn deepmap2(b: &[u8], width: usize, height: usize, format: Format) -> Option<Vec<u8>> {
    let version = *b.get(4)?;
    // The header gives the rows per block, which is the whole height for one-block images.
    let block_rows = u16le(b, 10)? as usize;
    if u16le(b, 8)? as usize != width || block_rows == 0 || block_rows > height {
        return None;
    }
    let body = b.get(12..)?;
    if version == 4 {
        let (colors, size) = (u16le(body, 0)? as usize, u16le(body, 2)? as usize);
        if size != format.bytes() {
            return None;
        }
        let palette = body.get(4..4 + colors * size)?;
        let at = 4 + colors * size;
        let len = u32le(body, at)? as usize;
        let indices = decompress(body.get(at + 4..(at + 4).checked_add(len)?)?, width * height)?;
        let mut raw = Vec::with_capacity(width * height * size);
        for &i in indices.get(..width * height)? {
            raw.extend_from_slice(palette.get(i as usize * size..(i as usize + 1) * size)?);
        }
        return plain(&raw, width, height, format);
    }
    let color = format.channels() - 1;
    let row_bytes = match version {
        2 => width * (1 + 2 * color) + 1,
        3 => width * format.bytes(),
        _ => return None,
    };
    let mut out = Vec::with_capacity(width * height * 4);
    let (mut at, mut done) = (0, 0);
    while done < height {
        let len = u32le(body, at)? as usize;
        let rows = block_rows.min(height - done);
        let raw = decompress(body.get(at + 4..(at + 4).checked_add(len)?)?, (row_bytes * rows).next_multiple_of(16))?;
        at += 4 + len;
        if version == 3 {
            out.extend(plain(raw.get(..rows * row_bytes)?, width, rows, format)?);
        } else {
            filtered(&raw, width, rows, color, &mut out)?;
        }
        done += rows;
    }
    Some(out)
}

const FILTER_NONE: u8 = 0;
const FILTER_SELECT: u8 = 1;
const FILTER_LEFT: u8 = 2;
const FILTER_UP: u8 = 3;
const FILTER_AVERAGE: u8 = 4;

/// Undoes the version 2 row filters and colour transform for `rows` rows.
fn filtered(raw: &[u8], width: usize, rows: usize, color: usize, out: &mut Vec<u8>) -> Option<()> {
    let n = width * rows;
    let (alpha, rest) = raw.split_at_checked(n)?;
    let (filters, rest) = rest.split_at_checked(rows)?;
    let (high, rest) = rest.split_at_checked(n * color)?;
    let low = rest.get(..n * color)?;
    // One extra pixel on the left, always zero.
    let mut above = vec![[0i32; 3]; width + 1];
    let mut line = vec![[0i32; 3]; width + 1];
    for y in 0..rows {
        for x in 0..width {
            let (left, up, corner) = (line[x], above[x + 1], above[x]);
            let base = match filters[y] {
                FILTER_NONE => [0; 3],
                FILTER_LEFT => left,
                FILTER_UP => up,
                FILTER_AVERAGE => std::array::from_fn(|c| (left[c] + up[c] + 1) / 2),
                FILTER_SELECT if (up[0] - corner[0]).abs() <= (left[0] - corner[0]).abs() => left,
                FILTER_SELECT => up,
                _ => return None,
            };
            let mut v = [0i32; 3];
            for c in 0..color {
                let i = (y * width + x) * color + c;
                let u = (high[i] as i32) << 8 | low[i] as i32;
                v[c] = base[c] + if u & 1 != 0 { -(u >> 1) } else { u >> 1 };
            }
            line[x + 1] = v;
            let a = alpha[y * width + x];
            let [r, g, b] = if color == 1 {
                [v[0]; 3]
            } else {
                let t = v[0] - (v[2] >> 1);
                let b = t - (v[1] >> 1);
                [b + v[1], v[2] + t, b]
            }
            .map(|c| c.clamp(0, 255) as u8);
            out.extend_from_slice(&straight([r, g, b, a]));
        }
        std::mem::swap(&mut above, &mut line);
    }
    Some(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Encodes residuals as version 2 stores them, to check the decoder against known pixels.
    fn encode(width: usize, alpha: &[u8], filters: &[u8], residuals: &[[i32; 3]], color: usize) -> Vec<u8> {
        assert_eq!(alpha.len(), width * filters.len());
        let code = |v: i32| if v < 0 { (-v << 1 | 1) as u16 } else { (v << 1) as u16 };
        let codes: Vec<u16> = residuals.iter().flat_map(|r| r[..color].iter().map(|&v| code(v))).collect();
        let mut out = [alpha, filters].concat();
        out.extend(codes.iter().map(|c| (c >> 8) as u8));
        out.extend(codes.iter().map(|c| *c as u8));
        out
    }

    #[test]
    fn undoes_every_filter() {
        // Gray rows: 10 20 30 / 12 22 32 (up) / 12 23 35 (average, rounding up) / 20 23 35 (select).
        let r = |v: i32| [v, 0, 0];
        let residuals = [r(10), r(10), r(10), r(2), r(2), r(2), r(6), r(6), r(7), r(8), r(0), r(0)];
        let raw = encode(3, &[255; 12], &[FILTER_LEFT, FILTER_UP, FILTER_AVERAGE, FILTER_SELECT], &residuals, 1);
        let mut out = Vec::new();
        filtered(&raw, 3, 4, 1, &mut out).unwrap();
        let gray: Vec<u8> = out.chunks(4).map(|p| p[0]).collect();
        assert_eq!(gray, [10, 20, 30, 12, 22, 32, 12, 23, 35, 20, 23, 35]);
    }

    #[test]
    fn undoes_ycocg() {
        // R 250, G 42, B 37: Co = R - B, t = B + (Co >> 1), Cg = G - t, Y = t + (Cg >> 1).
        let (r, g, b) = (250i32, 42i32, 37i32);
        let co = r - b;
        let t = b + (co >> 1);
        let cg = g - t;
        let y = t + (cg >> 1);
        let raw = encode(1, &[255], &[FILTER_NONE], &[[y, co, cg]], 3);
        let mut out = Vec::new();
        filtered(&raw, 1, 1, 3, &mut out).unwrap();
        assert_eq!(out, [250, 42, 37, 255]);
    }

    #[test]
    fn unpremultiplies_and_rejects_short_input() {
        assert_eq!(straight([50, 0, 100, 100]), [128, 0, 255, 100]);
        assert_eq!(straight([9, 9, 9, 0]), [0; 4]);
        assert!(filtered(&[0; 5], 4, 4, 3, &mut Vec::new()).is_none());
        assert!(decode(b"MLEC", 4, 4, b"ARGB").is_none());
        assert_eq!(half_to_f32(0x3c00), 1.0);
        assert_eq!(half_to_f32(0x3800), 0.5);
    }
}
