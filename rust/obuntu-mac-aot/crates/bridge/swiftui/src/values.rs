//! `Color`, `Font`, `Image`, `Text` and `LocalizedStringKey`: their runtime objects and the
//! Swift entry points that make and change them.
//!
//! `Text` is frozen (32 bytes): `storage` (a `String`, or tag 1 and a runtime object with
//! the text's runs) with its tag byte at 16, and `modifiers` at 24 — the empty array, or a
//! runtime object with the attributes applied to the whole text.

use crate::boxes::{get, new_box, retain};
use crate::model::{Font, FontDesign, ImageOptions, ImageSource, Paint, Semantic, TextAttr, TextRun, TextStyle};
use crate::swift::{make_string, read_string, string_from_words};
use obuntu_abi_swift::heap::swift_bridgeObjectRetain;
use obuntu_abi_swift::swiftcc::SwiftFrame;
use std::collections::HashMap;
use std::ffi::c_void;

/// Runtime object payloads.
pub struct ColorBox(pub Paint);
pub struct FontBox(pub Font);
pub struct ImageBox(pub ImageSource, pub ImageOptions);
/// `Text` contents other than one plain string: localized keys, concatenations.
pub struct TextContent(pub Vec<TextContentPart>);
/// Attributes applied to a whole `Text`.
pub struct TextMods(pub Vec<TextAttr>);

#[derive(Clone)]
pub enum TextContentPart {
    Plain(String, Vec<TextAttr>),
    /// A localized key with the bundle and table to look it up in.
    Localized { key: String, table: Option<String>, bundle: usize, attrs: Vec<TextAttr> },
}

fn empty_array() -> u64 {
    obuntu_abi_swift::stdlib::empty_array_storage_ptr() as u64
}

// --- Color ---

pub fn color_value(paint: Paint) -> u64 {
    new_box(ColorBox(paint)) as u64
}

/// The paint of a `Color` value (its one word).
pub fn read_color(word: u64) -> Paint {
    get::<ColorBox>(word as usize).map(|c| c.0.clone()).unwrap_or(Paint::Rgba([0.0, 0.0, 0.0, 0.0]))
}

macro_rules! color_getters {
    ($($name:ident => $paint:expr),* $(,)?) => {
        $( extern "C" fn $name(f: &mut SwiftFrame) { f.ret1(color_value($paint)); } )*
    };
}

color_getters! {
    color_red => Paint::Rgba([1.0, 0.231, 0.188, 1.0]),
    color_orange => Paint::Rgba([1.0, 0.584, 0.0, 1.0]),
    color_yellow => Paint::Rgba([1.0, 0.8, 0.0, 1.0]),
    color_green => Paint::Rgba([0.204, 0.78, 0.349, 1.0]),
    color_mint => Paint::Rgba([0.0, 0.78, 0.745, 1.0]),
    color_teal => Paint::Rgba([0.188, 0.69, 0.78, 1.0]),
    color_cyan => Paint::Rgba([0.196, 0.678, 0.902, 1.0]),
    color_blue => Paint::Rgba([0.0, 0.478, 1.0, 1.0]),
    color_indigo => Paint::Rgba([0.345, 0.337, 0.839, 1.0]),
    color_purple => Paint::Rgba([0.686, 0.322, 0.871, 1.0]),
    color_pink => Paint::Rgba([1.0, 0.176, 0.333, 1.0]),
    color_brown => Paint::Rgba([0.635, 0.518, 0.369, 1.0]),
    color_gray => Paint::Rgba([0.557, 0.557, 0.576, 1.0]),
    color_black => Paint::Rgba([0.0, 0.0, 0.0, 1.0]),
    color_white => Paint::Rgba([1.0, 1.0, 1.0, 1.0]),
    color_clear => Paint::Rgba([0.0, 0.0, 0.0, 0.0]),
    color_primary => Paint::Semantic(Semantic::Primary),
    color_secondary => Paint::Semantic(Semantic::Secondary),
    color_accent => Paint::Semantic(Semantic::Accent),
}

/// `Color(_ colorSpace:red:green:blue:opacity:)`: colour space (resilient enum, indirect),
/// then four `Double`s.
extern "C" fn color_rgb(f: &mut SwiftFrame) {
    let c = [f.f64_arg(0), f.f64_arg(1), f.f64_arg(2), f.f64_arg(3)].map(|v| v.clamp(0.0, 1.0) as f32);
    f.ret1(color_value(Paint::Rgba(c)));
}

/// `Color(_ colorSpace:white:opacity:)`.
extern "C" fn color_white_opacity(f: &mut SwiftFrame) {
    let w = f.f64_arg(0).clamp(0.0, 1.0) as f32;
    f.ret1(color_value(Paint::Rgba([w, w, w, f.f64_arg(1).clamp(0.0, 1.0) as f32])));
}

/// `Color(hue:saturation:brightness:opacity:)`.
extern "C" fn color_hsb(f: &mut SwiftFrame) {
    let (h, s, b, a) = (f.f64_arg(0).rem_euclid(1.0), f.f64_arg(1), f.f64_arg(2), f.f64_arg(3));
    let c = b * s;
    let x = c * (1.0 - ((h * 6.0) % 2.0 - 1.0).abs());
    let m = b - c;
    let (r, g, bl) = match (h * 6.0).floor() as i32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    f.ret1(color_value(Paint::Rgba([(r + m) as f32, (g + m) as f32, (bl + m) as f32, a as f32])));
}

/// `Color(nsColor:)` / `Color(_: NSColor)`: keeps the `NSColor` so it follows the appearance.
extern "C" fn color_ns(f: &mut SwiftFrame) {
    let ns = f.arg(0) as usize;
    obuntu_abi_objc::runtime::objc_retain(ns as *mut c_void);
    f.ret1(color_value(Paint::NSColor(ns)));
}

/// `Color.cgColor: CGColor?`
extern "C" fn color_cg_get(f: &mut SwiftFrame) {
    let paint = read_color(f.arg(0));
    let [r, g, b, a] = crate::render::resolve(&paint);
    let cg = obuntu_bridge_cg::cg_color_create_generic_rgb(r as f64, g as f64, b as f64, a as f64);
    f.ret1(cg as u64);
}

/// `NSColor.init(_ color: SwiftUI.Color)`
extern "C" fn nscolor_from_swiftui(f: &mut SwiftFrame) {
    let paint = read_color(f.arg(0));
    let [r, g, b, a] = crate::render::resolve(&paint);
    let cls = obuntu_abi_objc::runtime::objc_getClass(c"NSColor".as_ptr()) as *mut c_void;
    let sel = obuntu_abi_objc::selector::intern_sel("colorWithSRGBRed:green:blue:alpha:");
    let imp = obuntu_abi_objc::runtime::class_getMethodImplementation(obuntu_abi_objc::runtime::object_getClass(cls), sel);
    let parts = [r, g, b, a].map(|v| (v as f64).to_le_bytes().to_vec());
    let made = obuntu_abi_foundation::invocation::call_typed(cls, sel, imp, b"@@:dddd", &parts);
    let ns = made.first_chunk().map_or(0, |b| usize::from_le_bytes(*b)) as *mut c_void;
    if !ns.is_null() {
        obuntu_abi_objc::runtime::objc_retain(ns);
    }
    f.ret1(ns as u64);
}

/// `Color(cgColor:)` / `Color(_: CGColor)`.
extern "C" fn color_cg(f: &mut SwiftFrame) {
    let cg = f.arg(0) as usize;
    let paint = if cg >= 0x1000 {
        let c = unsafe { &*(cg as *const obuntu_bridge_cg::CGColor) };
        Paint::Rgba([c.r, c.g, c.b, c.a])
    } else {
        Paint::Rgba([0.0, 0.0, 0.0, 1.0])
    };
    f.ret1(color_value(paint));
}

