//! CoreText: fonts via fontconfig + FreeType, shaping via HarfBuzz, drawing into CGContext.
//! CFAttributedString lives here because CoreFoundation does not provide it yet.
use crate::cg_type_id;

use crate::frameworks::coregraphics::cg::color::{self, rgba_of};
use crate::frameworks::coregraphics::cg::context;
use crate::frameworks::coregraphics::cg::font::{self as cgfont, Face};
use crate::frameworks::coregraphics::cg::geom::{CGPoint, CGRect, CGSize, CG_RECT_NULL};
use crate::frameworks::coregraphics::cg::native;
use crate::frameworks::coregraphics::cg::obj;
use crate::frameworks::coregraphics::cg::path as cgpath;
use crate::frameworks::corefoundation::cf::{self, array, dict, number, string, CFTypeRef};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

const SLOT_FONT: u16 = 24;
const SLOT_DESC: u16 = 25;
const SLOT_COLL: u16 = 26;
const SLOT_LINE: u16 = 27;
const SLOT_RUN: u16 = 28;
const SLOT_SETTER: u16 = 29;
const SLOT_FRAME: u16 = 30;
const SLOT_PARA: u16 = 31;
const SLOT_ATTR: u16 = 32;

pub struct CtFont {
    pub face: Arc<Face>,
    pub size: f64,
    pub name: String,
    pub traits: (f64, f64, f64),
}

#[derive(Clone)]
pub struct Desc {
    pub attrs: Vec<(String, String)>,
    pub size: f64,
    pub name: String,
}

pub struct Collection {
    pub names: Vec<String>,
}

struct Glyph {
    id: u32,
    cluster: u32,
    x: f64,
    adv: f64,
}

pub struct Run {
    pub font: Arc<CtFont>,
    pub color: [f64; 4],
    pub glyphs: Vec<Glyph>,
    pub range_loc: i64,
    pub range_len: i64,
}

pub struct Line {
    pub runs: Vec<CFTypeRef>,
    pub width: f64,
    pub ascent: f64,
    pub descent: f64,
    pub leading: f64,
    pub range_loc: i64,
    pub range_len: i64,
}

pub struct Setter {
    pub text: Vec<u16>,
    pub runs_src: Vec<(i64, i64, Arc<CtFont>, [f64; 4])>,
}

pub struct Frame {
    pub lines: Vec<CFTypeRef>,
    pub origins: Vec<CGPoint>,
    pub path: CFTypeRef,
    pub range_loc: i64,
    pub range_len: i64,
}

pub struct Para {
    pub align: u8,
    pub line_break: u8,
    pub head_indent: f64,
}

struct AttrRun {
    start: i64,
    len: i64,
    dict: CFTypeRef,
}
pub struct AttrString {
    units: Vec<u16>,
    runs: Vec<AttrRun>,
    cached: Mutex<CFTypeRef>,
}

fn font_id() -> u16 {
    cg_type_id!(SLOT_FONT, font_free, peq, phash, font_desc)
}
fn desc_id() -> u16 {
    cg_type_id!(SLOT_DESC, desc_free, peq, phash, desc_d)
}
fn coll_id() -> u16 {
    cg_type_id!(SLOT_COLL, coll_free, peq, phash, coll_d)
}
fn line_id() -> u16 {
    cg_type_id!(SLOT_LINE, line_free, peq, phash, line_d)
}
fn run_id() -> u16 {
    cg_type_id!(SLOT_RUN, run_free, peq, phash, run_d)
}
fn set_id() -> u16 {
    cg_type_id!(SLOT_SETTER, set_free, peq, phash, set_d)
}
fn frame_id() -> u16 {
    cg_type_id!(SLOT_FRAME, frame_free, peq, phash, frame_d)
}
fn para_id() -> u16 {
    cg_type_id!(SLOT_PARA, para_free, peq, phash, para_d)
}
fn attr_id() -> u16 {
    cg_type_id!(SLOT_ATTR, attr_free, attr_eq, phash, attr_d)
}
fn peq(a: CFTypeRef, b: CFTypeRef) -> bool {
    a == b
}
fn phash(p: CFTypeRef) -> u64 {
    p as u64
}
fn font_free(p: CFTypeRef) {
    obj::free::<CtFont>(p);
}
fn desc_free(p: CFTypeRef) {
    obj::free::<Desc>(p);
}
fn coll_free(p: CFTypeRef) {
    obj::free::<Collection>(p);
}
fn line_free(p: CFTypeRef) {
    if let Some(l) = line_body(p) {
        for r in &l.runs {
            cf::release(*r);
        }
    }
    obj::free::<Line>(p);
}
fn run_free(p: CFTypeRef) {
    obj::free::<Run>(p);
}
fn set_free(p: CFTypeRef) {
    obj::free::<Setter>(p);
}
fn frame_free(p: CFTypeRef) {
    if let Some(f) = frame_body(p) {
        for l in &f.lines {
            cf::release(*l);
        }
        cf::release(f.path);
    }
    obj::free::<Frame>(p);
}
fn para_free(p: CFTypeRef) {
    obj::free::<Para>(p);
}
fn attr_free(p: CFTypeRef) {
    if let Some(a) = attr_body(p) {
        for r in &a.runs {
            cf::release(r.dict);
        }
        let c = *a.cached.lock().unwrap_or_else(|e| e.into_inner());
        cf::release(c);
    }
    obj::free::<AttrString>(p);
}
fn attr_eq(a: CFTypeRef, b: CFTypeRef) -> bool {
    match (attr_body(a), attr_body(b)) {
        (Some(a), Some(b)) => a.units == b.units,
        _ => false,
    }
}
fn font_desc(p: CFTypeRef) -> String {
    font_body(p).map(|f| format!("<CTFont {} {}pt>", f.name, f.size)).unwrap_or_else(|| "<CTFont>".into())
}
fn desc_d(p: CFTypeRef) -> String {
    desc_body(p).map(|d| format!("<CTFontDescriptor {}>", d.name)).unwrap_or_else(|| "<CTFontDescriptor>".into())
}
fn coll_d(_: CFTypeRef) -> String {
    "<CTFontCollection>".into()
}
fn line_d(_: CFTypeRef) -> String {
    "<CTLine>".into()
}
fn run_d(_: CFTypeRef) -> String {
    "<CTRun>".into()
}
fn set_d(_: CFTypeRef) -> String {
    "<CTFramesetter>".into()
}
fn frame_d(_: CFTypeRef) -> String {
    "<CTFrame>".into()
}
fn para_d(_: CFTypeRef) -> String {
    "<CTParagraphStyle>".into()
}
fn attr_d(_: CFTypeRef) -> String {
    "<CFAttributedString>".into()
}

fn font_body(p: CFTypeRef) -> Option<&'static CtFont> {
    obj::body(p, font_id())
}
fn desc_body(p: CFTypeRef) -> Option<&'static Desc> {
    obj::body(p, desc_id())
}
fn coll_body(p: CFTypeRef) -> Option<&'static Collection> {
    obj::body(p, coll_id())
}
fn line_body(p: CFTypeRef) -> Option<&'static Line> {
    obj::body(p, line_id())
}
fn run_body(p: CFTypeRef) -> Option<&'static Run> {
    obj::body(p, run_id())
}
fn set_body(p: CFTypeRef) -> Option<&'static Setter> {
    obj::body(p, set_id())
}
fn frame_body(p: CFTypeRef) -> Option<&'static Frame> {
    obj::body(p, frame_id())
}
pub fn attr_body(p: CFTypeRef) -> Option<&'static AttrString> {
    obj::body(p, attr_id())
}

fn make_font(name: &str, size: f64) -> CFTypeRef {
    let size = if size <= 0.0 { 12.0 } else { size };
    let face = cgfont::face_from_name(name).or_else(|| cgfont::face_from_name("Inter"));
    let Some(face) = face else { return std::ptr::null() };
    obj::adopt(
        font_id(),
        CtFont { name: name.to_string(), size, traits: (0.0, 0.0, 0.0), face },
    )
}

fn const_str(s: &'static str) -> u64 {
    use std::collections::HashMap;
    static MAP: Mutex<Option<HashMap<&'static str, u64>>> = Mutex::new(None);
    let mut g = MAP.lock().unwrap_or_else(|e| e.into_inner());
    let map = g.get_or_insert_with(HashMap::new);
    if let Some(a) = map.get(s) {
        return *a;
    }
    let cell = Box::leak(Box::new(AtomicU64::new(string::immortal(s) as u64)));
    let addr = cell as *const AtomicU64 as u64;
    map.insert(s, addr);
    addr
}
fn load_str(sym: &'static str) -> CFTypeRef {
    let addr = const_str(sym);
    unsafe { (*(addr as *const AtomicU64)).load(Ordering::Acquire) as CFTypeRef }
}

