//! AudioComponent / AudioUnit: AUHAL and system/default output, VoiceProcessingIO, the format
//! converter and the multichannel mixer, running on the audio backend.

use super::backend::{self, OpenSpec, Stream, StreamIo};
use super::convert::{self, Pcm, Resampler};
use crate::guest;
use super::types::*;
use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

pub const T_OUTPUT: u32 = fourcc(b"auou");
pub const T_CONVERTER: u32 = fourcc(b"aufc");
pub const T_MIXER: u32 = fourcc(b"aumx");
pub const MFR_APPLE: u32 = fourcc(b"appl");

pub const SCOPE_GLOBAL: u32 = 0;
pub const SCOPE_INPUT: u32 = 1;
pub const SCOPE_OUTPUT: u32 = 2;

#[repr(C)]
#[derive(Clone, Copy, Default, PartialEq, Debug)]
pub struct CompDesc {
    pub ty: u32,
    pub sub: u32,
    pub mfr: u32,
    pub flags: u32,
    pub mask: u32,
}

const COMPONENTS: &[(CompDesc, &str)] = &[
    (CompDesc { ty: T_OUTPUT, sub: fourcc(b"ahal"), mfr: MFR_APPLE, flags: 0, mask: 0 }, "Apple: AUHAL"),
    (CompDesc { ty: T_OUTPUT, sub: fourcc(b"def "), mfr: MFR_APPLE, flags: 0, mask: 0 }, "Apple: DefaultOutputUnit"),
    (CompDesc { ty: T_OUTPUT, sub: fourcc(b"sys "), mfr: MFR_APPLE, flags: 0, mask: 0 }, "Apple: SystemOutputUnit"),
    (CompDesc { ty: T_OUTPUT, sub: fourcc(b"vpio"), mfr: MFR_APPLE, flags: 0, mask: 0 }, "Apple: AUVoiceProcessing"),
    (CompDesc { ty: T_CONVERTER, sub: fourcc(b"conv"), mfr: MFR_APPLE, flags: 0, mask: 0 }, "Apple: AUConverter"),
    (CompDesc { ty: T_MIXER, sub: fourcc(b"mcmx"), mfr: MFR_APPLE, flags: 0, mask: 0 }, "Apple: AUMultiChannelMixer"),
    (CompDesc { ty: T_MIXER, sub: fourcc(b"smxr"), mfr: MFR_APPLE, flags: 0, mask: 0 }, "Apple: AUMixer"),
];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum UKind {
    Output,
    Vpio,
    Converter,
    Mixer,
}

#[derive(Clone, Copy, Default)]
struct Cb {
    func: u64,
    refcon: u64,
}

pub struct Unit {
    kind: UKind,
    desc: CompDesc,
    fmts: Vec<((u32, u32), Asbd)>,
    render_cb: HashMap<u32, Cb>,
    input_cb: Cb,
    enable_in: bool,
    enable_out: bool,
    device: u32,
    max_frames: u32,
    buffer_frames: u32,
    initialized: bool,
    running: bool,
    out_stream: Option<Stream>,
    in_stream: Option<Stream>,
    ring: Arc<Mutex<VecDeque<f32>>>,
    conn: HashMap<u32, (u64, u32)>,
    params: HashMap<(u32, u32, u32), f32>,
    notify: Vec<Cb>,
    listeners: Vec<(u32, u64, u64)>,
    sample_time: f64,
    resamp: Option<Resampler>,
    props_raw: HashMap<(u32, u32, u32), Vec<u8>>,
    last_error: i32,
    uses_ec: bool,
    own_buffers: Vec<Vec<u8>>,
}
unsafe impl Send for Unit {}

static UNITS: Mutex<Option<HashMap<u64, Arc<Mutex<Unit>>>>> = Mutex::new(None);
static NEXT: AtomicU64 = AtomicU64::new(0x7000_0000);

fn with_units<R>(f: impl FnOnce(&mut HashMap<u64, Arc<Mutex<Unit>>>) -> R) -> R {
    let mut g = lock(&UNITS);
    f(g.get_or_insert_with(HashMap::new))
}
fn get_unit(h: u64) -> Option<Arc<Mutex<Unit>>> {
    with_units(|m| m.get(&h).cloned())
}

fn default_pcm(rate: f64, ch: u32) -> Asbd {
    Asbd::pcm_f32(rate, ch, false)
}

impl Unit {
    fn fmt(&self, scope: u32, elem: u32) -> Option<Asbd> {
        self.fmts.iter().find(|(k, _)| *k == (scope, elem)).map(|(_, a)| *a)
    }
    fn set_fmt(&mut self, scope: u32, elem: u32, a: Asbd) {
        self.fmts.retain(|(k, _)| *k != (scope, elem));
        self.fmts.push(((scope, elem), a));
        if scope == SCOPE_GLOBAL {
            // global applies to both scopes of that element
            self.fmts.retain(|(k, _)| !(k.1 == elem && k.0 != SCOPE_GLOBAL));
        }
    }
    /// Effective format on (scope, element) with AUHAL defaults.
    fn eff_fmt(&self, scope: u32, elem: u32) -> Asbd {
        if let Some(a) = self.fmt(scope, elem) {
            return a;
        }
        if let Some(a) = self.fmt(SCOPE_GLOBAL, elem) {
            return a;
        }
        let dev = self.device_info(elem == 1);
        let rate = dev.as_ref().map(|d| d.rate).unwrap_or(48000.0);
        let ch = match (&dev, elem) {
            (Some(d), 1) => d.in_ch.max(1),
            (Some(d), _) => d.out_ch.max(1),
            _ => 2,
        };
        match self.kind {
            UKind::Converter | UKind::Mixer => default_pcm(44100.0, 2),
            _ => default_pcm(rate, ch.max(1)),
        }
    }
    fn device_info(&self, input: bool) -> Option<backend::Device> {
        let id = if self.device != 0 && backend::device(self.device).map(|d| if input { d.in_ch > 0 } else { d.out_ch > 0 }).unwrap_or(false) {
            self.device
        } else if input {
            backend::default_input()
        } else {
            backend::default_output()
        };
        backend::device(id)
    }
}

pub unsafe extern "C" fn AudioComponentFindNext(prev: u64, desc: *const CompDesc) -> u64 {
    let start = if prev == 0 { 0 } else { (prev - 0x6000_0000) as usize };
    for (i, (c, _)) in COMPONENTS.iter().enumerate().skip(start) {
        if !desc.is_null() {
            let d = *desc;
            if (d.ty != 0 && d.ty != c.ty) || (d.sub != 0 && d.sub != c.sub) || (d.mfr != 0 && d.mfr != c.mfr) {
                continue;
            }
        }
        return 0x6000_0000 + i as u64 + 1;
    }
    0
}
fn comp_index(c: u64) -> Option<usize> {
    if c > 0x6000_0000 && ((c - 0x6000_0000) as usize) <= COMPONENTS.len() {
        Some((c - 0x6000_0000) as usize - 1)
    } else {
        None
    }
}
pub unsafe extern "C" fn AudioComponentGetDescription(c: u64, out: *mut CompDesc) -> OSStatus {
    let Some(i) = comp_index(c) else { return PARAM_ERR };
    if out.is_null() {
        return PARAM_ERR;
    }
    *out = COMPONENTS[i].0;
    NO_ERR
}
pub unsafe extern "C" fn AudioComponentGetVersion(c: u64, out: *mut u32) -> OSStatus {
    if comp_index(c).is_none() || out.is_null() {
        return PARAM_ERR;
    }
    *out = 0x0001_0000;
    NO_ERR
}
pub unsafe extern "C" fn AudioComponentCopyName(c: u64, out: *mut u64) -> OSStatus {
    let Some(i) = comp_index(c) else { return PARAM_ERR };
    if !out.is_null() {
        *out = crate::cf::str_new(COMPONENTS[i].1) as u64;
    }
    NO_ERR
}
pub unsafe extern "C" fn AudioComponentCount(desc: *const CompDesc) -> u32 {
    let mut n = 0;
    let mut c = 0u64;
    loop {
        c = AudioComponentFindNext(c, desc);
        if c == 0 {
            break;
        }
        n += 1;
    }
    n
}
pub unsafe extern "C" fn AudioComponentInstanceNew(c: u64, out: *mut u64) -> OSStatus {
    let Some(i) = comp_index(c) else { return PARAM_ERR };
    if out.is_null() {
        return PARAM_ERR;
    }
    let desc = COMPONENTS[i].0;
    let kind = match (desc.ty, desc.sub) {
        (T_OUTPUT, s) if s == fourcc(b"vpio") => UKind::Vpio,
        (T_OUTPUT, _) => UKind::Output,
        (T_CONVERTER, _) => UKind::Converter,
        (T_MIXER, _) => UKind::Mixer,
        _ => return PARAM_ERR,
    };
    let (def_out_en, def_in_en) = match kind {
        UKind::Output => (true, false),
        UKind::Vpio => (true, true),
        _ => (true, false),
    };
    let u = Unit {
        kind,
        desc,
        fmts: Vec::new(),
        render_cb: HashMap::new(),
        input_cb: Cb::default(),
        enable_in: def_in_en,
        enable_out: def_out_en,
        device: if desc.sub == fourcc(b"def ") || desc.sub == fourcc(b"sys ") { backend::default_output() } else { 0 },
        max_frames: 1156,
        buffer_frames: 512,
        initialized: false,
        running: false,
        out_stream: None,
        in_stream: None,
        ring: Arc::new(Mutex::new(VecDeque::new())),
        conn: HashMap::new(),
        params: HashMap::new(),
        notify: Vec::new(),
        listeners: Vec::new(),
        sample_time: 0.0,
        resamp: None,
        props_raw: HashMap::new(),
        last_error: 0,
        uses_ec: false,
        own_buffers: Vec::new(),
    };
    let h = NEXT.fetch_add(0x10, Ordering::SeqCst);
    with_units(|m| m.insert(h, Arc::new(Mutex::new(u))));
    *out = h;
    NO_ERR
}