/// `Color(_ name: String, bundle: Bundle?)`: an asset catalog colour, as an `NSColor`.
extern "C" fn color_named(f: &mut SwiftFrame) {
    let name = string_from_words(f.arg(0), f.arg(1));
    let ns_name = obuntu_abi_foundation::strings::nsstring_from_str(&name);
    let cls = obuntu_abi_objc::runtime::objc_getClass(c"NSColor".as_ptr()) as *mut c_void;
    let sel = obuntu_abi_objc::selector::intern_sel("colorNamed:bundle:");
    let ns = obuntu_abi_objc::runtime::objc_msgSend(cls, sel, ns_name as usize, f.arg(2) as usize, 0, 0);
    if !ns.is_null() {
        obuntu_abi_objc::runtime::objc_retain(ns);
        f.ret1(color_value(Paint::NSColor(ns as usize)));
    } else {
        f.ret1(color_value(Paint::Semantic(Semantic::Primary)));
    }
}

/// `Color(_ resource: ColorResource)` (indirect).
extern "C" fn color_resource(f: &mut SwiftFrame) {
    let Some((name, bundle)) = obuntu_abi_swift::developer_tools::read_resource(f.arg(0)) else {
        f.ret1(color_value(Paint::Semantic(Semantic::Primary)));
        return;
    };
    let ns_name = obuntu_abi_foundation::strings::nsstring_from_str(&name);
    let cls = obuntu_abi_objc::runtime::objc_getClass(c"NSColor".as_ptr()) as *mut c_void;
    let sel = obuntu_abi_objc::selector::intern_sel("colorNamed:bundle:");
    let ns = obuntu_abi_objc::runtime::objc_msgSend(cls, sel, ns_name as usize, bundle as usize, 0, 0);
    let paint = if ns.is_null() {
        Paint::Semantic(Semantic::Primary)
    } else {
        obuntu_abi_objc::runtime::objc_retain(ns);
        Paint::NSColor(ns as usize)
    };
    f.ret1(color_value(paint));
}

/// `Color.opacity(_:)`: self in the context register.
/// These values are one reference each. Swift passes such a `self` as the last of the
/// arguments; the register for `self` is only for objects and what is passed by address.
extern "C" fn color_opacity(f: &mut SwiftFrame) {
    let base = read_color(f.arg(0));
    f.ret1(color_value(Paint::Opacity(Box::new(base), f.f64_arg(0).clamp(0.0, 1.0) as f32)));
}

/// `Color == Color`.
extern "C" fn color_eq(f: &mut SwiftFrame) {
    f.ret1((read_color(f.arg(0)) == read_color(f.arg(1))) as u64);
}

// --- Font ---

pub fn font_value(font: Font) -> u64 {
    new_box(FontBox(font)) as u64
}

pub fn read_font(word: u64) -> Option<Font> {
    get::<FontBox>(word as usize).map(|f| f.0)
}

macro_rules! font_styles {
    ($($name:ident => $style:expr),* $(,)?) => {
        $( extern "C" fn $name(f: &mut SwiftFrame) { f.ret1(font_value(Font::style($style))); } )*
    };
}

font_styles! {
    font_large_title => TextStyle::LargeTitle,
    font_title => TextStyle::Title,
    font_title2 => TextStyle::Title2,
    font_title3 => TextStyle::Title3,
    font_headline => TextStyle::Headline,
    font_subheadline => TextStyle::Subheadline,
    font_body => TextStyle::Body,
    font_callout => TextStyle::Callout,
    font_footnote => TextStyle::Footnote,
    font_caption => TextStyle::Caption,
    font_caption2 => TextStyle::Caption2,
}

/// `Font.Weight` (frozen `{ value: CGFloat }`) as a CSS weight.
pub fn css_weight(value: f64) -> u16 {
    match value {
        v if v <= -0.7 => 100,
        v if v <= -0.5 => 200,
        v if v <= -0.2 => 300,
        v if v < 0.15 => 400,
        v if v < 0.27 => 500,
        v if v < 0.35 => 600,
        v if v < 0.5 => 700,
        v if v < 0.6 => 800,
        _ => 900,
    }
}

macro_rules! weights {
    ($($name:ident => $v:expr),* $(,)?) => {
        $( extern "C" fn $name(f: &mut SwiftFrame) { f.ret_f64(&[$v]); } )*
    };
}

weights! {
    weight_ultra_light => -0.8,
    weight_thin => -0.6,
    weight_light => -0.4,
    weight_regular => 0.0,
    weight_medium => 0.23,
    weight_semibold => 0.3,
    weight_bold => 0.4,
    weight_heavy => 0.56,
    weight_black => 0.62,
}

extern "C" fn weight_eq(f: &mut SwiftFrame) {
    f.ret1((f.f64_arg(0) == f.f64_arg(1)) as u64);
}

/// `Font.Design` and `Font.TextStyle` are resilient enums of one tag byte; a value is
/// passed indirectly.
fn read_tag(ptr: u64) -> u8 {
    if ptr < 0x1000 {
        0
    } else {
        unsafe { *(ptr as *const u8) }
    }
}

pub const DESIGNS: [FontDesign; 4] = [FontDesign::Default, FontDesign::Serif, FontDesign::Rounded, FontDesign::Monospaced];
pub const TEXT_STYLES: [TextStyle; 11] = [
    TextStyle::LargeTitle,
    TextStyle::Title,
    TextStyle::Title2,
    TextStyle::Title3,
    TextStyle::Headline,
    TextStyle::Subheadline,
    TextStyle::Body,
    TextStyle::Callout,
    TextStyle::Footnote,
    TextStyle::Caption,
    TextStyle::Caption2,
];

/// `Optional<Font.Design>`: the tag byte, or one past the last case for `nil`.
fn read_opt_design(ptr: u64) -> Option<FontDesign> {
    DESIGNS.get(read_tag(ptr) as usize).copied()
}

/// `Font.system(size:weight:design:)`: size in xmm0, `Weight?` as (bits, nil flag), then
/// `Design?` indirect.
extern "C" fn font_system_size(f: &mut SwiftFrame) {
    let weight = if f.arg(1) & 1 == 0 { css_weight(f64::from_bits(f.arg(0))) } else { 400 };
    let design = read_opt_design(f.arg(2)).unwrap_or(FontDesign::Default);
    f.ret1(font_value(Font { size: f.f64_arg(0), weight, italic: false, design }));
}

/// `Font.system(size:weight:design:)` (non-optional `Weight` and `Design` overload).
extern "C" fn font_system_size_nonopt(f: &mut SwiftFrame) {
    let weight = css_weight(f64::from_bits(f.arg(0)));
    let design = read_design_tag(read_tag(f.arg(1)));
    f.ret1(font_value(Font { size: f.f64_arg(0), weight, italic: false, design }));
}

/// `Font.system(_ style:design:)` (non-optional `Design`, no weight).
extern "C" fn font_system_style_design(f: &mut SwiftFrame) {
    let style = TEXT_STYLES.get(read_tag(f.arg(0)) as usize).copied().unwrap_or(TextStyle::Body);
    let mut font = Font::style(style);
    font.design = read_design_tag(read_tag(f.arg(1)));
    f.ret1(font_value(font));
}

fn read_design_tag(tag: u8) -> FontDesign {
    match tag {
        1 => FontDesign::Serif,
        2 => FontDesign::Rounded,
        3 => FontDesign::Monospaced,
        _ => FontDesign::Default,
    }
}

/// `Font.system(_ style:design:weight:)`: style (indirect), `Design?` (indirect), `Weight?`.
extern "C" fn font_system_style(f: &mut SwiftFrame) {
    let style = TEXT_STYLES.get(read_tag(f.arg(0)) as usize).copied().unwrap_or(TextStyle::Body);
    let mut font = Font::style(style);
    if let Some(d) = read_opt_design(f.arg(1)) {
        font.design = d;
    }
    if f.arg(3) & 1 == 0 {
        font.weight = css_weight(f64::from_bits(f.arg(2)));
    }
    f.ret1(font_value(font));
}

