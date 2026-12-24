//! Carbon's view of the keyboard: Text Input Sources and `UCKeyTranslate`.
//!
//! Each layout of the desktop's keymap becomes a keyboard input source whose `uchr` data (the
//! layout format apps may read themselves) is built from it. `UCKeyTranslate` reads any such
//! data, dead keys included.

use crate::input::mac_keycode;
use obuntu_abi_foundation::strings::{nsstring_from_str, nsstring_to_string};
use obuntu_abi_objc::runtime::{class_createInstance, objc_getClass};
use obuntu_bridge_wayland::keyboard::{desktop_keyboard, Keyboard};
use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::atomic::{AtomicI32, Ordering};
use std::sync::Mutex;

const NO_ERR: i32 = 0;
const PARAM_ERR: i32 = -50;
const BUFFER_TOO_SMALL: i32 = -25340;

// xkb real modifier bits; the fifth reaches a key's third level (AltGr).
const XKB_SHIFT: u32 = 1;
const XKB_LOCK: u32 = 2;
const XKB_LEVEL3: u32 = 0x80;

// Carbon modifier bits, as `UCKeyTranslate` takes them (`modifiers >> 8`).
const SHIFT: usize = 2;
const ALPHA_LOCK: usize = 4;
const OPTION: usize = 8;
const CONTROL: usize = 0x10;

/// The table each modifier combination uses, and the keymap state it is filled from.
const TABLES: [u32; 5] = [0, XKB_SHIFT, XKB_LOCK, XKB_LEVEL3, XKB_LEVEL3 | XKB_SHIFT];
const CONTROL_TABLE: u8 = 5;

fn table_for(modifiers: usize) -> u8 {
    let on = |m| modifiers & m != 0;
    match (on(CONTROL), on(OPTION), on(SHIFT), on(ALPHA_LOCK)) {
        (true, ..) => CONTROL_TABLE,
        (_, true, true, _) => 4,
        (_, true, ..) => 3,
        (_, _, true, _) => 1,
        (_, _, _, true) => 2,
        _ => 0,
    }
}

/// Keys whose output is a control code rather than text, by macOS key code.
fn control_output(key: u16) -> Option<u16> {
    Some(match key {
        0x24 => 0x0D, 0x4C => 0x03, 0x30 => 0x09, 0x33 => 0x08, 0x35 => 0x1B, 0x47 => 0x1B, 0x75 => 0x7F,
        0x7B => 0x1C, 0x7C => 0x1D, 0x7E => 0x1E, 0x7D => 0x1F, 0x73 => 0x01, 0x77 => 0x04, 0x74 => 0x0B, 0x79 => 0x0C, 0x72 => 0x05,
        0x60..=0x65 | 0x67 | 0x69 | 0x6A | 0x6B | 0x6D | 0x6F | 0x71 | 0x76 | 0x78 | 0x7A => 0x10,
        _ => return None,
    })
}

/// A dead key: its keysym, the accent typed alone, and what it makes of the next letter.
const DEAD_KEYS: [(u32, char, &str); 11] = [
    (0xfe50, '`', "aàeèiìoòuùnǹAÀEÈIÌOÒUÙNǸ"),
    (0xfe51, '´', "aáeéiíoóuúyýcćlĺnńrŕsśzźAÁEÉIÍOÓUÚYÝCĆLĹNŃRŔSŚZŹ"),
    (0xfe52, '^', "aâeêiîoôuûcĉgĝhĥjĵsŝwŵyŷAÂEÊIÎOÔUÛCĈGĜHĤJĴSŜWŴYŶ"),
    (0xfe53, '~', "aãnñoõiĩuũAÃNÑOÕIĨUŨ"),
    (0xfe54, '¯', "aāeēiīoōuūAĀEĒIĪOŌUŪ"),
    (0xfe55, '˘', "aăeĕgğiĭoŏuŭAĂEĔGĞIĬOŎUŬ"),
    (0xfe57, '¨', "aäeëiïoöuüyÿAÄEËIÏOÖUÜYŸ"),
    (0xfe58, '˚', "aåuůAÅUŮ"),
    (0xfe59, '˝', "oőuűOŐUŰ"),
    (0xfe5a, 'ˇ', "cčdďeěnňrřsštťzžCČDĎEĚNŇRŘSŠTŤZŽ"),
    (0xfe5b, '¸', "cçsşgģkķlļnņtţCÇSŞGĢKĶLĻNŅTŢ"),
];

