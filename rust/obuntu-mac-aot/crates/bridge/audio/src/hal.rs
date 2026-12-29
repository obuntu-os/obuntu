//! CoreAudio HAL: AudioObject*/AudioDevice* over the audio backend.

use super::backend::{self, AggregateSpec, Device, OpenSpec, Stream, StreamIo};
use super::types::*;
use crate::cf::{self, CFTypeRef};
use crate::guest;
use std::collections::{HashMap, VecDeque};
use std::ffi::c_void;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

pub const SYSTEM_OBJECT: u32 = 1;
pub const PLUGIN_OBJECT: u32 = 2;

const WILD: u32 = fourcc(b"****");
const ELEM_WILD: u32 = 0xffff_ffff;
pub const SCOPE_GLOBAL: u32 = fourcc(b"glob");
pub const SCOPE_INPUT: u32 = fourcc(b"inpt");
pub const SCOPE_OUTPUT: u32 = fourcc(b"outp");

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    System,
    Plugin,
    Device(u32),
    Stream(u32, bool), // device id, is_input
}

fn kind_of(obj: u32) -> Option<Kind> {
    match obj {
        SYSTEM_OBJECT => Some(Kind::System),
        PLUGIN_OBJECT => Some(Kind::Plugin),
        _ => {
            let ds = backend::devices();
            for d in &ds {
                if d.id == obj {
                    return Some(Kind::Device(obj));
                }
                if obj == d.id + 1 && d.out_ch > 0 {
                    return Some(Kind::Stream(d.id, false));
                }
                if obj == d.id + 2 && d.in_ch > 0 {
                    return Some(Kind::Stream(d.id, true));
                }
            }
            None
        }
    }
}

fn cfstr(s: &str) -> Vec<u8> {
    let p = cf::str_new(s);
    (p as u64).to_ne_bytes().to_vec()
}

fn u32s(v: &[u32]) -> Vec<u8> {
    v.iter().flat_map(|x| x.to_ne_bytes()).collect()
}

/// Buffer size and rates this process asked for. As on macOS the I/O buffer size is per
/// process; PipeWire resamples each client, so a nominal rate is honoured per process too
/// instead of forcing the whole graph (and every other app) to it.
static BUFFER_OVERRIDE: AtomicU64 = AtomicU64::new(0);
static RATE_OVERRIDE: Mutex<Vec<(u32, f64)>> = Mutex::new(Vec::new());

/// The HAL's buffer frame size: what the process asked for, else the graph quantum.
pub fn buffer_frames() -> u32 {
    let own = BUFFER_OVERRIDE.load(Ordering::SeqCst) as u32;
    if own > 0 {
        return own;
    }
    if !backend::using_pipewire() {
        return 512;
    }
    let number = |key: &str| super::pw::setting(key).and_then(|v| v.parse::<u32>().ok()).filter(|v| *v > 0);
    number("clock.force-quantum").or_else(|| number("clock.quantum")).unwrap_or(1024)
}

fn buffer_frame_range() -> (u32, u32) {
    let number = |key: &str, default: u32| super::pw::setting(key).and_then(|v| v.parse::<u32>().ok()).unwrap_or(default);
    if backend::using_pipewire() { (number("clock.min-quantum", 32), number("clock.max-quantum", 2048)) } else { (32, 4096) }
}
static PROCESS_MAIN: AtomicU64 = AtomicU64::new(1);

pub const RATES: [f64; 9] = [8000.0, 16000.0, 24000.0, 32000.0, 44100.0, 48000.0, 88200.0, 96000.0, 192000.0];

pub fn nominal_rate(d: &Device) -> f64 {
    if let Some((_, r)) = lock(&RATE_OVERRIDE).iter().find(|(i, _)| *i == d.id) {
        return *r;
    }
    if d.null {
        return d.rate;
    }
    let number = |key: &str| super::pw::setting(key).and_then(|v| v.parse::<f64>().ok()).filter(|v| *v > 0.0);
    number("clock.force-rate").or_else(|| number("clock.rate")).unwrap_or(d.rate)
}

fn stream_format(d: &Device, input: bool) -> Asbd {
    let ch = if input { d.in_ch } else { d.out_ch };
    Asbd::pcm_f32(nominal_rate(d), ch.max(1), true)
}

fn ranged_formats(d: &Device, input: bool) -> Vec<u8> {
    let ch = if input { d.in_ch } else { d.out_ch };
    let mut out = Vec::new();
    for r in RATES {
        let a = Asbd::pcm_f32(r, ch.max(1), true);
        out.extend(bytes_of(&a));
        out.extend(bytes_of(&ValueRange { min: r, max: r }));
    }
    out
}

/// A property value and whether it can be set.
fn property(obj: u32, a: PropAddr, qual: &[u8]) -> Option<(Vec<u8>, bool)> {
    let kind = kind_of(obj)?;
    let (sel, scope) = (a.selector, a.scope);
    // properties every object has
    match sel {
        s if s == fourcc(b"bcls") => {
            let c = match kind {
                Kind::System => fourcc(b"aobj"),
                Kind::Plugin => fourcc(b"aobj"),
                Kind::Device(id) if backend::aggregate_spec(id).is_some() => fourcc(b"adev"),
                Kind::Device(_) => fourcc(b"aobj"),
                Kind::Stream(..) => fourcc(b"aobj"),
            };
            return Some((u32s(&[c]), false));
        }
        s if s == fourcc(b"clas") => {
            let c = match kind {
                Kind::System => fourcc(b"asys"),
                Kind::Plugin => fourcc(b"aplg"),
                Kind::Device(id) if backend::aggregate_spec(id).is_some() => fourcc(b"aagg"),
                Kind::Device(_) => fourcc(b"adev"),
                Kind::Stream(..) => fourcc(b"astr"),
            };
            return Some((u32s(&[c]), false));
        }
        s if s == fourcc(b"stdv") => {
            let o = match kind {
                Kind::System => 0,
                Kind::Plugin => SYSTEM_OBJECT,
                Kind::Device(_) => PLUGIN_OBJECT,
                Kind::Stream(d, _) => d,
            };
            return Some((u32s(&[o]), false));
        }
        s if s == fourcc(b"ownd") => {
            let v = match kind {
                Kind::Device(id) => {
                    let d = backend::device(id)?;
                    let mut v = Vec::new();
                    if d.out_ch > 0 && scope != SCOPE_INPUT {
                        v.push(id + 1);
                    }
                    if d.in_ch > 0 && scope != SCOPE_OUTPUT {
                        v.push(id + 2);
                    }
                    v
                }
                Kind::System => vec![PLUGIN_OBJECT],
                _ => vec![],
            };
            return Some((u32s(&v), false));
        }
        s if s == fourcc(b"lnam") => {
            let n = match kind {
                Kind::System => "Obuntu Audio".to_string(),
                Kind::Plugin => "Obuntu PipeWire plug-in".to_string(),
                Kind::Device(id) => backend::device(id)?.name,
                Kind::Stream(id, input) => format!("{} {}", backend::device(id)?.name, if input { "input" } else { "output" }),
            };
            return Some((cfstr(&n), false));
        }
        s if s == fourcc(b"lmak") => return Some((cfstr("Obuntu"), false)),
        s if s == fourcc(b"ctrl") => return Some((Vec::new(), false)),
        _ => {}
    }
    match kind {
        Kind::System => system_prop(a, qual),
        Kind::Plugin => {
            if sel == fourcc(b"dev#") {
                let ids: Vec<u32> = backend::devices().iter().map(|d| d.id).collect();
                return Some((u32s(&ids), false));
            }
            if sel == fourcc(b"piid") {
                return Some((cfstr("com.apple.audio.CoreAudio"), false));
            }
            None
        }
        Kind::Device(id) => device_prop(&backend::device(id)?, a, qual),
        Kind::Stream(id, input) => stream_prop(&backend::device(id)?, input, a),
    }
}

