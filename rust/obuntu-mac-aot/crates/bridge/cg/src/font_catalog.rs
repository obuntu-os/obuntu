//! The fonts there are, for programs that look for one or list them: those installed, those a
//! program brought along, and the families every Mac has, each in the likeness of one of here.

use crate::ct_font::*;
use obuntu_abi_darwin::cf::*;
use obuntu_abi_darwin::cf_extra::{new_cf_string_from_str, K_CF_TYPE_ARRAY_CALLBACKS};
use obuntu_abi_darwin::sysctl::{cf_release, cf_retain};
use obuntu_bridge_wayland::text::{InstalledFont, TextEngine};
use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::{Arc, Mutex, OnceLock};

pub(crate) const ITALIC: u32 = 1;
pub(crate) const BOLD: u32 = 2;
pub(crate) const FIXED: u32 = 1 << 10;

/// One font, known without reading it.
#[derive(Debug, PartialEq, Clone)]
pub struct Face {
    pub family: String,
    pub style: String,
    pub postscript: String,
    pub traits: u32,
    pub path: String,
    /// It goes by a name that is not its own.
    pub stands_in: bool,
}
impl Face {
    fn of(f: &InstalledFont) -> Face {
        // Fontconfig's weights: 180 is demibold, from where a face counts as bold.
        let traits = if f.slant > 0 { ITALIC } else { 0 } | if f.weight >= 180 { BOLD } else { 0 } | if f.monospace { FIXED } else { 0 };
        Face { family: f.family.clone(), style: f.style.clone(), postscript: f.postscript_name.clone(), traits, path: f.path.clone(), stands_in: false }
    }
    /// Reads the font. One that stands in is told apart by nothing but its size and shapes.
    pub(crate) fn load(&self) -> Option<Arc<SfntFont>> {
        type Loaded = HashMap<(String, String), Arc<SfntFont>>;
        static LOADED: Mutex<Option<Loaded>> = Mutex::new(None);
        let key = (self.path.clone(), self.postscript.clone());
        if let Some(f) = lock(&LOADED).get_or_insert_default().get(&key) {
            return Some(f.clone());
        }
        let f = load_sfnt_from_path(&self.path, &self.family)?;
        let f = if self.stands_in {
            let mut f = (*f).clone();
            (f.family_name, f.style_name, f.postscript_name) = (self.family.clone(), self.style.clone(), self.postscript.clone());
            f.full_name = if self.style == "Regular" { self.family.clone() } else { format!("{} {}", self.family, self.style) };
            Arc::new(f)
        } else {
            f
        };
        lock(&LOADED).get_or_insert_default().insert(key, f.clone());
        Some(f)
    }
}
fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// The families that come with every Mac and what they are like.
const MAC: [(&str, &str); 24] = [
    ("Menlo", "monospace"),
    ("Monaco", "monospace"),
    ("SF Mono", "monospace"),
    ("Courier", "monospace"),
    ("Courier New", "monospace"),
    ("Andale Mono", "monospace"),
    ("Helvetica", "sans-serif"),
    ("Helvetica Neue", "sans-serif"),
    ("Arial", "sans-serif"),
    ("SF Pro", "sans-serif"),
    ("SF Pro Text", "sans-serif"),
    ("SF Pro Display", "sans-serif"),
    ("Avenir", "sans-serif"),
    ("Avenir Next", "sans-serif"),
    ("Geneva", "sans-serif"),
    ("Lucida Grande", "sans-serif"),
    ("Verdana", "sans-serif"),
    ("Tahoma", "sans-serif"),
    ("Trebuchet MS", "sans-serif"),
    ("Times", "serif"),
    ("Times New Roman", "serif"),
    ("Georgia", "serif"),
    ("Palatino", "serif"),
    ("New York", "serif"),
];
fn installed() -> &'static [Arc<Face>] {
    static ALL: OnceLock<Vec<Arc<Face>>> = OnceLock::new();
    ALL.get_or_init(|| {
        let engine = TextEngine::global();
        // A file with several fonts in it is read as its first.
        let mut seen = std::collections::HashSet::new();
        let mut all: Vec<Arc<Face>> = engine.installed_fonts().iter().filter(|f| !f.path.ends_with(".ttc") && !f.path.ends_with(".otc") || seen.insert(f.path.clone())).map(|f| Arc::new(Face::of(f))).collect();
        for (family, like) in MAC {
            if all.iter().any(|f| f.family.eq_ignore_ascii_case(family)) {
                continue;
            }
            for (style, how, traits) in [("Regular", "", 0), ("Bold", ":bold", BOLD), ("Italic", ":italic", ITALIC), ("Bold Italic", ":bold:italic", BOLD | ITALIC)] {
                let Some(path) = engine.resolve_font_path(&format!("{like}{how}")) else { continue };
                let plain = family.replace(' ', "");
                let postscript = if style == "Regular" { if like == "monospace" { format!("{plain}-Regular") } else { plain } } else { format!("{plain}-{}", style.replace(' ', "")) };
                let fixed = if like == "monospace" { FIXED } else { 0 };
                all.push(Arc::new(Face { family: family.into(), style: style.into(), postscript, traits: traits | fixed, path, stands_in: true }));
            }
        }
        all.sort_by(|a, b| a.family.to_lowercase().cmp(&b.family.to_lowercase()));
        all
    })
}
/// The fonts this program brought along.
static OWN: Mutex<Vec<Arc<Face>>> = Mutex::new(Vec::new());
pub(crate) fn faces() -> Vec<Arc<Face>> {
    lock(&OWN).iter().chain(installed()).cloned().collect()
}