fn composed(dead: usize, base: char) -> Option<char> {
    let pairs: Vec<char> = DEAD_KEYS[dead].2.chars().collect();
    pairs.chunks(2).find(|p| p[0] == base).map(|p| p[1])
}

#[derive(Clone, PartialEq)]
enum Output {
    None,
    Text(String),
    /// Starts dead-key state `n + 1`.
    Dead(usize),
}

/// What every macOS key types in each table.
fn read_tables(kb: &mut Keyboard, group: u32) -> Vec<Vec<Output>> {
    let evdev: Vec<(u32, u16)> = (1..=185).map(|e| (e, mac_keycode(e))).filter(|&(_, k)| k < 0x80).collect();
    let mut tables: Vec<Vec<Output>> = TABLES
        .iter()
        .map(|&mods| {
            kb.update_modifiers(mods, 0, 0, group);
            let mut out = vec![Output::None; 128];
            for &(e, key) in &evdev {
                let sym = kb.keysym(e);
                out[key as usize] = if let Some(c) = control_output(key) {
                    Output::Text(char::from(c as u8).to_string())
                } else if let Some(d) = DEAD_KEYS.iter().position(|d| d.0 == sym) {
                    Output::Dead(d)
                } else {
                    match kb.text(e) {
                        t if t.is_empty() => Output::None,
                        t => Output::Text(t),
                    }
                };
            }
            out
        })
        .collect();
    kb.update_modifiers(0, 0, 0, group);
    // Control types the control code of the key's letter.
    let control = tables[0]
        .iter()
        .map(|o| match o {
            Output::Text(t) => match t.as_bytes() {
                [c @ (b'@'..=b'_' | b'a'..=b'z')] => Output::Text(char::from(c & 0x1f).to_string()),
                _ => o.clone(),
            },
            _ => o.clone(),
        })
        .collect();
    tables.push(control);
    tables
}

