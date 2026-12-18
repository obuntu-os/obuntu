//! CGImage, CGDataProvider, and ImageIO (PNG via libpng, JPEG via libjpeg-turbo).
use crate::cg_type_id;

use super::color::{self, rgba_of};
use super::geom::{CGPoint, CGRect, CGSize};
use super::native::{self, Native};
use super::obj;
use super::raster::{self, Fmt, Pix};
use crate::frameworks::corefoundation::cf::{self, data, string, url, CFTypeRef};
use std::sync::atomic::{AtomicU64, Ordering};

pub const SLOT_IMAGE: u16 = 4;
pub const SLOT_PROVIDER: u16 = 5;
pub const SLOT_SRC: u16 = 8;
pub const SLOT_DST: u16 = 9;
pub const SLOT_CONSUMER: u16 = 16;

pub const ALPHA_PREMUL_LAST: u32 = 1;
pub const ALPHA_PREMUL_FIRST: u32 = 2;
pub const ALPHA_LAST: u32 = 3;
pub const ALPHA_NONE_SKIP_LAST: u32 = 5;
pub const BYTE_ORDER_32_LITTLE: u32 = 0x2000;

#[derive(Clone)]
pub struct Provider {
    pub bytes: Vec<u8>,
    pub info: *mut std::ffi::c_void,
    pub release: Option<unsafe extern "C" fn(*mut std::ffi::c_void, *const u8, usize)>,
    pub external: bool,
}

#[derive(Clone)]
pub struct Image {
    pub w: u32,
    pub h: u32,
    pub bpc: usize,
    pub bpp: usize,
    pub bpr: usize,
    pub info: u32,
    pub space: CFTypeRef,
    pub provider: CFTypeRef,
    /// Straight RGBA8, row 0 is the top.
    pub rgba: Vec<u8>,
    pub mask: bool,
}

pub struct Source {
    pub bytes: Vec<u8>,
    pub kind: &'static str,
}
pub struct Dest {
    pub kind: String,
    pub url: Option<String>,
    pub data: CFTypeRef,
    pub images: Vec<CFTypeRef>,
}
pub struct Consumer {
    pub data: CFTypeRef,
}

unsafe impl Send for Provider {}
unsafe impl Sync for Provider {}

fn image_id() -> u16 {
    cg_type_id!(SLOT_IMAGE, image_destroy, image_eq, ptr_hash, image_desc)
}
fn prov_id() -> u16 {
    cg_type_id!(SLOT_PROVIDER, prov_destroy, ptr_eq, ptr_hash, prov_desc)
}
fn src_id() -> u16 {
    cg_type_id!(SLOT_SRC, src_destroy, ptr_eq, ptr_hash, src_desc)
}
fn dst_id() -> u16 {
    cg_type_id!(SLOT_DST, dst_destroy, ptr_eq, ptr_hash, dst_desc)
}
fn cons_id() -> u16 {
    cg_type_id!(SLOT_CONSUMER, cons_destroy, ptr_eq, ptr_hash, cons_desc)
}
fn ptr_eq(a: CFTypeRef, b: CFTypeRef) -> bool {
    a == b
}
fn ptr_hash(p: CFTypeRef) -> u64 {
    p as u64
}
fn image_destroy(p: CFTypeRef) {
    if let Some(im) = image_body(p) {
        cf::release(im.space);
        cf::release(im.provider);
    }
    obj::free::<Image>(p);
}
fn prov_destroy(p: CFTypeRef) {
    if let Some(pr) = prov_body(p) {
        if let Some(rel) = pr.release {
            unsafe { rel(pr.info, pr.bytes.as_ptr(), pr.bytes.len()) };
        }
    }
    obj::free::<Provider>(p);
}
fn src_destroy(p: CFTypeRef) {
    obj::free::<Source>(p);
}
fn dst_destroy(p: CFTypeRef) {
    if let Some(d) = dst_body(p) {
        for im in &d.images {
            cf::release(*im);
        }
        cf::release(d.data);
    }
    obj::free::<Dest>(p);
}
fn cons_destroy(p: CFTypeRef) {
    if let Some(c) = cons_body(p) {
        cf::release(c.data);
    }
    obj::free::<Consumer>(p);
}
fn image_eq(a: CFTypeRef, b: CFTypeRef) -> bool {
    a == b
}
fn image_desc(p: CFTypeRef) -> String {
    image_body(p).map(|i| format!("<CGImage {}x{}>", i.w, i.h)).unwrap_or_else(|| "<CGImage>".into())
}
fn prov_desc(_: CFTypeRef) -> String {
    "<CGDataProvider>".into()
}
fn src_desc(p: CFTypeRef) -> String {
    src_body(p).map(|s| format!("<CGImageSource {}>", s.kind)).unwrap_or_else(|| "<CGImageSource>".into())
}
fn dst_desc(_: CFTypeRef) -> String {
    "<CGImageDestination>".into()
}
fn cons_desc(_: CFTypeRef) -> String {
    "<CGDataConsumer>".into()
}

pub fn image_body(p: CFTypeRef) -> Option<&'static Image> {
    obj::body(p, image_id())
}
pub fn make_rgba_image(w: u32, h: u32, rgba: Vec<u8>) -> CFTypeRef {
    let space = unsafe { color::CGColorSpaceCreateDeviceRGB() };
    obj::adopt(image_id(), Image {
        w,
        h,
        bpc: 8,
        bpp: 32,
        bpr: (w as usize).saturating_mul(4),
        info: ALPHA_PREMUL_LAST | BYTE_ORDER_32_LITTLE,
        space,
        provider: std::ptr::null(),
        rgba,
        mask: false,
    })
}
fn prov_body(p: CFTypeRef) -> Option<&'static Provider> {
    obj::body(p, prov_id())
}
fn src_body(p: CFTypeRef) -> Option<&'static Source> {
    obj::body(p, src_id())
}
fn dst_body(p: CFTypeRef) -> Option<&'static Dest> {
    obj::body(p, dst_id())
}
fn cons_body(p: CFTypeRef) -> Option<&'static Consumer> {
    obj::body(p, cons_id())
}

pub fn provider_bytes(p: CFTypeRef) -> Option<Vec<u8>> {
    prov_body(p).map(|p| p.bytes.clone())
}

fn uti(name: &str) -> u64 {
    // cell address is the symbol
    string::immortal(name) as u64
}

fn const_str(cell: &'static AtomicU64, s: &'static str) -> u64 {
    if cell.load(Ordering::Acquire) == 0 {
        let _ = cell.compare_exchange(0, string::immortal(s) as u64, Ordering::Release, Ordering::Acquire);
    }
    cell as *const AtomicU64 as u64
}

