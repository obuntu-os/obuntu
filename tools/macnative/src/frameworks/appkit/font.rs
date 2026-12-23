//! NSFont and NSFontDescriptor, toll-free bridged with CTFont / CTFontDescriptor
//! (as on macOS: Mac code casts NSFont* to CTFontRef and back), plus NSFontManager.

use super::support::*;
use crate::frameworks::corefoundation::cf::{self, bridge};
use crate::frameworks::coregraphics::cg::geom::CGPoint;
use crate::frameworks::coretext::ct;
use crate::frameworks::objc;
use std::sync::OnceLock;

fn ctf(name: &str, size: f64) -> u64 {
    let n = bridge::str_new(name, false);
    let f = unsafe { ct::CTFontCreateWithName(n, if size <= 0.0 { 13.0 } else { size }, std::ptr::null()) };
    cf::release(n);
    objc::push_autorelease(f as u64)
}
fn system_font(size: f64, weight: f64) -> u64 {
    let name = if weight >= 0.5 {
        ".AppleSystemUIFontBold"
    } else if weight >= 0.2 {
        ".AppleSystemUIFontDemi"
    } else {
        ".AppleSystemUIFont"
    };
    ctf(name, if size <= 0.0 { 13.0 } else { size })
}
fn mono_font(size: f64) -> u64 {
    ctf("Menlo", size)
}

fn copy_string(f: unsafe extern "C" fn(cf::CFTypeRef) -> cf::CFTypeRef, font: u64) -> u64 {
    if font == 0 {
        return 0;
    }
    let s = unsafe { f(font as cf::CFTypeRef) };
    if s.is_null() {
        return ns("");
    }
    objc::push_autorelease(s as u64)
}