/// Builds `uchr` data.
fn build_uchr(tables: &[Vec<Output>]) -> Vec<u8> {
    const NOTHING: u16 = 0xFFFF;
    const STATE_RECORD: u16 = 0x4000;
    const SEQUENCE: u16 = 0x8000;
    let mut sequences: Vec<Vec<u16>> = Vec::new();
    // Dead keys come first among the state records, then the letters they change.
    let mut letters: Vec<char> = Vec::new();
    let mut text_output = |t: &str| -> u16 {
        let units: Vec<u16> = t.encode_utf16().collect();
        if let [u @ 0..=0x3FFF] = units[..] {
            return u;
        }
        let at = sequences.iter().position(|s| *s == units).unwrap_or_else(|| {
            sequences.push(units);
            sequences.len() - 1
        });
        SEQUENCE | at as u16
    };
    let char_tables: Vec<Vec<u16>> = tables
        .iter()
        .map(|t| {
            t.iter()
                .map(|o| match o {
                    Output::None => NOTHING,
                    Output::Dead(d) => STATE_RECORD | *d as u16,
                    Output::Text(s) => {
                        let mut cs = s.chars();
                        match (cs.next(), cs.next()) {
                            (Some(c), None) if (0..DEAD_KEYS.len()).any(|d| composed(d, c).is_some()) => {
                                let at = letters.iter().position(|&l| l == c).unwrap_or_else(|| {
                                    letters.push(c);
                                    letters.len() - 1
                                });
                                STATE_RECORD | (DEAD_KEYS.len() + at) as u16
                            }
                            _ => text_output(s),
                        }
                    }
                })
                .collect()
        })
        .collect();

    let mut out: Vec<u8> = Vec::new();
    fn u16s(out: &mut Vec<u8>, v: &[u16]) {
        v.iter().for_each(|x| out.extend(x.to_le_bytes()));
    }
    fn u32s(out: &mut Vec<u8>, v: &[u32]) {
        v.iter().for_each(|x| out.extend(x.to_le_bytes()));
    }
    fn align(out: &mut Vec<u8>) {
        out.resize(out.len().next_multiple_of(4), 0);
    }
    u16s(&mut out, &[0x1002, 0x0100]);
    // One entry, for every keyboard type; its five offsets are filled in below.
    u32s(&mut out, &[0, 1, 0, u32::MAX, 0, 0, 0, 0, 0]);
    let mut offsets = [0u32; 5];

    offsets[0] = out.len() as u32;
    u16s(&mut out, &[0x3001, 0]);
    u32s(&mut out, &[32]);
    out.extend((0..32).map(table_for));
    align(&mut out);

    offsets[1] = out.len() as u32;
    u16s(&mut out, &[0x4001, 128]);
    u32s(&mut out, &[char_tables.len() as u32]);
    let first = out.len() as u32 + 4 * char_tables.len() as u32;
    u32s(&mut out, &(0..char_tables.len() as u32).map(|i| first + i * 256).collect::<Vec<_>>());
    char_tables.iter().for_each(|t| u16s(&mut out, t));

    offsets[2] = out.len() as u32;
    let records = DEAD_KEYS.len() + letters.len();
    u16s(&mut out, &[0x5001, records as u16]);
    let index = out.len();
    out.resize(index + 4 * records, 0);
    let record = |out: &mut Vec<u8>, n: usize, head: [u16; 4], entries: &[u16]| {
        let at = out.len() as u32;
        out[index + 4 * n..index + 4 * n + 4].copy_from_slice(&at.to_le_bytes());
        u16s(out, &head);
        u16s(out, entries);
    };
    for (n, d) in DEAD_KEYS.iter().enumerate() {
        // Pressed twice it types its accent.
        let accent = d.1 as u16;
        record(&mut out, n, [0, n as u16 + 1, 1, 1], &[n as u16 + 1, accent]);
    }
    for (n, &c) in letters.iter().enumerate() {
        let entries: Vec<u16> = (0..DEAD_KEYS.len()).filter_map(|d| Some([d as u16 + 1, composed(d, c)? as u16])).flatten().collect();
        record(&mut out, DEAD_KEYS.len() + n, [c as u16, 0, entries.len() as u16 / 2, 1], &entries);
    }

    offsets[3] = out.len() as u32;
    u16s(&mut out, &[0x6001, DEAD_KEYS.len() as u16]);
    u16s(&mut out, &DEAD_KEYS.map(|d| d.1 as u16));
    align(&mut out);

    if !sequences.is_empty() {
        offsets[4] = out.len() as u32;
        u16s(&mut out, &[0x7001, sequences.len() as u16]);
        let mut at = 4 + 2 * (sequences.len() as u16 + 1);
        for s in &sequences {
            u16s(&mut out, &[at]);
            at += 2 * s.len() as u16;
        }
        u16s(&mut out, &[at]);
        sequences.iter().for_each(|s| u16s(&mut out, s));
        align(&mut out);
    }
    for (n, o) in offsets.iter().enumerate() {
        out[20 + n * 4..24 + n * 4].copy_from_slice(&o.to_le_bytes());
    }
    out
}

/// Reads `uchr` data an app hands over.
#[derive(Clone, Copy)]
struct Uchr(*const u8);

impl Uchr {
    fn u16(self, at: usize) -> u16 {
        unsafe { (self.0.add(at) as *const u16).read_unaligned() }
    }
    fn u32(self, at: usize) -> usize {
        unsafe { (self.0.add(at) as *const u32).read_unaligned() as usize }
    }

    /// The five table offsets for a keyboard type, or those of the first one listed.
    fn offsets(self, keyboard_type: u32) -> Option<[usize; 5]> {
        let types = self.u32(8);
        if self.u16(0) & 0xF000 != 0x1000 || types == 0 {
            return None;
        }
        let entry = |i: usize| 12 + i * 28;
        let t = keyboard_type as usize;
        let e = (0..types).map(entry).find(|&e| (self.u32(e)..=self.u32(e + 4)).contains(&t)).unwrap_or(entry(0));
        Some([8, 12, 16, 20, 24].map(|o| self.u32(e + o)))
    }

