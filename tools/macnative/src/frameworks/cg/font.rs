//! CGFont backed by FreeType, and the shared face CoreText draws with.
//! Mac family names map onto faces that ship with Obuntu (Inter, Noto, JetBrains Mono).
use crate::cg_type_id;

use super::native::{self, FtVec, OutlineFuncs};
use super::obj;
use super::path::{self, Path};
use crate::frameworks::corefoundation::cf::{self, data, string, CFTypeRef};
use std::ffi::{CStr, CString};
use std::sync::atomic::AtomicU64;
use std::sync::{Arc, Mutex, OnceLock};

pub const SLOT: u16 = 6;

pub struct Face {
    bytes: Vec<u8>,
    ft: *mut std::ffi::c_void,
    pub family: String,
    pub style: String,
    pub ps: String,
    pub units: u16,
    pub asc: i16,
    pub desc: i16,
    pub height: i16,
    pub ul_pos: i16,
    pub ul_th: i16,
    pub nglyphs: i64,
}

unsafe impl Send for Face {}
unsafe impl Sync for Face {}

impl Drop for Face {
    fn drop(&mut self) {
        if !self.ft.is_null() {
            if let Some(done) = native::native().ft_done_face {
                native::with_ft(|| unsafe { done(self.ft) });
            }
        }
    }
}

fn cstr_at(face: *mut std::ffi::c_void, off: usize) -> String {
    unsafe {
        let p = *(face.byte_add(off) as *const *const i8);
        if p.is_null() {
            String::new()
        } else {
            CStr::from_ptr(p).to_string_lossy().into_owned()
        }
    }
}

pub fn face_from_bytes(bytes: Vec<u8>, index: i32) -> Option<Arc<Face>> {
    let lib = native::ft_library()?;
    let new_mem = native::native().ft_new_mem?;
    let mut ft = std::ptr::null_mut();
    let rc = native::with_ft(|| unsafe { new_mem(lib, bytes.as_ptr(), bytes.len() as i64, index as i64, &mut ft) });
    if rc != 0 || ft.is_null() {
        return None;
    }
    let units = unsafe { *(ft.byte_add(136) as *const u16) };
    let asc = unsafe { *(ft.byte_add(138) as *const i16) };
    let desc = unsafe { *(ft.byte_add(140) as *const i16) };
    let height = unsafe { *(ft.byte_add(142) as *const i16) };
    let ul_pos = unsafe { *(ft.byte_add(148) as *const i16) };
    let ul_th = unsafe { *(ft.byte_add(150) as *const i16) };
    let nglyphs = unsafe { *(ft.byte_add(32) as *const i64) };
    let family = cstr_at(ft, 40);
    let style = cstr_at(ft, 48);
    let ps = native::with_ft(|| {
        native::native().ft_ps_name.map(|f| unsafe {
            let p = f(ft);
            if p.is_null() { String::new() } else { CStr::from_ptr(p).to_string_lossy().into_owned() }
        }).unwrap_or_default()
    });
    Some(Arc::new(Face { bytes, ft, family, style, ps, units: units.max(1), asc, desc, height, ul_pos, ul_th, nglyphs }))
}

fn map_request(name: &str) -> (String, i32, i32) {
    let l = name.to_lowercase();
    let bold = l.contains("bold") || l.contains("semibold") || l.contains("heavy") || l.contains("black");
    let light = l.contains("light") || l.contains("thin") || l.contains("ultra");
    let italic = l.contains("italic") || l.contains("oblique");
    let mono = ["menlo", "monaco", "sf mono", "courier", "andale mono", "consolas", "monospace"]
        .iter()
        .any(|k| l.contains(k));
    let serif = ["times", "georgia", "palatino", "new york", "cambria", "serif"].iter().any(|k| l.contains(k));
    let ui = [
        "helvetica", "arial", "sf pro", ".applesystemuifont", ".sf ns", ".sfui", "system", "san francisco", "lucida grande", "geneva", "ui-sans",
    ]
    .iter()
    .any(|k| l.contains(k));
    let family = if mono {
        "JetBrains Mono".into()
    } else if serif {
        "Noto Serif".into()
    } else if ui || l.is_empty() {
        "Inter".into()
    } else {
        // keep the family token before a hyphen style
        name.split(',').next().unwrap_or(name).split('-').next().unwrap_or(name).trim().to_string()
    };
    let weight = if bold { 200 } else if light { 50 } else { 80 };
    let slant = if italic { 100 } else { 0 };
    (family, weight, slant)
}

