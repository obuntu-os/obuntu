//! More of Core Text's fonts: glyphs by name (the `post` table), every font of a file, copies of
//! descriptors with other attributes, and where glyphs stand in text that runs down.

use crate::ct_font::*;
use crate::types::*;
use obuntu_abi_darwin::cf::*;
use obuntu_abi_darwin::cf_extra::K_CF_TYPE_ARRAY_CALLBACKS;
use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::Arc;

/// The names the Macintosh's 258 glyphs have, in their order.
const MAC: &str = ".notdef .null nonmarkingreturn space exclam quotedbl numbersign dollar percent ampersand quotesingle parenleft parenright asterisk plus comma hyphen period slash zero one two three four five six seven eight nine colon semicolon less equal greater question at A B C D E F G H I J K L M N O P Q R S T U V W X Y Z bracketleft backslash bracketright asciicircum underscore grave a b c d e f g h i j k l m n o p q r s t u v w x y z braceleft bar braceright asciitilde Adieresis Aring Ccedilla Eacute Ntilde Odieresis Udieresis aacute agrave acircumflex adieresis atilde aring ccedilla eacute egrave ecircumflex edieresis iacute igrave icircumflex idieresis ntilde oacute ograve ocircumflex odieresis otilde uacute ugrave ucircumflex udieresis dagger degree cent sterling section bullet paragraph germandbls registered copyright trademark acute dieresis notequal AE Oslash infinity plusminus lessequal greaterequal yen mu partialdiff summation product pi integral ordfeminine ordmasculine Omega ae oslash questiondown exclamdown logicalnot radical florin approxequal Delta guillemotleft guillemotright ellipsis nonbreakingspace Agrave Atilde Otilde OE oe endash emdash quotedblleft quotedblright quoteleft quoteright divide lozenge ydieresis Ydieresis fraction currency guilsinglleft guilsinglright fi fl daggerdbl periodcentered quotesinglbase quotedblbase perthousand Acircumflex Ecircumflex Aacute Edieresis Egrave Iacute Icircumflex Idieresis Igrave Oacute Ocircumflex apple Ograve Uacute Ucircumflex Ugrave dotlessi circumflex tilde macron breve dotaccent ring cedilla hungarumlaut ogonek caron Lslash lslash Scaron scaron Zcaron zcaron brokenbar Eth eth Yacute yacute Thorn thorn minus multiply onesuperior twosuperior threesuperior onehalf onequarter threequarters franc Gbreve gbreve Idotaccent Scedilla scedilla Cacute cacute Ccaron ccaron dcroat";

fn word(b: &[u8], at: usize) -> Option<u16> {
    b.get(at..at + 2).map(|b| u16::from_be_bytes([b[0], b[1]]))
}
/// The names of a font's glyphs, by number; none when it does not say.
fn names(f: &SfntFont) -> Vec<String> {
    const POST: u32 = u32::from_be_bytes(*b"post");
    let Some(t) = f.table_slice(POST) else { return Vec::new() };
    let mac: Vec<&str> = MAC.split(' ').collect();
    match (word(t, 0), word(t, 2)) {
        (Some(1), _) => mac.iter().map(|s| s.to_string()).collect(),
        (Some(2), Some(0)) => {
            const HEAD: usize = 32;
            let n = word(t, HEAD).unwrap_or(0) as usize;
            let mut own = Vec::new();
            let mut at = HEAD + 2 + n * 2;
            while let Some(&len) = t.get(at) {
                let Some(s) = t.get(at + 1..at + 1 + len as usize) else { break };
                own.push(String::from_utf8_lossy(s).into_owned());
                at += 1 + len as usize;
            }
            (0..n).map(|g| match word(t, HEAD + 2 + g * 2).unwrap_or(0) as usize {
                i if i < mac.len() => mac[i].to_owned(),
                i => own.get(i - mac.len()).cloned().unwrap_or_default(),
            }).collect()
        }
        _ => Vec::new(),
    }
}
fn cf(s: &str) -> *mut c_void {
    obuntu_abi_darwin::cf_extra::new_cf_string_from_str(s)
}
fn name_in(f: &SfntFont, g: u16) -> *mut c_void {
    match names(f).get(g as usize).filter(|n| !n.is_empty()) {
        Some(n) => cf(n),
        None if g < f.num_glyphs => cf(&format!("gid{g}")),
        None => std::ptr::null_mut(),
    }
}
extern "C" fn name_of_glyph(font: *const c_void, g: u16) -> *mut c_void {
    name_in(&resolve_ct_font(font).sfnt, g)
}
extern "C" fn cg_name_of_glyph(font: *const c_void, g: u16) -> *mut c_void {
    let t = cg_font_sfnt(font);
    t.map_or(std::ptr::null_mut(), |f| name_in(&f, g))
}
extern "C" fn glyph_of_name(font: *const c_void, name: *const c_void) -> u16 {
    let Some(n) = read_cf_or_ns_string(name) else { return 0 };
    let f = resolve_ct_font(font).sfnt;
    names(&f).iter().position(|x| *x == n).map_or_else(|| f.glyph_id_for_name(&n), |g| g as u16)
}

