//! Window backend switch.
//!
//! Real Wayland only when `WAYLAND_DISPLAY` is set and `OBUNTU_MAC_OFFSCREEN` is not
//! `1` (and the compositor connection works). Otherwise windows live in memory:
//! `OBUNTU_MAC_DUMP_WINDOWS=<dir>` writes each window as PNG when it is first
//! drawn and again when the process exits.

use super::support::*;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, AtomicU8, Ordering};
use std::sync::Mutex;

#[derive(Clone, Debug, Default)]
pub struct SurfaceInfo {
    pub title: String,
    pub app_id: String,
    pub width: i32,
    pub height: i32,
    pub min: (i32, i32),
    pub max: (i32, i32),
    pub resizable: bool,
    pub decorated: bool,
    pub popup: bool,
    pub parent_surface: u64,
    pub x: f64,
    pub y: f64,
    pub fullscreen: bool,
    pub maximized: bool,
    pub number: i64,
}

/// 0 = undecided, 1 = off-screen, 2 = Wayland.
static MODE: AtomicU8 = AtomicU8::new(0);
static NEXT_ID: AtomicU64 = AtomicU64::new(1);

struct Off {
    win: u64,
    info: SurfaceInfo,
    px: Vec<u8>,
    pw: i32,
    ph: i32,
    dumped: bool,
}
static OFF: Mutex<Option<HashMap<u64, Off>>> = Mutex::new(None);

pub fn offscreen_requested() -> bool {
    std::env::var("OBUNTU_MAC_OFFSCREEN").map(|v| v == "1").unwrap_or(false)
}

pub fn is_wayland() -> bool {
    MODE.load(Ordering::SeqCst) == 2
}

fn wayland_wanted() -> bool {
    // Unit tests never open windows on the desktop.
    if cfg!(test) {
        return false;
    }
    !offscreen_requested() && std::env::var_os("WAYLAND_DISPLAY").map(|v| !v.is_empty()).unwrap_or(false)
}

/// Decide the backend (first window or app launch).
pub fn init() {
    if MODE.load(Ordering::SeqCst) != 0 {
        return;
    }
    let m = if wayland_wanted() && super::wayland::connect() { 2 } else { 1 };
    if MODE.compare_exchange(0, m, Ordering::SeqCst, Ordering::SeqCst).is_ok() && m == 1 {
        install_exit_dump();
    }
    if m == 2 {
        install_exit_dump();
    }
}

pub fn is_real() -> bool {
    init();
    MODE.load(Ordering::SeqCst) == 2
}

pub fn attach_to_run_loop(rl: u64, common: u64) {
    if is_real() {
        super::wayland::attach(rl, common);
    }
}

pub fn create(win: u64, info: &SurfaceInfo) -> u64 {
    init();
    if MODE.load(Ordering::SeqCst) == 2 {
        let id = super::wayland::create_toplevel(win, info);
        if id != 0 {
            return id;
        }
    }
    let id = NEXT_ID.fetch_add(1, Ordering::SeqCst) | (1 << 40);
    OFF.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(HashMap::new).insert(id, Off { win, info: info.clone(), px: Vec::new(), pw: 0, ph: 0, dumped: false });
    id
}

fn is_off(id: u64) -> bool {
    id & (1 << 40) != 0
}

pub fn update(id: u64, info: &SurfaceInfo) {
    if id == 0 {
        return;
    }
    if is_off(id) {
        if let Some(o) = OFF.lock().unwrap_or_else(|e| e.into_inner()).as_mut().and_then(|m| m.get_mut(&id)) {
            o.info = info.clone();
        }
        return;
    }
    super::wayland::update(id, info);
}

pub fn destroy(id: u64) {
    if id == 0 {
        return;
    }
    if is_off(id) {
        let o = OFF.lock().unwrap_or_else(|e| e.into_inner()).as_mut().and_then(|m| m.remove(&id));
        if let Some(o) = o {
            dump_frame(&o, "closed");
        }
        return;
    }
    super::wayland::destroy(id);
}

pub fn defer_if_busy(id: u64) -> bool {
    if id == 0 || is_off(id) {
        return false;
    }
    super::wayland::defer_if_busy(id)
}

/// `px` is RGBA premultiplied, row 0 at the top. `damage` is in buffer pixels.
pub fn present(id: u64, px: &[u8], pw: i32, ph: i32, scale: f64, damage: (i32, i32, i32, i32), first: bool) {
    if id == 0 {
        return;
    }
    if is_off(id) {
        let mut g = OFF.lock().unwrap_or_else(|e| e.into_inner());
        let Some(o) = g.as_mut().and_then(|m| m.get_mut(&id)) else { return };
        o.px = px.to_vec();
        o.pw = pw;
        o.ph = ph;
        if !o.dumped && dump_dir().is_some() {
            o.dumped = true;
            dump_frame(o, "first");
        } else if dump_dir().is_some() {
            dump_frame(o, "latest");
        }
        let _ = (scale, damage, first);
        return;
    }
    super::wayland::present(id, px, pw, ph, scale, damage);
}

