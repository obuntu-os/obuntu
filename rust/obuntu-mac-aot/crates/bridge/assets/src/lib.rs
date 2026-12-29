//! Compiled asset catalogs (`Assets.car`).
//!
//! A catalog is a BOM store (big-endian block table and named variables) holding B-trees:
//! `FACETKEYS` maps an asset name to its attributes, `RENDITIONS` maps a full attribute key
//! (scale, appearance, gamut, ...) to a rendition. A rendition is a CSI header, a list of
//! type-length-value records and the content: compressed pixels, a link into a packed
//! atlas, vector data (PDF or SVG) or a colour.

mod bom;
mod contents;
pub mod pixels;
pub mod vector;

use contents::Contents;
use bom::{u16le, u32le, Bom};
use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock};

const ATTR_APPEARANCE: u16 = 7;
const ATTR_SCALE: u16 = 12;
const ATTR_LOCALIZATION: u16 = 13;
const ATTR_IDENTIFIER: u16 = 17;
const ATTR_GAMUT: u16 = 24;

const LAYOUT_LINK: u16 = 1003;
const TLV_LINK: u32 = 1010;
const CSI_HEADER: usize = 184;

/// Attributes of a rendition (attribute → value; absent means 0).
type Key = Vec<(u16, u16)>;

fn attr(key: &Key, a: u16) -> u16 {
    key.iter().find(|(k, _)| *k == a).map(|(_, v)| *v).unwrap_or(0)
}

/// How an image is meant to be drawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RenderingIntent {
    Automatic,
    Original,
    Template,
}

/// A decoded image: straight-alpha RGBA, top row first.
#[derive(Clone, Debug)]
pub struct AssetImage {
    pub width: u32,
    pub height: u32,
    /// Pixels per point.
    pub scale: f64,
    pub rgba: Vec<u8>,
    pub intent: RenderingIntent,
}

/// A named colour, converted to sRGB.
#[derive(Clone, Debug, PartialEq)]
pub struct AssetColor {
    pub rgba: [f32; 4],
    /// The system colour it stands for (`controlAccentColor`), when it names one.
    pub system: Option<String>,
}

struct Rendition {
    key: Key,
    block: usize,
}

pub struct Catalog {
    bom: Bom,
    facets: HashMap<String, u16>,
    renditions: Vec<Rendition>,
    appearances: HashMap<String, u16>,
}

/// The parsed fields of a rendition (CSI) block.
struct Csi<'a> {
    flags: u32,
    width: usize,
    height: usize,
    scale: u32,
    format: [u8; 4],
    layout: u16,
    tlv: &'a [u8],
    content: &'a [u8],
}

fn csi(b: &[u8]) -> Option<Csi<'_>> {
    if b.get(..4)? != b"ISTC" {
        return None;
    }
    let tlv_len = u32le(b, 168)? as usize;
    let tlv = b.get(CSI_HEADER..CSI_HEADER.checked_add(tlv_len)?)?;
    let mut format: [u8; 4] = b.get(24..28)?.try_into().ok()?;
    format.reverse();
    Some(Csi {
        flags: u32le(b, 8)?,
        width: u32le(b, 12)? as usize,
        height: u32le(b, 16)? as usize,
        scale: u32le(b, 20)?,
        format,
        layout: u16le(b, 36)?,
        tlv,
        content: b.get(CSI_HEADER + tlv_len..)?,
    })
}

fn tlv(records: &[u8], wanted: u32) -> Option<&[u8]> {
    let mut at = 0;
    while let (Some(t), Some(l)) = (u32le(records, at), u32le(records, at + 4)) {
        let body = records.get(at + 8..(at + 8).checked_add(l as usize)?)?;
        if t == wanted {
            return Some(body);
        }
        at += 8 + l as usize;
    }
    None
}

/// `(attribute, value)` pairs up to a zero attribute or the end.
fn pairs(b: &[u8]) -> Key {
    b.chunks_exact(4)
        .map(|c| (u16::from_le_bytes([c[0], c[1]]), u16::from_le_bytes([c[2], c[3]])))
        .take_while(|(a, _)| *a != 0)
        .collect()
}

impl Catalog {
    pub fn open(path: &Path) -> Option<Catalog> {
        Catalog::parse(Contents::of(path)?)
    }

