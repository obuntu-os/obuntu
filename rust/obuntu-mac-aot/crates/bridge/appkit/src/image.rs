//! AppKit `NSImage`, `NSImageRep`, and `NSBitmapImageRep` backed by real image header parsing,
//! backing RGBA bitmap buffers, and `obuntu-bridge-cg::CGImage`.

use crate::extra_classes::{add_class_method, add_method, reg_class};
use crate::state::{extract_string, store};
use obuntu_abi_foundation::collections::nsarray_from_vec;
use obuntu_abi_foundation::init_foundation_classes;
use obuntu_abi_foundation::strings::nsstring_from_str;
use obuntu_abi_foundation::values::{nsdata_from_bytes, nsdata_to_vec};
use obuntu_abi_objc::runtime::{
    class_createInstance, objc_getClass, objc_msgSend, ObjcClass,
};
use obuntu_abi_objc::selector::intern_sel;
use obuntu_bridge_cg::cg_drawing::cg_image_retain;
use obuntu_bridge_cg::{CGImage, CGRect, CGSize};
use std::collections::HashMap;
use std::ffi::{c_char, c_void};
use std::sync::{Mutex, OnceLock};

#[derive(Clone)]
pub struct ImageRepState {
    pub pixels_wide: u32,
    pub pixels_high: u32,
    pub size: CGSize,
    pub bits_per_sample: usize,
    pub bits_per_pixel: usize,
    pub bytes_per_row: usize,
    pub has_alpha: bool,
    pub raw_bytes: Vec<u8>,
    pub bitmap_rgba: Box<[u8]>,
    pub cg_image: usize,
}

impl ImageRepState {
    fn new_rgba(w: u32, h: u32, raw_bytes: Vec<u8>, rgba: Option<Vec<u8>>) -> Self {
        let pw = w.clamp(1, 8192);
        let ph = h.clamp(1, 8192);
        let bpr = (pw as usize) * 4;
        let expected = bpr * (ph as usize);
        let buf = match rgba {
            Some(mut v) if v.len() >= expected => {
                v.truncate(expected);
                v.into_boxed_slice()
            }
            Some(mut v) => {
                v.resize(expected, 255);
                v.into_boxed_slice()
            }
            None => vec![0u8; expected].into_boxed_slice(),
        };
        Self {
            pixels_wide: pw,
            pixels_high: ph,
            size: CGSize { width: pw as f64, height: ph as f64 },
            bits_per_sample: 8,
            bits_per_pixel: 32,
            bytes_per_row: bpr,
            has_alpha: true,
            raw_bytes,
            bitmap_rgba: buf,
            cg_image: 0,
        }
    }

    fn ensure_cg_image(&mut self) -> *mut c_void {
        if self.cg_image != 0 {
            return self.cg_image as *mut c_void;
        }
        let img = Box::into_raw(Box::new(CGImage {
            width: self.pixels_wide,
            height: self.pixels_high,
            rgba: self.bitmap_rgba.to_vec(),
        })) as *mut c_void;
        cg_image_retain(img);
        self.cg_image = img as usize;
        img
    }
}

#[derive(Clone)]
pub struct ImageState {
    pub name: Option<String>,
    pub size: CGSize,
    pub is_template: bool,
    pub raw_bytes: Vec<u8>,
    pub representations: Vec<usize>,
    pub cg_image: usize,
}

impl Default for ImageState {
    fn default() -> Self {
        Self {
            name: None,
            size: CGSize { width: 16.0, height: 16.0 },
            is_template: false,
            raw_bytes: Vec::new(),
            representations: Vec::new(),
            cg_image: 0,
        }
    }
}

#[derive(Default)]
struct ImageStore {
    images: HashMap<usize, ImageState>,
    reps: HashMap<usize, ImageRepState>,
}

static IMAGE_STORE: OnceLock<Mutex<ImageStore>> = OnceLock::new();

fn img_store() -> &'static Mutex<ImageStore> {
    IMAGE_STORE.get_or_init(|| Mutex::new(ImageStore::default()))
}

// --- Image Header Parsers ---

fn parse_png_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.len() >= 24 && &bytes[0..8] == b"\x89PNG\r\n\x1a\n" {
        let w = u32::from_be_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]);
        let h = u32::from_be_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]);
        if w > 0 && h > 0 {
            return Some((w, h));
        }
    }
    None
}

fn parse_jpeg_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.len() < 4 || bytes[0] != 0xff || bytes[1] != 0xd8 {
        return None;
    }
    let mut i = 2usize;
    while i + 3 < bytes.len() {
        if bytes[i] != 0xff {
            i += 1;
            continue;
        }
        while i < bytes.len() && bytes[i] == 0xff {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        let marker = bytes[i];
        i += 1;
        if marker == 0xd9 || marker == 0xda {
            break;
        }
        if (0xd0..=0xd8).contains(&marker) || marker == 0x01 {
            continue;
        }
        if i + 2 > bytes.len() {
            break;
        }
        let seg_len = u16::from_be_bytes([bytes[i], bytes[i + 1]]) as usize;
        if seg_len < 2 || i + seg_len > bytes.len() {
            break;
        }
        let is_sof = matches!(
            marker,
            0xc0..=0xc3 | 0xc5..=0xc7 | 0xc9..=0xcb | 0xcd..=0xcf
        );
        if is_sof && seg_len >= 7 && i + 7 <= bytes.len() {
            let h = u16::from_be_bytes([bytes[i + 3], bytes[i + 4]]) as u32;
            let w = u16::from_be_bytes([bytes[i + 5], bytes[i + 6]]) as u32;
            if w > 0 && h > 0 {
                return Some((w, h));
            }
        }
        i += seg_len;
    }
    Some((16, 16))
}

fn parse_gif_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.len() >= 10 && &bytes[0..4] == b"GIF8" {
        let w = u16::from_le_bytes([bytes[6], bytes[7]]) as u32;
        let h = u16::from_le_bytes([bytes[8], bytes[9]]) as u32;
        if w > 0 && h > 0 {
            return Some((w, h));
        }
    }
    None
}

fn parse_bmp_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.len() >= 26 && &bytes[0..2] == b"BM" {
        let w = i32::from_le_bytes([bytes[18], bytes[19], bytes[20], bytes[21]]).unsigned_abs();
        let h = i32::from_le_bytes([bytes[22], bytes[23], bytes[24], bytes[25]]).unsigned_abs();
        if w > 0 && h > 0 {
            return Some((w, h));
        }
    }
    None
}

fn parse_tiff_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.len() < 8 {
        return None;
    }
    let le = if &bytes[0..4] == b"II\x2a\x00" {
        true
    } else if &bytes[0..4] == b"MM\x00\x2a" {
        false
    } else {
        return None;
    };
    let rd16 = |off: usize| -> u16 {
        if le {
            u16::from_le_bytes([bytes[off], bytes[off + 1]])
        } else {
            u16::from_be_bytes([bytes[off], bytes[off + 1]])
        }
    };
    let rd32 = |off: usize| -> u32 {
        if le {
            u32::from_le_bytes([bytes[off], bytes[off + 1], bytes[off + 2], bytes[off + 3]])
        } else {
            u32::from_be_bytes([bytes[off], bytes[off + 1], bytes[off + 2], bytes[off + 3]])
        }
    };
    let ifd = rd32(4) as usize;
    if ifd + 2 > bytes.len() {
        return Some((16, 16));
    }
    let count = rd16(ifd) as usize;
    let mut w = 0u32;
    let mut h = 0u32;
    for idx in 0..count {
        let e = ifd + 2 + idx * 12;
        if e + 12 > bytes.len() {
            break;
        }
        let tag = rd16(e);
        let ty = rd16(e + 2);
        let val = if ty == 3 { rd16(e + 8) as u32 } else { rd32(e + 8) };
        if tag == 256 {
            w = val;
        } else if tag == 257 {
            h = val;
        }
    }
    if w > 0 && h > 0 {
        Some((w, h))
    } else {
        Some((16, 16))
    }
}

