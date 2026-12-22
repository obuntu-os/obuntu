//! Keyboard layouts from xkbcommon: the installed layout registry, per-layout Apple `uchr`
//! key layout data generated from the real xkb keymap (all modifier tables, dead keys and
//! compositions from the Compose tables), and a `uchr` interpreter for `UCKeyTranslate`.

use super::dl::{cs, cstr};
use std::collections::HashMap;
use std::ffi::{c_char, c_int, c_void};
use std::sync::{Mutex, OnceLock};

#[repr(C)]
pub struct RuleNames {
    pub rules: *const c_char,
    pub model: *const c_char,
    pub layout: *const c_char,
    pub variant: *const c_char,
    pub options: *const c_char,
}

dyn_lib! { Xkb, ["libxkbcommon.so.0", "libxkbcommon.so"], {
    fn xkb_context_new(c_int) -> *mut c_void;
    fn xkb_keymap_new_from_names(*mut c_void, *const RuleNames, c_int) -> *mut c_void;
    fn xkb_keymap_unref(*mut c_void);
    fn xkb_keymap_mod_get_index(*mut c_void, *const c_char) -> u32;
    fn xkb_keymap_layout_get_name(*mut c_void, u32) -> *const c_char;
    fn xkb_state_new(*mut c_void) -> *mut c_void;
    fn xkb_state_unref(*mut c_void);
    fn xkb_state_update_mask(*mut c_void, u32, u32, u32, u32, u32, u32) -> c_int;
    fn xkb_state_key_get_syms(*mut c_void, u32, *mut *const u32) -> c_int;
    fn xkb_state_key_get_utf32(*mut c_void, u32) -> u32;
    fn xkb_keysym_to_utf32(u32) -> u32;
    fn xkb_compose_table_new_from_locale(*mut c_void, *const c_char, c_int) -> *mut c_void;
    fn xkb_compose_table_unref(*mut c_void);
    fn xkb_compose_state_new(*mut c_void, c_int) -> *mut c_void;
    fn xkb_compose_state_unref(*mut c_void);
    fn xkb_compose_state_feed(*mut c_void, u32) -> c_int;
    fn xkb_compose_state_reset(*mut c_void);
    fn xkb_compose_state_get_status(*mut c_void) -> c_int;
    fn xkb_compose_state_get_utf8(*mut c_void, *mut c_char, usize) -> c_int;
} }

// ------------------------------------------------------------------ registry (evdev.lst / evdev.xml)

/// One installed keyboard layout (a layout code with an optional variant).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct LayoutSpec {
    pub code: String,
    pub variant: String,
}

impl LayoutSpec {
    pub fn new(code: &str, variant: &str) -> Self {
        LayoutSpec { code: code.to_string(), variant: variant.to_string() }
    }
    /// `com.apple.keylayout.<CODE>[-<variant>]`
    pub fn source_id(&self) -> String {
        if self.variant.is_empty() {
            format!("com.apple.keylayout.{}", self.code.to_ascii_uppercase())
        } else {
            format!("com.apple.keylayout.{}-{}", self.code.to_ascii_uppercase(), self.variant)
        }
    }
    pub fn from_source_id(id: &str) -> Option<LayoutSpec> {
        let rest = id.strip_prefix("com.apple.keylayout.")?;
        let (code, variant) = rest.split_once('-').unwrap_or((rest, ""));
        Some(LayoutSpec::new(&code.to_ascii_lowercase(), variant))
    }
}

#[derive(Clone, Debug)]
pub struct LayoutInfo {
    pub spec: LayoutSpec,
    pub description: String,
    /// ISO 639-1 (or -2 when there is no two-letter code) language codes.
    pub languages: Vec<String>,
}

fn iso639_1(code3: &str) -> String {
    const MAP: &[(&str, &str)] = &[
        ("eng", "en"), ("deu", "de"), ("ger", "de"), ("fra", "fr"), ("fre", "fr"), ("spa", "es"), ("ita", "it"), ("por", "pt"),
        ("rus", "ru"), ("jpn", "ja"), ("zho", "zh"), ("chi", "zh"), ("kor", "ko"), ("ara", "ar"), ("heb", "he"), ("ell", "el"),
        ("gre", "el"), ("tur", "tr"), ("pol", "pl"), ("nld", "nl"), ("dut", "nl"), ("swe", "sv"), ("nor", "no"), ("nob", "nb"),
        ("nno", "nn"), ("dan", "da"), ("fin", "fi"), ("ces", "cs"), ("cze", "cs"), ("slk", "sk"), ("slo", "sk"), ("hun", "hu"),
        ("ron", "ro"), ("rum", "ro"), ("bul", "bg"), ("ukr", "uk"), ("srp", "sr"), ("hrv", "hr"), ("slv", "sl"), ("est", "et"),
        ("lav", "lv"), ("lit", "lt"), ("isl", "is"), ("ice", "is"), ("gle", "ga"), ("cym", "cy"), ("wel", "cy"), ("eus", "eu"),
        ("baq", "eu"), ("cat", "ca"), ("glg", "gl"), ("hin", "hi"), ("ben", "bn"), ("tam", "ta"), ("tel", "te"), ("tha", "th"),
        ("vie", "vi"), ("ind", "id"), ("msa", "ms"), ("may", "ms"), ("fas", "fa"), ("per", "fa"), ("urd", "ur"), ("kat", "ka"),
        ("geo", "ka"), ("hye", "hy"), ("arm", "hy"), ("kaz", "kk"), ("mon", "mn"), ("sqi", "sq"), ("alb", "sq"), ("mkd", "mk"),
        ("mac", "mk"), ("bel", "be"), ("aze", "az"), ("uzb", "uz"), ("swa", "sw"), ("afr", "af"), ("mlt", "mt"), ("lat", "la"),
    ];
    MAP.iter().find(|(a, _)| *a == code3).map(|(_, b)| b.to_string()).unwrap_or_else(|| code3.to_string())
}