/// `Font.custom(_ name:size:)`: falls back to the system face at that size.
extern "C" fn font_custom(f: &mut SwiftFrame) {
    f.ret1(font_value(Font { size: f.f64_arg(0), ..Font::default() }));
}

fn with_font(f: &mut SwiftFrame, change: impl FnOnce(&mut Font)) {
    let mut font = read_font(f.arg(0)).unwrap_or_default();
    change(&mut font);
    f.ret1(font_value(font));
}

extern "C" fn font_bold(f: &mut SwiftFrame) {
    with_font(f, |font| font.weight = 700);
}
extern "C" fn font_monospaced(f: &mut SwiftFrame) {
    with_font(f, |font| font.design = FontDesign::Monospaced);
}
extern "C" fn font_monospaced_digit(f: &mut SwiftFrame) {
    with_font(f, |_| {});
}
extern "C" fn font_italic(f: &mut SwiftFrame) {
    with_font(f, |font| font.italic = true);
}
extern "C" fn font_weight(f: &mut SwiftFrame) {
    let w = css_weight(f.f64_arg(0));
    with_font(f, |font| font.weight = w);
}

// --- Text ---

/// Text runs of a `Text` value stored at `ptr`.
pub fn read_text(ptr: usize) -> Vec<TextRun> {
    let words = unsafe { *(ptr as *const [u64; 4]) };
    let tag = words[2] as u8;
    let base_attrs = get::<TextMods>(words[3] as usize).map(|m| m.0.clone()).unwrap_or_default();
    let mut runs = Vec::new();
    if tag == 0 {
        runs.push(TextRun { text: string_from_words(words[0], words[1]), attrs: Vec::new() });
    } else if let Some(content) = get::<TextContent>(words[0] as usize) {
        for part in &content.0 {
            match part {
                TextContentPart::Plain(s, attrs) => runs.push(TextRun { text: s.clone(), attrs: attrs.clone() }),
                TextContentPart::Localized { key, table, bundle, attrs } => {
                    runs.push(TextRun { text: localize(key, table.as_deref(), *bundle), attrs: attrs.clone() })
                }
            }
        }
    }
    for r in &mut runs {
        let mut attrs = base_attrs.clone();
        attrs.append(&mut r.attrs);
        r.attrs = attrs;
    }
    runs
}

/// Looks a key up in a bundle's string tables (the main bundle by default).
pub fn localize(key: &str, table: Option<&str>, bundle: usize) -> String {
    use obuntu_abi_objc::runtime::{objc_getClass, objc_msgSend};
    use obuntu_abi_objc::selector::intern_sel;
    let bundle = if bundle >= 0x1000 {
        bundle as *mut c_void
    } else {
        let cls = objc_getClass(c"NSBundle".as_ptr()) as *mut c_void;
        objc_msgSend(cls, intern_sel("mainBundle"), 0, 0, 0, 0)
    };
    if bundle.is_null() {
        return key.to_owned();
    }
    let k = obuntu_abi_foundation::strings::nsstring_from_str(key);
    let t = table.map(obuntu_abi_foundation::strings::nsstring_from_str).unwrap_or(std::ptr::null_mut());
    let s = objc_msgSend(bundle, intern_sel("localizedStringForKey:value:table:"), k as usize, k as usize, t as usize, 0);
    if s.is_null() {
        key.to_owned()
    } else {
        obuntu_abi_foundation::strings::nsstring_to_string(s).unwrap_or_else(|| key.to_owned())
    }
}

fn ret_text_plain(f: &mut SwiftFrame, s: &str) {
    let w = make_string(s);
    f.ret4(w[0], w[1], 0, empty_array());
}

fn ret_text_content(f: &mut SwiftFrame, parts: Vec<TextContentPart>, mods: u64) {
    f.ret4(new_box(TextContent(parts)) as u64, 0, 1, mods);
}

/// Text value words with the String or content object retained (a new +1 copy).
fn copy_text_words(w: [u64; 4]) -> [u64; 4] {
    if w[2] as u8 == 0 {
        swift_bridgeObjectRetain(w[1] as *mut c_void);
    } else {
        retain(w[0] as usize);
    }
    w
}

/// `Text(_ key: LocalizedStringKey, tableName:bundle:comment:)`: key (4 words), table
/// (`String?`, 2 words), bundle, comment (`StaticString?`, 3 words).
extern "C" fn text_localized(f: &mut SwiftFrame) {
    let key = string_from_words(f.arg(0), f.arg(1));
    let table = if f.arg(5) == 0 && f.arg(4) == 0 { None } else { Some(string_from_words(f.arg(4), f.arg(5))) };
    let raw = key.clone();
    let key = key_with_arguments(&key, f.arg(3));
    if crate::trace() {
        eprintln!("[swiftui] text key {raw:?} words {:#x} {:#x} args {:#x} -> {key:?} -> {:?} (table {table:?})", f.arg(0), f.arg(1), f.arg(3), localize(&key, table.as_deref(), f.arg(6) as usize));
    }
    let bundle = f.arg(6) as usize;
    ret_text_content(f, vec![TextContentPart::Localized { key, table, bundle, attrs: Vec::new() }], empty_array());
}

/// `Text<S: StringProtocol>(_ content: S)`: content indirect, then `S` metadata.
extern "C" fn text_string_protocol(f: &mut SwiftFrame) {
    let s = read_string_protocol(f.arg(0) as usize, f.arg(1) as usize);
    ret_text_plain(f, &s);
}

/// Reads a `String` or `Substring` value.
pub fn read_string_protocol(ptr: usize, meta: usize) -> String {
    let string_meta = obuntu_abi_swift::metadata::lookup_known_mangled_type("SS").map(|m| m as usize).unwrap_or(0);
    if meta == string_meta || meta == 0 {
        return read_string(ptr);
    }
    // `Substring` is `{ base: String, range: Range<String.Index> }`; indices are UTF-8
    // offsets in their upper 48 bits.
    let base = read_string(ptr);
    let (lo, hi) = unsafe { (*((ptr + 16) as *const u64) >> 16, *((ptr + 24) as *const u64) >> 16) };
    base.get(lo as usize..hi as usize).map(str::to_owned).unwrap_or(base)
}

/// Reads a resilient `Foundation.LocalizedStringResource` (16B `SwiftString` by address).
pub fn read_localized_resource(ptr: usize) -> String {
    if ptr >= 0x1000 {
        let (w0, w1) = unsafe { (*(ptr as *const u64), *((ptr + 8) as *const u64)) };
        string_from_words(w0, w1)
    } else {
        String::new()
    }
}

/// `Text(_ resource: LocalizedStringResource)`: resilient 16B `SwiftString` by address.
extern "C" fn text_localized_resource(f: &mut SwiftFrame) {
    let s = read_localized_resource(f.arg(0) as usize);
    ret_text_plain(f, &s);
}

/// `Text(_ attributedContent: AttributedString)`: resilient `AttributedString` by address.
extern "C" fn text_attributed_string(f: &mut SwiftFrame) {
    let s = obuntu_abi_swift::swiftdata::attributed_string_text(f.arg(0));
    ret_text_plain(f, &s);
}

extern "C" fn text_date_style_date(f: &mut SwiftFrame) {
    if f.indirect >= 0x1000 {
        unsafe { *(f.indirect as *mut u64) = 0 };
    }
}
extern "C" fn text_date_style_time(f: &mut SwiftFrame) {
    if f.indirect >= 0x1000 {
        unsafe { *(f.indirect as *mut u64) = 1 };
    }
}
extern "C" fn text_line_style_single(f: &mut SwiftFrame) {
    if f.indirect >= 0x1000 {
        unsafe { *(f.indirect as *mut u64) = 0 };
    }
}