pub fn register() {
    let font = Class::new("NSFont", "NSObject")
        .meta("fontWithName:size:", c_named as *const (), "@@:@d")
        .meta("fontWithName:matrix:", c_named_matrix as *const (), "@@:@^d")
        .meta("fontWithDescriptor:size:", c_desc as *const (), "@@:@d")
        .meta("fontWithDescriptor:textTransform:", c_desc_xf as *const (), "@@:@@")
        .meta("systemFontOfSize:", c_system as *const (), "@@:d")
        .meta("systemFontOfSize:weight:", c_system_weight as *const (), "@@:dd")
        .meta("systemFontOfSize:weight:width:", c_system_weight_width as *const (), "@@:ddd")
        .meta("boldSystemFontOfSize:", c_bold as *const (), "@@:d")
        .meta("monospacedSystemFontOfSize:weight:", c_mono as *const (), "@@:dd")
        .meta("monospacedDigitSystemFontOfSize:weight:", c_system_weight as *const (), "@@:dd")
        .meta("labelFontOfSize:", c_system as *const (), "@@:d")
        .meta("menuFontOfSize:", c_system as *const (), "@@:d")
        .meta("menuBarFontOfSize:", c_system as *const (), "@@:d")
        .meta("messageFontOfSize:", c_system as *const (), "@@:d")
        .meta("paletteFontOfSize:", c_system as *const (), "@@:d")
        .meta("titleBarFontOfSize:", c_bold as *const (), "@@:d")
        .meta("toolTipsFontOfSize:", c_system as *const (), "@@:d")
        .meta("controlContentFontOfSize:", c_system as *const (), "@@:d")
        .meta("userFontOfSize:", c_system as *const (), "@@:d")
        .meta("userFixedPitchFontOfSize:", c_mono1 as *const (), "@@:d")
        .meta("systemFontSize", c_size13 as *const (), "d@:")
        .meta("smallSystemFontSize", c_size11 as *const (), "d@:")
        .meta("labelFontSize", c_size10 as *const (), "d@:")
        .meta("systemFontSizeForControlSize:", c_size_for as *const (), "d@:Q")
        .meta("preferredFontForTextStyle:options:", c_text_style as *const (), "@@:@@")
        .meta("setUserFont:", nop1 as *const (), "v@:@")
        .meta("setUserFixedPitchFont:", nop1 as *const (), "v@:@")
        .inst("fontName", f_name as *const (), "@@:")
        .inst("familyName", f_family as *const (), "@@:")
        .inst("displayName", f_display as *const (), "@@:")
        .inst("pointSize", f_size as *const (), "d@:")
        .inst("ascender", f_asc as *const (), "d@:")
        .inst("descender", f_desc as *const (), "d@:")
        .inst("leading", f_lead as *const (), "d@:")
        .inst("capHeight", f_cap as *const (), "d@:")
        .inst("xHeight", f_x as *const (), "d@:")
        .inst("underlinePosition", f_ul_pos as *const (), "d@:")
        .inst("underlineThickness", f_ul_thick as *const (), "d@:")
        .inst("italicAngle", f_italic as *const (), "d@:")
        .inst("boundingRectForFont", f_bbox as *const (), "{CGRect=dddd}@:")
        .inst("boundingRectForCGGlyph:", f_glyph_rect as *const (), "{CGRect=dddd}@:S")
        .inst("boundingRectForGlyph:", f_glyph_rect as *const (), "{CGRect=dddd}@:I")
        .inst("advancementForCGGlyph:", f_advance as *const (), "{CGSize=dd}@:S")
        .inst("advancementForGlyph:", f_advance as *const (), "{CGSize=dd}@:I")
        .inst("maximumAdvancement", f_max_adv as *const (), "{CGSize=dd}@:")
        .inst("getAdvancements:forCGGlyphs:count:", f_get_adv as *const (), "v@:^{CGSize=dd}r^Sq")
        .inst("getBoundingRects:forCGGlyphs:count:", f_get_rects as *const (), "v@:^{CGRect=dddd}r^Sq")
        .inst("numberOfGlyphs", f_glyphs as *const (), "q@:")
        .inst("isFixedPitch", f_fixed as *const (), "B@:")
        .inst("fontDescriptor", f_descriptor as *const (), "@@:")
        .inst("coveredCharacterSet", f_charset as *const (), "@@:")
        .inst("screenFont", f_self as *const (), "@@:")
        .inst("printerFont", f_self as *const (), "@@:")
        .inst("screenFontWithRenderingMode:", f_self1 as *const (), "@@:Q")
        .inst("verticalFont", f_self as *const (), "@@:")
        .inst("isVertical", ret_no as *const (), "B@:")
        .inst("renderingMode", ret_zero as *const (), "Q@:")
        .inst("textTransform", ret_zero as *const (), "@@:")
        .inst("matrix", f_matrix as *const (), "r^d@:")
        .inst("mostCompatibleStringEncoding", f_encoding as *const (), "Q@:")
        .inst("fontWithSize:", f_with_size as *const (), "@@:d")
        .inst("set", f_set as *const (), "v@:")
        .inst("setInContext:", f_set_in as *const (), "v@:@")
        .inst("copyWithZone:", f_copy as *const (), "@@:^v")
        .inst("encodeWithCoder:", nop1 as *const (), "v@:@");
    let fid = unsafe { ct::CTFontGetTypeID() };
    cf::set_toll_free_class(fid as u16, font.cls, 0);

    let desc = Class::new("NSFontDescriptor", "NSObject")
        .meta("fontDescriptorWithName:size:", d_name as *const (), "@@:@d")
        .meta("fontDescriptorWithFontAttributes:", d_attrs as *const (), "@@:@")
        .meta("preferredFontDescriptorForTextStyle:options:", d_style as *const (), "@@:@@")
        .inst("initWithFontAttributes:", d_init_attrs as *const (), "@@:@")
        .inst("objectForKey:", d_key as *const (), "@@:@")
        .inst("fontAttributes", d_all as *const (), "@@:")
        .inst("pointSize", d_size as *const (), "d@:")
        .inst("postscriptName", d_ps as *const (), "@@:")
        .inst("symbolicTraits", ret_zero as *const (), "I@:")
        .inst("fontDescriptorWithSymbolicTraits:", f_self1 as *const (), "@@:I")
        .inst("fontDescriptorWithSize:", d_with_size as *const (), "@@:d")
        .inst("fontDescriptorByAddingAttributes:", f_self1 as *const (), "@@:@")
        .inst("fontDescriptorWithFace:", f_self1 as *const (), "@@:@")
        .inst("fontDescriptorWithFamily:", d_with_family as *const (), "@@:@")
        .inst("fontDescriptorWithDesign:", f_self1 as *const (), "@@:@")
        .inst("matchingFontDescriptorsWithMandatoryKeys:", d_matching as *const (), "@@:@")
        .inst("matchingFontDescriptorWithMandatoryKeys:", f_self1 as *const (), "@@:@")
        .inst("requiresFontAssetRequest", ret_no as *const (), "B@:")
        .inst("copyWithZone:", f_copy as *const (), "@@:^v");
    let did = unsafe { ct::CTFontDescriptorGetTypeID() };
    cf::set_toll_free_class(did as u16, desc.cls, 0);

    let _ = root("NSFontManager")
        .meta("sharedFontManager", fm_shared as *const (), "@@:")
        .meta("setFontManagerFactory:", nop1 as *const (), "v@:#")
        .meta("setFontPanelFactory:", nop1 as *const (), "v@:#")
        .inst("availableFonts", fm_fonts as *const (), "@@:")
        .inst("availableFontFamilies", fm_families as *const (), "@@:")
        .inst("availableMembersOfFontFamily:", fm_members as *const (), "@@:@")
        .inst("convertFont:toHaveTrait:", fm_trait as *const (), "@@:@Q")
        .inst("convertFont:toNotHaveTrait:", fm_trait as *const (), "@@:@Q")
        .inst("convertFont:toFamily:", fm_to_family as *const (), "@@:@@")
        .inst("convertFont:toSize:", fm_to_size as *const (), "@@:@d")
        .inst("convertWeight:ofFont:", fm_weight as *const (), "@@:B@")
        .inst("fontWithFamily:traits:weight:size:", fm_family as *const (), "@@:@Qqd")
        .inst("traitsOfFont:", fm_traits_of as *const (), "Q@:@")
        .inst("weightOfFont:", fm_weight_of as *const (), "q@:@")
        .inst("localizedNameForFamily:face:", fm_loc_name as *const (), "@@:@@")
        .inst("setSelectedFont:isMultiple:", nop as *const (), "v@:@B")
        .inst("selectedFont", ret_zero as *const (), "@@:")
        .inst("setTarget:", nop1 as *const (), "v@:@")
        .inst("setAction:", nop1 as *const (), "v@::")
        .inst("orderFrontFontPanel:", nop1 as *const (), "v@:@")
        .inst("fontPanel:", ret_zero1 as *const (), "@@:B");
}