fn parse_icns_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.len() < 8 || &bytes[0..4] != b"icns" {
        return None;
    }
    let mut off = 8usize;
    let mut best = 0u32;
    while off + 8 <= bytes.len() {
        let kind = &bytes[off..off + 4];
        let sz = u32::from_be_bytes([bytes[off + 4], bytes[off + 5], bytes[off + 6], bytes[off + 7]]) as usize;
        if sz < 8 || off + sz > bytes.len() {
            break;
        }
        let payload = &bytes[off + 8..off + sz];
        if let Some((pw, _)) = parse_png_dimensions(payload) {
            best = best.max(pw);
        } else {
            let dim = match kind {
                b"is32" | b"icp4" => 16,
                b"il32" | b"icp5" | b"ic11" => 32,
                b"icp6" | b"ic12" => 64,
                b"it32" | b"ic07" => 128,
                b"ic08" | b"ic13" => 256,
                b"ic09" | b"ic14" => 512,
                b"ic10" => 1024,
                _ => 0,
            };
            best = best.max(dim);
        }
        off += sz;
    }
    if best > 0 {
        Some((best, best))
    } else {
        Some((64, 64))
    }
}

pub fn parse_image_dimensions(bytes: &[u8]) -> (u32, u32) {
    if let Some(d) = parse_png_dimensions(bytes) {
        return d;
    }
    if let Some(d) = parse_jpeg_dimensions(bytes) {
        return d;
    }
    if let Some(d) = parse_gif_dimensions(bytes) {
        return d;
    }
    if let Some(d) = parse_bmp_dimensions(bytes) {
        return d;
    }
    if let Some(d) = parse_tiff_dimensions(bytes) {
        return d;
    }
    if let Some(d) = parse_icns_dimensions(bytes) {
        return d;
    }
    (16, 16)
}

fn extract_data_bytes(data: *const c_void) -> Option<Vec<u8>> {
    if data.is_null() {
        return None;
    }
    if let Some(v) = nsdata_to_vec(data) {
        return Some(v);
    }
    let len = objc_msgSend(data as *mut c_void, intern_sel("length"), 0, 0, 0, 0) as usize;
    if len == 0 {
        return Some(Vec::new());
    }
    let ptr = objc_msgSend(data as *mut c_void, intern_sel("bytes"), 0, 0, 0, 0) as *const u8;
    if ptr.is_null() {
        return Some(Vec::new());
    }
    Some(unsafe { std::slice::from_raw_parts(ptr, len) }.to_vec())
}

pub(crate) fn encode_minimal_tiff(width: u32, height: u32, rgba: &[u8]) -> Vec<u8> {
    let w = width.clamp(1, 16384);
    let h = height.clamp(1, 16384);
    let pixel_bytes = (w as usize) * (h as usize) * 4;
    let ifd_offset = 8u32;
    let num_entries = 10u16;
    let bps_offset = ifd_offset + 2 + (num_entries as u32) * 12 + 4;
    let strip_offset = bps_offset + 8;
    let mut out = Vec::with_capacity(strip_offset as usize + pixel_bytes);
    out.extend_from_slice(b"II");
    out.extend_from_slice(&42u16.to_le_bytes());
    out.extend_from_slice(&ifd_offset.to_le_bytes());
    out.extend_from_slice(&num_entries.to_le_bytes());
    let push_entry = |buf: &mut Vec<u8>, tag: u16, ty: u16, cnt: u32, val: u32| {
        buf.extend_from_slice(&tag.to_le_bytes());
        buf.extend_from_slice(&ty.to_le_bytes());
        buf.extend_from_slice(&cnt.to_le_bytes());
        buf.extend_from_slice(&val.to_le_bytes());
    };
    push_entry(&mut out, 256, 4, 1, w); // ImageWidth
    push_entry(&mut out, 257, 4, 1, h); // ImageLength
    push_entry(&mut out, 258, 3, 4, bps_offset); // BitsPerSample
    push_entry(&mut out, 259, 3, 1, 1); // Compression = None
    push_entry(&mut out, 262, 3, 1, 2); // PhotometricInterpretation = RGB
    push_entry(&mut out, 273, 4, 1, strip_offset); // StripOffsets
    push_entry(&mut out, 277, 3, 1, 4); // SamplesPerPixel = 4
    push_entry(&mut out, 278, 4, 1, h); // RowsPerStrip
    push_entry(&mut out, 279, 4, 1, pixel_bytes as u32); // StripByteCounts
    push_entry(&mut out, 338, 3, 1, 2); // ExtraSamples = Unassociated Alpha
    out.extend_from_slice(&0u32.to_le_bytes()); // Next IFD = 0
    for _ in 0..4 {
        out.extend_from_slice(&8u16.to_le_bytes());
    }
    if rgba.len() >= pixel_bytes {
        out.extend_from_slice(&rgba[..pixel_bytes]);
    } else {
        out.extend_from_slice(rgba);
        out.resize(strip_offset as usize + pixel_bytes, 255);
    }
    out
}

fn create_bitmap_rep_with_state(mut rep_state: ImageRepState) -> *mut c_void {
    let cls = objc_getClass(b"NSBitmapImageRep\0".as_ptr() as *const c_char);
    let rep = class_createInstance(cls, 0);
    let _ = rep_state.ensure_cg_image();
    img_store().lock().unwrap().reps.insert(rep as usize, rep_state);
    rep
}

fn ensure_image_rep_and_cg(img_ptr: usize) -> (usize, *mut c_void, CGSize) {
    let existing = {
        let st = img_store().lock().unwrap();
        st.images.get(&img_ptr).cloned()
    };
    let mut ist = existing.unwrap_or_default();
    if ist.representations.is_empty() {
        let pw = (ist.size.width.round() as u32).clamp(1, 8192);
        let ph = (ist.size.height.round() as u32).clamp(1, 8192);
        let rgba = if ist.cg_image != 0 {
            Some(unsafe { (*(ist.cg_image as *const CGImage)).rgba.clone() })
        } else {
            None
        };
        let mut rep_st = ImageRepState::new_rgba(pw, ph, ist.raw_bytes.clone(), rgba);
        if ist.cg_image != 0 {
            rep_st.cg_image = ist.cg_image;
        }
        let cg = rep_st.ensure_cg_image();
        let rep = create_bitmap_rep_with_state(rep_st);
        ist.representations.push(rep as usize);
        ist.cg_image = cg as usize;
        img_store().lock().unwrap().images.insert(img_ptr, ist.clone());
        return (rep as usize, cg, ist.size);
    }
    let first_rep = ist.representations[0];
    let cg = if ist.cg_image != 0 {
        ist.cg_image as *mut c_void
    } else {
        let mut st = img_store().lock().unwrap();
        let cg_ptr = st
            .reps
            .get_mut(&first_rep)
            .map(|r| r.ensure_cg_image())
            .unwrap_or_else(|| {
                let pw = (ist.size.width.round() as u32).clamp(1, 8192);
                let ph = (ist.size.height.round() as u32).clamp(1, 8192);
                let c = Box::into_raw(Box::new(CGImage {
                    width: pw,
                    height: ph,
                    rgba: vec![255u8; (pw as usize) * (ph as usize) * 4],
                })) as *mut c_void;
                cg_image_retain(c);
                c
            });
        if let Some(entry) = st.images.get_mut(&img_ptr) {
            entry.cg_image = cg_ptr as usize;
        }
        cg_ptr
    };
    (first_rep, cg, ist.size)
}