fn between<'a>(s: &'a str, open: &str, close: &str) -> Option<(&'a str, &'a str)> {
    let a = s.find(open)? + open.len();
    let b = s[a..].find(close)? + a;
    Some((&s[a..b], &s[b + close.len()..]))
}

fn xml_unescape(s: &str) -> String {
    s.replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&apos;", "'").replace("&amp;", "&")
}

fn languages_in(block: &str) -> Vec<String> {
    let mut out = Vec::new();
    let Some((list, _)) = between(block, "<languageList>", "</languageList>") else { return out };
    let mut rest = list;
    while let Some((id, tail)) = between(rest, "<iso639Id>", "</iso639Id>") {
        let c = iso639_1(id.trim());
        if !out.contains(&c) {
            out.push(c);
        }
        rest = tail;
    }
    out
}

/// Parse xkb's `evdev.xml` registry into layouts and variants.
pub fn parse_registry(xml: &str) -> Vec<LayoutInfo> {
    let mut out = Vec::new();
    let mut rest = xml;
    while let Some(start) = rest.find("<layout>") {
        let tail = &rest[start + "<layout>".len()..];
        let Some(end) = tail.find("</layout>") else { break };
        let block = &tail[..end];
        rest = &tail[end + "</layout>".len()..];
        let (cfg_end, variants) = match block.find("<variantList>") {
            Some(i) => (i, &block[i..]),
            None => (block.len(), ""),
        };
        let cfg = &block[..cfg_end];
        let Some((code, _)) = between(cfg, "<name>", "</name>") else { continue };
        let desc = between(cfg, "<description>", "</description>").map(|(d, _)| xml_unescape(d)).unwrap_or_default();
        let langs = languages_in(cfg);
        out.push(LayoutInfo { spec: LayoutSpec::new(code.trim(), ""), description: desc, languages: langs.clone() });
        let mut v = variants;
        while let Some(s) = v.find("<variant>") {
            let t = &v[s + "<variant>".len()..];
            let Some(e) = t.find("</variant>") else { break };
            let vb = &t[..e];
            v = &t[e + "</variant>".len()..];
            let Some((vname, _)) = between(vb, "<name>", "</name>") else { continue };
            let vdesc = between(vb, "<description>", "</description>").map(|(d, _)| xml_unescape(d)).unwrap_or_default();
            let mut vl = languages_in(vb);
            if vl.is_empty() {
                vl = langs.clone();
            }
            out.push(LayoutInfo { spec: LayoutSpec::new(code.trim(), vname.trim()), description: vdesc, languages: vl });
        }
    }
    out
}

/// Every layout and variant xkb ships.
pub fn installed_layouts() -> &'static [LayoutInfo] {
    static ALL: OnceLock<Vec<LayoutInfo>> = OnceLock::new();
    ALL.get_or_init(|| {
        let mut all = Vec::new();
        for f in ["/usr/share/X11/xkb/rules/evdev.xml", "/usr/share/X11/xkb/rules/base.xml"] {
            if let Ok(t) = std::fs::read_to_string(f) {
                all = parse_registry(&t);
                if !all.is_empty() {
                    break;
                }
            }
        }
        all
    })
}

pub fn layout_info(spec: &LayoutSpec) -> Option<LayoutInfo> {
    installed_layouts().iter().find(|l| &l.spec == spec).cloned()
}

// ------------------------------------------------------------------ Mac virtual key -> evdev

/// Mac virtual key code -> Linux evdev key code (xkb keycode = evdev + 8).
const MAC_TO_EVDEV: &[(u8, u16)] = &[
    (0, 30), (1, 31), (2, 32), (3, 33), (4, 35), (5, 34), (6, 44), (7, 45), (8, 46), (9, 47), (10, 86), (11, 48), (12, 16), (13, 17),
    (14, 18), (15, 19), (16, 21), (17, 20), (18, 2), (19, 3), (20, 4), (21, 5), (22, 7), (23, 6), (24, 13), (25, 10), (26, 8),
    (27, 12), (28, 9), (29, 11), (30, 27), (31, 24), (32, 22), (33, 26), (34, 23), (35, 25), (36, 28), (37, 38), (38, 36), (39, 40),
    (40, 37), (41, 39), (42, 43), (43, 51), (44, 53), (45, 49), (46, 50), (47, 52), (48, 15), (49, 57), (50, 41), (51, 14), (53, 1),
    (65, 83), (67, 55), (69, 78), (71, 69), (75, 98), (76, 96), (78, 74), (81, 117), (82, 82), (83, 79), (84, 80), (85, 81),
    (86, 75), (87, 76), (88, 77), (89, 71), (91, 72), (92, 73), (93, 124), (94, 89), (95, 121), (96, 63), (97, 64), (98, 65),
    (99, 61), (100, 66), (101, 67), (103, 87), (105, 183), (106, 186), (107, 184), (109, 68), (111, 88), (113, 185), (114, 110),
    (115, 102), (116, 104), (117, 111), (118, 62), (119, 107), (120, 60), (121, 109), (122, 59), (123, 105), (124, 106),
    (125, 108), (126, 103),
];

