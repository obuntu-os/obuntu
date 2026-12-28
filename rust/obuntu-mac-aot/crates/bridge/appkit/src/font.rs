//! AppKit `NSFont` and `NSFontDescriptor` classes with full x86_64 CGFloat/NSSize ABI metrics.

use crate::extra_classes::{add_class_method, add_method, reg_class};
use crate::state::{extract_string, store, FontState};
use obuntu_abi_foundation::collections::{nsarray_from_vec, nsdict_from_pairs, nsdict_to_pairs};
use obuntu_abi_foundation::init_foundation_classes;
use obuntu_abi_foundation::strings::nsstring_from_str;
use obuntu_abi_foundation::values::{nsnumber_double, nsnumber_int, nsnumber_to_val, NumberVal};
use obuntu_abi_objc::runtime::{class_createInstance, objc_getClass, objc_retain, ObjcClass};
use obuntu_bridge_cg::CGSize;
use std::collections::HashMap;
use std::ffi::{c_char, c_void};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};

pub const NS_FONT_TRAIT_ITALIC: u32 = 1 << 0;
pub const NS_FONT_TRAIT_BOLD: u32 = 1 << 1;
pub const NS_FONT_TRAIT_UNBOLD: u32 = 1 << 2;
pub const NS_FONT_TRAIT_MONOSPACE: u32 = 1 << 10;
pub const NS_FONT_TRAIT_UNITALIC: u32 = 1 << 24;

static SHARED_FONT_MANAGER: AtomicUsize = AtomicUsize::new(0);

pub const SYSTEM_FONT_SIZE: f64 = 13.0;
pub const SMALL_SYSTEM_FONT_SIZE: f64 = 11.0;
pub const LABEL_FONT_SIZE: f64 = 10.0;

#[derive(Debug, Clone)]
pub struct FontDescriptorState {
    pub family: String,
    pub postscript_name: String,
    pub point_size: f64,
    pub symbolic_traits: u32,
    pub weight: f64,
    pub fixed_pitch: bool,
    pub extra_attrs: HashMap<String, usize>,
}

impl Default for FontDescriptorState {
    fn default() -> Self {
        Self {
            family: ".AppleSystemUIFont".to_owned(),
            postscript_name: ".AppleSystemUIFont".to_owned(),
            point_size: SYSTEM_FONT_SIZE,
            symbolic_traits: 0,
            weight: 0.0,
            fixed_pitch: false,
            extra_attrs: HashMap::new(),
        }
    }
}

static DESCRIPTORS: OnceLock<Mutex<HashMap<usize, FontDescriptorState>>> = OnceLock::new();

fn descriptors() -> &'static Mutex<HashMap<usize, FontDescriptorState>> {
    DESCRIPTORS.get_or_init(|| Mutex::new(HashMap::new()))
}

fn sanitize_size(size: f64, default: f64) -> f64 {
    if size.is_finite() && size > 0.0 && size <= 1024.0 {
        size
    } else {
        default
    }
}

fn sanitize_weight(weight: f64) -> f64 {
    if weight.is_finite() {
        weight.clamp(-1.0, 1.0)
    } else {
        0.0
    }
}

fn number_to_f64(v: NumberVal) -> f64 {
    match v {
        NumberVal::Int(n) => n as f64,
        NumberVal::UInt(n) => n as f64,
        NumberVal::Double(d) => d,
        NumberVal::Bool(b) => if b { 1.0 } else { 0.0 },
    }
}

fn number_to_u32(v: NumberVal) -> u32 {
    match v {
        NumberVal::Int(n) => n as u32,
        NumberVal::UInt(n) => n as u32,
        NumberVal::Double(d) => d as u32,
        NumberVal::Bool(b) => u32::from(b),
    }
}

fn make_descriptor(state: FontDescriptorState) -> *mut c_void {
    let cls = objc_getClass(b"NSFontDescriptor\0".as_ptr() as *const c_char);
    let inst = class_createInstance(cls, 0);
    descriptors().lock().unwrap().insert(inst as usize, state);
    inst
}

fn build_font(
    family: &str,
    font_name: &str,
    display_name: &str,
    size: f64,
    weight: f64,
    fixed_pitch: bool,
    symbolic_traits: u32,
) -> *mut c_void {
    let cls = objc_getClass(b"NSFont\0".as_ptr() as *const c_char);
    let inst = class_createInstance(cls, 0);
    let sz = sanitize_size(size, SYSTEM_FONT_SIZE);
    let w = sanitize_weight(weight);
    let mut traits = symbolic_traits;
    if w >= 0.35 {
        traits |= NS_FONT_TRAIT_BOLD;
    }
    if fixed_pitch {
        traits |= NS_FONT_TRAIT_MONOSPACE;
    }
    let state = FontState {
        family: family.to_owned(),
        font_name: font_name.to_owned(),
        display_name: display_name.to_owned(),
        size: sz,
        weight: w,
        fixed_pitch,
        symbolic_traits: traits,
        descriptor: 0,
    };
    store().lock().unwrap().fonts.insert(inst as usize, state);
    inst
}

/// Construct an `NSFont` instance from Rust code.
pub fn make_font(family: &str, size: f64) -> *mut c_void {
    let fam = if family.is_empty() { ".AppleSystemUIFont" } else { family };
    let fixed = fam.to_ascii_lowercase().contains("mono")
        || fam.to_ascii_lowercase().contains("menlo")
        || fam.to_ascii_lowercase().contains("courier");
    let sz = if size.is_finite() && size > 0.0 { size.max(6.0) } else { SYSTEM_FONT_SIZE };
    build_font(fam, fam, fam, sz, 0.0, fixed, 0)
}