    fn output(self, [mods, index, ..]: [usize; 5], key: usize, modifiers: usize) -> Option<u16> {
        let table = if modifiers < self.u32(mods + 4) { unsafe { *self.0.add(mods + 8 + modifiers) as usize } } else { self.u16(mods + 2) as usize };
        if key >= self.u16(index + 2) as usize || table >= self.u32(index + 4) {
            return None;
        }
        Some(self.u16(self.u32(index + 8 + table * 4) + key * 2)).filter(|&o| o < 0xFFFE)
    }

    /// Appends the characters an output value (not a state record) stands for.
    fn characters(self, sequences: usize, output: u16, to: &mut Vec<u16>) {
        if output & 0xC000 == 0x8000 && sequences != 0 {
            let n = (output & 0x3FFF) as usize;
            if n < self.u16(sequences + 2) as usize {
                let (a, b) = (self.u16(sequences + 4 + n * 2) as usize, self.u16(sequences + 6 + n * 2) as usize);
                to.extend((a..b).step_by(2).map(|o| self.u16(sequences + o)));
                return;
            }
        }
        if output < 0xFFFE {
            to.push(output);
        }
    }

    fn terminator(self, [_, _, _, terminators, sequences]: [usize; 5], state: u32, to: &mut Vec<u16>) {
        if terminators != 0 && state >= 1 && state <= self.u16(terminators + 2) as u32 {
            self.characters(sequences, self.u16(terminators + 2 + state as usize * 2), to);
        }
    }

    /// One key press: what it types, and the dead-key state after it.
    fn press(self, offsets: [usize; 5], output: u16, state: u32, no_dead_keys: bool) -> (Vec<u16>, u32) {
        let mut out = Vec::new();
        let (records, sequences) = (offsets[2], offsets[4]);
        let is_record = output & 0xC000 == 0x4000 && records != 0 && (output & 0x3FFF) < self.u16(records + 2);
        if !is_record {
            self.terminator(offsets, state, &mut out);
            self.characters(sequences, output, &mut out);
            return (out, 0);
        }
        let r = self.u32(records + 4 + (output & 0x3FFF) as usize * 4);
        let (zero_char, zero_next, count, format) = (self.u16(r), self.u16(r + 2) as u32, self.u16(r + 4) as usize, self.u16(r + 6));
        if state != 0 {
            for n in 0..count {
                match format {
                    1 if self.u16(r + 8 + n * 4) as u32 == state => {
                        self.characters(sequences, self.u16(r + 10 + n * 4), &mut out);
                        return (out, 0);
                    }
                    2 => {
                        let e = r + 8 + n * 8;
                        let (start, range) = (self.u16(e) as u32, unsafe { *self.0.add(e + 2) } as u32);
                        if (start..=start + range).contains(&state) {
                            let by = unsafe { *self.0.add(e + 3) } as u32 * (state - start);
                            let next = self.u16(e + 6) as u32;
                            if next != 0 {
                                return (out, next + by);
                            }
                            self.characters(sequences, self.u16(e + 4).wrapping_add(by as u16), &mut out);
                            return (out, 0);
                        }
                    }
                    _ => {}
                }
            }
            self.terminator(offsets, state, &mut out);
        }
        if zero_next == 0 {
            self.characters(sequences, zero_char, &mut out);
        } else if no_dead_keys {
            self.terminator(offsets, zero_next, &mut out);
        }
        (out, if no_dead_keys { 0 } else { zero_next })
    }
}