fn fc_match(family: &str, weight: i32, slant: i32) -> Option<(String, i32)> {
    let n = native::native();
    let init = n.fc_init?;
    let create = n.fc_create?;
    let destroy = n.fc_destroy?;
    let add_str = n.fc_add_str?;
    let add_int = n.fc_add_int?;
    let defsub = n.fc_defsub?;
    let cfgsub = n.fc_cfgsub?;
    let font_match = n.fc_match?;
    let get_str = n.fc_get_str?;
    let get_int = n.fc_get_int?;
    static ONCE: OnceLock<()> = OnceLock::new();
    ONCE.get_or_init(|| {
        unsafe { init() };
    });
    let pat = unsafe { create() };
    if pat.is_null() {
        return None;
    }
    let fam = CString::new(family).ok()?;
    let key_f = CString::new("family").unwrap();
    let key_w = CString::new("weight").unwrap();
    let key_s = CString::new("slant").unwrap();
    let key_file = CString::new("file").unwrap();
    let key_index = CString::new("index").unwrap();
    unsafe {
        add_str(pat, key_f.as_ptr(), fam.as_ptr() as *const u8);
        add_int(pat, key_w.as_ptr(), weight);
        add_int(pat, key_s.as_ptr(), slant);
        cfgsub(std::ptr::null_mut(), pat, 0);
        defsub(pat);
    }
    let mut result = 0i32;
    let matched = unsafe { font_match(std::ptr::null_mut(), pat, &mut result) };
    unsafe { destroy(pat) };
    if matched.is_null() {
        return None;
    }
    let mut file_ptr: *mut u8 = std::ptr::null_mut();
    let mut index = 0i32;
    let gs = unsafe { get_str(matched, key_file.as_ptr(), 0, &mut file_ptr) };
    let _ = unsafe { get_int(matched, key_index.as_ptr(), 0, &mut index) };
    let path = if gs == 0 && !file_ptr.is_null() {
        unsafe { CStr::from_ptr(file_ptr as *const i8) }.to_string_lossy().into_owned()
    } else {
        String::new()
    };
    unsafe { destroy(matched) };
    if path.is_empty() { None } else { Some((path, index)) }
}

pub fn face_from_name(name: &str) -> Option<Arc<Face>> {
    let (family, weight, slant) = map_request(name);
    let mut tries = vec![family.clone()];
    if family != "Inter" {
        tries.push("Inter".into());
    }
    tries.push("Noto Sans".into());
    tries.push("DejaVu Sans".into());
    if family == "JetBrains Mono" {
        tries.insert(1, "Noto Sans Mono".into());
    }
    for fam in tries {
        if let Some((path, index)) = fc_match(&fam, weight, slant) {
            if let Ok(bytes) = std::fs::read(&path) {
                if let Some(face) = face_from_bytes(bytes, index) {
                    return Some(face);
                }
            }
        }
    }
    None
}

