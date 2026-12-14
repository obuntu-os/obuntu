use crate::runtime::{O_NOFOLLOW, atomic_write_0600};
use image::imageops::FilterType;
use image::{GenericImageView, ImageFormat, Rgb};
use std::fs::OpenOptions;
use std::io::{BufReader, Cursor};
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

fn open_png_nofollow(path: &Path) -> Result<image::DynamicImage, String> {
    let f = OpenOptions::new()
        .read(true)
        .custom_flags(O_NOFOLLOW)
        .open(path)
        .map_err(|e| format!("open png failed: {e}"))?;
    image::load(BufReader::new(f), ImageFormat::Png).map_err(|e| format!("decode png failed: {e}"))
}

/// Computes exact 64-bit horizontal gradient dHash matching Python Pillow `compute_dhash()`.
pub fn compute_dhash(path: &Path) -> Result<String, String> {
    let img = open_png_nofollow(path)?;
    let gray = img.grayscale().resize_exact(9, 8, FilterType::CatmullRom).to_luma8();
    let mut bits: u64 = 0;
    for row in 0..8u32 {
        for col in 0..8u32 {
            let left = gray.get_pixel(col, row)[0];
            let right = gray.get_pixel(col + 1, row)[0];
            bits = (bits << 1) | u64::from(left > right);
        }
    }
    Ok(format!("{bits:016x}"))
}

/// Atomically blacks out sensitive/password rectangles in a captured PNG screenshot
/// while strictly preserving 0600 permissions and O_NOFOLLOW safety.
pub fn blackout_rects(
    path: &Path,
    origin: (i32, i32, i32, i32),
    rects: &[(i32, i32, i32, i32)],
) -> Result<(), String> {
    if rects.is_empty() {
        return Ok(());
    }
    let img = open_png_nofollow(path)?;
    let (pw, ph) = img.dimensions();
    let mut rgb = img.to_rgb8();

    let (ox, oy, ow, oh) = origin;
    let sx = (pw as f64) / (ow.max(1) as f64);
    let sy = (ph as f64) / (oh.max(1) as f64);
    let black = Rgb([0u8, 0u8, 0u8]);

    for &(rx, ry, rw, rh) in rects {
        if rw <= 0 || rh <= 0 {
            continue;
        }
        let x1 = (((rx as i64 - ox as i64) as f64) * sx)
            .floor()
            .clamp(0.0, pw as f64) as u32;
        let y1 = (((ry as i64 - oy as i64) as f64) * sy)
            .floor()
            .clamp(0.0, ph as f64) as u32;
        let x2 = (((rx as i64 + rw as i64 - ox as i64) as f64) * sx)
            .ceil()
            .clamp(0.0, pw as f64) as u32;
        let y2 = (((ry as i64 + rh as i64 - oy as i64) as f64) * sy)
            .ceil()
            .clamp(0.0, ph as f64) as u32;
        if x2 <= x1 || y2 <= y1 {
            continue;
        }
        for y in y1..y2 {
            for x in x1..x2 {
                rgb.put_pixel(x, y, black);
            }
        }
    }

    let mut encoded = Vec::new();
    rgb.write_to(&mut Cursor::new(&mut encoded), ImageFormat::Png)
        .map_err(|e| format!("encode blackout png failed: {e}"))?;
    atomic_write_0600(path, &encoded).map_err(|e| format!("write blackout png failed: {e}"))
}