pub unsafe extern "C" fn AudioComponentInstanceDispose(h: u64) -> OSStatus {
    let u = with_units(|m| m.remove(&h));
    match u {
        Some(u) => {
            let (o, i, ec) = {
                let mut g = lock(&u);
                g.running = false;
                let ec = std::mem::take(&mut g.uses_ec);
                (g.out_stream.take(), g.in_stream.take(), ec)
            };
            drop(o);
            drop(i);
            if ec {
                release_echo_cancel();
            }
            NO_ERR
        }
        None => PARAM_ERR,
    }
}
pub unsafe extern "C" fn AudioComponentInstanceGetComponent(h: u64) -> u64 {
    let Some(u) = get_unit(h) else { return 0 };
    let d = lock(&u).desc;
    COMPONENTS.iter().position(|(c, _)| c.sub == d.sub && c.ty == d.ty).map(|i| 0x6000_0000 + i as u64 + 1).unwrap_or(0)
}
// ------------------------------------------------------------------ properties

const P_MAKE_CONNECTION: u32 = 1;
const P_SAMPLE_RATE: u32 = 2;
const P_PARAM_LIST: u32 = 3;
const P_PARAM_INFO_ID: u32 = 4;
const P_STREAM_FORMAT: u32 = 8;
const P_ELEMENT_COUNT: u32 = 11;
const P_LATENCY: u32 = 12;
const P_SUPPORTED_NUM_CHANNELS: u32 = 13;
const P_MAX_FRAMES: u32 = 14;
const P_AUDIO_CHANNEL_LAYOUT: u32 = 19;
const P_SET_RENDER_CB: u32 = 23;
const P_LAST_RENDER_ERROR: u32 = 22;
const OUT_CURRENT_DEVICE: u32 = 2000;
const OUT_IS_RUNNING: u32 = 2001;
const OUT_CHANNEL_MAP: u32 = 2002;
const OUT_ENABLE_IO: u32 = 2003;
const OUT_SET_INPUT_CB: u32 = 2005;
const OUT_HAS_IO: u32 = 2006;
const VOICE_BYPASS: u32 = 2100;
const VOICE_AGC: u32 = 2101;
const VOICE_MUTE_OUT: u32 = 2104;
const DEV_BUFFER_FRAME_SIZE: u32 = fourcc(b"fsiz");
const DEV_BUFFER_FRAME_RANGE: u32 = fourcc(b"fsz#");
const DEV_LATENCY: u32 = fourcc(b"ltnc");
const DEV_SAFETY: u32 = fourcc(b"saft");
const DEV_NOMINAL_RATE: u32 = fourcc(b"nsrt");

fn bool_bytes(b: bool) -> Vec<u8> {
    u32_bytes(b as u32)
}