fn system_prop(a: PropAddr, qual: &[u8]) -> Option<(Vec<u8>, bool)> {
    let sel = a.selector;
    let one = |v: u32, w: bool| Some((u32s(&[v]), w));
    match &sel.to_be_bytes() {
        b"dev#" => {
            let ids: Vec<u32> = backend::devices().iter().map(|d| d.id).collect();
            Some((u32s(&ids), false))
        }
        b"dIn " => one(backend::default_input(), true),
        b"dOut" | b"sOut" => one(backend::default_output(), true),
        b"uidd" => {
            if qual.len() < 8 {
                return Some((u32s(&[0]), false));
            }
            let p = u64::from_ne_bytes(qual[..8].try_into().ok()?) as CFTypeRef;
            let uid = cf::str_text(p)?;
            one(backend::devices().iter().find(|d| d.uid == uid).map(|d| d.id).unwrap_or(0), false)
        }
        b"duid" => Some((vec![0u8; std::mem::size_of::<AudioValueTranslation>()], false)),
        b"plg#" => Some((u32s(&[PLUGIN_OBJECT]), false)),
        b"bidp" => one(PLUGIN_OBJECT, false),
        b"tmg#" | b"clk#" => Some((Vec::new(), false)),
        b"mast" => one(PROCESS_MAIN.load(Ordering::SeqCst) as u32, true),
        _ => None,
    }
}

fn device_prop(d: &Device, a: PropAddr, _qual: &[u8]) -> Option<(Vec<u8>, bool)> {
    let (sel, scope, elem) = (a.selector, a.scope, a.element);
    let in_scope_out = scope == SCOPE_OUTPUT || scope == SCOPE_GLOBAL;
    let in_scope_in = scope == SCOPE_INPUT || scope == SCOPE_GLOBAL;
    let has_out = d.out_ch > 0;
    let has_in = d.in_ch > 0;
    let one = |v: u32, w: bool| Some((u32s(&[v]), w));
    let input_dir = scope == SCOPE_INPUT || (scope == SCOPE_GLOBAL && !has_out);
    match &sel.to_be_bytes() {
        b"uid " => Some((cfstr(&d.uid), false)),
        b"tran" => one(d.transport, false),
        b"akin" => Some((u32s(&[d.id]), false)),
        b"livn" => one(1, false),
        b"goin" | b"gone" => one(u32::from(backend::running(d.id) > 0), false),
        b"dflt" => one(u32::from((has_out && scope != SCOPE_INPUT) || (has_in && scope != SCOPE_OUTPUT)), false),
        b"sflt" => one(u32::from(has_out && scope != SCOPE_INPUT), false),
        // PipeWire keeps one graph cycle queued at the device and needs no safety margin on top.
        b"ltnc" => one(buffer_frames(), false),
        b"saft" => one(0, false),
        b"hidn" => one(0, false),
        b"stm#" => {
            let mut v = Vec::new();
            if has_out && in_scope_out {
                v.push(d.id + 1);
            }
            if has_in && in_scope_in {
                v.push(d.id + 2);
            }
            Some((u32s(&v), false))
        }
        b"nsrt" | b"asrt" => Some((f64_bytes(nominal_rate(d)), sel == fourcc(b"nsrt"))),
        b"nsr#" => {
            let mut out = Vec::new();
            for r in RATES {
                out.extend(bytes_of(&ValueRange { min: r, max: r }));
            }
            Some((out, false))
        }
        b"fsiz" => one(buffer_frames(), true),
        b"fsz#" => {
            let (min, max) = buffer_frame_range();
            let (min, max) = (min as f64, max as f64);
            Some((bytes_of(&ValueRange { min, max }), false))
        }
        b"vfsz" => one(0, false),
        b"slay" => {
            let ch = if scope == SCOPE_INPUT { d.in_ch } else if scope == SCOPE_OUTPUT { d.out_ch } else { d.out_ch.max(d.in_ch) };
            if ch == 0 {
                return Some((u32s(&[0, 0]), false));
            }
            let mut v = u32s(&[1, 0]);
            v.extend(u32s(&[ch, 0]));
            v.extend(0u64.to_ne_bytes());
            Some((v, false))
        }
        b"dch2" => Some((u32s(&[1, 2]), false)),
        b"srnd" => {
            let ch = if scope == SCOPE_INPUT { d.in_ch } else if scope == SCOPE_OUTPUT { d.out_ch } else { d.out_ch.max(d.in_ch) }.max(1);
            let tag: u32 = match ch {
                1 => (100 << 16) | 1,
                2 => (101 << 16) | 2,
                _ => (147 << 16) | ch,
            };
            let mut out = vec![0u8; 32];
            out[0..4].copy_from_slice(&tag.to_ne_bytes());
            Some((out, false))
        }
        b"sfmt" | b"pft " => {
            let ch = if input_dir { d.in_ch } else { d.out_ch };
            if ch == 0 {
                return None;
            }
            Some((bytes_of(&stream_format(d, input_dir)), true))
        }
        b"sfm#" | b"sfma" | b"pfta" => {
            let ch = if input_dir { d.in_ch } else { d.out_ch };
            if ch == 0 {
                return None;
            }
            Some((ranged_formats(d, input_dir), false))
        }
        b"vols" | b"volm" | b"vold" => {
            let ch = if scope == SCOPE_INPUT { d.in_ch } else { d.out_ch };
            if ch == 0 || (scope == SCOPE_GLOBAL && elem != 0) || elem > ch {
                return None;
            }
            let s = d.volume;
            if &sel.to_be_bytes() == b"vold" {
                let db = if s <= 0.0 { -96.0 } else { 20.0 * s.log10() };
                Some((f32_bytes(db), true))
            } else {
                Some((f32_bytes(s), true))
            }
        }
        b"mute" => {
            let ch = if scope == SCOPE_INPUT { d.in_ch } else { d.out_ch };
            if ch == 0 || scope == SCOPE_GLOBAL {
                return None;
            }
            one(u32::from(d.mute), true)
        }
        b"plug" => one(PLUGIN_OBJECT, false),
        b"name" => {
            let mut v = d.name.clone().into_bytes();
            v.push(0);
            Some((v, false))
        }
        b"makr" => Some((cfstr(&d.mfr), false)),
        b"lmod" => Some((cfstr(&d.name), false)),
        b"grup" => {
            let agg = backend::aggregate_spec(d.id)?;
            let strs: Vec<CFTypeRef> = agg.sub_uids.iter().map(|u| cf::str_new(u)).collect();
            let arr = cf::arr_new(&strs);
            for s in strs {
                cf::release(s);
            }
            Some(((arr as u64).to_ne_bytes().to_vec(), true))
        }
        b"agrp" => {
            let agg = backend::aggregate_spec(d.id)?;
            let ds = backend::devices();
            let ids: Vec<u32> = agg.sub_uids.iter().filter_map(|u| ds.iter().find(|x| &x.uid == u).map(|x| x.id)).collect();
            Some((u32s(&ids), false))
        }
        b"acom" => {
            let agg = backend::aggregate_spec(d.id)?;
            let dict = build_composition_dict(&agg);
            Some(((dict as u64).to_ne_bytes().to_vec(), true))
        }
        b"amst" | b"apcd" => {
            let agg = backend::aggregate_spec(d.id)?;
            Some((cfstr(&agg.main_uid), true))
        }
        _ => None,
    }
}

/// `kAudioStreamTerminalType*` for a device's stream.
fn terminal_type(d: &Device, input: bool) -> u32 {
    match (d.transport, input) {
        (backend::TRANSPORT_HDMI, false) => fourcc(b"hdmi"),
        (backend::TRANSPORT_BLUETOOTH, false) => fourcc(b"hdph"),
        (backend::TRANSPORT_BUILTIN | backend::TRANSPORT_USB, false) => fourcc(b"spkr"),
        (backend::TRANSPORT_BUILTIN | backend::TRANSPORT_USB | backend::TRANSPORT_BLUETOOTH, true) => fourcc(b"micr"),
        _ => fourcc(b"line"),
    }
}

fn stream_prop(d: &Device, input: bool, a: PropAddr) -> Option<(Vec<u8>, bool)> {
    let one = |v: u32, w: bool| Some((u32s(&[v]), w));
    match &a.selector.to_be_bytes() {
        b"sdir" => one(u32::from(input), false),
        b"term" => one(terminal_type(d, input), false),
        b"schn" => one(1, false),
        b"ltnc" => one(0, false),
        b"sact" => one(1, false),
        b"sfmt" | b"pft " => Some((bytes_of(&stream_format(d, input)), true)),
        b"sfma" | b"pfta" => Some((ranged_formats(d, input), false)),
        _ => None,
    }
}