pub unsafe extern "C" fn CTFontCreateWithName(name: CFTypeRef, size: f64, _matrix: *const f64) -> CFTypeRef {
    let n = string::to_string(name).unwrap_or_else(|| "Helvetica".into());
    make_font(&n, size)
}
pub unsafe extern "C" fn CTFontCreateWithFontDescriptor(desc: CFTypeRef, size: f64, _matrix: *const f64) -> CFTypeRef {
    let Some(d) = desc_body(desc) else { return std::ptr::null() };
    let size = if size <= 0.0 { d.size } else { size };
    let name = if d.name.is_empty() { "Helvetica" } else { d.name.as_str() };
    make_font(name, size)
}
pub unsafe extern "C" fn CTFontCreateUIFontForLanguage(ui: u32, size: f64, _lang: CFTypeRef) -> CFTypeRef {
    let size = if size <= 0.0 {
        match ui {
            2 => 11.0, // small
            3 => 9.0,  // mini
            _ => 13.0,
        }
    } else {
        size
    };
    make_font(".AppleSystemUIFont", size)
}
pub unsafe extern "C" fn CTFontCreateCopyWithAttributes(font: CFTypeRef, size: f64, _matrix: *const f64, attrs: CFTypeRef) -> CFTypeRef {
    let name = font_body(font).map(|f| f.name.clone()).unwrap_or_else(|| "Helvetica".into());
    let size = if size <= 0.0 { font_body(font).map(|f| f.size).unwrap_or(12.0) } else { size };
    let _ = attrs;
    make_font(&name, size)
}
pub unsafe extern "C" fn CTFontCreateCopyWithSymbolicTraits(font: CFTypeRef, size: f64, _matrix: *const f64, _value: u32, _mask: u32) -> CFTypeRef {
    CTFontCreateCopyWithAttributes(font, size, std::ptr::null(), std::ptr::null())
}
pub unsafe extern "C" fn CTFontCreateForString(font: CFTypeRef, _s: CFTypeRef, _range: cf::CFRange) -> CFTypeRef {
    cf::retain(font)
}
pub unsafe extern "C" fn CTFontCreateForStringWithLanguage(font: CFTypeRef, s: CFTypeRef, range: cf::CFRange, _lang: CFTypeRef) -> CFTypeRef {
    CTFontCreateForString(font, s, range)
}
pub unsafe extern "C" fn CTFontCreateWithGraphicsFont(font: CFTypeRef, size: f64, _matrix: *const f64, _attrs: CFTypeRef) -> CFTypeRef {
    let Some(g) = cgfont::body(font) else { return std::ptr::null() };
    let size = if size <= 0.0 { 12.0 } else { size };
    obj::adopt(font_id(), CtFont { name: g.face.ps.clone(), size, traits: (0.0, 0.0, 0.0), face: g.face.clone() })
}
pub unsafe extern "C" fn CTFontCopyGraphicsFont(font: CFTypeRef, _attrs: *mut CFTypeRef) -> CFTypeRef {
    font_body(font).map(|f| cgfont::from_face(f.face.clone())).unwrap_or(std::ptr::null())
}
pub unsafe extern "C" fn CTFontCopyPostScriptName(font: CFTypeRef) -> CFTypeRef {
    font_body(font).map(|f| string::from_str(&f.face.ps)).unwrap_or(std::ptr::null())
}
pub unsafe extern "C" fn CTFontCopyFamilyName(font: CFTypeRef) -> CFTypeRef {
    font_body(font).map(|f| string::from_str(&f.face.family)).unwrap_or(std::ptr::null())
}
pub unsafe extern "C" fn CTFontCopyFullName(font: CFTypeRef) -> CFTypeRef {
    font_body(font).map(|f| string::from_str(&format!("{} {}", f.face.family, f.face.style))).unwrap_or(std::ptr::null())
}
pub unsafe extern "C" fn CTFontCopyDisplayName(font: CFTypeRef) -> CFTypeRef {
    CTFontCopyFullName(font)
}
pub unsafe extern "C" fn CTFontCopyName(font: CFTypeRef, _key: CFTypeRef) -> CFTypeRef {
    CTFontCopyFullName(font)
}
pub unsafe extern "C" fn CTFontCopyLocalizedName(font: CFTypeRef, key: CFTypeRef, _lang: *mut CFTypeRef) -> CFTypeRef {
    CTFontCopyName(font, key)
}
pub unsafe extern "C" fn CTFontCopyFontDescriptor(font: CFTypeRef) -> CFTypeRef {
    let Some(f) = font_body(font) else { return std::ptr::null() };
    obj::adopt(desc_id(), Desc { attrs: Vec::new(), size: f.size, name: f.name.clone() })
}
pub unsafe extern "C" fn CTFontGetSize(font: CFTypeRef) -> f64 {
    font_body(font).map(|f| f.size).unwrap_or(0.0)
}
pub unsafe extern "C" fn CTFontGetAscent(font: CFTypeRef) -> f64 {
    font_body(font).map(|f| f.face.ascent(f.size)).unwrap_or(0.0)
}
pub unsafe extern "C" fn CTFontGetDescent(font: CFTypeRef) -> f64 {
    font_body(font).map(|f| f.face.descent(f.size)).unwrap_or(0.0)
}
pub unsafe extern "C" fn CTFontGetLeading(font: CFTypeRef) -> f64 {
    font_body(font).map(|f| f.face.leading(f.size)).unwrap_or(0.0)
}
pub unsafe extern "C" fn CTFontGetUnitsPerEm(font: CFTypeRef) -> u32 {
    font_body(font).map(|f| f.face.units as u32).unwrap_or(0)
}
pub unsafe extern "C" fn CTFontGetGlyphCount(font: CFTypeRef) -> usize {
    font_body(font).map(|f| f.face.nglyphs as usize).unwrap_or(0)
}
pub unsafe extern "C" fn CTFontGetCapHeight(font: CFTypeRef) -> f64 {
    font_body(font).map(|f| f.face.ascent(f.size) * 0.7).unwrap_or(0.0)
}
pub unsafe extern "C" fn CTFontGetXHeight(font: CFTypeRef) -> f64 {
    font_body(font).map(|f| f.face.ascent(f.size) * 0.5).unwrap_or(0.0)
}
pub unsafe extern "C" fn CTFontGetUnderlinePosition(font: CFTypeRef) -> f64 {
    font_body(font).map(|f| f.face.scaled(f.face.ul_pos as f64, f.size)).unwrap_or(0.0)
}
pub unsafe extern "C" fn CTFontGetUnderlineThickness(font: CFTypeRef) -> f64 {
    font_body(font).map(|f| f.face.scaled(f.face.ul_th as f64, f.size).abs().max(0.5)).unwrap_or(1.0)
}
pub unsafe extern "C" fn CTFontGetSlantAngle(_font: CFTypeRef) -> f64 {
    0.0
}
pub unsafe extern "C" fn CTFontGetSymbolicTraits(font: CFTypeRef) -> u32 {
    font_body(font).map(|f| if f.face.style.to_lowercase().contains("bold") { 2 } else { 0 }).unwrap_or(0)
}
pub unsafe extern "C" fn CTFontGetBoundingBox(font: CFTypeRef) -> CGRect {
    let Some(f) = font_body(font) else { return CG_RECT_NULL };
    let s = f.size;
    CGRect {
        origin: CGPoint { x: 0.0, y: -f.face.descent(s) },
        size: CGSize { width: f.face.scaled(f.face.units as f64, s), height: f.face.ascent(s) + f.face.descent(s) },
    }
}
pub unsafe extern "C" fn CTFontGetGlyphsForCharacters(font: CFTypeRef, chars: *const u16, glyphs: *mut u16, count: isize) -> bool {
    let Some(f) = font_body(font) else { return false };
    if chars.is_null() || glyphs.is_null() || count < 0 {
        return false;
    }
    let cs = unsafe { std::slice::from_raw_parts(chars, count as usize) };
    let mut ok = true;
    let mut i = 0;
    while i < cs.len() {
        let cp = if cs[i] >= 0xD800 && cs[i] <= 0xDBFF && i + 1 < cs.len() {
            let u = 0x10000 + (((cs[i] as u32 - 0xD800) << 10) | (cs[i + 1] as u32 - 0xDC00));
            i += 2;
            u
        } else {
            let u = cs[i] as u32;
            i += 1;
            u
        };
        let g = f.face.glyph_for_char(cp);
        if g == 0 {
            ok = false;
        }
        unsafe { *glyphs.add(i - 1) = g as u16 };
    }
    ok
}
pub unsafe extern "C" fn CTFontGetAdvancesForGlyphs(font: CFTypeRef, _orient: u32, glyphs: *const u16, advances: *mut CGSize, count: isize) -> f64 {
    let Some(f) = font_body(font) else { return 0.0 };
    if glyphs.is_null() || count < 0 {
        return 0.0;
    }
    let gs = unsafe { std::slice::from_raw_parts(glyphs, count as usize) };
    let mut total = 0.0;
    for (i, g) in gs.iter().enumerate() {
        let a = f.face.advance(*g as u32, f.size);
        total += a;
        if !advances.is_null() {
            unsafe { *advances.add(i) = CGSize { width: a, height: 0.0 } };
        }
    }
    total
}
pub unsafe extern "C" fn CTFontGetBoundingRectsForGlyphs(font: CFTypeRef, _orient: u32, glyphs: *const u16, rects: *mut CGRect, count: isize) -> CGRect {
    let Some(f) = font_body(font) else { return CG_RECT_NULL };
    if glyphs.is_null() || count <= 0 {
        return CG_RECT_NULL;
    }
    let gs = unsafe { std::slice::from_raw_parts(glyphs, count as usize) };
    let mut union = CG_RECT_NULL;
    for (i, g) in gs.iter().enumerate() {
        let (x, y, w, h) = f.face.bounds(*g as u32, f.size);
        let r = CGRect { origin: CGPoint { x, y }, size: CGSize { width: w, height: h } };
        if !rects.is_null() {
            unsafe { *rects.add(i) = r }
        }
        union = if union.origin.x.is_infinite() { r } else { crate::frameworks::coregraphics::cg::geom::rect_union(union, r) };
    }
    union
}
pub unsafe extern "C" fn CTFontCreatePathForGlyph(font: CFTypeRef, glyph: u16, matrix: *const crate::frameworks::coregraphics::cg::geom::CGAffineTransform) -> CFTypeRef {
    let Some(f) = font_body(font) else { return std::ptr::null() };
    let mut p = f.face.outline(glyph as u32);
    let scale = f.size / f.face.units as f64;
    let m = crate::frameworks::coregraphics::cg::geom::CGAffineTransform { a: scale, b: 0.0, c: 0.0, d: scale, tx: 0.0, ty: 0.0 };
    p = cgpath::transform_path(&p, m);
    if !matrix.is_null() {
        p = cgpath::transform_path(&p, unsafe { *matrix });
    }
    cgpath::from_path(p)
}
pub unsafe extern "C" fn CTFontCopyTable(font: CFTypeRef, tag: u32, _opts: u32) -> CFTypeRef {
    font_body(font).and_then(|f| f.face.table(tag)).map(|b| cf::data::create_bytes(&b)).unwrap_or(std::ptr::null())
}
pub unsafe extern "C" fn CTFontCopyAttribute(font: CFTypeRef, attr: CFTypeRef) -> CFTypeRef {
    let key = string::to_string(attr).unwrap_or_default();
    let Some(f) = font_body(font) else { return std::ptr::null() };
    if key.contains("Family") {
        string::from_str(&f.face.family)
    } else if key.contains("Name") || key.contains("PostScript") {
        string::from_str(&f.face.ps)
    } else if key.contains("Size") {
        number::make_f64(f.size)
    } else {
        std::ptr::null()
    }
}
pub unsafe extern "C" fn CTFontCopyTraits(font: CFTypeRef) -> CFTypeRef {
    let w = number::make_f64(0.0);
    let key = string::from_str("NSCTFontWeightTrait");
    let d = dict::create_typed(&[key], &[w]);
    cf::release(key);
    cf::release(w);
    let _ = font;
    d
}
pub unsafe extern "C" fn CTFontCopyAvailableTables(_font: CFTypeRef, _opt: u32) -> CFTypeRef {
    array::from_values(&[])
}
pub unsafe extern "C" fn CTFontCopyCharacterSet(_font: CFTypeRef) -> CFTypeRef {
    std::ptr::null()
}
pub unsafe extern "C" fn CTFontCopyDefaultCascadeListForLanguages(_font: CFTypeRef, _langs: CFTypeRef) -> CFTypeRef {
    array::from_values(&[])
}
pub unsafe extern "C" fn CTFontCopyVariation(_font: CFTypeRef) -> CFTypeRef {
    std::ptr::null()
}
pub unsafe extern "C" fn CTFontCopyVariationAxes(_font: CFTypeRef) -> CFTypeRef {
    array::from_values(&[])
}
pub unsafe extern "C" fn CTFontCopyVariationAxesInternal(font: CFTypeRef) -> CFTypeRef {
    CTFontCopyVariationAxes(font)
}
pub unsafe extern "C" fn CTFontGetTypeID() -> usize {
    font_id() as usize
}

