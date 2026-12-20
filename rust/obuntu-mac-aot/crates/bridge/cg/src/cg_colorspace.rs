//! CoreGraphics `CGColorSpace` implementation with real `CFStringRef` name globals,
//! ICC v4.3 profile generation (`CGColorSpaceCopyICCData` / `CGColorSpaceCopyICCProfile` /
//! `CGColorSpaceCreateWithICCData`), color-space model queries, and wide-gamut / extended-range
//! inspection for Chromium `gfx::ColorSpace::FromCGColorSpace` & `display::ScreenInfo`.

use crate::types::CGColorSpace;
use obuntu_abi_darwin::sysctl::{
    cf_data_create, cf_data_get_byte_ptr, cf_data_get_length, cf_string_create_with_cstr,
    cf_string_get_cstr_ptr,
};
use obuntu_abi_objc::runtime::{is_objc_instance, objc_msgSend};
use obuntu_abi_objc::selector::intern_sel;
use std::collections::HashMap;
use std::ffi::{c_char, c_void, CStr, CString};
use std::sync::{Mutex, OnceLock};

pub const MODEL_UNKNOWN: i32 = -1;
pub const MODEL_MONO: i32 = 0;
pub const MODEL_RGB: i32 = 1;
pub const MODEL_CMYK: i32 = 2;
pub const MODEL_LAB: i32 = 3;
pub const MODEL_INDEXED: i32 = 5;
pub const MODEL_PATTERN: i32 = 6;

const CF_TYPE_ID_CG_COLOR_SPACE: usize = 42;

// --- Interned immortal CFStringRef names & global slots ---

static INTERNED_NAMES: OnceLock<Mutex<HashMap<String, usize>>> = OnceLock::new();

pub(crate) fn intern_cf_name(name: &str) -> *mut c_void {
    let mut map = INTERNED_NAMES
        .get_or_init(|| Mutex::new(HashMap::new()))
        .lock()
        .unwrap();
    if let Some(&ptr) = map.get(name) {
        return ptr as *mut c_void;
    }
    let cs = CString::new(name).unwrap_or_else(|_| CString::new("kCGColorSpaceSRGB").unwrap());
    let cf = cf_string_create_with_cstr(std::ptr::null(), cs.as_ptr(), 0x0800_0100);
    map.insert(name.to_owned(), cf as usize);
    cf
}

struct ColorSpaceGlobals {
    slots: Vec<(&'static str, Box<usize>)>,
}

static CS_GLOBALS: OnceLock<ColorSpaceGlobals> = OnceLock::new();

fn cs_globals() -> &'static ColorSpaceGlobals {
    CS_GLOBALS.get_or_init(|| {
        let names: &[(&'static str, &'static str)] = &[
            ("_kCGColorSpaceSRGB", "kCGColorSpaceSRGB"),
            ("_kCGColorSpaceGenericRGB", "kCGColorSpaceGenericRGB"),
            ("_kCGColorSpaceGenericRGBLinear", "kCGColorSpaceGenericRGBLinear"),
            ("_kCGColorSpaceDisplayP3", "kCGColorSpaceDisplayP3"),
            ("_kCGColorSpaceGenericGray", "kCGColorSpaceGenericGray"),
            ("_kCGColorSpaceGenericGrayGamma2_2", "kCGColorSpaceGenericGrayGamma2_2"),
            ("_kCGColorSpaceGenericCMYK", "kCGColorSpaceGenericCMYK"),
            ("_kCGColorSpaceGenericXYZ", "kCGColorSpaceGenericXYZ"),
            ("_kCGColorSpaceGenericLab", "kCGColorSpaceGenericLab"),
            ("_kCGColorSpaceLinearSRGB", "kCGColorSpaceLinearSRGB"),
            ("_kCGColorSpaceLinearGray", "kCGColorSpaceLinearGray"),
            ("_kCGColorSpaceExtendedSRGB", "kCGColorSpaceExtendedSRGB"),
            ("_kCGColorSpaceExtendedLinearSRGB", "kCGColorSpaceExtendedLinearSRGB"),
            ("_kCGColorSpaceExtendedGray", "kCGColorSpaceExtendedGray"),
            ("_kCGColorSpaceExtendedLinearGray", "kCGColorSpaceExtendedLinearGray"),
            ("_kCGColorSpaceExtendedDisplayP3", "kCGColorSpaceExtendedDisplayP3"),
            ("_kCGColorSpaceExtendedLinearDisplayP3", "kCGColorSpaceExtendedLinearDisplayP3"),
            ("_kCGColorSpaceExtendedITUR_2020", "kCGColorSpaceExtendedITUR_2020"),
            ("_kCGColorSpaceExtendedLinearITUR_2020", "kCGColorSpaceExtendedLinearITUR_2020"),
            ("_kCGColorSpaceITUR_709", "kCGColorSpaceITUR_709"),
            ("_kCGColorSpaceITUR_2020", "kCGColorSpaceITUR_2020"),
            ("_kCGColorSpaceITUR_2100_HLG", "kCGColorSpaceITUR_2100_HLG"),
            ("_kCGColorSpaceITUR_2100_PQ", "kCGColorSpaceITUR_2100_PQ"),
            ("_kCGColorSpaceAdobeRGB1998", "kCGColorSpaceAdobeRGB1998"),
            ("_kCGColorSpaceACESCGLinear", "kCGColorSpaceACESCGLinear"),
            ("_kCGColorSpaceROMMRGB", "kCGColorSpaceROMMRGB"),
            ("_kCGColorSpaceDCIP3", "kCGColorSpaceDCIP3"),
        ];
        let slots = names
            .iter()
            .map(|&(sym, val)| (sym, Box::new(intern_cf_name(val) as usize)))
            .collect();
        ColorSpaceGlobals { slots }
    })
}

