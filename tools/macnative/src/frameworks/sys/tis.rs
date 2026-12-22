//! Text Input Sources (Carbon HIToolbox TIS*), `UCKeyTranslate`, `LMGetKbdType` and the TSM
//! document-property calls, backed by the real keyboard configuration:
//! the session's layouts and the active one come from Hyprland (`devices` over its IPC socket),
//! then `XKB_DEFAULT_*`, then `/etc/default/keyboard`; every installed layout comes from xkb's
//! registry; layout data (`uchr`) is generated from xkbcommon keymaps; the physical keyboard type
//! is read from the kernel's input device list.

use super::cfx;
use super::json;
use super::xkb::{self, LayoutSpec};
use crate::cg_type_id;
use crate::frameworks::coregraphics::cg::obj as cgobj;
use crate::frameworks::corefoundation::cf::{self, bridge, CFTypeRef};
use crate::frameworks::services::constant_str;
use std::collections::HashMap;
use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

const SLOT_SOURCE: u16 = 256;

// ------------------------------------------------------------------ session keyboard configuration

#[derive(Clone, Debug, PartialEq)]
pub struct Session {
    pub layouts: Vec<LayoutSpec>,
    pub active: usize,
    pub model: String,
    pub options: String,
}

fn hypr_socket(name: &str) -> Option<std::path::PathBuf> {
    let sig = std::env::var("HYPRLAND_INSTANCE_SIGNATURE").ok()?;
    let rt = std::env::var("XDG_RUNTIME_DIR").ok()?;
    let p = std::path::Path::new(&rt).join("hypr").join(sig).join(name);
    p.exists().then_some(p)
}

/// One request/response over Hyprland's command socket.
pub fn hypr_request(cmd: &str) -> Option<String> {
    let mut s = UnixStream::connect(hypr_socket(".socket.sock")?).ok()?;
    s.set_read_timeout(Some(Duration::from_secs(2))).ok()?;
    s.set_write_timeout(Some(Duration::from_secs(2))).ok()?;
    s.write_all(cmd.as_bytes()).ok()?;
    s.shutdown(std::net::Shutdown::Write).ok()?;
    let mut out = String::new();
    s.read_to_string(&mut out).ok()?;
    Some(out)
}

fn split_list(s: &str) -> Vec<String> {
    s.split(',').map(|x| x.trim().to_string()).collect()
}

fn session_from_lists(layout: &str, variant: &str, options: &str, model: &str, active: usize) -> Session {
    let codes = split_list(layout);
    let variants = split_list(variant);
    let mut layouts = Vec::new();
    for (i, c) in codes.iter().enumerate() {
        if c.is_empty() {
            continue;
        }
        layouts.push(LayoutSpec::new(c, variants.get(i).map(String::as_str).unwrap_or("")));
    }
    if layouts.is_empty() {
        layouts.push(LayoutSpec::new("us", ""));
    }
    let active = active.min(layouts.len() - 1);
    Session { layouts, active, model: if model.is_empty() { "pc105".into() } else { model.into() }, options: options.into() }
}

fn from_hyprland() -> Option<Session> {
    let text = hypr_request("j/devices")?;
    let j = json::parse(&text)?;
    let kbs = j.get("keyboards")?.arr();
    let kb = kbs.iter().find(|k| k.get("main").and_then(|m| m.bool()) == Some(true)).or_else(|| kbs.first())?;
    let g = |k: &str| kb.get(k).and_then(|v| v.str()).unwrap_or("").to_string();
    let active = kb.get("active_layout_index").and_then(|v| v.num()).unwrap_or(0.0) as usize;
    Some(session_from_lists(&g("layout"), &g("variant"), &g("options"), &g("model"), active))
}

fn from_environment() -> Option<Session> {
    let layout = std::env::var("XKB_DEFAULT_LAYOUT").ok().filter(|s| !s.is_empty())?;
    Some(session_from_lists(
        &layout,
        &std::env::var("XKB_DEFAULT_VARIANT").unwrap_or_default(),
        &std::env::var("XKB_DEFAULT_OPTIONS").unwrap_or_default(),
        &std::env::var("XKB_DEFAULT_MODEL").unwrap_or_default(),
        0,
    ))
}

