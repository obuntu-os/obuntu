//! Displays from the running Wayland session, events, and this app's own windows.
//! Screen capture stays denied: Obuntu's privacy decision comes later.
use crate::cg_type_id;

use super::color;
use super::geom::{self, CGPoint, CGRect, CGSize};
use super::image;
use super::obj;
use crate::frameworks::corefoundation::cf::{self, array, dict, number, string, CFTypeRef};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

pub const SLOT_EVENT: u16 = 10;
pub const SLOT_MODE: u16 = 15;
pub const SLOT_PDF: u16 = 12;
pub const SLOT_PAGE: u16 = 13;
pub const SLOT_REGION: u16 = 14;

#[derive(Clone)]
pub(crate) struct Mon {
    pub(crate) x: f64,
    pub(crate) y: f64,
    pub(crate) w: f64,
    pub(crate) h: f64,
    pub(crate) hz: f64,
    pub(crate) pw: f64,
    pub(crate) ph: f64,
    pub(crate) scale: f64,
    pub(crate) name: String,
}

struct Cache {
    at: Instant,
    mons: Vec<Mon>,
}
static CACHE: Mutex<Option<Cache>> = Mutex::new(None);

fn num_after(s: &str, key: &str) -> Option<f64> {
    let i = s.find(key)?;
    let rest = s[i + key.len()..].trim_start_matches(|c: char| c == ':' || c == '"' || c.is_whitespace());
    let end = rest.find(|c: char| !(c.is_ascii_digit() || c == '.' || c == '-' || c == 'e' || c == 'E' || c == '+')).unwrap_or(rest.len());
    rest[..end].parse().ok()
}
fn str_after(s: &str, key: &str) -> Option<String> {
    let i = s.find(key)?;
    let rest = s[i + key.len()..].trim_start_matches(|c: char| c == ':' || c.is_whitespace());
    let rest = rest.strip_prefix('"')?;
    let end = rest.find('"')?;
    Some(rest[..end].to_string())
}

fn parse_hypr(json: &str) -> Vec<Mon> {
    let b = json.as_bytes();
    let mut i = 0;
    let mut out = Vec::new();
    while i < b.len() {
        if b[i] == b'{' {
            let start = i;
            let mut d = 0i32;
            while i < b.len() {
                if b[i] == b'{' {
                    d += 1;
                } else if b[i] == b'}' {
                    d -= 1;
                    if d == 0 {
                        i += 1;
                        break;
                    }
                }
                i += 1;
            }
            let obj = &json[start..i.min(json.len())];
            let w = num_after(obj, "\"width\"").unwrap_or(0.0);
            let h = num_after(obj, "\"height\"").unwrap_or(0.0);
            if w >= 320.0 && h >= 240.0 {
                out.push(Mon {
                    x: num_after(obj, "\"x\"").unwrap_or(0.0),
                    y: num_after(obj, "\"y\"").unwrap_or(0.0),
                    w,
                    h,
                    hz: num_after(obj, "\"refreshRate\"").unwrap_or(60.0),
                    pw: num_after(obj, "\"physicalWidth\"").unwrap_or(0.0),
                    ph: num_after(obj, "\"physicalHeight\"").unwrap_or(0.0),
                    scale: num_after(obj, "\"scale\"").unwrap_or(1.0).max(0.5),
                    name: str_after(obj, "\"name\"").unwrap_or_default(),
                });
            }
        } else {
            i += 1;
        }
    }
    out
}

fn drm_modes() -> Vec<Mon> {
    let mut out = Vec::new();
    let Ok(rd) = std::fs::read_dir("/sys/class/drm") else { return out };
    for e in rd.flatten() {
        let p = e.path();
        let status = std::fs::read_to_string(p.join("status")).unwrap_or_default();
        if status.trim() != "connected" {
            continue;
        }
        let modes = std::fs::read_to_string(p.join("modes")).unwrap_or_default();
        let Some(first) = modes.lines().next() else { continue };
        let mut it = first.split('x');
        let w: f64 = it.next().unwrap_or("0").parse().unwrap_or(0.0);
        let h: f64 = it.next().unwrap_or("0").parse().unwrap_or(0.0);
        if w >= 640.0 && h >= 480.0 {
            out.push(Mon { x: 0.0, y: 0.0, w, h, hz: 60.0, pw: 0.0, ph: 0.0, scale: 1.0, name: e.file_name().to_string_lossy().into() });
        }
    }
    out
}

fn fallback() -> Vec<Mon> {
    vec![Mon { x: 0.0, y: 0.0, w: 1920.0, h: 1080.0, hz: 60.0, pw: 0.0, ph: 0.0, scale: 1.0, name: "fallback".into() }]
}