fn prop_get(u: &Unit, id: u32, scope: u32, elem: u32) -> Result<(Vec<u8>, bool), OSStatus> {
    let w = |v: Vec<u8>| Ok((v, true));
    let r = |v: Vec<u8>| Ok((v, false));
    match id {
        P_STREAM_FORMAT => {
            if elem > 1 && u.kind != UKind::Mixer {
                return Err(AU_INVALID_ELEMENT);
            }
            // device side of AUHAL is read-only
            let ro = matches!(u.kind, UKind::Output | UKind::Vpio) && ((elem == 0 && scope == SCOPE_OUTPUT) || (elem == 1 && scope == SCOPE_INPUT));
            let a = u.eff_fmt(scope, elem);
            Ok((bytes_of(&a), !ro))
        }
        P_SAMPLE_RATE => w(f64_bytes(u.eff_fmt(scope, elem).rate)),
        P_ELEMENT_COUNT => {
            let n = match (u.kind, scope) {
                (UKind::Output | UKind::Vpio, _) => 2,
                (UKind::Mixer, SCOPE_INPUT) => 8,
                (UKind::Mixer, SCOPE_OUTPUT) => 1,
                _ => 1,
            };
            w(u32_bytes(n))
        }
        P_MAX_FRAMES => w(u32_bytes(u.max_frames)),
        P_LATENCY => {
            let rate = u.eff_fmt(SCOPE_OUTPUT, 0).rate.max(1.0);
            r(f64_bytes(if matches!(u.kind, UKind::Output | UKind::Vpio) { u.buffer_frames as f64 / rate } else { 0.0 }))
        }
        // AUChannelInfo {inChannels, outChannels}: -1,-1 = any number of channels
        P_SUPPORTED_NUM_CHANNELS => r([(-1i16).to_ne_bytes(), (-1i16).to_ne_bytes()].concat()),
        P_PARAM_LIST => {
            let ids: &[u32] = match (u.kind, scope) {
                (UKind::Output | UKind::Vpio, SCOPE_GLOBAL) if u.kind == UKind::Output => &[14],
                (UKind::Mixer, SCOPE_INPUT) => &[0, 1, 2],
                (UKind::Mixer, SCOPE_OUTPUT) => &[0],
                _ => &[],
            };
            r(ids.iter().flat_map(|i| i.to_ne_bytes()).collect())
        }
        P_PARAM_INFO_ID => {
            // elem carries the parameter id; AudioUnitParameterInfo is 104 bytes
            let (name, unit, min, max, def): (&str, u32, f32, f32, f32) = match (u.kind, scope, elem) {
                (UKind::Output, SCOPE_GLOBAL, 14) => ("Volume", 2, 0.0, 1.0, 1.0),
                (UKind::Mixer, SCOPE_INPUT, 0) | (UKind::Mixer, SCOPE_OUTPUT, 0) => ("Volume", 2, 0.0, 1.0, 1.0),
                (UKind::Mixer, SCOPE_INPUT, 1) => ("Enable", 3, 0.0, 1.0, 1.0),
                (UKind::Mixer, SCOPE_INPUT, 2) => ("Pan", 13, -1.0, 1.0, 0.0),
                _ => return Err(AU_INVALID_PARAMETER),
            };
            let mut b = vec![0u8; 104];
            b[..name.len().min(51)].copy_from_slice(&name.as_bytes()[..name.len().min(51)]);
            let cfs = crate::cf::str_new(name) as u64;
            b[72..80].copy_from_slice(&cfs.to_ne_bytes());
            b[80..84].copy_from_slice(&unit.to_ne_bytes());
            b[84..88].copy_from_slice(&min.to_ne_bytes());
            b[88..92].copy_from_slice(&max.to_ne_bytes());
            b[92..96].copy_from_slice(&def.to_ne_bytes());
            // flags: readable, writable (bit 30 = Writable, 29 = Readable)
            b[96..100].copy_from_slice(&0x6000_0000u32.to_ne_bytes());
            r(b)
        }
        P_SET_RENDER_CB => {
            let c = u.render_cb.get(&elem).copied().unwrap_or_default();
            w([c.func.to_ne_bytes(), c.refcon.to_ne_bytes()].concat())
        }
        P_LAST_RENDER_ERROR => r(u32_bytes(u.last_error as u32)),
        OUT_CURRENT_DEVICE => w(u32_bytes(if u.device != 0 { u.device } else if u.enable_in && !u.enable_out { backend::default_input() } else { backend::default_output() })),
        OUT_IS_RUNNING => w(u32_bytes(u.running as u32)),
        OUT_ENABLE_IO => {
            if !matches!(u.kind, UKind::Output | UKind::Vpio) {
                return Err(AU_INVALID_PROPERTY);
            }
            match (scope, elem) {
                (SCOPE_INPUT, 1) => w(bool_bytes(u.enable_in)),
                (SCOPE_OUTPUT, 0) => w(bool_bytes(u.enable_out)),
                _ => Err(AU_INVALID_ELEMENT),
            }
        }
        OUT_HAS_IO => match (scope, elem) {
            (SCOPE_INPUT, 1) => r(bool_bytes(true)),
            (SCOPE_OUTPUT, 0) => r(bool_bytes(true)),
            _ => r(bool_bytes(false)),
        },
        OUT_SET_INPUT_CB => w([u.input_cb.func.to_ne_bytes(), u.input_cb.refcon.to_ne_bytes()].concat()),
        VOICE_BYPASS | VOICE_AGC | VOICE_MUTE_OUT if u.kind != UKind::Vpio => Err(AU_INVALID_PROPERTY),
        OUT_CHANNEL_MAP | VOICE_BYPASS | VOICE_AGC | VOICE_MUTE_OUT | P_AUDIO_CHANNEL_LAYOUT => {
            if let Some(v) = u.props_raw.get(&(id, scope, elem)) {
                w(v.clone())
            } else if id == P_AUDIO_CHANNEL_LAYOUT {
                let ch = u.eff_fmt(scope, elem).channels.max(1);
                let tag: u32 = match ch {
                    1 => (100 << 16) | 1,
                    2 => (101 << 16) | 2,
                    _ => (147 << 16) | ch,
                };
                let mut out = vec![0u8; 32];
                out[0..4].copy_from_slice(&tag.to_ne_bytes());
                w(out)
            } else if id == OUT_CHANNEL_MAP {
                let ch = u.eff_fmt(scope, elem).channels.max(1);
                w((0..ch as i32).flat_map(|i| i.to_ne_bytes()).collect())
            } else if id == VOICE_AGC {
                w(u32_bytes(1))
            } else {
                w(u32_bytes(0))
            }
        }
        DEV_BUFFER_FRAME_SIZE => w(u32_bytes(u.buffer_frames)),
        DEV_BUFFER_FRAME_RANGE => r(bytes_of(&ValueRange { min: 32.0, max: 4096.0 })),
        DEV_LATENCY | DEV_SAFETY => r(u32_bytes(0)),
        DEV_NOMINAL_RATE => w(f64_bytes(u.eff_fmt(SCOPE_OUTPUT, 0).rate)),
        _ => Err(AU_INVALID_PROPERTY),
    }
}

pub unsafe extern "C" fn AudioUnitGetPropertyInfo(h: u64, id: u32, scope: u32, elem: u32, size: *mut u32, writable: *mut u8) -> OSStatus {
    let Some(u) = get_unit(h) else { return PARAM_ERR };
    let g = lock(&u);
    match prop_get(&g, id, scope, elem) {
        Ok((v, w)) => {
            if !size.is_null() {
                *size = v.len() as u32;
            }
            if !writable.is_null() {
                *writable = w as u8;
            }
            NO_ERR
        }
        Err(e) => e,
    }
}

pub unsafe extern "C" fn AudioUnitGetProperty(h: u64, id: u32, scope: u32, elem: u32, data: *mut u8, size: *mut u32) -> OSStatus {
    let Some(u) = get_unit(h) else { return PARAM_ERR };
    if data.is_null() || size.is_null() {
        return PARAM_ERR;
    }
    let g = lock(&u);
    match prop_get(&g, id, scope, elem) {
        Ok((v, _)) => {
            if (*size as usize) < v.len() {
                return AU_INVALID_PROPERTY_VALUE;
            }
            std::ptr::copy_nonoverlapping(v.as_ptr(), data, v.len());
            *size = v.len() as u32;
            NO_ERR
        }
        Err(e) => e,
    }
}

fn fire_listeners(u: &Arc<Mutex<Unit>>, h: u64, id: u32, scope: u32, elem: u32) {
    let ls: Vec<(u64, u64)> = lock(u).listeners.iter().filter(|(p, _, _)| *p == id).map(|(_, f, c)| (*f, *c)).collect();
    for (f, c) in ls {
        guest::call(f, &[c, h, id as u64, scope as u64, elem as u64]);
    }
}