// --- Custom ICC profile storage for CGColorSpaceCreateWithICCData ---

static CUSTOM_ICC: OnceLock<Mutex<HashMap<usize, Vec<u8>>>> = OnceLock::new();

fn custom_icc_map() -> &'static Mutex<HashMap<usize, Vec<u8>>> {
    CUSTOM_ICC.get_or_init(|| Mutex::new(HashMap::new()))
}

pub(crate) fn set_custom_icc(space_addr: usize, icc: Vec<u8>) {
    if space_addr != 0 && !icc.is_empty() {
        custom_icc_map().lock().unwrap().insert(space_addr, icc);
    }
}

pub(crate) fn remove_custom_icc(space_addr: usize) {
    if let Some(m) = CUSTOM_ICC.get() {
        m.lock().unwrap().remove(&space_addr);
    }
}

// --- Minimal valid ICC v4.3 profile builder ---

fn s15f16(v: f64) -> [u8; 4] {
    ((v * 65536.0).round() as i32).to_be_bytes()
}

fn icc_xyz_tag(x: f64, y: f64, z: f64) -> Vec<u8> {
    let mut b = Vec::with_capacity(20);
    b.extend_from_slice(b"XYZ ");
    b.extend_from_slice(&[0u8; 4]);
    b.extend_from_slice(&s15f16(x));
    b.extend_from_slice(&s15f16(y));
    b.extend_from_slice(&s15f16(z));
    b
}

fn icc_mluc_tag(text: &str) -> Vec<u8> {
    let utf16: Vec<u16> = text.encode_utf16().collect();
    let str_len = (utf16.len() * 2) as u32;
    let mut b = Vec::with_capacity(28 + str_len as usize);
    b.extend_from_slice(b"mluc");
    b.extend_from_slice(&[0u8; 4]);
    b.extend_from_slice(&1u32.to_be_bytes()); // record count
    b.extend_from_slice(&12u32.to_be_bytes()); // record size
    b.extend_from_slice(b"enUS");
    b.extend_from_slice(&str_len.to_be_bytes());
    b.extend_from_slice(&28u32.to_be_bytes()); // offset from tag start
    for u in utf16 {
        b.extend_from_slice(&u.to_be_bytes());
    }
    b
}

fn icc_para_srgb(linear: bool) -> Vec<u8> {
    let mut b = Vec::new();
    b.extend_from_slice(b"para");
    b.extend_from_slice(&[0u8; 4]);
    if linear {
        b.extend_from_slice(&0u16.to_be_bytes()); // funcType 0: Y = X^g
        b.extend_from_slice(&0u16.to_be_bytes());
        b.extend_from_slice(&s15f16(1.0));
    } else {
        b.extend_from_slice(&3u16.to_be_bytes()); // funcType 3: IEC 61966-2-1 sRGB
        b.extend_from_slice(&0u16.to_be_bytes());
        b.extend_from_slice(&s15f16(2.4));
        b.extend_from_slice(&s15f16(1.0 / 1.055));
        b.extend_from_slice(&s15f16(0.055 / 1.055));
        b.extend_from_slice(&s15f16(1.0 / 12.92));
        b.extend_from_slice(&s15f16(0.04045));
    }
    b
}