/// A descriptor of each font in the bytes of a file, which may hold several.
extern "C" fn all_from_data(data: *const c_void) -> *mut c_void {
    let bytes = read_cf_data_bytes(data);
    let all = cf_array_create_mutable(std::ptr::null(), 0, (&raw const K_CF_TYPE_ARRAY_CALLBACKS).cast());
    let long = |at: usize| bytes.get(at..at + 4).map(|b| u32::from_be_bytes(b.try_into().unwrap()) as usize);
    let faces: Vec<Option<usize>> = if bytes.starts_with(b"ttcf") { (0..long(8).unwrap_or(0).min(256)).map(|i| long(12 + i * 4)).collect() } else { vec![None] };
    for at in faces {
        // One of several is made the first, which is the one that is read.
        let own = match at {
            Some(at) => {
                let mut b = bytes.clone();
                b[12..16].copy_from_slice(&(at as u32).to_be_bytes());
                b
            }
            None => bytes.clone(),
        };
        if let Some(f) = SfntFont::from_bytes(own, "WebFont", String::new()) {
            cf_array_append_value(all, descriptor_of(Arc::new(f), 13.0));
        }
    }
    all
}

/// The same font with some of what it says changed.
extern "C" fn copy_with(old: *const c_void, attributes: *const c_void) -> *mut c_void {
    let had = ct_font_descriptor_copy_attributes(old);
    let both = obuntu_abi_darwin::cf_fd::cf_dict_create_mutable_copy(std::ptr::null(), 0, had);
    let n = cf_dict_get_count(attributes).max(0) as usize;
    let (mut keys, mut values) = (vec![std::ptr::null::<c_void>(); n], vec![std::ptr::null::<c_void>(); n]);
    obuntu_abi_darwin::cf_extra::cf_dictionary_get_keys_and_values(attributes, keys.as_mut_ptr(), values.as_mut_ptr());
    let mut other_font = false;
    for (k, v) in keys.iter().zip(&values) {
        other_font |= read_cf_or_ns_string(*k).is_some_and(|k| matches!(k.as_str(), "NSFontNameAttribute" | "NSFontFamilyAttribute" | "NSFontFaceAttribute"));
        cf_dict_set_value(both, *k, *v);
    }
    if !other_font {
        // One made from bytes is known by no name, and is kept as it is.
        let mut size = 0.0f64;
        let key = cf("NSFontSizeAttribute");
        let given = cf_dict_get_value(both, key);
        const DOUBLE: isize = 13;
        if !given.is_null() {
            cf_number_get_value(given, DOUBLE, (&raw mut size).cast());
        }
        if let Some(f) = descriptor_font(old) {
            return descriptor_of(f, if size > 0.0 { size } else { 13.0 });
        }
    }
    ct_font_descriptor_create_with_attributes(both)
}

/// How far each glyph moves from where it stands in a line to where it stands in a column: half
/// its width to the left, and down by its height or what the font says of it.
extern "C" fn to_vertical(font: *const c_void, glyphs: *const u16, to: *mut CGSize, n: isize) {
    if glyphs.is_null() || to.is_null() {
        return;
    }
    const VORG: u32 = u32::from_be_bytes(*b"VORG");
    let f = resolve_ct_font(font);
    let scale = f.size_pt / f.sfnt.units_per_em.max(1) as f64;
    let t = f.sfnt.table_slice(VORG);
    let usual = t.and_then(|t| word(t, 4)).map_or(f.sfnt.ascent as f64, |v| v as i16 as f64);
    for i in 0..n.max(0) as usize {
        // SAFETY: the caller's lists of `n`.
        unsafe {
            let g = *glyphs.add(i);
            let own = t.and_then(|t| (0..word(t, 6)? as usize).find(|&k| word(t, 8 + k * 4) == Some(g)).and_then(|k| word(t, 10 + k * 4)));
            let top = own.map_or(usual, |v| v as i16 as f64);
            *to.add(i) = CGSize { width: -(f.sfnt.advance_fu(g) as f64) * scale / 2.0, height: -top * scale };
        }
    }
}
/// `kCTVersionNumber10_15`, the last that has a number.
extern "C" fn version() -> u32 {
    0x000b_0000
}
use crate::counting::FONT;
extern "C" fn font_type() -> usize {
    FONT
}