/// What a descriptor asks of a font; what it does not say does not matter.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Asked {
    pub family: Option<String>,
    pub postscript: Option<String>,
    pub style: Option<String>,
    pub traits: Option<u32>,
}
impl Asked {
    fn is_like(&self, f: &Face) -> bool {
        let same = |a: &Option<String>, b: &str| a.as_ref().is_none_or(|a| a.eq_ignore_ascii_case(b));
        same(&self.family, &f.family) && same(&self.postscript, &f.postscript) && same(&self.style, &f.style) && self.traits.is_none_or(|t| f.traits & t == t & (ITALIC | BOLD | FIXED))
    }
}
/// The fonts a descriptor may mean, the plainest first.
pub(crate) fn matching(a: &Asked) -> Vec<Arc<Face>> {
    let mut all: Vec<_> = faces().into_iter().filter(|f| a.is_like(f)).collect();
    all.sort_by_key(|f| (f.traits & !a.traits.unwrap_or(0) & (ITALIC | BOLD), !matches!(f.style.as_str(), "Regular" | "Book" | "Roman")));
    all
}

// ---------------------------------------------------------------- Core Text's functions

type P = *const c_void;
type Id = *mut c_void;
fn array(all: impl IntoIterator<Item = Id>) -> Id {
    let a = cf_array_create_mutable(std::ptr::null(), 0, (&raw const K_CF_TYPE_ARRAY_CALLBACKS).cast());
    for o in all {
        cf_array_append_value(a, o);
        cf_release(o);
    }
    a
}
fn sorted(mut names: Vec<String>) -> Id {
    names.sort_by_key(|n| n.to_lowercase());
    names.dedup();
    array(names.iter().map(|n| new_cf_string_from_str(n)))
}
extern "C" fn families() -> Id {
    sorted(faces().iter().map(|f| f.family.clone()).collect())
}
extern "C" fn postscript_names() -> Id {
    sorted(faces().iter().map(|f| f.postscript.clone()).collect())
}
fn url(path: &str) -> Id {
    obuntu_abi_darwin::cf::cf_url_create_from_fs_rep(std::ptr::null(), path.as_ptr(), path.len() as isize, false)
}
extern "C" fn urls() -> Id {
    let mut all: Vec<String> = faces().iter().map(|f| f.path.clone()).collect();
    all.sort();
    all.dedup();
    array(all.iter().map(|p| url(p)))
}