pub unsafe extern "C" fn CGDataProviderCreateWithData(info: *mut std::ffi::c_void, ptr: *const u8, size: usize, release: Option<unsafe extern "C" fn(*mut std::ffi::c_void, *const u8, usize)>) -> CFTypeRef {
    if size > 0 && ptr.is_null() {
        return std::ptr::null();
    }
    let bytes = if size == 0 { Vec::new() } else { unsafe { std::slice::from_raw_parts(ptr, size).to_vec() } };
    obj::adopt(prov_id(), Provider { bytes, info, release, external: true })
}
pub unsafe extern "C" fn CGDataProviderCreateWithCFData(data: CFTypeRef) -> CFTypeRef {
    let bytes = data::bytes(data).unwrap_or_default();
    obj::adopt(prov_id(), Provider { bytes, info: std::ptr::null_mut(), release: None, external: false })
}
pub unsafe extern "C" fn CGDataProviderCreateWithFilename(name: *const i8) -> CFTypeRef {
    if name.is_null() {
        return std::ptr::null();
    }
    let c = unsafe { std::ffi::CStr::from_ptr(name) };
    let Ok(path) = c.to_str() else { return std::ptr::null() };
    let Ok(bytes) = std::fs::read(path) else { return std::ptr::null() };
    obj::adopt(prov_id(), Provider { bytes, info: std::ptr::null_mut(), release: None, external: false })
}
pub unsafe extern "C" fn CGDataProviderCreateWithURL(u: CFTypeRef) -> CFTypeRef {
    let Some(path) = url::fs_path(u) else { return std::ptr::null() };
    let Ok(bytes) = std::fs::read(path) else { return std::ptr::null() };
    obj::adopt(prov_id(), Provider { bytes, info: std::ptr::null_mut(), release: None, external: false })
}
pub unsafe extern "C" fn CGDataProviderCopyData(p: CFTypeRef) -> CFTypeRef {
    let Some(pr) = prov_body(p) else { return std::ptr::null() };
    data::create_bytes(&pr.bytes)
}
pub unsafe extern "C" fn CGDataProviderGetTypeID() -> usize {
    prov_id() as usize
}
pub unsafe extern "C" fn CGDataProviderRetain(p: CFTypeRef) -> CFTypeRef {
    cf::retain(p)
}
pub unsafe extern "C" fn CGDataProviderRelease(p: CFTypeRef) {
    cf::release(p);
}

fn image_from_rgba(w: u32, h: u32, rgba: Vec<u8>, info: u32, mask: bool) -> CFTypeRef {
    let space = if mask { color::device_gray() } else { color::device_rgb() };
    let bpr = w as usize * 4;
    let provider = unsafe { CGDataProviderCreateWithData(std::ptr::null_mut(), rgba.as_ptr(), rgba.len(), None) };
    obj::adopt(
        image_id(),
        Image { w, h, bpc: 8, bpp: 32, bpr, info, space, provider, rgba, mask },
    )
}

pub unsafe extern "C" fn CGImageCreate(w: usize, h: usize, bpc: usize, bpp: usize, bpr: usize, space: CFTypeRef, info: u32, provider: CFTypeRef, _decode: *const f64, _interp: bool, _intent: i32) -> CFTypeRef {
    let Some(pr) = prov_body(provider) else { return std::ptr::null() };
    let rgba = raw_to_rgba(w, h, bpc, bpp, bpr, info, &pr.bytes);
    let space = if space.is_null() { color::device_rgb() } else { cf::retain(space) };
    let provider = cf::retain(provider);
    obj::adopt(
        image_id(),
        Image { w: w as u32, h: h as u32, bpc, bpp, bpr, info, space, provider, rgba, mask: false },
    )
}

fn raw_to_rgba(w: usize, h: usize, _bpc: usize, bpp: usize, bpr: usize, info: u32, src: &[u8]) -> Vec<u8> {
    let mut out = vec![0u8; w * h * 4];
    let fmt = raster::fmt_of(_bpc, bpp, info);
    let pix_b = match fmt {
        Fmt::Gray => 1,
        Fmt::Rgb => 3,
        Fmt::Rgba { .. } => 4,
    };
    let bpr = if bpr == 0 { w * pix_b } else { bpr };
    for y in 0..h {
        for x in 0..w {
            let off = y * bpr + x * pix_b;
            if off + pix_b > src.len() {
                continue;
            }
            let px = raster::read_px(
                &Pix { w: w as i32, h: h as i32, stride: bpr, fmt, data: src.as_ptr() as *mut u8 },
                x as i32,
                y as i32,
            );
            // read_px returns premul. Unpremultiply into straight storage.
            let a = px[3];
            let (r, g, b) = if a == 0 || a == 255 {
                (px[0], px[1], px[2])
            } else {
                (((px[0] as u16 * 255) / a as u16) as u8, ((px[1] as u16 * 255) / a as u16) as u8, ((px[2] as u16 * 255) / a as u16) as u8)
            };
            let o = (y * w + x) * 4;
            out[o] = r;
            out[o + 1] = g;
            out[o + 2] = b;
            out[o + 3] = a;
        }
    }
    out
}