pub fn mac_key_to_evdev(mac: u16) -> Option<u16> {
    MAC_TO_EVDEV.iter().find(|(m, _)| *m as u16 == mac).map(|(_, e)| *e)
}

/// The character Mac layouts give a non-printing key (arrows, Return, function keys, ...).
fn mac_control_char(sym: u32) -> Option<u16> {
    Some(match sym {
        0xff0d => 0x0d,               // Return
        0xff8d => 0x03,               // KP_Enter
        0xff09 | 0xfe20 => 0x09,      // Tab, ISO_Left_Tab
        0xff08 => 0x08,               // BackSpace
        0xff1b => 0x1b,               // Escape
        0xffff => 0x7f,               // Delete
        0xff52 => 0x1e,               // Up
        0xff54 => 0x1f,               // Down
        0xff51 => 0x1c,               // Left
        0xff53 => 0x1d,               // Right
        0xff50 => 0x01,               // Home
        0xff57 => 0x04,               // End
        0xff55 => 0x0b,               // Page_Up
        0xff56 => 0x0c,               // Page_Down
        0xff63 | 0xff6a => 0x05,      // Insert, Help
        0xffbe..=0xffd1 => 0x10,      // F1..F20
        _ => return None,
    })
}

fn is_dead(sym: u32) -> bool {
    (0xfe50..=0xfe8c).contains(&sym)
}

/// Spacing character a dead key types when it is not combined (the uchr terminator).
fn dead_terminator(sym: u32) -> u16 {
    match sym {
        0xfe50 => 0x0060, // grave
        0xfe51 => 0x00b4, // acute
        0xfe52 => 0x005e, // circumflex
        0xfe53 => 0x007e, // tilde
        0xfe54 => 0x00af, // macron
        0xfe55 => 0x02d8, // breve
        0xfe56 => 0x02d9, // abovedot
        0xfe57 => 0x00a8, // diaeresis
        0xfe58 => 0x02da, // abovering
        0xfe59 => 0x02dd, // doubleacute
        0xfe5a => 0x02c7, // caron
        0xfe5b => 0x00b8, // cedilla
        0xfe5c => 0x02db, // ogonek
        0xfe5d => 0x037a, // iota
        0xfe5e => 0x3099, // voiced sound
        0xfe5f => 0x309a, // semivoiced sound
        0xfe60 => 0x0323, // belowdot
        0xfe61 => 0x0309, // hook
        0xfe62 => 0x031b, // horn
        0xfe63 => 0x002f, // stroke
        0xfe64 => 0x0313, // abovecomma
        0xfe65 => 0x0314, // abovereversedcomma
        0xfe66 => 0x030f, // doublegrave
        0xfe67 => 0x0325, // belowring
        0xfe68 => 0x02cd, // belowmacron
        0xfe69 => 0x032d, // belowcircumflex
        0xfe6a => 0x0330, // belowtilde
        0xfe6b => 0x032e, // belowbreve
        0xfe6c => 0x0324, // belowdiaeresis
        0xfe6d => 0x0311, // invertedbreve
        0xfe6e => 0x0326, // belowcomma
        0xfe6f => 0x00b8, // currency (cedilla-like)
        _ => 0x0060,
    }
}

// ------------------------------------------------------------------ uchr generation

const NO_OUTPUT: u16 = 0xffff;
const TABLE_SIZE: usize = 128;

/// Table number for a modifier combination: bit0 shift, bit1 caps lock, bit2 option, bit3 control.
fn table_of_mac_mods(m: u32) -> usize {
    let shift = m & 0x22 != 0;
    let caps = m & 0x04 != 0;
    let opt = m & 0x48 != 0;
    let ctrl = m & 0x90 != 0;
    (shift as usize) | (caps as usize) << 1 | (opt as usize) << 2 | (ctrl as usize) << 3
}

struct Ctx {
    x: &'static Xkb,
    ctx: *mut c_void,
}
unsafe impl Send for Ctx {}
fn xkb_ctx() -> Option<&'static Mutex<Ctx>> {
    static C: OnceLock<Option<Mutex<Ctx>>> = OnceLock::new();
    C.get_or_init(|| {
        let x = Xkb::get()?;
        let ctx = unsafe { (x.xkb_context_new)(0) };
        (!ctx.is_null()).then(|| Mutex::new(Ctx { x, ctx }))
    })
    .as_ref()
}