/// `Text(_ image: Image)`: drawn as the image's name for symbol images.
extern "C" fn text_image(f: &mut SwiftFrame) {
    let label = match get::<ImageBox>(f.arg(0) as usize).map(|b| b.0.clone()) {
        Some(ImageSource::System(name)) => obuntu_bridge_appkit::symbols::symbol_text(&name),
        _ => String::new(),
    };
    ret_text_plain(f, &label);
}

/// `Text + Text`.
extern "C" fn text_concat(f: &mut SwiftFrame) {
    let a = [f.arg(0), f.arg(1), f.arg(2), f.arg(3)];
    let b = [f.arg(4), f.arg(5), f.arg(6), f.arg(7)];
    let mut parts = text_parts(a);
    parts.extend(text_parts(b));
    ret_text_content(f, parts, empty_array());
}

/// A `Text` value's contents as parts that keep their attributes.
fn text_parts(w: [u64; 4]) -> Vec<TextContentPart> {
    let mods = get::<TextMods>(w[3] as usize).map(|m| m.0.clone()).unwrap_or_default();
    let mut parts = if w[2] as u8 == 0 {
        vec![TextContentPart::Plain(string_from_words(w[0], w[1]), Vec::new())]
    } else {
        get::<TextContent>(w[0] as usize).map(|c| c.0.clone()).unwrap_or_default()
    };
    for p in &mut parts {
        let attrs = match p {
            TextContentPart::Plain(_, a) | TextContentPart::Localized { attrs: a, .. } => a,
        };
        let mut all = mods.clone();
        all.append(attrs);
        *attrs = all;
    }
    parts
}

/// A `Text` method returning a modified copy: `self` is exploded after `n_args` argument
/// words.
fn text_modified(f: &mut SwiftFrame, n_args: usize, attr: Option<TextAttr>) {
    let w = [f.arg(n_args), f.arg(n_args + 1), f.arg(n_args + 2), f.arg(n_args + 3)];
    let mut attrs = get::<TextMods>(w[3] as usize).map(|m| m.0.clone()).unwrap_or_default();
    attrs.extend(attr);
    let c = copy_text_words(w);
    f.ret4(c[0], c[1], c[2], new_box(TextMods(attrs)) as u64);
}

extern "C" fn text_font(f: &mut SwiftFrame) {
    let attr = read_font(f.arg(0)).map(TextAttr::Font);
    text_modified(f, 1, attr);
}
extern "C" fn text_foreground_color(f: &mut SwiftFrame) {
    let attr = (f.arg(0) != 0).then(|| TextAttr::Color(read_color(f.arg(0))));
    text_modified(f, 1, attr);
}
/// `Text.foregroundStyle<S: ShapeStyle>(_:)`: style indirect, then self, `S`, wt.
extern "C" fn text_foreground_style(f: &mut SwiftFrame) {
    let paint = crate::styles::read_shape_style(f.arg(0) as usize, f.arg(5) as usize);
    text_modified(f, 1, Some(TextAttr::Color(paint)));
}
extern "C" fn text_bold(f: &mut SwiftFrame) {
    text_modified(f, 0, Some(TextAttr::Weight(700)));
}
extern "C" fn text_bold_active(f: &mut SwiftFrame) {
    let on = f.arg(0) & 1 != 0;
    text_modified(f, 1, on.then_some(TextAttr::Weight(700)));
}
extern "C" fn text_italic(f: &mut SwiftFrame) {
    text_modified(f, 0, Some(TextAttr::Italic));
}
extern "C" fn text_italic_active(f: &mut SwiftFrame) {
    let on = f.arg(0) & 1 != 0;
    text_modified(f, 1, on.then_some(TextAttr::Italic));
}
extern "C" fn text_monospaced_digit(f: &mut SwiftFrame) {
    text_modified(f, 0, None);
}
/// `Text.fontWeight(_: Font.Weight?)`: (bits, nil flag), then self.
extern "C" fn text_font_weight(f: &mut SwiftFrame) {
    let attr = (f.arg(1) & 1 == 0).then(|| TextAttr::Weight(css_weight(f64::from_bits(f.arg(0)))));
    text_modified(f, 2, attr);
}
/// `Text.strikethrough(_ isActive: Bool, color: Color?)`.
extern "C" fn text_strikethrough(f: &mut SwiftFrame) {
    let on = f.arg(0) & 1 != 0;
    text_modified(f, 2, on.then_some(TextAttr::Strikethrough));
}
/// `Text.underline(_ isActive: Bool, color: Color?)`.
extern "C" fn text_underline(f: &mut SwiftFrame) {
    let on = f.arg(0) & 1 != 0;
    text_modified(f, 2, on.then_some(TextAttr::Underline));
}
/// `Text.baselineOffset(_:)` (xmm0), `Text.accessibilityLabel(_:)` (indirect, `S`, wt):
/// no visible change.
extern "C" fn text_baseline_offset(f: &mut SwiftFrame) {
    text_modified(f, 0, None);
}
extern "C" fn text_accessibility_label(f: &mut SwiftFrame) {
    text_modified(f, 1, None);
}
extern "C" fn text_accessibility_label_2(f: &mut SwiftFrame) {
    text_modified(f, 2, None);
}
extern "C" fn text_accessibility_label_4(f: &mut SwiftFrame) {
    text_modified(f, 4, None);
}

/// `Text(_ input: F.FormatInput, format: F)`: invokes `F.format(_:)` via witness table, or falls back to `""`.
extern "C" fn text_format(f: &mut SwiftFrame) {
    let input_ptr = f.arg(0);
    let format_ptr = f.arg(1);
    let format_meta = f.arg(2);
    let format_wt = f.arg(3) as usize;
    let formatted = if format_wt >= 0x1000 && format_ptr >= 0x1000 && input_ptr >= 0x1000 {
        // FormatStyle witness table layout: [0]=desc, [1]=SH, [2]=SE, [3]=Se, [4]=FormatInput, [5]=FormatOutput, [6]=format(_:)
        let func = unsafe { *((format_wt as *const usize).add(6)) };
        if func >= 0x1000 {
            let r = crate::swift::call(func, format_ptr as usize, 0, &[input_ptr, format_meta, format_wt as u64]);
            string_from_words(r.ints[0], r.ints[1])
        } else {
            String::new()
        }
    } else {
        String::new()
    };
    ret_text_plain(f, &formatted);
}

/// `Text(_ date: Date, style: Text.DateStyle)`: the date formatted with the user's locale.
extern "C" fn text_date_style(f: &mut SwiftFrame) {
    let secs = f.f64_arg(0) + 978_307_200.0;
    let s = crate::format::format_date(secs);
    ret_text_plain(f, &s);
}

// --- LocalizedStringKey ---

/// Format arguments recorded by string interpolation.
pub struct KeyArguments(pub Vec<String>);

/// Expands a key's `%@`/`%lld`/`%f` placeholders with its interpolated arguments.
fn key_with_arguments(key: &str, args_word: u64) -> String {
    match get::<KeyArguments>(args_word as usize) {
        Some(a) => crate::format::substitute(key, &a.0),
        None => key.to_owned(),
    }
}

/// `LocalizedStringKey(stringLiteral:)` / `LocalizedStringKey(_: String)`: the key String
/// (owned) is the value.
extern "C" fn key_from_string(f: &mut SwiftFrame) {
    f.ret4(f.arg(0), f.arg(1), 0, empty_array());
}

/// `LocalizedStringKey.StringInterpolation`: a runtime object accumulating the format
/// string and arguments.
pub struct Interpolation {
    pub format: std::cell::RefCell<String>,
    pub args: std::cell::RefCell<Vec<String>>,
}

extern "C" fn interp_init(f: &mut SwiftFrame) {
    let obj = new_box(Interpolation { format: Default::default(), args: Default::default() });
    if f.indirect >= 0x1000 {
        unsafe { *(f.indirect as *mut u64) = obj as u64 };
    }
}

