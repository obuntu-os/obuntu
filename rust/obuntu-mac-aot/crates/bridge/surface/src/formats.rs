//! How the pixels of each format lie in memory.

pub const fn code(s: &[u8; 4]) -> u32 {
    u32::from_be_bytes(*s)
}
pub const BGRA: u32 = code(b"BGRA");

/// A part of a picture that is by itself in memory: all of it, or its brightness or colours.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Plane {
    pub width: u32,
    pub height: u32,
    pub offset: u32,
    pub bytes_per_row: u32,
    /// Of one element, which in a plane for two colours has both.
    pub bytes_per_element: u32,
}

/// For each plane of a format its element's bytes, and by how much it is less wide and high.
fn planes(format: u32) -> Option<&'static [(u32, u32, u32)]> {
    Some(match &format.to_be_bytes() {
        b"420v" | b"420f" => &[(1, 1, 1), (2, 2, 2)],
        b"x420" | b"xf20" | b"p420" | b"pf20" => &[(2, 1, 1), (4, 2, 2)],
        b"422v" | b"422f" => &[(1, 1, 1), (2, 2, 1)],
        b"x422" | b"xf22" | b"p422" | b"pf22" => &[(2, 1, 1), (4, 2, 1)],
        b"444v" | b"444f" => &[(1, 1, 1), (2, 1, 1)],
        b"x444" | b"xf44" | b"p444" | b"pf44" => &[(2, 1, 1), (4, 1, 1)],
        b"y420" | b"f420" => &[(1, 1, 1), (1, 2, 2), (1, 2, 2)],
        b"v0a8" => &[(1, 1, 1), (2, 2, 2), (1, 1, 1)],
        _ => return None,
    })
}
/// Bytes of a pixel in the formats that keep all of it together.
pub fn packed(format: u32) -> Option<u32> {
    Some(match format {
        // The older ones are numbers: bits of a pixel.
        24 => 3,
        32 => 4,
        16 => 2,
        40 => 1,
        _ => match &format.to_be_bytes() {
            b"BGRA" | b"RGBA" | b"ABGR" | b"ARGB" | b"l10r" | b"w30r" | b"R10k" => 4,
            b"24BG" => 3,
            b"B565" | b"L565" | b"5551" | b"L555" | b"2vuy" | b"yuvs" | b"yuvf" => 2,
            b"L008" => 1,
            b"L016" | b"L00h" | b"L010" | b"2C08" | b"hdep" | b"hdis" | b"b16g" => 2,
            b"L00f" | b"2C16" | b"2C0h" | b"fdep" | b"fdis" | b"b32a" => 4,
            b"2C0f" | b"RGhA" | b"b64a" | b"l64r" => 8,
            b"b48r" => 6,
            b"RGfA" => 16,
            _ => return None,
        },
    })
}
/// The planes of a picture and how many bytes it is in all; `None` if the format is not known.
/// A format of one plane has one here, though CoreVideo counts none for it.
pub fn layout(format: u32, width: u32, height: u32, row: u32) -> Option<(Vec<Plane>, usize)> {
    let one = packed(format).map(|b| [(b, 1, 1)]);
    let of = planes(format).or(one.as_ref().map(|o| &o[..]))?;
    // Two pixels of these share their colours.
    let width = if matches!(&format.to_be_bytes(), b"2vuy" | b"yuvs" | b"yuvf") { width.next_multiple_of(2) } else { width };
    let mut offset = 0u64;
    let all = of
        .iter()
        .map(|&(bytes_per_element, x, y)| {
            let (width, height) = (width.div_ceil(x), height.div_ceil(y));
            let bytes_per_row = width.checked_mul(bytes_per_element)?.checked_next_multiple_of(row.max(1))?;
            let p = Plane { width, height, offset: u32::try_from(offset).ok()?, bytes_per_row, bytes_per_element };
            offset += (bytes_per_row as u64 * height as u64).next_multiple_of(64);
            Some(p)
        })
        .collect::<Option<Vec<_>>>()?;
    Some((all, usize::try_from(offset).ok()?))
}
pub fn is_planar(format: u32) -> bool {
    planes(format).is_some()
}
/// Whether brightness and colours go from 0 to 255 and not from 16 to 235 and 240.
pub fn is_full_range(format: u32) -> bool {
    !matches!(&format.to_be_bytes(), b"420v" | b"422v" | b"444v" | b"x420" | b"x422" | b"x444" | b"p420" | b"p422" | b"p444" | b"y420" | b"v0a8" | b"2vuy" | b"yuvs")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn planes_follow_each_other() {
        let (p, size) = layout(code(b"420v"), 101, 51, 64).unwrap();
        assert_eq!(p, [
            Plane { width: 101, height: 51, offset: 0, bytes_per_row: 128, bytes_per_element: 1 },
            Plane { width: 51, height: 26, offset: 6528, bytes_per_row: 128, bytes_per_element: 2 },
        ]);
        assert_eq!(size, 6528 + 26 * 128);
        assert_eq!(layout(code(b"2vuy"), 3, 1, 1).unwrap().0[0].bytes_per_row, 8);
        assert_eq!(layout(code(b"none"), 3, 1, 1), None);
        assert_eq!(layout(BGRA, u32::MAX, 2, 1), None);
    }
}