unsafe extern "C" fn ret_zero1(_: u64, _: u64, _: u64) -> u64 { 0 }
unsafe extern "C" fn c_named(_: u64, _: u64, name: u64, size: f64) -> u64 {
    let n = text(name);
    if n.is_empty() {
        return 0;
    }
    ctf(&n, size)
}
unsafe extern "C" fn c_named_matrix(_: u64, _: u64, name: u64, m: *const f64) -> u64 {
    let size = if m.is_null() { 12.0 } else { unsafe { *m } };
    ctf(&text(name), size)
}
unsafe extern "C" fn c_desc(_: u64, _: u64, desc: u64, size: f64) -> u64 {
    if desc == 0 {
        return 0;
    }
    let f = unsafe { ct::CTFontCreateWithFontDescriptor(desc as cf::CFTypeRef, size, std::ptr::null()) };
    objc::push_autorelease(f as u64)
}
unsafe extern "C" fn c_desc_xf(c: u64, s: u64, desc: u64, _xf: u64) -> u64 { unsafe { c_desc(c, s, desc, 0.0) } }
unsafe extern "C" fn c_system(_: u64, _: u64, size: f64) -> u64 { system_font(size, 0.0) }
unsafe extern "C" fn c_system_weight(_: u64, _: u64, size: f64, w: f64) -> u64 { system_font(size, w) }
unsafe extern "C" fn c_system_weight_width(_: u64, _: u64, size: f64, w: f64, _width: f64) -> u64 { system_font(size, w) }
unsafe extern "C" fn c_bold(_: u64, _: u64, size: f64) -> u64 { system_font(size, 0.6) }
unsafe extern "C" fn c_mono(_: u64, _: u64, size: f64, _w: f64) -> u64 { mono_font(size) }
unsafe extern "C" fn c_mono1(_: u64, _: u64, size: f64) -> u64 { mono_font(size) }
unsafe extern "C" fn c_size13(_: u64, _: u64) -> f64 { 13.0 }
unsafe extern "C" fn c_size11(_: u64, _: u64) -> f64 { 11.0 }
unsafe extern "C" fn c_size10(_: u64, _: u64) -> f64 { 10.0 }
unsafe extern "C" fn c_size_for(_: u64, _: u64, cs: u64) -> f64 {
    match cs {
        1 => 11.0,
        2 => 9.0,
        3 => 15.0,
        _ => 13.0,
    }
}
fn style_size(style: &str) -> (f64, f64) {
    match style {
        "NSCTFontUIFontLargeTitle" | ".AppleSystemUIFontLargeTitle" => (26.0, 0.0),
        "NSCTFontUIFontTitle1" => (22.0, 0.0),
        "NSCTFontUIFontTitle2" => (17.0, 0.0),
        "NSCTFontUIFontTitle3" => (15.0, 0.0),
        "NSCTFontUIFontHeadline" => (13.0, 0.6),
        "NSCTFontUIFontSubheadline" => (11.0, 0.0),
        "NSCTFontUIFontCallout" => (12.0, 0.0),
        "NSCTFontUIFontFootnote" => (10.0, 0.0),
        "NSCTFontUIFontCaption1" => (10.0, 0.0),
        "NSCTFontUIFontCaption2" => (10.0, 0.0),
        _ => (13.0, 0.0),
    }
}
unsafe extern "C" fn c_text_style(_: u64, _: u64, style: u64, _opts: u64) -> u64 {
    let (s, w) = style_size(&text(style));
    system_font(s, w)
}
unsafe extern "C" fn f_name(this: u64, _: u64) -> u64 { copy_string(ct::CTFontCopyPostScriptName, this) }
unsafe extern "C" fn f_family(this: u64, _: u64) -> u64 { copy_string(ct::CTFontCopyFamilyName, this) }
unsafe extern "C" fn f_display(this: u64, _: u64) -> u64 { copy_string(ct::CTFontCopyDisplayName, this) }
unsafe extern "C" fn f_size(this: u64, _: u64) -> f64 { unsafe { ct::CTFontGetSize(this as cf::CFTypeRef) } }
unsafe extern "C" fn f_asc(this: u64, _: u64) -> f64 { unsafe { ct::CTFontGetAscent(this as cf::CFTypeRef) } }
unsafe extern "C" fn f_desc(this: u64, _: u64) -> f64 { -unsafe { ct::CTFontGetDescent(this as cf::CFTypeRef) } }
unsafe extern "C" fn f_lead(this: u64, _: u64) -> f64 { unsafe { ct::CTFontGetLeading(this as cf::CFTypeRef) } }
unsafe extern "C" fn f_cap(this: u64, _: u64) -> f64 { unsafe { ct::CTFontGetCapHeight(this as cf::CFTypeRef) } }
unsafe extern "C" fn f_x(this: u64, _: u64) -> f64 { unsafe { ct::CTFontGetXHeight(this as cf::CFTypeRef) } }
unsafe extern "C" fn f_ul_pos(this: u64, _: u64) -> f64 { unsafe { ct::CTFontGetUnderlinePosition(this as cf::CFTypeRef) } }
unsafe extern "C" fn f_ul_thick(this: u64, _: u64) -> f64 { unsafe { ct::CTFontGetUnderlineThickness(this as cf::CFTypeRef) } }
unsafe extern "C" fn f_italic(this: u64, _: u64) -> f64 { unsafe { ct::CTFontGetSlantAngle(this as cf::CFTypeRef) } }
unsafe extern "C" fn f_bbox(this: u64, _: u64) -> NSRect { unsafe { ct::CTFontGetBoundingBox(this as cf::CFTypeRef) } }
unsafe extern "C" fn f_glyph_rect(this: u64, _: u64, g: u32) -> NSRect {
    let glyph = g as u16;
    let mut r = zero_rect();
    unsafe { ct::CTFontGetBoundingRectsForGlyphs(this as cf::CFTypeRef, 0, &glyph, &mut r, 1) };
    r
}
unsafe extern "C" fn f_advance(this: u64, _: u64, g: u32) -> NSSize {
    let glyph = g as u16;
    let mut s = size(0.0, 0.0);
    unsafe { ct::CTFontGetAdvancesForGlyphs(this as cf::CFTypeRef, 0, &glyph, &mut s, 1) };
    s
}
unsafe extern "C" fn f_max_adv(this: u64, _: u64) -> NSSize {
    let r = unsafe { ct::CTFontGetBoundingBox(this as cf::CFTypeRef) };
    size(r.size.width, 0.0)
}
unsafe extern "C" fn f_get_adv(this: u64, _: u64, out: *mut NSSize, glyphs: *const u16, n: i64) {
    if out.is_null() || glyphs.is_null() {
        return;
    }
    unsafe { ct::CTFontGetAdvancesForGlyphs(this as cf::CFTypeRef, 0, glyphs, out, n.max(0) as isize) };
}
unsafe extern "C" fn f_get_rects(this: u64, _: u64, out: *mut NSRect, glyphs: *const u16, n: i64) {
    if out.is_null() || glyphs.is_null() {
        return;
    }
    unsafe { ct::CTFontGetBoundingRectsForGlyphs(this as cf::CFTypeRef, 0, glyphs, out, n.max(0) as isize) };
}
unsafe extern "C" fn f_glyphs(this: u64, _: u64) -> i64 { unsafe { ct::CTFontGetGlyphCount(this as cf::CFTypeRef) as i64 } }
unsafe extern "C" fn f_fixed(this: u64, _: u64) -> u64 {
    let t = unsafe { ct::CTFontGetSymbolicTraits(this as cf::CFTypeRef) };
    yes(t & (1 << 10) != 0)
}
unsafe extern "C" fn f_descriptor(this: u64, _: u64) -> u64 {
    let d = unsafe { ct::CTFontCopyFontDescriptor(this as cf::CFTypeRef) };
    objc::push_autorelease(d as u64)
}
unsafe extern "C" fn f_charset(this: u64, _: u64) -> u64 {
    let c = unsafe { ct::CTFontCopyCharacterSet(this as cf::CFTypeRef) };
    objc::push_autorelease(c as u64)
}
unsafe extern "C" fn f_self(this: u64, _: u64) -> u64 { this }
unsafe extern "C" fn f_self1(this: u64, _: u64, _: u64) -> u64 { this }
unsafe extern "C" fn f_matrix(this: u64, _: u64) -> *const f64 {
    thread_local! {
        static M: std::cell::Cell<[f64; 6]> = const { std::cell::Cell::new([0.0; 6]) };
    }
    let s = unsafe { ct::CTFontGetSize(this as cf::CFTypeRef) };
    M.with(|m| {
        m.set([s, 0.0, 0.0, s, 0.0, 0.0]);
        m.as_ptr() as *const f64
    })
}
unsafe extern "C" fn f_encoding(_: u64, _: u64) -> u64 { 4 }
unsafe extern "C" fn f_with_size(this: u64, _: u64, s: f64) -> u64 {
    let f = unsafe { ct::CTFontCreateCopyWithAttributes(this as cf::CFTypeRef, s, std::ptr::null(), std::ptr::null()) };
    objc::push_autorelease(f as u64)
}
unsafe extern "C" fn f_set(this: u64, _: u64) {
    let ctx = super::graphics::current_cg();
    if ctx.is_null() {
        return;
    }
    let size = unsafe { ct::CTFontGetSize(this as cf::CFTypeRef) };
    let g = unsafe { ct::CTFontCopyGraphicsFont(this as cf::CFTypeRef, std::ptr::null_mut()) };
    unsafe {
        crate::frameworks::coregraphics::cg::context::CGContextSetFont(ctx, g);
        crate::frameworks::coregraphics::cg::context::CGContextSetFontSize(ctx, size);
    }
    if !g.is_null() {
        cf::release(g);
    }
}
unsafe extern "C" fn f_set_in(this: u64, s: u64, _ctx: u64) { unsafe { f_set(this, s) } }
unsafe extern "C" fn f_copy(this: u64, _: u64, _: u64) -> u64 {
    cf::retain(this as cf::CFTypeRef);
    this
}