// ------------------------------------------------------------------ listeners

struct Listener {
    obj: u32,
    addr: PropAddr,
    func: u64,
    client: u64,
    block: u64,
    queue: u64,
}
static LISTENERS: Mutex<Vec<Listener>> = Mutex::new(Vec::new());

fn matches(l: &PropAddr, sel: u32, scope: u32, elem: u32) -> bool {
    (l.selector == WILD || l.selector == sel) && (l.scope == WILD || l.scope == scope || scope == WILD) && (l.element == ELEM_WILD || l.element == elem || elem == ELEM_WILD)
}

/// Tell registered listeners that these properties of `obj` changed.
pub fn fire(obj: u32, props: &[(u32, u32, u32)]) {
    let ls: Vec<(u64, u64, u64, u64, u32, PropAddr)> = lock(&LISTENERS).iter().filter(|l| l.obj == obj).map(|l| (l.func, l.client, l.block, l.queue, l.obj, l.addr)).collect();
    for (func, client, block, queue, o, addr) in ls {
        let hits: Vec<PropAddr> = props.iter().filter(|(s, sc, e)| matches(&addr, *s, *sc, *e)).map(|(s, sc, e)| PropAddr { selector: *s, scope: *sc, element: *e }).collect();
        if hits.is_empty() {
            continue;
        }
        if func != 0 {
            guest::call(func, &[o as u64, hits.len() as u64, hits.as_ptr() as u64, client]);
        } else if block != 0 {
            deliver_to_block(block, queue, hits);
        }
    }
}

/// Runs a listener block on the queue it was registered with (directly when it has none).
fn deliver_to_block(block: u64, queue: u64, hits: Vec<PropAddr>) {
    if queue == 0 {
        guest::call_block(block, &[hits.len() as u64, hits.as_ptr() as u64]);
        return;
    }
    let block = guest::copy_block(block);
    guest::run_on(queue, move || {
        guest::call_block(block, &[hits.len() as u64, hits.as_ptr() as u64]);
        guest::release_block(block);
    });
}

static KNOWN_DEVICES: Mutex<Vec<u32>> = Mutex::new(Vec::new());

/// Device ids that existed at the previous device-list change and are gone now.
fn vanished_devices() -> Vec<u32> {
    let now: Vec<u32> = backend::devices().iter().map(|d| d.id).collect();
    let before = std::mem::replace(&mut *lock(&KNOWN_DEVICES), now.clone());
    before.into_iter().filter(|id| !now.contains(id)).collect()
}

fn on_change(c: super::pw::Change) {
    use super::pw::Change::*;
    // PipeWire's loop thread runs this; listeners expect Mac TSD.
    crate::guest::attach_thread();
    match c {
        Devices => {
            for gone in vanished_devices() {
                fire(gone, &[(fourcc(b"livn"), SCOPE_GLOBAL, 0)]);
            }
            fire(SYSTEM_OBJECT, &[(fourcc(b"dev#"), SCOPE_GLOBAL, 0)]);
        }
        DefaultOutput => fire(SYSTEM_OBJECT, &[(fourcc(b"dOut"), SCOPE_GLOBAL, 0), (fourcc(b"sOut"), SCOPE_GLOBAL, 0)]),
        DefaultInput => fire(SYSTEM_OBJECT, &[(fourcc(b"dIn "), SCOPE_GLOBAL, 0)]),
        // The graph's clock rate and quantum are shared by every device on it.
        Settings => {
            for d in backend::devices().into_iter().filter(|d| !d.null) {
                fire(d.id, &[(fourcc(b"nsrt"), SCOPE_GLOBAL, 0), (fourcc(b"fsiz"), SCOPE_GLOBAL, 0)]);
            }
        }
        Volume(node) => {
            if let Some(d) = backend::devices().into_iter().find(|d| d.node_id == node) {
                let scope = if d.out_ch > 0 { SCOPE_OUTPUT } else { SCOPE_INPUT };
                fire(d.id, &[(fourcc(b"vols"), scope, 0), (fourcc(b"mute"), scope, 0)]);
            }
        }
    }
}

pub fn init_hooks() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        vanished_devices();
    });
    super::pw::set_change_hook(on_change);
}

// ------------------------------------------------------------------ C entry points

unsafe fn addr_of(a: *const PropAddr) -> Option<PropAddr> {
    if a.is_null() {
        None
    } else {
        Some(*a)
    }
}

pub unsafe extern "C" fn AudioObjectHasProperty(obj: u32, a: *const PropAddr) -> u8 {
    let Some(a) = addr_of(a) else { return 0 };
    u8::from(property(obj, a, &[]).is_some())
}

pub unsafe extern "C" fn AudioObjectIsPropertySettable(obj: u32, a: *const PropAddr, out: *mut u8) -> OSStatus {
    let Some(a) = addr_of(a) else { return HW_UNKNOWN_PROPERTY };
    if kind_of(obj).is_none() {
        return HW_BAD_OBJECT;
    }
    match property(obj, a, &[]) {
        Some((_, w)) => {
            if !out.is_null() {
                *out = u8::from(w);
            }
            NO_ERR
        }
        None => HW_UNKNOWN_PROPERTY,
    }
}

pub unsafe extern "C" fn AudioObjectGetPropertyDataSize(obj: u32, a: *const PropAddr, qsize: u32, qual: *const u8, out: *mut u32) -> OSStatus {
    let Some(a) = addr_of(a) else { return HW_UNKNOWN_PROPERTY };
    if kind_of(obj).is_none() {
        return HW_BAD_OBJECT;
    }
    let q: &[u8] = if qual.is_null() { &[] } else { std::slice::from_raw_parts(qual, qsize as usize) };
    match property(obj, a, q) {
        Some((v, _)) => {
            if !out.is_null() {
                *out = v.len() as u32;
            }
            NO_ERR
        }
        None => HW_UNKNOWN_PROPERTY,
    }
}

pub unsafe extern "C" fn AudioObjectGetPropertyData(obj: u32, a: *const PropAddr, qsize: u32, qual: *const u8, size: *mut u32, data: *mut u8) -> OSStatus {
    let Some(a) = addr_of(a) else { return HW_UNKNOWN_PROPERTY };
    if kind_of(obj).is_none() {
        return HW_BAD_OBJECT;
    }
    if size.is_null() || data.is_null() {
        return HW_BAD_PROPERTY_SIZE;
    }
    // kAudioHardwarePropertyDeviceForUID ('duid') uses an in-out AudioValueTranslation buffer.
    if obj == SYSTEM_OBJECT && &a.selector.to_be_bytes() == b"duid" {
        let need = std::mem::size_of::<AudioValueTranslation>();
        if (*size as usize) < need {
            return HW_BAD_PROPERTY_SIZE;
        }
        let avt = &mut *(data as *mut AudioValueTranslation);
        let mut dev_id = 0u32;
        if !avt.in_data.is_null() && avt.in_size as usize >= 8 {
            let cf_str = *(avt.in_data as *const CFTypeRef);
            if let Some(uid) = cf::str_text(cf_str) {
                dev_id = backend::devices().iter().find(|d| d.uid == uid).map(|d| d.id).unwrap_or(0);
            }
        }
        if !avt.out_data.is_null() && avt.out_size >= 4 {
            *(avt.out_data as *mut u32) = dev_id;
            avt.out_size = 4;
        }
        *size = need as u32;
        return NO_ERR;
    }
    let q: &[u8] = if qual.is_null() { &[] } else { std::slice::from_raw_parts(qual, qsize as usize) };
    let Some((v, _)) = property(obj, a, q) else { return HW_UNKNOWN_PROPERTY };
    let cap = *size as usize;
    let sel_array = matches!(&a.selector.to_be_bytes(), b"dev#" | b"stm#" | b"nsr#" | b"sfm#" | b"sfma" | b"pfta" | b"plg#" | b"ownd" | b"ctrl" | b"akin" | b"agrp");
    if cap < v.len() {
        if sel_array && cap >= 4 {
            // arrays: fill what fits
            let n = cap / 4 * 4;
            std::ptr::copy_nonoverlapping(v.as_ptr(), data, n.min(v.len()));
            *size = n.min(v.len()) as u32;
            return NO_ERR;
        }
        // release the CF object we made for nothing
        if matches!(&a.selector.to_be_bytes(), b"uid " | b"lnam" | b"muid" | b"makr" | b"lmod" | b"grup" | b"acom" | b"amst" | b"apcd" | b"piid") && v.len() == 8 {
            cf::release(u64::from_ne_bytes(v[..8].try_into().unwrap_or([0; 8])) as CFTypeRef);
        }
        return HW_BAD_PROPERTY_SIZE;
    }
    std::ptr::copy_nonoverlapping(v.as_ptr(), data, v.len());
    *size = v.len() as u32;
    NO_ERR
}