pub unsafe extern "C" fn CGImageCreateWithImageInRect(img: CFTypeRef, rect: CGRect) -> CFTypeRef {
    let Some(im) = image_body(img) else { return std::ptr::null() };
    let x0 = rect.origin.x.floor().max(0.0) as i32;
    let y0 = rect.origin.y.floor().max(0.0) as i32;
    let x1 = (rect.origin.x + rect.size.width).ceil().min(im.w as f64) as i32;
    let y1 = (rect.origin.y + rect.size.height).ceil().min(im.h as f64) as i32;
    if x1 <= x0 || y1 <= y0 {
        return std::ptr::null();
    }
    let w = (x1 - x0) as u32;
    let h = (y1 - y0) as u32;
    let mut rgba = vec![0u8; (w * h * 4) as usize];
    for y in 0..h {
        for x in 0..w {
            let s = (((y0 as u32 + y) * im.w + (x0 as u32 + x)) * 4) as usize;
            let d = ((y * w + x) * 4) as usize;
            rgba[d..d + 4].copy_from_slice(&im.rgba[s..s + 4]);
        }
    }
    image_from_rgba(w, h, rgba, im.info, im.mask)
}
pub unsafe extern "C" fn CGImageMaskCreate(w: usize, h: usize, bpc: usize, bpp: usize, bpr: usize, provider: CFTypeRef, _decode: *const f64, _interp: bool) -> CFTypeRef {
    let Some(pr) = prov_body(provider) else { return std::ptr::null() };
    let mut rgba = vec![0u8; w * h * 4];
    let bpr = if bpr == 0 { (w * bpp).div_ceil(8) } else { bpr };
    for y in 0..h {
        for x in 0..w {
            let off = y * bpr + x * bpp.max(8) / 8;
            let g = pr.bytes.get(off).copied().unwrap_or(0);
            let o = (y * w + x) * 4;
            rgba[o] = g;
            rgba[o + 1] = g;
            rgba[o + 2] = g;
            rgba[o + 3] = g;
        }
    }
    let _ = bpc;
    image_from_rgba(w as u32, h as u32, rgba, 0, true)
}
pub unsafe extern "C" fn CGImageGetWidth(p: CFTypeRef) -> usize {
    image_body(p).map(|i| i.w as usize).unwrap_or(0)
}
pub unsafe extern "C" fn CGImageGetHeight(p: CFTypeRef) -> usize {
    image_body(p).map(|i| i.h as usize).unwrap_or(0)
}
pub unsafe extern "C" fn CGImageGetBitsPerComponent(p: CFTypeRef) -> usize {
    image_body(p).map(|i| i.bpc).unwrap_or(0)
}
pub unsafe extern "C" fn CGImageGetBitsPerPixel(p: CFTypeRef) -> usize {
    image_body(p).map(|i| i.bpp).unwrap_or(0)
}
pub unsafe extern "C" fn CGImageGetBytesPerRow(p: CFTypeRef) -> usize {
    image_body(p).map(|i| i.bpr).unwrap_or(0)
}
pub unsafe extern "C" fn CGImageGetColorSpace(p: CFTypeRef) -> CFTypeRef {
    image_body(p).map(|i| i.space).unwrap_or(std::ptr::null())
}
pub unsafe extern "C" fn CGImageGetDataProvider(p: CFTypeRef) -> CFTypeRef {
    image_body(p).map(|i| i.provider).unwrap_or(std::ptr::null())
}
pub unsafe extern "C" fn CGImageGetBitmapInfo(p: CFTypeRef) -> u32 {
    image_body(p).map(|i| i.info).unwrap_or(0)
}
pub unsafe extern "C" fn CGImageGetAlphaInfo(p: CFTypeRef) -> u32 {
    image_body(p).map(|i| i.info & 0x1f).unwrap_or(0)
}
pub unsafe extern "C" fn CGImageGetTypeID() -> usize {
    image_id() as usize
}
pub unsafe extern "C" fn CGImageRetain(p: CFTypeRef) -> CFTypeRef {
    cf::retain(p)
}
pub unsafe extern "C" fn CGImageRelease(p: CFTypeRef) {
    cf::release(p);
}

#[repr(C)]
struct PngImage {
    opaque: *mut std::ffi::c_void,
    version: u32,
    width: u32,
    height: u32,
    format: u32,
    flags: u32,
    colormap_entries: u32,
    warning_or_error: u32,
    message: [u8; 64],
}

pub fn decode_encoded(bytes: &[u8]) -> Option<(u32, u32, Vec<u8>, &'static str)> {
    if bytes.len() >= 8 && bytes.starts_with(&[0x89, b'P', b'N', b'G']) {
        return decode_png(bytes).map(|(w, h, p)| (w, h, p, "public.png"));
    }
    if bytes.len() >= 3 && bytes[0] == 0xff && bytes[1] == 0xd8 && bytes[2] == 0xff {
        return decode_jpeg(bytes).map(|(w, h, p)| (w, h, p, "public.jpeg"));
    }
    if bytes.len() >= 4 && (bytes.starts_with(b"II*\0") || bytes.starts_with(b"MM\0*")) {
        return decode_tiff(bytes).map(|(w, h, p)| (w, h, p, "public.tiff"));
    }
    if bytes.len() >= 2 && bytes[0] == b'B' && bytes[1] == b'M' {
        return decode_bmp(bytes).map(|(w, h, p)| (w, h, p, "com.microsoft.bmp"));
    }
    None
}