unsafe extern "C" fn d_name(_: u64, _: u64, name: u64, size: f64) -> u64 {
    let d = unsafe { ct::CTFontDescriptorCreateWithNameAndSize(name as cf::CFTypeRef, size) };
    objc::push_autorelease(d as u64)
}
unsafe extern "C" fn d_attrs(_: u64, _: u64, attrs: u64) -> u64 {
    let d = unsafe { ct::CTFontDescriptorCreateWithAttributes(attrs as cf::CFTypeRef) };
    objc::push_autorelease(d as u64)
}
unsafe extern "C" fn d_init_attrs(_: u64, _: u64, attrs: u64) -> u64 {
    unsafe { ct::CTFontDescriptorCreateWithAttributes(attrs as cf::CFTypeRef) as u64 }
}
unsafe extern "C" fn d_style(_: u64, _: u64, style: u64, _o: u64) -> u64 {
    let (s, _) = style_size(&text(style));
    let n = bridge::str_new(".AppleSystemUIFont", false);
    let d = unsafe { ct::CTFontDescriptorCreateWithNameAndSize(n, s) };
    cf::release(n);
    objc::push_autorelease(d as u64)
}
unsafe extern "C" fn d_key(this: u64, _: u64, key: u64) -> u64 {
    let v = unsafe { ct::CTFontDescriptorCopyAttribute(this as cf::CFTypeRef, key as cf::CFTypeRef) };
    if v.is_null() { 0 } else { objc::push_autorelease(v as u64) }
}
unsafe extern "C" fn d_all(this: u64, _: u64) -> u64 {
    let v = unsafe { ct::CTFontDescriptorCopyAttributes(this as cf::CFTypeRef) };
    if v.is_null() { 0 } else { objc::push_autorelease(v as u64) }
}
unsafe extern "C" fn d_size(this: u64, _: u64) -> f64 {
    let k = bridge::str_new("NSFontSizeAttribute", false);
    let v = unsafe { ct::CTFontDescriptorCopyAttribute(this as cf::CFTypeRef, k) };
    cf::release(k);
    let s = bridge::num_as_f64(v).unwrap_or(0.0);
    if !v.is_null() {
        cf::release(v);
    }
    s
}
unsafe extern "C" fn d_ps(this: u64, _: u64) -> u64 {
    let k = bridge::str_new("NSFontNameAttribute", false);
    let v = unsafe { ct::CTFontDescriptorCopyAttribute(this as cf::CFTypeRef, k) };
    cf::release(k);
    if v.is_null() { 0 } else { objc::push_autorelease(v as u64) }
}
unsafe extern "C" fn d_with_size(this: u64, s: u64, sz: f64) -> u64 {
    let name = unsafe { d_ps(this, s) };
    unsafe { d_name(0, 0, if name != 0 { name } else { ns(".AppleSystemUIFont") }, sz) }
}
unsafe extern "C" fn d_with_family(this: u64, _: u64, fam: u64) -> u64 {
    let sz = unsafe { d_size(this, 0) };
    unsafe { d_name(0, 0, fam, sz) }
}
unsafe extern "C" fn d_matching(this: u64, _: u64, _keys: u64) -> u64 { array_of(&[this]) }