fn from_etc_default_keyboard() -> Option<Session> {
    let t = std::fs::read_to_string("/etc/default/keyboard").ok()?;
    let get = |k: &str| {
        t.lines().find_map(|l| l.trim().strip_prefix(&format!("{k}=")).map(|v| v.trim().trim_matches('"').to_string())).unwrap_or_default()
    };
    let layout = get("XKBLAYOUT");
    if layout.is_empty() {
        return None;
    }
    Some(session_from_lists(&layout, &get("XKBVARIANT"), &get("XKBOPTIONS"), &get("XKBMODEL"), 0))
}

/// The keyboard configuration right now (cached for a fraction of a second: apps ask per key).
pub fn session() -> Session {
    static CACHE: Mutex<Option<(Instant, Session)>> = Mutex::new(None);
    let mut g = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((t, s)) = g.as_ref() {
        if t.elapsed() < Duration::from_millis(250) {
            return s.clone();
        }
    }
    let s = from_hyprland().or_else(from_environment).or_else(from_etc_default_keyboard).unwrap_or_else(|| session_from_lists("us", "", "", "", 0));
    *g = Some((Instant::now(), s.clone()));
    s
}

// ------------------------------------------------------------------ physical keyboard type

/// Parse `/proc/bus/input/devices` text for the kinds of keys real keyboards have.
/// Returns (has ISO key, has JIS keys) for the first complete keyboard that has a physical path.
pub fn keyboard_traits(devices: &str) -> Option<(bool, bool)> {
    for block in devices.split("\n\n") {
        let mut phys_ok = false;
        let mut key_words: Vec<u64> = Vec::new();
        for line in block.lines() {
            if let Some(p) = line.strip_prefix("P: Phys=") {
                phys_ok = !p.trim().is_empty();
            }
            if let Some(k) = line.strip_prefix("B: KEY=") {
                key_words = k.split_whitespace().filter_map(|w| u64::from_str_radix(w, 16).ok()).collect();
            }
        }
        let bit = |n: usize| -> bool {
            let i = n / 64;
            key_words.len() > i && (key_words[key_words.len() - 1 - i] >> (n % 64)) & 1 == 1
        };
        // A, Z and Enter present: a full keyboard (not a power button or lid switch).
        if phys_ok && bit(30) && bit(44) && bit(28) && bit(57) {
            return Some((bit(86), bit(124) || bit(89)));
        }
    }
    None
}

/// Mac keyboard type: 40 ANSI, 41 ISO, 42 JIS, from the physical keyboard.
pub fn keyboard_type() -> u32 {
    static T: OnceLock<u32> = OnceLock::new();
    *T.get_or_init(|| {
        let text = std::fs::read_to_string("/proc/bus/input/devices").unwrap_or_default();
        match keyboard_traits(&text) {
            Some((_, true)) => 42,
            Some((true, false)) => 41,
            _ => 40,
        }
    })
}

// ------------------------------------------------------------------ input source objects

struct Source {
    spec: LayoutSpec,
    /// Property values handed out by TISGetInputSourceProperty stay alive with the source.
    props: Mutex<HashMap<String, CFTypeRef>>,
}
unsafe impl Send for Source {}
unsafe impl Sync for Source {}

fn source_id() -> u16 {
    cg_type_id!(SLOT_SOURCE, source_destroy, source_equal, source_hash, source_describe)
}
fn source_destroy(p: CFTypeRef) {
    if let Some(s) = cgobj::body::<Source>(p, source_id()) {
        for (_, v) in s.props.lock().unwrap_or_else(|e| e.into_inner()).drain() {
            cf::release(v);
        }
    }
    cgobj::free::<Source>(p);
}
fn source_equal(a: CFTypeRef, b: CFTypeRef) -> bool {
    match (cgobj::body::<Source>(a, source_id()), cgobj::body::<Source>(b, source_id())) {
        (Some(x), Some(y)) => x.spec == y.spec,
        _ => false,
    }
}
fn source_hash(p: CFTypeRef) -> u64 {
    cgobj::body::<Source>(p, source_id()).map(|s| s.spec.source_id().bytes().fold(5381u64, |h, b| h.wrapping_mul(33) ^ b as u64)).unwrap_or(0)
}
fn source_describe(p: CFTypeRef) -> String {
    cgobj::body::<Source>(p, source_id()).map(|s| format!("<TISInputSource {}>", s.spec.source_id())).unwrap_or_default()
}