    pub fn parse(data: Contents) -> Option<Catalog> {
        let bom = Bom::parse(data)?;
        let format = bom.block(bom.variable("KEYFORMAT")?)?;
        let count = u32le(format, 8)? as usize;
        let tokens: Vec<u16> = (0..count.min(64)).map_while(|i| u32le(format, 12 + i * 4)).map(|t| t as u16).collect();
        let mut facets = HashMap::new();
        for (k, v) in bom.tree("FACETKEYS") {
            let (Some(name), Some(value)) = (bom.block(k), bom.block(v)) else { continue };
            let attrs = pairs(value.get(6..).unwrap_or(&[]));
            facets.insert(String::from_utf8_lossy(name).into_owned(), attr(&attrs, ATTR_IDENTIFIER));
        }
        let mut renditions = Vec::new();
        for (k, v) in bom.tree("RENDITIONS") {
            let Some(raw) = bom.block(k) else { continue };
            let key = tokens.iter().enumerate().filter_map(|(i, &t)| u16le(raw, i * 2).map(|val| (t, val))).filter(|(_, val)| *val != 0).collect();
            renditions.push(Rendition { key, block: v });
        }
        let mut appearances = HashMap::new();
        for (k, v) in bom.tree("APPEARANCEKEYS") {
            if let (Some(name), Some(id)) = (bom.block(k), bom.block(v).and_then(|b| u16le(b, 0))) {
                appearances.insert(String::from_utf8_lossy(name).into_owned(), id);
            }
        }
        Some(Catalog { bom, facets, renditions, appearances })
    }

    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.facets.keys().map(String::as_str)
    }

    /// Lower is better: how well an appearance fits the wanted one, or `None` if it is for
    /// a different one.
    fn appearance_rank(&self, id: u16, dark: bool) -> Option<u32> {
        let named = |n: &str| self.appearances.get(n).copied().filter(|&v| v != 0);
        let wanted = if dark { "NSAppearanceNameDarkAqua" } else { "NSAppearanceNameAqua" };
        let ui_wanted = if dark { "UIAppearanceDark" } else { "UIAppearanceLight" };
        if id == 0 {
            return Some(1);
        }
        (named(wanted) == Some(id) || named(ui_wanted) == Some(id)).then_some(0)
    }

    /// Renditions of the named asset usable for this appearance, best first.
    fn candidates(&self, name: &str, scale: u16, dark: bool) -> Vec<(&Rendition, Csi<'_>)> {
        let Some(&id) = self.facets.get(name) else { return Vec::new() };
        let mut found: Vec<_> = self
            .renditions
            .iter()
            .filter(|r| attr(&r.key, ATTR_IDENTIFIER) == id)
            .filter_map(|r| {
                let fit = self.appearance_rank(attr(&r.key, ATTR_APPEARANCE), dark)?;
                let c = csi(self.bom.block(r.block)?)?;
                let s = attr(&r.key, ATTR_SCALE).max(1);
                // Exact scale, then larger artwork (scaled down), then smaller.
                let scale_rank = if s == scale { 0 } else if s > scale { s as u32 } else { 100 - s as u32 };
                let localized = u32::from(attr(&r.key, ATTR_LOCALIZATION) != 0);
                let size = usize::MAX - c.width * c.height;
                Some(((fit, localized, attr(&r.key, ATTR_GAMUT), scale_rank, size), r, c))
            })
            .collect();
        found.sort_by(|a, b| a.0.cmp(&b.0));
        found.into_iter().map(|(_, r, c)| (r, c)).collect()
    }

    /// The image named `name` for a display of `scale` pixels per point.
    pub fn image(&self, name: &str, scale: u16, dark: bool) -> Option<AssetImage> {
        let found = self.candidates(name, scale, dark);
        let bitmap = found.iter().filter(|(_, c)| !matches!(&c.format, b"PDF " | b"SVG ")).find_map(|(_, c)| self.bitmap(c));
        bitmap.or_else(|| {
            found.iter().filter(|(_, c)| matches!(&c.format, b"PDF " | b"SVG ")).find_map(|(_, c)| {
                let art = vector::render(raw_data(c.content)?, scale as f64)?;
                Some(AssetImage { width: art.width, height: art.height, scale: scale as f64, rgba: art.rgba, intent: intent(c.flags) })
            })
        })
    }

    /// The encoded file (JPEG or HEIF) stored for an image that is kept that way, with its
    /// pixels per point.
    pub fn encoded_image(&self, name: &str, scale: u16, dark: bool) -> Option<(Vec<u8>, f64)> {
        self.candidates(name, scale, dark).iter().find_map(|(_, c)| {
            let file = matches!(&c.format, b"JPEG" | b"HEIF").then(|| raw_data(c.content)).flatten()?;
            Some((file.to_vec(), (c.scale as f64 / 100.0).max(1.0)))
        })
    }

    fn bitmap(&self, c: &Csi<'_>) -> Option<AssetImage> {
        let rgba = if c.layout == LAYOUT_LINK {
            self.linked(tlv(c.tlv, TLV_LINK)?, c.width, c.height)?
        } else {
            pixels::decode(c.content, c.width, c.height, &c.format)?
        };
        if c.width == 0 || c.height == 0 {
            return None;
        }
        Some(AssetImage {
            width: c.width as u32,
            height: c.height as u32,
            scale: if c.scale >= 100 { c.scale as f64 / 100.0 } else { 1.0 },
            rgba,
            intent: intent(c.flags),
        })
    }

    /// Pixels of a link: a rectangle (origin at the bottom left) of a packed atlas.
    fn linked(&self, link: &[u8], width: usize, height: usize) -> Option<Vec<u8>> {
        if link.get(..4)? != b"KLNI" {
            return None;
        }
        let [x, y, w, h] = [8, 12, 16, 20].map(|o| u32le(link, o).unwrap_or(u32::MAX) as usize);
        let wanted = pairs(link.get(30..)?);
        let same = |k: &Key| k.len() == wanted.len() && wanted.iter().filter(|(_, v)| *v != 0).all(|(a, v)| attr(k, *a) == *v);
        let wanted_set = wanted.iter().filter(|(_, v)| *v != 0).count();
        let atlas = self.renditions.iter().find(|r| same(&r.key) || (r.key.len() == wanted_set && wanted.iter().all(|(a, v)| attr(&r.key, *a) == *v)))?;
        let c = csi(self.bom.block(atlas.block)?)?;
        if c.layout == LAYOUT_LINK || (w, h) != (width, height) {
            return None;
        }
        let sheet = atlas_pixels(self, atlas.block, &c)?;
        let top = c.height.checked_sub(y.checked_add(h)?)?;
        if x.checked_add(w)? > c.width {
            return None;
        }
        let mut out = Vec::with_capacity(w * h * 4);
        for row in top..top + h {
            let at = (row * c.width + x) * 4;
            out.extend_from_slice(sheet.get(at..at + w * 4)?);
        }
        Some(out)
    }

    /// The colour named `name`.
    pub fn color(&self, name: &str, dark: bool) -> Option<AssetColor> {
        self.candidates(name, 1, dark).iter().find_map(|(_, c)| color(c.content))
    }
}

