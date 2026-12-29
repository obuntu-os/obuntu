//! Compiled macOS `NIBArchive` (`.nib`) parser and AppKit `NSMenu` / `NSMenuItem` / `NSNib` loader.
//!
//! Decodes macOS Interface Builder binary `NIBArchive` files (such as `MainMenu.nib` in
//! `Base.lproj/`, `en.lproj/`, or `English.lproj/`) into live `NSMenu` / `NSMenuItem`
//! hierarchies, wiring submenus, key equivalents, modifier masks, tags, control actions,
//! outlets, and `NSApplication` special menus (`mainMenu`, `windowsMenu`, `helpMenu`, `servicesMenu`).

use crate::nib_load::{load, Loaded, Request};
use crate::state::{extract_string, store};
pub use crate::storyboard::load_scene_nib_from_path;
use obuntu_abi_foundation::collections::nsarray_from_vec;
use obuntu_abi_foundation::init_foundation_classes;
use obuntu_abi_foundation::strings::nsstring_from_str;
use obuntu_abi_foundation::values::nsdata_to_vec;
use obuntu_abi_objc::runtime::{
    class_addMethod, class_replaceMethod,
    objc_allocateClassPair, objc_getClass, objc_msgSend,
    objc_registerClassPair, object_getClass, ObjcClass,
};
use obuntu_abi_objc::selector::intern_sel;
use std::collections::HashMap;
use std::ffi::{c_char, c_void, CString};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};

#[derive(Debug, Clone)]
pub enum NibVal<'a> {
    Int(i64),
    Bool(bool),
    Float(f64),
    Data(&'a [u8]),
    Nil,
    Obj(usize),
}

#[derive(Debug, Clone)]
pub struct NibObject<'a> {
    pub class_name: &'a str,
    pub fields: Vec<(&'a str, NibVal<'a>)>,
}

#[derive(Debug)]
pub struct NibArchive<'a> {
    pub objects: Vec<NibObject<'a>>,
    /// Texts in the app's language, by the keys the file gives them.
    pub words: HashMap<String, String>,
}