/// Decodes encoded image data into a bitmap representation; nil for data no decoder reads.
fn init_image_from_bytes(obj: *mut c_void, bytes: Vec<u8>) -> *mut c_void {
    let Some(img) = obuntu_bridge_cg::image_decode::decode_image(&bytes) else {
        let scale = ARTWORK_SCALE as f64;
        let Some(art) = obuntu_bridge_assets::vector::render(&bytes, scale) else { return std::ptr::null_mut() };
        let size = CGSize { width: art.width as f64 / scale, height: art.height as f64 / scale };
        return init_image_from_rgba(obj, art.width, art.height, art.rgba, size);
    };
    let (w, h) = (img.width, img.height);
    let sz = CGSize { width: w as f64, height: h as f64 };
    let mut rep_state = ImageRepState::new_rgba(w, h, bytes.clone(), Some(img.rgba));
    let cg = rep_state.ensure_cg_image();
    let rep = create_bitmap_rep_with_state(rep_state);
    let ist = ImageState {
        name: None,
        size: sz,
        is_template: false,
        raw_bytes: bytes,
        representations: vec![rep as usize],
        cg_image: cg as usize,
    };
    img_store().lock().unwrap().images.insert(obj as usize, ist);
    store().lock().unwrap().images.insert(obj as usize, (sz.width, sz.height));
    obj
}

/// Initialises `obj` as an image of `size` points backed by one `w`x`h` RGBA bitmap.
pub(crate) fn init_image_from_rgba(obj: *mut c_void, w: u32, h: u32, rgba: Vec<u8>, size: CGSize) -> *mut c_void {
    let mut rep_state = ImageRepState::new_rgba(w, h, Vec::new(), Some(rgba));
    rep_state.size = size;
    let cg = rep_state.ensure_cg_image();
    let rep = create_bitmap_rep_with_state(rep_state);
    let ist = ImageState {
        name: None,
        size,
        is_template: false,
        raw_bytes: Vec::new(),
        representations: vec![rep as usize],
        cg_image: cg as usize,
    };
    img_store().lock().unwrap().images.insert(obj as usize, ist);
    store().lock().unwrap().images.insert(obj as usize, (size.width, size.height));
    obj
}

/// `+imageWithSize:flipped:drawingHandler:`: renders the handler into a bitmap of the
/// image's size with an `NSGraphicsContext` current, as AppKit does when it first draws
/// the image.
extern "C-unwind" fn img_with_size_handler(cls: *mut c_void, _sel: *const c_char, w: f64, h: f64, flipped: bool, handler: *mut c_void) -> *mut c_void {
    let (wf, hf) = (if w.is_finite() { w.clamp(0.0, 8192.0) } else { 0.0 }, if h.is_finite() { h.clamp(0.0, 8192.0) } else { 0.0 });
    // Two pixels for each point, for screens that are that fine.
    let fine = if wf.max(hf) <= 4096.0 { 2.0 } else { 1.0 };
    let (pw, ph) = ((wf * fine).ceil().max(1.0) as u32, (hf * fine).ceil().max(1.0) as u32);
    let mut ctx = obuntu_bridge_cg::CGContext::new(pw, ph);
    ctx.scale_ctm(fine, fine);
    if !flipped {
        ctx.translate_ctm(0.0, hf);
        ctx.scale_ctm(1.0, -1.0);
    }
    let ctx = Box::into_raw(Box::new(ctx));
    let gfx_cls = objc_getClass(c"NSGraphicsContext".as_ptr()) as *mut c_void;
    let gfx = objc_msgSend(gfx_cls, intern_sel("graphicsContextWithCGContext:flipped:"), ctx as usize, flipped as usize, 0, 0);
    let prev = objc_msgSend(gfx_cls, intern_sel("currentContext"), 0, 0, 0, 0);
    objc_msgSend(gfx_cls, intern_sel("setCurrentContext:"), gfx as usize, 0, 0, 0);
    if (handler as usize) >= 0x1000 {
        let invoke = unsafe { *((handler as *const usize).add(2)) };
        if invoke >= 0x1000 {
            let rect = obuntu_abi_darwin::guest_call::GuestRect { x: 0.0, y: 0.0, w: wf, h: hf };
            obuntu_abi_darwin::guest_call::call_c_with_rect(invoke, &[handler as u64], rect);
        }
    }
    objc_msgSend(gfx_cls, intern_sel("setCurrentContext:"), prev as usize, 0, 0, 0);
    let ctx = unsafe { Box::from_raw(ctx) };
    let rgba = ctx.pixels().to_vec();
    let img = class_createInstance(cls as *const ObjcClass, 0);
    init_image_from_rgba(img, pw, ph, rgba, CGSize { width: wf, height: hf });
    obuntu_abi_objc::dispatch::objc_autorelease(img)
}

fn path_from_url_or_string(ptr: *const c_void) -> String {
    if ptr.is_null() {
        return String::new();
    }
    let path_obj = objc_msgSend(ptr as *mut c_void, intern_sel("path"), 0, 0, 0, 0);
    if !path_obj.is_null() {
        let p = extract_string(path_obj);
        if !p.is_empty() {
            return p;
        }
    }
    let s = extract_string(ptr);
    s.strip_prefix("file://").unwrap_or(&s).to_owned()
}

// --- NSImage ObjC IMPs ---

/// Images loaded by `+imageNamed:`, kept for the life of the process as AppKit does.
/// The compiled asset catalog in a bundle's resources.
pub(crate) fn bundle_catalog(bundle: *mut c_void) -> Option<std::sync::Arc<obuntu_bridge_assets::Catalog>> {
    if bundle.is_null() {
        return None;
    }
    let dir = extract_string(objc_msgSend(bundle, intern_sel("resourcePath"), 0, 0, 0, 0));
    (!dir.is_empty()).then(|| obuntu_bridge_assets::catalog(&std::path::Path::new(&dir).join("Assets.car"))).flatten()
}

/// Artwork is taken at two pixels per point, so it stays sharp on scaled displays.
const ARTWORK_SCALE: u16 = 2;

/// A new image (+1) for the asset `name` of `bundle`'s catalog, or null.
pub(crate) fn catalog_image(bundle: *mut c_void, name: &str) -> *mut c_void {
    let Some(catalog) = bundle_catalog(bundle) else { return std::ptr::null_mut() };
    let dark = crate::color::is_dark_appearance();
    let new = || class_createInstance(objc_getClass(c"NSImage".as_ptr()), 0);
    let img = if let Some(a) = catalog.image(name, ARTWORK_SCALE, dark) {
        let size = CGSize { width: a.width as f64 / a.scale, height: a.height as f64 / a.scale };
        let img = init_image_from_rgba(new(), a.width, a.height, a.rgba, size);
        if a.intent == obuntu_bridge_assets::RenderingIntent::Template {
            objc_msgSend(img, intern_sel("setTemplate:"), 1, 0, 0, 0);
        }
        img
    } else if let Some((file, scale)) = catalog.encoded_image(name, ARTWORK_SCALE, dark) {
        let Some(d) = obuntu_bridge_cg::image_decode::decode_image(&file) else { return std::ptr::null_mut() };
        let size = CGSize { width: d.width as f64 / scale, height: d.height as f64 / scale };
        init_image_from_rgba(new(), d.width, d.height, d.rgba, size)
    } else {
        return std::ptr::null_mut();
    };
    if let Some(st) = img_store().lock().unwrap().images.get_mut(&(img as usize)) {
        st.name = Some(name.to_owned());
    }
    img
}

fn named_images() -> &'static Mutex<HashMap<String, usize>> {
    static N: OnceLock<Mutex<HashMap<String, usize>>> = OnceLock::new();
    N.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Has images be looked up again: they may be others in the dark.
pub(crate) fn forget_named_images() {
    named_images().lock().unwrap().clear();
}