pub fn build_icc_profile(model: i32, name: &str) -> Vec<u8> {
    let lower = name.to_ascii_lowercase();
    let linear = lower.contains("linear");
    let p3 = lower.contains("p3");
    let is_gray = model == MODEL_MONO;

    let desc_text = if p3 {
        "Display P3"
    } else if is_gray {
        "Generic Gray"
    } else {
        "sRGB IEC61966-2.1"
    };
    let desc = icc_mluc_tag(desc_text);
    let cprt = icc_mluc_tag("Obuntu ColorSync");
    let wtpt = icc_xyz_tag(0.9642, 1.0, 0.8249);
    let trc = icc_para_srgb(linear);

    let mut payloads: Vec<Vec<u8>> = Vec::new();
    let mut entries: Vec<([u8; 4], usize)> = Vec::new();
    let mut push_payload = |data: Vec<u8>| -> usize {
        let idx = payloads.len();
        payloads.push(data);
        idx
    };
    let i_desc = push_payload(desc);
    let i_cprt = push_payload(cprt);
    let i_wtpt = push_payload(wtpt);
    let i_trc = push_payload(trc);
    entries.push((*b"desc", i_desc));
    entries.push((*b"cprt", i_cprt));
    entries.push((*b"wtpt", i_wtpt));
    if is_gray {
        entries.push((*b"kTRC", i_trc));
    } else {
        let (r, g, b) = if p3 {
            (
                (0.515121, 0.241196, -0.001053),
                (0.291977, 0.692245, 0.041885),
                (0.157104, 0.066574, 0.784073),
            )
        } else {
            (
                (0.43606567, 0.22248840, 0.01391602),
                (0.38514709, 0.71687317, 0.09707642),
                (0.14306641, 0.06060791, 0.71409607),
            )
        };
        let i_r = push_payload(icc_xyz_tag(r.0, r.1, r.2));
        let i_g = push_payload(icc_xyz_tag(g.0, g.1, g.2));
        let i_b = push_payload(icc_xyz_tag(b.0, b.1, b.2));
        entries.push((*b"rXYZ", i_r));
        entries.push((*b"gXYZ", i_g));
        entries.push((*b"bXYZ", i_b));
        entries.push((*b"rTRC", i_trc));
        entries.push((*b"gTRC", i_trc));
        entries.push((*b"bTRC", i_trc));
    }

    let table_end = 128 + 4 + entries.len() * 12;
    let mut offsets = Vec::with_capacity(payloads.len());
    let mut cursor = (table_end + 3) & !3;
    for p in &payloads {
        offsets.push(cursor);
        cursor = (cursor + p.len() + 3) & !3;
    }

    let mut out = vec![0u8; cursor];
    out[0..4].copy_from_slice(&(cursor as u32).to_be_bytes());
    out[8..12].copy_from_slice(&0x0430_0000u32.to_be_bytes()); // ICC v4.3
    out[12..16].copy_from_slice(b"mntr");
    out[16..20].copy_from_slice(if is_gray { b"GRAY" } else { b"RGB " });
    out[20..24].copy_from_slice(b"XYZ ");
    out[36..40].copy_from_slice(b"acsp");
    out[40..44].copy_from_slice(b"APPL");
    out[68..72].copy_from_slice(&s15f16(0.9642));
    out[72..76].copy_from_slice(&s15f16(1.0));
    out[76..80].copy_from_slice(&s15f16(0.8249));

    out[128..132].copy_from_slice(&(entries.len() as u32).to_be_bytes());
    for (k, (sig, pidx)) in entries.iter().enumerate() {
        let base = 132 + k * 12;
        out[base..base + 4].copy_from_slice(sig);
        out[base + 4..base + 8].copy_from_slice(&(offsets[*pidx] as u32).to_be_bytes());
        out[base + 8..base + 12].copy_from_slice(&(payloads[*pidx].len() as u32).to_be_bytes());
    }
    for (pidx, p) in payloads.iter().enumerate() {
        let off = offsets[pidx];
        out[off..off + p.len()].copy_from_slice(p);
    }
    out
}