pub fn register(syms: &mut HashMap<&'static str, usize>) {
    type P = *const c_void;
    let all: [(&'static str, P); 8] = [
        ("_CTFontCopyNameForGlyph", name_of_glyph as P),
        ("_CGFontCopyGlyphNameForGlyph", cg_name_of_glyph as P),
        ("_CTFontGetGlyphWithName", glyph_of_name as P),
        ("_CTFontManagerCreateFontDescriptorsFromData", all_from_data as P),
        ("_CTFontDescriptorCreateCopyWithAttributes", copy_with as P),
        ("_CTFontGetVerticalTranslationsForGlyphs", to_vertical as P),
        ("_CTGetCoreTextVersion", version as P),
        ("_CTFontGetTypeID", font_type as P),
    ];
    syms.extend(all.map(|(n, f)| (n, f as usize)));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn glyphs_have_names_and_are_found_by_them() {
        assert_eq!(MAC.split(' ').count(), 258);
        let f = ct_font_descriptor_create_with_name_and_size(cf("Liberation Sans"), 20.0);
        let font = ct_font_create_with_font_descriptor(f, 20.0, std::ptr::null());
        let sfnt = resolve_ct_font(font).sfnt;
        let g = sfnt.glyph_for_codepoint('ä' as u32);
        let n = read_cf_or_ns_string(name_of_glyph(font, g));
        if !names(&sfnt).is_empty() {
            assert_eq!(n.as_deref(), Some("adieresis"));
        }
        assert_eq!(glyph_of_name(font, cf("adieresis")), g);
        assert_eq!(obuntu_abi_darwin::cf_extra::cf_get_type_id(font), FONT);
    }
    #[test]
    fn a_glyph_stands_at_the_text_position() {
        let ink = |x: f64, y: f64| {
            let mut c = crate::context::CGContext::new(40, 40);
            let ctx = &raw mut c as *mut c_void;
            crate::cg_context_set_text_position(ctx, x, y);
            let font = ct_font_create_with_font_descriptor(ct_font_descriptor_create_with_name_and_size(cf("Liberation Sans"), 12.0), 12.0, std::ptr::null());
            let g = resolve_ct_font(font).sfnt.glyph_for_codepoint('g' as u32);
            ct_font_draw_glyphs(font, &g, &CGPoint { x: 0.0, y: 0.0 }, 1, ctx);
            let rows: Vec<usize> = (0..40).filter(|r| c.pixels()[r * 160..(r + 1) * 160].iter().any(|&b| b != 0)).collect();
            (rows[0], rows[rows.len() - 1])
        };
        let (a, b) = (ink(5.0, 10.0), ink(5.0, 20.0));
        assert_eq!((a.0.abs_diff(b.0), a.1.abs_diff(b.1)), (10, 10), "{a:?} {b:?}");
    }
    #[test]
    fn a_font_from_bytes_keeps_itself_at_another_size() {
        let raw = resolve_ct_font(std::ptr::null()).sfnt.raw.clone();
        let data = obuntu_abi_darwin::sysctl::cf_data_create(std::ptr::null(), raw.as_ptr(), raw.len() as isize);
        let all = all_from_data(data);
        assert!(cf_array_get_count(all) >= 1);
        let d = cf_array_get_value_at_index(all, 0);
        let size = 31.0f64;
        let a = cf_dict_create_mutable(std::ptr::null(), 0, std::ptr::null(), std::ptr::null());
        cf_dict_set_value(a, cf("NSFontSizeAttribute"), cf_number_create(std::ptr::null(), 13, (&raw const size).cast()));
        let c = copy_with(d, a);
        assert!(Arc::ptr_eq(&descriptor_font(d).unwrap(), &descriptor_font(c).unwrap()));
        assert_eq!(resolve_ct_font(ct_font_create_with_font_descriptor(c, 0.0, std::ptr::null())).size_pt, 31.0);
    }
}