pub unsafe extern "C" fn AudioObjectSetPropertyData(obj: u32, a: *const PropAddr, _qsize: u32, _qual: *const u8, size: u32, data: *const u8) -> OSStatus {
    let Some(a) = addr_of(a) else { return HW_UNKNOWN_PROPERTY };
    let Some(kind) = kind_of(obj) else { return HW_BAD_OBJECT };
    let Some((cur, settable)) = property(obj, a, &[]) else { return HW_UNKNOWN_PROPERTY };
    if matches!(&a.selector.to_be_bytes(), b"uid " | b"lnam" | b"muid" | b"makr" | b"lmod" | b"grup" | b"acom" | b"amst" | b"apcd" | b"piid") && cur.len() == 8 {
        cf::release(u64::from_ne_bytes(cur[..8].try_into().unwrap_or([0; 8])) as CFTypeRef);
    }
    if !settable {
        return HW_UNSUPPORTED;
    }
    if data.is_null() || size == 0 {
        return HW_BAD_PROPERTY_SIZE;
    }
    let bytes = std::slice::from_raw_parts(data, size as usize);
    let f32v = || -> Option<f32> { bytes.get(..4).map(|b| f32::from_ne_bytes([b[0], b[1], b[2], b[3]])) };
    let u32v = || -> Option<u32> { bytes.get(..4).map(|b| u32::from_ne_bytes([b[0], b[1], b[2], b[3]])) };
    match (&a.selector.to_be_bytes(), kind) {
        (b"dOut" | b"sOut", Kind::System) => {
            let Some(id) = u32v() else { return HW_BAD_PROPERTY_SIZE };
            if !backend::set_default(id, true) {
                return HW_ILLEGAL_OPERATION;
            }
        }
        (b"dIn ", Kind::System) => {
            let Some(id) = u32v() else { return HW_BAD_PROPERTY_SIZE };
            if !backend::set_default(id, false) {
                return HW_ILLEGAL_OPERATION;
            }
        }
        (b"vols" | b"volm" | b"vold", Kind::Device(id)) => {
            let Some(v) = f32v() else { return HW_BAD_PROPERTY_SIZE };
            let v = if &a.selector.to_be_bytes() == b"vold" { 10f32.powf(v / 20.0) } else { v };
            if !backend::set_volume(id, v) {
                return HW_ILLEGAL_OPERATION;
            }
        }
        (b"mute", Kind::Device(id)) => {
            let Some(v) = u32v() else { return HW_BAD_PROPERTY_SIZE };
            if !backend::set_mute(id, v != 0) {
                return HW_ILLEGAL_OPERATION;
            }
        }
        (b"nsrt", Kind::Device(id)) => {
            let Some(b) = bytes.get(..8) else { return HW_BAD_PROPERTY_SIZE };
            let r = f64::from_ne_bytes(b.try_into().unwrap_or([0; 8]));
            if !RATES.contains(&r) {
                return HW_ILLEGAL_OPERATION;
            }
            {
                let mut g = lock(&RATE_OVERRIDE);
                g.retain(|(i, _)| *i != id);
                g.push((id, r));
            }
            fire(id, &[(fourcc(b"nsrt"), SCOPE_GLOBAL, 0)]);
        }
        (b"fsiz", _) => {
            let Some(v) = u32v() else { return HW_BAD_PROPERTY_SIZE };
            let (min, max) = buffer_frame_range();
            BUFFER_OVERRIDE.store(v.clamp(min, max) as u64, Ordering::SeqCst);
            for d in backend::devices() {
                fire(d.id, &[(fourcc(b"fsiz"), SCOPE_GLOBAL, 0)]);
            }
        }
        // The device converts any rate it runs at, so a stream format is accepted when only
        // the rate differs from the current one; the rate is the device's nominal rate.
        (b"sfmt" | b"pft ", Kind::Device(_) | Kind::Stream(..)) => {
            let Some(want) = read_struct::<Asbd>(data, size as usize) else { return HW_BAD_PROPERTY_SIZE };
            let (id, input) = match kind {
                Kind::Stream(id, input) => (id, input),
                Kind::Device(id) => (id, a.scope == SCOPE_INPUT),
                _ => return HW_BAD_OBJECT,
            };
            let Some(d) = backend::device(id) else { return HW_BAD_DEVICE };
            let have = stream_format(&d, input);
            if (Asbd { rate: have.rate, ..want }) != have {
                return HW_UNSUPPORTED_FORMAT;
            }
            if (want.rate - have.rate).abs() > 0.5 {
                let nsrt = PropAddr { selector: fourcc(b"nsrt"), scope: SCOPE_GLOBAL, element: 0 };
                return AudioObjectSetPropertyData(id, &nsrt, 0, std::ptr::null(), 8, &want.rate as *const f64 as *const u8);
            }
        }
        (b"mast", _) => {
            if let Some(v) = u32v() {
                PROCESS_MAIN.store(v as u64, Ordering::SeqCst);
            }
        }
        (b"amst" | b"apcd", Kind::Device(id)) => {
            let Some(b) = bytes.get(..8) else { return HW_BAD_PROPERTY_SIZE };
            let s = u64::from_ne_bytes(b.try_into().unwrap_or([0; 8])) as CFTypeRef;
            let Some(uid) = cf::str_text(s) else { return HW_ILLEGAL_OPERATION };
            if !backend::set_aggregate_main(id, uid) {
                return HW_ILLEGAL_OPERATION;
            }
            fire(id, &[(a.selector, SCOPE_GLOBAL, 0)]);
        }
        (b"grup", Kind::Device(id)) => {
            let Some(b) = bytes.get(..8) else { return HW_BAD_PROPERTY_SIZE };
            let arr = u64::from_ne_bytes(b.try_into().unwrap_or([0; 8])) as CFTypeRef;
            if !cf::is_array(arr) {
                return HW_ILLEGAL_OPERATION;
            }
            let uids: Vec<String> = cf::arr_values(arr).into_iter().filter_map(cf::str_text).collect();
            if !backend::set_aggregate_subdevices(id, uids) {
                return HW_ILLEGAL_OPERATION;
            }
            fire(id, &[(fourcc(b"grup"), SCOPE_GLOBAL, 0), (fourcc(b"agrp"), SCOPE_GLOBAL, 0), (fourcc(b"stm#"), SCOPE_GLOBAL, 0)]);
        }
        (b"acom", Kind::Device(id)) => {
            let Some(b) = bytes.get(..8) else { return HW_BAD_PROPERTY_SIZE };
            let dict = u64::from_ne_bytes(b.try_into().unwrap_or([0; 8])) as CFTypeRef;
            let Some(parsed) = parse_aggregate_desc(dict) else { return HW_ILLEGAL_OPERATION };
            if !parsed.main_uid.is_empty() {
                backend::set_aggregate_main(id, parsed.main_uid);
            }
            if !backend::set_aggregate_subdevices(id, parsed.sub_uids) {
                return HW_ILLEGAL_OPERATION;
            }
            fire(id, &[(fourcc(b"acom"), SCOPE_GLOBAL, 0), (fourcc(b"grup"), SCOPE_GLOBAL, 0), (fourcc(b"agrp"), SCOPE_GLOBAL, 0)]);
        }
        _ => return HW_UNSUPPORTED,
    }
    NO_ERR
}