#[allow(clippy::too_many_arguments)]
extern "C" fn uc_key_translate(
    layout: *const u8,
    key: u16,
    action: u16,
    modifiers: u32,
    keyboard_type: u32,
    options: u32,
    dead_state: *mut u32,
    max: usize,
    actual: *mut usize,
    chars: *mut u16,
) -> i32 {
    const KEY_UP: u16 = 1;
    const NO_DEAD_KEYS: u32 = 1;
    if layout.is_null() || dead_state.is_null() || actual.is_null() || chars.is_null() {
        return PARAM_ERR;
    }
    unsafe { *actual = 0 };
    let uchr = Uchr(layout);
    let Some(offsets) = uchr.offsets(keyboard_type) else { return PARAM_ERR };
    if action == KEY_UP {
        return NO_ERR;
    }
    let Some(output) = uchr.output(offsets, key as usize, (modifiers & 0xFF) as usize) else { return NO_ERR };
    let (text, next) = uchr.press(offsets, output, unsafe { *dead_state }, options & NO_DEAD_KEYS != 0);
    if text.len() > max {
        return BUFFER_TOO_SMALL;
    }
    unsafe {
        std::ptr::copy_nonoverlapping(text.as_ptr(), chars, text.len());
        (*actual, *dead_state) = (text.len(), next);
    }
    NO_ERR
}

// --- Text Input Sources ---

/// Apple's name and language for a layout, by xkb's description of it.
const LAYOUTS: [(&str, &str, &str); 32] = [
    ("English (US)", "US", "en"), ("English (UK)", "British", "en"), ("English (Australian)", "Australian", "en"),
    ("English (Dvorak)", "Dvorak", "en"), ("English (Colemak)", "Colemak", "en"), ("Irish", "Irish", "en"),
    ("German", "German", "de"), ("German (Austria)", "Austrian", "de"), ("German (Switzerland)", "SwissGerman", "de"),
    ("French", "French", "fr"), ("French (AZERTY)", "French", "fr"), ("French (Canada)", "Canadian-CSA", "fr"),
    ("French (Switzerland)", "SwissFrench", "fr"), ("Belgian", "Belgian", "nl"), ("Dutch", "Dutch", "nl"),
    ("Spanish", "Spanish-ISO", "es"), ("Spanish (Latin American)", "LatinAmerican", "es"), ("Italian", "Italian-Pro", "it"),
    ("Portuguese", "Portuguese", "pt"), ("Portuguese (Brazil)", "Brazilian-ABNT2", "pt-BR"), ("Swedish", "Swedish-Pro", "sv"),
    ("Norwegian", "Norwegian", "nb"), ("Danish", "Danish", "da"), ("Finnish", "Finnish", "fi"), ("Polish", "PolishPro", "pl"),
    ("Czech", "Czech", "cs"), ("Slovak", "Slovak", "sk"), ("Hungarian", "Hungarian", "hu"), ("Turkish", "Turkish-QWERTY-PC", "tr"),
    ("Russian", "Russian", "ru"), ("Ukrainian", "Ukrainian-PC", "uk"), ("Greek", "Greek", "el"),
];

struct Source {
    /// Property values by name; objects that live as long as the source.
    properties: HashMap<&'static str, usize>,
    is_ascii: bool,
}

/// Input sources by address, and the address for each layout and `uchr` data.
#[derive(Default)]
struct Sources {
    by_address: HashMap<usize, Source>,
    known: Vec<(u32, Vec<u8>, usize)>,
}

static SOURCES: Mutex<Option<Sources>> = Mutex::new(None);

fn cf_array(items: &[*mut c_void]) -> *mut c_void {
    let items: Vec<*const c_void> = items.iter().map(|&i| i as *const c_void).collect();
    obuntu_abi_darwin::cf::cf_array_create(std::ptr::null(), items.as_ptr(), items.len() as isize, std::ptr::null())
}