pub unsafe extern "C" fn AudioUnitSetProperty(h: u64, id: u32, scope: u32, elem: u32, data: *const u8, size: u32) -> OSStatus {
    let Some(u) = get_unit(h) else { return PARAM_ERR };
    let bytes: &[u8] = if data.is_null() { &[] } else { std::slice::from_raw_parts(data, size as usize) };
    let u32at = |o: usize| bytes.get(o..o + 4).map(|b| u32::from_ne_bytes([b[0], b[1], b[2], b[3]]));
    let mut g = lock(&u);
    match id {
        P_STREAM_FORMAT => {
            let Some(a) = read_struct::<Asbd>(data, size as usize) else { return AU_INVALID_PROPERTY_VALUE };
            if g.initialized && matches!(g.kind, UKind::Output | UKind::Vpio) && g.running {
                return AU_INITIALIZED;
            }
            if a.format_id != F_LPCM || Pcm::from_asbd(&a).is_none() {
                return AU_FORMAT_NOT_SUPPORTED;
            }
            if matches!(g.kind, UKind::Output | UKind::Vpio) && ((elem == 0 && scope == SCOPE_OUTPUT) || (elem == 1 && scope == SCOPE_INPUT)) {
                return AU_PROPERTY_NOT_WRITABLE;
            }
            g.set_fmt(scope, elem, a);
            drop(g);
            fire_listeners(&u, h, id, scope, elem);
            NO_ERR
        }
        P_SAMPLE_RATE => {
            let Some(b) = bytes.get(..8) else { return AU_INVALID_PROPERTY_VALUE };
            let r = f64::from_ne_bytes(b.try_into().unwrap_or([0; 8]));
            for sc in [SCOPE_INPUT, SCOPE_OUTPUT] {
                let mut a = g.eff_fmt(sc, elem);
                a.rate = r;
                g.set_fmt(sc, elem, a);
            }
            NO_ERR
        }
        P_MAX_FRAMES => {
            if let Some(v) = u32at(0) {
                g.max_frames = v.max(1);
            }
            NO_ERR
        }
        P_SET_RENDER_CB => {
            let Some(c) = read_struct::<[u64; 2]>(data, size as usize) else { return AU_INVALID_PROPERTY_VALUE };
            if c[0] == 0 {
                g.render_cb.remove(&elem);
            } else {
                g.render_cb.insert(elem, Cb { func: c[0], refcon: c[1] });
            }
            NO_ERR
        }
        OUT_SET_INPUT_CB => {
            let Some(c) = read_struct::<[u64; 2]>(data, size as usize) else { return AU_INVALID_PROPERTY_VALUE };
            g.input_cb = Cb { func: c[0], refcon: c[1] };
            NO_ERR
        }
        P_MAKE_CONNECTION => {
            // AudioUnitConnection { sourceAudioUnit, sourceOutputNumber, destInputNumber }
            let Some(c) = read_struct::<[u32; 4]>(data, size as usize) else { return AU_INVALID_PROPERTY_VALUE };
            let src = (c[0] as u64) | ((c[1] as u64) << 32);
            let src = if size >= 16 { u64::from_ne_bytes(bytes[0..8].try_into().unwrap_or([0; 8])) } else { src };
            let (out_n, dest_n) = (u32at(8).unwrap_or(0), u32at(12).unwrap_or(0));
            if src == 0 {
                g.conn.remove(&dest_n);
            } else {
                g.conn.insert(dest_n, (src, out_n));
            }
            NO_ERR
        }
        OUT_CURRENT_DEVICE => {
            let Some(d) = u32at(0) else { return AU_INVALID_PROPERTY_VALUE };
            if d != 0 && backend::device(d).is_none() {
                return err(b"!dev");
            }
            g.device = d;
            NO_ERR
        }
        OUT_ENABLE_IO => {
            let Some(v) = u32at(0) else { return AU_INVALID_PROPERTY_VALUE };
            if g.initialized {
                return AU_INITIALIZED;
            }
            match (scope, elem) {
                (SCOPE_INPUT, 1) => g.enable_in = v != 0,
                (SCOPE_OUTPUT, 0) => g.enable_out = v != 0,
                _ => return AU_INVALID_ELEMENT,
            }
            NO_ERR
        }
        DEV_BUFFER_FRAME_SIZE => {
            if let Some(v) = u32at(0) {
                g.buffer_frames = v.clamp(32, 4096);
            }
            NO_ERR
        }
        // Channels are laid out by position; accept a layout that fits the element's format.
        P_AUDIO_CHANNEL_LAYOUT => {
            if super::converter::layout_channels(bytes) != Some(g.eff_fmt(scope, elem).channels) {
                return AU_INVALID_PROPERTY_VALUE;
            }
            g.props_raw.insert((id, scope, elem), bytes.to_vec());
            NO_ERR
        }
        VOICE_BYPASS | VOICE_AGC | VOICE_MUTE_OUT if g.kind != UKind::Vpio => AU_INVALID_PROPERTY,
        // Read when the echo canceller is loaded and the streams are opened.
        VOICE_BYPASS | VOICE_AGC if g.running => AU_INITIALIZED,
        OUT_CHANNEL_MAP | VOICE_BYPASS | VOICE_AGC | VOICE_MUTE_OUT => {
            if bytes.is_empty() || bytes.len() % 4 != 0 {
                return AU_INVALID_PROPERTY_VALUE;
            }
            g.props_raw.insert((id, scope, elem), bytes.to_vec());
            NO_ERR
        }
        _ => {
            if std::env::var_os("OBUNTU_MAC_TRACE_MEDIA").is_some() {
                eprintln!("obuntu-mac[media]: AudioUnitSetProperty unknown id={id} scope={scope} elem={elem}");
            }
            AU_INVALID_PROPERTY
        }
    }
}

pub unsafe extern "C" fn AudioUnitAddPropertyListener(h: u64, id: u32, func: u64, client: u64) -> OSStatus {
    let Some(u) = get_unit(h) else { return PARAM_ERR };
    lock(&u).listeners.push((id, func, client));
    NO_ERR
}
pub unsafe extern "C" fn AudioUnitRemovePropertyListenerWithUserData(h: u64, id: u32, func: u64, client: u64) -> OSStatus {
    let Some(u) = get_unit(h) else { return PARAM_ERR };
    lock(&u).listeners.retain(|(p, f, c)| !(*p == id && *f == func && *c == client));
    NO_ERR
}

pub unsafe extern "C" fn AudioUnitSetParameter(h: u64, id: u32, scope: u32, elem: u32, v: f32) -> OSStatus {
    let Some(u) = get_unit(h) else { return PARAM_ERR };
    lock(&u).params.insert((id, scope, elem), v);
    NO_ERR
}
pub unsafe extern "C" fn AudioUnitGetParameter(h: u64, id: u32, scope: u32, elem: u32, out: *mut f32) -> OSStatus {
    let Some(u) = get_unit(h) else { return PARAM_ERR };
    let g = lock(&u);
    let def = if id == 0 || id == 14 { 1.0 } else { 0.0 };
    if !out.is_null() {
        *out = g.params.get(&(id, scope, elem)).copied().unwrap_or(def);
    }
    NO_ERR
}
pub unsafe extern "C" fn AudioUnitAddRenderNotify(h: u64, func: u64, refcon: u64) -> OSStatus {
    let Some(u) = get_unit(h) else { return PARAM_ERR };
    lock(&u).notify.push(Cb { func, refcon });
    NO_ERR
}
pub unsafe extern "C" fn AudioUnitRemoveRenderNotify(h: u64, func: u64, refcon: u64) -> OSStatus {
    let Some(u) = get_unit(h) else { return PARAM_ERR };
    lock(&u).notify.retain(|c| !(c.func == func && c.refcon == refcon));
    NO_ERR
}

pub unsafe extern "C" fn AudioUnitInitialize(h: u64) -> OSStatus {
    let Some(u) = get_unit(h) else { return PARAM_ERR };
    lock(&u).initialized = true;
    NO_ERR
}
pub unsafe extern "C" fn AudioUnitUninitialize(h: u64) -> OSStatus {
    let Some(u) = get_unit(h) else { return PARAM_ERR };
    let (o, i, ec) = {
        let mut g = lock(&u);
        g.initialized = false;
        g.running = false;
        let ec = std::mem::take(&mut g.uses_ec);
        (g.out_stream.take(), g.in_stream.take(), ec)
    };
    drop(o);
    drop(i);
    if ec {
        release_echo_cancel();
    }
    NO_ERR
}
pub unsafe extern "C" fn AudioUnitReset(h: u64, _scope: u32, _elem: u32) -> OSStatus {
    let Some(u) = get_unit(h) else { return PARAM_ERR };
    let mut g = lock(&u);
    lock(&g.ring).clear();
    g.resamp = None;
    NO_ERR
}

// ------------------------------------------------------------------ render

const RENDER_PRE: u32 = 1 << 2;
const RENDER_POST: u32 = 1 << 3;
const RENDER_OUTPUT_IS_SILENCE: u32 = 1 << 4;

/// Calls an `AURenderCallback`.
fn call_render(cb: Cb, flags: &mut u32, ts: &AudioTimeStamp, bus: u32, frames: u32, abl: *mut AudioBufferList) -> i32 {
    guest::call(cb.func, &[cb.refcon, flags as *mut u32 as u64, ts as *const AudioTimeStamp as u64, bus as u64, frames as u64, abl as u64]) as i32
}

/// Run a render callback into `abl` laid out as `fmt`; returns interleaved f32.
fn pull_callback(cb: Cb, fmt: &Asbd, bus: u32, frames: u32, ts: &AudioTimeStamp, scratch: &mut OwnedAbl) -> Result<Vec<f32>, OSStatus> {
    let pcm = Pcm::from_asbd(fmt).ok_or(AU_FORMAT_NOT_SUPPORTED)?;
    let fb = pcm.frame_bytes();
    scratch.reset_sizes(frames as usize * fb, if pcm.interleaved { pcm.channels } else { 1 });
    let p = scratch.as_ptr();
    let mut flags = 0u32;
    let r = call_render(cb, &mut flags, ts, bus, frames, p);
    if r != 0 {
        return Err(r);
    }
    let bufs = unsafe { AudioBufferList::buffers(p) };
    let mut out = Vec::new();
    unsafe { convert::to_f32(bufs, &pcm, frames as usize, &mut out) };
    if flags & RENDER_OUTPUT_IS_SILENCE != 0 {
        out.iter_mut().for_each(|v| *v = 0.0);
    }
    Ok(out)
}