impl Face {
    fn slot(&self) -> *mut u8 {
        unsafe { *(self.ft.byte_add(152) as *const *mut u8) }
    }
    pub fn glyph_for_char(&self, cp: u32) -> u32 {
        let Some(f) = native::native().ft_char_index else { return 0 };
        native::with_ft(|| unsafe { f(self.ft, cp as u64) })
    }
    pub fn glyph_for_name(&self, name: &str) -> u32 {
        let Some(f) = native::native().ft_name_index else { return 0 };
        let Ok(c) = CString::new(name) else { return 0 };
        native::with_ft(|| unsafe { f(self.ft, c.as_ptr()) })
    }
    pub fn glyph_name(&self, glyph: u32) -> String {
        let Some(f) = native::native().ft_glyph_name else { return String::new() };
        let mut buf = [0i8; 64];
        let rc = native::with_ft(|| unsafe { f(self.ft, glyph, buf.as_mut_ptr(), buf.len() as u32) });
        if rc != 0 {
            return String::new();
        }
        unsafe { CStr::from_ptr(buf.as_ptr()) }.to_string_lossy().into_owned()
    }
    fn set_size(&self, px: f64) {
        let Some(f) = native::native().ft_set_size else { return };
        let s = (px * 64.0).round() as i64;
        native::with_ft(|| unsafe { f(self.ft, 0, s.max(64), 72, 72) });
    }
    pub fn advance(&self, glyph: u32, size: f64) -> f64 {
        self.set_size(size);
        let Some(load) = native::native().ft_load else { return 0.0 };
        // NO_HINTING | NO_BITMAP
        if native::with_ft(|| unsafe { load(self.ft, glyph, 2 | 8) }) != 0 {
            return 0.0;
        }
        let slot = self.slot();
        if slot.is_null() {
            return 0.0;
        }
        let adv = unsafe { *(slot.byte_add(128) as *const i64) };
        adv as f64 / 64.0
    }
    pub fn bounds(&self, glyph: u32, size: f64) -> (f64, f64, f64, f64) {
        self.set_size(size);
        let Some(load) = native::native().ft_load else { return (0.0, 0.0, 0.0, 0.0) };
        if native::with_ft(|| unsafe { load(self.ft, glyph, 2 | 8) }) != 0 {
            return (0.0, 0.0, 0.0, 0.0);
        }
        let slot = self.slot();
        if slot.is_null() {
            return (0.0, 0.0, 0.0, 0.0);
        }
        let w = unsafe { *(slot.byte_add(48) as *const i64) } as f64 / 64.0;
        let h = unsafe { *(slot.byte_add(56) as *const i64) } as f64 / 64.0;
        let bx = unsafe { *(slot.byte_add(64) as *const i64) } as f64 / 64.0;
        let by = unsafe { *(slot.byte_add(72) as *const i64) } as f64 / 64.0;
        (bx, by - h, w, h)
    }
    pub fn render(&self, glyph: u32, size: f64) -> Option<GlyphBitmap> {
        self.set_size(size);
        let load = native::native().ft_load?;
        let render = native::native().ft_render?;
        // Use FT_LOAD_TARGET_LIGHT (1 << 16) + FT_RENDER_MODE_LIGHT (1) for smooth native
        // grayscale antialiasing matching Obuntu/macOS CoreText instead of harsh full hinting.
        const FT_LOAD_TARGET_LIGHT: i32 = 1 << 16;
        const FT_RENDER_MODE_LIGHT: i32 = 1;
        if native::with_ft(|| unsafe { load(self.ft, glyph, FT_LOAD_TARGET_LIGHT) }) != 0 {
            return None;
        }
        let slot = self.slot();
        if slot.is_null() {
            return None;
        }
        if native::with_ft(|| unsafe { render(slot as *mut std::ffi::c_void, FT_RENDER_MODE_LIGHT) }) != 0 {
            return None;
        }
        let bm = unsafe { slot.byte_add(152) };
        let rows = unsafe { *(bm as *const u32) };
        let width = unsafe { *(bm.add(4) as *const u32) };
        let pitch = unsafe { *(bm.add(8) as *const i32) };
        let buffer = unsafe { *(bm.add(16) as *const *const u8) };
        let left = unsafe { *(slot.byte_add(192) as *const i32) };
        let top = unsafe { *(slot.byte_add(196) as *const i32) };
        if buffer.is_null() || rows == 0 || width == 0 {
            return Some(GlyphBitmap { width: 0, rows: 0, left, top, pixels: Vec::new() });
        }
        let mut pixels = vec![0u8; (width * rows) as usize];
        for y in 0..rows as i32 {
            let src = unsafe { buffer.offset((y * pitch) as isize) };
            let dst = &mut pixels[(y as u32 * width) as usize..(y as u32 * width + width) as usize];
            unsafe { std::ptr::copy_nonoverlapping(src, dst.as_mut_ptr(), width as usize) };
        }
        Some(GlyphBitmap { width, rows, left, top, pixels })
    }
    pub fn outline(&self, glyph: u32) -> Path {
        let mut path = Path::new();
        let Some(load) = native::native().ft_load else { return path };
        let Some(decomp) = native::native().ft_decompose else { return path };
        // NO_SCALE | NO_HINTING | NO_BITMAP
        if native::with_ft(|| unsafe { load(self.ft, glyph, 1 | 2 | 8) }) != 0 {
            return path;
        }
        let slot = self.slot();
        if slot.is_null() {
            return path;
        }
        let outline = unsafe { slot.byte_add(200) };
        let npoints = unsafe { *(outline.add(2) as *const i16) };
        if npoints <= 0 {
            return path;
        }
        let funcs = OutlineFuncs {
            move_to: ol_move,
            line_to: ol_line,
            conic_to: ol_conic,
            cubic_to: ol_cubic,
            shift: 0,
            delta: 0,
        };
        let mut sink = path;
        native::with_ft(|| unsafe { decomp(outline as *mut std::ffi::c_void, &funcs, &mut sink as *mut Path as *mut std::ffi::c_void) });
        sink
    }
    pub fn table(&self, tag: u32) -> Option<Vec<u8>> {
        let b = &self.bytes;
        if b.len() < 12 {
            return None;
        }
        let num = u16::from_be_bytes([b[4], b[5]]) as usize;
        let recs = 12;
        if b.len() < recs + num * 16 {
            return None;
        }
        for i in 0..num {
            let o = recs + i * 16;
            let t = u32::from_be_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]]);
            if t == tag {
                let off = u32::from_be_bytes([b[o + 8], b[o + 9], b[o + 10], b[o + 11]]) as usize;
                let len = u32::from_be_bytes([b[o + 12], b[o + 13], b[o + 14], b[o + 15]]) as usize;
                if off + len <= b.len() {
                    return Some(b[off..off + len].to_vec());
                }
            }
        }
        None
    }
    pub fn ft_ptr(&self) -> *mut std::ffi::c_void {
        self.ft
    }
    pub fn scaled(&self, font_units: f64, size: f64) -> f64 {
        font_units * size / self.units as f64
    }
    pub fn ascent(&self, size: f64) -> f64 {
        self.scaled(self.asc as f64, size)
    }
    pub fn descent(&self, size: f64) -> f64 {
        self.scaled((-self.desc).max(0) as f64, size)
    }
    pub fn leading(&self, size: f64) -> f64 {
        let gap = self.height as f64 - self.asc as f64 + self.desc as f64;
        self.scaled(gap.max(0.0), size)
    }
}