/// Minimal Baseline TIFF decoder (little/big endian, uncompressed/PackBits/Deflate,
/// 8-bit grayscale/RGB/RGBA, single or multi-strip).
fn decode_tiff(b: &[u8]) -> Option<(u32, u32, Vec<u8>)> {
    if b.len() < 8 {
        return None;
    }
    let le = if &b[0..4] == b"II*\0" {
        true
    } else if &b[0..4] == b"MM\0*" {
        false
    } else {
        return None;
    };
    let r16 = |o: usize| -> Option<u16> {
        let s = b.get(o..o + 2)?;
        Some(if le { u16::from_le_bytes([s[0], s[1]]) } else { u16::from_be_bytes([s[0], s[1]]) })
    };
    let r32 = |o: usize| -> Option<u32> {
        let s = b.get(o..o + 4)?;
        Some(if le {
            u32::from_le_bytes([s[0], s[1], s[2], s[3]])
        } else {
            u32::from_be_bytes([s[0], s[1], s[2], s[3]])
        })
    };
    let read_vals = |ty: u16, count: u32, val_off: usize| -> Vec<u32> {
        let mut out = Vec::with_capacity(count.min(4096) as usize);
        let elem_sz = match ty {
            1 | 2 | 6 | 7 => 1usize,
            3 | 8 => 2usize,
            4 | 9 => 4usize,
            _ => return out,
        };
        let total = elem_sz.saturating_mul(count as usize);
        let base = if total <= 4 {
            val_off
        } else {
            match r32(val_off) {
                Some(off) => off as usize,
                None => return out,
            }
        };
        for i in 0..(count.min(4096) as usize) {
            let p = base + i * elem_sz;
            let v = match elem_sz {
                1 => b.get(p).copied().map(|x| x as u32),
                2 => r16(p).map(|x| x as u32),
                4 => r32(p),
                _ => None,
            };
            if let Some(v) = v {
                out.push(v);
            }
        }
        out
    };

    let ifd = r32(4)? as usize;
    let n_entries = r16(ifd)? as usize;
    let mut w = 0u32;
    let mut h = 0u32;
    let mut comp = 1u32;
    let mut photo = 2u32;
    let mut spp = 3u32;
    let mut offsets: Vec<u32> = Vec::new();
    let mut counts: Vec<u32> = Vec::new();
    let mut bps_ok = true;
    for i in 0..n_entries {
        let e = ifd + 2 + i * 12;
        if e + 12 > b.len() {
            break;
        }
        let tag = r16(e)?;
        let ty = r16(e + 2)?;
        let count = r32(e + 4)?;
        let vals = read_vals(ty, count, e + 8);
        match tag {
            256 => w = vals.first().copied().unwrap_or(0),
            257 => h = vals.first().copied().unwrap_or(0),
            258 => {
                if vals.iter().any(|&v| v != 8) {
                    bps_ok = false;
                }
            }
            259 => comp = vals.first().copied().unwrap_or(1),
            262 => photo = vals.first().copied().unwrap_or(2),
            273 => offsets = vals,
            277 => spp = vals.first().copied().unwrap_or(3),
            279 => counts = vals,
            _ => {}
        }
    }
    if !bps_ok || w == 0 || h == 0 || w > 16000 || h > 16000 || offsets.is_empty() {
        return None;
    }
    if !matches!(spp, 1 | 2 | 3 | 4) {
        return None;
    }
    let expected = (w as usize).checked_mul(h as usize)?.checked_mul(spp as usize)?;
    let mut raw = Vec::with_capacity(expected);
    for (idx, &off) in offsets.iter().enumerate() {
        let off = off as usize;
        let cnt = counts.get(idx).copied().unwrap_or_else(|| (b.len().saturating_sub(off)) as u32) as usize;
        let strip = b.get(off..off.saturating_add(cnt).min(b.len()))?;
        match comp {
            1 => raw.extend_from_slice(strip),
            32773 => {
                // PackBits RLE
                let mut i = 0;
                while i < strip.len() {
                    let n = strip[i] as i8;
                    i += 1;
                    if n >= 0 {
                        let k = (n as usize) + 1;
                        let end = (i + k).min(strip.len());
                        raw.extend_from_slice(&strip[i..end]);
                        i = end;
                    } else if n != -128 && i < strip.len() {
                        let k = ((-n) as usize) + 1;
                        let val = strip[i];
                        i += 1;
                        raw.resize(raw.len() + k, val);
                    }
                }
            }
            8 | 32946 => {
                // Deflate / zlib via frameworks::compression (dlopen libz)
                if let Some(dec) = crate::frameworks::compression::decompress_nsdata(3, strip) {
                    raw.extend_from_slice(&dec);
                } else {
                    return None;
                }
            }
            _ => return None,
        }
    }
    if raw.len() < expected {
        return None;
    }
    let npix = (w as usize) * (h as usize);
    let mut rgba = vec![255u8; npix * 4];
    match spp {
        4 => rgba.copy_from_slice(&raw[..npix * 4]),
        3 => {
            for i in 0..npix {
                rgba[i * 4] = raw[i * 3];
                rgba[i * 4 + 1] = raw[i * 3 + 1];
                rgba[i * 4 + 2] = raw[i * 3 + 2];
                rgba[i * 4 + 3] = 255;
            }
        }
        2 => {
            let inv = photo == 0;
            for i in 0..npix {
                let g = if inv { 255 - raw[i * 2] } else { raw[i * 2] };
                rgba[i * 4] = g;
                rgba[i * 4 + 1] = g;
                rgba[i * 4 + 2] = g;
                rgba[i * 4 + 3] = raw[i * 2 + 1];
            }
        }
        1 => {
            let inv = photo == 0;
            for i in 0..npix {
                let g = if inv { 255 - raw[i] } else { raw[i] };
                rgba[i * 4] = g;
                rgba[i * 4 + 1] = g;
                rgba[i * 4 + 2] = g;
                rgba[i * 4 + 3] = 255;
            }
        }
        _ => return None,
    }
    Some((w, h, rgba))
}

fn decode_png(bytes: &[u8]) -> Option<(u32, u32, Vec<u8>)> {
    let n = native::native();
    let begin = n.png_begin?;
    let finish = n.png_finish?;
    let free = n.png_free?;
    let mut img = PngImage {
        opaque: std::ptr::null_mut(),
        version: 1,
        width: 0,
        height: 0,
        format: 0,
        flags: 0,
        colormap_entries: 0,
        warning_or_error: 0,
        message: [0; 64],
    };
    let ok = unsafe { begin(&mut img as *mut PngImage as *mut u8, bytes.as_ptr(), bytes.len()) };
    if ok == 0 || img.width == 0 || img.height == 0 || img.width > 16000 || img.height > 16000 {
        unsafe { free(&mut img as *mut PngImage as *mut u8) };
        return None;
    }
    img.format = 3; // RGBA, associated alpha
    let mut buf = vec![0u8; (img.width as usize) * (img.height as usize) * 4];
    let stride = img.width as i32 * 4;
    let ok = unsafe { finish(&mut img as *mut PngImage as *mut u8, std::ptr::null(), buf.as_mut_ptr(), stride, std::ptr::null_mut()) };
    unsafe { free(&mut img as *mut PngImage as *mut u8) };
    if ok == 0 {
        return None;
    }
    // unpremultiply associated alpha into straight RGBA
    for px in buf.chunks_exact_mut(4) {
        let a = px[3];
        if a != 0 && a != 255 {
            px[0] = ((px[0] as u16 * 255) / a as u16).min(255) as u8;
            px[1] = ((px[1] as u16 * 255) / a as u16).min(255) as u8;
            px[2] = ((px[2] as u16 * 255) / a as u16).min(255) as u8;
        }
    }
    Some((img.width, img.height, buf))
}

extern "C" {
    fn setjmp(env: *mut u64) -> i32;
    fn longjmp(env: *mut u64, val: i32) -> !;
    fn free(p: *mut std::ffi::c_void);
}

std::thread_local! {
    static JPEG_JMP: std::cell::Cell<*mut u64> = const { std::cell::Cell::new(std::ptr::null_mut()) };
}

unsafe extern "C" fn jpeg_error_exit(_cinfo: *mut u8) {
    let env = JPEG_JMP.with(|c| c.get());
    if !env.is_null() {
        longjmp(env, 1);
    }
}

fn decode_jpeg(bytes: &[u8]) -> Option<(u32, u32, Vec<u8>)> {
    let n = native::native();
    let create = n.jpg_create_dec?;
    let stderr_fn = n.jpg_std_err?;
    let mem_src = n.jpg_mem_src?;
    let read_hdr = n.jpg_read_hdr?;
    let start = n.jpg_start_dec?;
    let read_rows = n.jpg_read_rows?;
    let finish = n.jpg_finish_dec?;
    let destroy = n.jpg_destroy_dec?;
    decode_jpeg_inner(bytes, create, stderr_fn, mem_src, read_hdr, start, read_rows, finish, destroy)
}

