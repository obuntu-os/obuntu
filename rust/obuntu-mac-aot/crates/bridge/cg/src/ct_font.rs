//! Real CoreText (`CTFont`, `CTFontDescriptor`, `CTLine`, `CTRun`, `CTFramesetter`, `CTFrame`)
//! and CoreGraphics Font (`CGFont`, `CGDataProvider`) bridge backed by real Linux system
//! TrueType/OpenType SFNT font files via Fontconfig + `TextEngine`.
//!
//! Parses real SFNT/TTF tables (`head`, `hhea`, `maxp`, `OS/2`, `name`, `cmap`, `loca`, `glyf`,
//! `hmtx`, `post`) directly from the underlying font bytes so Skia (`SkTypeface_Mac`), HarfBuzz,
//! Chromium/CEF, and Sketch can read real glyph outlines, metrics, advances, and tables natively.

use crate::cg_extra::cg_rect_union;
use crate::context::CGContext;
use crate::text::{CFAttributedString, CTFont, CTLine};
use crate::types::{CGAffineTransform, CGPoint, CGRect, CGSize};
use obuntu_abi_darwin::cf::{
    cf_array_append_value, cf_array_create_mutable, cf_dict_create_mutable, cf_dict_get_value,
    cf_dict_set_value, cf_number_create, cf_number_get_value, cf_url_create_from_fs_rep,
    cf_url_get_fs_rep,
};
use obuntu_abi_darwin::cf_extra::{
    CfRange, K_CF_TYPE_ARRAY_CALLBACKS, K_CF_TYPE_DICT_KEY_CALLBACKS,
    K_CF_TYPE_DICT_VALUE_CALLBACKS,
};
use obuntu_abi_darwin::sysctl::{
    cf_data_create, cf_data_get_byte_ptr, cf_data_get_length, cf_string_create_with_cstr,
    cf_string_get_cstr_ptr,
};
use obuntu_bridge_wayland::TextEngine;
use std::collections::HashMap;
use std::ffi::{c_char, c_void, CStr, CString};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

const CG_DATA_PROVIDER_MAGIC: u64 = 0x4347_4450_524f_5631; // "CGDPROV1"
const CG_FONT_MAGIC: u64 = 0x4347_464f_4e54_3031;          // "CGFONT01"
const CT_DESC_MAGIC: u64 = 0x4354_4445_5343_3031;          // "CTDESC01"
const CT_RUN_MAGIC: u64 = 0x4354_5255_4e30_3031;           // "CTRUN001"
const CT_FRAMESETTER_MAGIC: u64 = 0x4354_4653_4554_3031;   // "CTFSET01"
const CT_FRAME_MAGIC: u64 = 0x4354_4652_414d_3031;         // "CTFRAM01"

const CF_TYPE_ID_CG_FONT: usize = 0x1040;
const CF_TYPE_ID_CT_FONT_DESCRIPTOR: usize = 0x1041;

const SYSTEM_TTF_FALLBACKS: &[&str] = &[
    "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
    "/usr/share/fonts/truetype/liberation/LiberationSans-Regular.ttf",
    "/usr/share/fonts/truetype/ubuntu/Ubuntu-R.ttf",
    "/usr/share/fonts/truetype/freefont/FreeSans.ttf",
    "/usr/share/fonts/truetype/noto/NotoSans-Regular.ttf",
];

// --- Big-endian SFNT helpers ---

#[inline]
fn be_u16(b: &[u8], off: usize) -> Option<u16> {
    let s = b.get(off..off + 2)?;
    Some(u16::from_be_bytes([s[0], s[1]]))
}

#[inline]
fn be_i16(b: &[u8], off: usize) -> Option<i16> {
    let s = b.get(off..off + 2)?;
    Some(i16::from_be_bytes([s[0], s[1]]))
}

#[inline]
fn be_u32(b: &[u8], off: usize) -> Option<u32> {
    let s = b.get(off..off + 4)?;
    Some(u32::from_be_bytes([s[0], s[1], s[2], s[3]]))
}

#[inline]
fn be_i32(b: &[u8], off: usize) -> Option<i32> {
    let s = b.get(off..off + 4)?;
    Some(i32::from_be_bytes([s[0], s[1], s[2], s[3]]))
}

pub const fn fourcc(s: &[u8; 4]) -> u32 {
    u32::from_be_bytes(*s)
}

// --- Parsed SFNT / TrueType Font ---

#[derive(Debug, Clone)]
pub struct SfntFont {
    pub raw: Vec<u8>,
    pub tables: HashMap<u32, (usize, usize)>,
    pub table_tags: Vec<u32>,
    pub units_per_em: u16,
    pub bbox_fu: [i16; 4], // [xMin, yMin, xMax, yMax]
    pub mac_style: u16,
    pub index_to_loc_format: i16,
    pub ascent: i16,
    pub descent: i16, // negative per TrueType hhea
    pub leading: i16,
    pub num_hmetrics: u16,
    pub num_glyphs: u16,
    pub cap_height: i16,
    pub x_height: i16,
    pub weight_class: u16,
    pub fs_selection: u16,
    pub italic_angle: f64,
    pub underline_position: i16,
    pub underline_thickness: i16,
    pub is_fixed_pitch: bool,
    pub family_name: String,
    pub style_name: String,
    pub full_name: String,
    pub postscript_name: String,
    pub font_path: String,
}

impl SfntFont {
    pub fn from_bytes(raw: Vec<u8>, fallback_family: &str, font_path: String) -> Option<Self> {
        if raw.len() < 12 {
            return None;
        }
        let sfnt_offset = if &raw[0..4] == b"ttcf" {
            // TrueType Collection: pick face 0 offset at byte 12
            let num_fonts = be_u32(&raw, 8)?;
            if num_fonts == 0 {
                return None;
            }
            be_u32(&raw, 12)? as usize
        } else {
            0usize
        };
        let magic = be_u32(&raw, sfnt_offset)?;
        let valid_sfnt = matches!(
            magic,
            0x0001_0000 | 0x4F54_544F /* OTTO */ | 0x7472_7565 /* true */ | 0x7479_7031 /* typ1 */
        );
        if !valid_sfnt {
            return None;
        }
        let num_tables = be_u16(&raw, sfnt_offset + 4)? as usize;
        let mut tables = HashMap::with_capacity(num_tables);
        let mut table_tags = Vec::with_capacity(num_tables);
        for i in 0..num_tables {
            let rec = sfnt_offset + 12 + i * 16;
            if rec + 16 > raw.len() {
                break;
            }
            let tag = be_u32(&raw, rec)?;
            let offset = be_u32(&raw, rec + 8)? as usize;
            let length = be_u32(&raw, rec + 12)? as usize;
            if offset <= raw.len() && offset.saturating_add(length) <= raw.len() {
                tables.insert(tag, (offset, length));
                table_tags.push(tag);
            }
        }

        let slice_of = |tag: &[u8; 4]| -> Option<&[u8]> {
            let &(off, len) = tables.get(&fourcc(tag))?;
            raw.get(off..off + len)
        };

        // head
        let (units_per_em, bbox_fu, mac_style, index_to_loc_format) =
            if let Some(head) = slice_of(b"head") {
                (
                    be_u16(head, 18).unwrap_or(2048).max(16),
                    [
                        be_i16(head, 36).unwrap_or(0),
                        be_i16(head, 38).unwrap_or(-400),
                        be_i16(head, 40).unwrap_or(2000),
                        be_i16(head, 42).unwrap_or(1800),
                    ],
                    be_u16(head, 44).unwrap_or(0),
                    be_i16(head, 50).unwrap_or(0),
                )
            } else {
                (2048, [0, -400, 2000, 1800], 0, 0)
            };

        // hhea
        let (ascent, descent, leading, num_hmetrics) = if let Some(hhea) = slice_of(b"hhea") {
            (
                be_i16(hhea, 4).unwrap_or((units_per_em as f64 * 0.8) as i16),
                be_i16(hhea, 6).unwrap_or(-((units_per_em as f64 * 0.2) as i16)),
                be_i16(hhea, 8).unwrap_or(0),
                be_u16(hhea, 34).unwrap_or(1),
            )
        } else {
            (
                (units_per_em as f64 * 0.8) as i16,
                -((units_per_em as f64 * 0.2) as i16),
                0,
                1,
            )
        };

        // maxp
        let num_glyphs = slice_of(b"maxp")
            .and_then(|m| be_u16(m, 4))
            .unwrap_or(256)
            .max(1);

        // OS/2
        let mut weight_class = 400u16;
        let mut fs_selection = 0u16;
        let mut x_height = (ascent as f64 * 0.52) as i16;
        let mut cap_height = (ascent as f64 * 0.72) as i16;
        if let Some(os2) = slice_of(b"OS/2") {
            let ver = be_u16(os2, 0).unwrap_or(0);
            weight_class = be_u16(os2, 4).unwrap_or(400);
            fs_selection = be_u16(os2, 62).unwrap_or(0);
            if ver >= 2 && os2.len() >= 90 {
                if let Some(xh) = be_i16(os2, 86) {
                    if xh > 0 {
                        x_height = xh;
                    }
                }
                if let Some(ch) = be_i16(os2, 88) {
                    if ch > 0 {
                        cap_height = ch;
                    }
                }
            }
        }

        // post
        let mut italic_angle = 0.0f64;
        let mut underline_position = -((units_per_em as f64 * 0.1) as i16);
        let mut underline_thickness = ((units_per_em as f64 * 0.05) as i16).max(1);
        let mut is_fixed_pitch = false;
        if let Some(post) = slice_of(b"post") {
            if let Some(fixed) = be_i32(post, 4) {
                italic_angle = fixed as f64 / 65536.0;
            }
            if let Some(up) = be_i16(post, 8) {
                underline_position = up;
            }
            if let Some(ut) = be_i16(post, 10) {
                if ut != 0 {
                    underline_thickness = ut;
                }
            }
            if let Some(fp) = be_u32(post, 12) {
                is_fixed_pitch = fp != 0;
            }
        }

        // name table
        let mut family_name = fallback_family.to_owned();
        let mut style_name = "Regular".to_owned();
        let mut full_name = fallback_family.to_owned();
        let mut postscript_name = fallback_family.replace(' ', "");
        if let Some(name_tbl) = slice_of(b"name") {
            if let Some(s) = parse_name_id(name_tbl, 1) {
                family_name = s;
            }
            if let Some(s) = parse_name_id(name_tbl, 2) {
                style_name = s;
            }
            if let Some(s) = parse_name_id(name_tbl, 4) {
                full_name = s;
            }
            if let Some(s) = parse_name_id(name_tbl, 6) {
                postscript_name = s;
            }
        }

        Some(Self {
            raw,
            tables,
            table_tags,
            units_per_em,
            bbox_fu,
            mac_style,
            index_to_loc_format,
            ascent,
            descent,
            leading,
            num_hmetrics,
            num_glyphs,
            cap_height,
            x_height,
            weight_class,
            fs_selection,
            italic_angle,
            underline_position,
            underline_thickness,
            is_fixed_pitch,
            family_name,
            style_name,
            full_name,
            postscript_name,
            font_path,
        })
    }

    pub fn table_slice(&self, tag: u32) -> Option<&[u8]> {
        let &(off, len) = self.tables.get(&tag)?;
        self.raw.get(off..off + len)
    }

    pub fn symbolic_traits(&self) -> u32 {
        let mut t = 0u32;
        if (self.mac_style & 2) != 0 || (self.fs_selection & 1) != 0 || self.italic_angle.abs() > 0.1 {
            t |= 1 << 0; // kCTFontTraitItalic
        }
        if (self.mac_style & 1) != 0 || (self.fs_selection & 0x20) != 0 || self.weight_class >= 600 {
            t |= 1 << 1; // kCTFontTraitBold
        }
        if self.is_fixed_pitch {
            t |= 1 << 10; // kCTFontTraitMonoSpace
        }
        t
    }