pub fn surface_scale(id: u64) -> Option<f64> {
    if id == 0 || is_off(id) {
        return None;
    }
    super::wayland::surface_scale(id)
}

pub fn activate(id: u64) {
    if id != 0 && !is_off(id) {
        super::wayland::activate(id);
    }
}
pub fn minimize(id: u64) {
    if id != 0 && !is_off(id) {
        super::wayland::minimize(id);
    }
}
pub fn set_maximized(id: u64, on: bool) {
    if id != 0 && !is_off(id) {
        super::wayland::set_maximized(id, on);
    }
}
pub fn set_fullscreen(id: u64, on: bool) {
    if id != 0 && !is_off(id) {
        super::wayland::set_fullscreen(id, on);
    }
}
pub fn begin_move(id: u64) {
    if id != 0 && !is_off(id) {
        super::wayland::begin_move(id);
    }
}
pub fn request_attention() {}

/// Flush pending Wayland requests (before the run loop sleeps).
pub fn flush() {
    if MODE.load(Ordering::SeqCst) == 2 {
        super::wayland::flush();
    }
}
/// Read and dispatch Wayland events that are already available (non-blocking).
pub fn dispatch_pending() {
    if MODE.load(Ordering::SeqCst) == 2 {
        super::wayland::dispatch_nonblocking();
    }
}

/// Pointer shape by CSS-ish name (wp_cursor_shape names).
pub fn set_cursor(shape: &str) {
    if MODE.load(Ordering::SeqCst) == 2 {
        super::wayland::set_cursor(shape);
    }
}

/// Text/data on the system clipboard (Wayland data device, with `wl-copy`/`wl-paste`
/// data-control fallback for helper processes that do not hold Wayland keyboard focus,
/// such as Chromium/WebView2 browser subprocesses).
pub fn clipboard_offer(mimes: &[String], data: std::sync::Arc<dyn Fn(&str) -> Option<Vec<u8>> + Send + Sync>) -> bool {
    if MODE.load(Ordering::SeqCst) == 2 && super::wayland::set_selection(mimes, data.clone()) {
        return true;
    }
    if !wayland_wanted() {
        return false;
    }
    // Pick the primary MIME type (prefer UTF-8 text, then HTML, then PNG, then first available)
    // and publish via `wl-copy` so other Wayland apps and peer processes can paste it.
    let best = mimes
        .iter()
        .find(|m| m.as_str() == "text/plain;charset=utf-8")
        .or_else(|| mimes.iter().find(|m| m.as_str() == "text/plain"))
        .or_else(|| mimes.iter().find(|m| m.as_str() == "image/png"))
        .or_else(|| mimes.first());
    let Some(mime) = best else { return false };
    let Some(bytes) = data(mime) else { return false };
    use std::io::Write;
    use std::process::{Command, Stdio};
    let Ok(mut child) = Command::new("wl-copy")
        .arg("--type")
        .arg(mime)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    else {
        return false;
    };
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(&bytes);
    }
    child.wait().map(|s| s.success()).unwrap_or(false)
}
pub fn clipboard_types() -> Option<Vec<String>> {
    if MODE.load(Ordering::SeqCst) == 2 {
        if let Some(t) = super::wayland::selection_types() {
            if !t.is_empty() {
                return Some(t);
            }
        }
    }
    if !wayland_wanted() {
        return None;
    }
    let out = std::process::Command::new("wl-paste")
        .arg("--list-types")
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let types: Vec<String> = String::from_utf8_lossy(&out.stdout)
        .lines()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from)
        .collect();
    if types.is_empty() { None } else { Some(types) }
}
pub fn clipboard_read(mime: &str) -> Option<Vec<u8>> {
    if MODE.load(Ordering::SeqCst) == 2 {
        if let Some(bytes) = super::wayland::selection_read(mime) {
            return Some(bytes);
        }
    }
    if !wayland_wanted() {
        return None;
    }
    let out = std::process::Command::new("wl-paste")
        .args(["--no-newline", "--type", mime])
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output()
        .ok()?;
    if out.status.success() { Some(out.stdout) } else { None }
}

// ---------------------------------------------------------------------------
// Dumps

fn dump_dir() -> Option<String> {
    std::env::var("OBUNTU_MAC_DUMP_WINDOWS").ok().filter(|s| !s.is_empty())
}

fn sanitize(s: &str) -> String {
    let t: String = s.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).collect();
    t.chars().take(40).collect()
}