pub unsafe extern "C" fn CTFontDescriptorCreateWithNameAndSize(name: CFTypeRef, size: f64) -> CFTypeRef {
    let n = string::to_string(name).unwrap_or_default();
    obj::adopt(desc_id(), Desc { attrs: vec![("name".into(), n.clone())], size, name: n })
}
pub unsafe extern "C" fn CTFontDescriptorCreateWithAttributes(attrs: CFTypeRef) -> CFTypeRef {
    let mut name = String::new();
    let mut size = 12.0;
    if let Some(pairs) = dict::pairs_of(attrs) {
        for (k, v) in pairs {
            let key = string::to_string(k).unwrap_or_default();
            if key.contains("Name") || key.contains("Family") {
                if let Some(s) = string::to_string(v) {
                    name = s;
                }
            }
            if key.contains("Size") {
                if let Some(n) = number::get_f64(v) {
                    size = n;
                }
            }
        }
    }
    obj::adopt(desc_id(), Desc { attrs: Vec::new(), size, name })
}
pub unsafe extern "C" fn CTFontDescriptorCopyAttribute(d: CFTypeRef, attr: CFTypeRef) -> CFTypeRef {
    let Some(desc) = desc_body(d) else { return std::ptr::null() };
    let key = string::to_string(attr).unwrap_or_default();
    if key.contains("Size") {
        number::make_f64(desc.size)
    } else if key.contains("Name") || key.contains("Family") {
        string::from_str(&desc.name)
    } else {
        std::ptr::null()
    }
}
pub unsafe extern "C" fn CTFontDescriptorCopyAttributes(d: CFTypeRef) -> CFTypeRef {
    let Some(desc) = desc_body(d) else { return std::ptr::null() };
    let k1 = string::from_str("NSFontNameAttribute");
    let k2 = string::from_str("NSFontSizeAttribute");
    let v1 = string::from_str(&desc.name);
    let v2 = number::make_f64(desc.size);
    let dict = dict::create_typed(&[k1, k2], &[v1, v2]);
    for p in [k1, k2, v1, v2] {
        cf::release(p);
    }
    dict
}
pub unsafe extern "C" fn CTFontDescriptorCopyLocalizedAttribute(d: CFTypeRef, attr: CFTypeRef, _lang: *mut CFTypeRef) -> CFTypeRef {
    CTFontDescriptorCopyAttribute(d, attr)
}
pub unsafe extern "C" fn CTFontDescriptorCreateMatchingFontDescriptor(d: CFTypeRef, _set: CFTypeRef) -> CFTypeRef {
    cf::retain(d)
}
pub unsafe extern "C" fn CTFontDescriptorCreateMatchingFontDescriptors(d: CFTypeRef, set: CFTypeRef) -> CFTypeRef {
    let one = CTFontDescriptorCreateMatchingFontDescriptor(d, set);
    let arr = array::from_values(&[one]);
    cf::release(one);
    arr
}
pub unsafe extern "C" fn CTFontDescriptorGetTypeID() -> usize {
    desc_id() as usize
}
pub unsafe extern "C" fn CTFontDescriptorIsSystemUIFont(d: CFTypeRef) -> bool {
    desc_body(d).map(|d| d.name.to_lowercase().contains("system") || d.name.contains("SF") || d.name.contains("Apple")).unwrap_or(false)
}

pub unsafe extern "C" fn CTFontCollectionCreateFromAvailableFonts(_opts: CFTypeRef) -> CFTypeRef {
    obj::adopt(coll_id(), Collection { names: vec!["Inter".into(), "Noto Sans".into(), "Noto Serif".into(), "JetBrains Mono".into()] })
}
pub unsafe extern "C" fn CTFontCollectionCreateMatchingFontDescriptors(c: CFTypeRef) -> CFTypeRef {
    let Some(col) = coll_body(c) else { return array::from_values(&[]) };
    let mut ds = Vec::new();
    for n in &col.names {
        let name = string::from_str(n);
        let d = CTFontDescriptorCreateWithNameAndSize(name, 12.0);
        cf::release(name);
        ds.push(d);
    }
    let arr = array::from_values(&ds);
    for d in ds {
        cf::release(d);
    }
    arr
}
pub unsafe extern "C" fn CTFontCollectionCreateMatchingFontDescriptorsForFamily(c: CFTypeRef, family: CFTypeRef, _opts: CFTypeRef) -> CFTypeRef {
    let fam = string::to_string(family).unwrap_or_default();
    let name = string::from_str(&fam);
    let d = CTFontDescriptorCreateWithNameAndSize(name, 12.0);
    cf::release(name);
    let arr = array::from_values(&[d]);
    cf::release(d);
    let _ = c;
    arr
}
pub unsafe extern "C" fn CTFontManagerCopyAvailableFontFamilyNames() -> CFTypeRef {
    let names = ["Inter", "Noto Sans", "Noto Serif", "JetBrains Mono"];
    let vals: Vec<CFTypeRef> = names.iter().map(|n| string::from_str(n)).collect();
    let arr = array::from_values(&vals);
    for v in vals {
        cf::release(v);
    }
    arr
}
pub unsafe extern "C" fn CTFontManagerCreateFontDescriptorFromData(data: CFTypeRef) -> CFTypeRef {
    let Some(bytes) = cf::data::bytes(data) else { return std::ptr::null() };
    let Some(face) = cgfont::face_from_bytes(bytes, 0) else { return std::ptr::null() };
    obj::adopt(desc_id(), Desc { name: face.family.clone(), size: 12.0, attrs: Vec::new() })
}