unsafe extern "C" fn fm_shared(cls: u64, _: u64) -> u64 {
    static FM: OnceLock<u64> = OnceLock::new();
    *FM.get_or_init(|| unsafe { objc::msg_send(cls, "new", &[]) })
}
unsafe extern "C" fn fm_fonts(_: u64, _: u64) -> u64 {
    let f = unsafe { ct::CTFontManagerCopyAvailableFontFamilyNames() };
    objc::push_autorelease(f as u64)
}
unsafe extern "C" fn fm_families(s: u64, c: u64) -> u64 { unsafe { fm_fonts(s, c) } }
unsafe extern "C" fn fm_members(_: u64, _: u64, fam: u64) -> u64 {
    // [[postscriptName, faceName, weight, traits]]
    let entry = array_of(&[fam, ns("Regular"), bridge::num_i64(5) as u64, bridge::num_i64(0) as u64]);
    array_of(&[entry])
}
unsafe extern "C" fn fm_trait(_: u64, _: u64, font: u64, traits: u64) -> u64 {
    let size = if font != 0 { unsafe { ct::CTFontGetSize(font as cf::CFTypeRef) } } else { 13.0 };
    if traits & 2 != 0 { system_font(size, 0.6) } else { font }
}
unsafe extern "C" fn fm_to_family(_: u64, _: u64, font: u64, fam: u64) -> u64 {
    let size = if font != 0 { unsafe { ct::CTFontGetSize(font as cf::CFTypeRef) } } else { 13.0 };
    ctf(&text(fam), size)
}
unsafe extern "C" fn fm_to_size(_: u64, _: u64, font: u64, s: f64) -> u64 {
    if font == 0 {
        return system_font(s, 0.0);
    }
    let f = unsafe { ct::CTFontCreateCopyWithAttributes(font as cf::CFTypeRef, s, std::ptr::null(), std::ptr::null()) };
    objc::push_autorelease(f as u64)
}
unsafe extern "C" fn fm_weight(_: u64, _: u64, _up: u64, font: u64) -> u64 { font }
unsafe extern "C" fn fm_family(_: u64, _: u64, fam: u64, traits: u64, weight: i64, size: f64) -> u64 {
    let n = text(fam);
    if n.is_empty() || n.starts_with('.') || n == "System Font" {
        return system_font(size, if traits & 2 != 0 || weight >= 9 { 0.6 } else { 0.0 });
    }
    ctf(&n, size)
}
unsafe extern "C" fn fm_traits_of(_: u64, _: u64, font: u64) -> u64 {
    if font == 0 {
        return 0;
    }
    let t = unsafe { ct::CTFontGetSymbolicTraits(font as cf::CFTypeRef) } as u64;
    (t & 1) | ((t & 2) >> 1 << 1)
}
unsafe extern "C" fn fm_weight_of(_: u64, _: u64, font: u64) -> i64 {
    if font == 0 {
        return 5;
    }
    let t = unsafe { ct::CTFontGetSymbolicTraits(font as cf::CFTypeRef) };
    if t & 2 != 0 { 9 } else { 5 }
}
unsafe extern "C" fn fm_loc_name(_: u64, _: u64, fam: u64, _face: u64) -> u64 { fam }

#[allow(dead_code)]
fn _unused(_: CGPoint) {}