/// Finds the file for an image name in the main bundle's resources: the name as given if
/// it has an extension, else each image type AppKit loads (preferring `@2x` artwork).
fn named_image_path(name: &str) -> Option<String> {
    if name.starts_with('/') {
        return std::path::Path::new(name).is_file().then(|| name.to_string());
    }
    let bundle_cls = objc_getClass(c"NSBundle".as_ptr()) as *mut c_void;
    let bundle = objc_msgSend(bundle_cls, intern_sel("mainBundle"), 0, 0, 0, 0);
    if bundle.is_null() {
        return None;
    }
    let lookup = |stem: &str, ext: &str| -> Option<String> {
        let (s, e) = (nsstring_from_str(stem), nsstring_from_str(ext));
        let p = objc_msgSend(bundle, intern_sel("pathForResource:ofType:"), s as usize, e as usize, 0, 0);
        obuntu_abi_objc::dispatch::objc_release(s);
        obuntu_abi_objc::dispatch::objc_release(e);
        let path = extract_string(p);
        (!p.is_null() && !path.is_empty()).then_some(path)
    };
    let path = std::path::Path::new(name);
    if let (Some(stem), Some(ext)) = (path.file_stem(), path.extension()) {
        return lookup(&stem.to_string_lossy(), &ext.to_string_lossy());
    }
    for ext in ["png", "tiff", "tif", "pdf", "jpg", "jpeg", "gif", "icns", "heic", "bmp", "webp", "svg"] {
        for stem in [format!("{name}@2x"), name.to_string()] {
            if let Some(p) = lookup(&stem, ext) {
                return Some(p);
            }
        }
    }
    None
}

/// `+imageNamed:`: the cached image of that name; else the application icon for
/// `NSApplicationIcon`, the main bundle's asset catalog, or the named file in its
/// resources; else nil.
extern "C-unwind" fn img_image_named(cls: *mut c_void, _sel: *const c_char, name: *const c_void) -> *mut c_void {
    let name_str = extract_string(name);
    if name_str.is_empty() {
        return std::ptr::null_mut();
    }
    if let Some(&img) = named_images().lock().unwrap().get(&name_str) {
        return img as *mut c_void;
    }
    if name_str == "NSApplicationIcon" {
        let app_cls = objc_getClass(c"NSApplication".as_ptr()) as *mut c_void;
        let app = objc_msgSend(app_cls, intern_sel("sharedApplication"), 0, 0, 0, 0);
        return objc_msgSend(app, intern_sel("applicationIconImage"), 0, 0, 0, 0);
    }
    let main = objc_msgSend(objc_getClass(c"NSBundle".as_ptr()) as *mut c_void, intern_sel("mainBundle"), 0, 0, 0, 0);
    let from_catalog = catalog_image(main, &name_str);
    if !from_catalog.is_null() {
        named_images().lock().unwrap().insert(name_str, from_catalog as usize);
        return from_catalog;
    }
    let Some(path) = named_image_path(&name_str) else {
        let art = crate::symbols::system_image(&name_str);
        if !art.is_null() {
            named_images().lock().unwrap().insert(name_str, obuntu_abi_objc::dispatch::objc_retain(art) as usize);
        }
        return art;
    };
    let Ok(bytes) = std::fs::read(&path) else { return std::ptr::null_mut() };
    let cls = if cls.is_null() { objc_getClass(c"NSImage".as_ptr()) } else { cls as *const ObjcClass };
    let inst = class_createInstance(cls, 0);
    if init_image_from_bytes(inst, bytes).is_null() {
        return std::ptr::null_mut();
    }
    if let Some(st) = img_store().lock().unwrap().images.get_mut(&(inst as usize)) {
        st.name = Some(name_str.clone());
    }
    named_images().lock().unwrap().insert(name_str, inst as usize);
    inst
}

extern "C-unwind" fn img_init(obj: *mut c_void, _sel: *const c_char) -> *mut c_void {
    let sz = CGSize { width: 0.0, height: 0.0 };
    img_store().lock().unwrap().images.entry(obj as usize).or_insert_with(|| ImageState {
        size: sz,
        ..ImageState::default()
    });
    store().lock().unwrap().images.entry(obj as usize).or_insert((0.0, 0.0));
    obj
}

extern "C-unwind" fn img_init_with_size(obj: *mut c_void, _sel: *const c_char, w: f64, h: f64) -> *mut c_void {
    let wf = if w.is_finite() && w >= 0.0 && w <= 16384.0 { w } else { 16.0 };
    let hf = if h.is_finite() && h >= 0.0 && h <= 16384.0 { h } else { 16.0 };
    let sz = CGSize { width: wf, height: hf };
    img_store().lock().unwrap().images.insert(
        obj as usize,
        ImageState {
            size: sz,
            ..ImageState::default()
        },
    );
    store().lock().unwrap().images.insert(obj as usize, (wf, hf));
    obj
}

extern "C-unwind" fn img_init_with_data(obj: *mut c_void, _sel: *const c_char, data: *const c_void) -> *mut c_void {
    let Some(bytes) = extract_data_bytes(data) else {
        return std::ptr::null_mut();
    };
    if bytes.is_empty() {
        return std::ptr::null_mut();
    }
    init_image_from_bytes(obj, bytes)
}

extern "C-unwind" fn img_init_with_file(obj: *mut c_void, _sel: *const c_char, path: *const c_void) -> *mut c_void {
    let p = extract_string(path);
    if p.is_empty() {
        return std::ptr::null_mut();
    }
    match std::fs::read(&p) {
        Ok(bytes) if !bytes.is_empty() => init_image_from_bytes(obj, bytes),
        _ => std::ptr::null_mut(),
    }
}

extern "C-unwind" fn img_init_with_url(obj: *mut c_void, _sel: *const c_char, url: *const c_void) -> *mut c_void {
    let p = path_from_url_or_string(url);
    if p.is_empty() {
        return std::ptr::null_mut();
    }
    match std::fs::read(&p) {
        Ok(bytes) if !bytes.is_empty() => init_image_from_bytes(obj, bytes),
        _ => std::ptr::null_mut(),
    }
}

extern "C-unwind" fn img_init_with_cgimage_size(
    obj: *mut c_void,
    _sel: *const c_char,
    cg_img: *mut c_void,
    w: f64,
    h: f64,
) -> *mut c_void {
    let (cw, ch, rgba) = if !cg_img.is_null() {
        cg_image_retain(cg_img);
        let c = unsafe { &*(cg_img as *const CGImage) };
        (c.width.max(1), c.height.max(1), Some(c.rgba.clone()))
    } else {
        (16, 16, None)
    };
    let wf = if w.is_finite() && w > 0.0 { w } else { cw as f64 };
    let hf = if h.is_finite() && h > 0.0 { h } else { ch as f64 };
    let sz = CGSize { width: wf, height: hf };
    let mut rep_state = ImageRepState::new_rgba(cw, ch, Vec::new(), rgba);
    if !cg_img.is_null() {
        rep_state.cg_image = cg_img as usize;
    }
    let final_cg = rep_state.ensure_cg_image();
    let rep = create_bitmap_rep_with_state(rep_state);
    img_store().lock().unwrap().images.insert(
        obj as usize,
        ImageState {
            name: None,
            size: sz,
            is_template: false,
            raw_bytes: Vec::new(),
            representations: vec![rep as usize],
            cg_image: final_cg as usize,
        },
    );
    store().lock().unwrap().images.insert(obj as usize, (wf, hf));
    obj
}

extern "C-unwind" fn img_size(obj: *mut c_void, _sel: *const c_char) -> CGSize {
    img_store()
        .lock()
        .unwrap()
        .images
        .get(&(obj as usize))
        .map(|s| s.size)
        .unwrap_or(CGSize { width: 16.0, height: 16.0 })
}

extern "C-unwind" fn img_set_size(obj: *mut c_void, _sel: *const c_char, w: f64, h: f64) {
    if !w.is_finite() || !h.is_finite() {
        return;
    }
    let wf = w.max(0.0);
    let hf = h.max(0.0);
    let mut st = img_store().lock().unwrap();
    let entry = st.images.entry(obj as usize).or_default();
    entry.size = CGSize { width: wf, height: hf };
    drop(st);
    store().lock().unwrap().images.insert(obj as usize, (wf, hf));
}

extern "C-unwind" fn img_is_valid(_obj: *mut c_void, _sel: *const c_char) -> usize {
    1
}