fn read_u32_le(data: &[u8], off: usize) -> Option<u32> {
    let slice = data.get(off..off + 4)?;
    Some(u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

/// Read an Apple `NIBArchive` varint (7 bits/byte LE; terminates when bit 7 `0x80` is SET).
fn read_varint(data: &[u8], pos: &mut usize) -> Option<usize> {
    let mut val: usize = 0;
    let mut shift: u32 = 0;
    for _ in 0..10 {
        let b = *data.get(*pos)?;
        *pos += 1;
        val |= ((b & 0x7f) as usize).checked_shl(shift)?;
        if (b & 0x80) != 0 {
            return Some(val);
        }
        shift += 7;
    }
    None
}

/// Parse a binary `NIBArchive` buffer into its object graph.
pub fn parse_nib_archive(data: &[u8]) -> Option<NibArchive<'_>> {
    if data.len() < 50 || &data[0..10] != b"NIBArchive" {
        return None;
    }
    let obj_count = read_u32_le(data, 10 + 2 * 4)? as usize;
    let obj_off = read_u32_le(data, 10 + 3 * 4)? as usize;
    let key_count = read_u32_le(data, 10 + 4 * 4)? as usize;
    let key_off = read_u32_le(data, 10 + 5 * 4)? as usize;
    let val_count = read_u32_le(data, 10 + 6 * 4)? as usize;
    let val_off = read_u32_le(data, 10 + 7 * 4)? as usize;
    let cls_count = read_u32_le(data, 10 + 8 * 4)? as usize;
    let cls_off = read_u32_le(data, 10 + 9 * 4)? as usize;

    // Keys table
    let mut keys: Vec<&str> = Vec::with_capacity(key_count.min(65_536));
    let mut p = key_off;
    for _ in 0..key_count {
        let len = read_varint(data, &mut p)?;
        let bytes = data.get(p..p.checked_add(len)?)?;
        p += len;
        keys.push(std::str::from_utf8(bytes).unwrap_or(""));
    }

    // Classes table
    let mut classes: Vec<&str> = Vec::with_capacity(cls_count.min(65_536));
    p = cls_off;
    for _ in 0..cls_count {
        let len = read_varint(data, &mut p)?;
        let extra = read_varint(data, &mut p)?;
        p = p.checked_add(extra.checked_mul(4)?)?;
        let bytes = data.get(p..p.checked_add(len)?)?;
        p += len;
        let trimmed = match bytes.iter().rposition(|&b| b != 0) {
            Some(last) => &bytes[..=last],
            None => &[],
        };
        classes.push(std::str::from_utf8(trimmed).unwrap_or(""));
    }

    // Values table
    let mut values: Vec<(&str, NibVal<'_>)> = Vec::with_capacity(val_count.min(262_144));
    p = val_off;
    for _ in 0..val_count {
        let key_idx = read_varint(data, &mut p)?;
        let key = *keys.get(key_idx)?;
        let tag = *data.get(p)?;
        p += 1;
        let val = match tag {
            0 => {
                let b = *data.get(p)? as i8;
                p += 1;
                NibVal::Int(b as i64)
            }
            1 => {
                let s = data.get(p..p + 2)?;
                p += 2;
                NibVal::Int(i16::from_le_bytes([s[0], s[1]]) as i64)
            }
            2 => {
                let s = data.get(p..p + 4)?;
                p += 4;
                NibVal::Int(i32::from_le_bytes([s[0], s[1], s[2], s[3]]) as i64)
            }
            3 => {
                let s = data.get(p..p + 8)?;
                p += 8;
                NibVal::Int(i64::from_le_bytes([
                    s[0], s[1], s[2], s[3], s[4], s[5], s[6], s[7],
                ]))
            }
            4 => NibVal::Bool(false),
            5 => NibVal::Bool(true),
            6 => {
                let s = data.get(p..p + 4)?;
                p += 4;
                NibVal::Float(f32::from_le_bytes([s[0], s[1], s[2], s[3]]) as f64)
            }
            7 => {
                let s = data.get(p..p + 8)?;
                p += 8;
                NibVal::Float(f64::from_le_bytes([
                    s[0], s[1], s[2], s[3], s[4], s[5], s[6], s[7],
                ]))
            }
            8 => {
                let len = read_varint(data, &mut p)?;
                let slice = data.get(p..p.checked_add(len)?)?;
                p += len;
                NibVal::Data(slice)
            }
            9 => NibVal::Nil,
            10 => {
                let idx = read_u32_le(data, p)? as usize;
                p += 4;
                NibVal::Obj(idx)
            }
            _ => return None,
        };
        values.push((key, val));
    }

    // Objects table
    let mut objects: Vec<NibObject<'_>> = Vec::with_capacity(obj_count.min(65_536));
    p = obj_off;
    for _ in 0..obj_count {
        let cls_idx = read_varint(data, &mut p)?;
        let first_val = read_varint(data, &mut p)?;
        let n_vals = read_varint(data, &mut p)?;
        let class_name = *classes.get(cls_idx)?;
        let end_val = first_val.checked_add(n_vals)?;
        let fields = values.get(first_val..end_val)?.to_vec();
        objects.push(NibObject { class_name, fields });
    }

    Some(NibArchive { objects, words: HashMap::new() })
}

/// Reads a file in either form, and the words for its texts in the app's language.
pub fn read<'a>(bytes: &'a [u8], path: Option<&Path>) -> Option<NibArchive<'a>> {
    let mut a = parse_nib_archive(bytes).or_else(|| keyed(bytes))?;
    a.words = path.map(translations).unwrap_or_default();
    Some(a)
}
/// Older files are keyed archives. Their texts are kept for good: they are few and small.
fn keyed(bytes: &[u8]) -> Option<NibArchive<'static>> {
    use obuntu_macho::PlistValue as V;
    let V::Dict(d) = obuntu_macho::plist::parse_plist(bytes).ok()? else { return None };
    let d: &'static std::collections::BTreeMap<String, V> = Box::leak(Box::new(d));
    let V::Array(all) = d.get("$objects")? else { return None };
    let class_at = |v: &V| match v {
        V::Uid(n) => all.get(*n as usize).and_then(|c| c.as_dict()).and_then(|c| c.get("$classname")).and_then(|n| n.as_str()).unwrap_or("NSObject"),
        _ => "NSObject",
    };
    let one = |v: &'static V| match v {
        V::Integer(n) => NibVal::Int(*n),
        V::Bool(b) => NibVal::Bool(*b),
        V::Real(r) => NibVal::Float(*r),
        V::Data(b) => NibVal::Data(b),
        V::String(s) => NibVal::Data(s.as_bytes()),
        V::Uid(0) => NibVal::Nil,
        V::Uid(n) => NibVal::Obj(*n as usize),
        _ => NibVal::Nil,
    };
    const ITEM: &str = "UINibEncoderEmptyKey";
    let objects = all.iter().map(|o| match o {
        V::Dict(d) => {
            let class_name = d.get("$class").map_or("NSObject", class_at);
            let list = |k: &str| match d.get(k) {
                Some(V::Array(a)) => a.iter().collect(),
                _ => Vec::new(),
            };
            let (keys, values) = (list("NS.keys"), list("NS.objects"));
            let mut fields: Vec<(&'static str, NibVal<'static>)> = d.iter().filter(|(k, v)| *k != "$class" && !matches!(v, V::Array(_))).map(|(k, v)| (k.as_str(), one(v))).collect();
            // A text or data that can change keeps it in an object of its own.
            for f in fields.iter_mut().filter(|f| ["NS.string", "NS.data"].contains(&f.0)) {
                if let NibVal::Obj(n) = f.1 {
                    f.1 = all.get(n).map_or(NibVal::Nil, one);
                }
                f.0 = "NS.bytes";
            }
            if keys.is_empty() {
                fields.extend(values.into_iter().map(|v| (ITEM, one(v))));
            } else {
                fields.extend(keys.into_iter().zip(values).flat_map(|(k, v)| [(ITEM, one(k)), (ITEM, one(v))]));
            }
            NibObject { class_name, fields }
        }
        V::String(s) => NibObject { class_name: "NSString", fields: if s == "$null" { Vec::new() } else { vec![("NS.bytes", NibVal::Data(s.as_bytes()))] } },
        V::Data(b) => NibObject { class_name: "NSData", fields: vec![("NS.bytes", NibVal::Data(b))] },
        V::Integer(n) => NibObject { class_name: "NSNumber", fields: vec![("NS.intval", NibVal::Int(*n))] },
        V::Bool(b) => NibObject { class_name: "NSNumber", fields: vec![("NS.boolval", NibVal::Bool(*b))] },
        V::Real(r) => NibObject { class_name: "NSNumber", fields: vec![("NS.dblval", NibVal::Float(*r))] },
        _ => NibObject { class_name: "NSNull", fields: Vec::new() },
    });
    Some(NibArchive { objects: objects.collect(), words: HashMap::new() })
}
/// The `.strings` file beside an interface file, in the language the app is shown in.
fn translations(file: &Path) -> HashMap<String, String> {
    let found = || {
        // A file in a folder form has its name on the folder.
        let file = file.ancestors().find(|p| p.extension().is_some_and(|e| e == "nib")).unwrap_or(file);
        let folder = file.parent()?;
        if folder.extension()? != "lproj" {
            return None;
        }
        let resources = folder.parent()?;
        let bundle = resources.parent()?;
        let s = |t: &str| nsstring_from_str(t) as usize;
        let ask = |o: *mut c_void, m: &str, a: usize| objc_msgSend(o, intern_sel(m), a, 0, 0, 0);
        let b = ask(objc_getClass(c"NSBundle".as_ptr()) as *mut c_void, "bundleWithPath:", s(&bundle.to_string_lossy()));
        let langs = obuntu_abi_foundation::collections::nsarray_to_vec(ask(b, "preferredLocalizations", 0))?;
        let lang = extract_string(*langs.first()?);
        let words = resources.join(format!("{lang}.lproj")).join(file.file_stem()?).with_extension("strings");
        let d = ask(objc_getClass(c"NSDictionary".as_ptr()) as *mut c_void, "dictionaryWithContentsOfFile:", s(words.exists().then(|| words.to_string_lossy())?.as_ref()));
        let pairs = obuntu_abi_foundation::collections::nsdict_to_pairs(d)?;
        Some(pairs.into_iter().map(|(k, v)| (extract_string(k), extract_string(v))).collect())
    };
    found().unwrap_or_default()
}

