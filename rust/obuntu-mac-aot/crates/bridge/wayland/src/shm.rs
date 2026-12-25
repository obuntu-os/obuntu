//! Linux `memfd_create` SHM pixel buffers for `wl_shm_pool` and pure-Rust PPM/PNG capture.

use std::ffi::{c_char, c_int, c_long, c_void};
use std::fs::File;
use std::io::{self, Write};
use std::os::fd::RawFd;
use std::path::Path;

const MFD_CLOEXEC: u32 = 1;
const PROT_READ: c_int = 1;
const PROT_WRITE: c_int = 2;
const MAP_SHARED: c_int = 1;
#[cfg(target_arch = "x86_64")]
const SYS_MEMFD_CREATE: c_long = 319;
#[cfg(target_arch = "aarch64")]
const SYS_MEMFD_CREATE: c_long = 279;

extern "C" {
    fn syscall(num: c_long, ...) -> c_long;
    fn ftruncate(fd: c_int, length: i64) -> c_int;
    fn mmap(addr: *mut c_void, len: usize, prot: c_int, flags: c_int, fd: c_int, off: i64) -> *mut c_void;
    fn munmap(addr: *mut c_void, len: usize) -> c_int;
    fn close(fd: c_int) -> c_int;
}

/// Linux `memfd_create` shared-memory pixel buffer for `wl_shm_pool`.
pub struct ShmBuffer {
    fd: RawFd,
    ptr: *mut u8,
    size: usize,
    pub width: u32,
    pub height: u32,
}

unsafe impl Send for ShmBuffer {}

impl ShmBuffer {
    pub fn new(width: u32, height: u32) -> io::Result<Self> {
        let w = width.max(1);
        let h = height.max(1);
        let size = (w as usize) * (h as usize) * 4;
        let fd = unsafe {
            syscall(SYS_MEMFD_CREATE, b"obuntu-wl-shm\0".as_ptr() as *const c_char, MFD_CLOEXEC) as c_int
        };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        if unsafe { ftruncate(fd, size as i64) } != 0 {
            let err = io::Error::last_os_error();
            unsafe { close(fd); }
            return Err(err);
        }
        let ptr = unsafe { mmap(std::ptr::null_mut(), size, PROT_READ | PROT_WRITE, MAP_SHARED, fd, 0) };
        if ptr.is_null() || ptr as isize == -1 {
            let err = io::Error::last_os_error();
            unsafe { close(fd); }
            return Err(err);
        }
        Ok(Self { fd, ptr: ptr as *mut u8, size, width: w, height: h })
    }

    pub fn fd(&self) -> RawFd { self.fd }
    pub fn byte_len(&self) -> usize { self.size }
    pub fn stride(&self) -> i32 { (self.width * 4) as i32 }

    pub fn as_slice(&self) -> &[u8] {
        unsafe { std::slice::from_raw_parts(self.ptr, self.size) }
    }

    pub fn as_mut_slice(&mut self) -> &mut [u8] {
        unsafe { std::slice::from_raw_parts_mut(self.ptr, self.size) }
    }

    /// Convert RGBA8888 pixels into Wayland little-endian `WL_SHM_FORMAT_ARGB8888` (`[B, G, R, A]`).
    pub fn write_rgba(&mut self, rgba: &[u8]) {
        let dst = self.as_mut_slice();
        let bytes = (dst.len().min(rgba.len())) & !3;
        swizzle_rgba_to_bgra(&rgba[..bytes], &mut dst[..bytes]);
    }

    /// Convert only rows `y_start..y_end` of RGBA8888 pixels into `WL_SHM_FORMAT_ARGB8888`.
    pub fn write_rgba_rows(&mut self, rgba: &[u8], y_start: usize, y_end: usize) {
        let row_bytes = (self.width as usize) * 4;
        let y0 = y_start.min(self.height as usize);
        let y1 = y_end.min(self.height as usize);
        if y0 >= y1 || row_bytes == 0 {
            return;
        }
        let start = y0 * row_bytes;
        let end = (y1 * row_bytes).min(self.size).min(rgba.len()) & !3;
        if start < end {
            let dst = self.as_mut_slice();
            swizzle_rgba_to_bgra(&rgba[start..end], &mut dst[start..end]);
        }
    }