    /// Map a Unicode scalar codepoint to a glyph ID using the font's real `cmap` table
    /// (format 12 full Unicode, falling back to format 4 BMP).
    pub fn glyph_for_codepoint(&self, cp: u32) -> u16 {
        let Some(cmap) = self.table_slice(fourcc(b"cmap")) else {
            return 0;
        };
        let Some(num_sub) = be_u16(cmap, 2) else {
            return 0;
        };
        let mut fmt12_off = None;
        let mut fmt4_off = None;
        for i in 0..num_sub as usize {
            let rec = 4 + i * 8;
            let (Some(pid), Some(eid), Some(off)) =
                (be_u16(cmap, rec), be_u16(cmap, rec + 2), be_u32(cmap, rec + 4))
            else {
                break;
            };
            let off = off as usize;
            let Some(fmt) = be_u16(cmap, off) else {
                continue;
            };
            if fmt == 12 && ((pid == 3 && eid == 10) || pid == 0) {
                fmt12_off = Some(off);
            } else if fmt == 4 && ((pid == 3 && eid == 1) || pid == 0) && fmt4_off.is_none() {
                fmt4_off = Some(off);
            }
        }
        if let Some(off) = fmt12_off {
            if let Some(gid) = lookup_cmap_format12(cmap, off, cp) {
                if gid != 0 {
                    return gid;
                }
            }
        }
        if cp <= 0xFFFF {
            if let Some(off) = fmt4_off {
                if let Some(gid) = lookup_cmap_format4(cmap, off, cp as u16) {
                    return gid;
                }
            }
        }
        0
    }

    /// Read real horizontal advance width in font units from `hmtx`.
    pub fn advance_fu(&self, gid: u16) -> i32 {
        let Some(hmtx) = self.table_slice(fourcc(b"hmtx")) else {
            return (self.units_per_em as i32) / 2;
        };
        let nh = (self.num_hmetrics as usize).max(1);
        let idx = (gid as usize).min(nh - 1);
        be_u16(hmtx, idx * 4)
            .map(|v| v as i32)
            .unwrap_or((self.units_per_em as i32) / 2)
    }

    /// Read real glyph bounding box `[xMin, yMin, xMax, yMax]` in font units from `loca` + `glyf`.
    pub fn glyph_bbox_fu(&self, gid: u16) -> [i16; 4] {
        let (Some(loca), Some(glyf)) =
            (self.table_slice(fourcc(b"loca")), self.table_slice(fourcc(b"glyf")))
        else {
            let adv = self.advance_fu(gid) as i16;
            return [0, self.descent, adv, self.ascent];
        };
        let g = gid as usize;
        let (off0, off1) = if self.index_to_loc_format == 0 {
            let Some(a) = be_u16(loca, g * 2) else { return [0, 0, 0, 0]; };
            let Some(b) = be_u16(loca, (g + 1) * 2) else { return [0, 0, 0, 0]; };
            ((a as usize) * 2, (b as usize) * 2)
        } else {
            let Some(a) = be_u32(loca, g * 4) else { return [0, 0, 0, 0]; };
            let Some(b) = be_u32(loca, (g + 1) * 4) else { return [0, 0, 0, 0]; };
            (a as usize, b as usize)
        };
        if off0 >= off1 || off0 + 10 > glyf.len() {
            return [0, 0, 0, 0];
        }
        [
            be_i16(glyf, off0 + 2).unwrap_or(0),
            be_i16(glyf, off0 + 4).unwrap_or(0),
            be_i16(glyf, off0 + 6).unwrap_or(0),
            be_i16(glyf, off0 + 8).unwrap_or(0),
        ]
    }

    pub fn glyph_id_for_name(&self, name: &str) -> u16 {
        if name.len() == 1 {
            if let Some(ch) = name.chars().next() {
                return self.glyph_for_codepoint(ch as u32);
            }
        }
        if let Some(hex) = name.strip_prefix("uni") {
            if let Ok(cp) = u32::from_str_radix(hex, 16) {
                return self.glyph_for_codepoint(cp);
            }
        }
        if let Some(num) = name.strip_prefix("gid") {
            if let Ok(g) = num.parse::<u16>() {
                return g.min(self.num_glyphs.saturating_sub(1));
            }
        }
        let cp = match name {
            "space" => ' ' as u32,
            "exclam" => '!' as u32,
            "quotedbl" => '"' as u32,
            "numbersign" => '#' as u32,
            "dollar" => '$' as u32,
            "percent" => '%' as u32,
            "ampersand" => '&' as u32,
            "quotesingle" => '\'' as u32,
            "parenleft" => '(' as u32,
            "parenright" => ')' as u32,
            "asterisk" => '*' as u32,
            "plus" => '+' as u32,
            "comma" => ',' as u32,
            "hyphen" | "minus" => '-' as u32,
            "period" => '.' as u32,
            "slash" => '/' as u32,
            "zero" => '0' as u32,
            "one" => '1' as u32,
            "two" => '2' as u32,
            "three" => '3' as u32,
            "four" => '4' as u32,
            "five" => '5' as u32,
            "six" => '6' as u32,
            "seven" => '7' as u32,
            "eight" => '8' as u32,
            "nine" => '9' as u32,
            "colon" => ':' as u32,
            "semicolon" => ';' as u32,
            "less" => '<' as u32,
            "equal" => '=' as u32,
            "greater" => '>' as u32,
            "question" => '?' as u32,
            "at" => '@' as u32,
            "underscore" => '_' as u32,
            "bullet" => 0x2022,
            "ellipsis" => 0x2026,
            _ => return 0,
        };
        self.glyph_for_codepoint(cp)
    }
}

fn parse_name_id(tbl: &[u8], target_id: u16) -> Option<String> {
    let count = be_u16(tbl, 2)? as usize;
    let str_off = be_u16(tbl, 4)? as usize;
    let mut fallback_mac = None;
    for i in 0..count {
        let rec = 6 + i * 12;
        if rec + 12 > tbl.len() {
            break;
        }
        let pid = be_u16(tbl, rec)?;
        let name_id = be_u16(tbl, rec + 6)?;
        if name_id != target_id {
            continue;
        }
        let length = be_u16(tbl, rec + 8)? as usize;
        let offset = be_u16(tbl, rec + 10)? as usize;
        let start = str_off.saturating_add(offset);
        let Some(slice) = tbl.get(start..start + length) else {
            continue;
        };
        if pid == 3 || pid == 0 {
            let units: Vec<u16> = slice
                .chunks_exact(2)
                .map(|c| u16::from_be_bytes([c[0], c[1]]))
                .collect();
            let s = String::from_utf16_lossy(&units);
            if !s.is_empty() {
                return Some(s);
            }
        } else if pid == 1 && fallback_mac.is_none() {
            let s = String::from_utf8_lossy(slice).into_owned();
            if !s.is_empty() {
                fallback_mac = Some(s);
            }
        }
    }
    fallback_mac
}

fn lookup_cmap_format12(cmap: &[u8], off: usize, cp: u32) -> Option<u16> {
    let n_groups = be_u32(cmap, off + 12)? as usize;
    let mut lo = 0usize;
    let mut hi = n_groups;
    while lo < hi {
        let mid = lo + (hi - lo) / 2;
        let g = off + 16 + mid * 12;
        let start = be_u32(cmap, g)?;
        let end = be_u32(cmap, g + 4)?;
        if cp < start {
            hi = mid;
        } else if cp > end {
            lo = mid + 1;
        } else {
            let start_gid = be_u32(cmap, g + 8)?;
            return Some((start_gid + (cp - start)) as u16);
        }
    }
    None
}

fn lookup_cmap_format4(cmap: &[u8], off: usize, cp: u16) -> Option<u16> {
    let seg_count_x2 = be_u16(cmap, off + 6)? as usize;
    let seg_count = seg_count_x2 / 2;
    let end_codes_off = off + 14;
    let start_codes_off = end_codes_off + seg_count_x2 + 2;
    let id_delta_off = start_codes_off + seg_count_x2;
    let id_range_off = id_delta_off + seg_count_x2;
    for i in 0..seg_count {
        let end_code = be_u16(cmap, end_codes_off + i * 2)?;
        if cp > end_code {
            continue;
        }
        let start_code = be_u16(cmap, start_codes_off + i * 2)?;
        if cp < start_code {
            return Some(0);
        }
        let delta = be_i16(cmap, id_delta_off + i * 2)?;
        let range_off = be_u16(cmap, id_range_off + i * 2)? as usize;
        if range_off == 0 {
            return Some((cp as i32 + delta as i32) as u16);
        }
        let glyph_idx_off = id_range_off + i * 2 + range_off + ((cp - start_code) as usize) * 2;
        let raw_gid = be_u16(cmap, glyph_idx_off)?;
        if raw_gid == 0 {
            return Some(0);
        }
        return Some((raw_gid as i32 + delta as i32) as u16);
    }
    Some(0)
}

// --- Cached System Font Resolution ---

static SFNT_PATH_CACHE: OnceLock<Mutex<HashMap<String, Arc<SfntFont>>>> = OnceLock::new();
static DEFAULT_SFNT: OnceLock<Arc<SfntFont>> = OnceLock::new();

fn sfnt_cache() -> &'static Mutex<HashMap<String, Arc<SfntFont>>> {
    SFNT_PATH_CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn load_sfnt_from_path(path: &str, family_hint: &str) -> Option<Arc<SfntFont>> {
    if path.is_empty() {
        return None;
    }
    if let Some(hit) = sfnt_cache().lock().unwrap().get(path).cloned() {
        return Some(hit);
    }
    let bytes = std::fs::read(path).ok()?;
    let parsed = Arc::new(SfntFont::from_bytes(bytes, family_hint, path.to_owned())?);
    sfnt_cache().lock().unwrap().insert(path.to_owned(), Arc::clone(&parsed));
    Some(parsed)
}

pub fn default_sfnt_font() -> Arc<SfntFont> {
    Arc::clone(DEFAULT_SFNT.get_or_init(|| {
        let eng = TextEngine::global();
        if let Some(p) = eng.resolve_font_path("sans-serif") {
            if let Some(f) = load_sfnt_from_path(&p, "Helvetica") {
                return f;
            }
        }
        for &p in SYSTEM_TTF_FALLBACKS {
            if let Some(f) = load_sfnt_from_path(p, "Helvetica") {
                return f;
            }
        }
        // Synthesized minimal valid fallback metadata if container has no TTF files at all
        Arc::new(SfntFont {
            raw: Vec::new(),
            tables: HashMap::new(),
            table_tags: Vec::new(),
            units_per_em: 2048,
            bbox_fu: [0, -400, 1800, 1800],
            mac_style: 0,
            index_to_loc_format: 0,
            ascent: 1638,
            descent: -410,
            leading: 0,
            num_hmetrics: 1,
            num_glyphs: 256,
            cap_height: 1400,
            x_height: 1000,
            weight_class: 400,
            fs_selection: 0,
            italic_angle: 0.0,
            underline_position: -200,
            underline_thickness: 100,
            is_fixed_pitch: false,
            family_name: "Helvetica".into(),
            style_name: "Regular".into(),
            full_name: "Helvetica".into(),
            postscript_name: "Helvetica".into(),
            font_path: String::new(),
        })
    }))
}

pub fn load_sfnt_for_family(family: &str) -> Arc<SfntFont> {
    let eng = TextEngine::global();
    if !family.is_empty() {
        if let Some(p) = eng.resolve_font_path(family) {
            if let Some(f) = load_sfnt_from_path(&p, family) {
                return f;
            }
        }
    }
    default_sfnt_font()
}

// --- CoreFoundation & ObjC string/font interop helpers ---

fn make_cf_string(s: &str) -> *mut c_void {
    let cs = CString::new(s).unwrap_or_else(|_| CString::new("").unwrap());
    cf_string_create_with_cstr(std::ptr::null(), cs.as_ptr(), 0x0800_0100)
}

fn read_cf_or_ns_string(ptr: *const c_void) -> Option<String> {
    if (ptr as usize) <= 0x1000 {
        return None;
    }
    if obuntu_abi_objc::runtime::is_objc_instance(ptr) {
        let utf8 = obuntu_abi_objc::runtime::objc_msgSend(
            ptr as *mut c_void,
            obuntu_abi_objc::selector::intern_sel("UTF8String"),
            0, 0, 0, 0,
        ) as *const c_char;
        if !utf8.is_null() {
            return Some(unsafe { CStr::from_ptr(utf8).to_string_lossy().into_owned() });
        }
        return None;
    }
    let cptr = cf_string_get_cstr_ptr(ptr, 0x0800_0100);
    if !cptr.is_null() {
        return Some(unsafe { CStr::from_ptr(cptr).to_string_lossy().into_owned() });
    }
    None
}