// --- Helpers ---

pub(crate) fn decode_colorspace_name(name: *const c_void) -> String {
    if (name as usize) <= 0x1000 {
        return "kCGColorSpaceSRGB".to_owned();
    }
    let cf_ptr = cf_string_get_cstr_ptr(name, 0x0800_0100);
    if !cf_ptr.is_null() {
        let s = unsafe { CStr::from_ptr(cf_ptr).to_string_lossy().into_owned() };
        if !s.is_empty() {
            return s;
        }
    }
    if is_objc_instance(name) {
        let utf8 = objc_msgSend(name as *mut c_void, intern_sel("UTF8String"), 0, 0, 0, 0)
            as *const c_char;
        if !utf8.is_null() {
            let s = unsafe { CStr::from_ptr(utf8).to_string_lossy().into_owned() };
            if !s.is_empty() {
                return s;
            }
        }
        return "kCGColorSpaceSRGB".to_owned();
    }
    let raw = unsafe { CStr::from_ptr(name as *const c_char).to_string_lossy().into_owned() };
    if raw.is_empty() { "kCGColorSpaceSRGB".to_owned() } else { raw }
}

fn canonical_name_for_space(space: &CGColorSpace) -> &str {
    match space.name.as_str() {
        "" | "kCGColorSpaceDeviceRGB" => "kCGColorSpaceSRGB",
        "kCGColorSpaceDeviceGray" => "kCGColorSpaceGenericGray",
        "kCGColorSpaceDeviceCMYK" => "kCGColorSpaceGenericCMYK",
        other => other,
    }
}

fn model_for_space(space: &CGColorSpace) -> i32 {
    let lower = space.name.to_ascii_lowercase();
    if lower.contains("indexed") {
        MODEL_INDEXED
    } else if lower.contains("pattern") {
        MODEL_PATTERN
    } else if lower.contains("lab") {
        MODEL_LAB
    } else if space.components == 1 || lower.contains("gray") {
        MODEL_MONO
    } else if space.components == 4 || lower.contains("cmyk") {
        MODEL_CMYK
    } else {
        MODEL_RGB
    }
}

// --- CoreGraphics CGColorSpace C ABI Exports ---

pub extern "C" fn cg_color_space_create_with_name(name: *const c_void) -> *mut c_void {
    let resolved = decode_colorspace_name(name);
    let lower = resolved.to_ascii_lowercase();
    let components = if lower.contains("gray") {
        1
    } else if lower.contains("cmyk") {
        4
    } else {
        3
    };
    Box::into_raw(Box::new(CGColorSpace { name: resolved, components })) as *mut c_void
}

pub extern "C" fn cg_color_space_create_device_cmyk() -> *mut c_void {
    Box::into_raw(Box::new(CGColorSpace {
        name: "kCGColorSpaceDeviceCMYK".into(),
        components: 4,
    })) as *mut c_void
}

pub extern "C" fn cg_color_space_create_with_icc_data(data: *const c_void) -> *mut c_void {
    if (data as usize) <= 0x1000 {
        return std::ptr::null_mut();
    }
    let len = cf_data_get_length(data);
    let ptr = cf_data_get_byte_ptr(data);
    if ptr.is_null() || len < 20 || (len as usize) > 16 * 1024 * 1024 {
        return std::ptr::null_mut();
    }
    let bytes = unsafe { std::slice::from_raw_parts(ptr, len as usize) };
    let (name, components) = match &bytes[16..20] {
        b"GRAY" => ("kCGColorSpaceGenericGray", 1u32),
        b"CMYK" => ("kCGColorSpaceGenericCMYK", 4u32),
        _ => {
            // Detect Display P3 profiles embedded in UTF-16BE `mluc` or ASCII `desc`.
            let is_p3 = bytes.windows(10).any(|w| w == b"Display P3")
                || bytes
                    .windows(20)
                    .any(|w| w == b"\0D\0i\0s\0p\0l\0a\0y\0 \0P\03");
            if is_p3 {
                ("kCGColorSpaceDisplayP3", 3u32)
            } else {
                ("kCGColorSpaceSRGB", 3u32)
            }
        }
    };
    let space = Box::into_raw(Box::new(CGColorSpace {
        name: name.into(),
        components,
    }));
    if bytes.len() >= 128 && &bytes[36..40] == b"acsp" {
        set_custom_icc(space as usize, bytes.to_vec());
    }
    space as *mut c_void
}

