//! The pixels of surfaces for textures: each texture is of one plane.

use obuntu_bridge_surface::formats::code;
use obuntu_bridge_surface::surface;
use std::ffi::c_void;

const BGRA: u32 = code(b"BGRA");

/// A plane's width, height, bytes per element and row, and the format of it by itself.
pub fn iosurface_info(s: usize, plane: usize) -> Option<(u32, u32, u32, u32, u32)> {
    let s = surface::of(s as *const c_void)?;
    let p = s.plane(plane)?;
    let format = match (s.planes(), p.bytes_per_element) {
        (0, _) => s.format(),
        (_, 1) => code(b"L008"),
        // Two bytes are two colours, or one of more bits.
        (_, 2) if plane > 0 => code(b"2C08"),
        (_, 2) => code(b"L016"),
        (_, _) => code(b"2C16"),
    };
    (p.width > 0 && p.height > 0).then_some((p.width, p.height, p.bytes_per_element, p.bytes_per_row, format))
}
/// How often it was written, for those who keep a copy.
pub fn iosurface_cpu_gen(s: usize) -> u64 {
    surface::of(s as *const c_void).map_or(0, |s| s.writes())
}
pub fn iosurface_fourcc_to_mtl_format(format: u32) -> u32 {
    match &format.to_be_bytes() {
        b"RGBA" => 70,
        b"RGhA" => 115,
        b"L008" => 10,
        b"L016" | b"L010" => 20,
        b"2C08" => 30,
        b"2C16" => 60,
        _ => 80,
    }
}
/// Copies a row, with red and blue in each other's place if they are to be.
fn copy(from: &[u8], to: &mut [u8], swap: bool) {
    to.copy_from_slice(from);
    if swap {
        to.chunks_exact_mut(4).for_each(|p| p.swap(0, 2));
    }
}
/// Writes part of a texture to its plane.
#[allow(clippy::too_many_arguments)]
pub fn iosurface_write_raw_region(s: usize, plane: usize, x: u32, y: u32, w: u32, h: u32, from: &[u8], row: usize, bytes: usize, is_bgra: bool) {
    let Some((width, height, element, own_row, format)) = iosurface_info(s, plane).filter(|i| i.2 as usize == bytes) else { return };
    let Some(s) = surface::of(s as *const c_void) else { return };
    let (w, h) = (w.min(width.saturating_sub(x)) as usize, h.min(height.saturating_sub(y)) as usize);
    let (n, own_row, to) = (w * bytes, own_row as usize, s.bytes_mut(plane));
    for i in 0..h {
        let at = (y as usize + i) * own_row + x as usize * bytes;
        let (Some(from), Some(to)) = (from.get(i * row..i * row + n), to.get_mut(at..at + n)) else { break };
        copy(from, to, element == 4 && is_bgra != (format == BGRA));
    }
    s.was_written();
}
/// All of a plane without what is between its rows.
pub fn iosurface_read_for_vk(s: usize, plane: usize, bytes: u32, is_bgra: bool) -> Option<(u32, u32, Vec<u8>)> {
    let (w, h, element, row, format) = iosurface_info(s, plane)?;
    let own = surface::of(s as *const c_void)?;
    if element != bytes {
        return None;
    }
    let n = (w * element) as usize;
    let mut out = vec![0; n * h as usize];
    for (from, to) in own.bytes(plane).chunks(row as usize).zip(out.chunks_exact_mut(n)) {
        copy(from.get(..n)?, to, element == 4 && is_bgra != (format == BGRA));
    }
    Some((w, h, out))
}