fn read_cf_data_bytes(data: *const c_void) -> Vec<u8> {
    if (data as usize) <= 0x1000 {
        return Vec::new();
    }
    if obuntu_abi_objc::runtime::is_objc_instance(data) {
        let len = obuntu_abi_objc::runtime::objc_msgSend(
            data as *mut c_void,
            obuntu_abi_objc::selector::intern_sel("length"),
            0, 0, 0, 0,
        ) as usize;
        let ptr = obuntu_abi_objc::runtime::objc_msgSend(
            data as *mut c_void,
            obuntu_abi_objc::selector::intern_sel("bytes"),
            0, 0, 0, 0,
        ) as *const u8;
        if !ptr.is_null() && len > 0 && len <= 64 * 1024 * 1024 {
            return unsafe { std::slice::from_raw_parts(ptr, len).to_vec() };
        }
        return Vec::new();
    }
    let len = cf_data_get_length(data);
    let ptr = cf_data_get_byte_ptr(data);
    if !ptr.is_null() && len > 0 && (len as usize) <= 64 * 1024 * 1024 {
        unsafe { std::slice::from_raw_parts(ptr, len as usize).to_vec() }
    } else {
        Vec::new()
    }
}

fn objc_font_size(font: *const c_void) -> Option<f64> {
    if !obuntu_abi_objc::runtime::is_objc_instance(font) {
        return None;
    }
    let cls = obuntu_abi_objc::runtime::object_getClass(font);
    let sel = obuntu_abi_objc::selector::intern_sel("pointSize");
    let imp = obuntu_abi_objc::runtime::class_getMethodImplementation(cls, sel);
    if imp.is_null() {
        return Some(13.0);
    }
    let f: extern "C" fn(*const c_void, *const c_char) -> f64 = unsafe { std::mem::transmute(imp) };
    let sz = f(font, sel);
    Some(if sz.is_finite() && sz > 0.0 { sz } else { 13.0 })
}

fn objc_font_family(font: *const c_void) -> Option<String> {
    if !obuntu_abi_objc::runtime::is_objc_instance(font) {
        return None;
    }
    let ns = obuntu_abi_objc::runtime::objc_msgSend(
        font as *mut c_void,
        obuntu_abi_objc::selector::intern_sel("familyName"),
        0, 0, 0, 0,
    );
    if !ns.is_null() {
        if let Some(s) = read_cf_or_ns_string(ns) {
            if !s.is_empty() {
                return Some(s);
            }
        }
    }
    let fn_ns = obuntu_abi_objc::runtime::objc_msgSend(
        font as *mut c_void,
        obuntu_abi_objc::selector::intern_sel("fontName"),
        0, 0, 0, 0,
    );
    if !fn_ns.is_null() {
        if let Some(s) = read_cf_or_ns_string(fn_ns) {
            if !s.is_empty() {
                return Some(s);
            }
        }
    }
    Some("SF Pro".to_owned())
}

// --- Extra CTFont metadata registry (for custom data/matrix/traits) ---

#[derive(Clone)]
struct CTFontExt {
    sfnt: Arc<SfntFont>,
    matrix: CGAffineTransform,
    traits_override: Option<u32>,
}

static CT_FONT_EXT_STORE: OnceLock<Mutex<HashMap<usize, CTFontExt>>> = OnceLock::new();

fn ct_font_ext_store() -> &'static Mutex<HashMap<usize, CTFontExt>> {
    CT_FONT_EXT_STORE.get_or_init(|| Mutex::new(HashMap::new()))
}

struct ResolvedFont {
    sfnt: Arc<SfntFont>,
    size_pt: f64,
    matrix: CGAffineTransform,
    traits: u32,
}

impl ResolvedFont {
    #[inline]
    fn scale(&self) -> f64 {
        self.size_pt / (self.sfnt.units_per_em.max(1) as f64)
    }

    /// Font units to text space: the point size and the font's own matrix.
    fn glyph_matrix(&self) -> CGAffineTransform {
        CGAffineTransform::scale(self.scale(), self.scale()).concat(self.matrix)
    }
}

/// Safely resolve either a `CTFont*` OR a toll-free bridged `NSFont*` into real SFNT font data.
fn resolve_ct_font(font: *const c_void) -> ResolvedFont {
    if (font as usize) <= 0x1000 {
        let sfnt = default_sfnt_font();
        let traits = sfnt.symbolic_traits();
        return ResolvedFont {
            sfnt,
            size_pt: 13.0,
            matrix: CGAffineTransform::IDENTITY,
            traits,
        };
    }
    if obuntu_abi_objc::runtime::is_objc_instance(font) {
        let fam = objc_font_family(font).unwrap_or_else(|| "SF Pro".to_owned());
        let size_pt = objc_font_size(font).unwrap_or(13.0);
        let sfnt = load_sfnt_for_family(&fam);
        let lower = fam.to_ascii_lowercase();
        let mut traits = sfnt.symbolic_traits();
        if lower.contains("bold") {
            traits |= 1 << 1;
        }
        if lower.contains("italic") || lower.contains("oblique") {
            traits |= 1 << 0;
        }
        return ResolvedFont {
            sfnt,
            size_pt,
            matrix: CGAffineTransform::IDENTITY,
            traits,
        };
    }
    if let Some(ext) = ct_font_ext_store().lock().unwrap().get(&(font as usize)).cloned() {
        let sz = unsafe { (*(font as *const CTFont)).size_pt };
        let size_pt = if sz.is_finite() && sz > 0.0 { sz } else { 13.0 };
        let traits = ext.traits_override.unwrap_or_else(|| ext.sfnt.symbolic_traits());
        return ResolvedFont {
            sfnt: ext.sfnt,
            size_pt,
            matrix: ext.matrix,
            traits,
        };
    }
    let ct = unsafe { &*(font as *const CTFont) };
    let size_pt = if ct.size_pt.is_finite() && ct.size_pt > 0.0 { ct.size_pt } else { 13.0 };
    let sfnt = if !ct.font_path.is_empty() {
        load_sfnt_from_path(&ct.font_path, &ct.family).unwrap_or_else(|| load_sfnt_for_family(&ct.family))
    } else {
        load_sfnt_for_family(&ct.family)
    };
    let traits = sfnt.symbolic_traits();
    ResolvedFont {
        sfnt,
        size_pt,
        matrix: CGAffineTransform::IDENTITY,
        traits,
    }
}

/// Whether two fonts are the same loaded font, at any size.
#[cfg(test)]
pub(crate) fn same_font_data(a: *const c_void, b: *const c_void) -> bool {
    Arc::ptr_eq(&resolve_ct_font(a).sfnt, &resolve_ct_font(b).sfnt)
}

fn alloc_ct_font(
    family: &str,
    size_pt: f64,
    sfnt: Arc<SfntFont>,
    matrix: CGAffineTransform,
    traits_override: Option<u32>,
) -> *mut c_void {
    let sz = if size_pt.is_finite() && size_pt > 0.0 { size_pt } else { 13.0 };
    let ct = CTFont {
        family: family.to_owned(),
        font_path: sfnt.font_path.clone(),
        size_pt: sz,
    };
    let ptr = Box::into_raw(Box::new(ct)) as *mut c_void;
    ct_font_ext_store().lock().unwrap().insert(
        ptr as usize,
        CTFontExt { sfnt, matrix, traits_override },
    );
    ptr
}

// --- CGDataProvider ---

pub type CGDataProviderReleaseDataCallback =
    extern "C" fn(info: *mut c_void, data: *const c_void, size: usize);

#[repr(C)]
pub struct CGDataProviderObj {
    magic: u64,
    refcount: AtomicUsize,
    bytes: Vec<u8>,
    release_info: usize,
    release_ptr: usize,
    release_size: usize,
    release_cb: Option<CGDataProviderReleaseDataCallback>,
}

pub extern "C" fn cg_data_provider_create_with_data(
    info: *mut c_void,
    data: *const c_void,
    size: usize,
    release_data: Option<CGDataProviderReleaseDataCallback>,
) -> *mut c_void {
    let bytes = if !data.is_null() && size > 0 && size <= 128 * 1024 * 1024 {
        unsafe { std::slice::from_raw_parts(data as *const u8, size).to_vec() }
    } else {
        Vec::new()
    };
    let obj = CGDataProviderObj {
        magic: CG_DATA_PROVIDER_MAGIC,
        refcount: AtomicUsize::new(1),
        bytes,
        release_info: info as usize,
        release_ptr: data as usize,
        release_size: size,
        release_cb: release_data,
    };
    Box::into_raw(Box::new(obj)) as *mut c_void
}

pub extern "C" fn cg_data_provider_create_with_cfdata(data: *const c_void) -> *mut c_void {
    let bytes = read_cf_data_bytes(data);
    let obj = CGDataProviderObj {
        magic: CG_DATA_PROVIDER_MAGIC,
        refcount: AtomicUsize::new(1),
        bytes,
        release_info: 0,
        release_ptr: 0,
        release_size: 0,
        release_cb: None,
    };
    Box::into_raw(Box::new(obj)) as *mut c_void
}

pub extern "C" fn cg_data_provider_copy_data(provider: *const c_void) -> *mut c_void {
    if (provider as usize) <= 0x1000 {
        return std::ptr::null_mut();
    }
    let magic = unsafe { *(provider as *const u64) };
    if magic != CG_DATA_PROVIDER_MAGIC {
        return std::ptr::null_mut();
    }
    let p = unsafe { &*(provider as *const CGDataProviderObj) };
    cf_data_create(std::ptr::null(), p.bytes.as_ptr(), p.bytes.len() as isize)
}

pub extern "C" fn cg_data_provider_retain(provider: *mut c_void) -> *mut c_void {
    if (provider as usize) > 0x1000 && unsafe { *(provider as *const u64) } == CG_DATA_PROVIDER_MAGIC {
        unsafe { (*(provider as *const CGDataProviderObj)).refcount.fetch_add(1, Ordering::Relaxed) };
    }
    provider
}

pub extern "C" fn cg_data_provider_release(provider: *mut c_void) {
    if (provider as usize) <= 0x1000 {
        return;
    }
    if unsafe { *(provider as *const u64) } != CG_DATA_PROVIDER_MAGIC {
        return;
    }
    let prev = unsafe { (*(provider as *const CGDataProviderObj)).refcount.fetch_sub(1, Ordering::AcqRel) };
    if prev <= 1 {
        let obj = unsafe { Box::from_raw(provider as *mut CGDataProviderObj) };
        if let Some(cb) = obj.release_cb {
            cb(obj.release_info as *mut c_void, obj.release_ptr as *const c_void, obj.release_size);
        }
    }
}

// --- CGFont ---

#[repr(C)]
pub struct CGFontObj {
    magic: u64,
    refcount: AtomicUsize,
    pub sfnt: Arc<SfntFont>,
}

fn cg_font_from_sfnt(sfnt: Arc<SfntFont>) -> *mut c_void {
    Box::into_raw(Box::new(CGFontObj {
        magic: CG_FONT_MAGIC,
        refcount: AtomicUsize::new(1),
        sfnt,
    })) as *mut c_void
}

pub(crate) fn cg_font_sfnt(font: *const c_void) -> Option<Arc<SfntFont>> {
    if (font as usize) <= 0x1000 {
        return None;
    }
    if unsafe { *(font as *const u64) } == CG_FONT_MAGIC {
        Some(Arc::clone(&unsafe { &*(font as *const CGFontObj) }.sfnt))
    } else {
        None
    }
}

pub extern "C" fn cg_font_create_with_data_provider(provider: *const c_void) -> *mut c_void {
    if (provider as usize) <= 0x1000 {
        return std::ptr::null_mut();
    }
    if unsafe { *(provider as *const u64) } != CG_DATA_PROVIDER_MAGIC {
        return std::ptr::null_mut();
    }
    let p = unsafe { &*(provider as *const CGDataProviderObj) };
    let Some(sfnt) = SfntFont::from_bytes(p.bytes.clone(), "CustomFont", String::new()) else {
        return std::ptr::null_mut();
    };
    cg_font_from_sfnt(Arc::new(sfnt))
}