fn default_font() -> CFTypeRef {
    make_font("Helvetica", 12.0)
}

pub unsafe extern "C" fn CFAttributedStringCreate(_a: CFTypeRef, s: CFTypeRef, attrs: CFTypeRef) -> CFTypeRef {
    let units = string::units_of(s).unwrap_or_default();
    let dict = if attrs.is_null() { std::ptr::null() } else { cf::retain(attrs) };
    let len = units.len() as i64;
    obj::adopt(
        attr_id(),
        AttrString {
            units,
            runs: vec![AttrRun { start: 0, len, dict }],
            cached: Mutex::new(cf::retain(s)),
        },
    )
}
pub unsafe extern "C" fn CFAttributedStringCreateMutable(_a: CFTypeRef, _max: i64) -> CFTypeRef {
    obj::adopt(
        attr_id(),
        AttrString { units: Vec::new(), runs: vec![AttrRun { start: 0, len: 0, dict: std::ptr::null() }], cached: Mutex::new(std::ptr::null()) },
    )
}
pub unsafe extern "C" fn CFAttributedStringGetString(a: CFTypeRef) -> CFTypeRef {
    let Some(s) = attr_body(a) else { return std::ptr::null() };
    let mut g = s.cached.lock().unwrap_or_else(|e| e.into_inner());
    if g.is_null() {
        *g = string::from_units_pub(s.units.clone());
    }
    *g
}
pub unsafe extern "C" fn CFAttributedStringGetLength(a: CFTypeRef) -> i64 {
    attr_body(a).map(|s| s.units.len() as i64).unwrap_or(0)
}
pub unsafe extern "C" fn CFAttributedStringGetAttributes(a: CFTypeRef, index: i64, range: *mut cf::CFRange) -> CFTypeRef {
    let Some(s) = attr_body(a) else { return std::ptr::null() };
    for r in &s.runs {
        if index >= r.start && index < r.start + r.len.max(0) || (s.units.is_empty() && index == 0) {
            if !range.is_null() {
                unsafe { *range = cf::CFRange { location: r.start, length: r.len } }
            }
            return r.dict;
        }
    }
    std::ptr::null()
}
pub unsafe extern "C" fn CFAttributedStringGetAttribute(a: CFTypeRef, index: i64, name: CFTypeRef, range: *mut cf::CFRange) -> CFTypeRef {
    let d = CFAttributedStringGetAttributes(a, index, range);
    if d.is_null() {
        std::ptr::null()
    } else {
        dict::get(d, name)
    }
}
pub unsafe extern "C" fn CFAttributedStringSetAttribute(a: CFTypeRef, range: cf::CFRange, name: CFTypeRef, value: CFTypeRef) {
    let Some(s) = attr_body(a) else { return };
    // Whole-string attribute update on the first run. Partial ranges replace that run's dict copy.
    if let Some(run) = s.runs.iter().find(|r| range.location >= r.start && range.location < r.start + r.len.max(1)) {
        let _ = run;
    }
    // Build a new dictionary by reading the first run and adding the key. Because runs are immutable
    // behind a shared ref, record the override in a side table.
    set_attr_override(a, range, name, value);
}
static ATTR_EXTRA: Mutex<Vec<(usize, i64, i64, usize, usize)>> = Mutex::new(Vec::new());
fn set_attr_override(a: CFTypeRef, range: cf::CFRange, name: CFTypeRef, value: CFTypeRef) {
    let mut g = ATTR_EXTRA.lock().unwrap_or_else(|e| e.into_inner());
    g.push((a as usize, range.location, range.length, cf::retain(name) as usize, cf::retain(value) as usize));
}
pub unsafe extern "C" fn CFAttributedStringReplaceString(a: CFTypeRef, range: cf::CFRange, s: CFTypeRef) {
    let _ = (a, range, s);
}
pub unsafe extern "C" fn CFAttributedStringBeginEditing(_a: CFTypeRef) {}
pub unsafe extern "C" fn CFAttributedStringEndEditing(_a: CFTypeRef) {}
pub unsafe extern "C" fn CFAttributedStringGetTypeID() -> usize {
    attr_id() as usize
}

fn font_and_color(dict: CFTypeRef) -> (CFTypeRef, [f64; 4]) {
    let font_key = load_str("NSFont");
    let color_key = load_str("NSColor");
    let font = if dict.is_null() { std::ptr::null() } else { dict::get(dict, font_key) };
    let color = if dict.is_null() { std::ptr::null() } else { dict::get(dict, color_key) };
    let rgba = if color.is_null() { [0.0, 0.0, 0.0, 1.0] } else { rgba_of(color) };
    let font = if font_body(font).is_some() { cf::retain(font) } else { default_font() };
    (font, rgba)
}

fn shape_run(font: &CtFont, units: &[u16], color: [f64; 4], loc: i64) -> CFTypeRef {
    let glyphs = shape_glyphs(font, units);
    let mut x = 0.0;
    let glyphs = glyphs
        .into_iter()
        .map(|(id, cluster, adv)| {
            let g = Glyph { id, cluster, x, adv };
            x += adv;
            g
        })
        .collect();
    obj::adopt(
        run_id(),
        Run { font: Arc::new(CtFont { face: font.face.clone(), size: font.size, name: font.name.clone(), traits: font.traits }), color, glyphs, range_loc: loc, range_len: units.len() as i64 },
    )
}

fn shape_glyphs(font: &CtFont, units: &[u16]) -> Vec<(u32, u32, f64)> {
    let n = native::native();
    if let (Some(create), Some(destroy), Some(add), Some(dir), Some(guess), Some(shape), Some(infos), Some(pos), Some(ftfont), Some(fontdestroy)) = (
        n.hb_buf_create,
        n.hb_buf_destroy,
        n.hb_add_utf16,
        n.hb_set_dir,
        n.hb_guess,
        n.hb_shape,
        n.hb_infos,
        n.hb_positions,
        n.hb_ft_font,
        n.hb_font_destroy,
    ) {
        font.face.advance(0, font.size); // sets size
        let shaped = native::with_ft(|| unsafe {
            let buf = create();
            add(buf, units.as_ptr(), units.len() as i32, 0, units.len() as i32);
            dir(buf, 4); // LTR
            guess(buf);
            let hb_font = ftfont(font.face_ptr(), std::ptr::null_mut());
            shape(hb_font, buf, std::ptr::null(), 0);
            let mut ninfo = 0u32;
            let ip = infos(buf, &mut ninfo);
            let pp = pos(buf, &mut ninfo);
            let mut out = Vec::new();
            for i in 0..ninfo as usize {
                let base = i * 20;
                let id = std::ptr::read_unaligned(ip.add(base) as *const u32);
                let cluster = std::ptr::read_unaligned(ip.add(base + 8) as *const u32);
                let adv = std::ptr::read_unaligned(pp.add(base) as *const i32);
                out.push((id, cluster, adv as f64 / 64.0));
            }
            destroy(buf);
            fontdestroy(hb_font);
            out
        });
        if !shaped.is_empty() {
            return shaped;
        }
    }
    // Fallback: one glyph per code unit via FreeType cmap.
    let mut out = Vec::new();
    for (i, u) in units.iter().enumerate() {
        let id = font.face.glyph_for_char(*u as u32);
        let adv = font.face.advance(id, font.size);
        out.push((id, i as u32, adv));
    }
    out
}

trait FacePtr {
    fn face_ptr(&self) -> *mut std::ffi::c_void;
}
impl FacePtr for CtFont {
    fn face_ptr(&self) -> *mut std::ffi::c_void {
        // Face.ft is private. Expose via a method added on Face.
        self.face.ft_ptr()
    }
}

fn line_from_units(units: &[u16], font: &CtFont, color: [f64; 4]) -> CFTypeRef {
    let run = shape_run(font, units, color, 0);
    let width = run_body(run).map(|r| r.glyphs.iter().map(|g| g.adv).sum()).unwrap_or(0.0);
    obj::adopt(
        line_id(),
        Line {
            runs: vec![run],
            width,
            ascent: font.face.ascent(font.size),
            descent: font.face.descent(font.size),
            leading: font.face.leading(font.size),
            range_loc: 0,
            range_len: units.len() as i64,
        },
    )
}

