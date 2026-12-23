//! Native FreeType 2 + HarfBuzz + Fontconfig text discovery, shaping & glyph rasterization
//! for CoreText / CoreGraphics / AppKit ABI.

use std::collections::HashMap;
use std::ffi::{c_char, c_int, c_long, c_uint, c_void, CStr, CString};
use std::sync::{Mutex, OnceLock};

const RTLD_LAZY: c_int = 1;
const FT_LOAD_RENDER: i32 = 4;
const FT_PIXEL_MODE_MONO: u8 = 1;

// Exact x86_64/aarch64 Linux libfreetype.so.6 struct offsets (verified against freetype.h)
const FT_FACE_GLYPH_OFFSET: usize = 152;
const FT_SLOT_ADVANCE_OFFSET: usize = 128;
const FT_SLOT_BITMAP_OFFSET: usize = 152;
const FT_SLOT_BITMAP_LEFT_OFFSET: usize = 192;
const FT_SLOT_BITMAP_TOP_OFFSET: usize = 196;

extern "C" {
    fn dlopen(filename: *const c_char, flags: c_int) -> *mut c_void;
    fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
}

#[derive(Debug, Clone, Copy)]
pub struct ShapedGlyph {
    pub codepoint: u32,
    pub cluster: u32,
    pub x_advance: i32,
    pub y_advance: i32,
    pub x_offset: i32,
    pub y_offset: i32,
}