/// A collection is the list of the descriptors of its fonts.
extern "C" fn collection_all(_options: P) -> Id {
    array(faces().into_iter().map(|f| descriptor_of_face(f, 0.0)))
}
extern "C" fn collection_of(queries: P, _options: P) -> Id {
    let n = if queries.is_null() { 0 } else { cf_array_get_count(queries) };
    let mut all: Vec<Id> = Vec::new();
    for i in 0..n {
        let found = matching_descriptors(cf_array_get_value_at_index(queries, i), std::ptr::null());
        if !found.is_null() {
            all.extend((0..cf_array_get_count(found)).map(|k| cf_retain(cf_array_get_value_at_index(found, k) as Id)));
            cf_release(found);
        }
    }
    array(all)
}
extern "C" fn collection_copy(of: P, queries: P, options: P) -> Id {
    let more = collection_of(queries, options);
    let both: Vec<Id> = [of, more as P].iter().filter(|c| !c.is_null()).flat_map(|&c| (0..cf_array_get_count(c)).map(move |i| cf_retain(cf_array_get_value_at_index(c, i) as Id))).collect();
    cf_release(more);
    array(both)
}
extern "C" fn collection_descriptors(c: P) -> Id {
    if c.is_null() || cf_array_get_count(c) == 0 { std::ptr::null_mut() } else { obuntu_abi_darwin::cf_fd::cf_array_create_copy(std::ptr::null(), c) }
}
/// The fonts of a family among those of a collection.
extern "C" fn collection_family(_collection: P, family: P, _options: P) -> Id {
    let Some(family) = read_cf_or_ns_string(family) else { return std::ptr::null_mut() };
    let all = matching(&Asked { family: Some(family), ..Default::default() });
    if all.is_empty() { std::ptr::null_mut() } else { array(all.into_iter().map(|f| descriptor_of_face(f, 0.0))) }
}
extern "C" fn collection_sorted(c: P, order: P, context: P) -> Id {
    let mut all: Vec<P> = if c.is_null() { Vec::new() } else { (0..cf_array_get_count(c)).map(|i| cf_array_get_value_at_index(c, i)).collect() };
    if !order.is_null() {
        all.sort_by(|a, b| (obuntu_abi_darwin::guest_call::call_c(order as usize, &[*a as u64, *b as u64, context as u64]) as i32 as i64).cmp(&0));
    }
    if all.is_empty() { std::ptr::null_mut() } else { array(all.into_iter().map(|d| cf_retain(d as Id))) }
}
/// Every font like a descriptor, or null when there is none.
pub(crate) extern "C" fn matching_descriptors(d: P, _mandatory: P) -> Id {
    let all: Vec<Id> = match descriptor_asks(d) {
        // One that is a certain font is like that alone.
        None if !d.is_null() => vec![cf_retain(d as Id)],
        a => {
            let size = descriptor_size(d);
            matching(&a.unwrap_or_default()).into_iter().map(|f| descriptor_of_face(f, size)).collect()
        }
    };
    if all.is_empty() { std::ptr::null_mut() } else { array(all) }
}
/// The font most like a descriptor. What is mandatory has to be so; without that anything goes.
extern "C" fn matching_descriptor(d: P, mandatory: P) -> Id {
    let Some(a) = descriptor_asks(d) else { return cf_retain(d as Id) };
    let size = descriptor_size(d);
    if let Some(f) = matching(&a).into_iter().next() {
        return descriptor_of_face(f, size);
    }
    let bound = !mandatory.is_null() && obuntu_abi_darwin::cf::cf_set_get_count(mandatory) > 0;
    if bound { std::ptr::null_mut() } else { ct_font_descriptor_create_with_name_and_size(new_cf_string_from_str(a.family.or(a.postscript).as_deref().unwrap_or("Helvetica")), size) }
}

// ---------------------------------------------------------------- Fonts a program brings

const NO_FILE: isize = 101;
const NOT_A_FONT: isize = 103;
const KNOWN_ALREADY: isize = 105;
const NOT_KNOWN: isize = 201;