fn font_state_for(obj: *mut c_void) -> FontState {
    store()
        .lock()
        .unwrap()
        .fonts
        .get(&(obj as usize))
        .cloned()
        .unwrap_or_else(|| FontState::new(".AppleSystemUIFont", SYSTEM_FONT_SIZE))
}

fn merge_attrs_dict(state: &mut FontDescriptorState, attrs: *mut c_void) {
    if attrs.is_null() {
        return;
    }
    let Some(pairs) = nsdict_to_pairs(attrs) else {
        return;
    };
    for (k, v) in pairs {
        let key = extract_string(k);
        if key.is_empty() {
            continue;
        }
        match key.as_str() {
            "NSFontNameAttribute" => {
                let s = extract_string(v);
                if !s.is_empty() {
                    state.postscript_name = s.clone();
                    if state.family == ".AppleSystemUIFont" {
                        state.family = s;
                    }
                }
            }
            "NSFontFamilyAttribute" => {
                let s = extract_string(v);
                if !s.is_empty() {
                    state.family = s.clone();
                    if state.postscript_name == ".AppleSystemUIFont" {
                        state.postscript_name = s;
                    }
                }
            }
            "NSFontSizeAttribute" => {
                if let Some(num) = nsnumber_to_val(v) {
                    let sz = number_to_f64(num);
                    if sz.is_finite() && sz > 0.0 {
                        state.point_size = sz;
                    }
                }
            }
            "NSFontTraitsAttribute" | "NSCTFontTraitsAttribute" => {
                if let Some(tpairs) = nsdict_to_pairs(v) {
                    for (tk, tv) in tpairs {
                        let tkey = extract_string(tk);
                        match tkey.as_str() {
                            "NSFontSymbolicTrait" | "NSCTFontSymbolicTrait" => {
                                if let Some(num) = nsnumber_to_val(tv) {
                                    state.symbolic_traits = number_to_u32(num);
                                    state.fixed_pitch = (state.symbolic_traits & NS_FONT_TRAIT_MONOSPACE) != 0;
                                }
                            }
                            "NSFontWeightTrait" | "NSCTFontWeightTrait" => {
                                if let Some(num) = nsnumber_to_val(tv) {
                                    state.weight = sanitize_weight(number_to_f64(num));
                                    if state.weight >= 0.35 {
                                        state.symbolic_traits |= NS_FONT_TRAIT_BOLD;
                                    }
                                }
                            }
                            _ => {}
                        }
                    }
                }
            }
            _ => {}
        }
        state.extra_attrs.insert(key, v as usize);
    }
}

// --- NSFont class methods (x86_64 SysV ABI: f64 in xmm0/xmm1, returns f64 in xmm0) ---

extern "C-unwind" fn font_system_font_size(_cls: *mut c_void, _sel: *const c_char) -> f64 {
    SYSTEM_FONT_SIZE
}

extern "C-unwind" fn font_small_system_font_size(_cls: *mut c_void, _sel: *const c_char) -> f64 {
    SMALL_SYSTEM_FONT_SIZE
}

extern "C-unwind" fn font_label_font_size(_cls: *mut c_void, _sel: *const c_char) -> f64 {
    LABEL_FONT_SIZE
}

extern "C-unwind" fn font_system_of_size(_cls: *mut c_void, _sel: *const c_char, size: f64) -> *mut c_void {
    let sz = sanitize_size(size, SYSTEM_FONT_SIZE);
    build_font(".AppleSystemUIFont", ".AppleSystemUIFont", "System Font", sz, 0.0, false, 0)
}

extern "C-unwind" fn font_system_of_size_weight(
    _cls: *mut c_void,
    _sel: *const c_char,
    size: f64,
    weight: f64,
) -> *mut c_void {
    let sz = sanitize_size(size, SYSTEM_FONT_SIZE);
    let w = sanitize_weight(weight);
    let name = if w >= 0.35 { ".AppleSystemUIFontBold" } else { ".AppleSystemUIFont" };
    build_font(".AppleSystemUIFont", name, "System Font", sz, w, false, 0)
}

extern "C-unwind" fn font_bold_system_of_size(_cls: *mut c_void, _sel: *const c_char, size: f64) -> *mut c_void {
    let sz = sanitize_size(size, SYSTEM_FONT_SIZE);
    build_font(
        ".AppleSystemUIFont",
        ".AppleSystemUIFontBold",
        "System Font Bold",
        sz,
        0.4,
        false,
        NS_FONT_TRAIT_BOLD,
    )
}

extern "C-unwind" fn font_monospaced_system_of_size_weight(
    _cls: *mut c_void,
    _sel: *const c_char,
    size: f64,
    weight: f64,
) -> *mut c_void {
    let sz = sanitize_size(size, SYSTEM_FONT_SIZE);
    let w = sanitize_weight(weight);
    build_font(
        ".AppleSystemUIFontMonospaced",
        ".AppleSystemUIFontMonospaced",
        "SF Mono",
        sz,
        w,
        true,
        NS_FONT_TRAIT_MONOSPACE,
    )
}

extern "C-unwind" fn font_monospaced_digit_system_of_size_weight(
    _cls: *mut c_void,
    _sel: *const c_char,
    size: f64,
    weight: f64,
) -> *mut c_void {
    let sz = sanitize_size(size, SYSTEM_FONT_SIZE);
    let w = sanitize_weight(weight);
    build_font(
        ".AppleSystemUIFont",
        ".AppleSystemUIFont",
        "System Font",
        sz,
        w,
        false,
        0,
    )
}