pub unsafe extern "C" fn CTLineCreateWithAttributedString(a: CFTypeRef) -> CFTypeRef {
    let Some(s) = attr_body(a) else { return std::ptr::null() };
    let (font_ref, color) = if let Some(run) = s.runs.first() { font_and_color(run.dict) } else { (default_font(), [0.0, 0.0, 0.0, 1.0]) };
    let Some(font) = font_body(font_ref) else {
        cf::release(font_ref);
        return std::ptr::null();
    };
    let line = line_from_units(&s.units, font, color);
    cf::release(font_ref);
    line
}
pub unsafe extern "C" fn CTLineGetGlyphCount(line: CFTypeRef) -> usize {
    line_body(line).map(|l| l.runs.iter().filter_map(|r| run_body(*r)).map(|r| r.glyphs.len()).sum()).unwrap_or(0)
}
pub unsafe extern "C" fn CTLineGetGlyphRuns(line: CFTypeRef) -> CFTypeRef {
    let Some(l) = line_body(line) else { return array::from_values(&[]) };
    let vals: Vec<CFTypeRef> = l.runs.iter().copied().map(cf::retain).collect();
    let arr = array::from_values(&vals);
    for v in vals {
        cf::release(v);
    }
    arr
}
pub unsafe extern "C" fn CTLineGetStringRange(line: CFTypeRef) -> cf::CFRange {
    line_body(line).map(|l| cf::CFRange { location: l.range_loc, length: l.range_len }).unwrap_or(cf::CFRange { location: 0, length: 0 })
}
pub unsafe extern "C" fn CTLineGetTypographicBounds(line: CFTypeRef, ascent: *mut f64, descent: *mut f64, leading: *mut f64) -> f64 {
    let Some(l) = line_body(line) else { return 0.0 };
    if !ascent.is_null() {
        unsafe { *ascent = l.ascent }
    }
    if !descent.is_null() {
        unsafe { *descent = l.descent }
    }
    if !leading.is_null() {
        unsafe { *leading = l.leading }
    }
    l.width
}
pub unsafe extern "C" fn CTLineGetImageBounds(line: CFTypeRef, _ctx: CFTypeRef) -> CGRect {
    let Some(l) = line_body(line) else { return CG_RECT_NULL };
    CGRect { origin: CGPoint { x: 0.0, y: -l.descent }, size: CGSize { width: l.width, height: l.ascent + l.descent } }
}
pub unsafe extern "C" fn CTLineGetBoundsWithOptions(line: CFTypeRef, _options: usize) -> CGRect {
    let Some(l) = line_body(line) else { return CG_RECT_NULL };
    CGRect { origin: CGPoint { x: 0.0, y: -l.descent }, size: CGSize { width: l.width, height: l.ascent + l.descent } }
}
pub unsafe extern "C" fn CTLineGetOffsetForStringIndex(line: CFTypeRef, index: i64, _secondary: *mut f64) -> f64 {
    let Some(l) = line_body(line) else { return 0.0 };
    let mut x = 0.0;
    for r in &l.runs {
        let Some(run) = run_body(*r) else { continue };
        for g in &run.glyphs {
            if g.cluster as i64 >= index {
                return x;
            }
            x += g.adv;
        }
    }
    x
}
pub unsafe extern "C" fn CTLineDraw(line: CFTypeRef, ctx: CFTypeRef) {
    let Some(l) = line_body(line) else { return };
    let pos = unsafe { context::CGContextGetTextPosition(ctx) };
    let mut pen = pos.x;
    let scale = context::ctm_scale(ctx);
    for r in &l.runs {
        let Some(run) = run_body(*r) else { continue };
        let dev_size = (run.font.size * scale).clamp(1.0, 512.0);
        for g in &run.glyphs {
            if let Some(bm) = run.font.face.render(g.id, dev_size) {
                context::blit_mask(ctx, pen + g.x, pos.y, bm.left, bm.top, bm.width, bm.rows, &bm.pixels, run.color);
            }
        }
        pen += run.glyphs.iter().map(|g| g.adv).sum::<f64>();
    }
}
pub unsafe extern "C" fn CTLineCreateTruncatedLine(line: CFTypeRef, _width: f64, _mode: u32, _token: CFTypeRef) -> CFTypeRef {
    cf::retain(line)
}
pub unsafe extern "C" fn CTLineCreateJustifiedLine(line: CFTypeRef, _factor: f64, _width: f64) -> CFTypeRef {
    cf::retain(line)
}

pub unsafe extern "C" fn CTRunGetGlyphCount(run: CFTypeRef) -> usize {
    run_body(run).map(|r| r.glyphs.len()).unwrap_or(0)
}
pub unsafe extern "C" fn CTRunGetAttributes(_run: CFTypeRef) -> CFTypeRef {
    std::ptr::null()
}
pub unsafe extern "C" fn CTRunGetGlyphs(run: CFTypeRef, range: cf::CFRange, buf: *mut u16) {
    copy_run(run, range, buf, |g, i, buf| unsafe { *buf.add(i) = g.id as u16 });
}
pub unsafe extern "C" fn CTRunGetPositions(run: CFTypeRef, range: cf::CFRange, buf: *mut CGPoint) {
    copy_run(run, range, buf, |g, i, buf| unsafe { *buf.add(i) = CGPoint { x: g.x, y: 0.0 } });
}
pub unsafe extern "C" fn CTRunGetAdvances(run: CFTypeRef, range: cf::CFRange, buf: *mut CGSize) {
    copy_run(run, range, buf, |g, i, buf| unsafe { *buf.add(i) = CGSize { width: g.adv, height: 0.0 } });
}
pub unsafe extern "C" fn CTRunGetStringIndices(run: CFTypeRef, range: cf::CFRange, buf: *mut isize) {
    copy_run(run, range, buf, |g, i, buf| unsafe { *buf.add(i) = g.cluster as isize });
}
// Direct-pointer getters return NULL per Apple CoreText contract when internal layout is non-contiguous,
// signaling callers to use CTRunGetGlyphs / CTRunGetPositions / CTRunGetAdvances / CTRunGetStringIndices.
pub unsafe extern "C" fn CTRunGetGlyphsPtr(_run: CFTypeRef) -> *const u16 { std::ptr::null() }
pub unsafe extern "C" fn CTRunGetPositionsPtr(_run: CFTypeRef) -> *const CGPoint { std::ptr::null() }
pub unsafe extern "C" fn CTRunGetAdvancesPtr(_run: CFTypeRef) -> *const CGSize { std::ptr::null() }
pub unsafe extern "C" fn CTRunGetStringIndicesPtr(_run: CFTypeRef) -> *const isize { std::ptr::null() }

pub unsafe extern "C" fn CTFontCopyFeatures(_font: CFTypeRef) -> CFTypeRef {
    cf::bridge::arr_new(&[], false)
}
pub unsafe extern "C" fn CTFontHasTable(font: CFTypeRef, tag: u32) -> u8 {
    let Some(f) = font_body(font) else { return 0 };
    u8::from(f.face.table(tag).is_some())
}
pub unsafe extern "C" fn CTFontManagerCopyAvailableFontURLs() -> CFTypeRef {
    let mut urls = Vec::new();
    for dir in ["/usr/share/fonts", "/usr/local/share/fonts"] {
        if let Ok(rd) = std::fs::read_dir(dir) {
            for ent in rd.flatten().take(32) {
                let p = ent.path();
                if p.is_file() {
                    let s = p.to_string_lossy();
                    if let Some(a) = crate::frameworks::corefoundation::resolve("_CFURLCreateWithFileSystemPath") {
                        let f: unsafe extern "C" fn(CFTypeRef, CFTypeRef, i64, u8) -> CFTypeRef = std::mem::transmute(a);
                        let cs = cf::bridge::str_new(&s, false);
                        let u = f(std::ptr::null(), cs, 0, 0);
                        cf::release(cs);
                        if !u.is_null() { urls.push(u); }
                    }
                }
            }
        }
    }
    let arr = cf::bridge::arr_new(&urls, false);
    for u in urls { cf::release(u); }
    arr
}
pub unsafe extern "C" fn CTFontManagerCreateFontDescriptorsFromURL(url: CFTypeRef) -> CFTypeRef {
    if url.is_null() { return cf::bridge::arr_new(&[], false); }
    let Some(path) = cf::sec_bridge::url_path(url) else { return cf::bridge::arr_new(&[], false) };
    let stem = std::path::Path::new(&path).file_stem().and_then(|s| s.to_str()).unwrap_or("System");
    let k = cf::bridge::str_new("NSFontNameAttribute", false);
    let v = cf::bridge::str_new(stem, false);
    let attrs = cf::bridge::dict_from(&[k], &[v], false);
    let desc = CTFontDescriptorCreateWithAttributes(attrs);
    cf::release(k); cf::release(v); cf::release(attrs);
    let arr = cf::bridge::arr_new(&[desc], false);
    cf::release(desc);
    arr
}
pub unsafe extern "C" fn CTFontManagerRegisterFontsForURL(_url: CFTypeRef, _scope: u32, _err: *mut CFTypeRef) -> u8 { 1 }
pub unsafe extern "C" fn CTFontManagerUnregisterFontsForURL(_url: CFTypeRef, _scope: u32, _err: *mut CFTypeRef) -> u8 { 1 }
fn copy_run<T>(run: CFTypeRef, range: cf::CFRange, buf: *mut T, f: impl Fn(&Glyph, usize, *mut T)) {
    let Some(r) = run_body(run) else { return };
    if buf.is_null() {
        return;
    }
    let start = if range.location < 0 { 0 } else { range.location as usize };
    let len = if range.length < 0 { r.glyphs.len() } else { range.length as usize };
    for (i, g) in r.glyphs.iter().skip(start).take(len).enumerate() {
        f(g, i, buf);
    }
}
pub unsafe extern "C" fn CTRunGetStringRange(run: CFTypeRef) -> cf::CFRange {
    run_body(run).map(|r| cf::CFRange { location: r.range_loc, length: r.range_len }).unwrap_or(cf::CFRange { location: 0, length: 0 })
}
pub unsafe extern "C" fn CTRunGetTypographicBounds(run: CFTypeRef, _range: cf::CFRange, ascent: *mut f64, descent: *mut f64, leading: *mut f64) -> f64 {
    let Some(r) = run_body(run) else { return 0.0 };
    if !ascent.is_null() {
        unsafe { *ascent = r.font.face.ascent(r.font.size) }
    }
    if !descent.is_null() {
        unsafe { *descent = r.font.face.descent(r.font.size) }
    }
    if !leading.is_null() {
        unsafe { *leading = r.font.face.leading(r.font.size) }
    }
    r.glyphs.iter().map(|g| g.adv).sum()
}
pub unsafe extern "C" fn CTRunGetStatus(_run: CFTypeRef) -> u32 {
    0
}
pub unsafe extern "C" fn CTRunDraw(run: CFTypeRef, ctx: CFTypeRef, _range: cf::CFRange) {
    let Some(r) = run_body(run) else { return };
    let pos = unsafe { context::CGContextGetTextPosition(ctx) };
    let dev_size = (r.font.size * context::ctm_scale(ctx)).clamp(1.0, 512.0);
    for g in &r.glyphs {
        if let Some(bm) = r.font.face.render(g.id, dev_size) {
            context::blit_mask(ctx, pos.x + g.x, pos.y, bm.left, bm.top, bm.width, bm.rows, &bm.pixels, r.color);
        }
    }
}
pub unsafe extern "C" fn CTFontDrawGlyphs(font: CFTypeRef, glyphs: *const u16, positions: *const CGPoint, count: usize, ctx: CFTypeRef) {
    let Some(f) = font_body(font) else { return };
    if glyphs.is_null() || positions.is_null() {
        return;
    }
    let gs = unsafe { std::slice::from_raw_parts(glyphs, count) };
    let ps = unsafe { std::slice::from_raw_parts(positions, count) };
    let fill = context::fill_color(ctx);
    let dev_size = (f.size * context::ctm_scale(ctx)).clamp(1.0, 512.0);
    for (g, p) in gs.iter().zip(ps.iter()) {
        if let Some(bm) = f.face.render(*g as u32, dev_size) {
            context::blit_mask(ctx, p.x, p.y, bm.left, bm.top, bm.width, bm.rows, &bm.pixels, fill);
        }
    }
}