pub struct GlyphBitmap {
    pub width: u32,
    pub rows: u32,
    pub left: i32,
    pub top: i32,
    pub pixels: Vec<u8>,
}

unsafe extern "C" fn ol_move(to: *const FtVec, user: *mut std::ffi::c_void) -> i32 {
    let p = unsafe { &mut *(user as *mut Path) };
    let v = unsafe { &*to };
    p.els.push(path::El::Move(v.x as f64, v.y as f64));
    0
}
unsafe extern "C" fn ol_line(to: *const FtVec, user: *mut std::ffi::c_void) -> i32 {
    let p = unsafe { &mut *(user as *mut Path) };
    let v = unsafe { &*to };
    p.els.push(path::El::Line(v.x as f64, v.y as f64));
    0
}
unsafe extern "C" fn ol_conic(c: *const FtVec, to: *const FtVec, user: *mut std::ffi::c_void) -> i32 {
    let p = unsafe { &mut *(user as *mut Path) };
    let c = unsafe { &*c };
    let t = unsafe { &*to };
    p.els.push(path::El::Quad(c.x as f64, c.y as f64, t.x as f64, t.y as f64));
    0
}
unsafe extern "C" fn ol_cubic(c1: *const FtVec, c2: *const FtVec, to: *const FtVec, user: *mut std::ffi::c_void) -> i32 {
    let p = unsafe { &mut *(user as *mut Path) };
    let c1 = unsafe { &*c1 };
    let c2 = unsafe { &*c2 };
    let t = unsafe { &*to };
    p.els.push(path::El::Cubic(c1.x as f64, c1.y as f64, c2.x as f64, c2.y as f64, t.x as f64, t.y as f64));
    0
}