fn make_source(spec: LayoutSpec) -> CFTypeRef {
    cgobj::adopt(source_id(), Source { spec, props: Mutex::new(HashMap::new()) })
}

fn uchr_cache() -> &'static Mutex<HashMap<(LayoutSpec, String), usize>> {
    static C: OnceLock<Mutex<HashMap<(LayoutSpec, String), usize>>> = OnceLock::new();
    C.get_or_init(|| Mutex::new(HashMap::new()))
}

fn is_enabled(spec: &LayoutSpec, s: &Session) -> bool {
    s.layouts.contains(spec)
}

fn property(src: &Source, key: &str) -> CFTypeRef {
    let mut g = src.props.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(v) = g.get(key) {
        return *v;
    }
    let sess = session();
    let info = xkb::layout_info(&src.spec);
    let v: CFTypeRef = match key {
        "TISPropertyInputSourceID" => cfx::s(&src.spec.source_id()),
        "TISPropertyBundleID" => cfx::s("com.apple.HIToolbox"),
        "TISPropertyLocalizedName" => cfx::s(&info.as_ref().map(|i| i.description.clone()).unwrap_or_else(|| src.spec.code.clone())),
        "TISPropertyInputSourceType" => cfx::s("TISTypeKeyboardLayout"),
        "TISPropertyInputSourceCategory" => cfx::s("TISCategoryKeyboardInputSource"),
        "TISPropertyInputSourceLanguages" => cfx::arr(info.as_ref().map(|i| i.languages.clone()).unwrap_or_default().iter().map(|l| cfx::s(l)).collect()),
        "TISPropertyInputSourceIsASCIICapable" => cfx::boolean(xkb::is_ascii_capable(&src.spec)),
        "TISPropertyInputSourceIsEnabled" => cfx::boolean(is_enabled(&src.spec, &sess)),
        "TISPropertyInputSourceIsSelected" => cfx::boolean(sess.layouts.get(sess.active) == Some(&src.spec)),
        "TISPropertyInputSourceIsEnableCapable" | "TISPropertyInputSourceIsSelectCapable" => cfx::boolean(true),
        "TISPropertyUnicodeKeyLayoutData" => {
            let ck = (src.spec.clone(), sess.options.clone());
            let mut c = uchr_cache().lock().unwrap_or_else(|e| e.into_inner());
            if let Some(d) = c.get(&ck) {
                cfx::retain(*d as CFTypeRef)
            } else {
                match xkb::build_uchr(&src.spec, &sess.model, &sess.options) {
                    Ok(bytes) => {
                        let d = cfx::data(&bytes);
                        c.insert(ck, cfx::retain(d) as usize);
                        d
                    }
                    Err(_) => return std::ptr::null(),
                }
            }
        }
        _ => return std::ptr::null(),
    };
    g.insert(key.to_string(), v);
    v
}

extern "C" fn tis_get_property(source: CFTypeRef, key: CFTypeRef) -> CFTypeRef {
    let Some(k) = cfx::text(key) else { return std::ptr::null() };
    match cgobj::body::<Source>(source, source_id()) {
        Some(s) => property(s, &k),
        None => std::ptr::null(),
    }
}

fn watcher_once() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let Some(path) = hypr_socket(".socket2.sock") else { return };
        std::thread::Builder::new()
            .name("obuntu-tis".into())
            .spawn(move || {
                let Ok(mut s) = UnixStream::connect(path) else { return };
                let mut buf = [0u8; 4096];
                let mut pending = String::new();
                loop {
                    match s.read(&mut buf) {
                        Ok(0) | Err(_) => return,
                        Ok(n) => pending.push_str(&String::from_utf8_lossy(&buf[..n])),
                    }
                    while let Some(i) = pending.find('\n') {
                        let line: String = pending.drain(..=i).collect();
                        if line.starts_with("activelayout>>") {
                            post_distributed("com.apple.Carbon.TISNotifySelectedKeyboardInputSourceChanged");
                        }
                    }
                }
            })
            .ok();
    });
}