/// Interleaved f32 for `frames` frames on input bus `bus` of unit `h` (callback or connection).
fn pull_input(u: &Arc<Mutex<Unit>>, bus: u32, frames: u32, ts: &AudioTimeStamp) -> Result<Vec<f32>, OSStatus> {
    let (cb, conn, fmt) = {
        let g = lock(u);
        (g.render_cb.get(&bus).copied(), g.conn.get(&bus).copied(), g.eff_fmt(SCOPE_INPUT, bus))
    };
    if let Some(cb) = cb {
        let pcm = Pcm::from_asbd(&fmt).ok_or(AU_FORMAT_NOT_SUPPORTED)?;
        let mut scratch = OwnedAbl::new(fmt.n_buffers(), if pcm.interleaved { pcm.channels } else { 1 }, frames as usize * pcm.frame_bytes());
        return pull_callback(cb, &fmt, bus, frames, ts, &mut scratch);
    }
    if let Some((src, src_bus)) = conn {
        // render the upstream unit into our input format
        let pcm = Pcm::from_asbd(&fmt).ok_or(AU_FORMAT_NOT_SUPPORTED)?;
        let mut abl = OwnedAbl::new(fmt.n_buffers(), if pcm.interleaved { pcm.channels } else { 1 }, frames as usize * pcm.frame_bytes());
        let p = abl.as_ptr();
        let mut flags = 0u32;
        let r = unsafe { AudioUnitRender(src, &mut flags, ts, src_bus, frames, p) };
        if r != 0 {
            return Err(r);
        }
        let bufs = unsafe { AudioBufferList::buffers(p) };
        let mut out = Vec::new();
        unsafe { convert::to_f32(bufs, &pcm, frames as usize, &mut out) };
        return Ok(out);
    }
    Err(AU_NO_CONNECTION)
}

/// Records a render error for `kAudioUnitProperty_LastRenderError`.
fn render_failed(u: &Arc<Mutex<Unit>>, e: OSStatus) -> OSStatus {
    lock(u).last_error = e;
    e
}

pub unsafe extern "C" fn AudioUnitRender(h: u64, flags: *mut u32, ts: *const AudioTimeStamp, bus: u32, frames: u32, abl: *mut AudioBufferList) -> OSStatus {
    let Some(u) = get_unit(h) else { return PARAM_ERR };
    if abl.is_null() {
        return PARAM_ERR;
    }
    let now = if ts.is_null() { AudioTimeStamp::now(0.0) } else { *ts };
    let kind = lock(&u).kind;
    let bufs = AudioBufferList::buffers(abl);
    let (out_fmt, in_fmt) = {
        let g = lock(&u);
        (g.eff_fmt(SCOPE_OUTPUT, bus), g.eff_fmt(SCOPE_INPUT, bus))
    };
    let Some(opcm) = Pcm::from_asbd(&out_fmt) else { return AU_FORMAT_NOT_SUPPORTED };
    if bufs.len() < out_fmt.n_buffers() as usize {
        return AU_INVALID_PARAMETER;
    }
    // Buffers without a data pointer are pointed at the unit's own memory, valid until the
    // next render.
    let bytes = frames as usize * opcm.frame_bytes();
    if bufs.iter().any(|b| b.data.is_null()) {
        let mut g = lock(&u);
        if frames > g.max_frames.max(4096) {
            return AU_TOO_MANY_FRAMES;
        }
        g.own_buffers.resize_with(bufs.len(), Vec::new);
        for (b, own) in bufs.iter_mut().zip(g.own_buffers.iter_mut()) {
            if b.data.is_null() {
                own.resize(own.len().max(bytes), 0);
                b.data = own.as_mut_ptr();
                b.size = bytes as u32;
                b.channels = if opcm.interleaved { opcm.channels } else { 1 };
            }
        }
    }
    let samples: Vec<f32> = match kind {
        UKind::Output | UKind::Vpio if bus == 1 => {
            // captured audio for the app's input callback
            let ring = lock(&u).ring.clone();
            let ch = opcm.channels as usize;
            let mut r = lock(&ring);
            let want = frames as usize * ch;
            let mut out = Vec::with_capacity(want);
            for _ in 0..want {
                out.push(r.pop_front().unwrap_or(0.0));
            }
            out
        }
        UKind::Output | UKind::Vpio => {
            // offline pull of the app's render callback through bus 0
            let v = match pull_input(&u, 0, frames, &now) {
                Ok(v) => v,
                Err(e) => return render_failed(&u, e),
            };
            let ic = Pcm::from_asbd(&in_fmt).map(|p| p.channels as usize).unwrap_or(2);
            convert::remap(&v, ic, opcm.channels as usize, None)
        }
        UKind::Converter => {
            let Some(ip) = Pcm::from_asbd(&in_fmt) else { return AU_FORMAT_NOT_SUPPORTED };
            let ratio = if in_fmt.rate > 0.0 && out_fmt.rate > 0.0 { in_fmt.rate / out_fmt.rate } else { 1.0 };
            let need_in = if (ratio - 1.0).abs() < 1e-9 { frames } else { (frames as f64 * ratio).ceil() as u32 + 8 };
            let v = match pull_input(&u, 0, need_in, &now) {
                Ok(v) => v,
                Err(e) => return render_failed(&u, e),
            };
            let v = if (ratio - 1.0).abs() < 1e-9 {
                v
            } else {
                let mut g = lock(&u);
                if g.resamp.is_none() {
                    g.resamp = Some(Resampler::new(in_fmt.rate, out_fmt.rate, ip.channels as usize, 3));
                }
                let mut o = Vec::new();
                if let Some(r) = g.resamp.as_mut() {
                    r.process(&v, &mut o);
                }
                o
            };
            let mut v = convert::remap(&v, ip.channels as usize, opcm.channels as usize, None);
            v.resize(frames as usize * opcm.channels as usize, 0.0);
            v
        }
        UKind::Mixer => {
            let n_buses = 8;
            let ch = opcm.channels as usize;
            let mut mix = vec![0f32; frames as usize * ch];
            for b in 0..n_buses {
                let has = {
                    let g = lock(&u);
                    g.render_cb.contains_key(&b) || g.conn.contains_key(&b)
                };
                if !has {
                    continue;
                }
                let (enable, vol, pan) = {
                    let g = lock(&u);
                    (g.params.get(&(1, SCOPE_INPUT, b)).copied().unwrap_or(1.0), g.params.get(&(0, SCOPE_INPUT, b)).copied().unwrap_or(1.0), g.params.get(&(2, SCOPE_INPUT, b)).copied().unwrap_or(0.0))
                };
                if enable == 0.0 {
                    continue;
                }
                let bf = lock(&u).eff_fmt(SCOPE_INPUT, b);
                if let Ok(v) = pull_input(&u, b, frames, &now) {
                    let ic = Pcm::from_asbd(&bf).map(|p| p.channels as usize).unwrap_or(2);
                    let v = convert::remap(&v, ic, ch, None);
                    // equal-power pan for mono sources, balance for stereo ones
                    let (gl, gr) = if ch == 2 {
                        if ic == 1 {
                            let a = (pan.clamp(-1.0, 1.0) + 1.0) * std::f32::consts::FRAC_PI_4;
                            (a.cos() * std::f32::consts::SQRT_2, a.sin() * std::f32::consts::SQRT_2)
                        } else {
                            (1.0f32.min(1.0 - pan), 1.0f32.min(1.0 + pan))
                        }
                    } else {
                        (1.0, 1.0)
                    };
                    for (i, (m, s)) in mix.iter_mut().zip(v.iter()).enumerate() {
                        let g = if ch == 2 { if i % 2 == 0 { gl } else { gr } } else { 1.0 };
                        *m += s * vol * g;
                    }
                }
            }
            let master = lock(&u).params.get(&(0, SCOPE_OUTPUT, 0)).copied().unwrap_or(1.0);
            mix.iter_mut().for_each(|m| *m = (*m * master).clamp(-1.0, 1.0));
            mix
        }
    };
    convert::from_f32(&samples, &opcm, frames as usize, bufs);
    if !flags.is_null() {
        *flags = 0;
    }
    lock(&u).sample_time += frames as f64;
    NO_ERR
}

// ------------------------------------------------------------------ output units