pub extern "C" fn cg_font_copy_table_for_tag(font: *const c_void, tag: u32) -> *mut c_void {
    let Some(sfnt) = cg_font_sfnt(font) else {
        return std::ptr::null_mut();
    };
    let Some(bytes) = sfnt.table_slice(tag) else {
        return std::ptr::null_mut();
    };
    cf_data_create(std::ptr::null(), bytes.as_ptr(), bytes.len() as isize)
}

pub extern "C" fn cg_font_copy_table_tags(font: *const c_void) -> *mut c_void {
    let Some(sfnt) = cg_font_sfnt(font) else {
        return std::ptr::null_mut();
    };
    let arr = cf_array_create_mutable(
        std::ptr::null(),
        sfnt.table_tags.len() as isize,
        std::ptr::null(),
    );
    for &tag in &sfnt.table_tags {
        cf_array_append_value(arr, (tag as usize) as *const c_void);
    }
    arr
}

pub extern "C" fn cg_font_copy_postscript_name(font: *const c_void) -> *mut c_void {
    let Some(sfnt) = cg_font_sfnt(font) else {
        return std::ptr::null_mut();
    };
    make_cf_string(&sfnt.postscript_name)
}

pub extern "C" fn cg_font_copy_full_name(font: *const c_void) -> *mut c_void {
    let Some(sfnt) = cg_font_sfnt(font) else {
        return std::ptr::null_mut();
    };
    make_cf_string(&sfnt.full_name)
}

pub extern "C" fn cg_font_get_units_per_em(font: *const c_void) -> i32 {
    cg_font_sfnt(font).map(|s| s.units_per_em as i32).unwrap_or(2048)
}

pub extern "C" fn cg_font_get_number_of_glyphs(font: *const c_void) -> usize {
    cg_font_sfnt(font).map(|s| s.num_glyphs as usize).unwrap_or(0)
}

pub extern "C" fn cg_font_get_ascent(font: *const c_void) -> i32 {
    cg_font_sfnt(font).map(|s| s.ascent as i32).unwrap_or(1638)
}

pub extern "C" fn cg_font_get_descent(font: *const c_void) -> i32 {
    cg_font_sfnt(font).map(|s| s.descent as i32).unwrap_or(-410)
}

pub extern "C" fn cg_font_get_leading(font: *const c_void) -> i32 {
    cg_font_sfnt(font).map(|s| s.leading as i32).unwrap_or(0)
}

pub extern "C" fn cg_font_get_cap_height(font: *const c_void) -> i32 {
    cg_font_sfnt(font).map(|s| s.cap_height as i32).unwrap_or(1400)
}

pub extern "C" fn cg_font_get_x_height(font: *const c_void) -> i32 {
    cg_font_sfnt(font).map(|s| s.x_height as i32).unwrap_or(1000)
}

pub extern "C" fn cg_font_get_font_bbox(font: *const c_void) -> CGRect {
    let Some(sfnt) = cg_font_sfnt(font) else {
        return CGRect::default();
    };
    let [x0, y0, x1, y1] = sfnt.bbox_fu;
    CGRect::new(x0 as f64, y0 as f64, (x1 - x0) as f64, (y1 - y0) as f64)
}

pub extern "C" fn cg_font_get_glyph_advances(
    font: *const c_void,
    glyphs: *const u16,
    count: usize,
    advances: *mut i32,
) -> bool {
    let Some(sfnt) = cg_font_sfnt(font) else {
        return false;
    };
    if count == 0 {
        return true;
    }
    if glyphs.is_null() || advances.is_null() {
        return false;
    }
    for i in 0..count {
        let gid = unsafe { *glyphs.add(i) };
        unsafe { *advances.add(i) = sfnt.advance_fu(gid); }
    }
    true
}

pub extern "C" fn cg_font_get_glyph_bboxes(
    font: *const c_void,
    glyphs: *const u16,
    count: usize,
    bboxes: *mut CGRect,
) -> bool {
    let Some(sfnt) = cg_font_sfnt(font) else {
        return false;
    };
    if count == 0 {
        return true;
    }
    if glyphs.is_null() || bboxes.is_null() {
        return false;
    }
    for i in 0..count {
        let gid = unsafe { *glyphs.add(i) };
        let [x0, y0, x1, y1] = sfnt.glyph_bbox_fu(gid);
        unsafe {
            *bboxes.add(i) = CGRect::new(x0 as f64, y0 as f64, (x1 - x0) as f64, (y1 - y0) as f64);
        }
    }
    true
}

pub extern "C" fn cg_font_get_glyph_with_glyph_name(
    font: *const c_void,
    name: *const c_void,
) -> u16 {
    let (Some(sfnt), Some(n)) = (cg_font_sfnt(font), read_cf_or_ns_string(name)) else {
        return 0;
    };
    sfnt.glyph_id_for_name(&n)
}

pub extern "C" fn cg_font_retain(font: *mut c_void) -> *mut c_void {
    if (font as usize) > 0x1000 && unsafe { *(font as *const u64) } == CG_FONT_MAGIC {
        unsafe { (*(font as *const CGFontObj)).refcount.fetch_add(1, Ordering::Relaxed) };
    }
    font
}

pub extern "C" fn cg_font_release(font: *mut c_void) {
    if (font as usize) <= 0x1000 {
        return;
    }
    if unsafe { *(font as *const u64) } != CG_FONT_MAGIC {
        return;
    }
    let prev = unsafe { (*(font as *const CGFontObj)).refcount.fetch_sub(1, Ordering::AcqRel) };
    if prev <= 1 {
        drop(unsafe { Box::from_raw(font as *mut CGFontObj) });
    }
}

pub extern "C" fn cg_font_get_type_id() -> usize {
    CF_TYPE_ID_CG_FONT
}

pub extern "C" fn cg_font_rendering_get_font_smoothing_disabled() -> bool {
    false
}

// --- CTFontDescriptor ---

#[repr(C)]
pub struct CTFontDescriptorObj {
    magic: u64,
    refcount: AtomicUsize,
    pub family: String,
    pub postscript_name: String,
    pub style_name: String,
    pub size_pt: f64,
    pub traits: u32,
    pub sfnt: Option<Arc<SfntFont>>,
}

fn alloc_descriptor(desc: CTFontDescriptorObj) -> *mut c_void {
    Box::into_raw(Box::new(desc)) as *mut c_void
}

fn descriptor_ref<'a>(ptr: *const c_void) -> Option<&'a CTFontDescriptorObj> {
    if (ptr as usize) <= 0x1000 {
        return None;
    }
    if unsafe { *(ptr as *const u64) } == CT_DESC_MAGIC {
        Some(unsafe { &*(ptr as *const CTFontDescriptorObj) })
    } else {
        None
    }
}

fn make_traits_dict(sfnt: &SfntFont, traits: u32) -> *mut c_void {
    let dict = cf_dict_create_mutable(
        std::ptr::null(),
        4,
        &K_CF_TYPE_DICT_KEY_CALLBACKS as *const _ as *const c_void,
        &K_CF_TYPE_DICT_VALUE_CALLBACKS as *const _ as *const c_void,
    );
    let sym = traits as i64;
    let weight = ((sfnt.weight_class as f64 - 400.0) / 500.0).clamp(-1.0, 1.0);
    let slant = if (traits & 1) != 0 { 0.25f64 } else { 0.0f64 };
    let width = 0.0f64;
    cf_dict_set_value(
        dict,
        make_cf_string("NSCTFontSymbolicTrait"),
        cf_number_create(std::ptr::null(), 4, &sym as *const i64 as *const c_void),
    );
    cf_dict_set_value(
        dict,
        make_cf_string("NSCTFontWeightTrait"),
        cf_number_create(std::ptr::null(), 13, &weight as *const f64 as *const c_void),
    );
    cf_dict_set_value(
        dict,
        make_cf_string("NSCTFontSlantTrait"),
        cf_number_create(std::ptr::null(), 13, &slant as *const f64 as *const c_void),
    );
    cf_dict_set_value(
        dict,
        make_cf_string("NSCTFontProportionTrait"),
        cf_number_create(std::ptr::null(), 13, &width as *const f64 as *const c_void),
    );
    dict
}

fn copy_font_attr_value(sfnt: &SfntFont, size_pt: f64, traits: u32, attr: *const c_void) -> *mut c_void {
    let Some(key) = read_cf_or_ns_string(attr) else {
        return std::ptr::null_mut();
    };
    match key.as_str() {
        "NSFontFamilyAttribute" | "kCTFontFamilyNameAttribute" => make_cf_string(&sfnt.family_name),
        "NSFontNameAttribute" | "kCTFontNameAttribute" => make_cf_string(&sfnt.postscript_name),
        "NSFontVisibleNameAttribute" | "kCTFontDisplayNameAttribute" => make_cf_string(&sfnt.full_name),
        "NSFontFaceAttribute" | "kCTFontStyleNameAttribute" => make_cf_string(&sfnt.style_name),
        "NSFontSizeAttribute" | "kCTFontSizeAttribute" => {
            cf_number_create(std::ptr::null(), 13, &size_pt as *const f64 as *const c_void)
        }
        "NSCTFontTraitsAttribute" | "kCTFontTraitsAttribute" => make_traits_dict(sfnt, traits),
        "NSCTFontFileURLAttribute" | "kCTFontURLAttribute" => {
            if sfnt.font_path.is_empty() {
                std::ptr::null_mut()
            } else {
                cf_url_create_from_fs_rep(
                    std::ptr::null(),
                    sfnt.font_path.as_ptr(),
                    sfnt.font_path.len() as isize,
                    false,
                )
            }
        }
        "NSCTFontFormatAttribute" => {
            let fmt = 3i64; // kCTFontFormatTrueType
            cf_number_create(std::ptr::null(), 4, &fmt as *const i64 as *const c_void)
        }
        _ => std::ptr::null_mut(),
    }
}

pub extern "C" fn ct_font_descriptor_create_with_attributes(attrs: *const c_void) -> *mut c_void {
    let mut family = "Helvetica".to_owned();
    let mut family_given = false;
    let mut ps_name = String::new();
    let mut style = "Regular".to_owned();
    let mut size_pt = 13.0f64;
    if (attrs as usize) > 0x1000 && !obuntu_abi_objc::runtime::is_objc_instance(attrs) {
        for k in ["NSFontFamilyAttribute", "NSFontNameAttribute"] {
            let ks = make_cf_string(k);
            let v = cf_dict_get_value(attrs, ks);
            if let Some(s) = read_cf_or_ns_string(v) {
                if !s.is_empty() {
                    if k == "NSFontFamilyAttribute" {
                        family_given = true;
                        family = s;
                    } else {
                        ps_name = s;
                    }
                }
            }
        }
        let ks_style = make_cf_string("NSFontFaceAttribute");
        if let Some(s) = read_cf_or_ns_string(cf_dict_get_value(attrs, ks_style)) {
            if !s.is_empty() {
                style = s;
            }
        }
        let ks_sz = make_cf_string("NSFontSizeAttribute");
        let v_sz = cf_dict_get_value(attrs, ks_sz);
        if !v_sz.is_null() {
            let mut f = 0.0f64;
            if cf_number_get_value(v_sz, 13, &mut f as *mut f64 as *mut c_void) && f > 0.0 {
                size_pt = f;
            }
        }
    }
    // Attributes that name no font (a size or a variation alone) change the font they are
    // applied to; they do not stand for a default one.
    let names_font = !ps_name.is_empty() || family_given;
    let query = if !ps_name.is_empty() { ps_name.as_str() } else { family.as_str() };
    let sfnt = load_sfnt_for_family(query);
    if ps_name.is_empty() {
        ps_name = sfnt.postscript_name.clone();
    }
    let traits = sfnt.symbolic_traits();
    alloc_descriptor(CTFontDescriptorObj {
        magic: CT_DESC_MAGIC,
        refcount: AtomicUsize::new(1),
        family: sfnt.family_name.clone(),
        postscript_name: ps_name,
        style_name: style,
        size_pt,
        traits,
        sfnt: names_font.then_some(sfnt),
    })
}