pub extern "C" fn cg_color_space_get_name(space: *const c_void) -> *const c_void {
    if (space as usize) <= 0x1000 {
        return std::ptr::null();
    }
    let sp = unsafe { &*(space as *const CGColorSpace) };
    intern_cf_name(canonical_name_for_space(sp)) as *const c_void
}

pub extern "C" fn cg_color_space_copy_name(space: *const c_void) -> *mut c_void {
    if (space as usize) <= 0x1000 {
        return std::ptr::null_mut();
    }
    let sp = unsafe { &*(space as *const CGColorSpace) };
    let name = canonical_name_for_space(sp);
    let cstr = CString::new(name).unwrap_or_else(|_| CString::new("kCGColorSpaceSRGB").unwrap());
    cf_string_create_with_cstr(std::ptr::null(), cstr.as_ptr(), 0x0800_0100)
}

pub extern "C" fn cg_color_space_copy_icc_data(space: *const c_void) -> *mut c_void {
    if (space as usize) <= 0x1000 {
        return std::ptr::null_mut();
    }
    if let Some(custom) = custom_icc_map().lock().unwrap().get(&(space as usize)).cloned() {
        return cf_data_create(std::ptr::null(), custom.as_ptr(), custom.len() as isize);
    }
    let sp = unsafe { &*(space as *const CGColorSpace) };
    let model = model_for_space(sp);
    let icc = build_icc_profile(model, canonical_name_for_space(sp));
    cf_data_create(std::ptr::null(), icc.as_ptr(), icc.len() as isize)
}

pub extern "C" fn cg_color_space_copy_property_list(space: *const c_void) -> *mut c_void {
    if (space as usize) <= 0x1000 {
        return std::ptr::null_mut();
    }
    if custom_icc_map().lock().unwrap().contains_key(&(space as usize)) {
        return cg_color_space_copy_icc_data(space);
    }
    cg_color_space_copy_name(space)
}

pub extern "C" fn cg_color_space_get_model(space: *const c_void) -> i32 {
    if (space as usize) <= 0x1000 {
        return MODEL_UNKNOWN;
    }
    let sp = unsafe { &*(space as *const CGColorSpace) };
    model_for_space(sp)
}

pub extern "C" fn cg_color_space_get_number_of_components(space: *const c_void) -> usize {
    if (space as usize) <= 0x1000 {
        return 0;
    }
    unsafe { (*(space as *const CGColorSpace)).components as usize }
}

pub extern "C" fn cg_color_space_uses_extended_range(space: *const c_void) -> bool {
    if (space as usize) <= 0x1000 {
        return false;
    }
    let lower = unsafe { &(*(space as *const CGColorSpace)).name }.to_ascii_lowercase();
    lower.contains("extended") || lower.contains("2100") || lower.contains("acescg")
}

pub extern "C" fn cg_color_space_is_wide_gamut_rgb(space: *const c_void) -> bool {
    if (space as usize) <= 0x1000 {
        return false;
    }
    let sp = unsafe { &*(space as *const CGColorSpace) };
    if model_for_space(sp) != MODEL_RGB {
        return false;
    }
    let lower = sp.name.to_ascii_lowercase();
    lower.contains("p3")
        || lower.contains("2020")
        || lower.contains("2100")
        || lower.contains("adobergb")
        || lower.contains("romm")
        || lower.contains("acescg")
}

pub extern "C" fn cg_color_space_uses_itur_2100_tf(space: *const c_void) -> bool {
    if (space as usize) <= 0x1000 {
        return false;
    }
    let lower = unsafe { &(*(space as *const CGColorSpace)).name }.to_ascii_lowercase();
    lower.contains("2100") || lower.contains("hlg") || lower.contains("pq")
}

pub extern "C" fn cg_color_space_is_hdr(space: *const c_void) -> bool {
    cg_color_space_uses_itur_2100_tf(space) || cg_color_space_uses_extended_range(space)
}