/// Anti-aliased 8-bit alpha glyph bitmap rasterized by FreeType 2.
#[derive(Debug, Clone)]
pub struct RasterizedGlyph {
    pub glyph_index: u32,
    pub width: u32,
    pub height: u32,
    pub left: i32,
    pub top: i32,
    pub advance_x_26_6: i32,
    pub bitmap: Vec<u8>,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct HbGlyphInfo {
    codepoint: u32,
    mask: u32,
    cluster: u32,
    var1: u32,
    var2: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct HbGlyphPosition {
    x_advance: i32,
    y_advance: i32,
    x_offset: i32,
    y_offset: i32,
    var: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct FtBitmap {
    rows: u32,
    width: u32,
    pitch: i32,
    _pad: u32,
    buffer: *const u8,
    num_grays: u16,
    pixel_mode: u8,
}

struct FtState {
    ft_library: *mut c_void,
    faces: HashMap<String, usize>,
}

unsafe impl Send for FtState {}

#[repr(C)]
pub struct FcFontSet {
    nfont: c_int,
    sfont: c_int,
    fonts: *mut *mut c_void,
}

/// One installed face: Fontconfig weight (0 thin .. 80 regular .. 200 bold .. 210 black),
/// slant (0 roman, 100 italic, 110 oblique) and spacing.
#[derive(Clone, Debug, PartialEq)]
pub struct InstalledFont {
    pub family: String,
    pub style: String,
    pub postscript_name: String,
    pub weight: i32,
    pub slant: i32,
    pub monospace: bool,
    pub path: String,
}

pub struct TextEngine {
    fc_lib: *mut c_void,
    ft_lib: *mut c_void,
    hb_lib: *mut c_void,
    font_cache: Mutex<HashMap<String, String>>,
    ft_state: Mutex<FtState>,
}

unsafe impl Send for TextEngine {}
unsafe impl Sync for TextEngine {}

static TEXT_ENGINE: OnceLock<TextEngine> = OnceLock::new();

impl TextEngine {
    pub fn global() -> &'static Self {
        TEXT_ENGINE.get_or_init(|| Self {
            fc_lib: unsafe { dlopen(b"libfontconfig.so.1\0".as_ptr() as *const c_char, RTLD_LAZY) },
            ft_lib: unsafe { dlopen(b"libfreetype.so.6\0".as_ptr() as *const c_char, RTLD_LAZY) },
            hb_lib: unsafe { dlopen(b"libharfbuzz.so.0\0".as_ptr() as *const c_char, RTLD_LAZY) },
            font_cache: Mutex::new(HashMap::new()),
            ft_state: Mutex::new(FtState {
                ft_library: std::ptr::null_mut(),
                faces: HashMap::new(),
            }),
        })
    }

    pub fn is_available(&self) -> bool {
        !self.fc_lib.is_null() && !self.ft_lib.is_null() && !self.hb_lib.is_null()
    }

    /// Resolve a font family (e.g. "sans-serif", "SF Pro", "Menlo") to a concrete TTF/OTF path via Fontconfig.
    pub fn resolve_font_path(&self, family: &str) -> Option<String> {
        if let Ok(cache) = self.font_cache.lock() {
            if let Some(p) = cache.get(family) {
                return Some(p.clone());
            }
        }
        if self.fc_lib.is_null() {
            return None;
        }
        // A style can follow the family's name, as in "SF Pro:bold".
        let (name, style) = family.split_at(family.find(':').unwrap_or(family.len()));
        let mapped = match name {
            "SF Pro" | "SF Pro Text" | "SF Pro Display" | ".AppleSystemUIFont" | "Helvetica" | "Helvetica Neue" => "sans-serif",
            "SF Mono" | "Menlo" | "Monaco" | "Courier" => "monospace",
            other => other,
        };
        let resolved = unsafe {
            macro_rules! fc { ($n:literal, $t:ty) => { std::mem::transmute::<_, $t>(dlsym(self.fc_lib, concat!($n, "\0").as_ptr() as *const c_char)) }; }
            let fc_init = fc!("FcInitLoadConfigAndFonts", extern "C" fn() -> *mut c_void);
            let fc_name_parse = fc!("FcNameParse", extern "C" fn(*const c_char) -> *mut c_void);
            let fc_cfg_sub = fc!("FcConfigSubstitute", extern "C" fn(*mut c_void, *mut c_void, c_int) -> c_int);
            let fc_def_sub = fc!("FcDefaultSubstitute", extern "C" fn(*mut c_void));
            let fc_font_match = fc!("FcFontMatch", extern "C" fn(*mut c_void, *mut c_void, *mut c_int) -> *mut c_void);
            let fc_pat_get_str = fc!("FcPatternGetString", extern "C" fn(*mut c_void, *const c_char, c_int, *mut *const c_char) -> c_int);
            let fc_pat_destroy = fc!("FcPatternDestroy", extern "C" fn(*mut c_void));
            let fc_cfg_destroy = fc!("FcConfigDestroy", extern "C" fn(*mut c_void));

            let cfg = fc_init();
            if cfg.is_null() { return None; }
            let cname = CString::new(format!("{mapped}{style}")).ok()?;
            let pat = fc_name_parse(cname.as_ptr());
            if pat.is_null() {
                fc_cfg_destroy(cfg);
                return None;
            }
            fc_cfg_sub(cfg, pat, 0);
            fc_def_sub(pat);
            let mut result = 0;
            let matched = fc_font_match(cfg, pat, &mut result);
            let mut out = None;
            if !matched.is_null() {
                let mut file_ptr: *const c_char = std::ptr::null();
                if fc_pat_get_str(matched, b"file\0".as_ptr() as *const c_char, 0, &mut file_ptr) == 0
                    && !file_ptr.is_null()
                {
                    out = Some(CStr::from_ptr(file_ptr).to_string_lossy().into_owned());
                }
                fc_pat_destroy(matched);
            }
            fc_pat_destroy(pat);
            fc_cfg_destroy(cfg);
            out
        };
        if let Some(ref p) = resolved {
            if let Ok(mut cache) = self.font_cache.lock() {
                cache.insert(family.to_owned(), p.clone());
            }
        }
        resolved
    }

    /// Every installed font face Fontconfig knows, sorted by family then style.
    pub fn installed_fonts(&self) -> Vec<InstalledFont> {
        if self.fc_lib.is_null() {
            return Vec::new();
        }
        let mut out = unsafe {
            macro_rules! fc { ($n:literal, $t:ty) => { std::mem::transmute::<_, $t>(dlsym(self.fc_lib, concat!($n, "\0").as_ptr() as *const c_char)) }; }
            let fc_init = fc!("FcInitLoadConfigAndFonts", extern "C" fn() -> *mut c_void);
            let fc_pat_create = fc!("FcPatternCreate", extern "C" fn() -> *mut c_void);
            let fc_os_build = fc!("FcObjectSetCreate", extern "C" fn() -> *mut c_void);
            let fc_os_add = fc!("FcObjectSetAdd", extern "C" fn(*mut c_void, *const c_char) -> c_int);
            let fc_font_list = fc!("FcFontList", extern "C" fn(*mut c_void, *mut c_void, *mut c_void) -> *mut FcFontSet);
            let fc_pat_get_str = fc!("FcPatternGetString", extern "C" fn(*mut c_void, *const c_char, c_int, *mut *const c_char) -> c_int);
            let fc_pat_get_int = fc!("FcPatternGetInteger", extern "C" fn(*mut c_void, *const c_char, c_int, *mut c_int) -> c_int);
            let fc_set_destroy = fc!("FcFontSetDestroy", extern "C" fn(*mut FcFontSet));
            let fc_os_destroy = fc!("FcObjectSetDestroy", extern "C" fn(*mut c_void));
            let fc_pat_destroy = fc!("FcPatternDestroy", extern "C" fn(*mut c_void));
            let fc_cfg_destroy = fc!("FcConfigDestroy", extern "C" fn(*mut c_void));
            let cfg = fc_init();
            if cfg.is_null() {
                return Vec::new();
            }
            let pat = fc_pat_create();
            let os = fc_os_build();
            for k in [&b"family\0"[..], b"style\0", b"postscriptname\0", b"weight\0", b"slant\0", b"spacing\0", b"file\0"] {
                fc_os_add(os, k.as_ptr() as *const c_char);
            }
            let set = fc_font_list(cfg, pat, os);
            let mut fonts = Vec::new();
            if !set.is_null() {
                let fs = &*set;
                for i in 0..fs.nfont.max(0) as usize {
                    let p = *fs.fonts.add(i);
                    let get_s = |k: &[u8]| {
                        let mut v: *const c_char = std::ptr::null();
                        (fc_pat_get_str(p, k.as_ptr() as *const c_char, 0, &mut v) == 0 && !v.is_null())
                            .then(|| CStr::from_ptr(v).to_string_lossy().into_owned())
                    };
                    let get_i = |k: &[u8], d: c_int| {
                        let mut v: c_int = d;
                        if fc_pat_get_int(p, k.as_ptr() as *const c_char, 0, &mut v) == 0 { v } else { d }
                    };
                    let Some(family) = get_s(b"family\0") else { continue };
                    fonts.push(InstalledFont {
                        style: get_s(b"style\0").unwrap_or_else(|| "Regular".into()),
                        postscript_name: get_s(b"postscriptname\0").unwrap_or_else(|| family.replace(' ', "")),
                        family,
                        weight: get_i(b"weight\0", 80),
                        slant: get_i(b"slant\0", 0),
                        monospace: get_i(b"spacing\0", 0) >= 100,
                        path: get_s(b"file\0").unwrap_or_default(),
                    });
                }
                fc_set_destroy(set);
            }
            fc_os_destroy(os);
            fc_pat_destroy(pat);
            fc_cfg_destroy(cfg);
            fonts
        };
        out.sort_by(|a, b| a.family.cmp(&b.family).then(a.weight.cmp(&b.weight)).then(a.slant.cmp(&b.slant)).then(a.style.cmp(&b.style)));
        out.dedup_by(|a, b| a.postscript_name == b.postscript_name);
        out
    }

    /// Shape a UTF-8 string using native HarfBuzz + default sans-serif font.
    pub fn shape_text(&self, text: &str, size_pt: f64) -> Vec<ShapedGlyph> {
        let Some(font_path) = self.resolve_font_path("sans-serif") else {
            return Vec::new();
        };
        self.shape_text_with_font(&font_path, text, size_pt)
    }

    /// Shape a UTF-8 string with a specific TTF/OTF font path via HarfBuzz.
    pub fn shape_text_with_font(&self, font_path: &str, text: &str, size_pt: f64) -> Vec<ShapedGlyph> {
        if self.hb_lib.is_null() || text.is_empty() {
            return Vec::new();
        }
        unsafe {
            macro_rules! hb { ($n:literal, $t:ty) => { std::mem::transmute::<_, $t>(dlsym(self.hb_lib, concat!($n, "\0").as_ptr() as *const c_char)) }; }
            let hb_blob_from_file = hb!("hb_blob_create_from_file", extern "C" fn(*const c_char) -> *mut c_void);
            let hb_face_create = hb!("hb_face_create", extern "C" fn(*mut c_void, c_uint) -> *mut c_void);
            let hb_font_create = hb!("hb_font_create", extern "C" fn(*mut c_void) -> *mut c_void);
            let hb_font_set_scale = hb!("hb_font_set_scale", extern "C" fn(*mut c_void, c_int, c_int));
            let hb_buf_create = hb!("hb_buffer_create", extern "C" fn() -> *mut c_void);
            let hb_buf_add_utf8 = hb!("hb_buffer_add_utf8", extern "C" fn(*mut c_void, *const c_char, c_int, c_uint, c_int));
            let hb_buf_guess = hb!("hb_buffer_guess_segment_properties", extern "C" fn(*mut c_void));
            let hb_shape = hb!("hb_shape", extern "C" fn(*mut c_void, *mut c_void, *const c_void, c_uint));
            let hb_buf_infos = hb!("hb_buffer_get_glyph_infos", extern "C" fn(*mut c_void, *mut c_uint) -> *const HbGlyphInfo);
            let hb_buf_pos = hb!("hb_buffer_get_glyph_positions", extern "C" fn(*mut c_void, *mut c_uint) -> *const HbGlyphPosition);
            let hb_buf_destroy = hb!("hb_buffer_destroy", extern "C" fn(*mut c_void));
            let hb_font_destroy = hb!("hb_font_destroy", extern "C" fn(*mut c_void));
            let hb_face_destroy = hb!("hb_face_destroy", extern "C" fn(*mut c_void));
            let hb_blob_destroy = hb!("hb_blob_destroy", extern "C" fn(*mut c_void));

            let Ok(cpath) = CString::new(font_path) else { return Vec::new(); };
            let blob = hb_blob_from_file(cpath.as_ptr());
            let face = hb_face_create(blob, 0);
            let font = hb_font_create(face);
            let scale = (size_pt.max(1.0) * 64.0) as c_int;
            hb_font_set_scale(font, scale, scale);

            let buf = hb_buf_create();
            hb_buf_add_utf8(buf, text.as_ptr() as *const c_char, text.len() as c_int, 0, text.len() as c_int);
            hb_buf_guess(buf);
            hb_shape(font, buf, std::ptr::null(), 0);

            let mut count = 0u32;
            let infos = hb_buf_infos(buf, &mut count);
            let mut pos_count = 0u32;
            let positions = hb_buf_pos(buf, &mut pos_count);
            let n = count.min(pos_count) as usize;
            let mut glyphs = Vec::with_capacity(n);
            for i in 0..n {
                let info = *infos.add(i);
                let pos = *positions.add(i);
                glyphs.push(ShapedGlyph {
                    codepoint: info.codepoint,
                    cluster: info.cluster,
                    x_advance: pos.x_advance,
                    y_advance: pos.y_advance,
                    x_offset: pos.x_offset,
                    y_offset: pos.y_offset,
                });
            }

            hb_buf_destroy(buf);
            hb_font_destroy(font);
            hb_face_destroy(face);
            hb_blob_destroy(blob);
            glyphs
        }
    }

    /// Rasterize a single glyph index via real FreeType 2 (`libfreetype.so.6`) into an 8-bit alpha bitmap.
    pub fn rasterize_glyph(&self, font_path: &str, glyph_index: u32, size_px: u32) -> Option<RasterizedGlyph> {
        if self.ft_lib.is_null() {
            return None;
        }
        let mut state = self.ft_state.lock().ok()?;
        unsafe {
            let ft_init: extern "C" fn(*mut *mut c_void) -> c_int =
                std::mem::transmute(dlsym(self.ft_lib, b"FT_Init_FreeType\0".as_ptr() as *const c_char));
            let ft_new_face: extern "C" fn(*mut c_void, *const c_char, c_long, *mut *mut c_void) -> c_int =
                std::mem::transmute(dlsym(self.ft_lib, b"FT_New_Face\0".as_ptr() as *const c_char));
            let ft_set_px: extern "C" fn(*mut c_void, c_uint, c_uint) -> c_int =
                std::mem::transmute(dlsym(self.ft_lib, b"FT_Set_Pixel_Sizes\0".as_ptr() as *const c_char));
            let ft_load_glyph: extern "C" fn(*mut c_void, c_uint, i32) -> c_int =
                std::mem::transmute(dlsym(self.ft_lib, b"FT_Load_Glyph\0".as_ptr() as *const c_char));

            if state.ft_library.is_null() && ft_init(&mut state.ft_library) != 0 {
                return None;
            }
            let face = if let Some(&ptr) = state.faces.get(font_path) {
                ptr as *mut c_void
            } else {
                let cpath = CString::new(font_path).ok()?;
                let mut f: *mut c_void = std::ptr::null_mut();
                if ft_new_face(state.ft_library, cpath.as_ptr(), 0, &mut f) != 0 || f.is_null() {
                    return None;
                }
                state.faces.insert(font_path.to_owned(), f as usize);
                f
            };

            let px = size_px.max(6);
            if ft_set_px(face, 0, px) != 0 {
                return None;
            }
            if ft_load_glyph(face, glyph_index, FT_LOAD_RENDER) != 0 {
                return None;
            }

            let face_bytes = face as *const u8;
            let slot_ptr = *(face_bytes.add(FT_FACE_GLYPH_OFFSET) as *const *const u8);
            if slot_ptr.is_null() {
                return None;
            }
            let adv_x = *(slot_ptr.add(FT_SLOT_ADVANCE_OFFSET) as *const c_long) as i32;
            let bm = *(slot_ptr.add(FT_SLOT_BITMAP_OFFSET) as *const FtBitmap);
            let left = *(slot_ptr.add(FT_SLOT_BITMAP_LEFT_OFFSET) as *const c_int);
            let top = *(slot_ptr.add(FT_SLOT_BITMAP_TOP_OFFSET) as *const c_int);

            let w = bm.width;
            let h = bm.rows;
            let mut bitmap = vec![0u8; (w as usize) * (h as usize)];
            if !bm.buffer.is_null() && w > 0 && h > 0 {
                let pitch = bm.pitch;
                for row in 0..h as usize {
                    let src_row = if pitch >= 0 {
                        bm.buffer.add(row * (pitch as usize))
                    } else {
                        bm.buffer.add((h as usize - 1 - row) * ((-pitch) as usize))
                    };
                    for col in 0..w as usize {
                        let alpha = if bm.pixel_mode == FT_PIXEL_MODE_MONO {
                            let byte = *src_row.add(col / 8);
                            if (byte & (0x80 >> (col % 8))) != 0 { 255 } else { 0 }
                        } else {
                            *src_row.add(col)
                        };
                        bitmap[row * (w as usize) + col] = alpha;
                    }
                }
            }
            Some(RasterizedGlyph {
                glyph_index,
                width: w,
                height: h,
                left,
                top,
                advance_x_26_6: adv_x,
                bitmap,
            })
        }
    }

    /// Shape + rasterize a full UTF-8 run returning `(pen_x_px, pen_y_px, RasterizedGlyph)` entries.
    pub fn render_text_run(&self, font_path: &str, text: &str, size_pt: f64) -> Vec<(i32, i32, RasterizedGlyph)> {
        let shaped = self.shape_text_with_font(font_path, text, size_pt);
        let px = size_pt.round().max(6.0) as u32;
        let mut pen_x_26_6 = 0i32;
        let mut pen_y_26_6 = 0i32;
        let mut out = Vec::with_capacity(shaped.len());
        for g in shaped {
            if let Some(rg) = self.rasterize_glyph(font_path, g.codepoint, px) {
                let gx = ((pen_x_26_6 + g.x_offset) >> 6) + rg.left;
                let gy = ((pen_y_26_6 - g.y_offset) >> 6) - rg.top;
                out.push((gx, gy, rg));
            }
            pen_x_26_6 += g.x_advance;
            pen_y_26_6 += g.y_advance;
        }
        out
    }
}