fn interp(f: &SwiftFrame) -> Option<&'static Interpolation> {
    if f.self_ < 0x1000 {
        return None;
    }
    get::<Interpolation>(unsafe { *(f.self_ as *const u64) } as usize)
}

extern "C" fn interp_append_literal(f: &mut SwiftFrame) {
    if let Some(i) = interp(f) {
        i.format.borrow_mut().push_str(&string_from_words(f.arg(0), f.arg(1)).replace('%', "%%"));
    }
}

/// `appendInterpolation<T>(_ value: T)` variants: value indirect with its metadata; the
/// value is described like `String(describing:)`.
extern "C" fn interp_append_value(f: &mut SwiftFrame) {
    let text = crate::format::describe_value(f.arg(0) as usize, f.arg(1) as usize);
    if let Some(i) = interp(f) {
        i.format.borrow_mut().push_str("%@");
        i.args.borrow_mut().push(text);
    }
}

/// `appendInterpolation<T>(_ value: T, formatter: Formatter?)`: value, formatter, `T`.
extern "C" fn interp_append_formatted(f: &mut SwiftFrame) {
    let text = crate::format::describe_with_formatter(f.arg(0) as usize, f.arg(2) as usize, f.arg(1) as usize);
    if let Some(i) = interp(f) {
        i.format.borrow_mut().push_str("%@");
        i.args.borrow_mut().push(text);
    }
}

extern "C" fn interp_append_string(f: &mut SwiftFrame) {
    let text = string_from_words(f.arg(0), f.arg(1));
    if let Some(i) = interp(f) {
        i.format.borrow_mut().push_str("%@");
        i.args.borrow_mut().push(text);
    }
}

extern "C" fn interp_append_text(f: &mut SwiftFrame) {
    let w = [f.arg(0), f.arg(1), f.arg(2), f.arg(3)];
    let text: String = read_text(w.as_ptr() as usize).into_iter().map(|r| r.text).collect();
    if let Some(i) = interp(f) {
        i.format.borrow_mut().push_str("%@");
        i.args.borrow_mut().push(text);
    }
}

extern "C" fn interp_append_resource(f: &mut SwiftFrame) {
    let text = read_localized_resource(f.arg(0) as usize);
    if let Some(i) = interp(f) {
        i.format.borrow_mut().push_str("%@");
        i.args.borrow_mut().push(text);
    }
}

extern "C" fn interp_append_attributed(f: &mut SwiftFrame) {
    let text = obuntu_abi_swift::swiftdata::attributed_string_text(f.arg(0));
    if let Some(i) = interp(f) {
        i.format.borrow_mut().push_str("%@");
        i.args.borrow_mut().push(text);
    }
}

extern "C" fn interp_append_specifier(f: &mut SwiftFrame) {
    // value indirect (`0`), specifier (`1..3`), `T` (`3`).
    let text = crate::format::describe_value(f.arg(0) as usize, f.arg(3) as usize);
    if let Some(i) = interp(f) {
        i.format.borrow_mut().push_str("%@");
        i.args.borrow_mut().push(text);
    }
}

/// `LocalizedStringKey(stringInterpolation:)`: the interpolation object (indirect, owned).
extern "C" fn key_from_interpolation(f: &mut SwiftFrame) {
    let obj = if f.arg(0) >= 0x1000 { unsafe { *(f.arg(0) as *const u64) } } else { 0 };
    let (format, args) = match get::<Interpolation>(obj as usize) {
        Some(i) => (i.format.borrow().clone(), i.args.borrow().clone()),
        None => (String::new(), Vec::new()),
    };
    let w = make_string(&format);
    let has_args = !args.is_empty();
    let args_word = if has_args { new_box(KeyArguments(args)) as u64 } else { empty_array() };
    f.ret4(w[0], w[1], has_args as u64, args_word);
}

// --- Image ---

pub fn image_value(src: ImageSource, opts: ImageOptions) -> u64 {
    new_box(ImageBox(src, opts)) as u64
}

pub fn read_image(word: u64) -> Option<(ImageSource, ImageOptions)> {
    get::<ImageBox>(word as usize).map(|b| (b.0.clone(), b.1))
}

/// `Image(_ name: String, bundle: Bundle?)` / `Image(decorative:bundle:)`.
extern "C" fn image_named(f: &mut SwiftFrame) {
    let name = string_from_words(f.arg(0), f.arg(1));
    f.ret1(image_value(ImageSource::Named { name, bundle: f.arg(2) as usize }, ImageOptions::default()));
}

extern "C" fn image_system(f: &mut SwiftFrame) {
    let name = string_from_words(f.arg(0), f.arg(1));
    f.ret1(image_value(ImageSource::System(name), ImageOptions { template: true, ..Default::default() }));
}

extern "C" fn image_ns(f: &mut SwiftFrame) {
    let ns = f.arg(0) as usize;
    obuntu_abi_objc::runtime::objc_retain(ns as *mut c_void);
    f.ret1(image_value(ImageSource::NSImage(ns), ImageOptions::default()));
}

/// `Image(decorative: CGImage, scale:orientation:)`: wrapped in an `NSImage`.
extern "C" fn image_cg(f: &mut SwiftFrame) {
    use obuntu_abi_objc::runtime::{objc_getClass, objc_msgSend};
    use obuntu_abi_objc::selector::intern_sel;
    let cls = objc_getClass(c"NSImage".as_ptr()) as *mut c_void;
    let alloc = objc_msgSend(cls, intern_sel("alloc"), 0, 0, 0, 0);
    obuntu_abi_objc::dispatch::set_msg_fp_and_rect([0.0; 4], [0.0; 4]);
    let img = objc_msgSend(alloc, intern_sel("initWithCGImage:size:"), f.arg(0) as usize, 0, 0, 0);
    f.ret1(image_value(ImageSource::NSImage(img as usize), ImageOptions::default()));
}

extern "C" fn image_resource(f: &mut SwiftFrame) {
    let (name, bundle) = obuntu_abi_swift::developer_tools::read_resource(f.arg(0)).unwrap_or_default();
    f.ret1(image_value(ImageSource::Named { name, bundle: bundle as usize }, ImageOptions::default()));
}

fn with_image(f: &mut SwiftFrame, change: impl FnOnce(&mut ImageOptions)) {
    // The image comes after the one argument each of its methods has.
    let (src, mut opts) = read_image(f.arg(1)).unwrap_or((ImageSource::System(String::new()), ImageOptions::default()));
    change(&mut opts);
    f.ret1(image_value(src, opts));
}

extern "C" fn image_resizable(f: &mut SwiftFrame) {
    with_image(f, |o| o.resizable = true);
}
/// `renderingMode(_: TemplateRenderingMode?)`: indirect tag byte (0 template, 1 original).
extern "C" fn image_rendering_mode(f: &mut SwiftFrame) {
    let tag = read_tag(f.arg(0));
    with_image(f, |o| match tag {
        0 => o.template = true,
        1 => o.template = false,
        _ => {}
    });
}
extern "C" fn image_unchanged(f: &mut SwiftFrame) {
    with_image(f, |_| {});
}

extern "C" fn image_eq(f: &mut SwiftFrame) {
    f.ret1((read_image(f.arg(0)).map(|i| i.0) == read_image(f.arg(1)).map(|i| i.0)) as u64);
}