/// The font of text that has none, in its usual size.
pub(crate) fn usual() -> *mut c_void {
    font_user_of_size(std::ptr::null_mut(), std::ptr::null(), 0.0)
}
extern "C-unwind" fn font_user_of_size(_cls: *mut c_void, _sel: *const c_char, size: f64) -> *mut c_void {
    let sz = sanitize_size(size, 12.0);
    build_font("Helvetica", "Helvetica", "Helvetica", sz, 0.0, false, 0)
}

extern "C-unwind" fn font_user_fixed_pitch_of_size(_cls: *mut c_void, _sel: *const c_char, size: f64) -> *mut c_void {
    let sz = sanitize_size(size, 10.0);
    build_font("Menlo", "Menlo-Regular", "Menlo", sz, 0.0, true, NS_FONT_TRAIT_MONOSPACE)
}

extern "C-unwind" fn font_label_of_size(_cls: *mut c_void, _sel: *const c_char, size: f64) -> *mut c_void {
    let sz = sanitize_size(size, LABEL_FONT_SIZE);
    build_font(".AppleSystemUIFont", ".AppleSystemUIFont", "System Font", sz, 0.0, false, 0)
}

extern "C-unwind" fn font_tool_tips_of_size(_cls: *mut c_void, _sel: *const c_char, size: f64) -> *mut c_void {
    let sz = sanitize_size(size, SMALL_SYSTEM_FONT_SIZE);
    build_font(".AppleSystemUIFont", ".AppleSystemUIFont", "System Font", sz, 0.0, false, 0)
}

extern "C-unwind" fn font_menu_of_size(_cls: *mut c_void, _sel: *const c_char, size: f64) -> *mut c_void {
    let sz = sanitize_size(size, SYSTEM_FONT_SIZE);
    build_font(".AppleSystemUIFont", ".AppleSystemUIFont", "System Font", sz, 0.0, false, 0)
}

extern "C-unwind" fn font_title_bar_of_size(_cls: *mut c_void, _sel: *const c_char, size: f64) -> *mut c_void {
    let sz = sanitize_size(size, SYSTEM_FONT_SIZE);
    build_font(
        ".AppleSystemUIFont",
        ".AppleSystemUIFontBold",
        "System Font Bold",
        sz,
        0.4,
        false,
        NS_FONT_TRAIT_BOLD,
    )
}

extern "C-unwind" fn font_with_name_size(
    _cls: *mut c_void,
    _sel: *const c_char,
    name: *const c_void,
    size: f64,
) -> *mut c_void {
    let raw = extract_string(name);
    let fam = if raw.is_empty() { ".AppleSystemUIFont" } else { raw.as_str() };
    let lower = fam.to_ascii_lowercase();
    let fixed = lower.contains("mono") || lower.contains("menlo") || lower.contains("courier");
    let bold = lower.contains("bold");
    let italic = lower.contains("italic") || lower.contains("oblique");
    let mut traits = 0u32;
    if bold { traits |= NS_FONT_TRAIT_BOLD; }
    if italic { traits |= NS_FONT_TRAIT_ITALIC; }
    if fixed { traits |= NS_FONT_TRAIT_MONOSPACE; }
    let sz = sanitize_size(size, SYSTEM_FONT_SIZE);
    build_font(fam, fam, fam, sz, if bold { 0.4 } else { 0.0 }, fixed, traits)
}

extern "C-unwind" fn font_with_descriptor_size(
    _cls: *mut c_void,
    _sel: *const c_char,
    desc: *const c_void,
    size: f64,
) -> *mut c_void {
    let dstate = descriptors()
        .lock()
        .unwrap()
        .get(&(desc as usize))
        .cloned()
        .unwrap_or_default();
    let sz = if size.is_finite() && size > 0.0 {
        sanitize_size(size, dstate.point_size)
    } else {
        sanitize_size(dstate.point_size, SYSTEM_FONT_SIZE)
    };
    let inst = build_font(
        &dstate.family,
        &dstate.postscript_name,
        &dstate.family,
        sz,
        dstate.weight,
        dstate.fixed_pitch,
        dstate.symbolic_traits,
    );
    if !desc.is_null() {
        if let Some(f) = store().lock().unwrap().fonts.get_mut(&(inst as usize)) {
            f.descriptor = desc as usize;
        }
    }
    inst
}

// --- NSFont instance methods ---

extern "C-unwind" fn font_family_name(obj: *mut c_void, _sel: *const c_char) -> *mut c_void {
    init_foundation_classes();
    let f = font_state_for(obj);
    // One made by its own name has that; its file knows which family it is of.
    if !f.font_name.is_empty() && !f.font_name.starts_with('.') {
        let file = obuntu_bridge_cg::ct_font::load_sfnt_for_family(&f.font_name);
        // One file may hold every weight of its family, under the name of only one.
        let plain = |s: &str| s.replace(' ', "");
        let (name, family) = (plain(&f.font_name), plain(&file.family_name));
        if file.postscript_name == f.font_name || !family.is_empty() && name.strip_prefix(&family).is_some_and(|rest| rest.is_empty() || rest.starts_with('-')) {
            return nsstring_from_str(&file.family_name);
        }
    }
    nsstring_from_str(&f.family)
}

extern "C-unwind" fn font_font_name(obj: *mut c_void, _sel: *const c_char) -> *mut c_void {
    init_foundation_classes();
    nsstring_from_str(&font_state_for(obj).font_name)
}

extern "C-unwind" fn font_display_name(obj: *mut c_void, _sel: *const c_char) -> *mut c_void {
    init_foundation_classes();
    nsstring_from_str(&font_state_for(obj).display_name)
}

extern "C-unwind" fn font_point_size(obj: *mut c_void, _sel: *const c_char) -> f64 {
    font_state_for(obj).size
}