pub struct CgFont {
    pub face: Arc<Face>,
}

fn id() -> u16 {
    cg_type_id!(SLOT, destroy, eq, hash, describe)
}
fn destroy(p: CFTypeRef) {
    obj::free::<CgFont>(p);
}
fn eq(a: CFTypeRef, b: CFTypeRef) -> bool {
    a == b
}
fn hash(p: CFTypeRef) -> u64 {
    p as u64
}
fn describe(p: CFTypeRef) -> String {
    body(p).map(|f| format!("<CGFont {}>", f.face.ps)).unwrap_or_else(|| "<CGFont>".into())
}
pub fn body(p: CFTypeRef) -> Option<&'static CgFont> {
    obj::body(p, id())
}
pub fn from_face(face: Arc<Face>) -> CFTypeRef {
    obj::adopt(id(), CgFont { face })
}

pub unsafe extern "C" fn CGFontCreateWithDataProvider(p: CFTypeRef) -> CFTypeRef {
    let Some(bytes) = super::image::provider_bytes(p) else { return std::ptr::null() };
    face_from_bytes(bytes, 0).map(from_face).unwrap_or(std::ptr::null())
}
pub unsafe extern "C" fn CGFontCreateWithFontName(name: CFTypeRef) -> CFTypeRef {
    let n = string::to_string(name).unwrap_or_default();
    face_from_name(&n).map(from_face).unwrap_or(std::ptr::null())
}
pub unsafe extern "C" fn CGFontGetAscent(p: CFTypeRef) -> i32 {
    body(p).map(|f| f.face.asc as i32).unwrap_or(0)
}
pub unsafe extern "C" fn CGFontGetDescent(p: CFTypeRef) -> i32 {
    body(p).map(|f| f.face.desc as i32).unwrap_or(0)
}
pub unsafe extern "C" fn CGFontGetLeading(p: CFTypeRef) -> i32 {
    body(p).map(|f| (f.face.height - f.face.asc + f.face.desc).max(0) as i32).unwrap_or(0)
}
pub unsafe extern "C" fn CGFontGetUnitsPerEm(p: CFTypeRef) -> i32 {
    body(p).map(|f| f.face.units as i32).unwrap_or(0)
}
pub unsafe extern "C" fn CGFontGetNumberOfGlyphs(p: CFTypeRef) -> usize {
    body(p).map(|f| f.face.nglyphs as usize).unwrap_or(0)
}
pub unsafe extern "C" fn CGFontGetGlyphWithGlyphName(p: CFTypeRef, name: CFTypeRef) -> u16 {
    let Some(f) = body(p) else { return 0 };
    let n = string::to_string(name).unwrap_or_default();
    f.face.glyph_for_name(&n) as u16
}
pub unsafe extern "C" fn CGFontCopyGlyphNameForGlyph(p: CFTypeRef, glyph: u16) -> CFTypeRef {
    let Some(f) = body(p) else { return std::ptr::null() };
    string::from_str(&f.face.glyph_name(glyph as u32))
}
pub unsafe extern "C" fn CGFontCopyTableForTag(p: CFTypeRef, tag: u32) -> CFTypeRef {
    let Some(f) = body(p) else { return std::ptr::null() };
    f.face.table(tag).map(|b| data::create_bytes(&b)).unwrap_or(std::ptr::null())
}
pub unsafe extern "C" fn CGFontGetGlyphAdvances(p: CFTypeRef, glyphs: *const u16, count: usize, advances: *mut i32) -> bool {
    let Some(f) = body(p) else { return false };
    if glyphs.is_null() || advances.is_null() {
        return false;
    }
    let gs = unsafe { std::slice::from_raw_parts(glyphs, count) };
    for (i, g) in gs.iter().enumerate() {
        // advances in font units
        let px = f.face.advance(*g as u32, f.face.units as f64);
        unsafe { *advances.add(i) = px.round() as i32 };
    }
    true
}
pub unsafe extern "C" fn CGFontGetGlyphBBoxes(p: CFTypeRef, glyphs: *const u16, count: usize, bboxes: *mut i32) -> bool {
    let Some(f) = body(p) else { return false };
    if glyphs.is_null() || bboxes.is_null() {
        return false;
    }
    let gs = unsafe { std::slice::from_raw_parts(glyphs, count) };
    let size = f.face.units as f64;
    for (i, g) in gs.iter().enumerate() {
        let (x, y, w, h) = f.face.bounds(*g as u32, size);
        let o = i * 4;
        unsafe {
            *bboxes.add(o) = x.round() as i32;
            *bboxes.add(o + 1) = y.round() as i32;
            *bboxes.add(o + 2) = w.round() as i32;
            *bboxes.add(o + 3) = h.round() as i32;
        }
    }
    true
}
pub unsafe extern "C" fn CGFontGetTypeID() -> usize {
    id() as usize
}
pub unsafe extern "C" fn CGFontRetain(p: CFTypeRef) -> CFTypeRef {
    cf::retain(p)
}
pub unsafe extern "C" fn CGFontRelease(p: CFTypeRef) {
    cf::release(p);
}
pub unsafe extern "C" fn CGFontRenderingGetFontSmoothingDisabled() -> bool {
    false
}