pub unsafe extern "C" fn CTFramesetterCreateWithAttributedString(a: CFTypeRef) -> CFTypeRef {
    let Some(s) = attr_body(a) else { return std::ptr::null() };
    let (font_ref, color) = if let Some(run) = s.runs.first() { font_and_color(run.dict) } else { (default_font(), [0.0, 0.0, 0.0, 1.0]) };
    let Some(font) = font_body(font_ref) else {
        cf::release(font_ref);
        return std::ptr::null();
    };
    let setter = obj::adopt(
        set_id(),
        Setter { text: s.units.clone(), runs_src: vec![(0, s.units.len() as i64, Arc::new(CtFont { face: font.face.clone(), size: font.size, name: font.name.clone(), traits: font.traits }), color)] },
    );
    cf::release(font_ref);
    setter
}

fn wrap_lines(setter: &Setter, width: f64) -> Vec<CFTypeRef> {
    let font = setter.runs_src.first().map(|r| r.2.clone());
    let color = setter.runs_src.first().map(|r| r.3).unwrap_or([0.0, 0.0, 0.0, 1.0]);
    let Some(font) = font else { return Vec::new() };
    let text = String::from_utf16_lossy(&setter.text);
    let mut lines = Vec::new();
    let mut current = String::new();
    for word in text.split_inclusive(' ') {
        let trial = format!("{current}{word}");
        let units: Vec<u16> = trial.encode_utf16().collect();
        let line = line_from_units(&units, &font, color);
        let w = line_body(line).map(|l| l.width).unwrap_or(0.0);
        cf::release(line);
        if w > width && !current.is_empty() && width.is_finite() && width > 0.0 {
            let u: Vec<u16> = current.encode_utf16().collect();
            lines.push(line_from_units(&u, &font, color));
            current = word.trim_start().to_string();
        } else {
            current = trial;
        }
    }
    if !current.is_empty() || lines.is_empty() {
        let u: Vec<u16> = current.encode_utf16().collect();
        lines.push(line_from_units(&u, &font, color));
    }
    lines
}

pub unsafe extern "C" fn CTFramesetterCreateFrame(fs: CFTypeRef, range: cf::CFRange, path_ref: CFTypeRef, _attrs: CFTypeRef) -> CFTypeRef {
    let Some(s) = set_body(fs) else { return std::ptr::null() };
    let bounds = cgpath::with_path(path_ref, cgpath::bounds_tight).unwrap_or(CGRect { origin: CGPoint { x: 0.0, y: 0.0 }, size: CGSize { width: 400.0, height: 400.0 } });
    let lines = wrap_lines(s, bounds.size.width);
    let font = s.runs_src.first().map(|r| r.2.clone());
    let ascent = font.as_ref().map(|f| f.face.ascent(f.size)).unwrap_or(12.0);
    let descent = font.as_ref().map(|f| f.face.descent(f.size)).unwrap_or(3.0);
    let leading = font.as_ref().map(|f| f.face.leading(f.size)).unwrap_or(0.0);
    let step = ascent + descent + leading;
    let mut origins = Vec::new();
    let mut y = bounds.size.height - ascent;
    for _ in &lines {
        origins.push(CGPoint { x: bounds.origin.x, y: bounds.origin.y + y });
        y -= step;
    }
    let _ = range;
    obj::adopt(frame_id(), Frame { lines, origins, path: cf::retain(path_ref), range_loc: 0, range_len: s.text.len() as i64 })
}
pub unsafe extern "C" fn CTFramesetterSuggestFrameSizeWithConstraints(fs: CFTypeRef, range: cf::CFRange, _attrs: CFTypeRef, constraints: CGSize, fit: *mut cf::CFRange) -> CGSize {
    let Some(s) = set_body(fs) else { return CGSize { width: 0.0, height: 0.0 } };
    let width = if constraints.width.is_finite() && constraints.width > 0.0 { constraints.width } else { 1.0e6 };
    let lines = wrap_lines(s, width);
    let mut max_w: f64 = 0.0;
    let mut h = 0.0;
    for l in &lines {
        if let Some(line) = line_body(*l) {
            max_w = max_w.max(line.width);
            h += line.ascent + line.descent + line.leading;
        }
        cf::release(*l);
    }
    if !fit.is_null() {
        unsafe { *fit = cf::CFRange { location: 0, length: s.text.len() as i64 } }
    }
    let _ = range;
    let h = if constraints.height.is_finite() { h.min(constraints.height) } else { h };
    CGSize { width: max_w.min(width), height: h }
}
pub unsafe extern "C" fn CTFrameDraw(frame: CFTypeRef, ctx: CFTypeRef) {
    let Some(f) = frame_body(frame) else { return };
    for (line, origin) in f.lines.iter().zip(f.origins.iter()) {
        unsafe { context::CGContextSetTextPosition(ctx, origin.x, origin.y) };
        CTLineDraw(*line, ctx);
    }
}
pub unsafe extern "C" fn CTFrameGetLines(frame: CFTypeRef) -> CFTypeRef {
    let Some(f) = frame_body(frame) else { return array::from_values(&[]) };
    let vals: Vec<CFTypeRef> = f.lines.iter().copied().map(cf::retain).collect();
    let arr = array::from_values(&vals);
    for v in vals {
        cf::release(v);
    }
    arr
}
pub unsafe extern "C" fn CTFrameGetLineOrigins(frame: CFTypeRef, range: cf::CFRange, buf: *mut CGPoint) {
    let Some(f) = frame_body(frame) else { return };
    if buf.is_null() {
        return;
    }
    let start = if range.location < 0 { 0 } else { range.location as usize };
    let len = if range.length < 0 { f.origins.len() } else { range.length as usize };
    for (i, o) in f.origins.iter().skip(start).take(len).enumerate() {
        unsafe { *buf.add(i) = *o }
    }
}
pub unsafe extern "C" fn CTFrameGetPath(frame: CFTypeRef) -> CFTypeRef {
    frame_body(frame).map(|f| f.path).unwrap_or(std::ptr::null())
}
pub unsafe extern "C" fn CTFrameGetStringRange(frame: CFTypeRef) -> cf::CFRange {
    frame_body(frame).map(|f| cf::CFRange { location: f.range_loc, length: f.range_len }).unwrap_or(cf::CFRange { location: 0, length: 0 })
}