pub unsafe extern "C" fn AudioOutputUnitStart(h: u64) -> OSStatus {
    let Some(u) = get_unit(h) else { return PARAM_ERR };
    let r = start_unit(h, &u);
    if std::env::var_os("OBUNTU_MAC_TRACE_MEDIA").is_some() {
        eprintln!("obuntu-mac[media]: AudioOutputUnitStart({h:#x}) -> {r}");
    }
    r
}
pub unsafe extern "C" fn AudioOutputUnitStop(h: u64) -> OSStatus {
    let Some(u) = get_unit(h) else { return PARAM_ERR };
    let (o, i, ec) = {
        let mut g = lock(&u);
        if !g.running {
            return NO_ERR;
        }
        g.running = false;
        let ec = std::mem::take(&mut g.uses_ec);
        (g.out_stream.take(), g.in_stream.take(), ec)
    };
    drop(o);
    drop(i);
    if ec {
        release_echo_cancel();
    }
    fire_listeners(&u, h, OUT_IS_RUNNING, SCOPE_GLOBAL, 0);
    NO_ERR
}

static EC_MODULE: Mutex<Option<usize>> = Mutex::new(None);
static EC_USERS: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(0);

pub const EC_SOURCE: &str = "obuntu-mac-ec-source";
pub const EC_SINK: &str = "obuntu-mac-ec-sink";

fn ec_devices() -> (Option<u32>, Option<u32>) {
    let ds = backend::devices();
    (ds.iter().find(|d| d.in_ch > 0 && d.uid == EC_SOURCE).map(|d| d.id), ds.iter().find(|d| d.out_ch > 0 && d.uid == EC_SINK).map(|d| d.id))
}

