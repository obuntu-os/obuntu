//! Image decoding for ImageIO/AppKit: PNG, JPEG, GIF, TIFF, BMP, ICO, WebP and SVG through
//! the system's gdk-pixbuf loaders (loaded at runtime like Fontconfig/FreeType), plus
//! Apple's ICNS icon container, whose PNG/JPEG entries are decoded the same way.
//!
//! Output is straight (non-premultiplied) RGBA8, the layout `CGImage` uses.

use std::ffi::{c_char, c_int, c_void};
use std::sync::OnceLock;

extern "C" {
    fn dlopen(filename: *const c_char, flags: c_int) -> *mut c_void;
    fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
}

/// A decoded image.
#[derive(Clone, Debug, PartialEq)]
pub struct DecodedImage {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

#[allow(clippy::type_complexity)]
struct Pixbuf {
    loader_new: extern "C" fn() -> *mut c_void,
    loader_write: extern "C" fn(*mut c_void, *const u8, usize, *mut *mut c_void) -> c_int,
    loader_close: extern "C" fn(*mut c_void, *mut *mut c_void) -> c_int,
    loader_get_pixbuf: extern "C" fn(*mut c_void) -> *mut c_void,
    get_width: extern "C" fn(*const c_void) -> c_int,
    get_height: extern "C" fn(*const c_void) -> c_int,
    get_rowstride: extern "C" fn(*const c_void) -> c_int,
    get_n_channels: extern "C" fn(*const c_void) -> c_int,
    get_has_alpha: extern "C" fn(*const c_void) -> c_int,
    get_bits_per_sample: extern "C" fn(*const c_void) -> c_int,
    get_pixels: extern "C" fn(*const c_void) -> *const u8,
    object_unref: extern "C" fn(*mut c_void),
    error_free: extern "C" fn(*mut c_void),
    free: extern "C" fn(*mut c_void),
    new_from_data: extern "C" fn(*const u8, c_int, c_int, c_int, c_int, c_int, c_int, *const c_void, *const c_void) -> *mut c_void,
    save_to_buffer: extern "C" fn(*mut c_void, *mut *mut u8, *mut usize, *const c_char, *const *const c_char, *const *const c_char, *mut *mut c_void) -> c_int,
}

unsafe impl Send for Pixbuf {}
unsafe impl Sync for Pixbuf {}

fn pixbuf() -> Option<&'static Pixbuf> {
    static P: OnceLock<Option<Pixbuf>> = OnceLock::new();
    P.get_or_init(|| unsafe {
        let lib = dlopen(c"libgdk_pixbuf-2.0.so.0".as_ptr(), 2);
        let gobj = dlopen(c"libgobject-2.0.so.0".as_ptr(), 2);
        let glib = dlopen(c"libglib-2.0.so.0".as_ptr(), 2);
        if lib.is_null() || gobj.is_null() || glib.is_null() {
            return None;
        }
        macro_rules! sym {
            ($h:expr, $n:literal) => {{
                let p = dlsym($h, concat!($n, "\0").as_ptr() as *const c_char);
                if p.is_null() {
                    return None;
                }
                std::mem::transmute::<*mut c_void, _>(p)
            }};
        }
        Some(Pixbuf {
            loader_new: sym!(lib, "gdk_pixbuf_loader_new"),
            loader_write: sym!(lib, "gdk_pixbuf_loader_write"),
            loader_close: sym!(lib, "gdk_pixbuf_loader_close"),
            loader_get_pixbuf: sym!(lib, "gdk_pixbuf_loader_get_pixbuf"),
            get_width: sym!(lib, "gdk_pixbuf_get_width"),
            get_height: sym!(lib, "gdk_pixbuf_get_height"),
            get_rowstride: sym!(lib, "gdk_pixbuf_get_rowstride"),
            get_n_channels: sym!(lib, "gdk_pixbuf_get_n_channels"),
            get_has_alpha: sym!(lib, "gdk_pixbuf_get_has_alpha"),
            get_bits_per_sample: sym!(lib, "gdk_pixbuf_get_bits_per_sample"),
            get_pixels: sym!(lib, "gdk_pixbuf_get_pixels"),
            object_unref: sym!(gobj, "g_object_unref"),
            error_free: sym!(glib, "g_error_free"),
            free: sym!(glib, "g_free"),
            new_from_data: sym!(lib, "gdk_pixbuf_new_from_data"),
            save_to_buffer: sym!(lib, "gdk_pixbuf_save_to_bufferv"),
        })
    })
    .as_ref()
}