fn dump_frame(o: &Off, tag: &str) {
    let Some(dir) = dump_dir() else { return };
    if o.pw <= 0 || o.ph <= 0 || o.px.is_empty() {
        return;
    }
    let _ = std::fs::create_dir_all(&dir);
    let name = format!("{}/{}-window{}-{}-{}.png", dir, std::process::id(), o.info.number, sanitize(&o.info.title), tag);
    let png = encode_png(&unpremultiply(&o.px), o.pw as u32, o.ph as u32);
    if std::fs::write(&name, png).is_ok() && debug() {
        eprintln!("obuntu-mac: AppKit: wrote {name}");
    }
    let _ = o.win;
}

/// Dump every live window now (also used at exit).
pub fn dump_all(tag: &str) {
    let g = OFF.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(m) = g.as_ref() {
        for o in m.values() {
            dump_frame(o, tag);
        }
    }
}

extern "C" fn at_exit() {
    dump_all("exit");
}

fn install_exit_dump() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        extern "C" {
            fn atexit(f: extern "C" fn()) -> i32;
        }
        unsafe { atexit(at_exit) };
    });
}

/// Last presented frame of an off-screen surface (RGBA premultiplied).
pub fn offscreen_frame(id: u64) -> Option<(Vec<u8>, i32, i32)> {
    OFF.lock().unwrap_or_else(|e| e.into_inner()).as_ref().and_then(|m| m.get(&id)).map(|o| (o.px.clone(), o.pw, o.ph))
}
pub fn offscreen_info(id: u64) -> Option<SurfaceInfo> {
    OFF.lock().unwrap_or_else(|e| e.into_inner()).as_ref().and_then(|m| m.get(&id)).map(|o| o.info.clone())
}

fn unpremultiply(px: &[u8]) -> Vec<u8> {
    let mut out = px.to_vec();
    for p in out.chunks_exact_mut(4) {
        let a = p[3] as u32;
        if a != 0 && a != 255 {
            for c in 0..3 {
                p[c] = ((p[c] as u32 * 255 + a / 2) / a).min(255) as u8;
            }
        }
    }
    out
}

/// Minimal PNG writer (RGBA8, stored deflate blocks).
pub fn encode_png(rgba: &[u8], w: u32, h: u32) -> Vec<u8> {
    fn crc32(data: &[u8]) -> u32 {
        static TABLE: std::sync::OnceLock<[u32; 256]> = std::sync::OnceLock::new();
        let t = TABLE.get_or_init(|| {
            let mut t = [0u32; 256];
            for (n, e) in t.iter_mut().enumerate() {
                let mut c = n as u32;
                for _ in 0..8 {
                    c = if c & 1 != 0 { 0xedb8_8320 ^ (c >> 1) } else { c >> 1 };
                }
                *e = c;
            }
            t
        });
        let mut c = 0xffff_ffffu32;
        for b in data {
            c = t[((c ^ *b as u32) & 0xff) as usize] ^ (c >> 8);
        }
        c ^ 0xffff_ffff
    }
    fn chunk(out: &mut Vec<u8>, ty: &[u8], data: &[u8]) {
        out.extend_from_slice(&(data.len() as u32).to_be_bytes());
        let mut c = ty.to_vec();
        c.extend_from_slice(data);
        out.extend_from_slice(&c);
        out.extend_from_slice(&crc32(&c).to_be_bytes());
    }
    let mut raw = Vec::with_capacity((w as usize * 4 + 1) * h as usize);
    for y in 0..h as usize {
        raw.push(0);
        raw.extend_from_slice(&rgba[y * w as usize * 4..(y + 1) * w as usize * 4]);
    }
    let mut z = vec![0x78, 0x01];
    let mut a: u32 = 1;
    let mut b: u32 = 0;
    for byte in &raw {
        a = (a + *byte as u32) % 65521;
        b = (b + a) % 65521;
    }
    let mut i = 0;
    while i < raw.len() || raw.is_empty() {
        let n = (raw.len() - i).min(65535);
        let last = i + n >= raw.len();
        z.push(u8::from(last));
        z.extend_from_slice(&(n as u16).to_le_bytes());
        z.extend_from_slice(&(!(n as u16)).to_le_bytes());
        z.extend_from_slice(&raw[i..i + n]);
        i += n;
        if raw.is_empty() {
            break;
        }
    }
    z.extend_from_slice(&((b << 16) | a).to_be_bytes());
    let mut out = vec![0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];
    let mut ihdr = Vec::new();
    ihdr.extend_from_slice(&w.to_be_bytes());
    ihdr.extend_from_slice(&h.to_be_bytes());
    ihdr.extend_from_slice(&[8, 6, 0, 0, 0]);
    chunk(&mut out, b"IHDR", &ihdr);
    chunk(&mut out, b"IDAT", &z);
    chunk(&mut out, b"IEND", &[]);
    out
}