#[inline(never)]
fn decode_jpeg_inner(
    bytes: &[u8],
    create: native::JpegCreate,
    stderr_fn: native::JpegStdErr,
    mem_src: native::JpegMemSrc,
    read_hdr: native::JpegReadHdr,
    start: native::JpegStartDec,
    read_rows: native::JpegReadRows,
    finish: native::JpegFinishDec,
    destroy: native::JpegDestroy,
) -> Option<(u32, u32, Vec<u8>)> {
    let mut err = vec![0u8; 168];
    let mut cinfo = vec![0u8; 656];
    let err_p = unsafe { stderr_fn(err.as_mut_ptr()) };
    if err_p.is_null() {
        return None;
    }
    // override error_exit (first function pointer)
    unsafe { *(err_p as *mut usize) = jpeg_error_exit as usize };
    unsafe { *(cinfo.as_mut_ptr() as *mut *mut u8) = err_p };
    let mut jmp = [0u64; 32];
    JPEG_JMP.with(|c| c.set(jmp.as_mut_ptr()));
    let jumped = unsafe { setjmp(jmp.as_mut_ptr()) };
    if jumped != 0 {
        unsafe { destroy(cinfo.as_mut_ptr()) };
        JPEG_JMP.with(|c| c.set(std::ptr::null_mut()));
        return None;
    }
    unsafe { create(cinfo.as_mut_ptr(), 80, 0x290) };
    unsafe { mem_src(cinfo.as_mut_ptr(), bytes.as_ptr(), bytes.len() as u64) };
    let hdr = unsafe { read_hdr(cinfo.as_mut_ptr(), 1) };
    if hdr != 1 && hdr != 2 {
        unsafe { destroy(cinfo.as_mut_ptr()) };
        return None;
    }
    unsafe { *(cinfo.as_mut_ptr().add(64) as *mut i32) = 12 }; // JCS_EXT_RGBA
    if unsafe { start(cinfo.as_mut_ptr()) } == 0 {
        unsafe { destroy(cinfo.as_mut_ptr()) };
        return None;
    }
    let w = unsafe { *(cinfo.as_ptr().add(136) as *const u32) };
    let h = unsafe { *(cinfo.as_ptr().add(140) as *const u32) };
    if w == 0 || h == 0 || w > 16000 || h > 16000 {
        unsafe { destroy(cinfo.as_mut_ptr()) };
        return None;
    }
    let mut buf = vec![0u8; (w as usize) * (h as usize) * 4];
    loop {
        let y = unsafe { *(cinfo.as_ptr().add(168) as *const u32) };
        if y >= h {
            break;
        }
        let row = unsafe { buf.as_mut_ptr().add(y as usize * w as usize * 4) };
        let mut rows = [row];
        let n = unsafe { read_rows(cinfo.as_mut_ptr(), rows.as_mut_ptr(), 1) };
        if n == 0 {
            break;
        }
    }
    unsafe { finish(cinfo.as_mut_ptr()) };
    unsafe { destroy(cinfo.as_mut_ptr()) };
    JPEG_JMP.with(|c| c.set(std::ptr::null_mut()));
    Some((w, h, buf))
}

pub fn encode_png(w: u32, h: u32, rgba: &[u8]) -> Option<Vec<u8>> {
    let n = native::native();
    let write = n.png_write?;
    let mut img = PngImage {
        opaque: std::ptr::null_mut(),
        version: 1,
        width: w,
        height: h,
        format: 3,
        flags: 0,
        colormap_entries: 0,
        warning_or_error: 0,
        message: [0; 64],
    };
    let mut size: usize = 0;
    let ok = unsafe { write(&mut img as *mut PngImage as *mut u8, std::ptr::null_mut(), &mut size, 0, rgba.as_ptr(), (w * 4) as i32, std::ptr::null()) };
    if ok == 0 || size == 0 {
        return None;
    }
    let mut buf = vec![0u8; size];
    let ok = unsafe { write(&mut img as *mut PngImage as *mut u8, buf.as_mut_ptr(), &mut size, 0, rgba.as_ptr(), (w * 4) as i32, std::ptr::null()) };
    if ok == 0 {
        return None;
    }
    buf.truncate(size);
    Some(buf)
}

pub fn encode_jpeg(w: u32, h: u32, rgba: &[u8]) -> Option<Vec<u8>> {
    let n = native::native();
    encode_jpeg_inner(w, h, rgba, n)
}

#[inline(never)]
fn encode_jpeg_inner(w: u32, h: u32, rgba: &[u8], n: &Native) -> Option<Vec<u8>> {
    let create = n.jpg_create_enc?;
    let stderr_fn = n.jpg_std_err?;
    let mem_dst = n.jpg_mem_dst?;
    let set_def = n.jpg_set_def?;
    let set_qual = n.jpg_set_qual?;
    let start = n.jpg_start_enc?;
    let write_rows = n.jpg_write_rows?;
    let finish = n.jpg_finish_enc?;
    let destroy = n.jpg_destroy_enc?;
    let mut err = vec![0u8; 168];
    let mut cinfo = vec![0u8; 584];
    let err_p = unsafe { stderr_fn(err.as_mut_ptr()) };
    if err_p.is_null() {
        return None;
    }
    unsafe { *(err_p as *mut usize) = jpeg_error_exit as usize };
    unsafe { *(cinfo.as_mut_ptr() as *mut *mut u8) = err_p };
    let mut jmp = [0u64; 32];
    JPEG_JMP.with(|c| c.set(jmp.as_mut_ptr()));
    if unsafe { setjmp(jmp.as_mut_ptr()) } != 0 {
        unsafe { destroy(cinfo.as_mut_ptr()) };
        JPEG_JMP.with(|c| c.set(std::ptr::null_mut()));
        return None;
    }
    unsafe { create(cinfo.as_mut_ptr(), 80, 584) };
    let mut out_ptr: *mut u8 = std::ptr::null_mut();
    let mut out_size: u64 = 0;
    unsafe { mem_dst(cinfo.as_mut_ptr(), &mut out_ptr, &mut out_size) };
    unsafe {
        *(cinfo.as_mut_ptr().add(48) as *mut u32) = w;
        *(cinfo.as_mut_ptr().add(52) as *mut u32) = h;
        *(cinfo.as_mut_ptr().add(56) as *mut i32) = 4;
        *(cinfo.as_mut_ptr().add(60) as *mut i32) = 12;
    }
    unsafe { set_def(cinfo.as_mut_ptr()) };
    unsafe { set_qual(cinfo.as_mut_ptr(), 90, 1) };
    unsafe { start(cinfo.as_mut_ptr(), 1) };
    for y in 0..h {
        let row = unsafe { rgba.as_ptr().add(y as usize * w as usize * 4) as *mut u8 };
        let mut rows = [row];
        unsafe { write_rows(cinfo.as_mut_ptr(), rows.as_mut_ptr(), 1) };
    }
    unsafe { finish(cinfo.as_mut_ptr()) };
    let bytes = if out_ptr.is_null() || out_size == 0 {
        None
    } else {
        Some(unsafe { std::slice::from_raw_parts(out_ptr, out_size as usize).to_vec() })
    };
    if !out_ptr.is_null() {
        unsafe { free(out_ptr as *mut std::ffi::c_void) };
    }
    unsafe { destroy(cinfo.as_mut_ptr()) };
    JPEG_JMP.with(|c| c.set(std::ptr::null_mut()));
    bytes
}