extern "C-unwind" fn font_descriptor(obj: *mut c_void, _sel: *const c_char) -> *mut c_void {
    let fs = font_state_for(obj);
    if fs.descriptor != 0 {
        return fs.descriptor as *mut c_void;
    }
    let desc = make_descriptor(FontDescriptorState {
        family: fs.family,
        postscript_name: fs.font_name,
        point_size: fs.size,
        symbolic_traits: fs.symbolic_traits,
        weight: fs.weight,
        fixed_pitch: fs.fixed_pitch,
        extra_attrs: HashMap::new(),
    });
    if let Some(f) = store().lock().unwrap().fonts.get_mut(&(obj as usize)) {
        f.descriptor = desc as usize;
    }
    desc
}

extern "C-unwind" fn font_ascender(obj: *mut c_void, _sel: *const c_char) -> f64 {
    font_state_for(obj).size * 0.95
}

extern "C-unwind" fn font_descender(obj: *mut c_void, _sel: *const c_char) -> f64 {
    -font_state_for(obj).size * 0.24
}

extern "C-unwind" fn font_cap_height(obj: *mut c_void, _sel: *const c_char) -> f64 {
    font_state_for(obj).size * 0.72
}

extern "C-unwind" fn font_x_height(obj: *mut c_void, _sel: *const c_char) -> f64 {
    font_state_for(obj).size * 0.53
}

extern "C-unwind" fn font_leading(obj: *mut c_void, _sel: *const c_char) -> f64 {
    font_state_for(obj).size * 0.0
}

extern "C-unwind" fn font_italic_angle(_obj: *mut c_void, _sel: *const c_char) -> f64 {
    0.0
}

extern "C-unwind" fn font_underline_position(_obj: *mut c_void, _sel: *const c_char) -> f64 {
    -1.5
}

extern "C-unwind" fn font_underline_thickness(_obj: *mut c_void, _sel: *const c_char) -> f64 {
    1.0
}

extern "C-unwind" fn font_maximum_advancement(obj: *mut c_void, _sel: *const c_char) -> CGSize {
    CGSize {
        width: font_state_for(obj).size,
        height: 0.0,
    }
}

extern "C-unwind" fn font_is_fixed_pitch(obj: *mut c_void, _sel: *const c_char) -> usize {
    usize::from(font_state_for(obj).fixed_pitch)
}

extern "C-unwind" fn font_copy_with_zone(obj: *mut c_void, _sel: *const c_char, _zone: *mut c_void) -> *mut c_void {
    objc_retain(obj)
}

// --- NSFontDescriptor class & instance methods ---

extern "C-unwind" fn desc_with_name_size(
    _cls: *mut c_void,
    _sel: *const c_char,
    name: *const c_void,
    size: f64,
) -> *mut c_void {
    let raw = extract_string(name);
    let n = if raw.is_empty() { ".AppleSystemUIFont".to_owned() } else { raw };
    let lower = n.to_ascii_lowercase();
    let fixed = lower.contains("mono") || lower.contains("menlo") || lower.contains("courier");
    let mut traits = 0u32;
    if lower.contains("bold") { traits |= NS_FONT_TRAIT_BOLD; }
    if lower.contains("italic") { traits |= NS_FONT_TRAIT_ITALIC; }
    if fixed { traits |= NS_FONT_TRAIT_MONOSPACE; }
    make_descriptor(FontDescriptorState {
        family: n.clone(),
        postscript_name: n,
        point_size: sanitize_size(size, SYSTEM_FONT_SIZE),
        symbolic_traits: traits,
        weight: if (traits & NS_FONT_TRAIT_BOLD) != 0 { 0.4 } else { 0.0 },
        fixed_pitch: fixed,
        extra_attrs: HashMap::new(),
    })
}

extern "C-unwind" fn desc_with_attributes(
    _cls: *mut c_void,
    _sel: *const c_char,
    attrs: *mut c_void,
) -> *mut c_void {
    let mut st = FontDescriptorState::default();
    merge_attrs_dict(&mut st, attrs);
    make_descriptor(st)
}

extern "C-unwind" fn desc_init_with_attributes(
    obj: *mut c_void,
    _sel: *const c_char,
    attrs: *mut c_void,
) -> *mut c_void {
    let mut st = FontDescriptorState::default();
    merge_attrs_dict(&mut st, attrs);
    descriptors().lock().unwrap().insert(obj as usize, st);
    obj
}

extern "C-unwind" fn desc_by_adding_attributes(
    obj: *mut c_void,
    _sel: *const c_char,
    attrs: *mut c_void,
) -> *mut c_void {
    let mut st = descriptors()
        .lock()
        .unwrap()
        .get(&(obj as usize))
        .cloned()
        .unwrap_or_default();
    merge_attrs_dict(&mut st, attrs);
    make_descriptor(st)
}

extern "C-unwind" fn desc_with_symbolic_traits(
    obj: *mut c_void,
    _sel: *const c_char,
    traits: u32,
) -> *mut c_void {
    let mut st = descriptors()
        .lock()
        .unwrap()
        .get(&(obj as usize))
        .cloned()
        .unwrap_or_default();
    st.symbolic_traits = traits;
    st.fixed_pitch = (traits & NS_FONT_TRAIT_MONOSPACE) != 0;
    if (traits & NS_FONT_TRAIT_BOLD) != 0 && st.weight < 0.35 {
        st.weight = 0.4;
    }
    make_descriptor(st)
}