#[repr(C)]
struct ParaSetting {
    spec: u32,
    size: usize,
    value: *const u8,
}
pub unsafe extern "C" fn CTParagraphStyleCreate(settings: *const ParaSetting, count: usize) -> CFTypeRef {
    let mut p = Para { align: 0, line_break: 0, head_indent: 0.0 };
    if !settings.is_null() && count > 0 {
        let ss = unsafe { std::slice::from_raw_parts(settings, count) };
        for s in ss {
            if s.value.is_null() {
                continue;
            }
            if s.spec == 0 && s.size >= 1 {
                p.align = unsafe { *s.value };
            } else if s.spec == 6 && s.size >= 1 {
                p.line_break = unsafe { *s.value };
            }
        }
    }
    obj::adopt(para_id(), p)
}
pub unsafe extern "C" fn CTParagraphStyleGetValueForSpecifier(style: CFTypeRef, spec: u32, size: usize, out: *mut u8) -> bool {
    let Some(p) = para_body(style) else { return false };
    if out.is_null() {
        return false;
    }
    let _ = size;
    unsafe {
        match spec {
            0 => *out = p.align,
            6 => *out = p.line_break,
            _ => return false,
        }
    }
    true
}
fn para_body(p: CFTypeRef) -> Option<&'static Para> {
    obj::body(p, para_id())
}