fn fail(error: *mut Id, code: isize) -> bool {
    if !error.is_null() {
        // SAFETY: the caller's variable.
        unsafe { *error = obuntu_abi_darwin::bridging::error("com.apple.CoreText.CTFontManagerErrorDomain", code, "The font could not be used.") };
    }
    false
}
fn path_of(url: P) -> Option<String> {
    let mut b = [0u8; 4096];
    if url.is_null() || !obuntu_abi_darwin::cf::cf_url_get_fs_rep(url, true, b.as_mut_ptr(), b.len() as isize) {
        return None;
    }
    let n = b.iter().position(|&c| c == 0)?;
    String::from_utf8(b[..n].to_vec()).ok()
}
fn add(path: &str) -> Result<(), isize> {
    if lock(&OWN).iter().any(|f| f.path == path) {
        return Err(KNOWN_ALREADY);
    }
    if !std::path::Path::new(path).is_file() {
        return Err(NO_FILE);
    }
    let f = load_sfnt_from_path(path, "Font").ok_or(NOT_A_FONT)?;
    let face = Face { family: f.family_name.clone(), style: f.style_name.clone(), postscript: f.postscript_name.clone(), traits: f.symbolic_traits(), path: path.into(), stands_in: false };
    // By either name, wherever a font is asked for by name.
    let engine = TextEngine::global();
    engine.know(&face.postscript, path);
    if face.traits & (BOLD | ITALIC) == 0 || !faces().iter().any(|f| f.family == face.family) {
        engine.know(&face.family, path);
    }
    lock(&OWN).push(Arc::new(face));
    Ok(())
}
fn remove(path: &str) -> Result<(), isize> {
    let gone: Vec<Arc<Face>> = {
        let mut all = lock(&OWN);
        let (gone, kept) = std::mem::take(&mut *all).into_iter().partition(|f| f.path == path);
        *all = kept;
        gone
    };
    for f in &gone {
        TextEngine::global().forget(path);
        let _ = f;
    }
    if gone.is_empty() { Err(NOT_KNOWN) } else { Ok(()) }
}
extern "C" fn register_url(url: P, _scope: u32, error: *mut Id) -> bool {
    path_of(url).ok_or(NO_FILE).and_then(|p| add(&p)).map_or_else(|e| fail(error, e), |()| true)
}
extern "C" fn unregister_url(url: P, _scope: u32, error: *mut Id) -> bool {
    path_of(url).ok_or(NO_FILE).and_then(|p| remove(&p)).map_or_else(|e| fail(error, e), |()| true)
}
fn each(urls: P, errors: *mut Id, f: fn(&str) -> Result<(), isize>) -> bool {
    let n = if urls.is_null() { 0 } else { cf_array_get_count(urls) };
    let bad: Vec<isize> = (0..n).filter_map(|i| path_of(cf_array_get_value_at_index(urls, i)).ok_or(NO_FILE).and_then(|p| f(&p)).err()).collect();
    if !errors.is_null() {
        let all = array(bad.iter().map(|&c| obuntu_abi_darwin::bridging::error("com.apple.CoreText.CTFontManagerErrorDomain", c, "The font could not be used.")));
        // SAFETY: the caller's variable.
        unsafe { *errors = if bad.is_empty() { cf_release(all); std::ptr::null_mut() } else { all } };
    }
    bad.is_empty()
}
extern "C" fn register_urls(urls: P, _scope: u32, errors: *mut Id) -> bool {
    each(urls, errors, add)
}
extern "C" fn unregister_urls(urls: P, _scope: u32, errors: *mut Id) -> bool {
    each(urls, errors, remove)
}
/// A font that is only in memory is written where it can be read from by name.
fn file_of(font: P) -> Option<String> {
    let f = cg_font_sfnt(font)?;
    if !f.font_path.is_empty() {
        return Some(f.font_path.clone());
    }
    let dir = crate::ca_context::ca_ipc_runtime_dir().join("fonts");
    std::fs::create_dir_all(&dir).ok()?;
    let name: String = f.postscript_name.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' { c } else { '_' }).collect();
    let at = dir.join(format!("{}-{name}.ttf", std::process::id()));
    if !at.is_file() {
        std::fs::write(&at, &f.raw).ok()?;
    }
    at.to_str().map(str::to_owned)
}
extern "C" fn register_font(font: P, error: *mut Id) -> bool {
    file_of(font).ok_or(NOT_A_FONT).and_then(|p| add(&p)).map_or_else(|e| fail(error, e), |()| true)
}
extern "C" fn unregister_font(font: P, error: *mut Id) -> bool {
    file_of(font).ok_or(NOT_A_FONT).and_then(|p| remove(&p)).map_or_else(|e| fail(error, e), |()| true)
}