pub extern "C" fn ct_font_descriptor_create_with_name_and_size(
    name: *const c_void,
    size: f64,
) -> *mut c_void {
    let fam = read_cf_or_ns_string(name).unwrap_or_else(|| "Helvetica".to_owned());
    let sfnt = load_sfnt_for_family(&fam);
    let traits = sfnt.symbolic_traits();
    alloc_descriptor(CTFontDescriptorObj {
        magic: CT_DESC_MAGIC,
        refcount: AtomicUsize::new(1),
        family: sfnt.family_name.clone(),
        postscript_name: sfnt.postscript_name.clone(),
        style_name: sfnt.style_name.clone(),
        size_pt: if size.is_finite() && size > 0.0 { size } else { 13.0 },
        traits,
        sfnt: Some(sfnt),
    })
}

pub extern "C" fn ct_font_descriptor_copy_attribute(
    desc: *const c_void,
    attr: *const c_void,
) -> *mut c_void {
    if let Some(d) = descriptor_ref(desc) {
        let sfnt = d.sfnt.clone().unwrap_or_else(|| load_sfnt_for_family(&d.family));
        return copy_font_attr_value(&sfnt, d.size_pt, d.traits, attr);
    }
    let rf = resolve_ct_font(desc);
    copy_font_attr_value(&rf.sfnt, rf.size_pt, rf.traits, attr)
}

pub extern "C" fn ct_font_descriptor_copy_localized_attribute(
    desc: *const c_void,
    attr: *const c_void,
    language: *mut *mut c_void,
) -> *mut c_void {
    if !language.is_null() {
        unsafe { *language = make_cf_string("en"); }
    }
    ct_font_descriptor_copy_attribute(desc, attr)
}

pub extern "C" fn ct_font_descriptor_copy_attributes(desc: *const c_void) -> *mut c_void {
    let dict = cf_dict_create_mutable(
        std::ptr::null(),
        6,
        &K_CF_TYPE_DICT_KEY_CALLBACKS as *const _ as *const c_void,
        &K_CF_TYPE_DICT_VALUE_CALLBACKS as *const _ as *const c_void,
    );
    let (sfnt, size_pt, traits) = if let Some(d) = descriptor_ref(desc) {
        (
            d.sfnt.clone().unwrap_or_else(|| load_sfnt_for_family(&d.family)),
            d.size_pt,
            d.traits,
        )
    } else {
        let rf = resolve_ct_font(desc);
        (rf.sfnt, rf.size_pt, rf.traits)
    };
    cf_dict_set_value(dict, make_cf_string("NSFontFamilyAttribute"), make_cf_string(&sfnt.family_name));
    cf_dict_set_value(dict, make_cf_string("NSFontNameAttribute"), make_cf_string(&sfnt.postscript_name));
    cf_dict_set_value(dict, make_cf_string("NSFontFaceAttribute"), make_cf_string(&sfnt.style_name));
    cf_dict_set_value(
        dict,
        make_cf_string("NSFontSizeAttribute"),
        cf_number_create(std::ptr::null(), 13, &size_pt as *const f64 as *const c_void),
    );
    cf_dict_set_value(dict, make_cf_string("NSCTFontTraitsAttribute"), make_traits_dict(&sfnt, traits));
    dict
}

pub extern "C" fn ct_font_descriptor_create_matching_font_descriptor(
    desc: *const c_void,
    _mandatory_attrs: *const c_void,
) -> *mut c_void {
    if let Some(d) = descriptor_ref(desc) {
        return alloc_descriptor(CTFontDescriptorObj {
            magic: CT_DESC_MAGIC,
            refcount: AtomicUsize::new(1),
            family: d.family.clone(),
            postscript_name: d.postscript_name.clone(),
            style_name: d.style_name.clone(),
            size_pt: d.size_pt,
            traits: d.traits,
            sfnt: d.sfnt.clone(),
        });
    }
    let sfnt = default_sfnt_font();
    let traits = sfnt.symbolic_traits();
    alloc_descriptor(CTFontDescriptorObj {
        magic: CT_DESC_MAGIC,
        refcount: AtomicUsize::new(1),
        family: sfnt.family_name.clone(),
        postscript_name: sfnt.postscript_name.clone(),
        style_name: sfnt.style_name.clone(),
        size_pt: 13.0,
        traits,
        sfnt: Some(sfnt),
    })
}

pub extern "C" fn ct_font_descriptor_create_matching_font_descriptors(
    desc: *const c_void,
    mandatory_attrs: *const c_void,
) -> *mut c_void {
    let arr = cf_array_create_mutable(
        std::ptr::null(),
        1,
        &K_CF_TYPE_ARRAY_CALLBACKS as *const _ as *const c_void,
    );
    let m = ct_font_descriptor_create_matching_font_descriptor(desc, mandatory_attrs);
    if !m.is_null() {
        cf_array_append_value(arr, m);
    }
    arr
}

pub extern "C" fn ct_font_descriptor_get_type_id() -> usize {
    CF_TYPE_ID_CT_FONT_DESCRIPTOR
}

pub extern "C" fn ct_font_descriptor_is_system_ui_font(desc: *const c_void) -> bool {
    if let Some(d) = descriptor_ref(desc) {
        d.family.starts_with('.') || d.family.starts_with("SF ")
    } else {
        false
    }
}

pub extern "C" fn ct_font_collection_create_matching_for_family(
    family: *const c_void,
    _options: *const c_void,
) -> *mut c_void {
    let arr = cf_array_create_mutable(
        std::ptr::null(),
        1,
        &K_CF_TYPE_ARRAY_CALLBACKS as *const _ as *const c_void,
    );
    let desc = ct_font_descriptor_create_with_name_and_size(family, 13.0);
    cf_array_append_value(arr, desc);
    arr
}

pub extern "C" fn ct_font_manager_create_font_descriptor_from_data(data: *const c_void) -> *mut c_void {
    let bytes = read_cf_data_bytes(data);
    let Some(sfnt) = SfntFont::from_bytes(bytes, "WebFont", String::new()) else {
        return std::ptr::null_mut();
    };
    let traits = sfnt.symbolic_traits();
    let sfnt = Arc::new(sfnt);
    alloc_descriptor(CTFontDescriptorObj {
        magic: CT_DESC_MAGIC,
        refcount: AtomicUsize::new(1),
        family: sfnt.family_name.clone(),
        postscript_name: sfnt.postscript_name.clone(),
        style_name: sfnt.style_name.clone(),
        size_pt: 13.0,
        traits,
        sfnt: Some(sfnt),
    })
}

pub extern "C" fn ct_font_manager_create_font_descriptors_from_url(url: *const c_void) -> *mut c_void {
    let arr = cf_array_create_mutable(
        std::ptr::null(),
        1,
        &K_CF_TYPE_ARRAY_CALLBACKS as *const _ as *const c_void,
    );
    if (url as usize) > 0x1000 {
        let mut buf = [0u8; 4096];
        if cf_url_get_fs_rep(url, true, buf.as_mut_ptr(), buf.len() as isize) {
            let end = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
            let path = String::from_utf8_lossy(&buf[..end]).into_owned();
            if let Some(sfnt) = load_sfnt_from_path(&path, "Font") {
                let traits = sfnt.symbolic_traits();
                let desc = alloc_descriptor(CTFontDescriptorObj {
                    magic: CT_DESC_MAGIC,
                    refcount: AtomicUsize::new(1),
                    family: sfnt.family_name.clone(),
                    postscript_name: sfnt.postscript_name.clone(),
                    style_name: sfnt.style_name.clone(),
                    size_pt: 13.0,
                    traits,
                    sfnt: Some(sfnt),
                });
                cf_array_append_value(arr, desc);
            }
        }
    }
    arr
}

// --- CTFont CoreText C ABI (full SFNT-backed + toll-free bridged NSFont* tolerant) ---

pub extern "C" fn ct_font_copy_graphics_font(
    font: *const c_void,
    attributes_out: *mut *mut c_void,
) -> *mut c_void {
    let rf = resolve_ct_font(font);
    if !attributes_out.is_null() {
        unsafe { *attributes_out = ct_font_copy_font_descriptor(font); }
    }
    cg_font_from_sfnt(rf.sfnt)
}

pub extern "C" fn ct_font_copy_table(font: *const c_void, tag: u32, _opts: u32) -> *mut c_void {
    let rf = resolve_ct_font(font);
    let Some(bytes) = rf.sfnt.table_slice(tag) else {
        return std::ptr::null_mut();
    };
    cf_data_create(std::ptr::null(), bytes.as_ptr(), bytes.len() as isize)
}

pub extern "C" fn ct_font_copy_available_tables(font: *const c_void, _opts: u32) -> *mut c_void {
    let rf = resolve_ct_font(font);
    let arr = cf_array_create_mutable(
        std::ptr::null(),
        rf.sfnt.table_tags.len() as isize,
        std::ptr::null(),
    );
    for &tag in &rf.sfnt.table_tags {
        cf_array_append_value(arr, (tag as usize) as *const c_void);
    }
    arr
}

pub extern "C" fn ct_font_has_table(font: *const c_void, tag: u32) -> bool {
    let rf = resolve_ct_font(font);
    rf.sfnt.tables.contains_key(&tag)
}

pub extern "C" fn ct_font_get_units_per_em(font: *const c_void) -> u32 {
    resolve_ct_font(font).sfnt.units_per_em as u32
}

pub extern "C" fn ct_font_get_glyph_count(font: *const c_void) -> isize {
    resolve_ct_font(font).sfnt.num_glyphs as isize
}

pub extern "C" fn ct_font_get_glyphs_for_characters(
    font: *const c_void,
    characters: *const u16,
    glyphs: *mut u16,
    count: isize,
) -> bool {
    if count <= 0 {
        return true;
    }
    if characters.is_null() || glyphs.is_null() {
        return false;
    }
    let rf = resolve_ct_font(font);
    let n = count as usize;
    let mut all_mapped = true;
    let mut i = 0usize;
    while i < n {
        let u0 = unsafe { *characters.add(i) };
        if (0xD800..=0xDBFF).contains(&u0) && i + 1 < n {
            let u1 = unsafe { *characters.add(i + 1) };
            if (0xDC00..=0xDFFF).contains(&u1) {
                let cp = 0x10000 + (((u0 as u32 - 0xD800) << 10) | (u1 as u32 - 0xDC00));
                let gid = rf.sfnt.glyph_for_codepoint(cp);
                unsafe {
                    *glyphs.add(i) = gid;
                    *glyphs.add(i + 1) = 0;
                }
                if gid == 0 {
                    all_mapped = false;
                }
                i += 2;
                continue;
            }
        }
        let gid = rf.sfnt.glyph_for_codepoint(u0 as u32);
        unsafe { *glyphs.add(i) = gid; }
        if gid == 0 {
            all_mapped = false;
        }
        i += 1;
    }
    all_mapped
}

pub extern "C" fn ct_font_get_advances_for_glyphs(
    font: *const c_void,
    orientation: u32,
    glyphs: *const u16,
    advances: *mut CGSize,
    count: isize,
) -> f64 {
    if count <= 0 || glyphs.is_null() {
        return 0.0;
    }
    let rf = resolve_ct_font(font);
    let scale = rf.scale();
    let vertical = orientation == 2; // kCTFontOrientationVertical
    let mut total = 0.0f64;
    for i in 0..count as usize {
        let gid = unsafe { *glyphs.add(i) };
        let adv = (rf.sfnt.advance_fu(gid) as f64) * scale;
        total += adv;
        if !advances.is_null() {
            unsafe {
                *advances.add(i) = if vertical {
                    CGSize { width: 0.0, height: -adv }
                } else {
                    CGSize { width: adv, height: 0.0 }
                };
            }
        }
    }
    total
}

pub extern "C" fn ct_font_get_bounding_rects_for_glyphs(
    font: *const c_void,
    _orientation: u32,
    glyphs: *const u16,
    bounding_rects: *mut CGRect,
    count: isize,
) -> CGRect {
    if count <= 0 || glyphs.is_null() {
        return CGRect::default();
    }
    let rf = resolve_ct_font(font);
    let scale = rf.scale();
    let mut union_rect: Option<CGRect> = None;
    for i in 0..count as usize {
        let gid = unsafe { *glyphs.add(i) };
        let [x0, y0, x1, y1] = rf.sfnt.glyph_bbox_fu(gid);
        let r = CGRect::new(
            x0 as f64 * scale,
            y0 as f64 * scale,
            (x1 - x0) as f64 * scale,
            (y1 - y0) as f64 * scale,
        );
        if !bounding_rects.is_null() {
            unsafe { *bounding_rects.add(i) = r; }
        }
        union_rect = Some(match union_rect {
            Some(prev) => cg_rect_union(prev, r),
            None => r,
        });
    }
    union_rect.unwrap_or_default()
}