static SMOOTH: AtomicU64 = AtomicU64::new(0);
#[allow(dead_code)]
fn _s() -> u64 {
    SMOOTH.load(std::sync::atomic::Ordering::Relaxed)
}
#[allow(dead_code)]
fn _m<T>(m: Mutex<T>) -> Mutex<T> {
    m
}

pub fn lookup(n: &str) -> Option<u64> {
    Some(match n {
        "CGFontCreateWithDataProvider" => CGFontCreateWithDataProvider as u64,
        "CGFontCreateWithFontName" => CGFontCreateWithFontName as u64,
        "CGFontGetAscent" => CGFontGetAscent as u64,
        "CGFontGetDescent" => CGFontGetDescent as u64,
        "CGFontGetLeading" => CGFontGetLeading as u64,
        "CGFontGetUnitsPerEm" => CGFontGetUnitsPerEm as u64,
        "CGFontGetNumberOfGlyphs" => CGFontGetNumberOfGlyphs as u64,
        "CGFontGetGlyphWithGlyphName" => CGFontGetGlyphWithGlyphName as u64,
        "CGFontCopyGlyphNameForGlyph" => CGFontCopyGlyphNameForGlyph as u64,
        "CGFontCopyTableForTag" => CGFontCopyTableForTag as u64,
        "CGFontGetGlyphAdvances" => CGFontGetGlyphAdvances as u64,
        "CGFontGetGlyphBBoxes" => CGFontGetGlyphBBoxes as u64,
        "CGFontGetTypeID" => CGFontGetTypeID as u64,
        "CGFontRetain" => CGFontRetain as u64,
        "CGFontRelease" => CGFontRelease as u64,
        "CGFontRenderingGetFontSmoothingDisabled" => CGFontRenderingGetFontSmoothingDisabled as u64,
        _ => return None,
    })
}