/// Post a distributed notification through the CoreFoundation notification center.
fn post_distributed(name: &str) {
    crate::frameworks::tsd::ensure();
    let (Some(get), Some(post)) = (cf::resolve("_CFNotificationCenterGetDistributedCenter"), cf::resolve("_CFNotificationCenterPostNotification")) else { return };
    let get: extern "C" fn() -> CFTypeRef = unsafe { std::mem::transmute(get) };
    let post: extern "C" fn(CFTypeRef, CFTypeRef, *const u8, CFTypeRef, u8) = unsafe { std::mem::transmute(post) };
    let n = cfx::s(name);
    post(get(), n, std::ptr::null(), std::ptr::null(), 1);
    cfx::release(n);
}

fn current_spec() -> LayoutSpec {
    let s = session();
    s.layouts[s.active].clone()
}

extern "C" fn tis_copy_current() -> CFTypeRef {
    watcher_once();
    make_source(current_spec())
}

fn ascii_capable_spec() -> LayoutSpec {
    let s = session();
    let cur = s.layouts[s.active].clone();
    if xkb::is_ascii_capable(&cur) {
        return cur;
    }
    s.layouts.iter().find(|l| xkb::is_ascii_capable(l)).cloned().unwrap_or_else(|| LayoutSpec::new("us", ""))
}

extern "C" fn tis_copy_current_ascii() -> CFTypeRef {
    watcher_once();
    make_source(ascii_capable_spec())
}

extern "C" fn tis_create_ascii_list() -> CFTypeRef {
    let s = session();
    let items: Vec<CFTypeRef> = s.layouts.iter().filter(|l| xkb::is_ascii_capable(l)).map(|l| make_source(l.clone())).collect();
    cfx::arr(items)
}

/// TISCreateInputSourceList(properties, includeAllInstalled)
extern "C" fn tis_create_list(filter: CFTypeRef, include_all: u8) -> CFTypeRef {
    let s = session();
    let candidates: Vec<LayoutSpec> = if include_all != 0 { xkb::installed_layouts().iter().map(|l| l.spec.clone()).collect() } else { s.layouts.clone() };
    let pairs: Vec<(CFTypeRef, CFTypeRef)> = if filter.is_null() { Vec::new() } else { bridge::dict_pairs(filter) };
    let mut out = Vec::new();
    for spec in candidates {
        let src = make_source(spec);
        let body = cgobj::body::<Source>(src, source_id()).expect("source");
        let ok = pairs.iter().all(|(k, want)| {
            let Some(key) = cfx::text(*k) else { return false };
            let have = property(body, &key);
            if have.is_null() {
                return false;
            }
            if cf::type_id(*want) == cf::TYPE_ARRAY as usize {
                // A list in the filter matches when the source has any of those values.
                return bridge::arr_values(have).iter().any(|h| bridge::arr_values(*want).iter().any(|w| cf::equal(*h, *w)));
            }
            if cf::type_id(have) == cf::TYPE_ARRAY as usize {
                return bridge::arr_values(have).iter().any(|h| cf::equal(*h, *want));
            }
            cf::equal(have, *want)
        });
        if ok {
            out.push(src);
        } else {
            cf::release(src);
        }
    }
    cfx::arr(out)
}

extern "C" fn tis_copy_for_language(lang: CFTypeRef) -> CFTypeRef {
    let Some(l) = cfx::text(lang) else { return std::ptr::null() };
    let l = l.split(['-', '_']).next().unwrap_or("").to_ascii_lowercase();
    let s = session();
    let by_lang = |spec: &LayoutSpec| xkb::layout_info(spec).map(|i| i.languages.iter().any(|x| *x == l)).unwrap_or(false);
    if let Some(spec) = s.layouts.iter().find(|x| by_lang(x)) {
        return make_source(spec.clone());
    }
    match xkb::installed_layouts().iter().find(|i| i.spec.variant.is_empty() && i.languages.iter().any(|x| *x == l)) {
        Some(i) => make_source(i.spec.clone()),
        None => std::ptr::null(),
    }
}

const PARAM_ERR: i32 = -50;

fn set_layouts(layouts: &[LayoutSpec]) -> i32 {
    let codes: Vec<&str> = layouts.iter().map(|l| l.code.as_str()).collect();
    let vars: Vec<&str> = layouts.iter().map(|l| l.variant.as_str()).collect();
    let a = hypr_request(&format!("/keyword input:kb_layout {}", codes.join(",")));
    let b = hypr_request(&format!("/keyword input:kb_variant {}", vars.join(",")));
    match (a, b) {
        (Some(x), Some(y)) if x.trim() == "ok" && y.trim() == "ok" => 0,
        _ => PARAM_ERR,
    }
}