crate::swift_fns! {
    "_$s7SwiftUI5ColorV3redACvgZ" => obuntu_sui_color_red: color_red,
    "_$s7SwiftUI5ColorV6orangeACvgZ" => obuntu_sui_color_orange: color_orange,
    "_$s7SwiftUI5ColorV6yellowACvgZ" => obuntu_sui_color_yellow: color_yellow,
    "_$s7SwiftUI5ColorV5greenACvgZ" => obuntu_sui_color_green: color_green,
    "_$s7SwiftUI5ColorV4mintACvgZ" => obuntu_sui_color_mint: color_mint,
    "_$s7SwiftUI5ColorV4tealACvgZ" => obuntu_sui_color_teal: color_teal,
    "_$s7SwiftUI5ColorV4cyanACvgZ" => obuntu_sui_color_cyan: color_cyan,
    "_$s7SwiftUI5ColorV4blueACvgZ" => obuntu_sui_color_blue: color_blue,
    "_$s7SwiftUI5ColorV6indigoACvgZ" => obuntu_sui_color_indigo: color_indigo,
    "_$s7SwiftUI5ColorV6purpleACvgZ" => obuntu_sui_color_purple: color_purple,
    "_$s7SwiftUI5ColorV4pinkACvgZ" => obuntu_sui_color_pink: color_pink,
    "_$s7SwiftUI5ColorV5brownACvgZ" => obuntu_sui_color_brown: color_brown,
    "_$s7SwiftUI5ColorV4grayACvgZ" => obuntu_sui_color_gray: color_gray,
    "_$s7SwiftUI5ColorV5blackACvgZ" => obuntu_sui_color_black: color_black,
    "_$s7SwiftUI5ColorV5whiteACvgZ" => obuntu_sui_color_white: color_white,
    "_$s7SwiftUI5ColorV5clearACvgZ" => obuntu_sui_color_clear: color_clear,
    "_$s7SwiftUI5ColorV7primaryACvgZ" => obuntu_sui_color_primary: color_primary,
    "_$s7SwiftUI5ColorV9secondaryACvgZ" => obuntu_sui_color_secondary: color_secondary,
    "_$s7SwiftUI5ColorV06accentC0ACvgZ" => obuntu_sui_color_accent: color_accent,
    "_$s7SwiftUI5ColorV_3red5green4blue7opacityA2C13RGBColorSpaceO_S4dtcfC" => obuntu_sui_color_rgb: color_rgb,
    "_$s7SwiftUI5ColorV_5white7opacityA2C13RGBColorSpaceO_S2dtcfC" => obuntu_sui_color_white_opacity: color_white_opacity,
    "_$s7SwiftUI5ColorV3hue10saturation10brightness7opacityACSd_S3dtcfC" => obuntu_sui_color_hsb: color_hsb,
    "_$s7SwiftUI5ColorV02nsC0ACSo7NSColorC_tcfC" => obuntu_sui_color_ns: color_ns,
    "_$s7SwiftUI5ColorVyACSo7NSColorCcfC" => obuntu_sui_color_ns2: color_ns,
    "_$s7SwiftUI5ColorV02cgC0ACSo10CGColorRefa_tcfC" => obuntu_sui_color_cg: color_cg,
    "_$s7SwiftUI5ColorVyACSo10CGColorRefacfC" => obuntu_sui_color_cg2: color_cg,
    "_$s7SwiftUI5ColorV02cgC0So10CGColorRefaSgvg" => obuntu_sui_color_cg_get: color_cg_get,
    "_$sSo7NSColorC7SwiftUIEyAbC5ColorVcfC" => obuntu_sui_nscolor_from_color: nscolor_from_swiftui,
    "_$s7SwiftUI5ColorV_6bundleACSS_So8NSBundleCSgtcfC" => obuntu_sui_color_named: color_named,
    "_$s7SwiftUI5ColorVyAC21DeveloperToolsSupport0C8ResourceVcfC" => obuntu_sui_color_resource: color_resource,
    "_$s7SwiftUI5ColorV7opacityyACSdF" => obuntu_sui_color_opacity: color_opacity,
    "_$s7SwiftUI5ColorV2eeoiySbAC_ACtFZ" => obuntu_sui_color_eq: color_eq,
    "_$s7SwiftUI4FontV10largeTitleACvgZ" => obuntu_sui_font_large_title: font_large_title,
    "_$s7SwiftUI4FontV5titleACvgZ" => obuntu_sui_font_title: font_title,
    "_$s7SwiftUI4FontV6title2ACvgZ" => obuntu_sui_font_title2: font_title2,
    "_$s7SwiftUI4FontV6title3ACvgZ" => obuntu_sui_font_title3: font_title3,
    "_$s7SwiftUI4FontV8headlineACvgZ" => obuntu_sui_font_headline: font_headline,
    "_$s7SwiftUI4FontV11subheadlineACvgZ" => obuntu_sui_font_subheadline: font_subheadline,
    "_$s7SwiftUI4FontV4bodyACvgZ" => obuntu_sui_font_body: font_body,
    "_$s7SwiftUI4FontV7calloutACvgZ" => obuntu_sui_font_callout: font_callout,
    "_$s7SwiftUI4FontV8footnoteACvgZ" => obuntu_sui_font_footnote: font_footnote,
    "_$s7SwiftUI4FontV7captionACvgZ" => obuntu_sui_font_caption: font_caption,
    "_$s7SwiftUI4FontV8caption2ACvgZ" => obuntu_sui_font_caption2: font_caption2,
    "_$s7SwiftUI4FontV6system4size6weight6designAC12CoreGraphics7CGFloatV_AC6WeightVSgAC6DesignOSgtFZ" => obuntu_sui_font_system_size: font_system_size,
    "_$s7SwiftUI4FontV6system4size6weight6designAC12CoreGraphics7CGFloatV_AC6WeightVAC6DesignOtFZ" => obuntu_sui_font_system_size_nonopt: font_system_size_nonopt,
    "_$s7SwiftUI4FontV6system_6design6weightA2C9TextStyleO_AC6DesignOSgAC6WeightVSgtFZ" => obuntu_sui_font_system_style: font_system_style,
    "_$s7SwiftUI4FontV6system_6designA2C9TextStyleO_AC6DesignOtFZ" => obuntu_sui_font_system_style_design: font_system_style_design,
    "_$s7SwiftUI4FontV6custom_4sizeACSS_12CoreGraphics7CGFloatVtFZ" => obuntu_sui_font_custom: font_custom,
    "_$s7SwiftUI4FontV4boldACyF" => obuntu_sui_font_bold: font_bold,
    "_$s7SwiftUI4FontV6italicACyF" => obuntu_sui_font_italic: font_italic,
    "_$s7SwiftUI4FontV10monospacedACyF" => obuntu_sui_font_monospaced: font_monospaced,
    "_$s7SwiftUI4FontV15monospacedDigitACyF" => obuntu_sui_font_monospaced_digit: font_monospaced_digit,
    "_$s7SwiftUI4FontV6weightyA2C6WeightVF" => obuntu_sui_font_weight: font_weight,
    "_$s7SwiftUI4FontV6WeightV10ultraLightAEvgZ" => obuntu_sui_weight_ultra_light: weight_ultra_light,
    "_$s7SwiftUI4FontV6WeightV4thinAEvgZ" => obuntu_sui_weight_thin: weight_thin,
    "_$s7SwiftUI4FontV6WeightV5lightAEvgZ" => obuntu_sui_weight_light: weight_light,
    "_$s7SwiftUI4FontV6WeightV7regularAEvgZ" => obuntu_sui_weight_regular: weight_regular,
    "_$s7SwiftUI4FontV6WeightV6mediumAEvgZ" => obuntu_sui_weight_medium: weight_medium,
    "_$s7SwiftUI4FontV6WeightV8semiboldAEvgZ" => obuntu_sui_weight_semibold: weight_semibold,
    "_$s7SwiftUI4FontV6WeightV4boldAEvgZ" => obuntu_sui_weight_bold: weight_bold,
    "_$s7SwiftUI4FontV6WeightV5heavyAEvgZ" => obuntu_sui_weight_heavy: weight_heavy,
    "_$s7SwiftUI4FontV6WeightV5blackAEvgZ" => obuntu_sui_weight_black: weight_black,
    "_$s7SwiftUI4FontV6WeightV2eeoiySbAE_AEtFZ" => obuntu_sui_weight_eq: weight_eq,
    "_$s7SwiftUI4TextV_9tableName6bundle7commentAcA18LocalizedStringKeyV_SSSgSo8NSBundleCSgs06StaticI0VSgtcfC" => obuntu_sui_text_localized: text_localized,
    "_$s7SwiftUI4TextVyACxcSyRzlufC" => obuntu_sui_text_string_protocol: text_string_protocol,
    "_$s7SwiftUI4TextVyAC10Foundation23LocalizedStringResourceVcfC" => obuntu_sui_text_localized_resource: text_localized_resource,
    "_$s7SwiftUI4TextVyAC10Foundation16AttributedStringVcfC" => obuntu_sui_text_attributed_string: text_attributed_string,
    "_$s7SwiftUI4TextVyAcA5ImageVcfC" => obuntu_sui_text_image: text_image,
    "_$s7SwiftUI4TextV1poiyA2C_ACtFZ" => obuntu_sui_text_concat: text_concat,
    "_$s7SwiftUI4TextV4fontyAcA4FontVSgF" => obuntu_sui_text_font: text_font,
    "_$s7SwiftUI4TextV15foregroundColoryAcA0E0VSgF" => obuntu_sui_text_fg_color: text_foreground_color,
    "_$s7SwiftUI4TextV15foregroundStyleyACxAA05ShapeE0RzlF" => obuntu_sui_text_fg_style: text_foreground_style,
    "_$s7SwiftUI4TextV4boldACyF" => obuntu_sui_text_bold: text_bold,
    "_$s7SwiftUI4TextV4boldyACSbF" => obuntu_sui_text_bold_active: text_bold_active,
    "_$s7SwiftUI4TextV6italicACyF" => obuntu_sui_text_italic: text_italic,
    "_$s7SwiftUI4TextV6italicyACSbF" => obuntu_sui_text_italic_active: text_italic_active,
    "_$s7SwiftUI4TextV15monospacedDigitACyF" => obuntu_sui_text_monospaced_digit: text_monospaced_digit,
    "_$s7SwiftUI4TextV10fontWeightyAcA4FontV0E0VSgF" => obuntu_sui_text_font_weight: text_font_weight,
    "_$s7SwiftUI4TextV13strikethrough_5colorACSb_AA5ColorVSgtF" => obuntu_sui_text_strikethrough: text_strikethrough,
    "_$s7SwiftUI4TextV9underline_5colorACSb_AA5ColorVSgtF" => obuntu_sui_text_underline: text_underline,
    "_$s7SwiftUI4TextV14baselineOffsetyAC12CoreGraphics7CGFloatVF" => obuntu_sui_text_baseline: text_baseline_offset,
    "_$s7SwiftUI4TextV7kerningyAC12CoreGraphics7CGFloatVF" => obuntu_sui_text_kerning: text_baseline_offset,
    "_$s7SwiftUI4TextV18accessibilityLabelyACxSyRzlF" => obuntu_sui_text_ax_label: text_accessibility_label,
    "_$s7SwiftUI4TextV18accessibilityLabelyA2CF" => obuntu_sui_text_ax_label_text: text_accessibility_label_4,
    "_$s7SwiftUI4TextV18accessibilityLabelyAcA18LocalizedStringKeyVF" => obuntu_sui_text_ax_label_key: text_accessibility_label_4,
    "_$s7SwiftUI4TextV20accessibilityHeadingyAcA013AccessibilityE5LevelOF" => obuntu_sui_text_ax_heading: text_accessibility_label,
    "_$s7SwiftUI4TextV013accessibilityC11ContentTypeyAcA013AccessibilityceF0VF" => obuntu_sui_text_ax_content_type: text_accessibility_label,
    "_$s7SwiftUI4TextV25speechSpellsOutCharactersyACSbF" => obuntu_sui_text_speech_spells: text_accessibility_label,
    "_$s7SwiftUI4TextV31speechAlwaysIncludesPunctuationyACSbF" => obuntu_sui_text_speech_punct: text_accessibility_label,
    "_$s7SwiftUI4TextV9textScale_9isEnabledA2C0E0V_SbtF" => obuntu_sui_text_scale: text_accessibility_label_2,
    "_$s7SwiftUI4TextV_6formatAC11FormatInputQz_xtc10Foundation0E5StyleRzSQAFRQSS0E6OutputRtzlufC" => obuntu_sui_text_format: text_format,
    "_$s7SwiftUI4TextV_5styleAC10Foundation4DateV_AC0F5StyleVtcfC" => obuntu_sui_text_date_style: text_date_style,
    "_$s7SwiftUI4TextV9DateStyleV4dateAEvgZ" => obuntu_sui_text_date_style_date: text_date_style_date,
    "_$s7SwiftUI4TextV9DateStyleV4timeAEvgZ" => obuntu_sui_text_date_style_time: text_date_style_time,
    "_$s7SwiftUI4TextV9LineStyleV6singleAEvgZ" => obuntu_sui_text_line_style_single: text_line_style_single,
    "_$s7SwiftUI18LocalizedStringKeyV13stringLiteralACSS_tcfC" => obuntu_sui_key_literal: key_from_string,
    "_$s7SwiftUI18LocalizedStringKeyVyACSScfC" => obuntu_sui_key_string: key_from_string,
    "_$s7SwiftUI18LocalizedStringKeyV0D13InterpolationV15literalCapacity18interpolationCountAESi_SitcfC" => obuntu_sui_interp_init: interp_init,
    "_$s7SwiftUI18LocalizedStringKeyV0D13InterpolationV13appendLiteralyySSF" => obuntu_sui_interp_literal: interp_append_literal,
    "_$s7SwiftUI18LocalizedStringKeyV0D13InterpolationV06appendF0yyxs06CustomD11ConvertibleRzlF" => obuntu_sui_interp_value: interp_append_value,
    "_$s7SwiftUI18LocalizedStringKeyV0D13InterpolationV06appendF0yyxlF" => obuntu_sui_interp_value_any: interp_append_value,
    "_$s7SwiftUI18LocalizedStringKeyV0D13InterpolationV06appendF0_9formatteryx_So11NSFormatterCSgt10Foundation20ReferenceConvertibleRzlF" => obuntu_sui_interp_formatted: interp_append_formatted,
    "_$s7SwiftUI18LocalizedStringKeyV0D13InterpolationV06appendF0yySSF" => obuntu_sui_interp_str: interp_append_string,
    "_$s7SwiftUI18LocalizedStringKeyV0D13InterpolationV06appendF0yyAA4TextVF" => obuntu_sui_interp_text: interp_append_text,
    "_$s7SwiftUI18LocalizedStringKeyV0D13InterpolationV06appendF0yy10Foundation0cD8ResourceVF" => obuntu_sui_interp_res: interp_append_resource,
    "_$s7SwiftUI18LocalizedStringKeyV0D13InterpolationV06appendF0yy10Foundation010AttributedD0VF" => obuntu_sui_interp_attr: interp_append_attributed,
    "_$s7SwiftUI18LocalizedStringKeyV0D13InterpolationV06appendF0_9specifieryx_SStAA18_FormatSpecifiableRzlF" => obuntu_sui_interp_spec: interp_append_specifier,
    "_$s7SwiftUI18LocalizedStringKeyV19stringInterpolationA2C0dG0V_tcfC" => obuntu_sui_key_interp: key_from_interpolation,
    "_$s7SwiftUI5ImageV_6bundleACSS_So8NSBundleCSgtcfC" => obuntu_sui_image_named: image_named,
    "_$s7SwiftUI5ImageV10decorative6bundleACSS_So8NSBundleCSgtcfC" => obuntu_sui_image_decorative: image_named,
    "_$s7SwiftUI5ImageV10systemNameACSS_tcfC" => obuntu_sui_image_system: image_system,
    "_$s7SwiftUI5ImageV02nsC0ACSo7NSImageC_tcfC" => obuntu_sui_image_ns: image_ns,
    "_$s7SwiftUI5ImageV10decorative5scale11orientationACSo10CGImageRefa_12CoreGraphics7CGFloatVAC11OrientationOtcfC" => obuntu_sui_image_cg: image_cg,
    "_$s7SwiftUI5ImageVyAC21DeveloperToolsSupport0C8ResourceVcfC" => obuntu_sui_image_resource: image_resource,
    "_$s7SwiftUI5ImageV9resizable9capInsets12resizingModeAcA04EdgeF0V_AC08ResizingH0OtF" => obuntu_sui_image_resizable: image_resizable,
    "_$s7SwiftUI5ImageV13renderingModeyA2C017TemplateRenderingE0OSgF" => obuntu_sui_image_rendering_mode: image_rendering_mode,
    "_$s7SwiftUI5ImageV13interpolationyA2C13InterpolationOF" => obuntu_sui_image_interpolation: image_unchanged,
    "_$s7SwiftUI5ImageV11antialiasedyACSbF" => obuntu_sui_image_antialiased: image_unchanged,
    "_$s7SwiftUI5ImageV19symbolRenderingModeyAcA06SymboleF0VSgF" => obuntu_sui_image_symbol_mode: image_unchanged,
    "_$s7SwiftUI5ImageV2eeoiySbAC_ACtFZ" => obuntu_sui_image_eq: image_eq,
}