/// The atlases decoded last are kept: one sheet serves many images, that are asked for together.
fn atlas_pixels(catalog: &Catalog, block: usize, c: &Csi<'_>) -> Option<Arc<Vec<u8>>> {
    type Sheets = Mutex<Vec<((usize, usize), Arc<Vec<u8>>)>>;
    static SHEETS: Sheets = Mutex::new(Vec::new());
    const MOST_BYTES: usize = 8 << 20;
    let lock = || SHEETS.lock().unwrap_or_else(|e| e.into_inner());
    let key = (catalog.bom.identity(), block);
    {
        let mut sheets = lock();
        if let Some(i) = sheets.iter().position(|s| s.0 == key) {
            let found = sheets.remove(i);
            sheets.push(found);
            return sheets.last().map(|s| s.1.clone());
        }
    }
    let new = Arc::new(pixels::decode(c.content, c.width, c.height, &c.format)?);
    let mut sheets = lock();
    sheets.push((key, new.clone()));
    while sheets.len() > 1 && sheets.iter().map(|s| s.1.len()).sum::<usize>() > MOST_BYTES {
        sheets.remove(0);
    }
    Some(new)
}

/// The rendering intent in bits 3.. of the CSI flags: single-colour artwork carries 1 and
/// is tinted, full-colour artwork carries 2.
fn intent(flags: u32) -> RenderingIntent {
    match (flags >> 3) & 0xf {
        1 => RenderingIntent::Template,
        2 => RenderingIntent::Original,
        _ => RenderingIntent::Automatic,
    }
}

/// The bytes of a raw-data content block (`RAWD`): PDF and SVG artwork, data assets.
fn raw_data(content: &[u8]) -> Option<&[u8]> {
    if content.get(..4)? != b"DWAR" {
        return None;
    }
    let len = u32le(content, 8)? as usize;
    content.get(12..12usize.checked_add(len)?)
}