pub extern "C" fn ct_font_get_bounding_box(font: *const c_void) -> CGRect {
    let rf = resolve_ct_font(font);
    let scale = rf.scale();
    let [x0, y0, x1, y1] = rf.sfnt.bbox_fu;
    CGRect::new(
        x0 as f64 * scale,
        y0 as f64 * scale,
        (x1 - x0) as f64 * scale,
        (y1 - y0) as f64 * scale,
    )
}

pub extern "C" fn ct_font_copy_variation_axes(font: *const c_void) -> *mut c_void {
    let rf = resolve_ct_font(font);
    if !rf.sfnt.tables.contains_key(&fourcc(b"fvar")) {
        return std::ptr::null_mut();
    }
    cf_array_create_mutable(
        std::ptr::null(),
        0,
        &K_CF_TYPE_ARRAY_CALLBACKS as *const _ as *const c_void,
    )
}

pub extern "C" fn ct_font_copy_variation(font: *const c_void) -> *mut c_void {
    let rf = resolve_ct_font(font);
    if !rf.sfnt.tables.contains_key(&fourcc(b"fvar")) {
        return std::ptr::null_mut();
    }
    cf_dict_create_mutable(
        std::ptr::null(),
        0,
        &K_CF_TYPE_DICT_KEY_CALLBACKS as *const _ as *const c_void,
        &K_CF_TYPE_DICT_VALUE_CALLBACKS as *const _ as *const c_void,
    )
}

pub extern "C" fn ct_font_copy_features(_font: *const c_void) -> *mut c_void {
    cf_array_create_mutable(
        std::ptr::null(),
        0,
        &K_CF_TYPE_ARRAY_CALLBACKS as *const _ as *const c_void,
    )
}

pub extern "C" fn ct_font_copy_postscript_name(font: *const c_void) -> *mut c_void {
    make_cf_string(&resolve_ct_font(font).sfnt.postscript_name)
}

pub extern "C" fn ct_font_copy_family_name(font: *const c_void) -> *mut c_void {
    make_cf_string(&resolve_ct_font(font).sfnt.family_name)
}

pub extern "C" fn ct_font_copy_full_name(font: *const c_void) -> *mut c_void {
    make_cf_string(&resolve_ct_font(font).sfnt.full_name)
}

pub extern "C" fn ct_font_copy_name(font: *const c_void, name_key: *const c_void) -> *mut c_void {
    let rf = resolve_ct_font(font);
    let key = read_cf_or_ns_string(name_key).unwrap_or_default();
    let val = match key.as_str() {
        "NSFontFamilyAttribute" | "kCTFontFamilyNameKey" => &rf.sfnt.family_name,
        "NSFontFaceAttribute" | "kCTFontSubFamilyNameKey" | "kCTFontStyleNameKey" => &rf.sfnt.style_name,
        "NSFontNameAttribute" | "kCTFontPostScriptNameKey" => &rf.sfnt.postscript_name,
        _ => &rf.sfnt.full_name,
    };
    make_cf_string(val)
}

pub extern "C" fn ct_font_copy_localized_name(
    font: *const c_void,
    name_key: *const c_void,
    actual_language: *mut *mut c_void,
) -> *mut c_void {
    if !actual_language.is_null() {
        unsafe { *actual_language = make_cf_string("en"); }
    }
    ct_font_copy_name(font, name_key)
}

pub extern "C" fn ct_font_copy_attribute(font: *const c_void, attr: *const c_void) -> *mut c_void {
    let rf = resolve_ct_font(font);
    copy_font_attr_value(&rf.sfnt, rf.size_pt, rf.traits, attr)
}

pub extern "C" fn ct_font_copy_font_descriptor(font: *const c_void) -> *mut c_void {
    let rf = resolve_ct_font(font);
    alloc_descriptor(CTFontDescriptorObj {
        magic: CT_DESC_MAGIC,
        refcount: AtomicUsize::new(1),
        family: rf.sfnt.family_name.clone(),
        postscript_name: rf.sfnt.postscript_name.clone(),
        style_name: rf.sfnt.style_name.clone(),
        size_pt: rf.size_pt,
        traits: rf.traits,
        sfnt: Some(rf.sfnt),
    })
}

pub extern "C" fn ct_font_create_with_font_descriptor(
    desc: *const c_void,
    size: f64,
    matrix: *const CGAffineTransform,
) -> *mut c_void {
    let mat = if matrix.is_null() {
        CGAffineTransform::IDENTITY
    } else {
        unsafe { *matrix }
    };
    if let Some(d) = descriptor_ref(desc) {
        let sfnt = d.sfnt.clone().unwrap_or_else(|| load_sfnt_for_family(&d.family));
        let sz = if size.is_finite() && size > 0.0 { size } else { d.size_pt };
        return alloc_ct_font(&d.family, sz, sfnt, mat, Some(d.traits));
    }
    let rf = resolve_ct_font(desc);
    let sz = if size.is_finite() && size > 0.0 { size } else { rf.size_pt };
    let fam = rf.sfnt.family_name.clone();
    alloc_ct_font(&fam, sz, rf.sfnt, mat, Some(rf.traits))
}

pub extern "C" fn ct_font_create_copy_with_attributes(
    font: *const c_void,
    size: f64,
    matrix: *const CGAffineTransform,
    attributes: *const c_void,
) -> *mut c_void {
    let base = resolve_ct_font(font);
    let mat = if matrix.is_null() { base.matrix } else { unsafe { *matrix } };
    let sz = if size.is_finite() && size > 0.0 { size } else { base.size_pt };
    if let Some((d, sfnt)) = descriptor_ref(attributes).and_then(|d| Some((d, d.sfnt.clone()?))) {
        return alloc_ct_font(&d.family, sz, sfnt, mat, Some(d.traits));
    }
    let fam = base.sfnt.family_name.clone();
    alloc_ct_font(&fam, sz, base.sfnt, mat, Some(base.traits))
}

pub extern "C" fn ct_font_create_copy_with_symbolic_traits(
    font: *const c_void,
    size: f64,
    matrix: *const CGAffineTransform,
    sym_trait_value: u32,
    sym_trait_mask: u32,
) -> *mut c_void {
    let base = resolve_ct_font(font);
    let mat = if matrix.is_null() { base.matrix } else { unsafe { *matrix } };
    let sz = if size.is_finite() && size > 0.0 { size } else { base.size_pt };
    let new_traits = (base.traits & !sym_trait_mask) | (sym_trait_value & sym_trait_mask);
    let fam = base.sfnt.family_name.clone();
    alloc_ct_font(&fam, sz, base.sfnt, mat, Some(new_traits))
}

pub extern "C" fn ct_font_create_for_string(
    current_font: *const c_void,
    _string: *const c_void,
    _range: CfRange,
) -> *mut c_void {
    let base = resolve_ct_font(current_font);
    let fam = base.sfnt.family_name.clone();
    alloc_ct_font(&fam, base.size_pt, base.sfnt, base.matrix, Some(base.traits))
}

pub extern "C" fn ct_font_create_for_string_with_language(
    current_font: *const c_void,
    string: *const c_void,
    range: CfRange,
    _language: *const c_void,
) -> *mut c_void {
    ct_font_create_for_string(current_font, string, range)
}

pub extern "C" fn ct_font_create_path_for_glyph(
    font: *const c_void,
    glyph: u16,
    matrix: *const CGAffineTransform,
) -> *mut c_void {
    let rf = resolve_ct_font(font);
    let outline = crate::glyphs::outline(&rf.sfnt, glyph);
    if outline.is_empty() {
        return std::ptr::null_mut();
    }
    let mut m = rf.glyph_matrix();
    if !matrix.is_null() {
        m = m.concat(unsafe { *matrix });
    }
    Box::into_raw(Box::new(outline.transformed(&m))) as *mut c_void
}

pub extern "C" fn ct_font_draw_glyphs(
    font: *const c_void,
    glyphs: *const u16,
    positions: *const CGPoint,
    count: usize,
    ctx: *mut c_void,
) {
    if ctx.is_null() || glyphs.is_null() || positions.is_null() || count == 0 {
        return;
    }
    let rf = resolve_ct_font(font);
    let (glyphs, positions) = unsafe { (std::slice::from_raw_parts(glyphs, count), std::slice::from_raw_parts(positions, count)) };
    crate::glyphs::draw(unsafe { &mut *(ctx as *mut CGContext) }, &rf.sfnt, rf.glyph_matrix(), glyphs, positions);
}

pub extern "C" fn ct_font_get_symbolic_traits(font: *const c_void) -> u32 {
    resolve_ct_font(font).traits
}

pub extern "C" fn ct_font_copy_traits(font: *const c_void) -> *mut c_void {
    let rf = resolve_ct_font(font);
    make_traits_dict(&rf.sfnt, rf.traits)
}

pub extern "C" fn ct_font_get_matrix(font: *const c_void) -> CGAffineTransform {
    resolve_ct_font(font).matrix
}

pub extern "C" fn ct_font_get_ascent(font: *const c_void) -> f64 {
    let rf = resolve_ct_font(font);
    (rf.sfnt.ascent as f64) * rf.scale()
}

pub extern "C" fn ct_font_get_descent(font: *const c_void) -> f64 {
    // CoreText returns descent as a positive magnitude.
    let rf = resolve_ct_font(font);
    (-(rf.sfnt.descent as f64)).abs() * rf.scale()
}

pub extern "C" fn ct_font_get_leading(font: *const c_void) -> f64 {
    let rf = resolve_ct_font(font);
    (rf.sfnt.leading as f64) * rf.scale()
}

pub extern "C" fn ct_font_get_cap_height(font: *const c_void) -> f64 {
    let rf = resolve_ct_font(font);
    (rf.sfnt.cap_height as f64) * rf.scale()
}

pub extern "C" fn ct_font_get_x_height(font: *const c_void) -> f64 {
    let rf = resolve_ct_font(font);
    (rf.sfnt.x_height as f64) * rf.scale()
}

pub extern "C" fn ct_font_get_underline_position(font: *const c_void) -> f64 {
    let rf = resolve_ct_font(font);
    (rf.sfnt.underline_position as f64) * rf.scale()
}

pub extern "C" fn ct_font_get_underline_thickness(font: *const c_void) -> f64 {
    let rf = resolve_ct_font(font);
    (rf.sfnt.underline_thickness as f64) * rf.scale()
}

pub extern "C" fn ct_font_get_slant_angle(font: *const c_void) -> f64 {
    resolve_ct_font(font).sfnt.italic_angle
}

pub extern "C" fn ct_font_copy_character_set(font: *const c_void) -> *mut c_void {
    let rf = resolve_ct_font(font);
    let mut bitmap = vec![0u8; 8192];
    for cp in 0x20u32..0x0250u32 {
        if rf.sfnt.glyph_for_codepoint(cp) != 0 {
            bitmap[(cp as usize) >> 3] |= 1u8 << (cp & 7);
        }
    }
    cf_data_create(std::ptr::null(), bitmap.as_ptr(), bitmap.len() as isize)
}

pub extern "C" fn ct_font_copy_default_cascade_list_for_languages(
    font: *const c_void,
    _languages: *const c_void,
) -> *mut c_void {
    let arr = cf_array_create_mutable(
        std::ptr::null(),
        1,
        &K_CF_TYPE_ARRAY_CALLBACKS as *const _ as *const c_void,
    );
    let desc = ct_font_copy_font_descriptor(font);
    cf_array_append_value(arr, desc);
    arr
}

// --- CTLine / CTRun / CTFramesetter / CTFrame ---