/// Case tags of SwiftUI's resilient enums (`…WC`): apps inject and compare them through
/// the enum's value witnesses, which store the tag in the enum's one byte.
pub const ENUM_CASES: &[(&str, u32)] = &[
    ("_$s7SwiftUI4FontV6DesignO7defaultyA2EmFWC", 0),
    ("_$s7SwiftUI4FontV6DesignO5serifyA2EmFWC", 1),
    ("_$s7SwiftUI4FontV6DesignO7roundedyA2EmFWC", 2),
    ("_$s7SwiftUI4FontV6DesignO10monospacedyA2EmFWC", 3),
    ("_$s7SwiftUI4FontV9TextStyleO10largeTitleyA2EmFWC", 0),
    ("_$s7SwiftUI4FontV9TextStyleO5titleyA2EmFWC", 1),
    ("_$s7SwiftUI4FontV9TextStyleO6title2yA2EmFWC", 2),
    ("_$s7SwiftUI4FontV9TextStyleO6title3yA2EmFWC", 3),
    ("_$s7SwiftUI4FontV9TextStyleO8headlineyA2EmFWC", 4),
    ("_$s7SwiftUI4FontV9TextStyleO11subheadlineyA2EmFWC", 5),
    ("_$s7SwiftUI4FontV9TextStyleO4bodyyA2EmFWC", 6),
    ("_$s7SwiftUI4FontV9TextStyleO7calloutyA2EmFWC", 7),
    ("_$s7SwiftUI4FontV9TextStyleO8footnoteyA2EmFWC", 8),
    ("_$s7SwiftUI4FontV9TextStyleO7captionyA2EmFWC", 9),
    ("_$s7SwiftUI4FontV9TextStyleO8caption2yA2EmFWC", 10),
    ("_$s7SwiftUI5ImageV21TemplateRenderingModeO8templateyA2EmFWC", 0),
    ("_$s7SwiftUI5ImageV21TemplateRenderingModeO8originalyA2EmFWC", 1),
    ("_$s7SwiftUI5ImageV12ResizingModeO4tileyA2EmFWC", 0),
    ("_$s7SwiftUI5ImageV12ResizingModeO7stretchyA2EmFWC", 1),
    ("_$s7SwiftUI5ImageV13InterpolationO4noneyA2EmFWC", 0),
    ("_$s7SwiftUI5ImageV13InterpolationO3lowyA2EmFWC", 1),
    ("_$s7SwiftUI5ImageV13InterpolationO6mediumyA2EmFWC", 2),
    ("_$s7SwiftUI5ImageV13InterpolationO4highyA2EmFWC", 3),
    ("_$s7SwiftUI5ImageV5ScaleO5smallyA2EmFWC", 0),
    ("_$s7SwiftUI5ImageV5ScaleO6mediumyA2EmFWC", 1),
    ("_$s7SwiftUI5ImageV5ScaleO5largeyA2EmFWC", 2),
    ("_$s7SwiftUI5ColorV13RGBColorSpaceO4sRGByA2EmFWC", 0),
    ("_$s7SwiftUI5ColorV13RGBColorSpaceO10sRGBLinearyA2EmFWC", 1),
    ("_$s7SwiftUI5ColorV13RGBColorSpaceO9displayP3yA2EmFWC", 2),
    ("_$s7SwiftUI4TextV14TruncationModeO4headyA2EmFWC", 0),
    ("_$s7SwiftUI4TextV14TruncationModeO4tailyA2EmFWC", 1),
    ("_$s7SwiftUI4TextV14TruncationModeO6middleyA2EmFWC", 2),
    ("_$s7SwiftUI4TextV4CaseO9uppercaseyA2EmFWC", 0),
    ("_$s7SwiftUI4TextV4CaseO9lowercaseyA2EmFWC", 1),
    ("_$s7SwiftUI9LazyStateV7StorageO5valueyAEyx_GxcAGmlFWC", 0),
    ("_$s7SwiftUI11ColorSchemeO5lightyA2CmFWC", 0),
    ("_$s7SwiftUI11ColorSchemeO4darkyA2CmFWC", 1),
    ("_$s7SwiftUI11ControlSizeO4miniyA2CmFWC", 0),
    ("_$s7SwiftUI11ControlSizeO5smallyA2CmFWC", 1),
    ("_$s7SwiftUI11ControlSizeO7regularyA2CmFWC", 2),
    ("_$s7SwiftUI11ControlSizeO5largeyA2CmFWC", 3),
    ("_$s7SwiftUI11ControlSizeO10extraLargeyA2CmFWC", 4),
];