/// A colour content block (`COLR`): colour space, components, and optionally the name of
/// the system colour it stands for.
fn color(content: &[u8]) -> Option<AssetColor> {
    if content.get(..4)? != b"RLOC" {
        return None;
    }
    let (space, count) = (u32le(content, 8)?, u32le(content, 12)? as usize);
    let c: Vec<f64> = (0..count.min(8))
        .map_while(|i| content.get(16 + i * 8..24 + i * 8))
        .map(|b| f64::from_le_bytes(b.try_into().unwrap()))
        .collect();
    let rgba = match (space & 0xff, c.as_slice()) {
        (_, [w, a]) => [*w, *w, *w, *a],
        (3, [r, g, b, a]) => {
            let [r, g, b] = display_p3_to_srgb([*r, *g, *b]);
            [r, g, b, *a]
        }
        (_, [r, g, b, a]) => [*r, *g, *b, *a],
        _ => return None,
    };
    let tail = 16 + count * 8;
    let system = (content.get(tail..tail + 4) == Some(b"RLOC"))
        .then(|| {
            let len = u32le(content, tail + 8)? as usize;
            let name = content.get(tail + 12..(tail + 12).checked_add(len)?)?;
            Some(String::from_utf8_lossy(name).trim_end_matches('\0').to_owned())
        })
        .flatten();
    Some(AssetColor { rgba: rgba.map(|v| v as f32), system })
}

fn display_p3_to_srgb(c: [f64; 3]) -> [f64; 3] {
    let linear = |v: f64| if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) };
    let encode = |v: f64| if v <= 0.003_130_8 { v * 12.92 } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 };
    let [r, g, b] = c.map(linear);
    [
        1.224_940_1 * r - 0.224_940_1 * g,
        -0.042_056_9 * r + 1.042_056_9 * g,
        -0.019_637_6 * r - 0.078_636_1 * g + 1.098_273_7 * b,
    ]
    .map(|v| encode(v.clamp(0.0, 1.0)))
}

/// The catalog at `path`, parsed once per process.
pub fn catalog(path: &Path) -> Option<Arc<Catalog>> {
    type Catalogs = Mutex<HashMap<std::path::PathBuf, Option<Arc<Catalog>>>>;
    static ALL: OnceLock<Catalogs> = OnceLock::new();
    let all = ALL.get_or_init(Default::default);
    if let Some(c) = all.lock().unwrap().get(path) {
        return c.clone();
    }
    let c = Catalog::open(path).map(Arc::new);
    all.lock().unwrap().entry(path.to_owned()).or_insert(c).clone()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_colors() {
        let mut b = b"RLOC".to_vec();
        for v in [1u32, 0x101, 4] {
            b.extend(v.to_le_bytes());
        }
        for v in [0.0f64, 0.5, 1.0, 0.25] {
            b.extend(v.to_le_bytes());
        }
        b.extend(b"RLOC");
        b.extend(1u32.to_le_bytes());
        b.extend(18u32.to_le_bytes());
        b.extend(b"controlAccentColor");
        let c = color(&b).unwrap();
        assert_eq!(c.rgba, [0.0, 0.5, 1.0, 0.25]);
        assert_eq!(c.system.as_deref(), Some("controlAccentColor"));
        assert!(color(&b[..20]).is_none());
    }

    #[test]
    fn display_p3_keeps_neutrals_and_clamps() {
        let white = display_p3_to_srgb([1.0, 1.0, 1.0]);
        assert!(white.iter().all(|v| (v - 1.0).abs() < 1e-3), "{white:?}");
        let red = display_p3_to_srgb([1.0, 0.0, 0.0]);
        assert!((red[0] - 1.0).abs() < 1e-9 && red[1] == 0.0 && red[2] == 0.0, "{red:?}");
    }

    #[test]
    fn reads_rendering_intent() {
        assert_eq!(intent(0x10c), RenderingIntent::Template);
        assert_eq!(intent(0x114), RenderingIntent::Original);
        assert_eq!(intent(0x4), RenderingIntent::Automatic);
    }

    #[test]
    fn rejects_garbage() {
        assert!(Catalog::parse(Contents::Here(Vec::new())).is_none());
        assert!(Catalog::parse(Contents::Here(b"BOMStore".to_vec())).is_none());
        assert!(Catalog::parse(Contents::Here([b"BOMStore".to_vec(), vec![0xff; 256]].concat())).is_none());
    }
}