    /// Convert a sub-span `[x_start..x_end]` of a single row `y` into `WL_SHM_FORMAT_ARGB8888`.
    pub fn write_rgba_span(&mut self, rgba: &[u8], y: usize, x_start: usize, x_end: usize) {
        if y >= self.height as usize || x_start >= x_end {
            return;
        }
        let x1 = x_end.min(self.width as usize);
        let start = (y * (self.width as usize) + x_start) * 4;
        let end = ((y * (self.width as usize) + x1) * 4).min(self.size).min(rgba.len()) & !3;
        if start < end {
            let dst = self.as_mut_slice();
            swizzle_rgba_to_bgra(&rgba[start..end], &mut dst[start..end]);
        }
    }
}

/// Fast SIMD-accelerated RGBA8888 -> BGRA8888 (`WL_SHM_FORMAT_ARGB8888`) swizzle.
/// Uses runtime-detected AVX2 (32 bytes/iter) or SSSE3 (16 bytes/iter) on x86_64,
/// falling back to a branchless 32-bit word swizzle on tails and other architectures.
pub fn swizzle_rgba_to_bgra(src: &[u8], dst: &mut [u8]) {
    let n = src.len().min(dst.len()) & !3;
    let mut off = 0usize;
    #[cfg(target_arch = "x86_64")]
    {
        if n >= 32 && std::arch::is_x86_feature_detected!("avx2") {
            unsafe {
                off = swizzle_avx2(src.as_ptr(), dst.as_mut_ptr(), n);
            }
        } else if n >= 16 && std::arch::is_x86_feature_detected!("ssse3") {
            unsafe {
                off = swizzle_ssse3(src.as_ptr(), dst.as_mut_ptr(), n);
            }
        }
    }
    swizzle_scalar(&src[off..n], &mut dst[off..n]);
}

#[inline]
fn swizzle_scalar(src: &[u8], dst: &mut [u8]) {
    for (s, d) in src.chunks_exact(4).zip(dst.chunks_exact_mut(4)) {
        let px = u32::from_ne_bytes([s[0], s[1], s[2], s[3]]);
        let bgra = (px & 0xff00_ff00) | ((px & 0x00ff_0000) >> 16) | ((px & 0x0000_00ff) << 16);
        d.copy_from_slice(&bgra.to_ne_bytes());
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn swizzle_avx2(src: *const u8, dst: *mut u8, n: usize) -> usize {
    use std::arch::x86_64::*;
    let mask = _mm256_setr_epi8(
        2, 1, 0, 3, 6, 5, 4, 7, 10, 9, 8, 11, 14, 13, 12, 15,
        2, 1, 0, 3, 6, 5, 4, 7, 10, 9, 8, 11, 14, 13, 12, 15,
    );
    let mut i = 0usize;
    unsafe {
        while i + 32 <= n {
            let v = _mm256_loadu_si256(src.add(i) as *const __m256i);
            let s = _mm256_shuffle_epi8(v, mask);
            _mm256_storeu_si256(dst.add(i) as *mut __m256i, s);
            i += 32;
        }
    }
    i
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "ssse3")]
unsafe fn swizzle_ssse3(src: *const u8, dst: *mut u8, n: usize) -> usize {
    use std::arch::x86_64::*;
    let mask = _mm_setr_epi8(2, 1, 0, 3, 6, 5, 4, 7, 10, 9, 8, 11, 14, 13, 12, 15);
    let mut i = 0usize;
    unsafe {
        while i + 16 <= n {
            let v = _mm_loadu_si128(src.add(i) as *const __m128i);
            let s = _mm_shuffle_epi8(v, mask);
            _mm_storeu_si128(dst.add(i) as *mut __m128i, s);
            i += 16;
        }
    }
    i
}

impl Drop for ShmBuffer {
    fn drop(&mut self) {
        if !self.ptr.is_null() && self.size > 0 {
            unsafe { munmap(self.ptr as *mut c_void, self.size); }
        }
        if self.fd >= 0 {
            unsafe { close(self.fd); }
        }
    }
}

/// Write an RGBA8888 pixel buffer to a binary PPM (P6) image file for visual verification.
pub fn write_ppm(path: &Path, width: u32, height: u32, rgba: &[u8]) -> io::Result<()> {
    let mut f = File::create(path)?;
    write!(f, "P6\n{} {}\n255\n", width, height)?;
    let mut rgb = Vec::with_capacity((width as usize) * (height as usize) * 3);
    for chunk in rgba.chunks_exact(4).take((width as usize) * (height as usize)) {
        rgb.push(chunk[0]);
        rgb.push(chunk[1]);
        rgb.push(chunk[2]);
    }
    f.write_all(&rgb)
}

/// Write an RGBA8888 pixel buffer to a valid PNG file (pure Rust, stored zlib blocks, zero deps).
pub fn write_png(path: &Path, width: u32, height: u32, rgba: &[u8]) -> io::Result<()> {
    std::fs::write(path, png_bytes(width, height, rgba))
}

/// Encodes straight RGBA8888 pixels as a PNG (stored zlib blocks: valid for every reader).
pub fn png_bytes(width: u32, height: u32, rgba: &[u8]) -> Vec<u8> {
    let row_bytes = (width as usize) * 4;
    let mut raw = Vec::with_capacity((height as usize) * (row_bytes + 1));
    for y in 0..height as usize {
        raw.push(0);
        let start = y * row_bytes;
        let end = (start + row_bytes).min(rgba.len());
        if start < end {
            raw.extend_from_slice(&rgba[start..end]);
        }
        if end - start < row_bytes {
            raw.resize(raw.len() + (row_bytes - (end - start)), 0);
        }
    }
    let zlib = zlib_store(&raw);
    let mut out = Vec::with_capacity(zlib.len() + 128);
    out.extend_from_slice(b"\x89PNG\r\n\x1a\n");
    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&width.to_be_bytes());
    ihdr.extend_from_slice(&height.to_be_bytes());
    ihdr.extend_from_slice(&[8, 6, 0, 0, 0]);
    push_png_chunk(&mut out, b"IHDR", &ihdr);
    push_png_chunk(&mut out, b"IDAT", &zlib);
    push_png_chunk(&mut out, b"IEND", &[]);
    out
}