fn decode_bmp(bytes: &[u8]) -> Option<(u32, u32, Vec<u8>)> {
    if bytes.len() < 54 {
        return None;
    }
    let off = u32::from_le_bytes(bytes[10..14].try_into().ok()?) as usize;
    let w = i32::from_le_bytes(bytes[18..22].try_into().ok()?) as i32;
    let h = i32::from_le_bytes(bytes[22..26].try_into().ok()?);
    let bits = u16::from_le_bytes(bytes[28..30].try_into().ok()?);
    if w <= 0 || h == 0 || w > 16000 || h.abs() > 16000 {
        return None;
    }
    let bottom_up = h > 0;
    let h = h.unsigned_abs();
    let w = w as u32;
    if bits != 24 && bits != 32 {
        return None;
    }
    let row_raw = (w as usize * (bits as usize / 8) + 3) & !3;
    let mut rgba = vec![0u8; (w * h) as usize * 4];
    for y in 0..h {
        let src_y = if bottom_up { h - 1 - y } else { y };
        let row = off + src_y as usize * row_raw;
        for x in 0..w as usize {
            let s = row + x * (bits as usize / 8);
            if s + 3 > bytes.len() && bits == 32 || s + 2 >= bytes.len() {
                continue;
            }
            let b = bytes[s];
            let g = bytes.get(s + 1).copied().unwrap_or(0);
            let r = bytes.get(s + 2).copied().unwrap_or(0);
            let a = if bits == 32 { bytes.get(s + 3).copied().unwrap_or(255) } else { 255 };
            let d = (y as usize * w as usize + x) * 4;
            rgba[d] = r;
            rgba[d + 1] = g;
            rgba[d + 2] = b;
            rgba[d + 3] = a;
        }
    }
    Some((w, h, rgba))
}

pub unsafe extern "C" fn CGImageSourceCreateWithData(data: CFTypeRef, _opts: CFTypeRef) -> CFTypeRef {
    let Some(bytes) = data::bytes(data) else { return std::ptr::null() };
    let kind = decode_encoded(&bytes).map(|(_, _, _, k)| k).unwrap_or("public.data");
    obj::adopt(src_id(), Source { bytes, kind })
}
pub unsafe extern "C" fn CGImageSourceCreateWithURL(u: CFTypeRef, opts: CFTypeRef) -> CFTypeRef {
    let Some(path) = url::fs_path(u) else { return std::ptr::null() };
    let Ok(bytes) = std::fs::read(path) else { return std::ptr::null() };
    let data = data::create_bytes(&bytes);
    let src = CGImageSourceCreateWithData(data, opts);
    cf::release(data);
    src
}
pub unsafe extern "C" fn CGImageSourceCreateWithDataProvider(p: CFTypeRef, opts: CFTypeRef) -> CFTypeRef {
    let Some(pr) = prov_body(p) else { return std::ptr::null() };
    let data = data::create_bytes(&pr.bytes);
    let src = CGImageSourceCreateWithData(data, opts);
    cf::release(data);
    src
}
pub unsafe extern "C" fn CGImageSourceGetCount(p: CFTypeRef) -> usize {
    if src_body(p).is_some() { 1 } else { 0 }
}
pub unsafe extern "C" fn CGImageSourceGetType(p: CFTypeRef) -> CFTypeRef {
    src_body(p).map(|s| string::from_str(s.kind)).unwrap_or(std::ptr::null())
}
pub unsafe extern "C" fn CGImageSourceCreateImageAtIndex(p: CFTypeRef, index: usize, _opts: CFTypeRef) -> CFTypeRef {
    if index != 0 {
        return std::ptr::null();
    }
    let Some(s) = src_body(p) else { return std::ptr::null() };
    let Some((w, h, rgba, _)) = decode_encoded(&s.bytes) else { return std::ptr::null() };
    image_from_rgba(w, h, rgba, ALPHA_PREMUL_LAST, false)
}
pub unsafe extern "C" fn CGImageSourceCopyPropertiesAtIndex(p: CFTypeRef, _index: usize, _opts: CFTypeRef) -> CFTypeRef {
    let Some(s) = src_body(p) else { return std::ptr::null() };
    let Some((w, h, _, kind)) = decode_encoded(&s.bytes) else { return std::ptr::null() };
    let k1 = string::from_str("PixelWidth");
    let k2 = string::from_str("PixelHeight");
    let k3 = string::from_str("UTI");
    let v1 = cf::number::make_i64(w as i64);
    let v2 = cf::number::make_i64(h as i64);
    let v3 = string::from_str(kind);
    let d = cf::dict::create_typed(&[k1, k2, k3], &[v1, v2, v3]);
    for p in [k1, k2, k3, v1, v2, v3] {
        cf::release(p);
    }
    d
}
pub unsafe extern "C" fn CGImageSourceCreateThumbnailAtIndex(p: CFTypeRef, index: usize, _opts: CFTypeRef) -> CFTypeRef {
    CGImageSourceCreateImageAtIndex(p, index, std::ptr::null())
}
pub unsafe extern "C" fn CGImageSourceGetTypeID() -> usize {
    src_id() as usize
}

pub unsafe extern "C" fn CGImageDestinationCreateWithData(data: CFTypeRef, typ: CFTypeRef, _count: usize, _opts: CFTypeRef) -> CFTypeRef {
    let kind = string::to_string(typ).unwrap_or_else(|| "public.png".into());
    obj::adopt(dst_id(), Dest { kind, url: None, data: cf::retain(data), images: Vec::new() })
}
pub unsafe extern "C" fn CGImageDestinationCreateWithURL(u: CFTypeRef, typ: CFTypeRef, count: usize, opts: CFTypeRef) -> CFTypeRef {
    let path = url::fs_path(u);
    let d = CGImageDestinationCreateWithData(std::ptr::null(), typ, count, opts);
    if let Some(body) = dst_body(d) {
        // body is immutable through & — url is in the struct and we need mut. Recreate.
        let _ = body;
    }
    if d.is_null() {
        return std::ptr::null();
    }
    // replace by building directly
    cf::release(d);
    let kind = string::to_string(typ).unwrap_or_else(|| "public.png".into());
    obj::adopt(dst_id(), Dest { kind, url: path, data: std::ptr::null(), images: Vec::new() })
}
pub unsafe extern "C" fn CGImageDestinationAddImage(dst: CFTypeRef, image: CFTypeRef, _props: CFTypeRef) {
    // Dest.images needs mut. Store image pointer by transmuting through a mutex-less trick:
    // we put images in a side table keyed by pointer because Dest was stored without Mutex.
    add_dest_image(dst, image);
}
pub unsafe extern "C" fn CGImageDestinationAddImageFromSource(dst: CFTypeRef, src: CFTypeRef, index: usize, props: CFTypeRef) {
    let img = CGImageSourceCreateImageAtIndex(src, index, std::ptr::null());
    if !img.is_null() {
        CGImageDestinationAddImage(dst, img, props);
        cf::release(img);
    }
}
pub unsafe extern "C" fn CGImageGetDecode(_img: CFTypeRef) -> *const f64 {
    std::ptr::null()
}
pub unsafe extern "C" fn CGImageGetRenderingIntent(_img: CFTypeRef) -> i32 {
    0 // kCGRenderingIntentDefault
}
pub unsafe extern "C" fn CGImageGetShouldInterpolate(_img: CFTypeRef) -> bool {
    true
}
pub unsafe extern "C" fn CGImageDestinationFinalize(dst: CFTypeRef) -> bool {
    finalize_dest(dst)
}
pub unsafe extern "C" fn CGImageDestinationGetTypeID() -> usize {
    dst_id() as usize
}