impl<'a> NibArchive<'a> {
    pub fn get_field(&self, obj_idx: usize, key: &str) -> Option<&NibVal<'a>> {
        let obj = self.objects.get(obj_idx)?;
        obj.fields.iter().find(|(k, _)| *k == key).map(|(_, v)| v)
    }

    /// What a data object holds.
    pub fn bytes(&self, obj_idx: usize) -> Option<&'a [u8]> {
        self.objects.get(obj_idx)?.fields.iter().find_map(|(k, v)| match v {
            NibVal::Data(d) if *k == "NS.bytes" => Some(*d),
            _ => None,
        })
    }

    pub fn resolve_string(&self, obj_idx: usize) -> Option<String> {
        self.resolve_string_depth(obj_idx, 0)
    }

    fn resolve_string_depth(&self, obj_idx: usize, depth: usize) -> Option<String> {
        if depth > 4 {
            return None;
        }
        let obj = self.objects.get(obj_idx)?;
        if obj.class_name == "NSLocalizableString" && !self.words.is_empty() {
            if let Some(w) = self.resolve_obj_field(obj_idx, "NSKey").and_then(|k| self.resolve_string_depth(k, depth + 1)).and_then(|k| self.words.get(&k)) {
                return Some(w.clone());
            }
        }
        for (k, v) in &obj.fields {
            if *k == "NS.bytes" {
                if let NibVal::Data(bytes) = v {
                    return Some(String::from_utf8_lossy(bytes).into_owned());
                }
            }
        }
        for (k, v) in &obj.fields {
            if *k == "NSDev" {
                if let NibVal::Obj(inner) = v {
                    if let Some(s) = self.resolve_string_depth(*inner, depth + 1) {
                        return Some(s);
                    }
                }
            }
        }
        None
    }

    pub fn resolve_string_field(&self, obj_idx: usize, key: &str) -> Option<String> {
        match self.get_field(obj_idx, key)? {
            NibVal::Obj(idx) => self.resolve_string(*idx),
            NibVal::Data(bytes) => Some(String::from_utf8_lossy(bytes).into_owned()),
            _ => None,
        }
    }

    pub fn resolve_int_field(&self, obj_idx: usize, key: &str) -> Option<i64> {
        match self.get_field(obj_idx, key)? {
            NibVal::Int(n) => Some(*n),
            NibVal::Bool(b) => Some(if *b { 1 } else { 0 }),
            _ => None,
        }
    }

    pub fn resolve_bool_field(&self, obj_idx: usize, key: &str) -> Option<bool> {
        match self.get_field(obj_idx, key)? {
            NibVal::Bool(b) => Some(*b),
            NibVal::Int(n) => Some(*n != 0),
            _ => None,
        }
    }

    pub fn resolve_real_field(&self, obj_idx: usize, key: &str) -> Option<f64> {
        match self.get_field(obj_idx, key)? {
            NibVal::Float(v) => Some(*v),
            NibVal::Int(n) => Some(*n as f64),
            _ => None,
        }
    }

    pub fn resolve_obj_field(&self, obj_idx: usize, key: &str) -> Option<usize> {
        match self.get_field(obj_idx, key)? {
            NibVal::Obj(idx) => Some(*idx),
            _ => None,
        }
    }

    pub fn resolve_array_objs(&self, array_obj_idx: usize) -> Vec<usize> {
        let Some(obj) = self.objects.get(array_obj_idx) else {
            return Vec::new();
        };
        obj.fields
            .iter()
            .filter_map(|(k, v)| {
                if *k == "UINibEncoderEmptyKey" || *k == "NS.objects" {
                    if let NibVal::Obj(idx) = v {
                        return Some(*idx);
                    }
                }
                None
            })
            .collect()
    }
}