extern "C-unwind" fn desc_with_family(
    obj: *mut c_void,
    _sel: *const c_char,
    family: *const c_void,
) -> *mut c_void {
    let mut st = descriptors()
        .lock()
        .unwrap()
        .get(&(obj as usize))
        .cloned()
        .unwrap_or_default();
    let fam = extract_string(family);
    if !fam.is_empty() {
        st.family = fam.clone();
        st.postscript_name = fam;
    }
    make_descriptor(st)
}

extern "C-unwind" fn desc_with_size(
    obj: *mut c_void,
    _sel: *const c_char,
    size: f64,
) -> *mut c_void {
    let mut st = descriptors()
        .lock()
        .unwrap()
        .get(&(obj as usize))
        .cloned()
        .unwrap_or_default();
    st.point_size = sanitize_size(size, st.point_size);
    make_descriptor(st)
}

fn build_traits_dict(st: &FontDescriptorState) -> *mut c_void {
    init_foundation_classes();
    nsdict_from_pairs(vec![
        (nsstring_from_str("NSCTFontSymbolicTrait"), nsnumber_int(st.symbolic_traits as i64)),
        (nsstring_from_str("NSFontSymbolicTrait"), nsnumber_int(st.symbolic_traits as i64)),
        (nsstring_from_str("NSCTFontWeightTrait"), nsnumber_double(st.weight)),
        (nsstring_from_str("NSFontWeightTrait"), nsnumber_double(st.weight)),
    ])
}

extern "C-unwind" fn desc_object_for_key(
    obj: *mut c_void,
    _sel: *const c_char,
    key: *const c_void,
) -> *mut c_void {
    let k = extract_string(key);
    let st = descriptors()
        .lock()
        .unwrap()
        .get(&(obj as usize))
        .cloned()
        .unwrap_or_default();
    init_foundation_classes();
    match k.as_str() {
        "NSFontNameAttribute" => nsstring_from_str(&st.postscript_name),
        "NSFontFamilyAttribute" => nsstring_from_str(&st.family),
        "NSFontSizeAttribute" => nsnumber_double(st.point_size),
        "NSFontFaceAttribute" => {
            let face = if (st.symbolic_traits & NS_FONT_TRAIT_BOLD) != 0 {
                "Bold"
            } else if (st.symbolic_traits & NS_FONT_TRAIT_ITALIC) != 0 {
                "Italic"
            } else {
                "Regular"
            };
            nsstring_from_str(face)
        }
        "NSFontTraitsAttribute" | "NSCTFontTraitsAttribute" => build_traits_dict(&st),
        _ => st.extra_attrs.get(&k).copied().unwrap_or(0) as *mut c_void,
    }
}

extern "C-unwind" fn desc_font_attributes(obj: *mut c_void, _sel: *const c_char) -> *mut c_void {
    let st = descriptors()
        .lock()
        .unwrap()
        .get(&(obj as usize))
        .cloned()
        .unwrap_or_default();
    init_foundation_classes();
    let mut pairs = vec![
        (nsstring_from_str("NSFontNameAttribute"), nsstring_from_str(&st.postscript_name)),
        (nsstring_from_str("NSFontFamilyAttribute"), nsstring_from_str(&st.family)),
        (nsstring_from_str("NSFontSizeAttribute"), nsnumber_double(st.point_size)),
        (nsstring_from_str("NSFontTraitsAttribute"), build_traits_dict(&st)),
    ];
    for (k, v) in st.extra_attrs {
        if !matches!(
            k.as_str(),
            "NSFontNameAttribute"
                | "NSFontFamilyAttribute"
                | "NSFontSizeAttribute"
                | "NSFontTraitsAttribute"
        ) {
            pairs.push((nsstring_from_str(&k), v as *mut c_void));
        }
    }
    nsdict_from_pairs(pairs)
}

extern "C-unwind" fn desc_postscript_name(obj: *mut c_void, _sel: *const c_char) -> *mut c_void {
    let name = descriptors()
        .lock()
        .unwrap()
        .get(&(obj as usize))
        .map(|d| d.postscript_name.clone())
        .unwrap_or_else(|| ".AppleSystemUIFont".to_owned());
    init_foundation_classes();
    nsstring_from_str(&name)
}

extern "C-unwind" fn desc_point_size(obj: *mut c_void, _sel: *const c_char) -> f64 {
    descriptors()
        .lock()
        .unwrap()
        .get(&(obj as usize))
        .map(|d| d.point_size)
        .unwrap_or(SYSTEM_FONT_SIZE)
}

extern "C-unwind" fn desc_symbolic_traits(obj: *mut c_void, _sel: *const c_char) -> u32 {
    descriptors()
        .lock()
        .unwrap()
        .get(&(obj as usize))
        .map(|d| d.symbolic_traits)
        .unwrap_or(0)
}

// --- NSFontManager ---

fn appkit_weight_to_cgfloat(weight: isize) -> f64 {
    match weight {
        ..=2 => -0.8,
        3 => -0.6,
        4 => -0.4,
        5 => 0.0,
        6..=7 => 0.23,
        8 => 0.3,
        9 => 0.4,
        10..=11 => 0.56,
        _ => 0.62,
    }
}

fn cgfloat_weight_to_appkit(weight: f64, symbolic_traits: u32) -> isize {
    if weight >= 0.60 {
        12
    } else if weight >= 0.50 {
        10
    } else if weight >= 0.35 || (symbolic_traits & NS_FONT_TRAIT_BOLD) != 0 {
        9
    } else if weight >= 0.27 {
        8
    } else if weight >= 0.15 {
        6
    } else if weight >= -0.20 {
        5
    } else if weight >= -0.50 {
        4
    } else if weight >= -0.70 {
        3
    } else {
        2
    }
}