pub fn register(syms: &mut HashMap<&'static str, usize>) {
    let all: [(&'static str, P); 18] = [
        ("_CTFontManagerCopyAvailableFontFamilyNames", families as P),
        ("_CTFontManagerCopyAvailablePostScriptNames", postscript_names as P),
        ("_CTFontManagerCopyAvailableFontURLs", urls as P),
        ("_CTFontManagerRegisterFontsForURL", register_url as P),
        ("_CTFontManagerUnregisterFontsForURL", unregister_url as P),
        ("_CTFontManagerRegisterFontsForURLs", register_urls as P),
        ("_CTFontManagerUnregisterFontsForURLs", unregister_urls as P),
        ("_CTFontManagerRegisterGraphicsFont", register_font as P),
        ("_CTFontManagerUnregisterGraphicsFont", unregister_font as P),
        ("_CTFontCollectionCreateFromAvailableFonts", collection_all as P),
        ("_CTFontCollectionCreateWithFontDescriptors", collection_of as P),
        ("_CTFontCollectionCreateCopyWithFontDescriptors", collection_copy as P),
        ("_CTFontCollectionCreateMatchingFontDescriptors", collection_descriptors as P),
        ("_CTFontCollectionCreateMatchingFontDescriptorsSortedWithCallback", collection_sorted as P),
        ("_CTFontDescriptorCreateMatchingFontDescriptors", matching_descriptors as P),
        ("_CTFontDescriptorCreateMatchingFontDescriptor", matching_descriptor as P),
        ("_CTFontCollectionCreateMatchingFontDescriptorsForFamily", collection_family as P),
        ("_CTFontCollectionCopyFontDescriptors", collection_descriptors as P),
    ];
    syms.extend(all.map(|(n, f)| (n, f as usize)));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn descriptor(of: &[(&str, &str)], traits: Option<u32>) -> Id {
        let d = cf_dict_create_mutable(std::ptr::null(), 0, std::ptr::null(), std::ptr::null());
        let s = new_cf_string_from_str;
        // Keys are compared as text only with the callbacks for that.
        let keyed = cf_dict_create_mutable(std::ptr::null(), 0, (&raw const obuntu_abi_darwin::cf_extra::K_CF_TYPE_DICT_KEY_CALLBACKS).cast(), (&raw const obuntu_abi_darwin::cf_extra::K_CF_TYPE_DICT_VALUE_CALLBACKS).cast());
        cf_release(d);
        of.iter().for_each(|(k, v)| cf_dict_set_value(keyed, s(k), s(v)));
        if let Some(t) = traits {
            let inner = cf_dict_create_mutable(std::ptr::null(), 0, (&raw const obuntu_abi_darwin::cf_extra::K_CF_TYPE_DICT_KEY_CALLBACKS).cast(), (&raw const obuntu_abi_darwin::cf_extra::K_CF_TYPE_DICT_VALUE_CALLBACKS).cast());
            let t = t as i64;
            cf_dict_set_value(inner, s("NSCTFontSymbolicTrait"), cf_number_create(std::ptr::null(), 4, (&raw const t).cast()));
            cf_dict_set_value(keyed, s("NSCTFontTraitsAttribute"), inner);
        }
        ct_font_descriptor_create_with_attributes(keyed)
    }
    fn attribute(d: P, k: &str) -> String {
        read_cf_or_ns_string(ct_font_descriptor_copy_attribute(d, new_cf_string_from_str(k))).unwrap_or_default()
    }
    #[test]
    fn a_macs_own_family_is_there_in_all_its_styles() {
        let all = matching_descriptors(descriptor(&[("NSFontFamilyAttribute", "Menlo")], None), std::ptr::null());
        let n = cf_array_get_count(all);
        assert_eq!(n, 4);
        let d = |i| cf_array_get_value_at_index(all, i);
        assert_eq!((attribute(d(0), "NSFontFamilyAttribute").as_str(), attribute(d(0), "NSFontNameAttribute").as_str(), attribute(d(0), "NSFontFaceAttribute").as_str()), ("Menlo", "Menlo-Regular", "Regular"));
        let bold = matching_descriptor(descriptor(&[("NSFontFamilyAttribute", "Menlo")], Some(BOLD)), std::ptr::null());
        assert_eq!(attribute(bold, "NSFontNameAttribute"), "Menlo-Bold");
        let font = ct_font_create_with_font_descriptor(bold, 12.0, std::ptr::null());
        let f = resolve_ct_font(font);
        assert_eq!((f.sfnt.family_name.as_str(), f.traits & (BOLD | FIXED)), ("Menlo", BOLD | FIXED));
        assert!(f.sfnt.glyph_for_codepoint('a' as u32) != 0);
        assert!(matching_descriptors(descriptor(&[("NSFontFamilyAttribute", "No Such Family")], None), std::ptr::null()).is_null());
    }
    #[test]
    fn a_font_brought_along_is_found_by_name() {
        let from = installed().iter().find(|f| !f.stands_in && f.path.ends_with(".ttf")).unwrap();
        let at = std::env::temp_dir().join(format!("oc-font-{}.ttf", std::process::id()));
        std::fs::copy(&from.path, &at).unwrap();
        let u = url(at.to_str().unwrap());
        assert!(register_url(u, 1, std::ptr::null_mut()));
        let mut e = std::ptr::null_mut();
        assert!(!register_url(u, 1, &mut e) && !e.is_null());
        assert!(faces().iter().any(|f| f.path == at.to_str().unwrap()));
        assert!(unregister_url(u, 1, std::ptr::null_mut()) && !unregister_url(u, 1, std::ptr::null_mut()));
        std::fs::remove_file(&at).unwrap();
    }
}