struct Keymap {
    x: &'static Xkb,
    km: *mut c_void,
}
impl Drop for Keymap {
    fn drop(&mut self) {
        unsafe { (self.x.xkb_keymap_unref)(self.km) };
    }
}

/// Keymap for a layout code and variant; `options`/`model` follow the session when given.
fn keymap_for(spec: &LayoutSpec, model: &str, options: &str) -> Option<Keymap> {
    let g = xkb_ctx()?.lock().unwrap_or_else(|e| e.into_inner());
    let (rules, model, layout, variant, opts) = (cs("evdev"), cs(model), cs(&spec.code), cs(&spec.variant), cs(options));
    let names = RuleNames { rules: rules.as_ptr(), model: model.as_ptr(), layout: layout.as_ptr(), variant: variant.as_ptr(), options: opts.as_ptr() };
    let km = unsafe { (g.x.xkb_keymap_new_from_names)(g.ctx, &names, 0) };
    (!km.is_null()).then_some(Keymap { x: g.x, km })
}

/// The name xkb gives a layout (what Hyprland reports as `active_keymap`).
pub fn keymap_layout_name(spec: &LayoutSpec, model: &str, options: &str) -> Option<String> {
    let k = keymap_for(spec, model, options)?;
    unsafe { cstr((k.x.xkb_keymap_layout_get_name)(k.km, 0)) }
}

/// Can the layout type the 26 lowercase ASCII letters (what makes a layout "ASCII capable")?
pub fn is_ascii_capable(spec: &LayoutSpec) -> bool {
    let Some(k) = keymap_for(spec, "pc105", "") else { return false };
    let x = k.x;
    let state = unsafe { (x.xkb_state_new)(k.km) };
    if state.is_null() {
        return false;
    }
    let mut seen = [false; 26];
    for ev in 1..=255u32 {
        let cp = unsafe { (x.xkb_state_key_get_utf32)(state, ev + 8) };
        if (b'a' as u32..=b'z' as u32).contains(&cp) {
            seen[(cp - b'a' as u32) as usize] = true;
        }
    }
    unsafe { (x.xkb_state_unref)(state) };
    seen.iter().all(|s| *s)
}

fn put16(v: &mut Vec<u8>, x: u16) {
    v.extend_from_slice(&x.to_be_bytes());
}
fn put32(v: &mut Vec<u8>, x: u32) {
    v.extend_from_slice(&x.to_be_bytes());
}

struct Composer<'a> {
    x: &'a Xkb,
    state: *mut c_void,
    table: *mut c_void,
}
impl Composer<'_> {
    /// utf16 text composing `dead` followed by `key`, if the Compose table has it.
    fn compose(&self, dead: u32, key: u32) -> Option<Vec<u16>> {
        if self.state.is_null() {
            return None;
        }
        unsafe {
            (self.x.xkb_compose_state_reset)(self.state);
            (self.x.xkb_compose_state_feed)(self.state, dead);
            (self.x.xkb_compose_state_feed)(self.state, key);
            if (self.x.xkb_compose_state_get_status)(self.state) != 2 {
                return None;
            }
            let mut buf = [0 as c_char; 32];
            let n = (self.x.xkb_compose_state_get_utf8)(self.state, buf.as_mut_ptr(), buf.len());
            if n <= 0 {
                return None;
            }
            let bytes: Vec<u8> = buf[..n as usize].iter().map(|b| *b as u8).collect();
            let s = String::from_utf8(bytes).ok()?;
            Some(s.encode_utf16().collect())
        }
    }
}

/// Shared output encoding: single BMP chars are stored directly, anything else as a sequence.
struct Output {
    sequences: Vec<Vec<u16>>,
}
impl Output {
    fn value(&mut self, text: &[u16]) -> u16 {
        if text.is_empty() {
            return NO_OUTPUT;
        }
        if text.len() == 1 && !(0x4000..0xc000).contains(&text[0]) && text[0] < 0xfffe {
            return text[0];
        }
        let idx = match self.sequences.iter().position(|s| s == text) {
            Some(i) => i,
            None => {
                self.sequences.push(text.to_vec());
                self.sequences.len() - 1
            }
        };
        0x8000 | idx as u16
    }
}