fn push_png_chunk(out: &mut Vec<u8>, tag: &[u8; 4], data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    out.extend_from_slice(tag);
    out.extend_from_slice(data);
    out.extend_from_slice(&crc32(tag, data).to_be_bytes());
}

fn crc32(tag: &[u8; 4], data: &[u8]) -> u32 {
    static TABLE: std::sync::OnceLock<[u32; 256]> = std::sync::OnceLock::new();
    let t = TABLE.get_or_init(|| {
        let mut t = [0u32; 256];
        for (i, e) in t.iter_mut().enumerate() {
            let mut c = i as u32;
            for _ in 0..8 {
                c = if (c & 1) != 0 { (c >> 1) ^ 0xedb8_8320 } else { c >> 1 };
            }
            *e = c;
        }
        t
    });
    let mut c = 0xffff_ffffu32;
    for &b in tag.iter().chain(data.iter()) {
        c = t[((c ^ b as u32) & 0xff) as usize] ^ (c >> 8);
    }
    !c
}

fn zlib_store(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len() + 64);
    out.extend_from_slice(&[0x78, 0x01]);
    let mut pos = 0usize;
    while pos < data.len() || pos == 0 {
        let end = (pos + 65535).min(data.len());
        let len = (end - pos) as u16;
        out.push(if end == data.len() { 1 } else { 0 });
        out.extend_from_slice(&len.to_le_bytes());
        out.extend_from_slice(&(!len).to_le_bytes());
        out.extend_from_slice(&data[pos..end]);
        pos = end;
        if data.is_empty() { break; }
    }
    let (mut a, mut b) = (1u32, 0u32);
    for &byte in data {
        a = (a + byte as u32) % 65521;
        b = (b + a) % 65521;
    }
    out.extend_from_slice(&((b << 16) | a).to_be_bytes());
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn simd_swizzle_matches_scalar_for_all_pixel_counts() {
        for pixels in [0usize, 1, 2, 3, 4, 5, 7, 8, 9, 15, 16, 17, 31, 32, 33, 255, 1023] {
            let src: Vec<u8> = (0..pixels * 4).map(|i| ((i * 37 + 11) & 0xff) as u8).collect();
            let mut got = vec![0u8; src.len()];
            let mut want = vec![0u8; src.len()];
            swizzle_rgba_to_bgra(&src, &mut got);
            swizzle_scalar(&src, &mut want);
            assert_eq!(got, want, "mismatch for {pixels} pixels");
            for (s, g) in src.chunks_exact(4).zip(got.chunks_exact(4)) {
                assert_eq!(g, [s[2], s[1], s[0], s[3]]);
            }
        }
    }
}