/// The input source for each layout of the desktop's keymap, and the active one's place.
fn sources() -> (Vec<*mut c_void>, usize) {
    let Some((mut kb, active)) = desktop_keyboard() else { return (Vec::new(), 0) };
    let mut guard = SOURCES.lock().unwrap();
    let all = guard.get_or_insert_with(Default::default);
    let list: Vec<*mut c_void> = kb
        .layout_names()
        .into_iter()
        .enumerate()
        .map(|(group, name)| {
            let group = group as u32;
            let tables = read_tables(&mut kb, group);
            let uchr = build_uchr(&tables);
            if let Some(k) = all.known.iter().find(|k| k.0 == group && k.1 == uchr) {
                return k.2 as *mut c_void;
            }
            let known = LAYOUTS.iter().find(|l| l.0 == name);
            let id = known.map_or_else(|| name.chars().filter(|c| c.is_alphanumeric()).collect(), |l| l.1.to_owned());
            let languages: Vec<*mut c_void> = known.iter().map(|l| nsstring_from_str(l.2)).collect();
            let letters = (0..26u8).all(|c| tables[0].contains(&Output::Text(char::from(b'a' + c).to_string())));
            let string = |s: &str| nsstring_from_str(s) as usize;
            let yes = obuntu_abi_darwin::cf::cf_boolean(true) as usize;
            let properties = HashMap::from([
                ("TISPropertyInputSourceID", string(&format!("com.apple.keylayout.{id}"))),
                ("TISPropertyLocalizedName", string(&name)),
                ("TISPropertyInputSourceCategory", string("TISCategoryKeyboardInputSource")),
                ("TISPropertyInputSourceType", string("TISTypeKeyboardLayout")),
                ("TISPropertyInputSourceLanguages", cf_array(&languages) as usize),
                ("TISPropertyUnicodeKeyLayoutData", obuntu_abi_darwin::sysctl::cf_data_create(std::ptr::null(), uchr.as_ptr(), uchr.len() as isize) as usize),
                ("TISPropertyInputSourceIsASCIICapable", obuntu_abi_darwin::cf::cf_boolean(letters) as usize),
                ("TISPropertyInputSourceIsEnableCapable", yes),
                ("TISPropertyInputSourceIsSelectCapable", yes),
                ("TISPropertyInputSourceIsEnabled", yes),
            ]);
            let object = class_createInstance(objc_getClass(c"NSObject".as_ptr()), 0);
            all.by_address.insert(object as usize, Source { properties, is_ascii: letters });
            all.known.push((group, uchr, object as usize));
            object
        })
        .collect();
    let active = (active as usize).min(list.len().saturating_sub(1));
    (list, active)
}

fn with_source<R>(source: *const c_void, f: impl FnOnce(&Source) -> R) -> Option<R> {
    SOURCES.lock().unwrap().as_ref()?.by_address.get(&(source as usize)).map(f)
}

fn retained(source: *mut c_void) -> *mut c_void {
    if source.is_null() { source } else { obuntu_abi_objc::dispatch::objc_retain(source) }
}

extern "C" fn copy_current_source() -> *mut c_void {
    let (list, active) = sources();
    retained(list.get(active).copied().unwrap_or(std::ptr::null_mut()))
}

/// The active layout if it types Latin letters, else the first that does.
extern "C" fn copy_current_ascii_source() -> *mut c_void {
    let (list, active) = sources();
    let ascii = |s: &&*mut c_void| with_source(**s, |s| s.is_ascii).unwrap_or(false);
    let found = list.get(active).filter(ascii).or_else(|| list.iter().find(ascii));
    retained(found.copied().unwrap_or(std::ptr::null_mut()))
}

extern "C" fn get_property(source: *const c_void, key: *const c_void) -> *const c_void {
    let Some(key) = nsstring_to_string(key) else { return std::ptr::null() };
    if key == "TISPropertyInputSourceIsSelected" {
        let (list, active) = sources();
        return obuntu_abi_darwin::cf::cf_boolean(list.get(active).is_some_and(|&s| s as *const c_void == source));
    }
    with_source(source, |s| s.properties.get(key.as_str()).copied()).flatten().unwrap_or(0) as *const c_void
}

fn matches(source: *mut c_void, wanted: *const c_void) -> bool {
    if wanted.is_null() {
        return true;
    }
    obuntu_abi_foundation::collections::nsdict_to_pairs(wanted).unwrap_or_default().into_iter().all(|(k, v)| {
        let have = get_property(source, k);
        have == v as *const c_void || (!have.is_null() && nsstring_to_string(have).is_some_and(|h| nsstring_to_string(v) == Some(h)))
    })
}