pub fn monitors() -> Vec<Mon> {
    let mut g = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(c) = g.as_ref() {
        if c.at.elapsed() < Duration::from_millis(500) && !c.mons.is_empty() {
            return c.mons.clone();
        }
    }
    let mons = std::process::Command::new("hyprctl")
        .args(["-j", "monitors"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .map(|s| parse_hypr(&s))
        .filter(|m| !m.is_empty())
        .or_else(|| {
            let d = drm_modes();
            if d.is_empty() { None } else { Some(d) }
        })
        .unwrap_or_else(fallback);
    *g = Some(Cache { at: Instant::now(), mons: mons.clone() });
    mons
}

fn mon(id: u32) -> Option<Mon> {
    let m = monitors();
    if id == 0 {
        return None;
    }
    m.get(id as usize - 1).cloned().or_else(|| m.first().cloned())
}

#[derive(Clone)]
pub struct OwnWindow {
    pub id: i64,
    pub pid: i32,
    pub name: String,
    pub owner: String,
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
    pub layer: i32,
    pub onscreen: bool,
}
static WINS: Mutex<Vec<OwnWindow>> = Mutex::new(Vec::new());

struct DesktopWinCache {
    at: Instant,
    wins: Vec<OwnWindow>,
}
static DESKTOP_WINS: Mutex<Option<DesktopWinCache>> = Mutex::new(None);

fn pair_after(s: &str, key: &str) -> Option<(f64, f64)> {
    let i = s.find(key)?;
    let rest = s[i + key.len()..].trim_start_matches(|c: char| c == ':' || c.is_whitespace());
    let rest = rest.strip_prefix('[')?;
    let end = rest.find(']')?;
    let mut parts = rest[..end].split(',');
    let a = parts.next()?.trim().parse::<f64>().ok()?;
    let b = parts.next()?.trim().parse::<f64>().ok()?;
    Some((a, b))
}

fn bool_after(s: &str, key: &str) -> Option<bool> {
    let i = s.find(key)?;
    let rest = s[i + key.len()..].trim_start_matches(|c: char| c == ':' || c.is_whitespace());
    if rest.starts_with("true") {
        Some(true)
    } else if rest.starts_with("false") {
        Some(false)
    } else {
        None
    }
}

fn parse_hypr_clients(json: &str) -> Vec<OwnWindow> {
    let b = json.as_bytes();
    let mut i = 0;
    let mut out = Vec::new();
    while i < b.len() {
        if b[i] == b'{' {
            let start = i;
            let mut d = 0i32;
            let mut in_str = false;
            let mut esc = false;
            while i < b.len() {
                let c = b[i];
                if in_str {
                    if esc {
                        esc = false;
                    } else if c == b'\\' {
                        esc = true;
                    } else if c == b'"' {
                        in_str = false;
                    }
                } else if c == b'"' {
                    in_str = true;
                } else if c == b'{' {
                    d += 1;
                } else if c == b'}' {
                    d -= 1;
                    if d == 0 {
                        i += 1;
                        break;
                    }
                }
                i += 1;
            }
            let obj = &json[start..i.min(json.len())];
            let mapped = bool_after(obj, "\"mapped\"").unwrap_or(false);
            let hidden = bool_after(obj, "\"hidden\"").unwrap_or(false);
            let Some((x, y)) = pair_after(obj, "\"at\"") else { continue };
            let Some((w, h)) = pair_after(obj, "\"size\"") else { continue };
            if w <= 1.0 || h <= 1.0 {
                continue;
            }
            let addr_s = str_after(obj, "\"address\"").unwrap_or_default();
            let addr = u64::from_str_radix(addr_s.trim_start_matches("0x"), 16).unwrap_or((out.len() as u64) + 1);
            let id = ((addr & 0x3fff_ffff) as i64) | 0x1000_0000;
            let pid = num_after(obj, "\"pid\"").unwrap_or(0.0) as i32;
            let name = str_after(obj, "\"title\"").unwrap_or_default();
            let owner = str_after(obj, "\"class\"").unwrap_or_default();
            out.push(OwnWindow {
                id,
                pid,
                name,
                owner,
                x,
                y,
                w,
                h,
                layer: 0,
                onscreen: mapped && !hidden,
            });
        } else {
            i += 1;
        }
    }
    out
}

fn screen_capture_authorized(prompt: bool) -> bool {
    if cfg!(test) {
        return false;
    }
    use crate::frameworks::avfoundation::privacy::{self, Kind};
    match privacy::status(Kind::Screen) {
        privacy::AUTHORIZED => true,
        privacy::DENIED => false,
        _ => if prompt { privacy::request(Kind::Screen) } else { false },
    }
}

fn desktop_windows() -> Vec<OwnWindow> {
    if !screen_capture_authorized(false) {
        return Vec::new();
    }
    let mut g = DESKTOP_WINS.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(c) = g.as_ref() {
        if c.at.elapsed() < Duration::from_millis(250) {
            return c.wins.clone();
        }
    }
    let wins = std::process::Command::new("hyprctl")
        .args(["-j", "clients"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .map(|s| parse_hypr_clients(&s))
        .unwrap_or_default();
    *g = Some(DesktopWinCache { at: Instant::now(), wins: wins.clone() });
    wins
}

fn all_windows() -> Vec<OwnWindow> {
    let mut list: Vec<OwnWindow> = WINS.lock().unwrap_or_else(|e| e.into_inner()).clone();
    let d = desktop_windows();
    for w in d {
        if !list.iter().any(|e| e.id == w.id) {
            list.push(w);
        }
    }
    list
}

fn parse_ppm_p6_to_rgba(bytes: &[u8]) -> Option<(u32, u32, Vec<u8>)> {
    if !bytes.starts_with(b"P6") {
        return None;
    }
    let mut i = 2usize;
    let mut tokens = [0u32; 3];
    let mut tok_idx = 0usize;
    while tok_idx < 3 && i < bytes.len() {
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i < bytes.len() && bytes[i] == b'#' {
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        let start = i;
        while i < bytes.len() && !bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if start == i {
            return None;
        }
        let s = std::str::from_utf8(&bytes[start..i]).ok()?;
        tokens[tok_idx] = s.parse::<u32>().ok()?;
        tok_idx += 1;
    }
    if tok_idx < 3 || i >= bytes.len() || tokens[0] == 0 || tokens[1] == 0 || tokens[2] == 0 {
        return None;
    }
    // Exactly one whitespace byte separates maxval from raw RGB pixels.
    i += 1;
    let w = tokens[0];
    let h = tokens[1];
    let rgb_len = (w as usize).checked_mul(h as usize)?.checked_mul(3)?;
    if bytes.len() < i + rgb_len {
        return None;
    }
    let rgb = &bytes[i..i + rgb_len];
    let mut rgba = vec![255u8; (w as usize) * (h as usize) * 4];
    for (dst, src) in rgba.chunks_exact_mut(4).zip(rgb.chunks_exact(3)) {
        dst[0] = src[0];
        dst[1] = src[1];
        dst[2] = src[2];
        dst[3] = 255;
    }
    Some((w, h, rgba))
}

fn capture_grim_image(output_name: Option<&str>, rect: Option<CGRect>) -> CFTypeRef {
    if !screen_capture_authorized(true) {
        return std::ptr::null();
    }
    let mut cmd = std::process::Command::new("grim");
    cmd.args(["-t", "ppm"]);
    if let Some(r) = rect {
        if r.size.width.is_finite()
            && r.size.height.is_finite()
            && r.origin.x.is_finite()
            && r.origin.y.is_finite()
            && r.size.width >= 1.0
            && r.size.height >= 1.0
            && r.size.width < 100_000.0
            && r.size.height < 100_000.0
        {
            let geom = format!(
                "{},{} {}x{}",
                r.origin.x.round() as i32,
                r.origin.y.round() as i32,
                r.size.width.round().max(1.0) as i32,
                r.size.height.round().max(1.0) as i32
            );
            cmd.args(["-g", &geom]);
        }
    } else if let Some(name) = output_name {
        if !name.is_empty() && name != "fallback" {
            cmd.args(["-o", name]);
        }
    }
    cmd.arg("-");
    let Ok(out) = cmd.output() else {
        return std::ptr::null();
    };
    if !out.status.success() {
        return std::ptr::null();
    }
    let Some((w, h, rgba)) = parse_ppm_p6_to_rgba(&out.stdout) else {
        return std::ptr::null();
    };
    image::make_rgba_image(w, h, rgba)
}

/// AppKit (or tests) register windows here. Host compositor windows are never listed.
pub fn register_window(w: OwnWindow) {
    let mut g = WINS.lock().unwrap_or_else(|e| e.into_inner());
    g.retain(|e| e.id != w.id);
    g.push(w);
}
pub fn clear_windows() {
    WINS.lock().unwrap_or_else(|e| e.into_inner()).clear();
}

fn window_dict(w: &OwnWindow) -> CFTypeRef {
    let keys = [
        "kCGWindowNumber",
        "kCGWindowOwnerPID",
        "kCGWindowName",
        "kCGWindowOwnerName",
        "kCGWindowLayer",
        "kCGWindowIsOnscreen",
        "kCGWindowBounds",
        "kCGWindowAlpha",
    ];
    let bounds = rect_dict(CGRect { origin: CGPoint { x: w.x, y: w.y }, size: CGSize { width: w.w, height: w.h } });
    let vals = [
        number::make_i64(w.id),
        number::make_i64(w.pid as i64),
        string::from_str(&w.name),
        string::from_str(&w.owner),
        number::make_i64(w.layer as i64),
        if w.onscreen { cf::retain(bool_true()) } else { cf::retain(bool_false()) },
        bounds,
        number::make_f64(1.0),
    ];
    let ks: Vec<CFTypeRef> = keys.iter().map(|k| string::from_str(k)).collect();
    let d = dict::create_typed(&ks, &vals);
    for p in ks.iter().chain(vals.iter()) {
        cf::release(*p);
    }
    d
}

fn bool_true() -> CFTypeRef {
    // kCFBooleanTrue is a cell; load it through resolve if present, else a number.
    if let Some(a) = cf::resolve("_kCFBooleanTrue") {
        unsafe { *(a as *const u64) as CFTypeRef }
    } else {
        number::make_i64(1)
    }
}
fn bool_false() -> CFTypeRef {
    if let Some(a) = cf::resolve("_kCFBooleanFalse") {
        unsafe { *(a as *const u64) as CFTypeRef }
    } else {
        number::make_i64(0)
    }
}

pub fn rect_dict(r: CGRect) -> CFTypeRef {
    let ks = [string::from_str("X"), string::from_str("Y"), string::from_str("Width"), string::from_str("Height")];
    let vs = [number::make_f64(r.origin.x), number::make_f64(r.origin.y), number::make_f64(r.size.width), number::make_f64(r.size.height)];
    let d = dict::create_typed(&ks, &vs);
    for p in ks.iter().chain(vs.iter()) {
        cf::release(*p);
    }
    d
}
pub fn rect_from_dict(d: CFTypeRef) -> Option<CGRect> {
    let x = num_key(d, "X")?;
    let y = num_key(d, "Y")?;
    let w = num_key(d, "Width")?;
    let h = num_key(d, "Height")?;
    Some(CGRect { origin: CGPoint { x, y }, size: CGSize { width: w, height: h } })
}
fn num_key(d: CFTypeRef, k: &str) -> Option<f64> {
    let key = string::from_str(k);
    let v = dict::get(d, key);
    cf::release(key);
    number::get_f64(v)
}

pub unsafe extern "C" fn CGRectCreateDictionaryRepresentation(r: CGRect) -> CFTypeRef {
    rect_dict(r)
}
pub unsafe extern "C" fn CGRectMakeWithDictionaryRepresentation(d: CFTypeRef, out: *mut CGRect) -> bool {
    let Some(r) = rect_from_dict(d) else { return false };
    if !out.is_null() {
        unsafe { *out = r }
    }
    true
}

pub unsafe extern "C" fn CGMainDisplayID() -> u32 {
    1
}
pub unsafe extern "C" fn CGDisplayBounds(id: u32) -> CGRect {
    mon(id).map(|m| CGRect { origin: CGPoint { x: m.x, y: m.y }, size: CGSize { width: m.w / m.scale, height: m.h / m.scale } }).unwrap_or(geom::CG_RECT_ZERO)
}
pub unsafe extern "C" fn CGDisplayPixelsWide(id: u32) -> usize {
    mon(id).map(|m| m.w as usize).unwrap_or(0)
}
pub unsafe extern "C" fn CGDisplayPixelsHigh(id: u32) -> usize {
    mon(id).map(|m| m.h as usize).unwrap_or(0)
}
pub unsafe extern "C" fn CGDisplayScreenSize(id: u32) -> CGSize {
    mon(id).map(|m| CGSize { width: m.pw, height: m.ph }).unwrap_or(CGSize { width: 0.0, height: 0.0 })
}
pub unsafe extern "C" fn CGDisplayRotation(_id: u32) -> f64 {
    0.0
}
pub unsafe extern "C" fn CGDisplayIsAsleep(_id: u32) -> bool {
    false
}
pub unsafe extern "C" fn CGDisplayIsInMirrorSet(_id: u32) -> bool {
    false
}
pub unsafe extern "C" fn CGDisplayIsBuiltin(id: u32) -> bool {
    mon(id).map(|m| m.name.to_lowercase().contains("edp") || m.name == "fallback" || id == 1).unwrap_or(false)
}
pub unsafe extern "C" fn CGDisplayIsActive(id: u32) -> bool {
    mon(id).is_some()
}
pub unsafe extern "C" fn CGDisplayMoveCursorToPoint(_id: u32, _p: CGPoint) -> i32 {
    0
}
pub unsafe extern "C" fn CGDisplayIsMain(id: u32) -> bool {
    id == 1 || id == 0
}
pub unsafe extern "C" fn CGDisplayMirrorsDisplay(_id: u32) -> u32 {
    0
}
pub unsafe extern "C" fn CGDisplayPrimaryDisplay(id: u32) -> u32 {
    if CGDisplayMirrorsDisplay(id) == 0 { id } else { 1 }
}
pub unsafe extern "C" fn CGDisplayModelNumber(_id: u32) -> u32 {
    0
}
pub unsafe extern "C" fn CGDisplayVendorNumber(_id: u32) -> u32 {
    0
}
pub unsafe extern "C" fn CGDisplaySerialNumber(_id: u32) -> u32 {
    0
}
pub unsafe extern "C" fn CGDisplayUnitNumber(id: u32) -> u32 {
    id.saturating_sub(1)
}
pub unsafe extern "C" fn CGDisplayIOServicePort(_id: u32) -> u32 {
    0
}
pub unsafe extern "C" fn CGLTexImageIOSurface2D(
    _ctx: *mut u8,
    _target: u32,
    _internal_format: u32,
    _width: i32,
    _height: i32,
    _format: u32,
    _type: u32,
    _io_surface: *mut u8,
    _plane: u32,
) -> i32 {
    0
}
pub unsafe extern "C" fn CGDisplayIDToOpenGLDisplayMask(id: u32) -> u32 {
    if id == 0 { 0 } else { 1 << (id - 1).min(31) }
}
pub unsafe extern "C" fn CGDisplayRelease(_id: u32) {}
pub unsafe extern "C" fn CGDisplayUsesForceToGray(_id: u32) -> bool {
    false
}
pub unsafe extern "C" fn CGGetActiveDisplayList(max: u32, ids: *mut u32, count: *mut u32) -> i32 {
    fill_list(max, ids, count)
}
pub unsafe extern "C" fn CGGetOnlineDisplayList(max: u32, ids: *mut u32, count: *mut u32) -> i32 {
    fill_list(max, ids, count)
}
fn fill_list(max: u32, ids: *mut u32, count: *mut u32) -> i32 {
    let m = monitors();
    let n = m.len().min(max as usize);
    if !ids.is_null() {
        for i in 0..n {
            unsafe { *ids.add(i) = (i as u32) + 1 }
        }
    }
    if !count.is_null() {
        unsafe { *count = m.len() as u32 }
    }
    0
}

struct Mode {
    w: f64,
    h: f64,
    hz: f64,
    scale: f64,
}
fn mode_id() -> u16 {
    cg_type_id!(SLOT_MODE, mode_free, peq, phash, mode_desc)
}
fn mode_free(p: CFTypeRef) {
    obj::free::<Mode>(p);
}
fn peq(a: CFTypeRef, b: CFTypeRef) -> bool {
    a == b
}
fn phash(p: CFTypeRef) -> u64 {
    p as u64
}
fn mode_desc(_: CFTypeRef) -> String {
    "<CGDisplayMode>".into()
}
fn mode_body(p: CFTypeRef) -> Option<&'static Mode> {
    obj::body(p, mode_id())
}
pub unsafe extern "C" fn CGDisplayCopyDisplayMode(id: u32) -> CFTypeRef {
    let Some(m) = mon(id) else { return std::ptr::null() };
    obj::adopt(mode_id(), Mode { w: m.w, h: m.h, hz: m.hz, scale: m.scale })
}
pub unsafe extern "C" fn CGDisplayModeGetWidth(p: CFTypeRef) -> usize {
    mode_body(p).map(|m| (m.w / m.scale) as usize).unwrap_or(0)
}
pub unsafe extern "C" fn CGDisplayModeGetHeight(p: CFTypeRef) -> usize {
    mode_body(p).map(|m| (m.h / m.scale) as usize).unwrap_or(0)
}
pub unsafe extern "C" fn CGDisplayModeGetPixelWidth(p: CFTypeRef) -> usize {
    mode_body(p).map(|m| m.w as usize).unwrap_or(0)
}
pub unsafe extern "C" fn CGDisplayModeGetPixelHeight(p: CFTypeRef) -> usize {
    mode_body(p).map(|m| m.h as usize).unwrap_or(0)
}
pub unsafe extern "C" fn CGDisplayModeGetRefreshRate(p: CFTypeRef) -> f64 {
    mode_body(p).map(|m| m.hz).unwrap_or(0.0)
}
pub unsafe extern "C" fn CGDisplayModeRelease(p: CFTypeRef) {
    cf::release(p);
}
pub unsafe extern "C" fn CGDisplayModeRetain(p: CFTypeRef) -> CFTypeRef {
    cf::retain(p)
}
pub unsafe extern "C" fn CGDisplayCopyColorSpace(_id: u32) -> CFTypeRef {
    color::CGColorSpaceCreateWithName(name_cell("kCGColorSpaceSRGB"))
}
fn name_cell(s: &'static str) -> CFTypeRef {
    string::immortal(s)
}

pub unsafe extern "C" fn CGPreflightScreenCaptureAccess() -> bool {
    use crate::frameworks::avfoundation::privacy::{self, Kind};
    privacy::status(Kind::Screen) == privacy::AUTHORIZED
}
pub unsafe extern "C" fn CGRequestScreenCaptureAccess() -> bool {
    use crate::frameworks::avfoundation::privacy::{self, Kind};
    match privacy::status(Kind::Screen) {
        privacy::AUTHORIZED => true,
        privacy::DENIED => false,
        _ => privacy::request(Kind::Screen),
    }
}
pub unsafe extern "C" fn CGSessionCopyCurrentDictionary() -> CFTypeRef {
    let ks = [string::from_str("kCGSessionOnConsoleKey"), string::from_str("kCGSessionLoginDoneKey"), string::from_str("kCGSessionUserIDKey")];
    let uid = unsafe { libc_getuid() } as i64;
    let vs = [cf::retain(bool_true()), cf::retain(bool_true()), number::make_i64(uid)];
    let d = dict::create_typed(&ks, &vs);
    for p in ks.iter().chain(vs.iter()) {
        cf::release(*p);
    }
    d
}
extern "C" {
    fn getuid() -> u32;
}
fn libc_getuid() -> u32 {
    unsafe { getuid() }
}

pub unsafe extern "C" fn CGWindowListCopyWindowInfo(option: u32, _relative: u32) -> CFTypeRef {
    let onscreen_only = (option & 1) != 0; // kCGWindowListOptionOnScreenOnly
    let all = all_windows();
    let dicts: Vec<CFTypeRef> = all
        .iter()
        .filter(|w| !onscreen_only || w.onscreen)
        .map(window_dict)
        .collect();
    let arr = array::from_values(&dicts);
    for d in dicts {
        cf::release(d);
    }
    arr
}
pub unsafe extern "C" fn CGWindowListCreateDescriptionFromArray(ids: CFTypeRef) -> CFTypeRef {
    let wanted = array::values(ids).unwrap_or_default();
    let all = all_windows();
    let mut dicts = Vec::new();
    for w in all.iter() {
        let keep = wanted.iter().any(|n| number::get_f64(*n).unwrap_or(-1.0) as i64 == w.id);
        if wanted.is_empty() || keep {
            dicts.push(window_dict(w));
        }
    }
    let arr = array::from_values(&dicts);
    for d in dicts {
        cf::release(d);
    }
    arr
}
fn is_usable_capture_rect(r: CGRect) -> bool {
    r.origin.x.is_finite()
        && r.origin.y.is_finite()
        && r.size.width.is_finite()
        && r.size.height.is_finite()
        && r.size.width >= 1.0
        && r.size.height >= 1.0
        && r.size.width < 100_000.0
        && r.size.height < 100_000.0
}
pub unsafe extern "C" fn CGWindowListCreateImage(rect: CGRect, _opt: u32, id: u32, _flags: u32) -> CFTypeRef {
    if is_usable_capture_rect(rect) {
        return capture_grim_image(None, Some(rect));
    }
    if id != 0 {
        let all = all_windows();
        if let Some(w) = all.iter().find(|w| w.id == id as i64) {
            return capture_grim_image(
                None,
                Some(CGRect {
                    origin: CGPoint { x: w.x, y: w.y },
                    size: CGSize { width: w.w, height: w.h },
                }),
            );
        }
    }
    capture_grim_image(None, None)
}
pub unsafe extern "C" fn CGWindowListCreateImageFromArray(rect: CGRect, ids: CFTypeRef, _flags: u32) -> CFTypeRef {
    if is_usable_capture_rect(rect) {
        return capture_grim_image(None, Some(rect));
    }
    let wanted = array::values(ids).unwrap_or_default();
    if !wanted.is_empty() {
        let all = all_windows();
        let mut union: Option<(f64, f64, f64, f64)> = None;
        for w in &all {
            if wanted.iter().any(|n| number::get_f64(*n).unwrap_or(-1.0) as i64 == w.id) {
                let r = (w.x, w.y, w.x + w.w, w.y + w.h);
                union = Some(match union {
                    Some(u) => (u.0.min(r.0), u.1.min(r.1), u.2.max(r.2), u.3.max(r.3)),
                    None => r,
                });
            }
        }
        if let Some((x0, y0, x1, y1)) = union {
            return capture_grim_image(
                None,
                Some(CGRect {
                    origin: CGPoint { x: x0, y: y0 },
                    size: CGSize { width: (x1 - x0).max(1.0), height: (y1 - y0).max(1.0) },
                }),
            );
        }
    }
    capture_grim_image(None, None)
}
pub unsafe extern "C" fn CGWindowLevelForKey(key: i32) -> i32 {
    match key {
        4 => 0,          // normal
        5 => 3,          // floating
        8 => 24,         // main menu
        9 => 25,         // status
        11 => 101,       // popup
        13 => 1000,      // screensaver
        14 => 2147483631, // maximum, fits in i32? 2147483631 < i32::MAX
        _ => key.max(0),
    }
}
pub unsafe extern "C" fn CGShieldingWindowLevel() -> i32 {
    2147483630
}

struct Event {
    ty: u32,
    flags: u64,
    x: f64,
    y: f64,
    fields: [i64; 144],
    dfields: [f64; 144],
}
fn ev_id() -> u16 {
    cg_type_id!(SLOT_EVENT, ev_free, peq, phash, ev_desc)
}
fn ev_free(p: CFTypeRef) {
    obj::free::<Event>(p);
}
fn ev_desc(_: CFTypeRef) -> String {
    "<CGEvent>".into()
}
fn ev_body(p: CFTypeRef) -> Option<&'static Event> {
    obj::body(p, ev_id())
}
pub unsafe extern "C" fn CGEventCreate(_src: CFTypeRef) -> CFTypeRef {
    obj::adopt(ev_id(), Event { ty: 0, flags: 0, x: 0.0, y: 0.0, fields: [0; 144], dfields: [0.0; 144] })
}
pub unsafe extern "C" fn CGEventCreateCopy(e: CFTypeRef) -> CFTypeRef {
    let Some(ev) = ev_body(e) else { return std::ptr::null() };
    obj::adopt(ev_id(), Event { ty: ev.ty, flags: ev.flags, x: ev.x, y: ev.y, fields: ev.fields, dfields: ev.dfields })
}
pub fn create_cgevent_from_appkit(
    ty: u32,
    flags: u64,
    x: f64,
    y: f64,
    line_x: f64,
    line_y: f64,
    scroll_x: f64,
    scroll_y: f64,
    precise: bool,
    phase: u64,
    momentum: u64,
) -> CFTypeRef {
    let mut fields = [0i64; 144];
    let mut dfields = [0.0f64; 144];
    // kCGScrollWheelEventDeltaAxis1 (11) / Axis2 (12)
    fields[11] = line_y.round() as i64;
    fields[12] = line_x.round() as i64;
    dfields[11] = line_y;
    dfields[12] = line_x;
    // kCGScrollWheelEventIsContinuous (88)
    fields[88] = if precise { 1 } else { 0 };
    dfields[88] = if precise { 1.0 } else { 0.0 };
    // kCGScrollWheelEventFixedPtDeltaAxis1 (93) / Axis2 (94)
    fields[93] = (line_y * 65536.0).round() as i64;
    fields[94] = (line_x * 65536.0).round() as i64;
    dfields[93] = line_y;
    dfields[94] = line_x;
    // kCGScrollWheelEventPointDeltaAxis1 (96) / Axis2 (97)
    fields[96] = scroll_y.round() as i64;
    fields[97] = scroll_x.round() as i64;
    dfields[96] = scroll_y;
    dfields[97] = scroll_x;
    // kCGScrollWheelEventScrollPhase (99) & kCGScrollWheelEventMomentumPhase (123)
    fields[99] = phase as i64;
    dfields[99] = phase as f64;
    fields[123] = momentum as i64;
    dfields[123] = momentum as f64;
    obj::adopt(ev_id(), Event { ty, flags, x, y, fields, dfields })
}
pub unsafe extern "C" fn CGEventGetType(e: CFTypeRef) -> u32 {
    ev_body(e).map(|e| e.ty).unwrap_or(0)
}
pub unsafe extern "C" fn CGEventGetFlags(e: CFTypeRef) -> u64 {
    ev_body(e).map(|e| e.flags).unwrap_or(0)
}
pub unsafe extern "C" fn CGEventSetFlags(e: CFTypeRef, flags: u64) {
    // Event is immutable through shared ref. Store flags in a side map.
    set_flags(e, flags);
}
static FLAGS: Mutex<Vec<(usize, u64, f64, f64, u64)>> = Mutex::new(Vec::new());
fn set_flags(e: CFTypeRef, flags: u64) {
    let mut g = FLAGS.lock().unwrap_or_else(|err| err.into_inner());
    if let Some(s) = g.iter_mut().find(|s| s.0 == e as usize) {
        s.1 = flags;
    } else if let Some(ev) = ev_body(e) {
        g.push((e as usize, flags, ev.x, ev.y, 0));
    }
}
pub unsafe extern "C" fn CGEventGetTimestamp(e: CFTypeRef) -> u64 {
    if let Some(s) = FLAGS.lock().unwrap_or_else(|err| err.into_inner()).iter().find(|s| s.0 == e as usize) {
        if s.4 != 0 {
            return s.4;
        }
    }
    crate::frameworks::mach::absolute_time()
}
pub unsafe extern "C" fn CGEventSetTimestamp(e: CFTypeRef, ts: u64) {
    let mut g = FLAGS.lock().unwrap_or_else(|err| err.into_inner());
    if let Some(s) = g.iter_mut().find(|s| s.0 == e as usize) {
        s.4 = ts;
    } else if let Some(ev) = ev_body(e) {
        g.push((e as usize, ev.flags, ev.x, ev.y, ts));
    }
}
pub unsafe extern "C" fn CGEventGetLocation(e: CFTypeRef) -> CGPoint {
    if let Some(s) = FLAGS.lock().unwrap_or_else(|err| err.into_inner()).iter().find(|s| s.0 == e as usize) {
        return CGPoint { x: s.2, y: s.3 };
    }
    ev_body(e).map(|ev| CGPoint { x: ev.x, y: ev.y }).unwrap_or(CGPoint { x: 0.0, y: 0.0 })
}
pub unsafe extern "C" fn CGEventSetLocation(e: CFTypeRef, p: CGPoint) {
    let mut g = FLAGS.lock().unwrap_or_else(|err| err.into_inner());
    if let Some(s) = g.iter_mut().find(|s| s.0 == e as usize) {
        s.2 = p.x;
        s.3 = p.y;
    } else {
        g.push((e as usize, 0, p.x, p.y, 0));
    }
}
pub unsafe extern "C" fn CGEventGetIntegerValueField(e: CFTypeRef, field: u32) -> i64 {
    ev_body(e).and_then(|ev| ev.fields.get(field as usize).copied()).unwrap_or(0)
}
pub unsafe extern "C" fn CGEventSetIntegerValueField(e: CFTypeRef, _field: u32, _value: i64) {
    let _ = e;
}
pub unsafe extern "C" fn CGEventGetDoubleValueField(e: CFTypeRef, field: u32) -> f64 {
    ev_body(e).and_then(|ev| ev.dfields.get(field as usize).copied()).unwrap_or(0.0)
}
pub unsafe extern "C" fn CGEventSetDoubleValueField(e: CFTypeRef, _field: u32, _value: f64) {
    let _ = e;
}
pub unsafe extern "C" fn CGEventCreateNextEvent(_cid: u32) -> CFTypeRef {
    std::ptr::null()
}
pub unsafe extern "C" fn CGSGetEventPort(_cid: u32, out_port: *mut u32) -> i32 {
    if !out_port.is_null() {
        *out_port = 0;
    }
    0
}
pub unsafe extern "C" fn CGEventCreateData(_alloc: CFTypeRef, e: CFTypeRef) -> CFTypeRef {
    let Some(ev) = ev_body(e) else { return std::ptr::null() };
    let mut buf = Vec::new();
    buf.extend_from_slice(&ev.flags.to_le_bytes());
    buf.extend_from_slice(&ev.x.to_le_bytes());
    buf.extend_from_slice(&ev.y.to_le_bytes());
    crate::frameworks::corefoundation::cf::data::create_bytes(&buf)
}
pub unsafe extern "C" fn CGEventCreateFromData(_alloc: CFTypeRef, data: CFTypeRef) -> CFTypeRef {
    let Some(b) = crate::frameworks::corefoundation::cf::data::bytes(data) else { return std::ptr::null() };
    if b.len() < 24 {
        return CGEventCreate(std::ptr::null());
    }
    let flags = u64::from_le_bytes(b[0..8].try_into().unwrap());
    let x = f64::from_le_bytes(b[8..16].try_into().unwrap());
    let y = f64::from_le_bytes(b[16..24].try_into().unwrap());
    obj::adopt(ev_id(), Event { ty: 0, flags, x, y, fields: [0; 144], dfields: [0.0; 144] })
}
pub unsafe extern "C" fn CGEventSourceKeyState(_state: i32, _key: u16) -> bool {
    false
}
pub unsafe extern "C" fn CGEventSourceSecondsSinceLastEventType(_state: i32, _typ: u32) -> f64 {
    0.0
}
pub unsafe extern "C" fn CGEventCreateMouseEvent(_src: CFTypeRef, _typ: u32, pos: CGPoint, _button: u32) -> CFTypeRef {
    let e = CGEventCreate(std::ptr::null());
    CGEventSetLocation(e, pos);
    e
}
pub unsafe extern "C" fn CGEventCreateKeyboardEvent(_src: CFTypeRef, _key: u16, _down: bool) -> CFTypeRef {
    CGEventCreate(std::ptr::null())
}
pub unsafe extern "C" fn CGEventCreateScrollWheelEvent(_src: CFTypeRef, _units: u32, _count: u32, _wheel1: i32) -> CFTypeRef {
    CGEventCreate(std::ptr::null())
}
pub unsafe extern "C" fn CGEventPost(_tap: u32, _event: CFTypeRef) {}
pub unsafe extern "C" fn CGEventSetType(_event: CFTypeRef, _typ: u32) {}
pub unsafe extern "C" fn CGEventSourceCreate(_state: i32) -> CFTypeRef {
    CGEventCreate(std::ptr::null())
}
pub unsafe extern "C" fn CGEventSourceGetSourceStateID(src: CFTypeRef) -> i32 {
    if src.is_null() { -1 } else { 0 }
}
pub unsafe extern "C" fn CGEventTapCreate(_tap: u32, _place: u32, _opt: u32, _mask: u64, _cb: *const u8, _user: *mut u8) -> CFTypeRef {
    std::ptr::null()
}
pub unsafe extern "C" fn CGEventTapEnable(_tap: CFTypeRef, _en: bool) {}

pub unsafe extern "C" fn CGDisplayCreateImage(id: u32) -> CFTypeRef {
    let name = mon(id).map(|m| m.name);
    capture_grim_image(name.as_deref(), None)
}
pub unsafe extern "C" fn CGDisplayCreateImageForRect(id: u32, rect: CGRect) -> CFTypeRef {
    if is_usable_capture_rect(rect) {
        let (ox, oy) = mon(id).map(|m| (m.x, m.y)).unwrap_or((0.0, 0.0));
        return capture_grim_image(
            None,
            Some(CGRect {
                origin: CGPoint { x: ox + rect.origin.x, y: oy + rect.origin.y },
                size: rect.size,
            }),
        );
    }
    CGDisplayCreateImage(id)
}
pub unsafe extern "C" fn CGDisplayStreamCreate(_id: u32, _w: usize, _h: usize, _fmt: i32, _props: CFTypeRef, _cb: *const u8, _user: *mut u8) -> CFTypeRef {
    std::ptr::null()
}
pub unsafe extern "C" fn CGDisplayStreamStart(_s: CFTypeRef) -> i32 {
    1000
}
pub unsafe extern "C" fn CGDisplayStreamStop(_s: CFTypeRef) -> i32 {
    1000
}
pub unsafe extern "C" fn CGDisplayStreamGetRunLoopSource(_s: CFTypeRef) -> CFTypeRef {
    std::ptr::null()
}
pub unsafe extern "C" fn CGDisplayStreamUpdateGetRects(_u: CFTypeRef, _t: i32, _count: *mut usize) -> *const CGRect {
    if !_count.is_null() {
        unsafe { *_count = 0 }
    }
    std::ptr::null()
}
pub unsafe extern "C" fn CGDisplayCapture(_id: u32) -> i32 {
    1000
}
pub unsafe extern "C" fn CGDisplaySetDisplayMode(_id: u32, _mode: CFTypeRef, _opts: CFTypeRef) -> i32 {
    1000
}
pub unsafe extern "C" fn CGDisplayRegisterReconfigurationCallback(_cb: *const u8, _user: *mut u8) -> i32 {
    0
}
pub unsafe extern "C" fn CGDisplayRemoveReconfigurationCallback(_cb: *const u8, _user: *mut u8) -> i32 {
    0
}
pub unsafe extern "C" fn CGAcquireDisplayFadeReservation(_sec: f32, token: *mut u32) -> i32 {
    if !token.is_null() {
        unsafe { *token = 0 }
    }
    1000
}
pub unsafe extern "C" fn CGReleaseDisplayFadeReservation(_token: u32) -> i32 {
    0
}
pub unsafe extern "C" fn CGDisplayFade(_token: u32, _dur: f64, _start: f32, _end: f32, _r: f32, _g: f32, _b: f32, _sync: bool) -> i32 {
    0
}
pub unsafe extern "C" fn CGRestorePermanentDisplayConfiguration() {}
pub unsafe extern "C" fn CGBeginDisplayConfiguration(cfg: *mut CFTypeRef) -> i32 {
    if !cfg.is_null() {
        unsafe { *cfg = 1 as CFTypeRef }
    }
    0
}
pub unsafe extern "C" fn CGCompleteDisplayConfiguration(_cfg: CFTypeRef, _opt: u32) -> i32 {
    0
}
pub unsafe extern "C" fn CGConfigureDisplayMirrorOfDisplay(_cfg: CFTypeRef, _display: u32, _master: u32) -> i32 {
    0
}
pub unsafe extern "C" fn CGAssociateMouseAndMouseCursorPosition(_connected: i32) -> i32 {
    0
}
pub unsafe extern "C" fn CGWarpMouseCursorPosition(_p: CGPoint) -> i32 {
    0
}
pub unsafe extern "C" fn CGDirectDisplayCopyCurrentMetalDevice(_id: u32) -> CFTypeRef {
    // Copy-rule: caller owns (+1) and will release the returned MTLDevice.
    let dev = crate::frameworks::metal::system_device();
    crate::frameworks::objc::retain_object(dev) as CFTypeRef
}
pub unsafe extern "C" fn CGDisplayCreateUUIDFromDisplayID(id: u32) -> CFTypeRef {
    let mut b = [0u8; 16];
    b[0] = id as u8;
    b[15] = 1;
    // CFUUIDCreateFromUUIDBytes may not be linked; return a string form.
    string::from_str(&format!("display-{id}"))
}
pub unsafe extern "C" fn CGDisplayGetDisplayIDFromUUID(_u: CFTypeRef) -> u32 {
    1
}

struct Region {
    rect: CGRect,
}
fn reg_id() -> u16 {
    cg_type_id!(SLOT_REGION, reg_free, peq, phash, reg_desc)
}
fn reg_free(p: CFTypeRef) {
    obj::free::<Region>(p);
}
fn reg_desc(_: CFTypeRef) -> String {
    "<CGRegion>".into()
}
pub unsafe extern "C" fn CGRegionCreateWithRect(r: CGRect) -> CFTypeRef {
    obj::adopt(reg_id(), Region { rect: r })
}

struct PdfDoc {
    pages: i32,
    media: CGRect,
    rotate: i32,
}
struct PdfPage {
    media: CGRect,
    rotate: i32,
}
fn pdf_id() -> u16 {
    cg_type_id!(SLOT_PDF, pdf_free, peq, phash, pdf_desc)
}
fn page_id() -> u16 {
    cg_type_id!(SLOT_PAGE, page_free, peq, phash, page_desc)
}
fn pdf_free(p: CFTypeRef) {
    obj::free::<PdfDoc>(p);
}
fn page_free(p: CFTypeRef) {
    obj::free::<PdfPage>(p);
}
fn pdf_desc(_: CFTypeRef) -> String {
    "<CGPDFDocument>".into()
}
fn page_desc(_: CFTypeRef) -> String {
    "<CGPDFPage>".into()
}
fn pdf_body(p: CFTypeRef) -> Option<&'static PdfDoc> {
    obj::body(p, pdf_id())
}
fn page_body(p: CFTypeRef) -> Option<&'static PdfPage> {
    obj::body(p, page_id())
}

fn parse_pdf(bytes: &[u8]) -> (i32, CGRect, i32) {
    let text = String::from_utf8_lossy(bytes);
    let mut pages = 0i32;
    let mut i = 0;
    let b = text.as_bytes();
    while i + 10 < b.len() {
        if &b[i..i + 5] == b"/Type" {
            let rest = &text[i + 5..];
            let rest = rest.trim_start();
            if rest.starts_with("/Page") && !rest.starts_with("/Pages") {
                pages += 1;
            }
        }
        i += 1;
    }
    if pages == 0 {
        pages = 1;
    }
    let media = if let Some(p) = text.find("/MediaBox") {
        let s = &text[p + 9..];
        let s = s.trim_start().trim_start_matches('[');
        let nums: Vec<f64> = s.split(|c: char| c == ']' || c.is_whitespace()).filter_map(|t| t.parse().ok()).take(4).collect();
        if nums.len() == 4 {
            CGRect { origin: CGPoint { x: nums[0], y: nums[1] }, size: CGSize { width: nums[2] - nums[0], height: nums[3] - nums[1] } }
        } else {
            CGRect { origin: CGPoint { x: 0.0, y: 0.0 }, size: CGSize { width: 612.0, height: 792.0 } }
        }
    } else {
        CGRect { origin: CGPoint { x: 0.0, y: 0.0 }, size: CGSize { width: 612.0, height: 792.0 } }
    };
    let rotate = text.find("/Rotate").and_then(|p| text[p + 7..].trim_start().split_whitespace().next().and_then(|n| n.parse().ok())).unwrap_or(0);
    (pages, media, rotate)
}

pub unsafe extern "C" fn CGPDFDocumentCreateWithProvider(p: CFTypeRef) -> CFTypeRef {
    let bytes = super::image::provider_bytes(p).unwrap_or_default();
    let (pages, media, rotate) = parse_pdf(&bytes);
    obj::adopt(pdf_id(), PdfDoc { pages, media, rotate })
}
pub unsafe extern "C" fn CGPDFDocumentGetNumberOfPages(p: CFTypeRef) -> usize {
    pdf_body(p).map(|d| d.pages as usize).unwrap_or(0)
}
pub unsafe extern "C" fn CGPDFDocumentGetPage(p: CFTypeRef, page: usize) -> CFTypeRef {
    let Some(d) = pdf_body(p) else { return std::ptr::null() };
    if page == 0 || page > d.pages as usize {
        return std::ptr::null();
    }
    obj::adopt(page_id(), PdfPage { media: d.media, rotate: d.rotate })
}
pub unsafe extern "C" fn CGPDFDocumentRelease(p: CFTypeRef) {
    cf::release(p);
}
pub unsafe extern "C" fn CGPDFPageGetBoxRect(p: CFTypeRef, _box: i32) -> CGRect {
    page_body(p).map(|p| p.media).unwrap_or(geom::CG_RECT_ZERO)
}
pub unsafe extern "C" fn CGPDFPageGetRotationAngle(p: CFTypeRef) -> i32 {
    page_body(p).map(|p| p.rotate).unwrap_or(0)
}
pub unsafe extern "C" fn CGPDFContextCreate(_consumer: CFTypeRef, _media: *const CGRect, _aux: CFTypeRef) -> CFTypeRef {
    // A context that ignores drawing. Callers still get a non-null object they can release.
    super::context::CGBitmapContextCreate(std::ptr::null_mut(), 1, 1, 8, 4, std::ptr::null(), 1)
}
pub unsafe extern "C" fn CGPDFContextClose(_c: CFTypeRef) {}

pub unsafe extern "C" fn CGLChoosePixelFormat(_attrs: *const i32, pix: *mut *mut u8, _npix: *mut i32) -> i32 {
    if !pix.is_null() {
        unsafe { *pix = std::ptr::null_mut() }
    }
    10000 // kCGLBadPixelFormat-ish: no OpenGL pixel format
}
pub unsafe extern "C" fn CGLReleasePixelFormat(_p: *mut u8) {}

pub unsafe extern "C" fn CGSMainConnectionID() -> i32 {
    1
}
pub unsafe extern "C" fn CGSSetDenyWindowServerConnections(_deny: i32) -> i32 {
    0
}
pub unsafe extern "C" fn CGSSetWindowAlpha(_cid: i32, _wid: u32, _a: f32) -> i32 {
    0
}
pub unsafe extern "C" fn CGSSetWindowBackgroundBlurRadius(_cid: i32, _wid: u32, _r: i32) -> i32 {
    0
}
pub unsafe extern "C" fn CGSSetWindowCaptureExcludeShape(_cid: i32, _wid: u32, _r: CFTypeRef) -> i32 {
    0
}
pub unsafe extern "C" fn CGSSetWindowTransform(_cid: i32, _wid: u32, _t: f64, _b: f64, _c: f64, _d: f64, _tx: f64, _ty: f64) -> i32 {
    0
}
pub unsafe extern "C" fn CGSSetWindowWarp(_cid: i32, _wid: u32, _w: i32, _h: i32, _mesh: *const u8) -> i32 {
    0
}

fn kstr(s: &'static str) -> u64 {
    // unique cell per call site via the function... can't. Use a map.
    static CELLS: Mutex<Vec<(&'static str, AtomicU64)>> = Mutex::new(Vec::new());
    // AtomicU64 is not easy in a vec that moves. Use a simpler approach: immortal pointer stored once in a hashmap of usize.
    let _ = CELLS;
    const_str_addr(s)
}

fn const_str_addr(s: &'static str) -> u64 {
    use std::collections::HashMap;
    static MAP: Mutex<Option<HashMap<&'static str, u64>>> = Mutex::new(None);
    let mut g = MAP.lock().unwrap_or_else(|e| e.into_inner());
    let map = g.get_or_insert_with(HashMap::new);
    if let Some(a) = map.get(s) {
        return *a;
    }
    // leak a cell
    let cell = Box::leak(Box::new(AtomicU64::new(string::immortal(s) as u64)));
    let addr = cell as *const AtomicU64 as u64;
    map.insert(s, addr);
    addr
}

pub fn lookup(n: &str) -> Option<u64> {
    Some(match n {
        "CGRectCreateDictionaryRepresentation" => CGRectCreateDictionaryRepresentation as u64,
        "CGRectMakeWithDictionaryRepresentation" => CGRectMakeWithDictionaryRepresentation as u64,
        "CGMainDisplayID" => CGMainDisplayID as u64,
        "CGDisplayBounds" => CGDisplayBounds as u64,
        "CGDisplayPixelsWide" => CGDisplayPixelsWide as u64,
        "CGDisplayPixelsHigh" => CGDisplayPixelsHigh as u64,
        "CGDisplayScreenSize" => CGDisplayScreenSize as u64,
        "CGDisplayRotation" => CGDisplayRotation as u64,
        "CGDisplayIsActive" => CGDisplayIsActive as u64,
        "CGDisplayIsAsleep" => CGDisplayIsAsleep as u64,
        "CGDisplayIsInMirrorSet" => CGDisplayIsInMirrorSet as u64,
        "CGDisplayIsBuiltin" => CGDisplayIsBuiltin as u64,
        "CGDisplayMoveCursorToPoint" => CGDisplayMoveCursorToPoint as u64,
        "CGDisplayIsMain" => CGDisplayIsMain as u64,
        "CGDisplayMirrorsDisplay" => CGDisplayMirrorsDisplay as u64,
        "CGDisplayPrimaryDisplay" => CGDisplayPrimaryDisplay as u64,
        "CGDisplayModelNumber" => CGDisplayModelNumber as u64,
        "CGDisplayVendorNumber" => CGDisplayVendorNumber as u64,
        "CGDisplaySerialNumber" => CGDisplaySerialNumber as u64,
        "CGDisplayUnitNumber" => CGDisplayUnitNumber as u64,
        "CGDisplayIOServicePort" => CGDisplayIOServicePort as u64,
        "CGLTexImageIOSurface2D" => CGLTexImageIOSurface2D as u64,
        "CGDisplayIDToOpenGLDisplayMask" => CGDisplayIDToOpenGLDisplayMask as u64,
        "CGDisplayRelease" => CGDisplayRelease as u64,
        "CGDisplayUsesForceToGray" => CGDisplayUsesForceToGray as u64,
        "CGGetActiveDisplayList" => CGGetActiveDisplayList as u64,
        "CGGetOnlineDisplayList" => CGGetOnlineDisplayList as u64,
        "CGDisplayCopyDisplayMode" => CGDisplayCopyDisplayMode as u64,
        "CGDisplayModeGetWidth" => CGDisplayModeGetWidth as u64,
        "CGDisplayModeGetHeight" => CGDisplayModeGetHeight as u64,
        "CGDisplayModeGetPixelWidth" => CGDisplayModeGetPixelWidth as u64,
        "CGDisplayModeGetPixelHeight" => CGDisplayModeGetPixelHeight as u64,
        "CGDisplayModeGetRefreshRate" => CGDisplayModeGetRefreshRate as u64,
        "CGDisplayModeRelease" => CGDisplayModeRelease as u64,
        "CGDisplayModeRetain" => CGDisplayModeRetain as u64,
        "CGDisplayCopyColorSpace" => CGDisplayCopyColorSpace as u64,
        "CGPreflightScreenCaptureAccess" => CGPreflightScreenCaptureAccess as u64,
        "CGRequestScreenCaptureAccess" => CGRequestScreenCaptureAccess as u64,
        "CGSessionCopyCurrentDictionary" => CGSessionCopyCurrentDictionary as u64,
        "CGWindowListCopyWindowInfo" => CGWindowListCopyWindowInfo as u64,
        "CGWindowListCreateDescriptionFromArray" => CGWindowListCreateDescriptionFromArray as u64,
        "CGWindowListCreateImage" => CGWindowListCreateImage as u64,
        "CGWindowListCreateImageFromArray" => CGWindowListCreateImageFromArray as u64,
        "CGWindowLevelForKey" => CGWindowLevelForKey as u64,
        "CGShieldingWindowLevel" => CGShieldingWindowLevel as u64,
        "CGEventCreate" => CGEventCreate as u64,
        "CGEventCreateCopy" => CGEventCreateCopy as u64,
        "CGEventGetFlags" => CGEventGetFlags as u64,
        "CGEventSetFlags" => CGEventSetFlags as u64,
        "CGEventGetTimestamp" => CGEventGetTimestamp as u64,
        "CGEventSetTimestamp" => CGEventSetTimestamp as u64,
        "CGEventGetLocation" => CGEventGetLocation as u64,
        "CGEventSetLocation" => CGEventSetLocation as u64,
        "CGEventCreateNextEvent" => CGEventCreateNextEvent as u64,
        "CGSGetEventPort" => CGSGetEventPort as u64,
        "CGEventGetType" => CGEventGetType as u64,
        "CGEventGetIntegerValueField" => CGEventGetIntegerValueField as u64,
        "CGEventSetIntegerValueField" => CGEventSetIntegerValueField as u64,
        "CGEventGetDoubleValueField" => CGEventGetDoubleValueField as u64,
        "CGEventSetDoubleValueField" => CGEventSetDoubleValueField as u64,
        "CGEventCreateData" => CGEventCreateData as u64,
        "CGEventCreateFromData" => CGEventCreateFromData as u64,
        "CGEventSourceKeyState" => CGEventSourceKeyState as u64,
        "CGEventSourceSecondsSinceLastEventType" => CGEventSourceSecondsSinceLastEventType as u64,
        "CGEventCreateMouseEvent" => CGEventCreateMouseEvent as u64,
        "CGEventCreateKeyboardEvent" => CGEventCreateKeyboardEvent as u64,
        "CGEventCreateScrollWheelEvent" => CGEventCreateScrollWheelEvent as u64,
        "CGEventPost" => CGEventPost as u64,
        "CGEventSetType" => CGEventSetType as u64,
        "CGEventSourceCreate" => CGEventSourceCreate as u64,
        "CGEventSourceGetSourceStateID" => CGEventSourceGetSourceStateID as u64,
        "CGEventTapCreate" => CGEventTapCreate as u64,
        "CGEventTapEnable" => CGEventTapEnable as u64,
        "CGDisplayCreateImage" => CGDisplayCreateImage as u64,
        "CGDisplayCreateImageForRect" => CGDisplayCreateImageForRect as u64,
        "CGDisplayStreamCreate" => CGDisplayStreamCreate as u64,
        "CGDisplayStreamStart" => CGDisplayStreamStart as u64,
        "CGDisplayStreamStop" => CGDisplayStreamStop as u64,
        "CGDisplayStreamGetRunLoopSource" => CGDisplayStreamGetRunLoopSource as u64,
        "CGDisplayStreamUpdateGetRects" => CGDisplayStreamUpdateGetRects as u64,
        "CGDisplayCapture" => CGDisplayCapture as u64,
        "CGDisplaySetDisplayMode" => CGDisplaySetDisplayMode as u64,
        "CGDisplayRegisterReconfigurationCallback" => CGDisplayRegisterReconfigurationCallback as u64,
        "CGDisplayRemoveReconfigurationCallback" => CGDisplayRemoveReconfigurationCallback as u64,
        "CGAcquireDisplayFadeReservation" => CGAcquireDisplayFadeReservation as u64,
        "CGReleaseDisplayFadeReservation" => CGReleaseDisplayFadeReservation as u64,
        "CGDisplayFade" => CGDisplayFade as u64,
        "CGRestorePermanentDisplayConfiguration" => CGRestorePermanentDisplayConfiguration as u64,
        "CGBeginDisplayConfiguration" => CGBeginDisplayConfiguration as u64,
        "CGCompleteDisplayConfiguration" => CGCompleteDisplayConfiguration as u64,
        "CGConfigureDisplayMirrorOfDisplay" => CGConfigureDisplayMirrorOfDisplay as u64,
        "CGAssociateMouseAndMouseCursorPosition" => CGAssociateMouseAndMouseCursorPosition as u64,
        "CGWarpMouseCursorPosition" => CGWarpMouseCursorPosition as u64,
        "CGDirectDisplayCopyCurrentMetalDevice" => CGDirectDisplayCopyCurrentMetalDevice as u64,
        "CGDisplayCreateUUIDFromDisplayID" => CGDisplayCreateUUIDFromDisplayID as u64,
        "CGDisplayGetDisplayIDFromUUID" => CGDisplayGetDisplayIDFromUUID as u64,
        "CGRegionCreateWithRect" => CGRegionCreateWithRect as u64,
        "CGPDFDocumentCreateWithProvider" => CGPDFDocumentCreateWithProvider as u64,
        "CGPDFDocumentGetNumberOfPages" => CGPDFDocumentGetNumberOfPages as u64,
        "CGPDFDocumentGetPage" => CGPDFDocumentGetPage as u64,
        "CGPDFDocumentRelease" => CGPDFDocumentRelease as u64,
        "CGPDFPageGetBoxRect" => CGPDFPageGetBoxRect as u64,
        "CGPDFPageGetRotationAngle" => CGPDFPageGetRotationAngle as u64,
        "CGPDFContextCreate" => CGPDFContextCreate as u64,
        "CGPDFContextClose" => CGPDFContextClose as u64,
        "CGLChoosePixelFormat" => CGLChoosePixelFormat as u64,
        "CGLReleasePixelFormat" => CGLReleasePixelFormat as u64,
        "_CGSDefaultConnection" | "CGSDefaultConnection" | "CGSDefaultConnectionForThread" | "CGSMainConnectionID" => CGSMainConnectionID as u64,
        "CGSSetDenyWindowServerConnections" => CGSSetDenyWindowServerConnections as u64,
        "CGSSetWindowAlpha" => CGSSetWindowAlpha as u64,
        "CGSSetWindowBackgroundBlurRadius" => CGSSetWindowBackgroundBlurRadius as u64,
        "CGSSetWindowCaptureExcludeShape" => CGSSetWindowCaptureExcludeShape as u64,
        "CGSSetWindowTransform" => CGSSetWindowTransform as u64,
        "CGSSetWindowWarp" => CGSSetWindowWarp as u64,
        "kCGWindowBounds" => const_str_addr("kCGWindowBounds"),
        "kCGWindowIsOnscreen" => const_str_addr("kCGWindowIsOnscreen"),
        "kCGWindowLayer" => const_str_addr("kCGWindowLayer"),
        "kCGWindowName" => const_str_addr("kCGWindowName"),
        "kCGWindowNumber" => const_str_addr("kCGWindowNumber"),
        "kCGWindowOwnerName" => const_str_addr("kCGWindowOwnerName"),
        "kCGWindowOwnerPID" => const_str_addr("kCGWindowOwnerPID"),
        "kCGWindowAlpha" => const_str_addr("kCGWindowAlpha"),
        "kCGWindowSharingState" => const_str_addr("kCGWindowSharingState"),
        "kCGDisplayStreamColorSpace" => const_str_addr("kCGDisplayStreamColorSpace"),
        "kCGDisplayStreamDestinationRect" => const_str_addr("kCGDisplayStreamDestinationRect"),
        "kCGDisplayStreamMinimumFrameTime" => const_str_addr("kCGDisplayStreamMinimumFrameTime"),
        "kCGDisplayStreamPreserveAspectRatio" => const_str_addr("kCGDisplayStreamPreserveAspectRatio"),
        "kCGDisplayStreamShowCursor" => const_str_addr("kCGDisplayStreamShowCursor"),
        _ => return None,
    })
}

#[allow(dead_code)]
fn _k(s: &'static str) -> u64 {
    kstr(s)
}