/// Resolve a `.nib` path (handling both flat `NIBArchive` files and directory `.nib` bundles).
pub fn resolve_nib_file_path(path: &Path) -> Option<PathBuf> {
    if path.is_file() {
        return Some(path.to_path_buf());
    }
    if path.is_dir() {
        for cand in ["keyedobjects.nib", "keyedobjects-110000.nib"] {
            let p = path.join(cand);
            if p.is_file() {
                return Some(p);
            }
        }
    }
    None
}

/// Makes what is in a file, for an owner.
pub fn load_nib_from_path(path: &Path, owner: *mut c_void) -> Option<Loaded> {
    let file = resolve_nib_file_path(path)?;
    let bytes = std::fs::read(&file).ok()?;
    let archive = read(&bytes, Some(&file))?;
    Some(load(&archive, Request { owner, storyboard: std::ptr::null_mut(), folder: file.parent(), creator: std::ptr::null_mut() }))
}

/// Search an `NSBundle` for `<nib_name>.nib` across localized resource directories.
pub fn find_nib_in_bundle(bundle: *mut c_void, nib_name: &str) -> Option<PathBuf> {
    if bundle.is_null() || nib_name.is_empty() {
        return None;
    }
    let clean_name = nib_name.strip_suffix(".nib").unwrap_or(nib_name);
    init_foundation_classes();
    let ns_name = nsstring_from_str(clean_name);
    let ns_ext = nsstring_from_str("nib");
    let found = objc_msgSend(
        bundle,
        intern_sel("pathForResource:ofType:"),
        ns_name as usize,
        ns_ext as usize,
        0,
        0,
    );
    if !found.is_null() {
        let p = extract_string(found);
        if !p.is_empty() {
            if let Some(resolved) = resolve_nib_file_path(Path::new(&p)) {
                return Some(resolved);
            }
        }
    }

    let mut res_dirs: Vec<PathBuf> = Vec::new();
    let res_path_obj = objc_msgSend(bundle, intern_sel("resourcePath"), 0, 0, 0, 0);
    if !res_path_obj.is_null() {
        let rp = extract_string(res_path_obj);
        if !rp.is_empty() {
            res_dirs.push(PathBuf::from(rp));
        }
    }
    let b_path_obj = objc_msgSend(bundle, intern_sel("bundlePath"), 0, 0, 0, 0);
    if !b_path_obj.is_null() {
        let bp = extract_string(b_path_obj);
        if !bp.is_empty() {
            let p = PathBuf::from(&bp).join("Contents").join("Resources");
            if !res_dirs.contains(&p) {
                res_dirs.push(p);
            }
        }
    }

    let file_name = format!("{clean_name}.nib");
    for dir in res_dirs {
        for sub in obuntu_abi_foundation::system::folders_for_languages(&dir.to_string_lossy(), None).into_iter().chain([String::new()]) {
            let cand = dir.join(sub).join(&file_name);
            if let Some(resolved) = resolve_nib_file_path(&cand) {
                return Some(resolved);
            }
        }
    }
    None
}