/// What a macOS key types in the active layout, with Carbon modifiers.
pub fn text_of_key(key: u16, modifiers: u32) -> String {
    let (list, active) = sources();
    let Some(&source) = list.get(active) else { return String::new() };
    let Some(data) = with_source(source, |s| s.properties["TISPropertyUnicodeKeyLayoutData"]) else { return String::new() };
    let layout = obuntu_abi_darwin::sysctl::cf_data_get_byte_ptr(data as *const c_void);
    let (mut dead, mut n, mut out) = (0u32, 0usize, [0u16; 16]);
    uc_key_translate(layout, key, 0, modifiers, 0, 1, &mut dead, out.len(), &mut n, out.as_mut_ptr());
    String::from_utf16_lossy(&out[..n])
}

/// The first layout that writes a language, the chosen one if it does.
pub(crate) extern "C" fn source_for_language(language: *const c_void) -> *mut c_void {
    let Some(wanted) = nsstring_to_string(language) else { return std::ptr::null_mut() };
    let key = obuntu_abi_foundation::support::text("TISPropertyInputSourceLanguages");
    let writes = |s: *mut c_void| obuntu_abi_foundation::support::list(get_property(s, key) as *mut c_void).into_iter().any(|l| nsstring_to_string(l).is_some_and(|l| l == wanted || l.split('-').next() == Some(&wanted)));
    let (list, active) = sources();
    let chosen = list.get(active).copied();
    retained(chosen.into_iter().chain(list.iter().copied()).find(|&s| writes(s)).unwrap_or(std::ptr::null_mut()))
}

/// `TISCreateInputSourceList(properties, includeAllInstalled)`: the layouts in the keymap are
/// the ones installed.
extern "C" fn create_source_list(wanted: *const c_void, _all_installed: bool) -> *mut c_void {
    cf_array(&sources().0.into_iter().filter(|&s| matches(s, wanted)).collect::<Vec<_>>())
}

extern "C" fn create_ascii_source_list() -> *mut c_void {
    cf_array(&sources().0.into_iter().filter(|&s| with_source(s, |s| s.is_ascii).unwrap_or(false)).collect::<Vec<_>>())
}

/// Apps cannot change the desktop's layout: selecting succeeds for the active one only.
extern "C" fn select_source(source: *const c_void) -> i32 {
    let (list, active) = sources();
    if list.get(active).is_some_and(|&s| s as *const c_void == source) { NO_ERR } else { PARAM_ERR }
}

/// Which of the three shapes a keyboard type has: `kKeyboardANSI` or `kKeyboardISO` here.
extern "C" fn layout_type(kind: i16) -> u32 {
    u32::from_be_bytes(if kind == 41 { *b"ISO " } else { *b"ANSI" })
}
/// Gestalt keyboard types: 40 is an ANSI keyboard and 41 an ISO one, which has a key more.
extern "C" fn keyboard_type() -> u8 {
    let ansi = desktop_keyboard().is_none_or(|(kb, group)| {
        let name = kb.layout_names().into_iter().nth(group as usize).unwrap_or_default();
        name.starts_with("English (") && name != "English (UK)"
    });
    if ansi { 40 } else { 41 }
}

static SECURE_INPUT: AtomicI32 = AtomicI32::new(0);

/// Wayland already keeps other programs from reading an app's keys; this only keeps count.
extern "C" fn enable_secure_input() -> i32 {
    SECURE_INPUT.fetch_add(1, Ordering::Relaxed);
    NO_ERR
}
extern "C" fn disable_secure_input() -> i32 {
    let _ = SECURE_INPUT.try_update(Ordering::Relaxed, Ordering::Relaxed, |n| (n > 0).then_some(n - 1));
    NO_ERR
}
extern "C" fn is_secure_input() -> u8 {
    (SECURE_INPUT.load(Ordering::Relaxed) > 0) as u8
}