#[repr(C)]
pub struct CTRunObj {
    magic: u64,
    glyphs: Vec<u16>,
    positions: Vec<CGPoint>,
    advances: Vec<CGSize>,
    indices: Vec<isize>,
    string_range: CfRange,
    font: CTFont,
    text: String,
    color: Option<[f32; 4]>,
}

impl CTRunObj {
    fn from_line(line: &CTLine) -> Self {
        let sfnt = load_sfnt_for_family(&line.font.family);
        let scale = line.font.size_pt / (sfnt.units_per_em.max(1) as f64);
        let mut glyphs = Vec::new();
        let mut positions = Vec::new();
        let mut advances = Vec::new();
        let mut indices = Vec::new();
        let mut x = 0.0f64;
        for (idx, ch) in line.text.chars().enumerate() {
            let gid = sfnt.glyph_for_codepoint(ch as u32);
            let adv = (sfnt.advance_fu(gid) as f64) * scale;
            glyphs.push(gid);
            positions.push(CGPoint { x, y: 0.0 });
            advances.push(CGSize { width: adv, height: 0.0 });
            indices.push(idx as isize);
            x += adv;
        }
        let len = glyphs.len() as isize;
        Self {
            magic: CT_RUN_MAGIC,
            glyphs,
            positions,
            advances,
            indices,
            string_range: CfRange { location: 0, length: len },
            font: line.font.clone(),
            text: line.text.clone(),
            color: line.color,
        }
    }
}

fn run_ref<'a>(run: *const c_void) -> Option<&'a CTRunObj> {
    if (run as usize) <= 0x1000 {
        return None;
    }
    if unsafe { *(run as *const u64) } == CT_RUN_MAGIC {
        Some(unsafe { &*(run as *const CTRunObj) })
    } else {
        None
    }
}

pub extern "C" fn ct_line_create_truncated_line(
    line: *const c_void,
    _width: f64,
    _truncation_type: u32,
    _truncation_token: *const c_void,
) -> *mut c_void {
    if line.is_null() {
        return std::ptr::null_mut();
    }
    let cloned = unsafe { (*(line as *const CTLine)).clone() };
    Box::into_raw(Box::new(cloned)) as *mut c_void
}

pub extern "C" fn ct_line_get_glyph_runs(line: *const c_void) -> *mut c_void {
    let arr = cf_array_create_mutable(
        std::ptr::null(),
        1,
        &K_CF_TYPE_ARRAY_CALLBACKS as *const _ as *const c_void,
    );
    if !line.is_null() {
        let l = unsafe { &*(line as *const CTLine) };
        let run = Box::into_raw(Box::new(CTRunObj::from_line(l))) as *const c_void;
        cf_array_append_value(arr, run);
    }
    arr
}

pub extern "C" fn ct_line_get_string_range(line: *const c_void) -> CfRange {
    if line.is_null() {
        return CfRange { location: 0, length: 0 };
    }
    let l = unsafe { &*(line as *const CTLine) };
    CfRange { location: 0, length: l.text.encode_utf16().count() as isize }
}

pub extern "C" fn ct_line_get_bounds_with_options(line: *const c_void, _options: usize) -> CGRect {
    if line.is_null() {
        return CGRect::default();
    }
    let l = unsafe { &*(line as *const CTLine) };
    let w = l.measure_width();
    let asc = l.font.size_pt * 0.8;
    let desc = l.font.size_pt * 0.2;
    CGRect::new(0.0, -desc, w, asc + desc)
}

pub extern "C" fn ct_run_get_glyph_count(run: *const c_void) -> isize {
    run_ref(run).map(|r| r.glyphs.len() as isize).unwrap_or(0)
}

pub extern "C" fn ct_run_get_attributes(_run: *const c_void) -> *mut c_void {
    cf_dict_create_mutable(
        std::ptr::null(),
        0,
        &K_CF_TYPE_DICT_KEY_CALLBACKS as *const _ as *const c_void,
        &K_CF_TYPE_DICT_VALUE_CALLBACKS as *const _ as *const c_void,
    )
}

pub extern "C" fn ct_run_get_string_range(run: *const c_void) -> CfRange {
    run_ref(run)
        .map(|r| r.string_range)
        .unwrap_or(CfRange { location: 0, length: 0 })
}

fn resolve_run_slice(total: usize, range: CfRange) -> (usize, usize) {
    let start = (range.location.max(0) as usize).min(total);
    let len = if range.length <= 0 {
        total - start
    } else {
        (range.length as usize).min(total - start)
    };
    (start, len)
}

pub extern "C" fn ct_run_get_glyphs(run: *const c_void, range: CfRange, buffer: *mut u16) {
    if let (Some(r), false) = (run_ref(run), buffer.is_null()) {
        let (start, len) = resolve_run_slice(r.glyphs.len(), range);
        unsafe { std::ptr::copy_nonoverlapping(r.glyphs.as_ptr().add(start), buffer, len); }
    }
}

pub extern "C" fn ct_run_get_glyphs_ptr(run: *const c_void) -> *const u16 {
    run_ref(run).map(|r| r.glyphs.as_ptr()).unwrap_or(std::ptr::null())
}

pub extern "C" fn ct_run_get_positions(run: *const c_void, range: CfRange, buffer: *mut CGPoint) {
    if let (Some(r), false) = (run_ref(run), buffer.is_null()) {
        let (start, len) = resolve_run_slice(r.positions.len(), range);
        unsafe { std::ptr::copy_nonoverlapping(r.positions.as_ptr().add(start), buffer, len); }
    }
}

pub extern "C" fn ct_run_get_positions_ptr(run: *const c_void) -> *const CGPoint {
    run_ref(run).map(|r| r.positions.as_ptr()).unwrap_or(std::ptr::null())
}

pub extern "C" fn ct_run_get_advances(run: *const c_void, range: CfRange, buffer: *mut CGSize) {
    if let (Some(r), false) = (run_ref(run), buffer.is_null()) {
        let (start, len) = resolve_run_slice(r.advances.len(), range);
        unsafe { std::ptr::copy_nonoverlapping(r.advances.as_ptr().add(start), buffer, len); }
    }
}

pub extern "C" fn ct_run_get_advances_ptr(run: *const c_void) -> *const CGSize {
    run_ref(run).map(|r| r.advances.as_ptr()).unwrap_or(std::ptr::null())
}

pub extern "C" fn ct_run_get_string_indices(run: *const c_void, range: CfRange, buffer: *mut isize) {
    if let (Some(r), false) = (run_ref(run), buffer.is_null()) {
        let (start, len) = resolve_run_slice(r.indices.len(), range);
        unsafe { std::ptr::copy_nonoverlapping(r.indices.as_ptr().add(start), buffer, len); }
    }
}

pub extern "C" fn ct_run_get_string_indices_ptr(run: *const c_void) -> *const isize {
    run_ref(run).map(|r| r.indices.as_ptr()).unwrap_or(std::ptr::null())
}

pub extern "C" fn ct_run_draw(run: *const c_void, ctx: *mut c_void, _range: CfRange) {
    if let (Some(r), false) = (run_ref(run), ctx.is_null()) {
        let line = CTLine::new(&r.text, r.font.clone(), r.color);
        line.draw(unsafe { &mut *(ctx as *mut CGContext) });
    }
}

#[repr(C)]
struct CTFramesetterObj {
    magic: u64,
    line: CTLine,
}

#[repr(C)]
struct CTFrameObj {
    magic: u64,
    line_ptr: usize,
    origin: CGPoint,
}

pub extern "C" fn ct_framesetter_create_with_attributed_string(attr: *const c_void) -> *mut c_void {
    let line = if attr.is_null() {
        CTLine::new("", CTFont::new("sans-serif", 14.0), None)
    } else if obuntu_abi_objc::runtime::is_objc_instance(attr) {
        let ns_str = obuntu_abi_objc::runtime::objc_msgSend(
            attr as *mut c_void,
            obuntu_abi_objc::selector::intern_sel("string"),
            0, 0, 0, 0,
        );
        let text = read_cf_or_ns_string(ns_str).unwrap_or_default();
        CTLine::new(text, CTFont::new("sans-serif", 14.0), None)
    } else {
        CTLine::from_attributed(unsafe { &*(attr as *const CFAttributedString) })
    };
    Box::into_raw(Box::new(CTFramesetterObj { magic: CT_FRAMESETTER_MAGIC, line })) as *mut c_void
}

pub extern "C" fn ct_framesetter_create_frame(
    fs: *const c_void,
    _string_range: CfRange,
    _path: *const c_void,
    _frame_attrs: *const c_void,
) -> *mut c_void {
    let line = if (fs as usize) > 0x1000 && unsafe { *(fs as *const u64) } == CT_FRAMESETTER_MAGIC {
        unsafe { (*(fs as *const CTFramesetterObj)).line.clone() }
    } else {
        CTLine::new("", CTFont::new("sans-serif", 14.0), None)
    };
    let line_ptr = Box::into_raw(Box::new(line)) as usize;
    Box::into_raw(Box::new(CTFrameObj {
        magic: CT_FRAME_MAGIC,
        line_ptr,
        origin: CGPoint { x: 0.0, y: 0.0 },
    })) as *mut c_void
}

pub extern "C" fn ct_framesetter_suggest_frame_size_with_constraints(
    fs: *const c_void,
    string_range: CfRange,
    _frame_attrs: *const c_void,
    constraints: CGSize,
    fit_range: *mut CfRange,
) -> CGSize {
    let (w, h, len) = if (fs as usize) > 0x1000 && unsafe { *(fs as *const u64) } == CT_FRAMESETTER_MAGIC {
        let l = unsafe { &(*(fs as *const CTFramesetterObj)).line };
        let mw = l.measure_width();
        let max_w = if constraints.width > 0.0 && constraints.width.is_finite() {
            mw.min(constraints.width)
        } else {
            mw
        };
        let mh = l.font.size_pt * 1.2;
        (max_w, mh, l.text.encode_utf16().count() as isize)
    } else {
        (0.0, 14.0, 0)
    };
    if !fit_range.is_null() {
        unsafe { *fit_range = CfRange { location: string_range.location, length: len }; }
    }
    CGSize { width: w, height: h }
}

pub extern "C" fn ct_frame_get_lines(frame: *const c_void) -> *mut c_void {
    let arr = cf_array_create_mutable(
        std::ptr::null(),
        1,
        &K_CF_TYPE_ARRAY_CALLBACKS as *const _ as *const c_void,
    );
    if (frame as usize) > 0x1000 && unsafe { *(frame as *const u64) } == CT_FRAME_MAGIC {
        let lp = unsafe { (*(frame as *const CTFrameObj)).line_ptr };
        if lp != 0 {
            cf_array_append_value(arr, lp as *const c_void);
        }
    }
    arr
}

pub extern "C" fn ct_frame_get_line_origins(
    frame: *const c_void,
    range: CfRange,
    origins: *mut CGPoint,
) {
    if origins.is_null() {
        return;
    }
    if (frame as usize) > 0x1000 && unsafe { *(frame as *const u64) } == CT_FRAME_MAGIC {
        let origin = unsafe { (*(frame as *const CTFrameObj)).origin };
        let count = if range.length <= 0 { 1 } else { range.length.min(1) };
        if count > 0 {
            unsafe { *origins = origin; }
        }
    }
}

// --- CoreText CFStringRef constant globals (`_kCT*`) ---