fn font_name_for_traits(family: &str, traits: u32) -> String {
    let bold = (traits & NS_FONT_TRAIT_BOLD) != 0;
    let italic = (traits & NS_FONT_TRAIT_ITALIC) != 0;
    if family == ".AppleSystemUIFont" {
        match (bold, italic) {
            (true, true) => ".AppleSystemUIFontBoldItalic".to_owned(),
            (true, false) => ".AppleSystemUIFontBold".to_owned(),
            (false, true) => ".AppleSystemUIFontItalic".to_owned(),
            (false, false) => ".AppleSystemUIFont".to_owned(),
        }
    } else {
        match (bold, italic) {
            (true, true) => format!("{family}-BoldItalic"),
            (true, false) => format!("{family}-Bold"),
            (false, true) => format!("{family}-Italic"),
            (false, false) => family.to_owned(),
        }
    }
}

extern "C-unwind" fn fm_shared_font_manager(_cls: *mut c_void, _sel: *const c_char) -> *mut c_void {
    let existing = SHARED_FONT_MANAGER.load(Ordering::Acquire);
    if existing != 0 {
        return existing as *mut c_void;
    }
    let cls = objc_getClass(b"NSFontManager\0".as_ptr() as *const c_char);
    let inst = class_createInstance(cls, 0);
    match SHARED_FONT_MANAGER.compare_exchange(0, inst as usize, Ordering::AcqRel, Ordering::Acquire) {
        Ok(_) => inst,
        Err(prev) => prev as *mut c_void,
    }
}

extern "C-unwind" fn fm_convert_to_have_trait(
    _obj: *mut c_void,
    _sel: *const c_char,
    font_obj: *mut c_void,
    trait_mask: usize,
) -> *mut c_void {
    if font_obj.is_null() {
        return std::ptr::null_mut();
    }
    let fs = font_state_for(font_obj);
    let mask = trait_mask as u32;
    let mut traits = fs.symbolic_traits;
    let mut weight = fs.weight;
    let mut fixed_pitch = fs.fixed_pitch;

    if (mask & NS_FONT_TRAIT_UNBOLD) != 0 {
        traits &= !NS_FONT_TRAIT_BOLD;
        if weight >= 0.35 {
            weight = 0.0;
        }
    }
    if (mask & NS_FONT_TRAIT_UNITALIC) != 0 {
        traits &= !NS_FONT_TRAIT_ITALIC;
    }
    let positive_bits = mask & !(NS_FONT_TRAIT_UNBOLD | NS_FONT_TRAIT_UNITALIC);
    traits |= positive_bits;
    if (positive_bits & NS_FONT_TRAIT_BOLD) != 0 && weight < 0.4 {
        weight = 0.4;
    }
    if (positive_bits & NS_FONT_TRAIT_MONOSPACE) != 0 {
        fixed_pitch = true;
    }
    let font_name = font_name_for_traits(&fs.family, traits);
    build_font(
        &fs.family,
        &font_name,
        &fs.display_name,
        fs.size,
        weight,
        fixed_pitch,
        traits,
    )
}

extern "C-unwind" fn fm_convert_to_not_have_trait(
    _obj: *mut c_void,
    _sel: *const c_char,
    font_obj: *mut c_void,
    trait_mask: usize,
) -> *mut c_void {
    if font_obj.is_null() {
        return std::ptr::null_mut();
    }
    let fs = font_state_for(font_obj);
    let mask = trait_mask as u32;
    let traits = fs.symbolic_traits & !mask;
    let weight = if (mask & NS_FONT_TRAIT_BOLD) != 0 && fs.weight >= 0.35 {
        0.0
    } else {
        fs.weight
    };
    let fixed_pitch = if (mask & NS_FONT_TRAIT_MONOSPACE) != 0 {
        false
    } else {
        fs.fixed_pitch
    };
    let font_name = font_name_for_traits(&fs.family, traits);
    build_font(
        &fs.family,
        &font_name,
        &fs.display_name,
        fs.size,
        weight,
        fixed_pitch,
        traits,
    )
}

extern "C-unwind" fn fm_convert_to_size(
    _obj: *mut c_void,
    _sel: *const c_char,
    font_obj: *mut c_void,
    size: f64,
) -> *mut c_void {
    if font_obj.is_null() {
        return std::ptr::null_mut();
    }
    let fs = font_state_for(font_obj);
    let sz = sanitize_size(size, fs.size);
    build_font(
        &fs.family,
        &fs.font_name,
        &fs.display_name,
        sz,
        fs.weight,
        fs.fixed_pitch,
        fs.symbolic_traits,
    )
}

extern "C-unwind" fn fm_convert_to_family(
    _obj: *mut c_void,
    _sel: *const c_char,
    font_obj: *mut c_void,
    family: *const c_void,
) -> *mut c_void {
    if font_obj.is_null() {
        return std::ptr::null_mut();
    }
    let fs = font_state_for(font_obj);
    let raw = extract_string(family);
    let fam = if raw.is_empty() { fs.family } else { raw };
    let lower = fam.to_ascii_lowercase();
    let fixed_pitch = fs.fixed_pitch
        || lower.contains("mono")
        || lower.contains("menlo")
        || lower.contains("courier");
    let font_name = font_name_for_traits(&fam, fs.symbolic_traits);
    build_font(&fam, &font_name, &fam, fs.size, fs.weight, fixed_pitch, fs.symbolic_traits)
}