/// Resilient enums with only empty cases (one tag byte), with their case counts.
pub const RESILIENT_ENUMS: &[(&str, &str, u32)] = &[
    ("7SwiftUI4FontV6DesignO", "Design", 4),
    ("7SwiftUI4FontV9TextStyleO", "TextStyle", 11),
    ("7SwiftUI5ImageV21TemplateRenderingModeO", "TemplateRenderingMode", 2),
    ("7SwiftUI5ImageV12ResizingModeO", "ResizingMode", 2),
    ("7SwiftUI5ImageV13InterpolationO", "Interpolation", 4),
    ("7SwiftUI5ImageV5ScaleO", "Scale", 3),
    ("7SwiftUI5ColorV13RGBColorSpaceO", "RGBColorSpace", 3),
    ("7SwiftUI4TextV14TruncationModeO", "TruncationMode", 3),
    ("7SwiftUI4TextV4CaseO", "Case", 2),
];

pub fn register(syms: &mut HashMap<&'static str, usize>) {
    register_swift_fns(syms);
    for &(sym, tag) in ENUM_CASES {
        syms.insert(sym, Box::leak(Box::new(tag)) as *const u32 as usize);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Values of one word come after the arguments, not in the register for `self`.
    #[test]
    fn values_are_read_from_where_swift_passes_them() {
        let red = Paint::Rgba([1.0, 0.0, 0.0, 1.0]);
        let mut f = SwiftFrame { gpr: [color_value(red.clone()), 0, 0, 0, 0, 0], xmm: [0.5f64.to_bits(), 0, 0, 0, 0, 0, 0, 0], ..Default::default() };
        color_opacity(&mut f);
        assert!(read_color(f.ret[0]) == Paint::Opacity(Box::new(red), 0.5));
        let large = font_value(Font { size: 28.0, ..Default::default() });
        let mut f = SwiftFrame { gpr: [large, 0, 0, 0, 0, 0], ..Default::default() };
        font_bold(&mut f);
        let font = read_font(f.ret[0]).unwrap();
        assert_eq!((font.size, font.weight), (28.0, 700));
    }
}