extern "C-unwind" fn img_is_template(obj: *mut c_void, _sel: *const c_char) -> usize {
    usize::from(
        img_store()
            .lock()
            .unwrap()
            .images
            .get(&(obj as usize))
            .map(|s| s.is_template)
            .unwrap_or(false),
    )
}

extern "C-unwind" fn img_set_template(obj: *mut c_void, _sel: *const c_char, flag: usize) {
    img_store()
        .lock()
        .unwrap()
        .images
        .entry(obj as usize)
        .or_default()
        .is_template = flag != 0;
}

extern "C-unwind" fn img_representations(obj: *mut c_void, _sel: *const c_char) -> *mut c_void {
    let _ = ensure_image_rep_and_cg(obj as usize);
    let reps: Vec<*mut c_void> = img_store()
        .lock()
        .unwrap()
        .images
        .get(&(obj as usize))
        .map(|s| s.representations.iter().map(|&p| p as *mut c_void).collect())
        .unwrap_or_default();
    init_foundation_classes();
    nsarray_from_vec(reps)
}

extern "C-unwind" fn img_add_representation(obj: *mut c_void, _sel: *const c_char, rep: *mut c_void) {
    if rep.is_null() {
        return;
    }
    let mut st = img_store().lock().unwrap();
    let rep_size = st.reps.get(&(rep as usize)).map(|r| r.size);
    let rep_cg = st.reps.get(&(rep as usize)).map(|r| r.cg_image).unwrap_or(0);
    let entry = st.images.entry(obj as usize).or_default();
    if !entry.representations.contains(&(rep as usize)) {
        entry.representations.push(rep as usize);
    }
    if let Some(rsz) = rep_size {
        if entry.size.width == 0.0 && entry.size.height == 0.0 {
            entry.size = rsz;
        }
    }
    if entry.cg_image == 0 && rep_cg != 0 {
        entry.cg_image = rep_cg;
    }
}

extern "C-unwind" fn img_add_representations(obj: *mut c_void, _sel: *const c_char, arr: *mut c_void) {
    if arr.is_null() {
        return;
    }
    let count = objc_msgSend(arr, intern_sel("count"), 0, 0, 0, 0) as usize;
    let obj_at = intern_sel("objectAtIndex:");
    for i in 0..count {
        let rep = objc_msgSend(arr, obj_at, i, 0, 0, 0);
        if !rep.is_null() {
            img_add_representation(obj, std::ptr::null(), rep);
        }
    }
}

extern "C-unwind" fn img_remove_representation(obj: *mut c_void, _sel: *const c_char, rep: *mut c_void) {
    if let Some(entry) = img_store().lock().unwrap().images.get_mut(&(obj as usize)) {
        entry.representations.retain(|&r| r != rep as usize);
    }
}

extern "C-unwind" fn img_best_representation(
    obj: *mut c_void,
    _sel: *const c_char,
    _ctx: *mut c_void,
    _hints: *mut c_void,
) -> *mut c_void {
    let (rep, _, _) = ensure_image_rep_and_cg(obj as usize);
    rep as *mut c_void
}

extern "C-unwind" fn img_cgimage_for_proposed_rect(
    obj: *mut c_void,
    _sel: *const c_char,
    proposed_rect: *mut CGRect,
    _ctx: *mut c_void,
    _hints: *mut c_void,
) -> *mut c_void {
    let (_, cg, sz) = ensure_image_rep_and_cg(obj as usize);
    if !proposed_rect.is_null() {
        let r = unsafe { &mut *proposed_rect };
        if r.size.width <= 0.0 || r.size.height <= 0.0 {
            *r = CGRect::new(0.0, 0.0, sz.width.max(1.0), sz.height.max(1.0));
        }
    }
    cg
}

extern "C-unwind" fn img_tiff_representation(obj: *mut c_void, _sel: *const c_char) -> *mut c_void {
    let (_, cg, sz) = ensure_image_rep_and_cg(obj as usize);
    let (w, h, rgba) = if !cg.is_null() {
        let c = unsafe { &*(cg as *const CGImage) };
        (c.width, c.height, c.rgba.clone())
    } else {
        let pw = (sz.width.round() as u32).clamp(1, 2048);
        let ph = (sz.height.round() as u32).clamp(1, 2048);
        (pw, ph, vec![255u8; (pw as usize) * (ph as usize) * 4])
    };
    let tiff = encode_minimal_tiff(w, h, &rgba);
    init_foundation_classes();
    nsdata_from_bytes(&tiff)
}

extern "C-unwind" fn img_copy_with_zone(obj: *mut c_void, _sel: *const c_char, _zone: *mut c_void) -> *mut c_void {
    let cls = objc_getClass(b"NSImage\0".as_ptr() as *const c_char);
    let copy = class_createInstance(cls, 0);
    let cloned = img_store().lock().unwrap().images.get(&(obj as usize)).cloned().unwrap_or_default();
    if cloned.cg_image != 0 {
        cg_image_retain(cloned.cg_image as *mut c_void);
    }
    let sz = cloned.size;
    img_store().lock().unwrap().images.insert(copy as usize, cloned);
    store().lock().unwrap().images.insert(copy as usize, (sz.width, sz.height));
    use obuntu_abi_foundation::props::{self, Kind};
    for (key, kind) in [("symbolName", Kind::Copy), ("symbolConfiguration", Kind::Strong), ("accessibilityDescription", Kind::Copy)] {
        props::store(copy, key, kind, props::load(obj, key));
    }
    copy
}

// --- NSImageRep & NSBitmapImageRep ObjC IMPs ---

extern "C-unwind" fn rep_pixels_wide(obj: *mut c_void, _sel: *const c_char) -> isize {
    img_store()
        .lock()
        .unwrap()
        .reps
        .get(&(obj as usize))
        .map(|r| r.pixels_wide as isize)
        .unwrap_or(16)
}

extern "C-unwind" fn rep_pixels_high(obj: *mut c_void, _sel: *const c_char) -> isize {
    img_store()
        .lock()
        .unwrap()
        .reps
        .get(&(obj as usize))
        .map(|r| r.pixels_high as isize)
        .unwrap_or(16)
}

extern "C-unwind" fn rep_set_pixels_wide(obj: *mut c_void, _sel: *const c_char, w: isize) {
    let mut st = img_store().lock().unwrap();
    let entry = st
        .reps
        .entry(obj as usize)
        .or_insert_with(|| ImageRepState::new_rgba(16, 16, Vec::new(), None));
    entry.pixels_wide = (w.max(1) as u32).min(8192);
}

extern "C-unwind" fn rep_set_pixels_high(obj: *mut c_void, _sel: *const c_char, h: isize) {
    let mut st = img_store().lock().unwrap();
    let entry = st
        .reps
        .entry(obj as usize)
        .or_insert_with(|| ImageRepState::new_rgba(16, 16, Vec::new(), None));
    entry.pixels_high = (h.max(1) as u32).min(8192);
}

extern "C-unwind" fn rep_size(obj: *mut c_void, _sel: *const c_char) -> CGSize {
    img_store()
        .lock()
        .unwrap()
        .reps
        .get(&(obj as usize))
        .map(|r| r.size)
        .unwrap_or(CGSize { width: 16.0, height: 16.0 })
}

extern "C-unwind" fn rep_set_size(obj: *mut c_void, _sel: *const c_char, w: f64, h: f64) {
    if !w.is_finite() || !h.is_finite() {
        return;
    }
    let mut st = img_store().lock().unwrap();
    let entry = st
        .reps
        .entry(obj as usize)
        .or_insert_with(|| ImageRepState::new_rgba(16, 16, Vec::new(), None));
    entry.size = CGSize { width: w.max(0.0), height: h.max(0.0) };
}

extern "C-unwind" fn rep_has_alpha(obj: *mut c_void, _sel: *const c_char) -> usize {
    usize::from(
        img_store()
            .lock()
            .unwrap()
            .reps
            .get(&(obj as usize))
            .map(|r| r.has_alpha)
            .unwrap_or(true),
    )
}

