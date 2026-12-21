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
        let pixels = (dst.len() / 4).min(rgba.len() / 4);
        for i in 0..pixels {
            let o = i * 4;
            dst[o] = rgba[o + 2];
            dst[o + 1] = rgba[o + 1];
            dst[o + 2] = rgba[o];
            dst[o + 3] = rgba[o + 3];
        }
    }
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