pub unsafe extern "C" fn AudioObjectAddPropertyListener(obj: u32, a: *const PropAddr, func: u64, client: u64) -> OSStatus {
    let Some(a) = addr_of(a) else { return HW_UNKNOWN_PROPERTY };
    if kind_of(obj).is_none() {
        return HW_BAD_OBJECT;
    }
    init_hooks();
    lock(&LISTENERS).push(Listener { obj, addr: a, func, client, block: 0, queue: 0 });
    NO_ERR
}
pub unsafe extern "C" fn AudioObjectRemovePropertyListener(obj: u32, a: *const PropAddr, func: u64, client: u64) -> OSStatus {
    let Some(a) = addr_of(a) else { return HW_UNKNOWN_PROPERTY };
    lock(&LISTENERS).retain(|l| !(l.obj == obj && l.func == func && l.client == client && l.addr.selector == a.selector && l.addr.scope == a.scope && l.addr.element == a.element));
    NO_ERR
}
pub unsafe extern "C" fn AudioObjectAddPropertyListenerBlock(obj: u32, a: *const PropAddr, queue: u64, block: *mut u8) -> OSStatus {
    let Some(a) = addr_of(a) else { return HW_UNKNOWN_PROPERTY };
    if kind_of(obj).is_none() {
        return HW_BAD_OBJECT;
    }
    init_hooks();
    let b = crate::guest::copy_block(block as u64);
    lock(&LISTENERS).push(Listener { obj, addr: a, func: 0, client: 0, block: b, queue });
    NO_ERR
}
pub unsafe extern "C" fn AudioObjectRemovePropertyListenerBlock(obj: u32, a: *const PropAddr, queue: u64, block: *mut u8) -> OSStatus {
    let Some(a) = addr_of(a) else { return HW_UNKNOWN_PROPERTY };
    // blocks compare by the identity they were registered with; match on the original or its copy.
    // A heap block keeps its address when copied; a stack block was moved, so fall back to the
    // one registered for the same property and queue.
    let removed = {
        let mut g = lock(&LISTENERS);
        let same_addr = |l: &Listener| l.obj == obj && l.block != 0 && l.addr.selector == a.selector && l.addr.scope == a.scope && l.addr.element == a.element;
        let pos = g.iter().position(|l| same_addr(l) && l.block == block as u64).or_else(|| g.iter().position(|l| same_addr(l) && l.queue == queue));
        pos.map(|i| g.remove(i))
    };
    if let Some(l) = removed {
        guest::release_block(l.block);
    }
    NO_ERR
}

// ------------------------------------------------------------------ IOProcs

struct IoProc {
    id: u64,
    dev: u32,
    func: u64,
    client: u64,
    block: u64,
    stream: Option<Stream>,
    in_stream: Option<Stream>,
    running: bool,
}
unsafe impl Send for IoProc {}
static PROCS: Mutex<Vec<IoProc>> = Mutex::new(Vec::new());
static NEXT_PROC: AtomicU64 = AtomicU64::new(0x1000);

pub unsafe extern "C" fn AudioDeviceCreateIOProcID(dev: u32, func: u64, client: u64, out: *mut u64) -> OSStatus {
    if backend::device(dev).is_none() {
        return HW_BAD_DEVICE;
    }
    let id = NEXT_PROC.fetch_add(1, Ordering::SeqCst);
    lock(&PROCS).push(IoProc { id, dev, func, client, block: 0, stream: None, in_stream: None, running: false });
    if !out.is_null() {
        *out = id;
    }
    NO_ERR
}
pub unsafe extern "C" fn AudioDeviceCreateIOProcIDWithBlock(out: *mut u64, dev: u32, _queue: u64, block: *mut u8) -> OSStatus {
    if backend::device(dev).is_none() {
        return HW_BAD_DEVICE;
    }
    let id = NEXT_PROC.fetch_add(1, Ordering::SeqCst);
    let b = crate::guest::copy_block(block as u64);
    lock(&PROCS).push(IoProc { id, dev, func: 0, client: 0, block: b, stream: None, in_stream: None, running: false });
    if !out.is_null() {
        *out = id;
    }
    NO_ERR
}
pub unsafe extern "C" fn AudioDeviceDestroyIOProcID(_dev: u32, id: u64) -> OSStatus {
    let mut g = lock(&PROCS);
    if let Some(p) = g.iter().position(|p| p.id == id) {
        let ip = g.remove(p);
        drop(g);
        drop(ip);
        return NO_ERR;
    }
    HW_ILLEGAL_OPERATION
}

fn call_ioproc(func: u64, client: u64, block: u64, dev: u32, now: &AudioTimeStamp, inp: *const AudioBufferList, out: *mut AudioBufferList) {
    let t = now as *const AudioTimeStamp as u64;
    let (inp, out) = (inp as u64, out as u64);
    if func != 0 {
        guest::call(func, &[dev as u64, t, inp, t, out, t, client]);
    } else if block != 0 {
        guest::call_block(block, &[t, inp, t, out, t]);
    }
}

pub unsafe extern "C" fn AudioDeviceStart(dev: u32, id: u64) -> OSStatus {
    let Some(d) = backend::device(dev) else { return HW_BAD_DEVICE };
    let (func, client, block) = {
        let g = lock(&PROCS);
        match g.iter().find(|p| p.id == id) {
            Some(p) => (p.func, p.client, p.block),
            None => return HW_ILLEGAL_OPERATION,
        }
    };
    let has_out = d.out_ch > 0;
    let has_in = d.in_ch > 0;
    let rate = nominal_rate(&d) as u32;
    let qframes = buffer_frames();
    let mut sample_time = 0f64;

    let mut aux_in: Option<Stream> = None;
    let io = if has_out && has_in {
        let in_ch = d.in_ch.max(1);
        let out_ch = d.out_ch.max(1);
        let ring: Arc<Mutex<VecDeque<f32>>> = Arc::new(Mutex::new(VecDeque::with_capacity((qframes * in_ch * 8) as usize)));
        let ring_w = ring.clone();
        let cap_max = (qframes * in_ch * 16) as usize;
        let in_spec = OpenSpec { device: dev, rate, channels: in_ch, frames: qframes, name: backend::app_name(), role: "Music", echo_cancel: false };
        if let Ok(ins) = backend::open_stream(
            &in_spec,
            StreamIo::In(Box::new(move |buf: &[f32], _frames: u32| {
                let mut g = lock(&ring_w);
                if g.len() + buf.len() > cap_max {
                    let glen = g.len();
                    let drop_n = (glen + buf.len()) - cap_max;
                    g.drain(..drop_n.min(glen));
                }
                g.extend(buf.iter().copied());
            })),
        ) {
            ins.start();
            aux_in = Some(ins);
        }
        let mut in_scratch = vec![0f32; (qframes * in_ch * 4) as usize];
        StreamIo::Out(Box::new(move |buf: &mut [f32], frames: u32| {
            crate::guest::attach_thread();
            let need = (frames * in_ch) as usize;
            if in_scratch.len() < need {
                in_scratch.resize(need, 0.0);
            }
            {
                let mut g = lock(&ring);
                for slot in in_scratch[..need].iter_mut() {
                    *slot = g.pop_front().unwrap_or(0.0);
                }
            }
            let mut in_abl = [0u64; 3];
            in_abl[0] = 1;
            in_abl[1] = (in_ch as u64) | (((frames * in_ch * 4) as u64) << 32);
            in_abl[2] = in_scratch.as_ptr() as u64;
            let mut out_abl = [0u64; 3];
            out_abl[0] = 1;
            out_abl[1] = (out_ch as u64) | (((frames * out_ch * 4) as u64) << 32);
            out_abl[2] = buf.as_mut_ptr() as u64;
            let now = AudioTimeStamp::now(sample_time);
            call_ioproc(func, client, block, dev, &now, in_abl.as_ptr() as *const AudioBufferList, out_abl.as_mut_ptr() as *mut AudioBufferList);
            sample_time += frames as f64;
        }))
    } else if has_out {
        let ch = d.out_ch.max(1);
        StreamIo::Out(Box::new(move |buf: &mut [f32], frames: u32| {
            crate::guest::attach_thread();
            let mut abl = [0u64; 3];
            abl[0] = 1;
            abl[1] = (ch as u64) | (((frames * ch * 4) as u64) << 32);
            abl[2] = buf.as_mut_ptr() as u64;
            let now = AudioTimeStamp::now(sample_time);
            call_ioproc(func, client, block, dev, &now, std::ptr::null(), abl.as_mut_ptr() as *mut AudioBufferList);
            sample_time += frames as f64;
        }))
    } else {
        let ch = d.in_ch.max(1);
        StreamIo::In(Box::new(move |buf: &[f32], frames: u32| {
            crate::guest::attach_thread();
            let mut abl = [0u64; 3];
            abl[0] = 1;
            abl[1] = (ch as u64) | (((frames * ch * 4) as u64) << 32);
            abl[2] = buf.as_ptr() as u64;
            let now = AudioTimeStamp::now(sample_time);
            call_ioproc(func, client, block, dev, &now, abl.as_ptr() as *const AudioBufferList, std::ptr::null_mut());
            sample_time += frames as f64;
        }))
    };
    let ch = if has_out { d.out_ch } else { d.in_ch }.max(1);
    let spec = OpenSpec { device: dev, rate, channels: ch, frames: qframes, name: backend::app_name(), role: "Music", echo_cancel: false };
    match backend::open_stream(&spec, io) {
        Ok(s) => {
            s.start();
            let mut g = lock(&PROCS);
            if let Some(p) = g.iter_mut().find(|p| p.id == id) {
                p.stream = Some(s);
                p.in_stream = aux_in;
                p.running = true;
            }
            drop(g);
            fire(dev, &[(fourcc(b"goin"), SCOPE_GLOBAL, 0), (fourcc(b"gone"), SCOPE_GLOBAL, 0)]);
            NO_ERR
        }
        Err(_) => HW_UNSPECIFIED,
    }
}