extern "C-unwind" fn rep_set_alpha(obj: *mut c_void, _sel: *const c_char, flag: usize) {
    let mut st = img_store().lock().unwrap();
    let entry = st
        .reps
        .entry(obj as usize)
        .or_insert_with(|| ImageRepState::new_rgba(16, 16, Vec::new(), None));
    entry.has_alpha = flag != 0;
}

extern "C-unwind" fn rep_bits_per_sample(obj: *mut c_void, _sel: *const c_char) -> isize {
    img_store()
        .lock()
        .unwrap()
        .reps
        .get(&(obj as usize))
        .map(|r| r.bits_per_sample as isize)
        .unwrap_or(8)
}

extern "C-unwind" fn bmp_rep_with_data(cls: *mut c_void, _sel: *const c_char, data: *const c_void) -> *mut c_void {
    let inst = class_createInstance(cls as *const ObjcClass, 0);
    bmp_init_with_data(inst, std::ptr::null(), data)
}

extern "C-unwind" fn bmp_init_with_data(obj: *mut c_void, _sel: *const c_char, data: *const c_void) -> *mut c_void {
    let Some(bytes) = extract_data_bytes(data) else {
        return std::ptr::null_mut();
    };
    if bytes.is_empty() {
        return std::ptr::null_mut();
    }
    let Some(img) = obuntu_bridge_cg::image_decode::decode_image(&bytes) else {
        return std::ptr::null_mut();
    };
    let mut rep_state = ImageRepState::new_rgba(img.width, img.height, bytes, Some(img.rgba));
    let _ = rep_state.ensure_cg_image();
    img_store().lock().unwrap().reps.insert(obj as usize, rep_state);
    obj
}

extern "C-unwind" fn bmp_init_with_cgimage(obj: *mut c_void, _sel: *const c_char, cg_img: *mut c_void) -> *mut c_void {
    let (w, h, rgba) = if !cg_img.is_null() {
        cg_image_retain(cg_img);
        let c = unsafe { &*(cg_img as *const CGImage) };
        (c.width.max(1), c.height.max(1), Some(c.rgba.clone()))
    } else {
        (16, 16, None)
    };
    let mut rep_state = ImageRepState::new_rgba(w, h, Vec::new(), rgba);
    if !cg_img.is_null() {
        rep_state.cg_image = cg_img as usize;
    }
    let _ = rep_state.ensure_cg_image();
    img_store().lock().unwrap().reps.insert(obj as usize, rep_state);
    obj
}

fn init_bitmap_from_planes_common(
    obj: *mut c_void,
    planes: *mut *mut u8,
    width: isize,
    height: isize,
    bps: isize,
    _spp: isize,
    has_alpha: usize,
    bytes_per_row: isize,
    bits_per_pixel: isize,
) -> *mut c_void {
    let w = (width.max(1) as u32).min(8192);
    let h = (height.max(1) as u32).min(8192);
    let bpp_val = if bits_per_pixel > 0 { bits_per_pixel as usize } else { 32 };
    let bpr_val = if bytes_per_row > 0 {
        bytes_per_row as usize
    } else {
        (w as usize) * (bpp_val / 8).max(4)
    };
    let expected = (w as usize) * (h as usize) * 4;
    let mut rgba = vec![0u8; expected];
    if !planes.is_null() {
        let p0 = unsafe { *planes };
        if !p0.is_null() {
            let copy_len = expected.min(bpr_val * (h as usize));
            unsafe {
                std::ptr::copy_nonoverlapping(p0, rgba.as_mut_ptr(), copy_len);
            }
        }
    }
    let mut rep_state = ImageRepState::new_rgba(w, h, Vec::new(), Some(rgba));
    rep_state.bits_per_sample = if bps > 0 { bps as usize } else { 8 };
    rep_state.bits_per_pixel = bpp_val;
    rep_state.bytes_per_row = bpr_val;
    rep_state.has_alpha = has_alpha != 0;
    let _ = rep_state.ensure_cg_image();
    img_store().lock().unwrap().reps.insert(obj as usize, rep_state);
    obj
}

#[allow(clippy::too_many_arguments)]
extern "C-unwind" fn bmp_init_with_planes_10(
    obj: *mut c_void,
    _sel: *const c_char,
    planes: *mut *mut u8,
    width: isize,
    height: isize,
    bps: isize,
    spp: isize,
    has_alpha: usize,
    _is_planar: usize,
    _color_space_name: *const c_void,
    bytes_per_row: isize,
    bits_per_pixel: isize,
) -> *mut c_void {
    init_bitmap_from_planes_common(
        obj, planes, width, height, bps, spp, has_alpha, bytes_per_row, bits_per_pixel,
    )
}

#[allow(clippy::too_many_arguments)]
extern "C-unwind" fn bmp_init_with_planes_11(
    obj: *mut c_void,
    _sel: *const c_char,
    planes: *mut *mut u8,
    width: isize,
    height: isize,
    bps: isize,
    spp: isize,
    has_alpha: usize,
    _is_planar: usize,
    _color_space_name: *const c_void,
    _bitmap_format: usize,
    bytes_per_row: isize,
    bits_per_pixel: isize,
) -> *mut c_void {
    init_bitmap_from_planes_common(
        obj, planes, width, height, bps, spp, has_alpha, bytes_per_row, bits_per_pixel,
    )
}

extern "C-unwind" fn bmp_cgimage(obj: *mut c_void, _sel: *const c_char) -> *mut c_void {
    let mut st = img_store().lock().unwrap();
    let entry = st
        .reps
        .entry(obj as usize)
        .or_insert_with(|| ImageRepState::new_rgba(16, 16, Vec::new(), None));
    entry.ensure_cg_image()
}

extern "C-unwind" fn bmp_bitmap_data(obj: *mut c_void, _sel: *const c_char) -> *mut u8 {
    let mut st = img_store().lock().unwrap();
    let entry = st
        .reps
        .entry(obj as usize)
        .or_insert_with(|| ImageRepState::new_rgba(16, 16, Vec::new(), None));
    entry.bitmap_rgba.as_mut_ptr()
}

extern "C-unwind" fn bmp_bytes_per_row(obj: *mut c_void, _sel: *const c_char) -> isize {
    img_store()
        .lock()
        .unwrap()
        .reps
        .get(&(obj as usize))
        .map(|r| r.bytes_per_row as isize)
        .unwrap_or(64)
}

extern "C-unwind" fn bmp_bits_per_pixel(obj: *mut c_void, _sel: *const c_char) -> isize {
    img_store()
        .lock()
        .unwrap()
        .reps
        .get(&(obj as usize))
        .map(|r| r.bits_per_pixel as isize)
        .unwrap_or(32)
}

extern "C-unwind" fn bmp_color_space(_obj: *mut c_void, _sel: *const c_char) -> *mut c_void {
    let cls = objc_getClass(b"NSColorSpace\0".as_ptr() as *const c_char);
    if cls.is_null() {
        return std::ptr::null_mut();
    }
    let cs = objc_msgSend(cls as *mut c_void, intern_sel("sRGBColorSpace"), 0, 0, 0, 0);
    if cs.is_null() { class_createInstance(cls, 0) } else { cs }
}

/// Snapshot a bitmap representation's current pixels and point size for direct drawing.
pub(crate) fn rep_snapshot(rep: usize) -> Option<(CGImage, CGSize)> {
    let st = img_store().lock().unwrap();
    let r = st.reps.get(&rep)?;
    if !r.bitmap_rgba.is_empty() && r.pixels_wide > 0 && r.pixels_high > 0 {
        return Some((
            CGImage {
                width: r.pixels_wide,
                height: r.pixels_high,
                rgba: r.bitmap_rgba.to_vec(),
            },
            r.size,
        ));
    }
    if r.cg_image != 0 {
        let img = unsafe { &*(r.cg_image as *const CGImage) };
        return Some((img.clone(), r.size));
    }
    None
}