extern "C-unwind" fn fm_convert_to_face(
    _obj: *mut c_void,
    _sel: *const c_char,
    font_obj: *mut c_void,
    typeface: *const c_void,
) -> *mut c_void {
    if font_obj.is_null() {
        return std::ptr::null_mut();
    }
    let fs = font_state_for(font_obj);
    let raw = extract_string(typeface);
    let face = if raw.is_empty() { fs.font_name } else { raw };
    let lower = face.to_ascii_lowercase();
    let mut traits = fs.symbolic_traits;
    let mut weight = fs.weight;
    if lower.contains("bold") {
        traits |= NS_FONT_TRAIT_BOLD;
        if weight < 0.4 {
            weight = 0.4;
        }
    }
    if lower.contains("italic") || lower.contains("oblique") {
        traits |= NS_FONT_TRAIT_ITALIC;
    }
    build_font(&fs.family, &face, &face, fs.size, weight, fs.fixed_pitch, traits)
}

extern "C-unwind" fn fm_font_with_family_traits_weight_size(
    _obj: *mut c_void,
    _sel: *const c_char,
    family: *const c_void,
    traits: usize,
    weight: isize,
    size: f64,
) -> *mut c_void {
    let raw = extract_string(family);
    let fam = if raw.is_empty() { ".AppleSystemUIFont".to_owned() } else { raw };
    let lower = fam.to_ascii_lowercase();
    let mut sym_traits = (traits as u32) & !(NS_FONT_TRAIT_UNBOLD | NS_FONT_TRAIT_UNITALIC);
    let mut w = appkit_weight_to_cgfloat(weight);
    if weight >= 9 {
        sym_traits |= NS_FONT_TRAIT_BOLD;
    } else if (sym_traits & NS_FONT_TRAIT_BOLD) != 0 && w < 0.4 {
        w = 0.4;
    }
    let fixed_pitch = (sym_traits & NS_FONT_TRAIT_MONOSPACE) != 0
        || lower.contains("mono")
        || lower.contains("menlo")
        || lower.contains("courier");
    let font_name = font_name_for_traits(&fam, sym_traits);
    build_font(
        &fam,
        &font_name,
        &fam,
        sanitize_size(size, SYSTEM_FONT_SIZE),
        w,
        fixed_pitch,
        sym_traits,
    )
}

extern "C-unwind" fn fm_traits_of_font(_obj: *mut c_void, _sel: *const c_char, font_obj: *mut c_void) -> usize {
    if font_obj.is_null() {
        return 0;
    }
    font_state_for(font_obj).symbolic_traits as usize
}

extern "C-unwind" fn fm_weight_of_font(_obj: *mut c_void, _sel: *const c_char, font_obj: *mut c_void) -> isize {
    if font_obj.is_null() {
        return 5;
    }
    let fs = font_state_for(font_obj);
    cgfloat_weight_to_appkit(fs.weight, fs.symbolic_traits)
}

fn installed_fonts() -> &'static [obuntu_bridge_wayland::InstalledFont] {
    static FONTS: OnceLock<Vec<obuntu_bridge_wayland::InstalledFont>> = OnceLock::new();
    FONTS.get_or_init(|| obuntu_bridge_wayland::TextEngine::global().installed_fonts())
}

/// Fontconfig weight -> AppKit weight (0..15, 5 = regular, 9 = bold).
pub fn appkit_weight_from_fc(w: i32) -> isize {
    match w {
        i32::MIN..=20 => 2,
        21..=45 => 3,
        46..=60 => 4,
        61..=90 => 5,
        91..=140 => 6,
        141..=190 => 8,
        191..=202 => 9,
        203..=207 => 10,
        _ => 11,
    }
}

/// `NSFontTraitMask` bits for an installed face.
pub fn appkit_traits_for(f: &obuntu_bridge_wayland::InstalledFont) -> usize {
    const NS_ITALIC: usize = 0x1;
    const NS_BOLD: usize = 0x2;
    const NS_FIXED_PITCH: usize = 0x400;
    let mut t = 0;
    if f.slant >= 100 {
        t |= NS_ITALIC;
    }
    if f.weight >= 180 {
        t |= NS_BOLD;
    }
    if f.monospace {
        t |= NS_FIXED_PITCH;
    }
    t
}

extern "C-unwind" fn fm_available_font_families(_obj: *mut c_void, _sel: *const c_char) -> *mut c_void {
    init_foundation_classes();
    let mut fams: Vec<&str> = installed_fonts().iter().map(|f| f.family.as_str()).collect();
    fams.dedup();
    nsarray_from_vec(fams.into_iter().map(nsstring_from_str).collect())
}

extern "C-unwind" fn fm_available_fonts(_obj: *mut c_void, _sel: *const c_char) -> *mut c_void {
    init_foundation_classes();
    nsarray_from_vec(installed_fonts().iter().map(|f| nsstring_from_str(&f.postscript_name)).collect())
}

/// `-availableMembersOfFontFamily:`: `[[postscriptName, style, weight, traits], ...]`, or nil
/// for an unknown family.
extern "C-unwind" fn fm_available_members(_obj: *mut c_void, _sel: *const c_char, family: *mut c_void) -> *mut c_void {
    init_foundation_classes();
    let fam = extract_string(family);
    let members: Vec<*mut c_void> = installed_fonts()
        .iter()
        .filter(|f| f.family.eq_ignore_ascii_case(&fam))
        .map(|f| {
            nsarray_from_vec(vec![
                nsstring_from_str(&f.postscript_name),
                nsstring_from_str(&f.style),
                nsnumber_int(appkit_weight_from_fc(f.weight) as i64),
                nsnumber_int(appkit_traits_for(f) as i64),
            ])
        })
        .collect();
    if members.is_empty() {
        return std::ptr::null_mut();
    }
    nsarray_from_vec(members)
}