pub unsafe extern "C" fn AudioDeviceStop(dev: u32, id: u64) -> OSStatus {
    let (s, ins) = {
        let mut g = lock(&PROCS);
        match g.iter_mut().find(|p| p.id == id) {
            Some(p) => {
                p.running = false;
                (p.stream.take(), p.in_stream.take())
            }
            None => return HW_ILLEGAL_OPERATION,
        }
    };
    drop(s);
    drop(ins);
    fire(dev, &[(fourcc(b"goin"), SCOPE_GLOBAL, 0), (fourcc(b"gone"), SCOPE_GLOBAL, 0)]);
    NO_ERR
}

static ANCHORS: Mutex<Vec<(u32, u64)>> = Mutex::new(Vec::new());

fn anchor_of(dev: u32) -> u64 {
    let mut g = lock(&ANCHORS);
    if let Some((_, h)) = g.iter().find(|(d, _)| *d == dev) {
        return *h;
    }
    let h = backend::host_time_ns();
    g.push((dev, h));
    h
}

pub unsafe extern "C" fn AudioDeviceGetCurrentTime(dev: u32, ts: *mut AudioTimeStamp) -> OSStatus {
    let Some(d) = backend::device(dev) else { return HW_BAD_DEVICE };
    if ts.is_null() {
        return HW_BAD_PROPERTY_SIZE;
    }
    let anchor = anchor_of(dev);
    let now = backend::host_time_ns();
    let rate = nominal_rate(&d);
    *ts = AudioTimeStamp { sample_time: (now - anchor) as f64 * rate / 1e9, host_time: now, rate_scalar: 1.0, flags: TS_SAMPLE_TIME_VALID | TS_HOST_TIME_VALID | TS_RATE_SCALAR_VALID, ..Default::default() };
    NO_ERR
}

/// Convert between the device's sample-time and host-time domains (the other domain is derived from
/// the one that is valid in `inp`; `out.flags` says which domains the caller wants).
pub unsafe extern "C" fn AudioDeviceTranslateTime(dev: u32, inp: *const AudioTimeStamp, out: *mut AudioTimeStamp) -> OSStatus {
    let Some(d) = backend::device(dev) else { return HW_BAD_DEVICE };
    if inp.is_null() || out.is_null() {
        return HW_BAD_PROPERTY_SIZE;
    }
    let (i, want) = (*inp, (*out).flags);
    let anchor = anchor_of(dev);
    let rate = nominal_rate(&d);
    let mut o = AudioTimeStamp { rate_scalar: 1.0, ..Default::default() };
    let (sample, host) = if i.flags & TS_SAMPLE_TIME_VALID != 0 {
        (i.sample_time, anchor as f64 + i.sample_time / rate * 1e9)
    } else if i.flags & TS_HOST_TIME_VALID != 0 {
        ((i.host_time as f64 - anchor as f64) * rate / 1e9, i.host_time as f64)
    } else {
        return HW_UNKNOWN_PROPERTY;
    };
    if want & TS_SAMPLE_TIME_VALID != 0 {
        o.sample_time = sample;
        o.flags |= TS_SAMPLE_TIME_VALID;
    }
    if want & TS_HOST_TIME_VALID != 0 {
        o.host_time = host as u64;
        o.flags |= TS_HOST_TIME_VALID;
    }
    if want & TS_RATE_SCALAR_VALID != 0 {
        o.flags |= TS_RATE_SCALAR_VALID;
    }
    *out = o;
    NO_ERR
}

static DUCK: Mutex<Vec<(u32, f32, u64)>> = Mutex::new(Vec::new()); // (device, original volume, generation)