use std::sync::Mutex;
static DEST_EXTRA: Mutex<Vec<(usize, Vec<usize>)>> = Mutex::new(Vec::new());

fn add_dest_image(dst: CFTypeRef, image: CFTypeRef) {
    if dst_body(dst).is_none() || image_body(image).is_none() {
        return;
    }
    let mut g = DEST_EXTRA.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(slot) = g.iter_mut().find(|s| s.0 == dst as usize) {
        slot.1.push(cf::retain(image) as usize);
    } else {
        g.push((dst as usize, vec![cf::retain(image) as usize]));
    }
}
fn finalize_dest(dst: CFTypeRef) -> bool {
    let Some(d) = dst_body(dst) else { return false };
    let images = {
        let mut g = DEST_EXTRA.lock().unwrap_or_else(|e| e.into_inner());
        g.iter().find(|s| s.0 == dst as usize).map(|s| s.1.clone()).unwrap_or_default()
    };
    let imref = images.first().copied().map(|p| p as CFTypeRef).or_else(|| d.images.first().copied());
    let Some(imref) = imref else { return false };
    let Some(im) = image_body(imref) else { return false };
    let encoded = if d.kind.contains("jpeg") || d.kind.contains("jpg") {
        encode_jpeg(im.w, im.h, &im.rgba)
    } else {
        encode_png(im.w, im.h, &im.rgba)
    };
    let Some(bytes) = encoded else { return false };
    if let Some(path) = &d.url {
        if std::fs::write(path, &bytes).is_err() {
            return false;
        }
    }
    if !d.data.is_null() {
        data::append_slice(d.data, &bytes);
    }
    true
}

pub unsafe extern "C" fn CGDataConsumerCreateWithCFData(data: CFTypeRef) -> CFTypeRef {
    obj::adopt(cons_id(), Consumer { data: cf::retain(data) })
}
pub unsafe extern "C" fn CGImageCreateWithPNGDataProvider(p: CFTypeRef, _decode: *const f64, _interp: bool, _intent: i32) -> CFTypeRef {
    let Some(pr) = prov_body(p) else { return std::ptr::null() };
    let Some((w, h, rgba)) = decode_png(&pr.bytes) else { return std::ptr::null() };
    image_from_rgba(w, h, rgba, ALPHA_LAST, false)
}
pub unsafe extern "C" fn CGImageCreateWithJPEGDataProvider(p: CFTypeRef, _decode: *const f64, _interp: bool, _intent: i32) -> CFTypeRef {
    let Some(pr) = prov_body(p) else { return std::ptr::null() };
    let Some((w, h, rgba)) = decode_jpeg(&pr.bytes) else { return std::ptr::null() };
    image_from_rgba(w, h, rgba, ALPHA_NONE_SKIP_LAST, false)
}

pub fn sample_image(img: &Image, fx: f64, fy: f64, bilinear: bool) -> [u8; 4] {
    if img.w == 0 || img.h == 0 {
        return [0, 0, 0, 0];
    }
    if !bilinear {
        let x = fx.floor().clamp(0.0, img.w as f64 - 1.0) as u32;
        let y = fy.floor().clamp(0.0, img.h as f64 - 1.0) as u32;
        let o = ((y * img.w + x) * 4) as usize;
        return [img.rgba[o], img.rgba[o + 1], img.rgba[o + 2], img.rgba[o + 3]];
    }
    let x = fx.clamp(0.0, img.w as f64 - 1.0);
    let y = fy.clamp(0.0, img.h as f64 - 1.0);
    let x0 = x.floor() as u32;
    let y0 = y.floor() as u32;
    let x1 = (x0 + 1).min(img.w - 1);
    let y1 = (y0 + 1).min(img.h - 1);
    let tx = x - x0 as f64;
    let ty = y - y0 as f64;
    let at = |x: u32, y: u32| {
        let o = ((y * img.w + x) * 4) as usize;
        [img.rgba[o] as f64, img.rgba[o + 1] as f64, img.rgba[o + 2] as f64, img.rgba[o + 3] as f64]
    };
    let a = at(x0, y0);
    let b = at(x1, y0);
    let c = at(x0, y1);
    let d = at(x1, y1);
    let mut o = [0u8; 4];
    for i in 0..4 {
        let v = a[i] * (1.0 - tx) * (1.0 - ty) + b[i] * tx * (1.0 - ty) + c[i] * (1.0 - tx) * ty + d[i] * tx * ty;
        o[i] = v.round() as u8;
    }
    o
}