/// Return `(width, height)` for an `NSBitmapImageRep` (used by `NSGraphicsContext`).
pub(crate) fn bitmap_rep_dimensions(rep: *mut c_void) -> (u32, u32) {
    if rep.is_null() {
        return (64, 64);
    }
    img_store()
        .lock()
        .unwrap()
        .reps
        .get(&(rep as usize))
        .map(|r| (r.pixels_wide.max(1), r.pixels_high.max(1)))
        .unwrap_or((64, 64))
}

extern "C-unwind" fn bmp_get_pixel(
    obj: *mut c_void,
    _sel: *const c_char,
    pixel: *mut usize,
    x: isize,
    y: isize,
) {
    if pixel.is_null() {
        return;
    }
    let rgba = {
        let st = img_store().lock().unwrap();
        if let Some(r) = st.reps.get(&(obj as usize)) {
            if x >= 0 && y >= 0 && (x as u32) < r.pixels_wide && (y as u32) < r.pixels_high {
                let off = ((y as usize) * (r.pixels_wide as usize) + (x as usize)) * 4;
                if off + 4 <= r.bitmap_rgba.len() {
                    [
                        r.bitmap_rgba[off] as usize,
                        r.bitmap_rgba[off + 1] as usize,
                        r.bitmap_rgba[off + 2] as usize,
                        r.bitmap_rgba[off + 3] as usize,
                    ]
                } else {
                    [0, 0, 0, 0]
                }
            } else {
                [0, 0, 0, 0]
            }
        } else {
            [0, 0, 0, 0]
        }
    };
    unsafe {
        *pixel.add(0) = rgba[0];
        *pixel.add(1) = rgba[1];
        *pixel.add(2) = rgba[2];
        *pixel.add(3) = rgba[3];
    }
}

extern "C-unwind" fn bmp_tiff_representation(obj: *mut c_void, _sel: *const c_char) -> *mut c_void {
    bmp_representation_using_type(obj, std::ptr::null(), 0, std::ptr::null())
}

extern "C-unwind" fn bmp_representation_using_type(
    obj: *mut c_void,
    _sel: *const c_char,
    storage_type: usize,
    _properties: *const c_void,
) -> *mut c_void {
    let data = {
        let st = img_store().lock().unwrap();
        if let Some(r) = st.reps.get(&(obj as usize)) {
            let (w, h, rgba) = (r.pixels_wide.max(1), r.pixels_high.max(1), &r.bitmap_rgba);
            match storage_type {
                // NSBitmapImageFileTypeTIFF = 0
                0 => {
                    if r.raw_bytes.starts_with(b"II\x2a\x00") || r.raw_bytes.starts_with(b"MM\x00\x2a") {
                        r.raw_bytes.clone()
                    } else {
                        encode_minimal_tiff(w, h, rgba)
                    }
                }
                // NSBitmapImageFileTypeBMP = 1
                1 => {
                    if r.raw_bytes.starts_with(b"BM") {
                        r.raw_bytes.clone()
                    } else {
                        obuntu_bridge_cg::image_decode::encode("bmp", w, h, rgba, None)
                            .unwrap_or_else(|| encode_minimal_tiff(w, h, rgba))
                    }
                }
                // NSBitmapImageFileTypeGIF = 2
                2 => {
                    if r.raw_bytes.starts_with(b"GIF8") {
                        r.raw_bytes.clone()
                    } else {
                        obuntu_bridge_cg::image_decode::encode_png(w, h, rgba)
                    }
                }
                // NSBitmapImageFileTypeJPEG = 3, JPEG2000 = 5
                3 | 5 => {
                    if r.raw_bytes.starts_with(&[0xff, 0xd8]) {
                        r.raw_bytes.clone()
                    } else {
                        obuntu_bridge_cg::image_decode::encode("jpeg", w, h, rgba, Some(0.92))
                            .unwrap_or_else(|| obuntu_bridge_cg::image_decode::encode_png(w, h, rgba))
                    }
                }
                // NSBitmapImageFileTypePNG = 4
                4 => {
                    if r.raw_bytes.starts_with(b"\x89PNG") {
                        r.raw_bytes.clone()
                    } else {
                        obuntu_bridge_cg::image_decode::encode_png(w, h, rgba)
                    }
                }
                _ => {
                    if !r.raw_bytes.is_empty() {
                        r.raw_bytes.clone()
                    } else {
                        obuntu_bridge_cg::image_decode::encode_png(w, h, rgba)
                    }
                }
            }
        } else if storage_type == 4 {
            obuntu_bridge_cg::image_decode::encode_png(16, 16, &vec![255u8; 16 * 16 * 4])
        } else {
            encode_minimal_tiff(16, 16, &vec![255u8; 16 * 16 * 4])
        }
    };
    init_foundation_classes();
    nsdata_from_bytes(&data)
}

const IMAGE_PASTEBOARD_UTIS: &[&str] = &[
    "public.png",
    "public.tiff",
    "public.jpeg",
    "com.compuserve.gif",
    "com.microsoft.bmp",
    "org.webmproject.webp",
    "com.adobe.pdf",
    "public.svg-image",
];

fn nsstring_array(items: &[&str]) -> *mut c_void {
    init_foundation_classes();
    let arr: Vec<*mut c_void> = items.iter().map(|s| nsstring_from_str(s)).collect();
    nsarray_from_vec(arr)
}

extern "C-unwind" fn img_image_types(_cls: *mut c_void, _sel: *const c_char) -> *mut c_void {
    nsstring_array(IMAGE_PASTEBOARD_UTIS)
}

extern "C-unwind" fn img_image_pasteboard_types(_cls: *mut c_void, _sel: *const c_char) -> *mut c_void {
    nsstring_array(&[
        "public.tiff",
        "public.png",
        "public.jpeg",
        "NeXT TIFF v4.0 pasteboard type",
        "Apple PDF pasteboard type",
    ])
}

extern "C-unwind" fn img_readable_types_for_pb(
    _cls: *mut c_void,
    _sel: *const c_char,
    _pb: *mut c_void,
) -> *mut c_void {
    nsstring_array(IMAGE_PASTEBOARD_UTIS)
}

extern "C-unwind" fn img_reading_options_for_type(
    _cls: *mut c_void,
    _sel: *const c_char,
    _ty: *mut c_void,
    _pb: *mut c_void,
) -> usize {
    0 // NSPasteboardReadingAsData
}

extern "C-unwind" fn img_writable_types_for_pb(
    _obj: *mut c_void,
    _sel: *const c_char,
    _pb: *mut c_void,
) -> *mut c_void {
    nsstring_array(&["public.tiff", "public.png"])
}

extern "C-unwind" fn img_pasteboard_plist_for_type(
    obj: *mut c_void,
    _sel: *const c_char,
    ty: *mut c_void,
) -> *mut c_void {
    let kind = extract_string(ty);
    if kind == "public.png" || kind == "NSPasteboardTypePNG" {
        let (_, cg, sz) = ensure_image_rep_and_cg(obj as usize);
        let (w, h, rgba) = if !cg.is_null() {
            let c = unsafe { &*(cg as *const CGImage) };
            (c.width, c.height, c.rgba.clone())
        } else {
            let pw = (sz.width.round() as u32).clamp(1, 16384);
            let ph = (sz.height.round() as u32).clamp(1, 16384);
            (pw, ph, vec![255u8; (pw as usize) * (ph as usize) * 4])
        };
        let png = obuntu_bridge_cg::image_decode::encode_png(w, h, &rgba);
        init_foundation_classes();
        return nsdata_from_bytes(&png);
    }
    img_tiff_representation(obj, std::ptr::null())
}

extern "C-unwind" fn img_can_init_with_pasteboard(
    _cls: *mut c_void,
    _sel: *const c_char,
    pb: *mut c_void,
) -> usize {
    if pb.is_null() {
        return 0;
    }
    usize::from(crate::pasteboard::pasteboard_has_image(pb))
}