pub extern "C" fn cg_color_space_get_type_id() -> usize {
    CF_TYPE_ID_CG_COLOR_SPACE
}

pub fn register_symbols(syms: &mut HashMap<&'static str, usize>) {
    let entries: &[(&'static str, usize)] = &[
        ("_CGColorSpaceCreateWithName", cg_color_space_create_with_name as *const () as usize),
        ("_CGColorSpaceCreateDeviceCMYK", cg_color_space_create_device_cmyk as *const () as usize),
        ("_CGColorSpaceCreateWithICCData", cg_color_space_create_with_icc_data as *const () as usize),
        ("_CGColorSpaceCreateWithICCProfile", cg_color_space_create_with_icc_data as *const () as usize),
        ("_CGColorSpaceGetName", cg_color_space_get_name as *const () as usize),
        ("_CGColorSpaceCopyName", cg_color_space_copy_name as *const () as usize),
        ("_CGColorSpaceCopyICCData", cg_color_space_copy_icc_data as *const () as usize),
        ("_CGColorSpaceCopyICCProfile", cg_color_space_copy_icc_data as *const () as usize),
        ("_CGColorSpaceCopyPropertyList", cg_color_space_copy_property_list as *const () as usize),
        ("_CGColorSpaceGetModel", cg_color_space_get_model as *const () as usize),
        ("_CGColorSpaceGetNumberOfComponents", cg_color_space_get_number_of_components as *const () as usize),
        ("_CGColorSpaceUsesExtendedRange", cg_color_space_uses_extended_range as *const () as usize),
        ("_CGColorSpaceIsWideGamutRGB", cg_color_space_is_wide_gamut_rgb as *const () as usize),
        ("_CGColorSpaceUsesITUR_2100TF", cg_color_space_uses_itur_2100_tf as *const () as usize),
        ("_CGColorSpaceIsHDR", cg_color_space_is_hdr as *const () as usize),
        ("_CGColorSpaceGetTypeID", cg_color_space_get_type_id as *const () as usize),
    ];
    for &(k, v) in entries {
        syms.insert(k, v);
    }
    for (sym, slot) in &cs_globals().slots {
        syms.insert(*sym, (slot.as_ref() as *const usize) as usize);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{cg_color_space_release, cg_display_copy_colorspace, register_symbols};
    use obuntu_abi_darwin::sysctl::cf_data_get_length;

    fn read_cf_str(p: *const c_void) -> String {
        assert!(!p.is_null());
        let c = cf_string_get_cstr_ptr(p, 0x0800_0100);
        assert!(!c.is_null(), "expected valid CFStringRef");
        unsafe { CStr::from_ptr(c).to_string_lossy().into_owned() }
    }

    fn read_cf_bytes(d: *const c_void) -> Vec<u8> {
        assert!(!d.is_null());
        let len = cf_data_get_length(d);
        let ptr = cf_data_get_byte_ptr(d);
        assert!(!ptr.is_null() && len > 0);
        unsafe { std::slice::from_raw_parts(ptr, len as usize).to_vec() }
    }

    #[test]
    fn cg_colorspace_name_icc_profile_and_properties_work() {
        let mut syms = HashMap::new();
        register_symbols(&mut syms);

        for req in [
            "_CGColorSpaceGetName",
            "_CGColorSpaceCopyName",
            "_CGColorSpaceCopyICCData",
            "_CGColorSpaceCopyICCProfile",
            "_CGColorSpaceCreateWithICCData",
            "_CGColorSpaceCopyPropertyList",
            "_CGColorSpaceCreateWithName",
            "_CGColorSpaceGetModel",
            "_CGColorSpaceGetNumberOfComponents",
            "_CGColorSpaceUsesExtendedRange",
            "_CGColorSpaceIsWideGamutRGB",
            "_kCGColorSpaceSRGB",
            "_kCGColorSpaceDisplayP3",
            "_kCGColorSpaceGenericRGB",
            "_kCGColorSpaceGenericGray",
            "_kCGColorSpaceExtendedSRGB",
            "_kCGColorSpaceExtendedLinearSRGB",
            "_kCGColorSpaceITUR_2020",
            "_kCGColorSpaceITUR_2100_PQ",
            "_kCGColorSpaceITUR_2100_HLG",
        ] {
            assert!(syms.contains_key(req), "missing CGColorSpace symbol {req}");
        }

        // Verify global constant slots hold real CFStringRefs
        let srgb_cf_global = unsafe { *(syms["_kCGColorSpaceSRGB"] as *const *const c_void) };
        let p3_cf_global = unsafe { *(syms["_kCGColorSpaceDisplayP3"] as *const *const c_void) };
        let ext_cf_global = unsafe { *(syms["_kCGColorSpaceExtendedSRGB"] as *const *const c_void) };
        let gray_cf_global = unsafe { *(syms["_kCGColorSpaceGenericGray"] as *const *const c_void) };
        assert_eq!(read_cf_str(srgb_cf_global), "kCGColorSpaceSRGB");
        assert_eq!(read_cf_str(p3_cf_global), "kCGColorSpaceDisplayP3");

        // Display colorspace -> sRGB name + valid ICC v4.3 profile with 'acsp' at offset 36
        let disp_cs = cg_display_copy_colorspace(1);
        let disp_name = cg_color_space_get_name(disp_cs);
        assert_eq!(disp_name, srgb_cf_global);
        assert_eq!(cg_color_space_get_model(disp_cs), MODEL_RGB);
        assert_eq!(cg_color_space_get_number_of_components(disp_cs), 3);
        assert!(!cg_color_space_uses_extended_range(disp_cs));
        assert!(!cg_color_space_is_wide_gamut_rgb(disp_cs));

        let icc_cf = cg_color_space_copy_icc_data(disp_cs);
        let icc = read_cf_bytes(icc_cf);
        assert!(icc.len() >= 128, "ICC profile must be >= 128 bytes");
        assert_eq!(&icc[36..40], b"acsp", "ICC signature 'acsp' missing at offset 36");
        assert_eq!(&icc[12..16], b"mntr");
        assert_eq!(&icc[16..20], b"RGB ");
        assert_eq!(u32::from_be_bytes(icc[0..4].try_into().unwrap()) as usize, icc.len());

        // Display P3: wide gamut RGB, valid ICC round-trip via CGColorSpaceCreateWithICCData
        let p3_cs = cg_color_space_create_with_name(p3_cf_global);
        assert_eq!(read_cf_str(cg_color_space_get_name(p3_cs)), "kCGColorSpaceDisplayP3");
        assert!(cg_color_space_is_wide_gamut_rgb(p3_cs));
        assert!(!cg_color_space_uses_extended_range(p3_cs));
        let p3_icc_cf = cg_color_space_copy_icc_data(p3_cs);
        let p3_icc = read_cf_bytes(p3_icc_cf);
        assert_eq!(&p3_icc[36..40], b"acsp");
        let p3_roundtrip = cg_color_space_create_with_icc_data(p3_icc_cf);
        assert!(!p3_roundtrip.is_null());
        assert_eq!(read_cf_str(cg_color_space_get_name(p3_roundtrip)), "kCGColorSpaceDisplayP3");
        assert!(!cg_color_space_copy_property_list(p3_roundtrip).is_null());

        // Extended sRGB + Gray + CMYK models
        let ext_cs = cg_color_space_create_with_name(ext_cf_global);
        assert!(cg_color_space_uses_extended_range(ext_cs));
        let gray_cs = cg_color_space_create_with_name(gray_cf_global);
        assert_eq!(cg_color_space_get_model(gray_cs), MODEL_MONO);
        assert_eq!(cg_color_space_get_number_of_components(gray_cs), 1);
        let gray_icc = read_cf_bytes(cg_color_space_copy_icc_data(gray_cs));
        assert_eq!(&gray_icc[16..20], b"GRAY");
        assert_eq!(&gray_icc[36..40], b"acsp");
        let cmyk_cs = cg_color_space_create_device_cmyk();
        assert_eq!(cg_color_space_get_model(cmyk_cs), MODEL_CMYK);
        assert_eq!(cg_color_space_get_number_of_components(cmyk_cs), 4);
        assert_eq!(cg_color_space_get_model(std::ptr::null()), MODEL_UNKNOWN);

        for cs in [disp_cs, p3_cs, p3_roundtrip, ext_cs, gray_cs, cmyk_cs] {
            cg_color_space_release(cs);
        }
    }
}