extern "C" fn tis_select(source: CFTypeRef) -> i32 {
    let Some(src) = cgobj::body::<Source>(source, source_id()) else { return PARAM_ERR };
    let s = session();
    let Some(idx) = s.layouts.iter().position(|l| *l == src.spec) else { return PARAM_ERR };
    match hypr_request(&format!("/switchxkblayout all {idx}")) {
        Some(r) if r.trim() == "ok" => 0,
        _ => PARAM_ERR,
    }
}

extern "C" fn tis_enable(source: CFTypeRef) -> i32 {
    let Some(src) = cgobj::body::<Source>(source, source_id()) else { return PARAM_ERR };
    let s = session();
    if s.layouts.contains(&src.spec) {
        return 0;
    }
    let mut next = s.layouts.clone();
    next.push(src.spec.clone());
    set_layouts(&next)
}

extern "C" fn tis_disable(source: CFTypeRef) -> i32 {
    let Some(src) = cgobj::body::<Source>(source, source_id()) else { return PARAM_ERR };
    let s = session();
    if !s.layouts.contains(&src.spec) {
        return 0;
    }
    if s.layouts.len() == 1 {
        return PARAM_ERR; // the last keyboard layout cannot be disabled
    }
    let next: Vec<LayoutSpec> = s.layouts.iter().filter(|l| **l != src.spec).cloned().collect();
    set_layouts(&next)
}

// ------------------------------------------------------------------ UCKeyTranslate, keyboard type

/// Length of a `uchr` blob, from its own offsets (UCKeyTranslate only gets a pointer).
unsafe fn uchr_len(p: *const u8) -> usize {
    let r16 = |at: usize| u16::from_be_bytes(unsafe { [*p.add(at), *p.add(at + 1)] }) as usize;
    let r32 = |at: usize| u32::from_be_bytes(unsafe { [*p.add(at), *p.add(at + 1), *p.add(at + 2), *p.add(at + 3)] }) as usize;
    let count = r32(8);
    let mut end = 12 + count * 28;
    for i in 0..count.min(64) {
        let h = 12 + i * 28;
        let (mods, tbl, rec, term, seq) = (r32(h + 8), r32(h + 12), r32(h + 16), r32(h + 20), r32(h + 24));
        if mods != 0 {
            end = end.max(mods + 8 + r32(mods + 4));
        }
        let (tsize, tcount) = (r16(tbl + 2), r32(tbl + 4));
        end = end.max(tbl + 8 + tcount * 4);
        for t in 0..tcount.min(256) {
            end = end.max(r32(tbl + 8 + t * 4) + tsize * 2);
        }
        if rec != 0 {
            let n = r16(rec + 2);
            end = end.max(rec + 4 + n * 4);
            for r in 0..n {
                let ro = r32(rec + 4 + r * 4);
                let (cnt, fmt) = (r16(ro + 4), r16(ro + 6));
                end = end.max(ro + 8 + cnt * if fmt == 1 { 4 } else { 8 });
            }
        }
        if term != 0 {
            end = end.max(term + 4 + r16(term + 2) * 2);
        }
        if seq != 0 {
            let n = r16(seq + 2);
            end = end.max(seq + r16(seq + 4 + n * 2));
        }
    }
    end
}

/// UCKeyTranslate(keyLayoutPtr, virtualKeyCode, keyAction, modifierKeyState, keyboardType,
///                keyTranslateOptions, deadKeyState, maxStringLength, actualStringLength, unicodeString)
extern "C" fn uc_key_translate(layout: *const u8, key: u16, action: u16, mods: u32, kbtype: u32, options: u32, dead: *mut u32, max_len: usize, actual: *mut usize, out: *mut u16) -> i32 {
    if layout.is_null() || actual.is_null() || out.is_null() {
        return PARAM_ERR;
    }
    let blob = unsafe { std::slice::from_raw_parts(layout, uchr_len(layout)) };
    let mut state = if dead.is_null() { 0 } else { unsafe { *dead } };
    match xkb::translate(blob, key, action as u32, mods, kbtype, options, &mut state, max_len) {
        Ok(text) => {
            for (i, c) in text.iter().enumerate() {
                unsafe { *out.add(i) = *c };
            }
            unsafe { *actual = text.len() };
            if !dead.is_null() {
                unsafe { *dead = state };
            }
            0
        }
        Err(e) => {
            unsafe { *actual = 0 };
            e
        }
    }
}