pub fn symbols() -> [(&'static str, usize); 15] {
    [
        ("_UCKeyTranslate", uc_key_translate as *const () as usize),
        ("_TISCopyCurrentKeyboardInputSource", copy_current_source as *const () as usize),
        ("_TISCopyCurrentKeyboardLayoutInputSource", copy_current_source as *const () as usize),
        ("_TISCopyCurrentASCIICapableKeyboardInputSource", copy_current_ascii_source as *const () as usize),
        ("_TISCopyCurrentASCIICapableKeyboardLayoutInputSource", copy_current_ascii_source as *const () as usize),
        ("_TISGetInputSourceProperty", get_property as *const () as usize),
        ("_TISCreateInputSourceList", create_source_list as *const () as usize),
        ("_TISCreateASCIICapableInputSourceList", create_ascii_source_list as *const () as usize),
        ("_TISSelectInputSource", select_source as *const () as usize),
        ("_KBGetLayoutType", layout_type as *const () as usize),
        ("_LMGetKbdType", keyboard_type as *const () as usize),
        ("_LMGetKbdLast", keyboard_type as *const () as usize),
        ("_EnableSecureEventInput", enable_secure_input as *const () as usize),
        ("_DisableSecureEventInput", disable_secure_input as *const () as usize),
        ("_IsSecureEventInputEnabled", is_secure_input as *const () as usize),
    ]
}

/// The names of the desktop's keyboard layouts, as input sources.
pub(crate) fn source_names() -> Vec<String> {
    let all = create_source_list(std::ptr::null(), false);
    let names = obuntu_abi_foundation::collections::nsarray_to_vec(all).unwrap_or_default().into_iter().map(source_name).collect();
    obuntu_abi_darwin::sysctl::cf_release(all);
    names
}
pub(crate) fn current_source_name() -> String {
    source_name(copy_current_source())
}
fn source_name(source: *mut c_void) -> String {
    let sources = SOURCES.lock().unwrap_or_else(|e| e.into_inner());
    let id = sources.as_ref().and_then(|s| s.by_address.get(&(source as usize))?.properties.get("TISPropertyInputSourceID").copied());
    id.and_then(|i| nsstring_to_string(i as *const c_void)).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn typing(layout: &str) -> Option<impl FnMut(u16, u32) -> String> {
        let mut kb = Keyboard::named(layout)?;
        let uchr = build_uchr(&read_tables(&mut kb, 0));
        let mut dead = 0u32;
        Some(move |key: u16, modifiers: u32| {
            let (mut n, mut out) = (0usize, [0u16; 8]);
            assert_eq!(uc_key_translate(uchr.as_ptr(), key, 0, modifiers, 40, 0, &mut dead, 8, &mut n, out.as_mut_ptr()), NO_ERR);
            String::from_utf16_lossy(&out[..n])
        })
    }

    #[test]
    fn keys_type_what_the_layout_says() {
        crate::init_appkit_classes();
        let Some(mut us) = typing("us") else { return };
        assert_eq!([us(0x00, 0), us(0x00, 2), us(0x00, 4), us(0x13, 2), us(0x24, 0)], ["a", "A", "A", "@", "\r"]);
        assert_eq!(us(0x08, 0x10), "\u{3}");
        let mut gb = typing("gb").unwrap();
        assert_eq!([gb(0x13, 2), gb(0x14, 2), gb(0x15, 8)], ["\"", "£", "€"]);
        // German: Y and Z trade places, and the key left of backspace waits for a letter.
        let mut de = typing("de").unwrap();
        assert_eq!([de(0x10, 0), de(0x06, 0)], ["z", "y"]);
        assert_eq!([de(0x18, 0), de(0x0E, 0)], ["", "é"]);
        assert_eq!([de(0x18, 0), de(0x0B, 0)], ["", "´b"]);
        assert_eq!([de(0x18, 0), de(0x18, 0), de(0x0E, 0)], ["", "´", "e"]);
    }

    #[test]
    fn the_desktop_layout_is_an_input_source() {
        crate::init_appkit_classes();
        let current = copy_current_source();
        if current.is_null() {
            return;
        }
        assert_eq!(copy_current_source(), current, "the same layout is the same source");
        let get = |k: &str| get_property(current, nsstring_from_str(k));
        assert!(nsstring_to_string(get("TISPropertyInputSourceID")).unwrap().starts_with("com.apple.keylayout."));
        assert!(!get("TISPropertyUnicodeKeyLayoutData").is_null());
        assert!(get("NoSuchProperty").is_null());
        assert_eq!(select_source(current), NO_ERR);
        assert!(matches!(keyboard_type(), 40 | 41));
    }
}