static MAIN_NIB_ATTEMPTED: AtomicBool = AtomicBool::new(false);

/// Load the bundle's `NSMainNibFile` (defaulting to `"MainMenu"`) once per process to populate
/// `NSApp.mainMenu` (and `windowsMenu` / `helpMenu` / `servicesMenu` / delegate outlets).
pub fn load_main_nib_for_app(app: *mut c_void, _delegate: *mut c_void) -> Option<Loaded> {
    if app.is_null() {
        return None;
    }
    if MAIN_NIB_ATTEMPTED.swap(true, Ordering::AcqRel) {
        return None;
    }
    init_foundation_classes();
    let bundle_cls = objc_getClass(b"NSBundle\0".as_ptr() as *const c_char);
    if bundle_cls.is_null() {
        return None;
    }
    let main_bundle = objc_msgSend(bundle_cls as *mut c_void, intern_sel("mainBundle"), 0, 0, 0, 0);
    if main_bundle.is_null() {
        return None;
    }
    let key = nsstring_from_str("NSMainNibFile");
    let val = objc_msgSend(
        main_bundle,
        intern_sel("objectForInfoDictionaryKey:"),
        key as usize,
        0,
        0,
        0,
    );
    let nib_name = if !val.is_null() {
        let s = extract_string(val);
        if s.is_empty() { "MainMenu".to_owned() } else { s }
    } else {
        "MainMenu".to_owned()
    };
    let path = find_nib_in_bundle(main_bundle, &nib_name)?;
    let trace = std::env::var_os("OBUNTU_MAC_TRACE_APP").is_some();
    let res = load_nib_from_path(&path, app)?;
    if trace {
        let count = if !res.main_menu.is_null() {
            store().lock().unwrap().menus.get(&(res.main_menu as usize)).map(|m| m.items.len()).unwrap_or(0)
        } else {
            0
        };
        eprintln!(
            "[appkit] loaded main nib {:?}: mainMenu={:p} ({} top-level items) delegate={:p}",
            path, res.main_menu, count, res.delegate
        );
    }
    Some(res)
}