/// Decodes any format a gdk-pixbuf loader handles.
fn decode_pixbuf(bytes: &[u8]) -> Option<DecodedImage> {
    let p = pixbuf()?;
    if bytes.is_empty() {
        return None;
    }
    let loader = (p.loader_new)();
    if loader.is_null() {
        return None;
    }
    let mut err: *mut c_void = std::ptr::null_mut();
    let wrote = (p.loader_write)(loader, bytes.as_ptr(), bytes.len(), &mut err) != 0;
    if !err.is_null() {
        (p.error_free)(err);
        err = std::ptr::null_mut();
    }
    let closed = (p.loader_close)(loader, &mut err) != 0;
    if !err.is_null() {
        (p.error_free)(err);
    }
    let pb = if wrote && closed { (p.loader_get_pixbuf)(loader) } else { std::ptr::null_mut() };
    let out = if pb.is_null() {
        None
    } else {
        let (w, h) = ((p.get_width)(pb), (p.get_height)(pb));
        let (stride, channels) = ((p.get_rowstride)(pb) as usize, (p.get_n_channels)(pb) as usize);
        let alpha = (p.get_has_alpha)(pb) != 0;
        let src = (p.get_pixels)(pb);
        if w <= 0 || h <= 0 || src.is_null() || (p.get_bits_per_sample)(pb) != 8 || channels < 3 {
            None
        } else {
            let (w, h) = (w as usize, h as usize);
            let mut rgba = Vec::with_capacity(w * h * 4);
            for y in 0..h {
                let row = unsafe { std::slice::from_raw_parts(src.add(y * stride), w * channels) };
                for px in row.chunks_exact(channels) {
                    rgba.extend_from_slice(&[px[0], px[1], px[2], if alpha && channels >= 4 { px[3] } else { 255 }]);
                }
            }
            Some(DecodedImage { width: w as u32, height: h as u32, rgba })
        }
    };
    (p.object_unref)(loader);
    out
}

/// Picks the largest PNG/JPEG-compressed entry of an ICNS file (`ic07`..`ic14`, `icp4`..),
/// which is what modern app icons contain.
fn icns_best_entry(bytes: &[u8]) -> Option<&[u8]> {
    if bytes.len() < 8 || &bytes[0..4] != b"icns" {
        return None;
    }
    let total = (u32::from_be_bytes(bytes[4..8].try_into().ok()?) as usize).min(bytes.len());
    let mut off = 8;
    let mut best: Option<(usize, &[u8])> = None;
    while off + 8 <= total {
        let len = u32::from_be_bytes(bytes[off + 4..off + 8].try_into().ok()?) as usize;
        if len < 8 || off + len > total {
            break;
        }
        let data = &bytes[off + 8..off + len];
        let is_png = data.starts_with(b"\x89PNG");
        let is_jp2 = data.starts_with(b"\x00\x00\x00\x0cjP  ") || data.starts_with(b"\xff\x4f\xff\x51");
        if is_png || is_jp2 {
            let dims = png_dimensions(data).map(|(w, h)| w as usize * h as usize).unwrap_or(data.len());
            if best.map(|(d, _)| dims > d).unwrap_or(true) {
                best = Some((dims, data));
            }
        }
        off += len;
    }
    best.map(|(_, d)| d)
}

fn png_dimensions(b: &[u8]) -> Option<(u32, u32)> {
    if b.len() >= 24 && b.starts_with(b"\x89PNG\r\n\x1a\n") && &b[12..16] == b"IHDR" {
        Some((u32::from_be_bytes(b[16..20].try_into().ok()?), u32::from_be_bytes(b[20..24].try_into().ok()?)))
    } else {
        None
    }
}

/// Decodes an encoded image (any gdk-pixbuf format, or ICNS).
pub fn decode_image(bytes: &[u8]) -> Option<DecodedImage> {
    if let Some(entry) = icns_best_entry(bytes) {
        return decode_pixbuf(entry);
    }
    decode_pixbuf(bytes)
}

