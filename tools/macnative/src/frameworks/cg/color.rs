//! CGColorSpace and CGColor. Components are straight (not premultiplied), 0..1, plus alpha.
use crate::cg_type_id;

use super::obj;
use crate::frameworks::corefoundation::cf::{self, string, CFTypeRef};
use std::sync::atomic::{AtomicU64, Ordering};

pub const SLOT_SPACE: u16 = 0;
pub const SLOT_COLOR: u16 = 1;

pub const MODEL_UNKNOWN: i32 = -1;
pub const MODEL_MONO: i32 = 0;
pub const MODEL_RGB: i32 = 1;
pub const MODEL_CMYK: i32 = 2;

#[derive(Clone)]
pub struct Space {
    pub model: i32,
    pub name: String,
    pub ncomp: u8,
    pub icc: Vec<u8>,
}

#[derive(Clone)]
pub struct Color {
    pub model: i32,
    pub ncomp: u8,
    pub comps: [f64; 5],
    pub space: CFTypeRef,
}

fn space_id() -> u16 {
    cg_type_id!(SLOT_SPACE, space_destroy, space_equal, space_hash, space_describe)
}
fn color_id() -> u16 {
    cg_type_id!(SLOT_COLOR, color_destroy, color_equal, color_hash, color_describe)
}
fn space_destroy(p: CFTypeRef) {
    obj::free::<Space>(p);
}
fn color_destroy(p: CFTypeRef) {
    if let Some(c) = color_body(p) {
        cf::release(c.space);
    }
    obj::free::<Color>(p);
}
fn space_equal(a: CFTypeRef, b: CFTypeRef) -> bool {
    match (space_body(a), space_body(b)) {
        (Some(a), Some(b)) => a.model == b.model && a.name == b.name,
        _ => false,
    }
}
fn color_equal(a: CFTypeRef, b: CFTypeRef) -> bool {
    match (color_body(a), color_body(b)) {
        (Some(a), Some(b)) => a.model == b.model && a.comps[..a.ncomp as usize + 1] == b.comps[..b.ncomp as usize + 1],
        _ => false,
    }
}
fn space_hash(p: CFTypeRef) -> u64 {
    p as u64
}
fn color_hash(p: CFTypeRef) -> u64 {
    color_body(p).map(|c| c.comps[0].to_bits() ^ c.comps[3].to_bits()).unwrap_or(0)
}
fn space_describe(p: CFTypeRef) -> String {
    space_body(p).map(|s| format!("<CGColorSpace {}>", s.name)).unwrap_or_else(|| "<CGColorSpace>".into())
}
fn color_describe(p: CFTypeRef) -> String {
    color_body(p)
        .map(|c| format!("<CGColor {} {} {} {}>", c.comps[0], c.comps[1], c.comps[2], c.comps[c.ncomp as usize]))
        .unwrap_or_else(|| "<CGColor>".into())
}
pub fn space_body(p: CFTypeRef) -> Option<&'static Space> {
    obj::body(p, space_id())
}
pub fn color_body(p: CFTypeRef) -> Option<&'static Color> {
    obj::body(p, color_id())
}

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