// --- NSNib class & NSBundle AppKit category (`loadNibNamed:owner:topLevelObjects:`) ---

enum NibSource {
    Named { name: String, bundle: usize },
    Data(Vec<u8>),
}

static NIB_SOURCES: OnceLock<Mutex<HashMap<usize, NibSource>>> = OnceLock::new();
fn nib_sources() -> &'static Mutex<HashMap<usize, NibSource>> {
    NIB_SOURCES.get_or_init(|| Mutex::new(HashMap::new()))
}

extern "C-unwind" fn nib_init_with_named_bundle(
    obj: *mut c_void,
    _: *const c_char,
    name: usize,
    bundle: usize,
    _: usize,
    _: usize,
) -> *mut c_void {
    let n = extract_string(name as *const c_void);
    // There is no such object for a file that is not there.
    let main = || objc_msgSend(objc_getClass(c"NSBundle".as_ptr()) as *mut c_void, intern_sel("mainBundle"), 0, 0, 0, 0);
    if find_nib_in_bundle(if bundle == 0 { main() } else { bundle as *mut c_void }, &n).is_none() {
        return std::ptr::null_mut();
    }
    nib_sources().lock().unwrap().insert(obj as usize, NibSource::Named { name: n, bundle });
    obj
}

extern "C-unwind" fn nib_init_with_data_bundle(
    obj: *mut c_void,
    _: *const c_char,
    data: usize,
    _bundle: usize,
    _: usize,
    _: usize,
) -> *mut c_void {
    let bytes = nsdata_to_vec(data as *const c_void).unwrap_or_default();
    nib_sources().lock().unwrap().insert(obj as usize, NibSource::Data(bytes));
    obj
}

extern "C-unwind" fn nib_instantiate_with_owner_tlo(
    obj: *mut c_void,
    _: *const c_char,
    owner: usize,
    tlo_out: usize,
    _: usize,
    _: usize,
) -> *mut c_void {
    let src = {
        let map = nib_sources().lock().unwrap();
        match map.get(&(obj as usize)) {
            Some(NibSource::Named { name, bundle }) => Some((Some((name.clone(), *bundle)), None)),
            Some(NibSource::Data(b)) => Some((None, Some(b.clone()))),
            None => None,
        }
    };
    let bytes_opt = match src {
        Some((Some((name, bundle_addr)), None)) => {
            let bundle = if bundle_addr != 0 {
                bundle_addr as *mut c_void
            } else {
                let bcls = objc_getClass(b"NSBundle\0".as_ptr() as *const c_char);
                if bcls.is_null() {
                    std::ptr::null_mut()
                } else {
                    objc_msgSend(bcls as *mut c_void, intern_sel("mainBundle"), 0, 0, 0, 0)
                }
            };
            find_nib_in_bundle(bundle, &name)
                .and_then(|p| std::fs::read(&p).ok().map(|b| (b, Some(p))))
        }
        Some((None, Some(bytes))) => Some((bytes, None)),
        _ => None,
    };
    let Some((bytes, path)) = bytes_opt else { return std::ptr::null_mut() };
    let Some(archive) = read(&bytes, path.as_deref()) else { return std::ptr::null_mut() };
    let folder = path.as_deref().and_then(Path::parent);
    let loaded = load(&archive, Request { owner: owner as *mut c_void, storyboard: std::ptr::null_mut(), folder, creator: std::ptr::null_mut() });
    give_top_level(tlo_out, loaded);
    1usize as *mut c_void
}
/// Leaves a file's outermost objects where a caller asked for them. They are the caller's to
/// keep; without that they stay as long as the app does.
fn give_top_level(out: usize, loaded: Loaded) {
    if out != 0 {
        // SAFETY: a place of the caller's.
        unsafe { *(out as *mut *mut c_void) = obuntu_abi_objc::dispatch::objc_autorelease(nsarray_from_vec(loaded.top_level_objects)) };
    }
}