/// Lower (or restore) the device's output volume to `gain` x its normal volume over `ramp` seconds.
pub unsafe extern "C" fn AudioDeviceDuck(dev: u32, gain: f32, _start: *const AudioTimeStamp, ramp: f32) -> OSStatus {
    let Some(d) = backend::device(dev) else { return HW_BAD_DEVICE };
    if d.out_ch == 0 {
        return HW_BAD_DEVICE;
    }
    let (orig, gen) = {
        let mut g = lock(&DUCK);
        match g.iter_mut().find(|(i, _, _)| *i == dev) {
            Some(e) => {
                e.2 += 1;
                (e.1, e.2)
            }
            None => {
                g.push((dev, d.volume, 1));
                (d.volume, 1)
            }
        }
    };
    let target = (orig * gain.clamp(0.0, 1.0)).clamp(0.0, 1.0);
    let steps = ((ramp.max(0.0) * 50.0).ceil() as u32).max(1);
    let from = d.volume;
    std::thread::spawn(move || {
        for i in 1..=steps {
            let current_gen = lock(&DUCK).iter().find(|(x, _, _)| *x == dev).map(|e| e.2).unwrap_or(0);
            if current_gen != gen {
                return; // a newer duck call took over
            }
            backend::set_volume(dev, from + (target - from) * (i as f32 / steps as f32));
            if steps > 1 {
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
        }
        if gain >= 1.0 {
            lock(&DUCK).retain(|(x, _, g)| !(*x == dev && *g == gen));
        }
    });
    NO_ERR
}

#[repr(C)]
struct AudioValueTranslation {
    in_data: *mut c_void,
    in_size: u32,
    out_data: *mut c_void,
    out_size: u32,
}

// ------------------------------------------------------------------ Aggregate devices

fn parse_aggregate_desc(desc: CFTypeRef) -> Option<AggregateSpec> {
    if !cf::is_dict(desc) {
        return None;
    }
    let mut uid = String::new();
    let mut name = String::new();
    let mut sub_uids = Vec::new();
    let mut main_uid = String::new();
    let mut stacked = false;
    let mut is_private = false;

    for (k, v) in cf::dict_pairs(desc) {
        let Some(key) = cf::str_text(k) else { continue };
        match key.as_str() {
            "uid" => {
                if let Some(s) = cf::str_text(v) {
                    uid = s;
                }
            }
            "name" => {
                if let Some(s) = cf::str_text(v) {
                    name = s;
                }
            }
            "master" | "main" => {
                if let Some(s) = cf::str_text(v) {
                    main_uid = s;
                }
            }
            "stacked" => stacked = cf::bool_of(v),
            "private" => is_private = cf::bool_of(v),
            "subdevices" => {
                if cf::is_array(v) {
                    for item in cf::arr_values(v) {
                        if let Some(s) = cf::str_text(item) {
                            sub_uids.push(s);
                        } else if cf::is_dict(item) {
                            for (sk, sv) in cf::dict_pairs(item) {
                                if cf::str_text(sk).as_deref() == Some("uid") {
                                    if let Some(s) = cf::str_text(sv) {
                                        sub_uids.push(s);
                                    }
                                }
                            }
                        }
                    }
                }
            }
            _ => {}
        }
    }

    Some(AggregateSpec { uid, name, sub_uids, main_uid, stacked, is_private })
}

fn build_composition_dict(agg: &AggregateSpec) -> CFTypeRef {
    let k_uid = cf::str_new("uid");
    let k_name = cf::str_new("name");
    let k_subs = cf::str_new("subdevices");
    let k_main = cf::str_new("main");
    let k_master = cf::str_new("master");
    let k_stacked = cf::str_new("stacked");
    let k_priv = cf::str_new("private");

    let mut sub_dicts = Vec::with_capacity(agg.sub_uids.len());
    for u in &agg.sub_uids {
        let vs = cf::str_new(u);
        let sd = cf::dict_from(&[k_uid], &[vs]);
        cf::release(vs);
        sub_dicts.push(sd);
    }
    let arr = cf::arr_new(&sub_dicts);
    for sd in sub_dicts {
        cf::release(sd);
    }

    let v_uid = cf::str_new(&agg.uid);
    let v_name = cf::str_new(&agg.name);
    let v_main = cf::str_new(&agg.main_uid);
    let v_stacked = cf::num_i64(i64::from(agg.stacked));
    let v_priv = cf::num_i64(i64::from(agg.is_private));

    let keys = [k_uid, k_name, k_subs, k_main, k_master, k_stacked, k_priv];
    let vals = [v_uid, v_name, arr, v_main, v_main, v_stacked, v_priv];
    let dict = cf::dict_from(&keys, &vals);

    for r in [k_uid, k_name, k_subs, k_main, k_master, k_stacked, k_priv, v_uid, v_name, arr, v_main, v_stacked, v_priv] {
        cf::release(r);
    }
    dict
}

pub unsafe extern "C" fn AudioHardwareCreateAggregateDevice(desc: CFTypeRef, out_id: *mut u32) -> OSStatus {
    if out_id.is_null() {
        return HW_BAD_PROPERTY_SIZE;
    }
    *out_id = 0;
    let Some(spec) = parse_aggregate_desc(desc) else {
        return HW_BAD_OBJECT;
    };
    match backend::create_aggregate(spec) {
        Ok(id) => {
            *out_id = id;
            fire(SYSTEM_OBJECT, &[(fourcc(b"dev#"), SCOPE_GLOBAL, 0)]);
            fire(PLUGIN_OBJECT, &[(fourcc(b"dev#"), SCOPE_GLOBAL, 0)]);
            NO_ERR
        }
        Err(code) => code,
    }
}

pub unsafe extern "C" fn AudioHardwareDestroyAggregateDevice(dev_id: u32) -> OSStatus {
    if dev_id == 0 {
        return HW_BAD_DEVICE;
    }
    let procs: Vec<(Option<Stream>, Option<Stream>)> = {
        let mut g = lock(&PROCS);
        let mut taken = Vec::new();
        g.retain_mut(|p| {
            if p.dev == dev_id {
                taken.push((p.stream.take(), p.in_stream.take()));
                false
            } else {
                true
            }
        });
        taken
    };
    drop(procs);
    if !backend::destroy_aggregate(dev_id) {
        return HW_BAD_DEVICE;
    }
    lock(&LISTENERS).retain(|l| l.obj != dev_id);
    fire(SYSTEM_OBJECT, &[(fourcc(b"dev#"), SCOPE_GLOBAL, 0)]);
    fire(PLUGIN_OBJECT, &[(fourcc(b"dev#"), SCOPE_GLOBAL, 0)]);
    NO_ERR
}

crate::by_value! {
    obuntu_device_duck: |a| {
        let (dev, gain, start, ramp) = (a.int() as u32, a.f32(), a.ptr(), a.f32());
        a.ret_int(unsafe { AudioDeviceDuck(dev, gain, start, ramp) } as u32 as u64);
    }
}

pub fn register_symbols(syms: &mut HashMap<&'static str, usize>) {
    let entries: &[(&'static str, *const ())] = &[
        ("_AudioObjectHasProperty", AudioObjectHasProperty as *const ()),
        ("_AudioObjectIsPropertySettable", AudioObjectIsPropertySettable as *const ()),
        ("_AudioObjectGetPropertyDataSize", AudioObjectGetPropertyDataSize as *const ()),
        ("_AudioObjectGetPropertyData", AudioObjectGetPropertyData as *const ()),
        ("_AudioObjectSetPropertyData", AudioObjectSetPropertyData as *const ()),
        ("_AudioObjectAddPropertyListener", AudioObjectAddPropertyListener as *const ()),
        ("_AudioObjectRemovePropertyListener", AudioObjectRemovePropertyListener as *const ()),
        ("_AudioObjectAddPropertyListenerBlock", AudioObjectAddPropertyListenerBlock as *const ()),
        ("_AudioObjectRemovePropertyListenerBlock", AudioObjectRemovePropertyListenerBlock as *const ()),
        ("_AudioDeviceCreateIOProcID", AudioDeviceCreateIOProcID as *const ()),
        ("_AudioDeviceCreateIOProcIDWithBlock", AudioDeviceCreateIOProcIDWithBlock as *const ()),
        ("_AudioDeviceDestroyIOProcID", AudioDeviceDestroyIOProcID as *const ()),
        ("_AudioDeviceStart", AudioDeviceStart as *const ()),
        ("_AudioDeviceStop", AudioDeviceStop as *const ()),
        ("_AudioDeviceGetCurrentTime", AudioDeviceGetCurrentTime as *const ()),
        ("_AudioDeviceTranslateTime", AudioDeviceTranslateTime as *const ()),
        ("_AudioHardwareCreateAggregateDevice", AudioHardwareCreateAggregateDevice as *const ()),
        ("_AudioHardwareDestroyAggregateDevice", AudioHardwareDestroyAggregateDevice as *const ()),
    ];
    syms.extend(entries.iter().map(|&(name, f)| (name, f as usize)));
    syms.insert("_AudioDeviceDuck", crate::args::swift_entry_addr!(obuntu_device_duck));
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicU32;

    fn get_u32s(obj: u32, sel: &[u8; 4], scope: u32) -> Vec<u32> {
        let a = PropAddr { selector: fourcc(sel), scope, element: 0 };
        let mut size = 0u32;
        assert_eq!(unsafe { AudioObjectGetPropertyDataSize(obj, &a, 0, std::ptr::null(), &mut size) }, 0, "size of {}", fourcc_str(a.selector));
        let mut buf = vec![0u8; size as usize];
        assert_eq!(unsafe { AudioObjectGetPropertyData(obj, &a, 0, std::ptr::null(), &mut size, buf.as_mut_ptr()) }, 0);
        buf.chunks_exact(4).map(|c| u32::from_ne_bytes([c[0], c[1], c[2], c[3]])).collect()
    }

    static HEARD: AtomicU32 = AtomicU32::new(0);
    extern "C" fn listener(_o: u32, n: u32, _a: *const PropAddr, _c: *mut c_void) -> i32 {
        HEARD.fetch_add(n, Ordering::SeqCst);
        0
    }

    #[test]
    fn hal_properties_over_the_null_backend() {
        backend::force_null();
        let dev = backend::null_device("HAL test device", false);
        let devices = get_u32s(SYSTEM_OBJECT, b"dev#", SCOPE_GLOBAL);
        assert!(devices.contains(&dev));
        let out = get_u32s(SYSTEM_OBJECT, b"dOut", SCOPE_GLOBAL);
        assert_eq!(out.len(), 1);
        assert!(out[0] != 0);
        // device class, streams, nominal rate, name
        assert_eq!(get_u32s(dev, b"clas", SCOPE_GLOBAL), vec![fourcc(b"adev")]);
        assert_eq!(get_u32s(dev, b"stm#", SCOPE_OUTPUT), vec![dev + 1]);
        assert_eq!(get_u32s(dev + 1, b"sdir", SCOPE_GLOBAL), vec![0]);
        let a = PropAddr { selector: fourcc(b"nsrt"), scope: SCOPE_GLOBAL, element: 0 };
        let mut rate = 0f64;
        let mut sz = 8u32;
        assert_eq!(unsafe { AudioObjectGetPropertyData(dev, &a, 0, std::ptr::null(), &mut sz, &mut rate as *mut f64 as *mut u8) }, 0);
        assert_eq!(rate, 48000.0);
        let a = PropAddr { selector: fourcc(b"lnam"), scope: SCOPE_GLOBAL, element: 0 };
        let mut name = 0u64;
        let mut sz = 8u32;
        assert_eq!(unsafe { AudioObjectGetPropertyData(dev, &a, 0, std::ptr::null(), &mut sz, &mut name as *mut u64 as *mut u8) }, 0);
        assert_eq!(cf::str_text(name as CFTypeRef).as_deref(), Some("HAL test device"));
        cf::release(name as CFTypeRef);
        // too small a buffer is reported, unknown properties too
        let mut small = 2u32;
        let mut b = [0u8; 2];
        assert_eq!(unsafe { AudioObjectGetPropertyData(dev, &a, 0, std::ptr::null(), &mut small, b.as_mut_ptr()) }, HW_BAD_PROPERTY_SIZE);
        let bad = PropAddr { selector: fourcc(b"zzzz"), scope: SCOPE_GLOBAL, element: 0 };
        assert_eq!(unsafe { AudioObjectHasProperty(dev, &bad) }, 0);
        // volume: set, read back, listener fires when the property changes
        let vol = PropAddr { selector: fourcc(b"vols"), scope: SCOPE_OUTPUT, element: 0 };
        assert_eq!(unsafe { AudioObjectAddPropertyListener(dev, &vol, listener as *const () as u64, 0) }, 0);
        let v = 0.25f32;
        assert_eq!(unsafe { AudioObjectSetPropertyData(dev, &vol, 0, std::ptr::null(), 4, &v as *const f32 as *const u8) }, 0);
        let mut got = 0f32;
        let mut sz = 4u32;
        assert_eq!(unsafe { AudioObjectGetPropertyData(dev, &vol, 0, std::ptr::null(), &mut sz, &mut got as *mut f32 as *mut u8) }, 0);
        assert_eq!(got, 0.25);
        fire(dev, &[(fourcc(b"vols"), SCOPE_OUTPUT, 0)]);
        assert_eq!(HEARD.load(Ordering::SeqCst), 1);
    }

    static DUPLEX_SEEN: AtomicU32 = AtomicU32::new(0);
    extern "C" fn duplex_ioproc(
        _dev: u32,
        _now: *const AudioTimeStamp,
        inp: *const AudioBufferList,
        _in_ts: *const AudioTimeStamp,
        out: *mut AudioBufferList,
        _out_ts: *const AudioTimeStamp,
        _client: u64,
    ) -> i32 {
        unsafe {
            if inp.is_null() || out.is_null() {
                return 0;
            }
            let in_ab = &AudioBufferList::buffers(inp)[0];
            let out_ab = &mut AudioBufferList::buffers(out)[0];
            let in_ch = in_ab.channels.max(1) as usize;
            let out_ch = out_ab.channels.max(1) as usize;
            let frames = (out_ab.size as usize / 4) / out_ch;
            let in_slice = std::slice::from_raw_parts(in_ab.data as *const f32, frames * in_ch);
            let out_slice = std::slice::from_raw_parts_mut(out_ab.data as *mut f32, frames * out_ch);
            let mut saw_signal = false;
            for f in 0..frames {
                let mic = in_slice[f * in_ch];
                if mic.abs() > 0.01 {
                    saw_signal = true;
                }
                for c in 0..out_ch {
                    out_slice[f * out_ch + c] = if c < 2 { mic * 2.0 + 0.25 } else { -mic + 0.5 };
                }
            }
            if saw_signal {
                DUPLEX_SEEN.fetch_add(1, Ordering::SeqCst);
            }
        }
        0
    }

    #[test]
    fn aggregate_device_combines_subdevices_and_runs_full_duplex_ioproc() {
        backend::force_null();
        let mic = backend::null_device_shaped("Studio Mic", 1, 0, true);
        let spk_a = backend::null_device_shaped("Desk Monitors", 0, 2, true);
        let spk_b = backend::null_device_shaped("Booth Headphones", 0, 2, true);

        let mic_uid = backend::device(mic).unwrap().uid;
        let spk_a_uid = backend::device(spk_a).unwrap().uid;
        let spk_b_uid = backend::device(spk_b).unwrap().uid;

        let k_uid = cf::str_new("uid");
        let k_name = cf::str_new("name");
        let k_subs = cf::str_new("subdevices");
        let k_master = cf::str_new("master");
        let k_stacked = cf::str_new("stacked");

        let mk_sub = |u: &str| {
            let s = cf::str_new(u);
            let d = cf::dict_from(&[k_uid], &[s]);
            cf::release(s);
            d
        };
        let s1 = mk_sub(&mic_uid);
        let s2 = mk_sub(&spk_a_uid);
        let s3 = mk_sub(&spk_b_uid);
        let subs_arr = cf::arr_new(&[s1, s2, s3]);

        let v_uid = cf::str_new("com.obuntu.test.aggregate.duplex");
        let v_name = cf::str_new("Obuntu Duplex Aggregate");
        let v_master = cf::str_new(&spk_a_uid);
        let v_stacked = cf::num_i64(0);
        let desc = cf::dict_from(&[k_uid, k_name, k_subs, k_master, k_stacked], &[v_uid, v_name, subs_arr, v_master, v_stacked]);

        let mut agg_id = 0u32;
        assert_eq!(unsafe { AudioHardwareCreateAggregateDevice(desc, &mut agg_id) }, NO_ERR);
        assert_ne!(agg_id, 0);

        let mut dup_id = 0u32;
        assert_eq!(unsafe { AudioHardwareCreateAggregateDevice(desc, &mut dup_id) }, HW_BAD_DEVICE);

        assert_eq!(get_u32s(agg_id, b"clas", SCOPE_GLOBAL), vec![fourcc(b"aagg")]);
        assert_eq!(get_u32s(agg_id, b"bcls", SCOPE_GLOBAL), vec![fourcc(b"adev")]);
        assert_eq!(get_u32s(agg_id, b"tran", SCOPE_GLOBAL), vec![fourcc(b"grup")]);
        assert_eq!(get_u32s(agg_id, b"agrp", SCOPE_GLOBAL), vec![mic, spk_a, spk_b]);
        assert!(get_u32s(SYSTEM_OBJECT, b"dev#", SCOPE_GLOBAL).contains(&agg_id));

        let agg_dev = backend::device(agg_id).unwrap();
        assert_eq!(agg_dev.in_ch, 1);
        assert_eq!(agg_dev.out_ch, 4);

        backend::null_feed_input(mic, &vec![0.125f32; 4096]);
        DUPLEX_SEEN.store(0, Ordering::SeqCst);
        let mut proc_id = 0u64;
        assert_eq!(unsafe { AudioDeviceCreateIOProcID(agg_id, duplex_ioproc as *const () as u64, 0, &mut proc_id) }, NO_ERR);
        assert_eq!(unsafe { AudioDeviceStart(agg_id, proc_id) }, NO_ERR);

        let t0 = std::time::Instant::now();
        while DUPLEX_SEEN.load(Ordering::SeqCst) == 0 && t0.elapsed().as_millis() < 1000 {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        std::thread::sleep(std::time::Duration::from_millis(25));
        assert_eq!(unsafe { AudioDeviceStop(agg_id, proc_id) }, NO_ERR);
        assert_eq!(unsafe { AudioDeviceDestroyIOProcID(agg_id, proc_id) }, NO_ERR);
        assert!(DUPLEX_SEEN.load(Ordering::SeqCst) >= 1, "IOProc must receive mic subdevice signal");

        let (cap_a, _, ch_a) = backend::null_captured(spk_a).unwrap();
        let (cap_b, _, ch_b) = backend::null_captured(spk_b).unwrap();
        assert_eq!(ch_a, 2);
        assert_eq!(ch_b, 2);
        assert!(cap_a.iter().any(|v| (*v - 0.5).abs() < 1e-4), "spk_a must receive channels 0..2");
        assert!(cap_b.iter().any(|v| (*v - 0.375).abs() < 1e-4), "spk_b must receive channels 2..4");

        assert_eq!(unsafe { AudioHardwareDestroyAggregateDevice(agg_id) }, NO_ERR);
        assert!(!get_u32s(SYSTEM_OBJECT, b"dev#", SCOPE_GLOBAL).contains(&agg_id));
        assert_eq!(unsafe { AudioHardwareDestroyAggregateDevice(agg_id) }, HW_BAD_DEVICE);

        for r in [k_uid, k_name, k_subs, k_master, k_stacked, s1, s2, s3, subs_arr, v_uid, v_name, v_master, v_stacked, desc] {
            cf::release(r);
        }
    }
}