/// Pixel dimensions of an encoded image without decoding all of it where the header says.
pub fn image_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    if let Some(d) = png_dimensions(bytes) {
        return Some(d);
    }
    if let Some(entry) = icns_best_entry(bytes) {
        return png_dimensions(entry).or_else(|| decode_pixbuf(entry).map(|d| (d.width, d.height)));
    }
    decode_pixbuf(bytes).map(|d| (d.width, d.height))
}


/// Encodes straight RGBA8 pixels as a PNG.
pub fn encode_png(w: u32, h: u32, rgba: &[u8]) -> Vec<u8> {
    obuntu_bridge_wayland::png_bytes(w, h, rgba)
}

/// Writes a picture in one of the formats gdk-pixbuf writes (`png`, `jpeg`, `tiff`, `bmp`), from
/// straight RGBA. `quality` is from 0 to 1 and only means something for JPEG.
pub fn encode(format: &str, w: u32, h: u32, rgba: &[u8], quality: Option<f64>) -> Option<Vec<u8>> {
    if w == 0 || h == 0 || rgba.len() < w as usize * h as usize * 4 {
        return None;
    }
    let p = pixbuf()?;
    // JPEG has no see-through parts: what is behind them is white, as on a page.
    let flat = format == "jpeg" || format == "bmp";
    let bytes: Vec<u8> = if flat {
        rgba.chunks_exact(4).flat_map(|p| [0, 1, 2].map(|i| ((p[i] as u32 * p[3] as u32 + 255 * (255 - p[3] as u32)) / 255) as u8)).collect()
    } else {
        rgba.to_vec()
    };
    let channels = if flat { 3 } else { 4 };
    let kind = std::ffi::CString::new(format).ok()?;
    let level = std::ffi::CString::new(((quality.unwrap_or(0.9).clamp(0.0, 1.0) * 100.0) as i32).to_string()).ok()?;
    let keys = [if format == "jpeg" { c"quality".as_ptr() } else { std::ptr::null() }, std::ptr::null()];
    let values = [if format == "jpeg" { level.as_ptr() } else { std::ptr::null() }, std::ptr::null()];
    let (mut out, mut len, mut error) = (std::ptr::null_mut::<u8>(), 0usize, std::ptr::null_mut::<c_void>());
    // SAFETY: `bytes` outlives the picture made over it; what comes back is freed with its own function.
    unsafe {
        let image = (p.new_from_data)(bytes.as_ptr(), 0, (channels == 4) as c_int, 8, w as c_int, h as c_int, (w * channels) as c_int, std::ptr::null(), std::ptr::null());
        if image.is_null() {
            return None;
        }
        let ok = (p.save_to_buffer)(image, &mut out, &mut len, kind.as_ptr(), keys.as_ptr(), values.as_ptr(), &mut error);
        (p.object_unref)(image);
        if !error.is_null() {
            (p.error_free)(error);
        }
        if ok == 0 || out.is_null() {
            return None;
        }
        let all = std::slice::from_raw_parts(out, len).to_vec();
        (p.free)(out.cast());
        Some(all)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A 2x1 RGBA PNG: one opaque red pixel and one half-transparent blue pixel.
    fn tiny_png() -> Vec<u8> {
        encode_png(2, 1, &[255, 0, 0, 255, 0, 0, 255, 128])
    }

    #[test]
    fn decodes_png_and_icns_wrapped_png() {
        if pixbuf().is_none() {
            eprintln!("gdk-pixbuf not installed; skipping decode test");
            return;
        }
        let png = tiny_png();
        let img = decode_image(&png).expect("png decodes");
        assert_eq!((img.width, img.height), (2, 1));
        assert_eq!(img.rgba, vec![255, 0, 0, 255, 0, 0, 255, 128]);
        let mut icns = b"icns".to_vec();
        let entry_len = 8 + png.len();
        icns.extend_from_slice(&((8 + entry_len) as u32).to_be_bytes());
        icns.extend_from_slice(b"ic07");
        icns.extend_from_slice(&(entry_len as u32).to_be_bytes());
        icns.extend_from_slice(&png);
        assert_eq!(decode_image(&icns).map(|d| (d.width, d.height)), Some((2, 1)));
        assert_eq!(image_dimensions(&icns), Some((2, 1)));
        assert!(decode_image(b"not an image").is_none());
    }
}