extern "C" fn lm_get_kbd_type() -> u8 {
    keyboard_type() as u8
}

/// KBGetLayoutType(SInt16 inKeyboardType) -> OSType ('ANSI', 'ISO ', 'JIS ')
extern "C" fn kb_get_layout_type(kbd_type: i16) -> u32 {
    let t = if kbd_type <= 0 { keyboard_type() } else { kbd_type as u32 };
    match t {
        42 | 16 | 17 | 22 | 25 | 26 | 35 | 38 => u32::from_be_bytes(*b"JIS "),
        41 | 13 | 15 | 21 | 24 | 28 | 31 | 34 | 37 => u32::from_be_bytes(*b"ISO "),
        _ => u32::from_be_bytes(*b"ANSI"),
    }
}

// TSM document properties: a table of (document, tag) -> bytes.
fn tsm_props() -> &'static Mutex<HashMap<(usize, u32), Vec<u8>>> {
    static P: OnceLock<Mutex<HashMap<(usize, u32), Vec<u8>>>> = OnceLock::new();
    P.get_or_init(|| Mutex::new(HashMap::new()))
}
const TSM_DOC_PROPERTY_NOT_FOUND: i32 = -8944;
const TSM_DOC_PROPERTY_BUFFER_TOO_SMALL: i32 = -8943;

extern "C" fn tsm_set_document_property(doc: usize, tag: u32, size: usize, data: *const u8) -> i32 {
    if data.is_null() && size > 0 {
        return PARAM_ERR;
    }
    let v = if size == 0 { Vec::new() } else { unsafe { std::slice::from_raw_parts(data, size) }.to_vec() };
    tsm_props().lock().unwrap_or_else(|e| e.into_inner()).insert((doc, tag), v);
    0
}
extern "C" fn tsm_remove_document_property(doc: usize, tag: u32) -> i32 {
    match tsm_props().lock().unwrap_or_else(|e| e.into_inner()).remove(&(doc, tag)) {
        Some(_) => 0,
        None => TSM_DOC_PROPERTY_NOT_FOUND,
    }
}
extern "C" fn tsm_get_document_property(doc: usize, tag: u32, buf_size: usize, actual: *mut usize, buf: *mut u8) -> i32 {
    let g = tsm_props().lock().unwrap_or_else(|e| e.into_inner());
    let Some(v) = g.get(&(doc, tag)) else { return TSM_DOC_PROPERTY_NOT_FOUND };
    if !actual.is_null() {
        unsafe { *actual = v.len() };
    }
    if v.len() > buf_size {
        return TSM_DOC_PROPERTY_BUFFER_TOO_SMALL;
    }
    if !buf.is_null() {
        unsafe { std::ptr::copy_nonoverlapping(v.as_ptr(), buf, v.len()) };
    }
    0
}