fn build_icc_profile(model: i32, name: &str) -> Vec<u8> {
    let lower = name.to_ascii_lowercase();
    let linear = lower.contains("linear");
    let p3 = lower.contains("p3");
    let is_gray = model == MODEL_MONO;

    let desc = icc_mluc_tag(if p3 { "Display P3" } else if is_gray { "Generic Gray" } else { "sRGB IEC61966-2.1" });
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
            ((0.515121, 0.241196, -0.001053), (0.291977, 0.692245, 0.041885), (0.157104, 0.066574, 0.784073))
        } else {
            ((0.43606567, 0.22248840, 0.01391602), (0.38514709, 0.71687317, 0.09707642), (0.14306641, 0.06060791, 0.71409607))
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

fn make_space(model: i32, name: &str, ncomp: u8) -> CFTypeRef {
    let icc = build_icc_profile(model, name);
    obj::adopt(space_id(), Space { model, name: name.into(), ncomp, icc })
}
fn make_color(space: CFTypeRef, comps: &[f64]) -> CFTypeRef {
    let Some(sp) = space_body(space) else { return std::ptr::null() };
    let n = sp.ncomp as usize;
    let mut c = [0.0; 5];
    for i in 0..n.min(comps.len()).min(4) {
        c[i] = comps[i];
    }
    let alpha = if comps.len() > n { comps[n] } else { 1.0 };
    c[n] = alpha;
    let space = cf::retain(space);
    obj::adopt(
        color_id(),
        Color { model: sp.model, ncomp: sp.ncomp, comps: c, space },
    )
}

pub fn device_rgb() -> CFTypeRef {
    static CELL: AtomicU64 = AtomicU64::new(0);
    let cur = CELL.load(Ordering::Acquire);
    if cur != 0 {
        return cf::retain(cur as CFTypeRef);
    }
    let p = make_space(MODEL_RGB, "kCGColorSpaceDeviceRGB", 3);
    if CELL.compare_exchange(0, p as u64, Ordering::Release, Ordering::Acquire).is_err() {
        cf::release(p);
        cf::retain(CELL.load(Ordering::Acquire) as CFTypeRef)
    } else {
        cf::retain(p)
    }
}
pub fn device_gray() -> CFTypeRef {
    static CELL: AtomicU64 = AtomicU64::new(0);
    let cur = CELL.load(Ordering::Acquire);
    if cur != 0 {
        return cf::retain(cur as CFTypeRef);
    }
    let p = make_space(MODEL_MONO, "kCGColorSpaceDeviceGray", 1);
    if CELL.compare_exchange(0, p as u64, Ordering::Release, Ordering::Acquire).is_err() {
        cf::release(p);
        cf::retain(CELL.load(Ordering::Acquire) as CFTypeRef)
    } else {
        cf::retain(p)
    }
}
pub fn device_cmyk() -> CFTypeRef {
    static CELL: AtomicU64 = AtomicU64::new(0);
    let cur = CELL.load(Ordering::Acquire);
    if cur != 0 {
        return cf::retain(cur as CFTypeRef);
    }
    let p = make_space(MODEL_CMYK, "kCGColorSpaceDeviceCMYK", 4);
    if CELL.compare_exchange(0, p as u64, Ordering::Release, Ordering::Acquire).is_err() {
        cf::release(p);
        cf::retain(CELL.load(Ordering::Acquire) as CFTypeRef)
    } else {
        cf::retain(p)
    }
}

fn named(name: &str) -> CFTypeRef {
    let l = name.to_ascii_lowercase();
    let (model, n, canon) = if l.contains("gray") || l.contains("mono") {
        (MODEL_MONO, 1, name)
    } else if l.contains("cmyk") {
        (MODEL_CMYK, 4, name)
    } else {
        (MODEL_RGB, 3, name)
    };
    make_space(model, canon, n)
}

pub fn rgba_of(color: CFTypeRef) -> [f64; 4] {
    let Some(c) = color_body(color) else { return [0.0, 0.0, 0.0, 0.0] };
    match c.model {
        MODEL_MONO => {
            let g = c.comps[0];
            [g, g, g, c.comps[1]]
        }
        MODEL_CMYK => {
            let (cc, m, y, k, a) = (c.comps[0], c.comps[1], c.comps[2], c.comps[3], c.comps[4]);
            [(1.0 - cc) * (1.0 - k), (1.0 - m) * (1.0 - k), (1.0 - y) * (1.0 - k), a]
        }
        _ => [c.comps[0], c.comps[1], c.comps[2], c.comps[c.ncomp as usize]],
    }
}

fn const_color(cell: &'static AtomicU64, rgba: [f64; 4]) -> u64 {
    if cell.load(Ordering::Acquire) == 0 {
        let space = device_rgb();
        let c = make_color(space, &rgba);
        cf::release(space);
        let _ = cell.compare_exchange(0, c as u64, Ordering::Release, Ordering::Acquire);
    }
    cell as *const AtomicU64 as u64
}

fn const_name(cell: &'static AtomicU64, s: &str) -> u64 {
    if cell.load(Ordering::Acquire) == 0 {
        let p = string::immortal(s);
        let _ = cell.compare_exchange(0, p as u64, Ordering::Release, Ordering::Acquire);
    }
    cell as *const AtomicU64 as u64
}

pub unsafe extern "C" fn CGColorSpaceCreateDeviceRGB() -> CFTypeRef {
    device_rgb()
}
pub unsafe extern "C" fn CGColorSpaceCreateDeviceGray() -> CFTypeRef {
    device_gray()
}
pub unsafe extern "C" fn CGColorSpaceCreateDeviceCMYK() -> CFTypeRef {
    device_cmyk()
}
pub unsafe extern "C" fn CGColorSpaceCreateWithName(name: CFTypeRef) -> CFTypeRef {
    let n = string::to_string(name).unwrap_or_default();
    if n.is_empty() {
        return std::ptr::null();
    }
    named(&n)
}
pub unsafe extern "C" fn CGColorSpaceCreateICCBased(n: usize, _range: *const f64, data: CFTypeRef, _alt: CFTypeRef) -> CFTypeRef {
    let bytes = cf::data::bytes(data).unwrap_or_default();
    let (model, nc) = match n {
        1 => (MODEL_MONO, 1),
        4 => (MODEL_CMYK, 4),
        _ => (MODEL_RGB, 3),
    };
    let icc = if bytes.len() >= 128 { bytes } else { build_icc_profile(model, "kCGColorSpaceSRGB") };
    obj::adopt(space_id(), Space { model, name: "kCGColorSpaceICCBased".into(), ncomp: nc, icc })
}
pub unsafe extern "C" fn CGColorSpaceCreateWithICCData(data: CFTypeRef) -> CFTypeRef {
    let bytes = cf::data::bytes(data).unwrap_or_default();
    let is_gray = bytes.len() >= 20 && &bytes[16..20] == b"GRAY";
    let is_cmyk = bytes.len() >= 20 && &bytes[16..20] == b"CMYK";
    let (model, nc) = if is_gray { (MODEL_MONO, 1) } else if is_cmyk { (MODEL_CMYK, 4) } else { (MODEL_RGB, 3) };
    let icc = if bytes.len() >= 128 { bytes } else { build_icc_profile(model, "kCGColorSpaceSRGB") };
    obj::adopt(space_id(), Space { model, name: "kCGColorSpaceICCBased".into(), ncomp: nc, icc })
}
pub unsafe extern "C" fn CGColorSpaceGetModel(p: CFTypeRef) -> i32 {
    space_body(p).map(|s| s.model).unwrap_or(MODEL_UNKNOWN)
}
pub unsafe extern "C" fn CGColorSpaceGetNumberOfComponents(p: CFTypeRef) -> usize {
    space_body(p).map(|s| s.ncomp as usize).unwrap_or(0)
}
pub unsafe extern "C" fn CGColorSpaceCopyName(p: CFTypeRef) -> CFTypeRef {
    space_body(p).map(|s| string::from_str(&s.name)).unwrap_or(std::ptr::null())
}
pub unsafe extern "C" fn CGColorSpaceCopyPropertyList(_p: CFTypeRef) -> CFTypeRef {
    std::ptr::null()
}
pub unsafe extern "C" fn CGColorSpaceCopyICCData(p: CFTypeRef) -> CFTypeRef {
    let Some(s) = space_body(p) else { return std::ptr::null() };
    if s.icc.is_empty() {
        return std::ptr::null();
    }
    cf::bridge::data_new(&s.icc, false)
}
pub unsafe extern "C" fn CGColorSpaceGetTypeID() -> usize {
    space_id() as usize
}
pub unsafe extern "C" fn CGColorSpaceRetain(p: CFTypeRef) -> CFTypeRef {
    cf::retain(p)
}
pub unsafe extern "C" fn CGColorSpaceRelease(p: CFTypeRef) {
    cf::release(p);
}
pub unsafe extern "C" fn CGColorSpaceSupportsOutput(p: CFTypeRef) -> bool {
    space_body(p).map(|s| matches!(s.model, MODEL_RGB | MODEL_MONO | MODEL_CMYK)).unwrap_or(false)
}
pub unsafe extern "C" fn CGColorCreate(space: CFTypeRef, comps: *const f64) -> CFTypeRef {
    if comps.is_null() {
        return std::ptr::null();
    }
    let n = space_body(space).map(|s| s.ncomp as usize + 1).unwrap_or(0);
    if n == 0 {
        return std::ptr::null();
    }
    let s = unsafe { std::slice::from_raw_parts(comps, n) };
    make_color(space, s)
}
pub unsafe extern "C" fn CGColorCreateGenericRGB(r: f64, g: f64, b: f64, a: f64) -> CFTypeRef {
    let s = device_rgb();
    let c = make_color(s, &[r, g, b, a]);
    cf::release(s);
    c
}
pub unsafe extern "C" fn CGColorCreateGenericGray(g: f64, a: f64) -> CFTypeRef {
    let s = device_gray();
    let c = make_color(s, &[g, a]);
    cf::release(s);
    c
}
pub unsafe extern "C" fn CGColorGetComponents(p: CFTypeRef) -> *const f64 {
    color_body(p).map(|c| c.comps.as_ptr()).unwrap_or(std::ptr::null())
}
pub unsafe extern "C" fn CGColorGetNumberOfComponents(p: CFTypeRef) -> usize {
    color_body(p).map(|c| c.ncomp as usize + 1).unwrap_or(0)
}
pub unsafe extern "C" fn CGColorGetAlpha(p: CFTypeRef) -> f64 {
    color_body(p).map(|c| c.comps[c.ncomp as usize]).unwrap_or(0.0)
}
pub unsafe extern "C" fn CGColorGetColorSpace(p: CFTypeRef) -> CFTypeRef {
    color_body(p).map(|c| c.space).unwrap_or(std::ptr::null())
}
pub unsafe extern "C" fn CGColorCreateCopyWithAlpha(p: CFTypeRef, a: f64) -> CFTypeRef {
    let Some(c) = color_body(p) else { return std::ptr::null() };
    let mut comps = c.comps;
    comps[c.ncomp as usize] = a;
    make_color(c.space, &comps[..c.ncomp as usize + 1])
}
pub unsafe extern "C" fn CGColorCreateCopyByMatchingToColorSpace(space: CFTypeRef, _intent: i32, color: CFTypeRef, _opts: CFTypeRef) -> CFTypeRef {
    let rgba = rgba_of(color);
    let Some(sp) = space_body(space) else { return std::ptr::null() };
    match sp.model {
        MODEL_MONO => {
            let g = rgba[0] * 0.2126 + rgba[1] * 0.7152 + rgba[2] * 0.0722;
            make_color(space, &[g, rgba[3]])
        }
        MODEL_CMYK => {
            let r = rgba[0];
            let g = rgba[1];
            let b = rgba[2];
            let k = 1.0 - r.max(g).max(b);
            let scale = if k >= 1.0 { 0.0 } else { 1.0 / (1.0 - k) };
            make_color(space, &[(1.0 - r - k) * scale, (1.0 - g - k) * scale, (1.0 - b - k) * scale, k, rgba[3]])
        }
        _ => make_color(space, &rgba),
    }
}
pub unsafe extern "C" fn CGColorGetConstantColor(name: CFTypeRef) -> CFTypeRef {
    let n = string::to_string(name).unwrap_or_default();
    let rgba = match n.as_str() {
        "kCGColorBlack" => [0.0, 0.0, 0.0, 1.0],
        "kCGColorWhite" => [1.0, 1.0, 1.0, 1.0],
        "kCGColorClear" => [0.0, 0.0, 0.0, 0.0],
        "kCGColorRed" => [1.0, 0.0, 0.0, 1.0],
        "kCGColorGreen" => [0.0, 1.0, 0.0, 1.0],
        "kCGColorBlue" => [0.0, 0.0, 1.0, 1.0],
        "kCGColorCyan" => [0.0, 1.0, 1.0, 1.0],
        "kCGColorMagenta" => [1.0, 0.0, 1.0, 1.0],
        "kCGColorYellow" => [1.0, 1.0, 0.0, 1.0],
        "kCGColorGray" => [0.5, 0.5, 0.5, 1.0],
        _ => return std::ptr::null(),
    };
    let s = device_rgb();
    let c = make_color(s, &rgba);
    cf::release(s);
    c
}
pub unsafe extern "C" fn CGColorGetTypeID() -> usize {
    color_id() as usize
}
pub unsafe extern "C" fn CGColorRetain(p: CFTypeRef) -> CFTypeRef {
    cf::retain(p)
}
pub unsafe extern "C" fn CGColorRelease(p: CFTypeRef) {
    cf::release(p);
}

pub unsafe extern "C" fn ColorSyncDeviceCopyDeviceInfo(_device_class: CFTypeRef, _device_id: CFTypeRef) -> CFTypeRef {
    use crate::frameworks::corefoundation::cf::bridge;
    let dir = std::env::temp_dir().join("obuntu-mac-colorsync");
    let _ = std::fs::create_dir_all(&dir);
    let icc_path = dir.join("sRGB.icc");
    if !icc_path.exists() {
        let icc = build_icc_profile(MODEL_RGB, "kCGColorSpaceSRGB");
        let _ = std::fs::write(&icc_path, &icc);
    }
    let path_str = icc_path.to_string_lossy();
    let k_url = bridge::str_new("DeviceProfileURL", false);
    let k_def = bridge::str_new("DeviceDefaultProfileID", false);
    let k_fac = bridge::str_new("FactoryProfiles", false);
    let k_cus = bridge::str_new("CustomProfiles", false);
    let def_id = bridge::str_new("1", false);
    let p_s = bridge::str_new(&path_str, false);
    let url = bridge::url_from_path(p_s, false);
    bridge::release(p_s);

    let prof_dict = bridge::dict_from(&[k_url], &[url], false);
    let fac_dict = bridge::dict_from(&[def_id, k_def], &[prof_dict, def_id], false);
    let cus_dict = bridge::dict_from(&[], &[], false);
    let info = bridge::dict_from(&[k_fac, k_cus], &[fac_dict, cus_dict], false);

    for p in [k_url, k_def, k_fac, k_cus, def_id, url, prof_dict, fac_dict, cus_dict] {
        bridge::release(p);
    }
    info
}

pub fn lookup(n: &str) -> Option<u64> {
    Some(match n {
        "CGColorSpaceCreateDeviceRGB" => CGColorSpaceCreateDeviceRGB as u64,
        "CGColorSpaceCreateDeviceGray" => CGColorSpaceCreateDeviceGray as u64,
        "CGColorSpaceCreateDeviceCMYK" => CGColorSpaceCreateDeviceCMYK as u64,
        "CGColorSpaceCreateWithName" => CGColorSpaceCreateWithName as u64,
        "CGColorSpaceCreateICCBased" => CGColorSpaceCreateICCBased as u64,
        "CGColorSpaceCreateWithICCData" => CGColorSpaceCreateWithICCData as u64,
        "CGColorSpaceCreateWithICCProfile" => CGColorSpaceCreateWithICCData as u64,
        "CGColorSpaceGetModel" => CGColorSpaceGetModel as u64,
        "CGColorSpaceGetNumberOfComponents" => CGColorSpaceGetNumberOfComponents as u64,
        "CGColorSpaceCopyName" => CGColorSpaceCopyName as u64,
        "CGColorSpaceCopyPropertyList" => CGColorSpaceCopyPropertyList as u64,
        "CGColorSpaceCopyICCData" => CGColorSpaceCopyICCData as u64,
        "CGColorSpaceCopyICCProfile" => CGColorSpaceCopyICCData as u64,
        "CGColorSpaceGetTypeID" => CGColorSpaceGetTypeID as u64,
        "CGColorSpaceSupportsOutput" => CGColorSpaceSupportsOutput as u64,
        "CGColorSpaceRetain" => CGColorSpaceRetain as u64,
        "CGColorSpaceRelease" => CGColorSpaceRelease as u64,
        "CGColorCreate" => CGColorCreate as u64,
        "CGColorCreateGenericRGB" => CGColorCreateGenericRGB as u64,
        "CGColorCreateGenericGray" => CGColorCreateGenericGray as u64,
        "CGColorGetComponents" => CGColorGetComponents as u64,
        "CGColorGetNumberOfComponents" => CGColorGetNumberOfComponents as u64,
        "CGColorGetAlpha" => CGColorGetAlpha as u64,
        "CGColorGetColorSpace" => CGColorGetColorSpace as u64,
        "CGColorCreateCopyWithAlpha" => CGColorCreateCopyWithAlpha as u64,
        "CGColorCreateCopyByMatchingToColorSpace" => CGColorCreateCopyByMatchingToColorSpace as u64,
        "CGColorGetConstantColor" => CGColorGetConstantColor as u64,
        "CGColorGetTypeID" => CGColorGetTypeID as u64,
        "CGColorRetain" => CGColorRetain as u64,
        "CGColorRelease" => CGColorRelease as u64,
        "kCGColorSpaceSRGB" => {
            static C: AtomicU64 = AtomicU64::new(0);
            const_name(&C, "kCGColorSpaceSRGB")
        }
        "kCGColorSpaceLinearSRGB" => {
            static C: AtomicU64 = AtomicU64::new(0);
            const_name(&C, "kCGColorSpaceLinearSRGB")
        }
        "kCGColorSpaceExtendedSRGB" => {
            static C: AtomicU64 = AtomicU64::new(0);
            const_name(&C, "kCGColorSpaceExtendedSRGB")
        }
        "kCGColorSpaceExtendedLinearSRGB" => {
            static C: AtomicU64 = AtomicU64::new(0);
            const_name(&C, "kCGColorSpaceExtendedLinearSRGB")
        }
        "kCGColorSpaceDisplayP3" => {
            static C: AtomicU64 = AtomicU64::new(0);
            const_name(&C, "kCGColorSpaceDisplayP3")
        }
        "kCGColorSpaceGenericRGB" => {
            static C: AtomicU64 = AtomicU64::new(0);
            const_name(&C, "kCGColorSpaceGenericRGB")
        }
        "kCGColorSpaceGenericRGBLinear" => {
            static C: AtomicU64 = AtomicU64::new(0);
            const_name(&C, "kCGColorSpaceGenericRGBLinear")
        }
        "kCGColorSpaceGenericGray" => {
            static C: AtomicU64 = AtomicU64::new(0);
            const_name(&C, "kCGColorSpaceGenericGray")
        }
        "kCGColorSpaceGenericGrayGamma2_2" => {
            static C: AtomicU64 = AtomicU64::new(0);
            const_name(&C, "kCGColorSpaceGenericGrayGamma2_2")
        }
        "kCGColorSpaceExtendedGray" => {
            static C: AtomicU64 = AtomicU64::new(0);
            const_name(&C, "kCGColorSpaceExtendedGray")
        }
        "kCGColorSpaceLinearGray" => {
            static C: AtomicU64 = AtomicU64::new(0);
            const_name(&C, "kCGColorSpaceLinearGray")
        }
        "kCGColorSpaceGenericCMYK" => {
            static C: AtomicU64 = AtomicU64::new(0);
            const_name(&C, "kCGColorSpaceGenericCMYK")
        }
        "kCGColorSpaceITUR_2020" => {
            static C: AtomicU64 = AtomicU64::new(0);
            const_name(&C, "kCGColorSpaceITUR_2020")
        }
        "kCGColorSpaceITUR_2100_HLG" => {
            static C: AtomicU64 = AtomicU64::new(0);
            const_name(&C, "kCGColorSpaceITUR_2100_HLG")
        }
        "kCGColorSpaceITUR_2100_PQ" => {
            static C: AtomicU64 = AtomicU64::new(0);
            const_name(&C, "kCGColorSpaceITUR_2100_PQ")
        }
        "kCGColorSpaceExtendedLinearITUR_2020" => {
            static C: AtomicU64 = AtomicU64::new(0);
            const_name(&C, "kCGColorSpaceExtendedLinearITUR_2020")
        }
        "kCGColorSpaceAdobeRGB1998" => {
            static C: AtomicU64 = AtomicU64::new(0);
            const_name(&C, "kCGColorSpaceAdobeRGB1998")
        }
        "kCGColorSpaceDCIP3" => {
            static C: AtomicU64 = AtomicU64::new(0);
            const_name(&C, "kCGColorSpaceDCIP3")
        }
        "kCGColorSpaceDisplayP3_HLG" => {
            static C: AtomicU64 = AtomicU64::new(0);
            const_name(&C, "kCGColorSpaceDisplayP3_HLG")
        }
        "kCGColorSpaceDisplayP3_PQ" => {
            static C: AtomicU64 = AtomicU64::new(0);
            const_name(&C, "kCGColorSpaceDisplayP3_PQ")
        }
        "kCGColorSpaceROMMRGB" => {
            static C: AtomicU64 = AtomicU64::new(0);
            const_name(&C, "kCGColorSpaceROMMRGB")
        }
        "kCGColorBlack" => {
            static C: AtomicU64 = AtomicU64::new(0);
            const_color(&C, [0.0, 0.0, 0.0, 1.0])
        }
        "kCGColorWhite" => {
            static C: AtomicU64 = AtomicU64::new(0);
            const_color(&C, [1.0, 1.0, 1.0, 1.0])
        }
        "kCGColorClear" => {
            static C: AtomicU64 = AtomicU64::new(0);
            const_color(&C, [0.0, 0.0, 0.0, 0.0])
        }
        "kCGColorRed" => {
            static C: AtomicU64 = AtomicU64::new(0);
            const_color(&C, [1.0, 0.0, 0.0, 1.0])
        }
        "ColorSyncDeviceCopyDeviceInfo" => ColorSyncDeviceCopyDeviceInfo as u64,
        "kColorSyncDisplayDeviceClass" => {
            static C: AtomicU64 = AtomicU64::new(0);
            const_name(&C, "mntr")
        }
        "kColorSyncFactoryProfiles" => {
            static C: AtomicU64 = AtomicU64::new(0);
            const_name(&C, "FactoryProfiles")
        }
        "kColorSyncCustomProfiles" => {
            static C: AtomicU64 = AtomicU64::new(0);
            const_name(&C, "CustomProfiles")
        }
        "kColorSyncDeviceDefaultProfileID" => {
            static C: AtomicU64 = AtomicU64::new(0);
            const_name(&C, "DeviceDefaultProfileID")
        }
        "kColorSyncDeviceProfileURL" => {
            static C: AtomicU64 = AtomicU64::new(0);
            const_name(&C, "DeviceProfileURL")
        }
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colorsync_device_info_returns_valid_icc_profile() {
        let cls_cell = lookup("kColorSyncDisplayDeviceClass").unwrap();
        let fac_cell = lookup("kColorSyncFactoryProfiles").unwrap();
        let def_cell = lookup("kColorSyncDeviceDefaultProfileID").unwrap();
        let url_cell = lookup("kColorSyncDeviceProfileURL").unwrap();
        let cls_key = unsafe { *(cls_cell as *const CFTypeRef) };
        let fac_key = unsafe { *(fac_cell as *const CFTypeRef) };
        let def_key = unsafe { *(def_cell as *const CFTypeRef) };
        let url_key = unsafe { *(url_cell as *const CFTypeRef) };

        let info = unsafe { ColorSyncDeviceCopyDeviceInfo(cls_key, std::ptr::null()) };
        assert!(!info.is_null());
        let fac = crate::frameworks::corefoundation::cf::bridge::dict_get(info, fac_key);
        assert!(!fac.is_null());
        let def_id = crate::frameworks::corefoundation::cf::bridge::dict_get(fac, def_key);
        assert!(!def_id.is_null());
        let prof = crate::frameworks::corefoundation::cf::bridge::dict_get(fac, def_id);
        assert!(!prof.is_null());
        let url = crate::frameworks::corefoundation::cf::bridge::dict_get(prof, url_key);
        assert!(!url.is_null());
        let path = crate::frameworks::corefoundation::cf::bridge::url_fs_path(url).unwrap();
        let bytes = std::fs::read(&path).expect("ICC file exists on disk");
        assert!(bytes.len() > 128 && &bytes[36..40] == b"acsp");
        cf::release(info);
    }
}