extern "C-unwind" fn bundle_load_nib_appkit(
    bundle: *mut c_void,
    _: *const c_char,
    nib_name: usize,
    owner: usize,
    tlo_out: usize,
    _: usize,
) -> *mut c_void {
    let name = extract_string(nib_name as *const c_void);
    let Some(loaded) = find_nib_in_bundle(bundle, &name).and_then(|p| load_nib_from_path(&p, owner as *mut c_void)) else { return std::ptr::null_mut() };
    give_top_level(tlo_out, loaded);
    1usize as *mut c_void
}
/// The older way: it answers whether there was such a file.
extern "C-unwind" fn bundle_load_nib_named(_: *mut c_void, _: *const c_char, name: usize, owner: usize, _: usize, _: usize) -> *mut c_void {
    let bundles = objc_getClass(c"NSBundle".as_ptr()) as *mut c_void;
    let class = object_getClass(owner as *const c_void);
    let own = if owner == 0 { std::ptr::null_mut() } else { objc_msgSend(bundles, intern_sel("bundleForClass:"), class as usize, 0, 0, 0) };
    let main = objc_msgSend(bundles, intern_sel("mainBundle"), 0, 0, 0, 0);
    let file = [own, main].into_iter().filter(|b| !b.is_null()).find_map(|b| find_nib_in_bundle(b, &extract_string(name as *const c_void)));
    usize::from(file.is_some_and(|f| load_nib_from_path(&f, owner as *mut c_void).is_some())) as *mut c_void
}
extern "C-unwind" fn bundle_load_nib_file(_: *mut c_void, _: *const c_char, path: usize, table: usize, _zone: usize, _: usize) -> *mut c_void {
    let owner = objc_msgSend(table as *mut c_void, intern_sel("objectForKey:"), nsstring_from_str("NSOwner") as usize, 0, 0, 0);
    usize::from(load_nib_from_path(Path::new(&extract_string(path as *const c_void)), owner).is_some()) as *mut c_void
}

/// Register `NSNib` and install AppKit's `-[NSBundle loadNibNamed:owner:topLevelObjects:]` override.
pub fn register_nib_classes() {
    let ns_obj = objc_getClass(b"NSObject\0".as_ptr() as *const c_char);
    let cname = CString::new("NSNib").unwrap();
    if objc_getClass(cname.as_ptr()).is_null() {
        let cls = objc_allocateClassPair(ns_obj, cname.as_ptr(), 0);
        class_addMethod(cls, intern_sel("initWithNibNamed:bundle:"), nib_init_with_named_bundle as *const c_void, std::ptr::null());
        class_addMethod(cls, intern_sel("initWithNibData:bundle:"), nib_init_with_data_bundle as *const c_void, std::ptr::null());
        class_addMethod(
            cls,
            intern_sel("instantiateWithOwner:topLevelObjects:"),
            nib_instantiate_with_owner_tlo as *const c_void,
            std::ptr::null(),
        );
        objc_registerClassPair(cls);
    }

    let bundle_cls = objc_getClass(b"NSBundle\0".as_ptr() as *const c_char) as *mut ObjcClass;
    if !bundle_cls.is_null() {
        class_replaceMethod(
            bundle_cls,
            intern_sel("loadNibNamed:owner:topLevelObjects:"),
            bundle_load_nib_appkit as *const c_void,
            std::ptr::null(),
        );
        for (sel, f) in [("loadNibNamed:owner:", bundle_load_nib_named as *const c_void), ("loadNibFile:externalNameTable:withZone:", bundle_load_nib_file as *const c_void)] {
            obuntu_abi_foundation::payload::override_class_method(bundle_cls, sel, f);
        }
    }
}