struct CtConstGlobals {
    slots: Vec<(&'static str, Box<usize>)>,
}

static CT_CONST_GLOBALS: OnceLock<CtConstGlobals> = OnceLock::new();

fn ct_const_globals() -> &'static CtConstGlobals {
    CT_CONST_GLOBALS.get_or_init(|| {
        let pairs: &[(&'static str, &'static str)] = &[
            ("_kCTFontCascadeListAttribute", "NSCTFontCascadeListAttribute"),
            ("_kCTFontFamilyNameKey", "NSFontFamilyAttribute"),
            ("_kCTFontFormatAttribute", "NSCTFontFormatAttribute"),
            ("_kCTFontManagerRegisteredFontsChangedNotification", "CTFontManagerFontChangedNotification"),
            ("_kCTFontStyleNameAttribute", "NSFontFaceAttribute"),
            ("_kCTFontStyleNameKey", "NSFontFaceAttribute"),
            ("_kCTFontVariationAttribute", "NSCTFontVariationAttribute"),
            ("_kCTFontVariationAxesAttribute", "NSCTFontVariationAxesAttribute"),
            ("_kCTFontVariationAxisDefaultValueKey", "NSCTFontVariationAxisDefaultValue"),
            ("_kCTFontVariationAxisIdentifierKey", "NSCTFontVariationAxisIdentifier"),
            ("_kCTFontVariationAxisMaximumValueKey", "NSCTFontVariationAxisMaximumValue"),
            ("_kCTFontVariationAxisMinimumValueKey", "NSCTFontVariationAxisMinimumValue"),
            ("_kCTFontPriorityAttribute", "NSCTFontPriorityAttribute"),
            ("_kCTFontFeatureSettingsAttribute", "CTFeatureSettings"),
            ("_kCTFontFeatureTypeIdentifierKey", "CTFeatureTypeIdentifier"),
            ("_kCTFontFeatureTypeNameKey", "CTFeatureTypeName"),
            ("_kCTFontFeatureTypeExclusiveKey", "CTFeatureTypeExclusive"),
            ("_kCTFontFeatureTypeSelectorsKey", "CTFeatureTypeSelectors"),
            ("_kCTFontFeatureSelectorIdentifierKey", "CTFeatureSelectorIdentifier"),
            ("_kCTFontFeatureSelectorNameKey", "CTFeatureSelectorName"),
            ("_kCTFontFeatureSelectorDefaultKey", "CTFeatureSelectorDefault"),
            ("_kCTBaselineOffsetAttributeName", "NSBaselineOffset"),
        ];
        let slots = pairs
            .iter()
            .map(|&(sym, val)| (sym, Box::new(make_cf_string(val) as usize)))
            .collect();
        CtConstGlobals { slots }
    })
}

pub fn register_symbols(syms: &mut HashMap<&'static str, usize>) {
    let entries: &[(&'static str, usize)] = &[
        // CGDataProvider
        ("_CGDataProviderCreateWithData", cg_data_provider_create_with_data as *const () as usize),
        ("_CGDataProviderCreateWithCFData", cg_data_provider_create_with_cfdata as *const () as usize),
        ("_CGDataProviderCopyData", cg_data_provider_copy_data as *const () as usize),
        ("_CGDataProviderRetain", cg_data_provider_retain as *const () as usize),
        ("_CGDataProviderRelease", cg_data_provider_release as *const () as usize),
        // CGFont
        ("_CGFontCreateWithDataProvider", cg_font_create_with_data_provider as *const () as usize),
        ("_CGFontCopyTableForTag", cg_font_copy_table_for_tag as *const () as usize),
        ("_CGFontCopyTableTags", cg_font_copy_table_tags as *const () as usize),
        ("_CGFontCopyPostScriptName", cg_font_copy_postscript_name as *const () as usize),
        ("_CGFontCopyFullName", cg_font_copy_full_name as *const () as usize),
        ("_CGFontGetUnitsPerEm", cg_font_get_units_per_em as *const () as usize),
        ("_CGFontGetNumberOfGlyphs", cg_font_get_number_of_glyphs as *const () as usize),
        ("_CGFontGetAscent", cg_font_get_ascent as *const () as usize),
        ("_CGFontGetDescent", cg_font_get_descent as *const () as usize),
        ("_CGFontGetLeading", cg_font_get_leading as *const () as usize),
        ("_CGFontGetCapHeight", cg_font_get_cap_height as *const () as usize),
        ("_CGFontGetXHeight", cg_font_get_x_height as *const () as usize),
        ("_CGFontGetFontBBox", cg_font_get_font_bbox as *const () as usize),
        ("_CGFontGetGlyphAdvances", cg_font_get_glyph_advances as *const () as usize),
        ("_CGFontGetGlyphBBoxes", cg_font_get_glyph_bboxes as *const () as usize),
        ("_CGFontGetGlyphWithGlyphName", cg_font_get_glyph_with_glyph_name as *const () as usize),
        ("_CGFontRetain", cg_font_retain as *const () as usize),
        ("_CGFontRelease", cg_font_release as *const () as usize),
        ("_CGFontGetTypeID", cg_font_get_type_id as *const () as usize),
        ("_CGFontRenderingGetFontSmoothingDisabled", cg_font_rendering_get_font_smoothing_disabled as *const () as usize),
        // CTFont (SFNT-backed + toll-free NSFont* tolerant)
        ("_CTFontCopyGraphicsFont", ct_font_copy_graphics_font as *const () as usize),
        ("_CTFontCopyTable", ct_font_copy_table as *const () as usize),
        ("_CTFontCopyAvailableTables", ct_font_copy_available_tables as *const () as usize),
        ("_CTFontHasTable", ct_font_has_table as *const () as usize),
        ("_CTFontGetUnitsPerEm", ct_font_get_units_per_em as *const () as usize),
        ("_CTFontGetGlyphCount", ct_font_get_glyph_count as *const () as usize),
        ("_CTFontGetGlyphsForCharacters", ct_font_get_glyphs_for_characters as *const () as usize),
        ("_CTFontGetAdvancesForGlyphs", ct_font_get_advances_for_glyphs as *const () as usize),
        ("_CTFontGetBoundingRectsForGlyphs", ct_font_get_bounding_rects_for_glyphs as *const () as usize),
        ("_CTFontGetBoundingBox", ct_font_get_bounding_box as *const () as usize),
        ("_CTFontCopyVariationAxes", ct_font_copy_variation_axes as *const () as usize),
        ("_CTFontCopyVariationAxesInternal", ct_font_copy_variation_axes as *const () as usize),
        ("_CTFontCopyVariation", ct_font_copy_variation as *const () as usize),
        ("_CTFontCopyFeatures", ct_font_copy_features as *const () as usize),
        ("_CTFontCopyPostScriptName", ct_font_copy_postscript_name as *const () as usize),
        ("_CTFontCopyFamilyName", ct_font_copy_family_name as *const () as usize),
        ("_CTFontCopyFullName", ct_font_copy_full_name as *const () as usize),
        ("_CTFontCopyName", ct_font_copy_name as *const () as usize),
        ("_CTFontCopyLocalizedName", ct_font_copy_localized_name as *const () as usize),
        ("_CTFontCopyAttribute", ct_font_copy_attribute as *const () as usize),
        ("_CTFontCopyFontDescriptor", ct_font_copy_font_descriptor as *const () as usize),
        ("_CTFontCopyDescriptor", ct_font_copy_font_descriptor as *const () as usize),
        ("_CTFontCreateWithFontDescriptor", ct_font_create_with_font_descriptor as *const () as usize),
        ("_CTFontCreateCopyWithAttributes", ct_font_create_copy_with_attributes as *const () as usize),
        ("_CTFontCreateCopyWithSymbolicTraits", ct_font_create_copy_with_symbolic_traits as *const () as usize),
        ("_CTFontCreateForString", ct_font_create_for_string as *const () as usize),
        ("_CTFontCreateForStringWithLanguage", ct_font_create_for_string_with_language as *const () as usize),
        ("_CTFontCreatePathForGlyph", ct_font_create_path_for_glyph as *const () as usize),
        ("_CTFontDrawGlyphs", ct_font_draw_glyphs as *const () as usize),
        ("_CTFontGetSymbolicTraits", ct_font_get_symbolic_traits as *const () as usize),
        ("_CTFontCopyTraits", ct_font_copy_traits as *const () as usize),
        ("_CTFontGetMatrix", ct_font_get_matrix as *const () as usize),
        ("_CTFontGetXHeight", ct_font_get_x_height as *const () as usize),
        ("_CTFontGetCapHeight", ct_font_get_cap_height as *const () as usize),
        ("_CTFontGetAscent", ct_font_get_ascent as *const () as usize),
        ("_CTFontGetDescent", ct_font_get_descent as *const () as usize),
        ("_CTFontGetLeading", ct_font_get_leading as *const () as usize),
        ("_CTFontGetUnderlinePosition", ct_font_get_underline_position as *const () as usize),
        ("_CTFontGetUnderlineThickness", ct_font_get_underline_thickness as *const () as usize),
        ("_CTFontGetSlantAngle", ct_font_get_slant_angle as *const () as usize),
        ("_CTFontCopyCharacterSet", ct_font_copy_character_set as *const () as usize),
        ("_CTFontCopyDefaultCascadeListForLanguages", ct_font_copy_default_cascade_list_for_languages as *const () as usize),
        // CTFontDescriptor / CTFontCollection / CTFontManager
        ("_CTFontDescriptorCreateWithAttributes", ct_font_descriptor_create_with_attributes as *const () as usize),
        ("_CTFontDescriptorCreateWithNameAndSize", ct_font_descriptor_create_with_name_and_size as *const () as usize),
        ("_CTFontDescriptorCopyAttribute", ct_font_descriptor_copy_attribute as *const () as usize),
        ("_CTFontDescriptorCopyLocalizedAttribute", ct_font_descriptor_copy_localized_attribute as *const () as usize),
        ("_CTFontDescriptorCopyAttributes", ct_font_descriptor_copy_attributes as *const () as usize),
        ("_CTFontDescriptorCreateMatchingFontDescriptor", ct_font_descriptor_create_matching_font_descriptor as *const () as usize),
        ("_CTFontDescriptorCreateMatchingFontDescriptors", ct_font_descriptor_create_matching_font_descriptors as *const () as usize),
        ("_CTFontDescriptorGetTypeID", ct_font_descriptor_get_type_id as *const () as usize),
        ("_CTFontDescriptorIsSystemUIFont", ct_font_descriptor_is_system_ui_font as *const () as usize),
        ("_CTFontCollectionCreateMatchingFontDescriptorsForFamily", ct_font_collection_create_matching_for_family as *const () as usize),
        ("_CTFontManagerCreateFontDescriptorFromData", ct_font_manager_create_font_descriptor_from_data as *const () as usize),
        ("_CTFontManagerCreateFontDescriptorsFromURL", ct_font_manager_create_font_descriptors_from_url as *const () as usize),
        // CTLine / CTRun / CTFramesetter / CTFrame
        ("_CTLineCreateTruncatedLine", ct_line_create_truncated_line as *const () as usize),
        ("_CTLineGetGlyphRuns", ct_line_get_glyph_runs as *const () as usize),
        ("_CTLineGetStringRange", ct_line_get_string_range as *const () as usize),
        ("_CTLineGetBoundsWithOptions", ct_line_get_bounds_with_options as *const () as usize),
        ("_CTRunGetGlyphCount", ct_run_get_glyph_count as *const () as usize),
        ("_CTRunGetAttributes", ct_run_get_attributes as *const () as usize),
        ("_CTRunGetStringRange", ct_run_get_string_range as *const () as usize),
        ("_CTRunGetGlyphs", ct_run_get_glyphs as *const () as usize),
        ("_CTRunGetGlyphsPtr", ct_run_get_glyphs_ptr as *const () as usize),
        ("_CTRunGetPositions", ct_run_get_positions as *const () as usize),
        ("_CTRunGetPositionsPtr", ct_run_get_positions_ptr as *const () as usize),
        ("_CTRunGetAdvances", ct_run_get_advances as *const () as usize),
        ("_CTRunGetAdvancesPtr", ct_run_get_advances_ptr as *const () as usize),
        ("_CTRunGetStringIndices", ct_run_get_string_indices as *const () as usize),
        ("_CTRunGetStringIndicesPtr", ct_run_get_string_indices_ptr as *const () as usize),
        ("_CTRunDraw", ct_run_draw as *const () as usize),
        ("_CTFramesetterCreateWithAttributedString", ct_framesetter_create_with_attributed_string as *const () as usize),
        ("_CTFramesetterCreateFrame", ct_framesetter_create_frame as *const () as usize),
        ("_CTFramesetterSuggestFrameSizeWithConstraints", ct_framesetter_suggest_frame_size_with_constraints as *const () as usize),
        ("_CTFrameGetLines", ct_frame_get_lines as *const () as usize),
        ("_CTFrameGetLineOrigins", ct_frame_get_line_origins as *const () as usize),
    ];
    for &(k, v) in entries {
        syms.insert(k, v);
    }
    for (sym, slot) in &ct_const_globals().slots {
        syms.insert(*sym, (slot.as_ref() as *const usize) as usize);
    }
}