/// Build Apple `uchr` data from the xkb keymap for `spec` (Mac option = xkb level 3).
pub fn build_uchr(spec: &LayoutSpec, model: &str, options: &str) -> Result<Vec<u8>, String> {
    let km = keymap_for(spec, model, options).ok_or_else(|| format!("no xkb keymap for layout {}", spec.code))?;
    let x = km.x;
    let idx = |name: &str| {
        let c = cs(name);
        unsafe { (x.xkb_keymap_mod_get_index)(km.km, c.as_ptr()) }
    };
    let (m_shift, m_lock, m_ctrl, m_lvl3) = (idx("Shift"), idx("Lock"), idx("Control"), idx("Mod5"));
    let bit = |i: u32| if i < 32 { 1u32 << i } else { 0 };
    let state = unsafe { (x.xkb_state_new)(km.km) };
    if state.is_null() {
        return Err("xkb_state_new failed".into());
    }
    // Compose table for the session locale (dead-key compositions).
    let mut composer = Composer { x, state: std::ptr::null_mut(), table: std::ptr::null_mut() };
    if let Some(g) = xkb_ctx() {
        let g = g.lock().unwrap_or_else(|e| e.into_inner());
        let locale = std::env::var("LC_ALL").ok().filter(|s| !s.is_empty()).or_else(|| std::env::var("LC_CTYPE").ok().filter(|s| !s.is_empty())).or_else(|| std::env::var("LANG").ok().filter(|s| !s.is_empty())).unwrap_or_else(|| "en_US.UTF-8".into());
        for loc in [locale.as_str(), "en_US.UTF-8"] {
            let l = cs(loc);
            let table = unsafe { (x.xkb_compose_table_new_from_locale)(g.ctx, l.as_ptr(), 0) };
            if !table.is_null() {
                composer.table = table;
                composer.state = unsafe { (x.xkb_compose_state_new)(table, 0) };
                break;
            }
        }
    }

    // Pass 1: keysyms for every (table, mac key).
    let mut syms = vec![[0u32; TABLE_SIZE]; 16];
    let mut dead_syms: Vec<u32> = Vec::new();
    for (t, row) in syms.iter_mut().enumerate() {
        let mut dep = 0u32;
        let mut locked = 0u32;
        if t & 1 != 0 {
            dep |= bit(m_shift);
        }
        if t & 2 != 0 {
            locked |= bit(m_lock);
        }
        if t & 4 != 0 {
            dep |= bit(m_lvl3);
        }
        if t & 8 != 0 {
            dep |= bit(m_ctrl);
        }
        unsafe { (x.xkb_state_update_mask)(state, dep, 0, locked, 0, 0, 0) };
        for (mac, ev) in MAC_TO_EVDEV {
            let mut p: *const u32 = std::ptr::null();
            let n = unsafe { (x.xkb_state_key_get_syms)(state, *ev as u32 + 8, &mut p) };
            if n >= 1 && !p.is_null() {
                let s = unsafe { *p };
                row[*mac as usize] = s;
                if is_dead(s) && !dead_syms.contains(&s) {
                    dead_syms.push(s);
                }
            }
        }
    }

    // Pass 2: encode.
    let mut out = Output { sequences: Vec::new() };
    let mut tables = vec![[NO_OUTPUT; TABLE_SIZE]; 16];
    // Records keyed by the key's keysym: (zero char, next state, entries).
    struct Record {
        zero: u16,
        next: u16,
        entries: Vec<(u16, u16)>,
    }
    let mut records: Vec<Record> = Vec::new();
    let mut record_of: HashMap<u32, u16> = HashMap::new();
    let state_of = |d: u32| dead_syms.iter().position(|s| *s == d).map(|i| i as u16 + 1);
    for t in 0..16 {
        let mut dep = 0u32;
        let mut locked = 0u32;
        if t & 1 != 0 {
            dep |= bit(m_shift);
        }
        if t & 2 != 0 {
            locked |= bit(m_lock);
        }
        if t & 4 != 0 {
            dep |= bit(m_lvl3);
        }
        if t & 8 != 0 {
            dep |= bit(m_ctrl);
        }
        unsafe { (x.xkb_state_update_mask)(state, dep, 0, locked, 0, 0, 0) };
        for (mac, ev) in MAC_TO_EVDEV {
            let sym = syms[t][*mac as usize];
            if sym == 0 {
                continue;
            }
            // The key's own text.
            let text: Vec<u16> = if let Some(c) = mac_control_char(sym) {
                vec![c]
            } else if is_dead(sym) {
                Vec::new()
            } else {
                let mut cp = unsafe { (x.xkb_state_key_get_utf32)(state, *ev as u32 + 8) };
                if cp == 0 {
                    cp = unsafe { (x.xkb_keysym_to_utf32)(sym) };
                }
                match char::from_u32(cp) {
                    Some(c) if cp != 0 => {
                        let mut b = [0u16; 2];
                        c.encode_utf16(&mut b).to_vec()
                    }
                    _ => Vec::new(),
                }
            };
            let cell = &mut tables[t][*mac as usize];
            if is_dead(sym) || (!text.is_empty() && !dead_syms.is_empty() && text.len() == 1) {
                // Does the key take part in a dead-key composition?
                let rec_idx = if let Some(i) = record_of.get(&sym) {
                    Some(*i)
                } else {
                    let mut entries = Vec::new();
                    let key_sym = sym;
                    for d in &dead_syms {
                        // Dead key + space types the accent itself on Mac layouts (the Compose
                        // table says apostrophe for acute, a plain quote for diaeresis, ...).
                        let composed = if key_sym == 0x20 { Some(vec![dead_terminator(*d)]) } else { composer.compose(*d, key_sym) };
                        if let Some(res) = composed {
                            let v = out.value(&res);
                            entries.push((state_of(*d).unwrap_or(0), v));
                        }
                    }
                    if is_dead(sym) || !entries.is_empty() {
                        let zero = if is_dead(sym) { NO_OUTPUT } else { out.value(&text) };
                        let next = if is_dead(sym) { state_of(sym).unwrap_or(0) } else { 0 };
                        records.push(Record { zero, next, entries });
                        let i = records.len() as u16 - 1;
                        record_of.insert(sym, i);
                        Some(i)
                    } else {
                        None
                    }
                };
                if let Some(i) = rec_idx {
                    *cell = 0x4000 | i;
                    continue;
                }
            }
            *cell = out.value(&text);
        }
    }

    // Assemble the blob.
    let ntables = 16u32;
    let mut b: Vec<u8> = Vec::new();
    // Header: format, version, feature offset, keyboardTypeCount, one type header.
    put16(&mut b, 0x1002);
    put16(&mut b, 0);
    put32(&mut b, 0); // feature info offset (patched)
    put32(&mut b, 1);
    // UCKeyboardTypeHeader at 12: first, last, 5 offsets (patched).
    put32(&mut b, 0);
    put32(&mut b, 0xffff_ffff);
    let patch_pos = b.len();
    for _ in 0..5 {
        put32(&mut b, 0);
    }
    let patch = |b: &mut Vec<u8>, at: usize, v: u32| b[at..at + 4].copy_from_slice(&v.to_be_bytes());
    // Feature info.
    let feat = b.len() as u32;
    patch(&mut b, 4, feat);
    put16(&mut b, 0x2001);
    put16(&mut b, 0);
    let maxlen = out.sequences.iter().map(|s| s.len()).max().unwrap_or(1).max(1) as u32;
    put32(&mut b, maxlen);
    // keyModifiersToTableNum.
    let mods_off = b.len() as u32;
    patch(&mut b, patch_pos, mods_off);
    put16(&mut b, 0x1002);
    put16(&mut b, 0);
    put32(&mut b, 256);
    for m in 0..256u32 {
        b.push(table_of_mac_mods(m) as u8);
    }
    while b.len() % 4 != 0 {
        b.push(0);
    }
    // keyToCharTableIndex.
    let idx_off = b.len() as u32;
    patch(&mut b, patch_pos + 4, idx_off);
    put16(&mut b, 0x1002);
    put16(&mut b, TABLE_SIZE as u16);
    put32(&mut b, ntables);
    let offs_pos = b.len();
    for _ in 0..ntables {
        put32(&mut b, 0);
    }
    for t in 0..ntables as usize {
        let at = b.len() as u32;
        patch(&mut b, offs_pos + t * 4, at);
        for v in tables[t].iter() {
            put16(&mut b, *v);
        }
    }
    while b.len() % 4 != 0 {
        b.push(0);
    }
    // keyStateRecordsIndex.
    let rec_off = b.len() as u32;
    patch(&mut b, patch_pos + 8, rec_off);
    put16(&mut b, 0x1001);
    put16(&mut b, records.len() as u16);
    let rpos = b.len();
    for _ in &records {
        put32(&mut b, 0);
    }
    for (i, r) in records.iter().enumerate() {
        let at = b.len() as u32;
        patch(&mut b, rpos + i * 4, at);
        put16(&mut b, r.zero);
        put16(&mut b, r.next);
        put16(&mut b, r.entries.len() as u16);
        put16(&mut b, 1); // terminal format
        for (cur, ch) in &r.entries {
            put16(&mut b, *cur);
            put16(&mut b, *ch);
        }
    }
    while b.len() % 4 != 0 {
        b.push(0);
    }
    // keyStateTerminators.
    let term_off = b.len() as u32;
    patch(&mut b, patch_pos + 12, term_off);
    put16(&mut b, 0x1001);
    put16(&mut b, dead_syms.len() as u16);
    for d in &dead_syms {
        put16(&mut b, dead_terminator(*d));
    }
    while b.len() % 4 != 0 {
        b.push(0);
    }
    // keySequenceDataIndex.
    let seq_off = b.len() as u32;
    patch(&mut b, patch_pos + 16, seq_off);
    put16(&mut b, 0x1001);
    put16(&mut b, out.sequences.len() as u16);
    let header_len = 4 + 2 * (out.sequences.len() + 1);
    let mut cur = header_len as u16;
    for s in &out.sequences {
        put16(&mut b, cur);
        cur += 2 * s.len() as u16;
    }
    put16(&mut b, cur);
    for s in &out.sequences {
        for c in s {
            put16(&mut b, *c);
        }
    }
    unsafe {
        (x.xkb_state_unref)(state);
        if !composer.state.is_null() {
            (x.xkb_compose_state_unref)(composer.state);
        }
        if !composer.table.is_null() {
            (x.xkb_compose_table_unref)(composer.table);
        }
    }
    Ok(b)
}