pub fn resolve(name: &str) -> Option<u64> {
    let n = name.strip_prefix('_').unwrap_or(name);
    Some(match n {
        "CTFontCreateWithName" => CTFontCreateWithName as u64,
        "CTFontCreateWithFontDescriptor" => CTFontCreateWithFontDescriptor as u64,
        "CTFontCreateUIFontForLanguage" => CTFontCreateUIFontForLanguage as u64,
        "CTFontCreateCopyWithAttributes" => CTFontCreateCopyWithAttributes as u64,
        "CTFontCreateCopyWithSymbolicTraits" => CTFontCreateCopyWithSymbolicTraits as u64,
        "CTFontCreateForString" => CTFontCreateForString as u64,
        "CTFontCreateForStringWithLanguage" => CTFontCreateForStringWithLanguage as u64,
        "CTFontCreateWithGraphicsFont" => CTFontCreateWithGraphicsFont as u64,
        "CTFontCopyGraphicsFont" => CTFontCopyGraphicsFont as u64,
        "CTFontCopyPostScriptName" => CTFontCopyPostScriptName as u64,
        "CTFontCopyFamilyName" => CTFontCopyFamilyName as u64,
        "CTFontCopyFullName" => CTFontCopyFullName as u64,
        "CTFontCopyDisplayName" => CTFontCopyDisplayName as u64,
        "CTFontCopyName" => CTFontCopyName as u64,
        "CTFontCopyLocalizedName" => CTFontCopyLocalizedName as u64,
        "CTFontCopyFontDescriptor" => CTFontCopyFontDescriptor as u64,
        "CTFontGetSize" => CTFontGetSize as u64,
        "CTFontGetAscent" => CTFontGetAscent as u64,
        "CTFontGetDescent" => CTFontGetDescent as u64,
        "CTFontGetLeading" => CTFontGetLeading as u64,
        "CTFontGetUnitsPerEm" => CTFontGetUnitsPerEm as u64,
        "CTFontGetGlyphCount" => CTFontGetGlyphCount as u64,
        "CTFontGetCapHeight" => CTFontGetCapHeight as u64,
        "CTFontGetXHeight" => CTFontGetXHeight as u64,
        "CTFontGetUnderlinePosition" => CTFontGetUnderlinePosition as u64,
        "CTFontGetUnderlineThickness" => CTFontGetUnderlineThickness as u64,
        "CTFontGetSlantAngle" => CTFontGetSlantAngle as u64,
        "CTFontGetSymbolicTraits" => CTFontGetSymbolicTraits as u64,
        "CTFontGetBoundingBox" => CTFontGetBoundingBox as u64,
        "CTFontGetGlyphsForCharacters" => CTFontGetGlyphsForCharacters as u64,
        "CTFontGetAdvancesForGlyphs" => CTFontGetAdvancesForGlyphs as u64,
        "CTFontGetBoundingRectsForGlyphs" => CTFontGetBoundingRectsForGlyphs as u64,
        "CTFontCreatePathForGlyph" => CTFontCreatePathForGlyph as u64,
        "CTFontCopyTable" => CTFontCopyTable as u64,
        "CTFontCopyAttribute" => CTFontCopyAttribute as u64,
        "CTFontCopyTraits" => CTFontCopyTraits as u64,
        "CTFontCopyAvailableTables" => CTFontCopyAvailableTables as u64,
        "CTFontCopyCharacterSet" => CTFontCopyCharacterSet as u64,
        "CTFontCopyDefaultCascadeListForLanguages" => CTFontCopyDefaultCascadeListForLanguages as u64,
        "CTFontCopyVariation" => CTFontCopyVariation as u64,
        "CTFontCopyVariationAxes" => CTFontCopyVariationAxes as u64,
        "CTFontCopyVariationAxesInternal" => CTFontCopyVariationAxesInternal as u64,
        "CTFontGetTypeID" => CTFontGetTypeID as u64,
        "CTFontDrawGlyphs" => CTFontDrawGlyphs as u64,
        "CTFontDescriptorCreateWithNameAndSize" => CTFontDescriptorCreateWithNameAndSize as u64,
        "CTFontDescriptorCreateWithAttributes" => CTFontDescriptorCreateWithAttributes as u64,
        "CTFontDescriptorCopyAttribute" => CTFontDescriptorCopyAttribute as u64,
        "CTFontDescriptorCopyAttributes" => CTFontDescriptorCopyAttributes as u64,
        "CTFontDescriptorCopyLocalizedAttribute" => CTFontDescriptorCopyLocalizedAttribute as u64,
        "CTFontDescriptorCreateMatchingFontDescriptor" => CTFontDescriptorCreateMatchingFontDescriptor as u64,
        "CTFontDescriptorCreateMatchingFontDescriptors" => CTFontDescriptorCreateMatchingFontDescriptors as u64,
        "CTFontDescriptorGetTypeID" => CTFontDescriptorGetTypeID as u64,
        "CTFontDescriptorIsSystemUIFont" => CTFontDescriptorIsSystemUIFont as u64,
        "CTFontCollectionCreateFromAvailableFonts" => CTFontCollectionCreateFromAvailableFonts as u64,
        "CTFontCollectionCreateMatchingFontDescriptors" => CTFontCollectionCreateMatchingFontDescriptors as u64,
        "CTFontCollectionCreateMatchingFontDescriptorsForFamily" => CTFontCollectionCreateMatchingFontDescriptorsForFamily as u64,
        "CTFontManagerCopyAvailableFontFamilyNames" => CTFontManagerCopyAvailableFontFamilyNames as u64,
        "CTFontManagerCreateFontDescriptorFromData" => CTFontManagerCreateFontDescriptorFromData as u64,
        "CFAttributedStringCreate" => CFAttributedStringCreate as u64,
        "CFAttributedStringCreateMutable" => CFAttributedStringCreateMutable as u64,
        "CFAttributedStringGetString" => CFAttributedStringGetString as u64,
        "CFAttributedStringGetLength" => CFAttributedStringGetLength as u64,
        "CFAttributedStringGetAttributes" => CFAttributedStringGetAttributes as u64,
        "CFAttributedStringGetAttribute" => CFAttributedStringGetAttribute as u64,
        "CFAttributedStringSetAttribute" => CFAttributedStringSetAttribute as u64,
        "CFAttributedStringReplaceString" => CFAttributedStringReplaceString as u64,
        "CFAttributedStringBeginEditing" => CFAttributedStringBeginEditing as u64,
        "CFAttributedStringEndEditing" => CFAttributedStringEndEditing as u64,
        "CFAttributedStringGetTypeID" => CFAttributedStringGetTypeID as u64,
        "CTLineCreateWithAttributedString" => CTLineCreateWithAttributedString as u64,
        "CTLineGetGlyphCount" => CTLineGetGlyphCount as u64,
        "CTLineGetGlyphRuns" => CTLineGetGlyphRuns as u64,
        "CTLineGetStringRange" => CTLineGetStringRange as u64,
        "CTLineGetTypographicBounds" => CTLineGetTypographicBounds as u64,
        "CTLineGetImageBounds" => CTLineGetImageBounds as u64,
        "CTLineGetBoundsWithOptions" => CTLineGetBoundsWithOptions as u64,
        "CTLineGetOffsetForStringIndex" => CTLineGetOffsetForStringIndex as u64,
        "CTLineDraw" => CTLineDraw as u64,
        "CTLineCreateTruncatedLine" => CTLineCreateTruncatedLine as u64,
        "CTLineCreateJustifiedLine" => CTLineCreateJustifiedLine as u64,
        "CTRunGetGlyphCount" => CTRunGetGlyphCount as u64,
        "CTRunGetAttributes" => CTRunGetAttributes as u64,
        "CTRunGetGlyphs" => CTRunGetGlyphs as u64,
        "CTRunGetGlyphsPtr" => CTRunGetGlyphsPtr as u64,
        "CTRunGetPositions" => CTRunGetPositions as u64,
        "CTRunGetPositionsPtr" => CTRunGetPositionsPtr as u64,
        "CTRunGetAdvances" => CTRunGetAdvances as u64,
        "CTRunGetAdvancesPtr" => CTRunGetAdvancesPtr as u64,
        "CTRunGetStringIndices" => CTRunGetStringIndices as u64,
        "CTRunGetStringIndicesPtr" => CTRunGetStringIndicesPtr as u64,
        "CTFontCopyFeatures" => CTFontCopyFeatures as u64,
        "CTFontHasTable" => CTFontHasTable as u64,
        "CTFontManagerCopyAvailableFontURLs" => CTFontManagerCopyAvailableFontURLs as u64,
        "CTFontManagerCreateFontDescriptorsFromURL" => CTFontManagerCreateFontDescriptorsFromURL as u64,
        "CTFontManagerRegisterFontsForURL" => CTFontManagerRegisterFontsForURL as u64,
        "CTFontManagerUnregisterFontsForURL" => CTFontManagerUnregisterFontsForURL as u64,
        "CTRunGetStringRange" => CTRunGetStringRange as u64,
        "CTRunGetTypographicBounds" => CTRunGetTypographicBounds as u64,
        "CTRunGetStatus" => CTRunGetStatus as u64,
        "CTRunDraw" => CTRunDraw as u64,
        "CTFramesetterCreateWithAttributedString" => CTFramesetterCreateWithAttributedString as u64,
        "CTFramesetterCreateFrame" => CTFramesetterCreateFrame as u64,
        "CTFramesetterSuggestFrameSizeWithConstraints" => CTFramesetterSuggestFrameSizeWithConstraints as u64,
        "CTFrameDraw" => CTFrameDraw as u64,
        "CTFrameGetLines" => CTFrameGetLines as u64,
        "CTFrameGetLineOrigins" => CTFrameGetLineOrigins as u64,
        "CTFrameGetPath" => CTFrameGetPath as u64,
        "CTFrameGetStringRange" => CTFrameGetStringRange as u64,
        "CTParagraphStyleCreate" => CTParagraphStyleCreate as u64,
        "CTParagraphStyleGetValueForSpecifier" => CTParagraphStyleGetValueForSpecifier as u64,
        "kCTFontAttributeName" => const_str("NSFont"),
        "kCTForegroundColorAttributeName" => const_str("NSColor"),
        "kCTForegroundColorFromContextAttributeName" => const_str("CTForegroundColorFromContext"),
        "kCTParagraphStyleAttributeName" => const_str("NSParagraphStyle"),
        "kCTKernAttributeName" => const_str("NSKern"),
        "kCTLigatureAttributeName" => const_str("NSLigature"),
        "kCTUnderlineStyleAttributeName" => const_str("NSUnderline"),
        "kCTStrokeWidthAttributeName" => const_str("NSStrokeWidth"),
        "kCTStrokeColorAttributeName" => const_str("NSStrokeColor"),
        "kCTBaselineOffsetAttributeName" => const_str("NSBaselineOffset"),
        "kCTFontNameAttribute" => const_str("NSFontNameAttribute"),
        "kCTFontFamilyNameAttribute" => const_str("NSFontFamilyAttribute"),
        "kCTFontFamilyNameKey" => const_str("NSFontFamilyName"),
        "kCTFontStyleNameAttribute" => const_str("NSFontFaceAttribute"),
        "kCTFontDisplayNameAttribute" => const_str("NSFontVisibleNameAttribute"),
        "kCTFontTraitsAttribute" => const_str("NSCTFontTraitsAttribute"),
        "kCTFontSizeAttribute" => const_str("NSFontSizeAttribute"),
        "kCTFontWeightTrait" => const_str("NSCTFontWeightTrait"),
        "kCTFontWidthTrait" => const_str("NSCTFontWidthTrait"),
        "kCTFontSlantTrait" => const_str("NSCTFontSlantTrait"),
        "kCTFontSymbolicTrait" => const_str("NSCTFontSymbolicTrait"),
        "kCTFontCascadeListAttribute" => const_str("NSCTFontCascadeListAttribute"),
        "kCTFontVariationAttribute" => const_str("NSCTFontVariationAttribute"),
        "kCTFontVariationAxesAttribute" => const_str("NSCTFontVariationAxesAttribute"),
        "kCTFontVariationAxisIdentifierKey" => const_str("NSCTVariationAxisIdentifier"),
        "kCTFontVariationAxisMinimumValueKey" => const_str("NSCTVariationAxisMinimumValue"),
        "kCTFontVariationAxisMaximumValueKey" => const_str("NSCTVariationAxisMaximumValue"),
        "kCTFontVariationAxisDefaultValueKey" => const_str("NSCTVariationAxisDefaultValue"),
        "kCTFontFormatAttribute" => const_str("NSCTFontFormatAttribute"),
        "kCTFontCollectionRemoveDuplicatesOption" => const_str("NSCTFontCollectionRemoveDuplicatesOption"),
        "kCTFontManagerRegisteredFontsChangedNotification" => const_str("kCTFontManagerRegisteredFontsChangedNotification"),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// On a 2x window glyphs are drawn twice as tall, not just spaced twice as far apart.
    #[test]
    fn line_and_run_glyphs_follow_the_context_scale() {
        let font = unsafe { CTFontCreateWithName(string::from_str("Helvetica Neue"), 20.0, std::ptr::null()) };
        let units: Vec<u16> = "HHH".encode_utf16().collect();
        let f = font_body(font).unwrap();
        let arc = Arc::new(CtFont { face: f.face.clone(), size: f.size, name: f.name.clone(), traits: f.traits });
        let line = line_from_units(&units, &arc, [1.0, 1.0, 1.0, 1.0]);
        let run = line_body(line).unwrap().runs[0];
        let height = |scale: f64, whole_line: bool| {
            let (w, h) = (200usize, 100usize);
            let ctx = unsafe { context::CGBitmapContextCreate(std::ptr::null_mut(), w, h, 8, w * 4, std::ptr::null(), 1) };
            unsafe {
                context::CGContextScaleCTM(ctx, scale, scale);
                context::CGContextSetTextPosition(ctx, 5.0, 10.0);
                if whole_line { CTLineDraw(line, ctx) } else { CTRunDraw(run, ctx, cf::CFRange { location: 0, length: 0 }) }
                let px = std::slice::from_raw_parts(context::CGBitmapContextGetData(ctx), w * h * 4);
                let rows = px.chunks_exact(w * 4).filter(|r| r.iter().any(|v| *v > 128)).count();
                cf::release(ctx);
                rows as i64
            }
        };
        for whole_line in [true, false] {
            let (one, two) = (height(1.0, whole_line), height(2.0, whole_line));
            assert!(one > 8, "drew {one} rows");
            assert!((two - 2 * one).abs() <= 2, "1x: {one} rows, 2x: {two} rows");
        }
        cf::release(line);
        cf::release(font);
    }

    #[test]
    fn helvetica_maps_and_draws() {
        let font = unsafe { CTFontCreateWithName(string::from_str("Helvetica Neue"), 18.0, std::ptr::null()) };
        assert!(!font.is_null());
        assert!(unsafe { CTFontGetAscent(font) } > 0.0);
        assert!(unsafe { CTFontGetUnitsPerEm(font) } > 0);
        let mut chars = [b'A' as u16, b'g' as u16];
        let mut glyphs = [0u16; 2];
        assert!(unsafe { CTFontGetGlyphsForCharacters(font, chars.as_ptr(), glyphs.as_mut_ptr(), 2) });
        assert!(glyphs[0] != 0);
        let mut adv = [CGSize { width: 0.0, height: 0.0 }; 2];
        let total = unsafe { CTFontGetAdvancesForGlyphs(font, 0, glyphs.as_ptr(), adv.as_mut_ptr(), 2) };
        assert!(total > 1.0);
        let path = unsafe { CTFontCreatePathForGlyph(font, glyphs[0], std::ptr::null()) };
        assert!(!unsafe { cgpath::CGPathIsEmpty(path) });
        cf::release(path);

        let plain = string::from_str("Hi");
        let key = string::from_str("NSFont");
        let ck = string::from_str("NSColor");
        let col = unsafe { color::CGColorCreateGenericRGB(0.0, 0.0, 0.0, 1.0) };
        let attrs = dict::create_typed(&[key, ck], &[font, col]);
        let astr = unsafe { CFAttributedStringCreate(std::ptr::null(), plain, attrs) };
        let line = unsafe { CTLineCreateWithAttributedString(astr) };
        let mut ascent = 0.0;
        let width = unsafe { CTLineGetTypographicBounds(line, &mut ascent, std::ptr::null_mut(), std::ptr::null_mut()) };
        assert!(width > 1.0);
        assert!(ascent > 0.0);

        let cs = unsafe { color::CGColorSpaceCreateDeviceRGB() };
        let ctx = unsafe { context::CGBitmapContextCreate(std::ptr::null_mut(), 64, 32, 8, 64 * 4, cs, 1) };
        unsafe { context::CGContextSetTextPosition(ctx, 4.0, 8.0) };
        unsafe { CTLineDraw(line, ctx) };
        let mut ink = 0u32;
        for y in 0..32 {
            for x in 0..64 {
                let px = context::pixel(ctx, x, y);
                if px[3] > 0 {
                    ink += 1;
                }
            }
        }
        assert!(ink > 8, "text produced {ink} covered pixels");
        cf::release(ctx);
        cf::release(cs);
        cf::release(line);
        cf::release(astr);
        cf::release(attrs);
        cf::release(col);
        cf::release(ck);
        cf::release(key);
        cf::release(plain);
        cf::release(font);
        let _ = chars;
    }
}
