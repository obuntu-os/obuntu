//! How a bitmap context's pixels are laid out in memory (`CGBitmapInfo`).

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Alpha {
    /// Every pixel is opaque; a padding byte is left at full.
    None,
    Straight,
    Premultiplied,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Channels {
    /// Byte offsets of red, green, blue and alpha (or padding).
    Rgba([usize; 4]),
    Gray,
    AlphaOnly,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PixelFormat {
    pub bytes: usize,
    pub channels: Channels,
    pub alpha: Alpha,
}

impl PixelFormat {
    /// The format the runtime's own bitmaps use.
    pub const RGBA: PixelFormat = PixelFormat { bytes: 4, channels: Channels::Rgba([0, 1, 2, 3]), alpha: Alpha::Straight };

    /// The format `CGBitmapContextCreate` asks for; `None` for the ones not supported, for
    /// which it returns `NULL`.
    pub fn from_bitmap_info(bits_per_component: usize, components: usize, info: u32) -> Option<PixelFormat> {
        const ALPHA_ONLY: u32 = 7;
        const FLOAT: u32 = 1 << 8;
        const ORDER_32_LITTLE: u32 = 0x2000;
        if bits_per_component != 8 || info & FLOAT != 0 {
            return None;
        }
        let alpha_info = info & 0x1f;
        if alpha_info == ALPHA_ONLY {
            return Some(PixelFormat { bytes: 1, channels: Channels::AlphaOnly, alpha: Alpha::Straight });
        }
        if components == 1 {
            return (alpha_info == 0).then_some(PixelFormat { bytes: 1, channels: Channels::Gray, alpha: Alpha::None });
        }
        let (alpha, first) = match alpha_info {
            1 => (Alpha::Premultiplied, false),
            2 => (Alpha::Premultiplied, true),
            3 => (Alpha::Straight, false),
            4 => (Alpha::Straight, true),
            5 => (Alpha::None, false),
            6 => (Alpha::None, true),
            _ => return None,
        };
        let mut at = if first { [1, 2, 3, 0] } else { [0, 1, 2, 3] };
        if info & 0x7000 == ORDER_32_LITTLE {
            at = at.map(|i| 3 - i);
        }
        Some(PixelFormat { bytes: 4, channels: Channels::Rgba(at), alpha })
    }

    /// A pixel's colour, not premultiplied.
    pub fn read(&self, p: &[u8]) -> [f32; 4] {
        let v = |i: usize| p[i] as f32 / 255.0;
        match self.channels {
            Channels::Gray => [v(0), v(0), v(0), 1.0],
            Channels::AlphaOnly => [0.0, 0.0, 0.0, v(0)],
            Channels::Rgba([r, g, b, a]) => match self.alpha {
                Alpha::None => [v(r), v(g), v(b), 1.0],
                Alpha::Straight => [v(r), v(g), v(b), v(a)],
                Alpha::Premultiplied if p[a] == 0 => [0.0; 4],
                Alpha::Premultiplied => {
                    let k = 1.0 / v(a);
                    [(v(r) * k).min(1.0), (v(g) * k).min(1.0), (v(b) * k).min(1.0), v(a)]
                }
            },
        }
    }

    pub fn write(&self, p: &mut [u8], c: [f32; 4]) {
        let byte = |v: f32| (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
        match self.channels {
            Channels::Gray => p[0] = byte(0.299 * c[0] + 0.587 * c[1] + 0.114 * c[2]),
            Channels::AlphaOnly => p[0] = byte(c[3]),
            Channels::Rgba([r, g, b, a]) => {
                let k = if self.alpha == Alpha::Premultiplied { c[3] } else { 1.0 };
                p[r] = byte(c[0] * k);
                p[g] = byte(c[1] * k);
                p[b] = byte(c[2] * k);
                p[a] = if self.alpha == Alpha::None { 255 } else { byte(c[3]) };
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bitmap_info_gives_the_byte_order() {
        let red = [1.0, 0.0, 0.0, 0.5];
        let bytes = |info: u32| {
            let f = PixelFormat::from_bitmap_info(8, 3, info).unwrap();
            let mut p = [0u8; 4];
            f.write(&mut p, red);
            assert!((f.read(&p)[0] - 1.0).abs() < 0.01);
            p
        };
        assert_eq!(bytes(3), [255, 0, 0, 128]);
        assert_eq!(bytes(1), [128, 0, 0, 128]);
        // What most Mac code asks for: premultiplied first, 32-bit little endian, is BGRA.
        assert_eq!(bytes(2 | 0x2000), [0, 0, 128, 128]);
        assert_eq!(bytes(6 | 0x2000), [0, 0, 255, 255]);
        assert_eq!(PixelFormat::from_bitmap_info(8, 1, 7).unwrap().bytes, 1);
        assert_eq!(PixelFormat::from_bitmap_info(16, 3, 1), None);
    }
}