extern "C-unwind" fn img_init_with_pasteboard(
    obj: *mut c_void,
    _sel: *const c_char,
    pb: *mut c_void,
) -> *mut c_void {
    if pb.is_null() {
        return std::ptr::null_mut();
    }
    let Some(bytes) = crate::pasteboard::pasteboard_image_bytes(pb) else {
        return std::ptr::null_mut();
    };
    if bytes.is_empty() {
        return std::ptr::null_mut();
    }
    init_image_from_bytes(obj, bytes)
}

extern "C-unwind" fn img_init_with_pb_plist(
    obj: *mut c_void,
    _sel: *const c_char,
    plist: *const c_void,
    _ty: *const c_void,
) -> *mut c_void {
    img_init_with_data(obj, std::ptr::null(), plist)
}

extern "C-unwind" fn rep_copy_with_zone(obj: *mut c_void, _sel: *const c_char, _zone: *mut c_void) -> *mut c_void {
    let cls = objc_getClass(b"NSBitmapImageRep\0".as_ptr() as *const c_char);
    let copy = class_createInstance(cls, 0);
    let cloned = img_store()
        .lock()
        .unwrap()
        .reps
        .get(&(obj as usize))
        .cloned()
        .unwrap_or_else(|| ImageRepState::new_rgba(16, 16, Vec::new(), None));
    if cloned.cg_image != 0 {
        cg_image_retain(cloned.cg_image as *mut c_void);
    }
    img_store().lock().unwrap().reps.insert(copy as usize, cloned);
    copy
}

/// Register `NSImageRep`, `NSBitmapImageRep`, and `NSImage` Objective-C classes.
pub fn register_image_classes(ns_obj: *const ObjcClass) -> *const ObjcClass {
    let image_rep = reg_class("NSImageRep", ns_obj);
    add_method(image_rep, "pixelsWide", rep_pixels_wide as *const c_void);
    add_method(image_rep, "pixelsHigh", rep_pixels_high as *const c_void);
    add_method(image_rep, "setPixelsWide:", rep_set_pixels_wide as *const c_void);
    add_method(image_rep, "setPixelsHigh:", rep_set_pixels_high as *const c_void);
    add_method(image_rep, "size", rep_size as *const c_void);
    add_method(image_rep, "setSize:", rep_set_size as *const c_void);
    add_method(image_rep, "hasAlpha", rep_has_alpha as *const c_void);
    add_method(image_rep, "setAlpha:", rep_set_alpha as *const c_void);
    add_method(image_rep, "bitsPerSample", rep_bits_per_sample as *const c_void);
    add_method(image_rep, "copyWithZone:", rep_copy_with_zone as *const c_void);

    let bitmap_rep = reg_class("NSBitmapImageRep", image_rep);
    add_class_method(bitmap_rep, "imageRepWithData:", bmp_rep_with_data as *const c_void);
    add_method(bitmap_rep, "initWithData:", bmp_init_with_data as *const c_void);
    add_method(bitmap_rep, "initWithCGImage:", bmp_init_with_cgimage as *const c_void);
    add_method(
        bitmap_rep,
        "initWithBitmapDataPlanes:pixelsWide:pixelsHigh:bitsPerSample:samplesPerPixel:hasAlpha:isPlanar:colorSpaceName:bytesPerRow:bitsPerPixel:",
        bmp_init_with_planes_10 as *const c_void,
    );
    add_method(
        bitmap_rep,
        "initWithBitmapDataPlanes:pixelsWide:pixelsHigh:bitsPerSample:samplesPerPixel:hasAlpha:isPlanar:colorSpaceName:bitmapFormat:bytesPerRow:bitsPerPixel:",
        bmp_init_with_planes_11 as *const c_void,
    );
    add_method(bitmap_rep, "CGImage", bmp_cgimage as *const c_void);
    add_method(bitmap_rep, "bitmapData", bmp_bitmap_data as *const c_void);
    add_method(bitmap_rep, "bytesPerRow", bmp_bytes_per_row as *const c_void);
    add_method(bitmap_rep, "bitsPerPixel", bmp_bits_per_pixel as *const c_void);
    add_method(bitmap_rep, "colorSpace", bmp_color_space as *const c_void);
    add_method(bitmap_rep, "getPixel:atX:y:", bmp_get_pixel as *const c_void);
    add_method(bitmap_rep, "TIFFRepresentation", bmp_tiff_representation as *const c_void);
    add_method(bitmap_rep, "representationUsingType:properties:", bmp_representation_using_type as *const c_void);

    let image = reg_class("NSImage", ns_obj);
    add_class_method(image, "imageNamed:", img_image_named as *const c_void);
    add_class_method(image, "imageWithSize:flipped:drawingHandler:", img_with_size_handler as *const c_void);
    add_class_method(image, "canInitWithPasteboard:", img_can_init_with_pasteboard as *const c_void);
    add_class_method(image, "imageTypes", img_image_types as *const c_void);
    add_class_method(image, "imageUnfilteredTypes", img_image_types as *const c_void);
    add_class_method(image, "imagePasteboardTypes", img_image_pasteboard_types as *const c_void);
    add_class_method(image, "imageUnfilteredPasteboardTypes", img_image_pasteboard_types as *const c_void);
    add_class_method(image, "readableTypesForPasteboard:", img_readable_types_for_pb as *const c_void);
    add_class_method(image, "readingOptionsForType:pasteboard:", img_reading_options_for_type as *const c_void);
    add_method(image, "init", img_init as *const c_void);
    add_method(image, "initWithSize:", img_init_with_size as *const c_void);
    add_method(image, "initWithData:", img_init_with_data as *const c_void);
    add_method(image, "initWithDataIgnoringOrientation:", img_init_with_data as *const c_void);
    add_method(image, "initWithPasteboard:", img_init_with_pasteboard as *const c_void);
    add_method(image, "initWithPasteboardPropertyList:ofType:", img_init_with_pb_plist as *const c_void);
    add_method(image, "writableTypesForPasteboard:", img_writable_types_for_pb as *const c_void);
    add_method(image, "pasteboardPropertyListForType:", img_pasteboard_plist_for_type as *const c_void);
    add_method(image, "initWithContentsOfFile:", img_init_with_file as *const c_void);
    add_method(image, "initWithContentsOfURL:", img_init_with_url as *const c_void);
    add_method(image, "initByReferencingFile:", img_init_with_file as *const c_void);
    add_method(image, "initWithCGImage:size:", img_init_with_cgimage_size as *const c_void);
    add_method(image, "size", img_size as *const c_void);
    add_method(image, "setSize:", img_set_size as *const c_void);
    add_method(image, "isValid", img_is_valid as *const c_void);
    add_method(image, "isTemplate", img_is_template as *const c_void);
    add_method(image, "setTemplate:", img_set_template as *const c_void);
    add_method(image, "representations", img_representations as *const c_void);
    add_method(image, "addRepresentation:", img_add_representation as *const c_void);
    add_method(image, "addRepresentations:", img_add_representations as *const c_void);
    add_method(image, "removeRepresentation:", img_remove_representation as *const c_void);
    add_method(image, "bestRepresentationForRect:context:hints:", img_best_representation as *const c_void);
    add_method(image, "CGImageForProposedRect:context:hints:", img_cgimage_for_proposed_rect as *const c_void);
    add_method(image, "TIFFRepresentation", img_tiff_representation as *const c_void);
    add_method(image, "copyWithZone:", img_copy_with_zone as *const c_void);

    image
}

/// Whether an `NSImage` is a template (drawn in the current colour).
pub fn image_is_template(obj: usize) -> bool {
    img_store().lock().unwrap().images.get(&obj).is_some_and(|s| s.is_template)
}

/// The point size and bitmap (`CGImage*`) of an `NSImage`, for renderers outside AppKit.
pub fn image_bitmap(obj: usize) -> Option<((f64, f64), usize)> {
    let st = img_store().lock().unwrap();
    let ist = st.images.get(&obj)?;
    Some(((ist.size.width, ist.size.height), ist.cg_image))
}