pub fn resolve(name: &str) -> Option<u64> {
    let n = name.strip_prefix('_').unwrap_or(name);
    // Constants (address of a cell holding the CFString).
    let konst = match n {
        "kTISPropertyInputSourceID" => "TISPropertyInputSourceID",
        "kTISPropertyBundleID" => "TISPropertyBundleID",
        "kTISPropertyLocalizedName" => "TISPropertyLocalizedName",
        "kTISPropertyInputSourceType" => "TISPropertyInputSourceType",
        "kTISPropertyInputSourceCategory" => "TISPropertyInputSourceCategory",
        "kTISPropertyInputSourceLanguages" => "TISPropertyInputSourceLanguages",
        "kTISPropertyInputSourceIsASCIICapable" => "TISPropertyInputSourceIsASCIICapable",
        "kTISPropertyInputSourceIsEnabled" => "TISPropertyInputSourceIsEnabled",
        "kTISPropertyInputSourceIsSelected" => "TISPropertyInputSourceIsSelected",
        "kTISPropertyInputSourceIsEnableCapable" => "TISPropertyInputSourceIsEnableCapable",
        "kTISPropertyInputSourceIsSelectCapable" => "TISPropertyInputSourceIsSelectCapable",
        "kTISPropertyUnicodeKeyLayoutData" => "TISPropertyUnicodeKeyLayoutData",
        "kTISTypeKeyboardLayout" => "TISTypeKeyboardLayout",
        "kTISCategoryKeyboardInputSource" => "TISCategoryKeyboardInputSource",
        "kTISNotifySelectedKeyboardInputSourceChanged" => "com.apple.Carbon.TISNotifySelectedKeyboardInputSourceChanged",
        "kTISNotifyEnabledKeyboardInputSourcesChanged" => "com.apple.Carbon.TISNotifyEnabledKeyboardInputSourcesChanged",
        _ => "",
    };
    if !konst.is_empty() {
        return Some(constant_str(konst));
    }
    let p: *const () = match n {
        "TISCopyCurrentKeyboardInputSource" | "TISCopyCurrentKeyboardLayoutInputSource" => tis_copy_current as *const (),
        "TISCopyCurrentASCIICapableKeyboardLayoutInputSource" | "TISCopyCurrentASCIICapableKeyboardInputSource" => tis_copy_current_ascii as *const (),
        "TISCreateASCIICapableInputSourceList" => tis_create_ascii_list as *const (),
        "TISCreateInputSourceList" => tis_create_list as *const (),
        "TISCopyInputSourceForLanguage" => tis_copy_for_language as *const (),
        "TISGetInputSourceProperty" => tis_get_property as *const (),
        "TISSelectInputSource" => tis_select as *const (),
        "TISEnableInputSource" => tis_enable as *const (),
        "TISDisableInputSource" => tis_disable as *const (),
        "UCKeyTranslate" => uc_key_translate as *const (),
        "LMGetKbdType" | "LMGetKbdLast" => lm_get_kbd_type as *const (),
        "KBGetLayoutType" => kb_get_layout_type as *const (),
        "TSMSetDocumentProperty" => tsm_set_document_property as *const (),
        "TSMRemoveDocumentProperty" => tsm_remove_document_property as *const (),
        "TSMGetDocumentProperty" => tsm_get_document_property as *const (),
        _ => return None,
    };
    Some(p as u64)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn call_translate(layout: CFTypeRef, key: u16, mods: u32, dead: &mut u32) -> String {
        let data = bridge::data_ptr(layout);
        let mut out = [0u16; 8];
        let mut n = 0usize;
        let rc = uc_key_translate(data, key, 0, mods, keyboard_type(), 0, dead, 8, &mut n, out.as_mut_ptr());
        assert_eq!(rc, 0);
        String::from_utf16_lossy(&out[..n])
    }

    #[test]
    fn session_comes_from_a_real_source_and_has_a_current_layout() {
        let s = session();
        assert!(!s.layouts.is_empty());
        assert!(s.active < s.layouts.len());
        // Parsing a Hyprland-style device list.
        let ses = session_from_lists("us,de", ",nodeadkeys", "grp:alt_shift_toggle", "", 1);
        assert_eq!(ses.layouts, vec![LayoutSpec::new("us", ""), LayoutSpec::new("de", "nodeadkeys")]);
        assert_eq!(ses.active, 1);
        assert_eq!(ses.model, "pc105");
    }

    #[test]
    fn current_source_has_id_languages_ascii_flag_and_layout_data() {
        let src = tis_copy_current();
        assert!(!src.is_null());
        let key = |k: &str| {
            let ks = cfx::s(k);
            let v = tis_get_property(src, ks);
            cfx::release(ks);
            v
        };
        let id = cfx::text(key("TISPropertyInputSourceID")).expect("id");
        assert!(id.starts_with("com.apple.keylayout."), "{id}");
        assert_eq!(cfx::text(key("TISPropertyInputSourceType")).as_deref(), Some("TISTypeKeyboardLayout"));
        assert!(!key("TISPropertyInputSourceLanguages").is_null());
        assert!(bridge::bool_of(key("TISPropertyInputSourceIsEnabled")));
        assert!(bridge::bool_of(key("TISPropertyInputSourceIsSelected")));
        let data = key("TISPropertyUnicodeKeyLayoutData");
        assert!(!data.is_null());
        assert!(bridge::data_len(data) > 200);
        // The layout data answers UCKeyTranslate: the A key types a letter, shifted capital.
        let mut dead = 0;
        let lower = call_translate(data, 0, 0, &mut dead);
        let upper = call_translate(data, 0, 0x02, &mut dead);
        assert_eq!(lower.to_uppercase(), upper);
        assert_eq!(upper.chars().count(), 1);
        cf::release(src);
    }

    #[test]
    fn list_filters_by_properties_and_can_cover_every_installed_layout() {
        let all_key = cfx::s("TISPropertyInputSourceID");
        let want = cfx::s("com.apple.keylayout.DE");
        let filter = cfx::dict(vec![(all_key, want)]);
        let list = tis_create_list(filter, 1);
        let items = bridge::arr_values(list);
        assert_eq!(items.len(), 1);
        let lang_key = cfx::s("TISPropertyInputSourceLanguages");
        let id = tis_get_property(items[0], lang_key);
        cfx::release(lang_key);
        assert!(cfx::text(bridge::arr_values(id)[0]).as_deref() == Some("de"));
        cf::release(list);
        cf::release(filter);
        let everything = tis_create_list(std::ptr::null(), 1);
        assert!(bridge::arr_count(everything) > 100);
        cf::release(everything);
        let ascii = tis_create_ascii_list();
        assert!(bridge::arr_count(ascii) >= 1);
        cf::release(ascii);
    }

    /// A `/proc/bus/input/devices` block for a keyboard with the given key codes.
    fn proc_block(phys: &str, keys: &[usize]) -> String {
        let mut words = [0u64; 12];
        for k in keys {
            words[k / 64] |= 1 << (k % 64);
        }
        let hex: Vec<String> = words.iter().rev().skip_while(|w| **w == 0).map(|w| format!("{w:x}")).collect();
        format!("I: Bus=0011\nN: Name=\"kbd\"\nP: Phys={phys}\nH: Handlers=sysrq kbd event3\nB: EV=120013\nB: KEY={}\n", hex.join(" "))
    }

    #[test]
    fn keyboard_type_is_read_from_the_kernel_input_list() {
        let base: Vec<usize> = vec![28, 30, 44, 57];
        let ansi = proc_block("usb-0000:00:14.0-1/input0", &base);
        assert_eq!(keyboard_traits(&ansi), Some((false, false)));
        let iso = proc_block("isa0060/serio0/input0", &[base.clone(), vec![86]].concat());
        assert_eq!(keyboard_traits(&iso), Some((true, false)));
        let jis = proc_block("usb-1/input0", &[base.clone(), vec![86, 124, 89]].concat());
        assert_eq!(keyboard_traits(&jis), Some((true, true)));
        // A virtual device (no physical path) and a power button are not keyboards.
        let virtual_dev = proc_block("", &base);
        let button = proc_block("PNP0C0C/button/input0", &[116]);
        assert_eq!(keyboard_traits(&format!("{virtual_dev}\n{button}")), None);
        // The first real keyboard wins even when a virtual one comes first.
        assert_eq!(keyboard_traits(&format!("{virtual_dev}\n{iso}")), Some((true, false)));
        assert!(matches!(keyboard_type(), 40 | 41 | 42));
    }

    #[test]
    fn tsm_document_properties_store_and_report_errors() {
        let data = [1u8, 2, 3];
        assert_eq!(tsm_set_document_property(7, 0x74657374, 3, data.as_ptr()), 0);
        let mut buf = [0u8; 8];
        let mut n = 0usize;
        assert_eq!(tsm_get_document_property(7, 0x74657374, 8, &mut n, buf.as_mut_ptr()), 0);
        assert_eq!((n, &buf[..3]), (3, &data[..]));
        assert_eq!(tsm_get_document_property(7, 0x74657374, 2, &mut n, buf.as_mut_ptr()), TSM_DOC_PROPERTY_BUFFER_TOO_SMALL);
        assert_eq!(tsm_remove_document_property(7, 0x74657374), 0);
        assert_eq!(tsm_remove_document_property(7, 0x74657374), TSM_DOC_PROPERTY_NOT_FOUND);
    }

    #[test]
    fn selecting_a_layout_that_is_not_enabled_is_refused_without_touching_the_session() {
        let spec = LayoutSpec::new("zz-not-a-layout", "");
        assert!(!is_enabled(&spec, &session()));
        let src = make_source(spec);
        assert_eq!(tis_select(src), PARAM_ERR);
        cf::release(src);
    }
}