pub fn lookup(n: &str) -> Option<u64> {
    Some(match n {
        "CGDataProviderCreateWithData" => CGDataProviderCreateWithData as u64,
        "CGDataProviderCreateWithCFData" => CGDataProviderCreateWithCFData as u64,
        "CGDataProviderCreateWithFilename" => CGDataProviderCreateWithFilename as u64,
        "CGDataProviderCreateWithURL" => CGDataProviderCreateWithURL as u64,
        "CGDataProviderCopyData" => CGDataProviderCopyData as u64,
        "CGDataProviderGetTypeID" => CGDataProviderGetTypeID as u64,
        "CGDataProviderRetain" => CGDataProviderRetain as u64,
        "CGDataProviderRelease" => CGDataProviderRelease as u64,
        "CGImageCreate" => CGImageCreate as u64,
        "CGImageCreateWithImageInRect" => CGImageCreateWithImageInRect as u64,
        "CGImageCreateWithPNGDataProvider" => CGImageCreateWithPNGDataProvider as u64,
        "CGImageCreateWithJPEGDataProvider" => CGImageCreateWithJPEGDataProvider as u64,
        "CGImageMaskCreate" => CGImageMaskCreate as u64,
        "CGImageGetWidth" => CGImageGetWidth as u64,
        "CGImageGetHeight" => CGImageGetHeight as u64,
        "CGImageGetBitsPerComponent" => CGImageGetBitsPerComponent as u64,
        "CGImageGetBitsPerPixel" => CGImageGetBitsPerPixel as u64,
        "CGImageGetBytesPerRow" => CGImageGetBytesPerRow as u64,
        "CGImageGetColorSpace" => CGImageGetColorSpace as u64,
        "CGImageGetDataProvider" => CGImageGetDataProvider as u64,
        "CGImageGetBitmapInfo" => CGImageGetBitmapInfo as u64,
        "CGImageGetAlphaInfo" => CGImageGetAlphaInfo as u64,
        "CGImageGetDecode" => CGImageGetDecode as u64,
        "CGImageGetRenderingIntent" => CGImageGetRenderingIntent as u64,
        "CGImageGetShouldInterpolate" => CGImageGetShouldInterpolate as u64,
        "CGImageGetTypeID" => CGImageGetTypeID as u64,
        "CGImageRetain" => CGImageRetain as u64,
        "CGImageRelease" => CGImageRelease as u64,
        "CGImageSourceCreateWithData" => CGImageSourceCreateWithData as u64,
        "CGImageSourceCreateWithURL" => CGImageSourceCreateWithURL as u64,
        "CGImageSourceCreateWithDataProvider" => CGImageSourceCreateWithDataProvider as u64,
        "CGImageSourceGetCount" => CGImageSourceGetCount as u64,
        "CGImageSourceGetType" => CGImageSourceGetType as u64,
        "CGImageSourceCreateImageAtIndex" => CGImageSourceCreateImageAtIndex as u64,
        "CGImageSourceCopyPropertiesAtIndex" => CGImageSourceCopyPropertiesAtIndex as u64,
        "CGImageSourceCreateThumbnailAtIndex" => CGImageSourceCreateThumbnailAtIndex as u64,
        "CGImageSourceGetTypeID" => CGImageSourceGetTypeID as u64,
        "CGImageDestinationCreateWithData" => CGImageDestinationCreateWithData as u64,
        "CGImageDestinationCreateWithURL" => CGImageDestinationCreateWithURL as u64,
        "CGImageDestinationAddImage" => CGImageDestinationAddImage as u64,
        "CGImageDestinationAddImageFromSource" => CGImageDestinationAddImageFromSource as u64,
        "CGImageDestinationFinalize" => CGImageDestinationFinalize as u64,
        "CGImageDestinationGetTypeID" => CGImageDestinationGetTypeID as u64,
        "CGDataConsumerCreateWithCFData" => CGDataConsumerCreateWithCFData as u64,
        "kCGImagePropertyGIFDictionary" => {
            static C: AtomicU64 = AtomicU64::new(0);
            const_str(&C, "kCGImagePropertyGIFDictionary")
        }
        "kCGImagePropertyGIFUnclampedDelayTime" => {
            static C: AtomicU64 = AtomicU64::new(0);
            const_str(&C, "kCGImagePropertyGIFUnclampedDelayTime")
        }
        "kCGImageSourceShouldAllowFloat" => {
            static C: AtomicU64 = AtomicU64::new(0);
            const_str(&C, "kCGImageSourceShouldAllowFloat")
        }
        "kCGImageSourceShouldCache" => {
            static C: AtomicU64 = AtomicU64::new(0);
            const_str(&C, "kCGImageSourceShouldCache")
        }
        "kCGImageDestinationLossyCompressionQuality" => {
            static C: AtomicU64 = AtomicU64::new(0);
            const_str(&C, "kCGImageDestinationLossyCompressionQuality")
        }
        "kCGImagePropertyPixelWidth" => {
            static C: AtomicU64 = AtomicU64::new(0);
            const_str(&C, "PixelWidth")
        }
        "kCGImagePropertyPixelHeight" => {
            static C: AtomicU64 = AtomicU64::new(0);
            const_str(&C, "PixelHeight")
        }
        "kCGImageSourceCreateThumbnailFromImageAlways" => {
            static C: AtomicU64 = AtomicU64::new(0);
            const_str(&C, "kCGImageSourceCreateThumbnailFromImageAlways")
        }
        "kCGImageSourceCreateThumbnailWithTransform" => {
            static C: AtomicU64 = AtomicU64::new(0);
            const_str(&C, "kCGImageSourceCreateThumbnailWithTransform")
        }
        "kCGImageSourceThumbnailMaxPixelSize" => {
            static C: AtomicU64 = AtomicU64::new(0);
            const_str(&C, "kCGImageSourceThumbnailMaxPixelSize")
        }
        "kCGImagePropertyExifDictionary" => {
            static C: AtomicU64 = AtomicU64::new(0);
            const_str(&C, "{Exif}")
        }
        "kCGImagePropertyExifUserComment" => {
            static C: AtomicU64 = AtomicU64::new(0);
            const_str(&C, "UserComment")
        }
        "kCGImagePropertyGIFDelayTime" => {
            static C: AtomicU64 = AtomicU64::new(0);
            const_str(&C, "DelayTime")
        }
        "kCGImageSourceCreateThumbnailFromImageIfAbsent" => {
            static C: AtomicU64 = AtomicU64::new(0);
            const_str(&C, "kCGImageSourceCreateThumbnailFromImageIfAbsent")
        }
        "kCGImageSourceShouldCacheImmediately" => {
            static C: AtomicU64 = AtomicU64::new(0);
            const_str(&C, "kCGImageSourceShouldCacheImmediately")
        }
        "kCGImageSourceTypeIdentifierHint" => {
            static C: AtomicU64 = AtomicU64::new(0);
            const_str(&C, "kCGImageSourceTypeIdentifierHint")
        }
        "kUTTypePNG" => {
            static C: AtomicU64 = AtomicU64::new(0);
            const_str(&C, "public.png")
        }
        "kUTTypeJPEG" => {
            static C: AtomicU64 = AtomicU64::new(0);
            const_str(&C, "public.jpeg")
        }
        _ => return None,
    })
}

#[allow(dead_code)]
fn _uti(s: &str) -> u64 {
    uti(s)
}
#[allow(dead_code)]
fn _rgba(c: CFTypeRef) -> [f64; 4] {
    rgba_of(c)
}
#[allow(dead_code)]
fn _pt() -> CGPoint {
    CGPoint { x: 0.0, y: 0.0 }
}
#[allow(dead_code)]
fn _sz() -> CGSize {
    CGSize { width: 0.0, height: 0.0 }
}