/// VoiceProcessingIO: the microphone goes through PipeWire's echo-cancel module (WebRTC AEC), which
/// uses what the app plays to the echo-cancel sink as its reference.  Loads the module on first use.
fn ensure_echo_cancel(gain_control: bool) -> Option<(u32, u32)> {
    if !backend::using_pipewire() {
        return None;
    }
    if let (Some(a), Some(b)) = ec_devices() {
        return Some((a, b));
    }
    {
        let mut g = lock(&EC_MODULE);
        if g.is_none() {
            let args = format!(
                "{{ library.name = aec/libspa-aec-webrtc aec.args = {{ webrtc.gain_control = {gain_control} }} node.latency = 1024/48000 monitor.mode = false \
                 capture.props = {{ node.name = \"obuntu-mac-ec-capture\" node.passive = true }} \
                 source.props = {{ node.name = \"{EC_SOURCE}\" node.description = \"Obuntu echo-cancelled microphone\" }} \
                 sink.props = {{ node.name = \"{EC_SINK}\" node.description = \"Obuntu echo-cancel reference\" }} \
                 playback.props = {{ node.name = \"obuntu-mac-ec-playback\" node.passive = true }} }}"
            );
            *g = super::pw::load_module("libpipewire-module-echo-cancel", &args);
        }
        g.as_ref()?;
    }
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
    loop {
        if let Some(p) = super::pw::get() {
            p.sync();
        }
        if let (Some(a), Some(b)) = ec_devices() {
            return Some((a, b));
        }
        if std::time::Instant::now() > deadline {
            let m = lock(&EC_MODULE).take();
            if let Some(m) = m {
                super::pw::unload_module(m);
            }
            return None;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
}

fn release_echo_cancel() {
    if EC_USERS.fetch_sub(1, Ordering::SeqCst) <= 1 {
        let m = lock(&EC_MODULE).take();
        if let Some(m) = m {
            super::pw::unload_module(m);
        }
    }
}

/// `kAudioOutputUnitProperty_ChannelMap` of an element: for each destination channel, the
/// source channel feeding it (-1 for silence).
fn channel_map(u: &Unit, scope: u32, elem: u32) -> Option<Vec<i32>> {
    let raw = u.props_raw.get(&(OUT_CHANNEL_MAP, scope, elem))?;
    Some(raw.chunks_exact(4).map(|b| i32::from_ne_bytes([b[0], b[1], b[2], b[3]])).collect())
}

fn start_unit(h: u64, u: &Arc<Mutex<Unit>>) -> OSStatus {
    let (kind, enable_in, enable_out, device, buffer_frames, in_fmt0, out_fmt1) = {
        let mut g = lock(u);
        if !matches!(g.kind, UKind::Output | UKind::Vpio) {
            return AU_INVALID_PROPERTY;
        }
        if g.running {
            return NO_ERR;
        }
        if !g.initialized {
            g.initialized = true;
        }
        (g.kind, g.enable_in, g.enable_out, g.device, g.buffer_frames, g.eff_fmt(SCOPE_INPUT, 0), g.eff_fmt(SCOPE_OUTPUT, 1))
    };
    let bypass = lock(u).props_raw.get(&(VOICE_BYPASS, SCOPE_GLOBAL, 0)).map(|v| v.first().copied().unwrap_or(0) != 0).unwrap_or(false);
    let mut uses_ec = false;
    let (vp_src, vp_snk) = if kind == UKind::Vpio && !bypass {
        let agc = lock(u).props_raw.get(&(VOICE_AGC, SCOPE_GLOBAL, 0)).map_or(true, |v| v.iter().any(|b| *b != 0));
        match ensure_echo_cancel(agc) {
            Some((a, b)) => {
                uses_ec = true;
                EC_USERS.fetch_add(1, Ordering::SeqCst);
                (Some(a), Some(b))
            }
            None => return AU_FAILED_INIT,
        }
    } else {
        (None, None)
    };
    let mut out_stream = None;
    let mut in_stream = None;
    if enable_out {
        let Some(pcm) = Pcm::from_asbd(&in_fmt0) else { return AU_FORMAT_NOT_SUPPORTED };
        let dev = if let Some(s) = vp_snk {
            s
        } else if device != 0 && backend::device(device).map(|d| d.out_ch > 0).unwrap_or(false) {
            device
        } else {
            backend::default_output()
        };
        // The map may address device channels beyond the app's own.
        let map = {
            let g = lock(u);
            channel_map(&g, SCOPE_OUTPUT, 0).or_else(|| channel_map(&g, SCOPE_INPUT, 0))
        };
        let channels = map.as_ref().map_or(pcm.channels, |m| m.len() as u32).max(1);
        let spec = OpenSpec { device: dev, rate: in_fmt0.rate as u32, channels, frames: buffer_frames, name: backend::app_name(), role: if kind == UKind::Vpio { "Communication" } else { "Music" }, echo_cancel: false };
        let uu = u.clone();
        let fmt = in_fmt0;
        let mut scratch = OwnedAbl::new(fmt.n_buffers(), if pcm.interleaved { pcm.channels } else { 1 }, 4096 * pcm.frame_bytes());
        let mut sample_time = 0f64;
        let io = StreamIo::Out(Box::new(move |out: &mut [f32], frames: u32| {
            guest::attach_thread();
            let (cb, notify, gain) = {
                let g = lock(&uu);
                let vol = g.params.get(&(14, SCOPE_GLOBAL, 0)).copied().unwrap_or(1.0);
                let mute = g.props_raw.get(&(VOICE_MUTE_OUT, SCOPE_GLOBAL, 0)).is_some_and(|v| v.iter().any(|b| *b != 0));
                (g.render_cb.get(&0).copied(), g.notify.clone(), if mute { 0.0 } else { vol })
            };
            let ts = AudioTimeStamp::now(sample_time);
            sample_time += frames as f64;
            for n in &notify {
                let mut flags = RENDER_PRE;
                call_render(*n, &mut flags, &ts, 0, frames, std::ptr::null_mut());
            }
            let rendered = match cb {
                Some(cb) => pull_callback(cb, &fmt, 0, frames, &ts, &mut scratch),
                None => pull_input(&uu, 0, frames, &ts),
            };
            let samples = match rendered {
                Ok(v) => v,
                Err(e) => {
                    render_failed(&uu, e);
                    out.fill(0.0);
                    return;
                }
            };
            for n in &notify {
                let mut flags = RENDER_POST;
                call_render(*n, &mut flags, &ts, 0, frames, if cb.is_some() { scratch.as_ptr() } else { std::ptr::null_mut() });
            }
            let mapped = match &map {
                Some(m) => convert::remap(&samples, pcm.channels as usize, m.len(), Some(m)),
                None => samples,
            };
            let n = out.len().min(mapped.len());
            for (o, v) in out.iter_mut().zip(&mapped) {
                *o = v * gain;
            }
            out[n..].fill(0.0);
        }));
        match backend::open_stream(&spec, io) {
            Ok(s) => out_stream = Some(s),
            Err(_) => return AU_FAILED_INIT,
        }
    }
    if enable_in {
        let Some(pcm) = Pcm::from_asbd(&out_fmt1) else { return AU_FORMAT_NOT_SUPPORTED };
        let dev = if let Some(s) = vp_src {
            s
        } else if device != 0 && backend::device(device).map(|d| d.in_ch > 0).unwrap_or(false) {
            device
        } else {
            backend::default_input()
        };
        let spec = OpenSpec { device: dev, rate: out_fmt1.rate as u32, channels: pcm.channels, frames: buffer_frames, name: backend::app_name(), role: if kind == UKind::Vpio { "Communication" } else { "Music" }, echo_cancel: false };
        let uu = u.clone();
        let ring = lock(u).ring.clone();
        let ch = pcm.channels as usize;
        let mut sample_time = 0f64;
        let io = StreamIo::In(Box::new(move |inp: &[f32], frames: u32| {
            guest::attach_thread();
            {
                let mut r = lock(&ring);
                r.extend(inp.iter().copied());
                let cap = 48000 * ch * 2;
                while r.len() > cap {
                    r.pop_front();
                }
            }
            let icb = lock(&uu).input_cb;
            if icb.func != 0 {
                let ts = AudioTimeStamp::now(sample_time);
                let mut flags = 0u32;
                call_render(icb, &mut flags, &ts, 1, frames, std::ptr::null_mut());
            }
            sample_time += frames as f64;
        }));
        match backend::open_stream(&spec, io) {
            Ok(s) => in_stream = Some(s),
            Err(_) => return AU_FAILED_INIT,
        }
    }
    if let Some(s) = &out_stream {
        s.start();
    }
    if let Some(s) = &in_stream {
        s.start();
    }
    {
        let mut g = lock(u);
        g.out_stream = out_stream;
        g.in_stream = in_stream;
        g.running = true;
        g.uses_ec = uses_ec;
    }
    fire_listeners(u, h, OUT_IS_RUNNING, SCOPE_GLOBAL, 0);
    NO_ERR
}

crate::by_value! {
    obuntu_au_set_parameter: |a| {
        let (h, id, scope, elem) = (a.int(), a.int() as u32, a.int() as u32, a.int() as u32);
        let v = a.f32();
        a.ret_int(unsafe { AudioUnitSetParameter(h, id, scope, elem, v) } as u32 as u64);
    }
}

pub fn register_symbols(syms: &mut HashMap<&'static str, usize>) {
    let entries: &[(&'static str, *const ())] = &[
        ("_AudioComponentFindNext", AudioComponentFindNext as *const ()),
        ("_AudioComponentGetDescription", AudioComponentGetDescription as *const ()),
        ("_AudioComponentGetVersion", AudioComponentGetVersion as *const ()),
        ("_AudioComponentCopyName", AudioComponentCopyName as *const ()),
        ("_AudioComponentCount", AudioComponentCount as *const ()),
        ("_AudioComponentInstanceNew", AudioComponentInstanceNew as *const ()),
        ("_AudioComponentInstanceDispose", AudioComponentInstanceDispose as *const ()),
        ("_AudioComponentInstanceGetComponent", AudioComponentInstanceGetComponent as *const ()),
        ("_AudioUnitGetPropertyInfo", AudioUnitGetPropertyInfo as *const ()),
        ("_AudioUnitGetProperty", AudioUnitGetProperty as *const ()),
        ("_AudioUnitSetProperty", AudioUnitSetProperty as *const ()),
        ("_AudioUnitAddPropertyListener", AudioUnitAddPropertyListener as *const ()),
        ("_AudioUnitRemovePropertyListenerWithUserData", AudioUnitRemovePropertyListenerWithUserData as *const ()),
        ("_AudioUnitGetParameter", AudioUnitGetParameter as *const ()),
        ("_AudioUnitAddRenderNotify", AudioUnitAddRenderNotify as *const ()),
        ("_AudioUnitRemoveRenderNotify", AudioUnitRemoveRenderNotify as *const ()),
        ("_AudioUnitInitialize", AudioUnitInitialize as *const ()),
        ("_AudioUnitUninitialize", AudioUnitUninitialize as *const ()),
        ("_AudioUnitReset", AudioUnitReset as *const ()),
        ("_AudioUnitRender", AudioUnitRender as *const ()),
        ("_AudioOutputUnitStart", AudioOutputUnitStart as *const ()),
        ("_AudioOutputUnitStop", AudioOutputUnitStop as *const ()),
    ];
    syms.extend(entries.iter().map(|&(name, f)| (name, f as usize)));
    syms.insert("_AudioUnitSetParameter", crate::args::swift_entry_addr!(obuntu_au_set_parameter));
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicU32;

    static PHASE: Mutex<f64> = Mutex::new(0.0);
    static CALLS: AtomicU32 = AtomicU32::new(0);

    // Render callback: 440 Hz sine, float32 non-interleaved stereo, 48 kHz.
    extern "C" fn sine_cb(_refcon: u64, _flags: *mut u32, _ts: *const AudioTimeStamp, _bus: u32, frames: u32, abl: *mut AudioBufferList) -> i32 {
        let bufs = unsafe { AudioBufferList::buffers(abl) };
        let mut ph = lock(&PHASE);
        for i in 0..frames as usize {
            let v = (*ph * 2.0 * std::f64::consts::PI).sin() as f32 * 0.5;
            for b in bufs.iter() {
                unsafe { *(b.data as *mut f32).add(i) = v };
            }
            *ph += 440.0 / 48000.0;
            if *ph >= 1.0 {
                *ph -= 1.0;
            }
        }
        CALLS.fetch_add(1, Ordering::SeqCst);
        0
    }
    // 1 kHz int16 interleaved source for the converter test
    extern "C" fn s16_cb(_refcon: u64, _flags: *mut u32, _ts: *const AudioTimeStamp, _bus: u32, frames: u32, abl: *mut AudioBufferList) -> i32 {
        let bufs = unsafe { AudioBufferList::buffers(abl) };
        static N: AtomicU64 = AtomicU64::new(0);
        let n0 = N.fetch_add(frames as u64, Ordering::SeqCst);
        for i in 0..frames as usize {
            let v = (((n0 + i as u64) as f64 * 1000.0 / 44100.0 * 2.0 * std::f64::consts::PI).sin() * 16000.0) as i16;
            unsafe {
                *(bufs[0].data as *mut i16).add(i * 2) = v;
                *(bufs[0].data as *mut i16).add(i * 2 + 1) = v;
            }
        }
        0
    }

    fn freq(s: &[f32], rate: f64) -> f64 {
        let mut crossings = Vec::new();
        for i in 1..s.len() {
            if s[i - 1] < 0.0 && s[i] >= 0.0 {
                crossings.push(i as f64 - 1.0 + (-s[i - 1] / (s[i] - s[i - 1])) as f64);
            }
        }
        if crossings.len() < 3 {
            return 0.0;
        }
        (crossings.len() - 1) as f64 / (crossings[crossings.len() - 1] - crossings[0]) * rate
    }

    #[test]
    fn auhal_sine_reaches_the_sink() {
        backend::force_null();
        let dev = backend::null_device("test sink", true);
        unsafe {
            let desc = CompDesc { ty: T_OUTPUT, sub: fourcc(b"ahal"), mfr: MFR_APPLE, ..Default::default() };
            let comp = AudioComponentFindNext(0, &desc);
            assert_ne!(comp, 0);
            let mut au = 0u64;
            assert_eq!(AudioComponentInstanceNew(comp, &mut au), 0);
            let d = dev;
            assert_eq!(AudioUnitSetProperty(au, OUT_CURRENT_DEVICE, SCOPE_GLOBAL, 0, &d as *const u32 as *const u8, 4), 0);
            let fmt = Asbd::pcm_f32(48000.0, 2, false);
            assert_eq!(AudioUnitSetProperty(au, P_STREAM_FORMAT, SCOPE_INPUT, 0, &fmt as *const Asbd as *const u8, 40), 0);
            let cb: [u64; 2] = [sine_cb as *const () as u64, 0];
            assert_eq!(AudioUnitSetProperty(au, P_SET_RENDER_CB, SCOPE_INPUT, 0, cb.as_ptr() as *const u8, 16), 0);
            assert_eq!(AudioUnitInitialize(au), 0);
            assert_eq!(AudioOutputUnitStart(au), 0);
            std::thread::sleep(std::time::Duration::from_millis(900));
            assert_eq!(AudioOutputUnitStop(au), 0);
            assert_eq!(AudioUnitUninitialize(au), 0);
            assert_eq!(AudioComponentInstanceDispose(au), 0);
        }
        let (frames, rate, ch) = backend::null_captured(dev).unwrap();
        assert_eq!((rate, ch), (48000, 2));
        assert!(frames.len() > 2 * 48000 / 2, "captured only {} samples", frames.len());
        // left channel of the interleaved capture
        let left: Vec<f32> = frames.iter().step_by(2).copied().collect();
        let f = freq(&left[512..], 48000.0);
        assert!((f - 440.0).abs() < 2.0, "captured frequency {f}");
        let peak = left.iter().fold(0f32, |m, v| m.max(v.abs()));
        assert!((peak - 0.5).abs() < 0.01, "peak {peak}");
        assert!(CALLS.load(Ordering::SeqCst) > 10);
    }

    #[test]
    fn auhal_converts_int16_interleaved_client_format() {
        backend::force_null();
        let dev = backend::null_device("test sink 2", true);
        unsafe {
            let desc = CompDesc { ty: T_OUTPUT, sub: fourcc(b"ahal"), mfr: MFR_APPLE, ..Default::default() };
            let mut au = 0u64;
            assert_eq!(AudioComponentInstanceNew(AudioComponentFindNext(0, &desc), &mut au), 0);
            let d = dev;
            AudioUnitSetProperty(au, OUT_CURRENT_DEVICE, SCOPE_GLOBAL, 0, &d as *const u32 as *const u8, 4);
            let fmt = Asbd::pcm_s16(44100.0, 2, true);
            assert_eq!(AudioUnitSetProperty(au, P_STREAM_FORMAT, SCOPE_INPUT, 0, &fmt as *const Asbd as *const u8, 40), 0);
            let cb: [u64; 2] = [s16_cb as *const () as u64, 0];
            AudioUnitSetProperty(au, P_SET_RENDER_CB, SCOPE_INPUT, 0, cb.as_ptr() as *const u8, 16);
            AudioUnitInitialize(au);
            assert_eq!(AudioOutputUnitStart(au), 0);
            std::thread::sleep(std::time::Duration::from_millis(700));
            AudioOutputUnitStop(au);
            AudioComponentInstanceDispose(au);
        }
        let (frames, rate, ch) = backend::null_captured(dev).unwrap();
        assert_eq!((rate, ch), (44100, 2));
        let left: Vec<f32> = frames.iter().step_by(2).copied().collect();
        let f = freq(&left[512..], 44100.0);
        assert!((f - 1000.0).abs() < 3.0, "frequency after int16->f32 {f}");
        let peak = left.iter().fold(0f32, |m, v| m.max(v.abs()));
        assert!((peak - 16000.0 / 32768.0).abs() < 0.01, "peak {peak}");
    }

    #[test]
    fn auhal_capture_input_callback() {
        backend::force_null();
        let dev = backend::null_device("test mic", true);
        let samples: Vec<f32> = (0..48000).map(|i| ((i as f64) * 2.0 * std::f64::consts::PI * 300.0 / 48000.0).sin() as f32 * 0.25).collect();
        backend::null_feed_input(dev, &samples);
        static GOT: Mutex<Vec<f32>> = Mutex::new(Vec::new());
        static AU: AtomicU64 = AtomicU64::new(0);
        extern "C" fn input_cb(_rc: u64, flags: *mut u32, ts: *const AudioTimeStamp, bus: u32, frames: u32, _abl: *mut AudioBufferList) -> i32 {
            // pull the captured frames the way AUHAL clients do
            let mut abl = OwnedAbl::new(1, 1, frames as usize * 4);
            let r = unsafe { AudioUnitRender(AU.load(Ordering::SeqCst), flags, ts, bus, frames, abl.as_ptr()) };
            if r == 0 {
                let bufs = unsafe { AudioBufferList::buffers(abl.as_ptr()) };
                let v = unsafe { std::slice::from_raw_parts(bufs[0].data as *const f32, frames as usize) };
                lock(&GOT).extend_from_slice(v);
            }
            0
        }
        unsafe {
            let desc = CompDesc { ty: T_OUTPUT, sub: fourcc(b"ahal"), mfr: MFR_APPLE, ..Default::default() };
            let mut au = 0u64;
            AudioComponentInstanceNew(AudioComponentFindNext(0, &desc), &mut au);
            AU.store(au, Ordering::SeqCst);
            let on = 1u32;
            let off = 0u32;
            assert_eq!(AudioUnitSetProperty(au, OUT_ENABLE_IO, SCOPE_INPUT, 1, &on as *const u32 as *const u8, 4), 0);
            assert_eq!(AudioUnitSetProperty(au, OUT_ENABLE_IO, SCOPE_OUTPUT, 0, &off as *const u32 as *const u8, 4), 0);
            let d = dev;
            AudioUnitSetProperty(au, OUT_CURRENT_DEVICE, SCOPE_GLOBAL, 0, &d as *const u32 as *const u8, 4);
            let fmt = Asbd::pcm_f32(48000.0, 1, true);
            assert_eq!(AudioUnitSetProperty(au, P_STREAM_FORMAT, SCOPE_OUTPUT, 1, &fmt as *const Asbd as *const u8, 40), 0);
            let cb: [u64; 2] = [input_cb as *const () as u64, 0];
            assert_eq!(AudioUnitSetProperty(au, OUT_SET_INPUT_CB, SCOPE_GLOBAL, 0, cb.as_ptr() as *const u8, 16), 0);
            AudioUnitInitialize(au);
            assert_eq!(AudioOutputUnitStart(au), 0);
            std::thread::sleep(std::time::Duration::from_millis(1300));
            AudioOutputUnitStop(au);
            AudioComponentInstanceDispose(au);
        }
        let got = lock(&GOT).clone();
        assert!(got.len() >= 40000, "got {} frames", got.len());
        let f = freq(&got[256..40000], 48000.0);
        assert!((f - 300.0).abs() < 2.0, "captured mic frequency {f}");
    }

    #[test]
    fn auhal_default_output_format_matches_stereo_device() {
        backend::force_null();
        let dev = backend::null_device_shaped("stereo sink", 1, 2, false);
        unsafe {
            let desc = CompDesc { ty: T_OUTPUT, sub: fourcc(b"ahal"), mfr: MFR_APPLE, ..Default::default() };
            let mut au = 0u64;
            assert_eq!(AudioComponentInstanceNew(AudioComponentFindNext(0, &desc), &mut au), 0);
            assert_eq!(AudioUnitSetProperty(au, OUT_CURRENT_DEVICE, SCOPE_GLOBAL, 0, &dev as *const u32 as *const u8, 4), 0);
            let mut fmt = Asbd::default();
            let mut sz = std::mem::size_of::<Asbd>() as u32;
            assert_eq!(AudioUnitGetProperty(au, P_STREAM_FORMAT, SCOPE_OUTPUT, 0, &mut fmt as *mut Asbd as *mut u8, &mut sz), 0);
            assert_eq!(fmt.channels, 2, "stereo output device must report 2 channels, not 4");
            AudioComponentInstanceDispose(au);
        }
    }
}