/// Register `NSFont`, `NSFontDescriptor`, and `NSFontManager` Objective-C classes.
pub fn register_font_classes(ns_obj: *const ObjcClass) -> (*const ObjcClass, *const ObjcClass) {
    let font_desc = reg_class("NSFontDescriptor", ns_obj);
    add_class_method(font_desc, "fontDescriptorWithName:size:", desc_with_name_size as *const c_void);
    add_class_method(font_desc, "fontDescriptorWithFontAttributes:", desc_with_attributes as *const c_void);
    add_method(font_desc, "initWithFontAttributes:", desc_init_with_attributes as *const c_void);
    add_method(font_desc, "fontDescriptorByAddingAttributes:", desc_by_adding_attributes as *const c_void);
    add_method(font_desc, "fontDescriptorWithSymbolicTraits:", desc_with_symbolic_traits as *const c_void);
    add_method(font_desc, "fontDescriptorWithFamily:", desc_with_family as *const c_void);
    add_method(font_desc, "fontDescriptorWithSize:", desc_with_size as *const c_void);
    add_method(font_desc, "objectForKey:", desc_object_for_key as *const c_void);
    add_method(font_desc, "fontAttributes", desc_font_attributes as *const c_void);
    add_method(font_desc, "postscriptName", desc_postscript_name as *const c_void);
    add_method(font_desc, "pointSize", desc_point_size as *const c_void);
    add_method(font_desc, "symbolicTraits", desc_symbolic_traits as *const c_void);
    add_method(font_desc, "copyWithZone:", font_copy_with_zone as *const c_void);

    let font = reg_class("NSFont", ns_obj);
    add_class_method(font, "systemFontSize", font_system_font_size as *const c_void);
    add_class_method(font, "smallSystemFontSize", font_small_system_font_size as *const c_void);
    add_class_method(font, "labelFontSize", font_label_font_size as *const c_void);
    add_class_method(font, "systemFontOfSize:", font_system_of_size as *const c_void);
    add_class_method(font, "systemFontOfSize:weight:", font_system_of_size_weight as *const c_void);
    add_class_method(font, "boldSystemFontOfSize:", font_bold_system_of_size as *const c_void);
    add_class_method(font, "monospacedSystemFontOfSize:weight:", font_monospaced_system_of_size_weight as *const c_void);
    add_class_method(font, "monospacedDigitSystemFontOfSize:weight:", font_monospaced_digit_system_of_size_weight as *const c_void);
    add_class_method(font, "userFontOfSize:", font_user_of_size as *const c_void);
    add_class_method(font, "userFixedPitchFontOfSize:", font_user_fixed_pitch_of_size as *const c_void);
    add_class_method(font, "labelFontOfSize:", font_label_of_size as *const c_void);
    add_class_method(font, "menuFontOfSize:", font_menu_of_size as *const c_void);
    add_class_method(font, "titleBarFontOfSize:", font_title_bar_of_size as *const c_void);
    add_class_method(font, "controlContentFontOfSize:", font_menu_of_size as *const c_void);
    add_class_method(font, "messageFontOfSize:", font_menu_of_size as *const c_void);
    add_class_method(font, "toolTipsFontOfSize:", font_tool_tips_of_size as *const c_void);
    add_class_method(font, "fontWithName:size:", font_with_name_size as *const c_void);
    add_class_method(font, "fontWithDescriptor:size:", font_with_descriptor_size as *const c_void);

    add_method(font, "familyName", font_family_name as *const c_void);
    add_method(font, "fontName", font_font_name as *const c_void);
    add_method(font, "displayName", font_display_name as *const c_void);
    add_method(font, "pointSize", font_point_size as *const c_void);
    add_method(font, "fontDescriptor", font_descriptor as *const c_void);
    add_method(font, "ascender", font_ascender as *const c_void);
    add_method(font, "descender", font_descender as *const c_void);
    add_method(font, "capHeight", font_cap_height as *const c_void);
    add_method(font, "xHeight", font_x_height as *const c_void);
    add_method(font, "leading", font_leading as *const c_void);
    add_method(font, "italicAngle", font_italic_angle as *const c_void);
    add_method(font, "underlinePosition", font_underline_position as *const c_void);
    add_method(font, "underlineThickness", font_underline_thickness as *const c_void);
    add_method(font, "maximumAdvancement", font_maximum_advancement as *const c_void);
    add_method(font, "isFixedPitch", font_is_fixed_pitch as *const c_void);
    add_method(font, "copyWithZone:", font_copy_with_zone as *const c_void);

    let font_mgr = reg_class("NSFontManager", ns_obj);
    add_class_method(font_mgr, "sharedFontManager", fm_shared_font_manager as *const c_void);
    add_method(font_mgr, "convertFont:toHaveTrait:", fm_convert_to_have_trait as *const c_void);
    add_method(font_mgr, "convertFont:toNotHaveTrait:", fm_convert_to_not_have_trait as *const c_void);
    add_method(font_mgr, "convertFont:toSize:", fm_convert_to_size as *const c_void);
    add_method(font_mgr, "convertFont:toFamily:", fm_convert_to_family as *const c_void);
    add_method(font_mgr, "convertFont:toFace:", fm_convert_to_face as *const c_void);
    add_method(font_mgr, "fontWithFamily:traits:weight:size:", fm_font_with_family_traits_weight_size as *const c_void);
    add_method(font_mgr, "traitsOfFont:", fm_traits_of_font as *const c_void);
    add_method(font_mgr, "weightOfFont:", fm_weight_of_font as *const c_void);
    add_method(font_mgr, "availableFontFamilies", fm_available_font_families as *const c_void);
    add_method(font_mgr, "availableFonts", fm_available_fonts as *const c_void);
    add_method(font_mgr, "availableMembersOfFontFamily:", fm_available_members as *const c_void);

    (font, font_desc)
}