// ------------------------------------------------------------------ uchr interpreter (UCKeyTranslate)

pub const K_UC_OUTPUT_BUFFER_TOO_SMALL: i32 = -25340;
pub const PARAM_ERR: i32 = -50;

fn r16(d: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_be_bytes(d.get(at..at + 2)?.try_into().ok()?))
}
fn r32(d: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(d.get(at..at + 4)?.try_into().ok()?))
}

/// UCKeyTranslate over `uchr` data. Returns the UTF-16 output or an OSStatus.
pub fn translate(layout: &[u8], key: u16, action: u32, mods: u32, kbtype: u32, options: u32, dead: &mut u32, max_len: usize) -> Result<Vec<u16>, i32> {
    let bad = PARAM_ERR;
    if r16(layout, 0).ok_or(bad)? != 0x1002 {
        return Err(bad);
    }
    // Keyboard type header: the one covering `kbtype`, else the last.
    let count = r32(layout, 8).ok_or(bad)? as usize;
    if count == 0 {
        return Err(bad);
    }
    let mut hdr = 12 + (count - 1) * 28;
    for i in 0..count {
        let h = 12 + i * 28;
        let (first, last) = (r32(layout, h).ok_or(bad)?, r32(layout, h + 4).ok_or(bad)?);
        if kbtype >= first && kbtype <= last {
            hdr = h;
            break;
        }
    }
    let mods_off = r32(layout, hdr + 8).ok_or(bad)? as usize;
    let tbl_idx_off = r32(layout, hdr + 12).ok_or(bad)? as usize;
    let rec_off = r32(layout, hdr + 16).ok_or(bad)? as usize;
    let term_off = r32(layout, hdr + 20).ok_or(bad)? as usize;
    let seq_off = r32(layout, hdr + 24).ok_or(bad)? as usize;

    // Modifiers -> table number.
    let (default_table, mcount) = if mods_off != 0 { (r16(layout, mods_off + 2).ok_or(bad)? as usize, r32(layout, mods_off + 4).ok_or(bad)? as usize) } else { (0, 0) };
    let m = (mods & 0xff) as usize;
    let table_num = if mods_off != 0 && m < mcount { *layout.get(mods_off + 8 + m).ok_or(bad)? as usize } else { default_table };
    let tsize = r16(layout, tbl_idx_off + 2).ok_or(bad)? as usize;
    let tcount = r32(layout, tbl_idx_off + 4).ok_or(bad)? as usize;
    if table_num >= tcount || key as usize >= tsize {
        return Err(bad);
    }
    let table_at = r32(layout, tbl_idx_off + 8 + table_num * 4).ok_or(bad)? as usize;
    let value = r16(layout, table_at + key as usize * 2).ok_or(bad)?;

    let terminator = |state: u32| -> Option<u16> {
        if term_off == 0 || state == 0 {
            return None;
        }
        let n = r16(layout, term_off + 2)? as u32;
        if state > n {
            return None;
        }
        r16(layout, term_off + 4 + (state as usize - 1) * 2)
    };
    let sequence = |i: usize| -> Option<Vec<u16>> {
        if seq_off == 0 {
            return None;
        }
        let n = r16(layout, seq_off + 2)? as usize;
        if i >= n {
            return None;
        }
        let a = r16(layout, seq_off + 4 + i * 2)? as usize;
        let b = r16(layout, seq_off + 4 + (i + 1) * 2)? as usize;
        let mut v = Vec::new();
        let mut p = a;
        while p + 2 <= b {
            v.push(r16(layout, seq_off + p)?);
            p += 2;
        }
        Some(v)
    };
    // charData (char / sequence index) -> text
    let text_of = |cd: u16| -> Vec<u16> {
        match cd & 0xc000 {
            0x8000 => sequence((cd & 0x3fff) as usize).unwrap_or_default(),
            0x4000 => Vec::new(),
            _ => {
                if cd >= 0xfffe {
                    Vec::new()
                } else {
                    vec![cd]
                }
            }
        }
    };

    // Key up produces nothing; Display never touches the dead-key state.
    if action == 1 {
        return Ok(Vec::new());
    }
    let display = action == 3;
    let no_dead = options & 1 != 0;
    let mut state = *dead;
    let mut res: Vec<u16> = Vec::new();
    let mut next_state = 0u32;
    if value & 0xc000 == 0x4000 {
        let ri = (value & 0x3fff) as usize;
        let rcount = r16(layout, rec_off + 2).ok_or(bad)? as usize;
        if ri >= rcount {
            return Err(bad);
        }
        let r = r32(layout, rec_off + 4 + ri * 4).ok_or(bad)? as usize;
        let (zero, znext, ecount, eformat) = (r16(layout, r).ok_or(bad)?, r16(layout, r + 2).ok_or(bad)?, r16(layout, r + 4).ok_or(bad)? as usize, r16(layout, r + 6).ok_or(bad)?);
        let mut found: Option<Vec<u16>> = None;
        if state != 0 {
            for e in 0..ecount {
                if eformat == 1 {
                    let at = r + 8 + e * 4;
                    if r16(layout, at).ok_or(bad)? as u32 == state {
                        found = Some(text_of(r16(layout, at + 2).ok_or(bad)?));
                        break;
                    }
                } else {
                    // range format: start(2) range(1) delta(1) charData(2) nextState(2)
                    let at = r + 8 + e * 8;
                    let start = r16(layout, at).ok_or(bad)? as u32;
                    let range = *layout.get(at + 2).ok_or(bad)? as u32;
                    let delta = *layout.get(at + 3).ok_or(bad)? as u32;
                    let cd = r16(layout, at + 4).ok_or(bad)?;
                    if state >= start && state <= start + range {
                        let mut t = text_of(cd);
                        if let Some(c) = t.first_mut() {
                            *c = c.wrapping_add(((state - start) * delta) as u16);
                        }
                        found = Some(t);
                        break;
                    }
                }
            }
        }
        match found {
            Some(t) => res = t,
            None => {
                if state != 0 {
                    if let Some(t) = terminator(state) {
                        res.push(t);
                    }
                }
                res.extend(text_of(zero));
                if !no_dead {
                    next_state = znext as u32;
                } else if znext != 0 {
                    // Dead keys disabled: type the dead key's own spacing character.
                    if let Some(t) = terminator(znext as u32) {
                        res.push(t);
                    }
                }
            }
        }
    } else {
        if state != 0 {
            if let Some(t) = terminator(state) {
                res.push(t);
            }
        }
        res.extend(text_of(value));
    }
    if display {
        // Display shows what the key would type from a clean state.
        if value & 0xc000 == 0x4000 {
            res.clear();
            let ri = (value & 0x3fff) as usize;
            let r = r32(layout, rec_off + 4 + ri * 4).ok_or(bad)? as usize;
            let (zero, znext) = (r16(layout, r).ok_or(bad)?, r16(layout, r + 2).ok_or(bad)?);
            res.extend(text_of(zero));
            if znext != 0 {
                if let Some(t) = terminator(znext as u32) {
                    res.push(t);
                }
            }
        }
    } else {
        *dead = next_state;
    }
    if res.len() > max_len {
        return Err(K_UC_OUTPUT_BUFFER_TOO_SMALL);
    }
    Ok(res)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tr(l: &[u8], key: u16, mods: u32, dead: &mut u32) -> String {
        String::from_utf16_lossy(&translate(l, key, 0, mods, 40, 0, dead, 8).unwrap())
    }

    #[test]
    fn registry_lists_layouts_with_languages() {
        let all = installed_layouts();
        let us = all.iter().find(|l| l.spec == LayoutSpec::new("us", "")).expect("us layout");
        assert!(us.description.contains("English"));
        assert!(us.languages.contains(&"en".to_string()));
        assert!(all.iter().any(|l| l.spec == LayoutSpec::new("de", "")));
        assert!(all.len() > 100);
        assert_eq!(LayoutSpec::from_source_id("com.apple.keylayout.US-intl"), Some(LayoutSpec::new("us", "intl")));
    }

    #[test]
    fn us_layout_data_translates_letters_modifiers_and_control_keys() {
        let l = build_uchr(&LayoutSpec::new("us", ""), "pc105", "").expect("uchr");
        let mut d = 0;
        assert_eq!(tr(&l, 0, 0, &mut d), "a");
        assert_eq!(tr(&l, 0, 0x02, &mut d), "A"); // shift
        assert_eq!(tr(&l, 0, 0x04, &mut d), "A"); // caps lock
        assert_eq!(tr(&l, 18, 0, &mut d), "1");
        assert_eq!(tr(&l, 18, 0x02, &mut d), "!");
        assert_eq!(tr(&l, 36, 0, &mut d), "\r"); // Return
        assert_eq!(tr(&l, 49, 0, &mut d), " ");
        assert_eq!(tr(&l, 0, 0x10, &mut d), "\u{1}"); // control-A
        assert_eq!(d, 0);
        // Key up types nothing; a too-small buffer is reported.
        assert!(translate(&l, 0, 1, 0, 40, 0, &mut d, 4).unwrap().is_empty());
        assert_eq!(translate(&l, 36, 0, 0, 40, 0, &mut d, 0), Err(K_UC_OUTPUT_BUFFER_TOO_SMALL));
    }

    #[test]
    fn german_layout_has_its_own_keys_and_dead_accent_composition() {
        let spec = LayoutSpec::new("de", "");
        let l = build_uchr(&spec, "pc105", "").expect("uchr");
        let mut d = 0;
        // Mac key 6 is the key left of X: Y on German layouts (QWERTZ).
        assert_eq!(tr(&l, 6, 0, &mut d), "y");
        assert_eq!(tr(&l, 16, 0, &mut d), "z");
        assert_eq!(tr(&l, 41, 0, &mut d), "ö");
        // Dead acute (key right of ß) then e = é; then space types the accent itself.
        assert_eq!(tr(&l, 24, 0, &mut d), "", "dead key outputs nothing");
        assert_ne!(d, 0, "dead key state is pending");
        assert_eq!(tr(&l, 14, 0, &mut d), "é");
        assert_eq!(d, 0);
        assert_eq!(tr(&l, 24, 0, &mut d), "");
        assert_eq!(tr(&l, 49, 0, &mut d), "´");
        // Dead acute then a letter with no composition keeps both.
        tr(&l, 24, 0, &mut d);
        assert_eq!(tr(&l, 11, 0, &mut d), "´b");
        // The same key with dead keys switched off types the accent right away.
        let mut d2 = 0;
        let out = translate(&l, 24, 0, 0, 40, 1, &mut d2, 4).unwrap();
        assert_eq!(String::from_utf16_lossy(&out), "´");
        assert_eq!(d2, 0);
    }

    #[test]
    fn ascii_capability_is_derived_from_the_keymap() {
        assert!(is_ascii_capable(&LayoutSpec::new("us", "")));
        assert!(is_ascii_capable(&LayoutSpec::new("de", "")));
        assert!(!is_ascii_capable(&LayoutSpec::new("ru", "")));
    }
}
