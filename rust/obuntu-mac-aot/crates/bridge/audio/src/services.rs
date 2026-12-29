//! AudioServices: system sounds. A sound ID names an audio file (any format AudioFile reads); playing
//! it streams the decoded audio to the default output through the audio backend.  The alert IDs
//! play the freedesktop sound theme's alert sounds (/usr/share/sounds/freedesktop/stereo) when that
//! theme is installed.

use super::backend::{self, OpenSpec, StreamIo};
use super::file;
use super::types::*;
use crate::cf::{self, CFTypeRef};
use std::collections::HashMap;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

pub struct Sound {
    pcm: Arc<Vec<f32>>,
    rate: u32,
    channels: u32,
    is_ui: bool,
    complete_if_app_dies: bool,
    completion: Option<(u64, u64)>, // C function, user data
}

static SOUNDS: Mutex<Option<HashMap<u32, Sound>>> = Mutex::new(None);
static NEXT: AtomicU32 = AtomicU32::new(0x100);

pub const SOUND_USER_PREFERRED_ALERT: u32 = 0x1000;
pub const SOUND_FLASH_SCREEN: u32 = 0x0FFE;
pub const SOUND_VIBRATE: u32 = 0x0FFF;

/// Decode a whole file to interleaved f32.
pub fn load_pcm(path: &str) -> Option<(Vec<f32>, u32, u32)> {
    let url = cf::url_from_path(path);
    let mut ext = 0u64;
    unsafe {
        if file::ExtAudioFileOpenURL(url, &mut ext) != 0 {
            return None;
        }
        let mut ff = Asbd::default();
        let mut sz = 40u32;
        if file::ExtAudioFileGetProperty(ext, fourcc(b"ffmt"), &mut sz, &mut ff as *mut Asbd as *mut u8) != 0 {
            file::ExtAudioFileDispose(ext);
            return None;
        }
        let ch = ff.channels.clamp(1, 2);
        let client = Asbd::pcm_f32(ff.rate, ch, true);
        if file::ExtAudioFileSetProperty(ext, fourcc(b"cfmt"), 40, &client as *const Asbd as *const u8) != 0 {
            file::ExtAudioFileDispose(ext);
            return None;
        }
        let mut out = Vec::new();
        loop {
            let mut abl = OwnedAbl::new(1, ch, 4096 * 4 * ch as usize);
            let mut n = 4096u32;
            if file::ExtAudioFileRead(ext, &mut n, abl.as_ptr()) != 0 || n == 0 {
                break;
            }
            let b = AudioBufferList::buffers(abl.as_ptr());
            out.extend_from_slice(std::slice::from_raw_parts(b[0].data as *const f32, n as usize * ch as usize));
        }
        file::ExtAudioFileDispose(ext);
        if out.is_empty() { None } else { Some((out, ff.rate as u32, ch)) }
    }
}

pub unsafe extern "C" fn AudioServicesCreateSystemSoundID(url: CFTypeRef, out: *mut u32) -> OSStatus {
    if out.is_null() {
        return PARAM_ERR;
    }
    let Some(path) = cf::url_fs_path(url) else { return -1500 };
    let Some((pcm, rate, channels)) = load_pcm(&path) else { return -1500 }; // kAudioServicesBadSpecifierSizeError-ish: the file cannot be read
    let id = NEXT.fetch_add(1, Ordering::SeqCst);
    lock(&SOUNDS).get_or_insert_with(HashMap::new).insert(id, Sound { pcm: Arc::new(pcm), rate, channels, is_ui: true, complete_if_app_dies: false, completion: None });
    *out = id;
    NO_ERR
}
pub unsafe extern "C" fn AudioServicesDisposeSystemSoundID(id: u32) -> OSStatus {
    if lock(&SOUNDS).as_mut().and_then(|m| m.remove(&id)).is_some() { NO_ERR } else { -1501 }
}

/// Play `pcm` once on the default output. Returns when the sound has finished.
pub fn play_blocking(pcm: Arc<Vec<f32>>, rate: u32, channels: u32) -> bool {
    let dev = backend::default_output();
    if dev == 0 {
        return false;
    }
    let total = pcm.len() / channels.max(1) as usize;
    let pos = Arc::new(Mutex::new(0usize));
    let done = Arc::new((Mutex::new(false), std::sync::Condvar::new()));
    let (p2, d2, pcm2) = (pos.clone(), done.clone(), pcm.clone());
    let ch = channels as usize;
    let spec = OpenSpec { device: dev, rate, channels, frames: 512, name: backend::app_name(), role: "Event", echo_cancel: false };
    let io = StreamIo::Out(Box::new(move |out: &mut [f32], frames: u32| {
        let mut p = lock(&p2);
        let n = (frames as usize).min(total.saturating_sub(*p));
        out[..n * ch].copy_from_slice(&pcm2[*p * ch..(*p + n) * ch]);
        for o in out[n * ch..].iter_mut() {
            *o = 0.0;
        }
        *p += n;
        if *p >= total {
            *lock(&d2.0) = true;
            d2.1.notify_all();
        }
    }));
    let Ok(stream) = backend::open_stream(&spec, io) else { return false };
    stream.start();
    let secs = total as f64 / rate.max(1) as f64 + 3.0;
    let g = lock(&done.0);
    let _ = done.1.wait_timeout_while(g, std::time::Duration::from_secs_f64(secs), |d| !*d);
    // let the last buffer drain to the sink before closing
    std::thread::sleep(std::time::Duration::from_millis(60));
    true
}

fn play_id(id: u32, completion: Option<*mut u8>) {
    let snd = lock(&SOUNDS).as_ref().and_then(|m| m.get(&id).map(|s| (s.pcm.clone(), s.rate, s.channels, s.completion)));
    let block = completion.map(|b| crate::guest::copy_block(b as u64));
    let Some((pcm, rate, ch, registered)) = snd else {
        if let Some(b) = block {
            crate::guest::call_block(b, &[]);
        }
        return;
    };
    std::thread::Builder::new()
        .name("obuntu-system-sound".into())
        .spawn(move || {
            crate::guest::attach_thread();
            play_blocking(pcm, rate, ch);
            if let Some(b) = block {
                crate::guest::call_block(b, &[]);
                crate::guest::release_block(b);
            }
            if let Some((f, user)) = registered {
                crate::guest::call(f, &[id as u64, user]);
            }
        })
        .ok();
}

fn alert_theme_sound(id: u32) -> Option<String> {
    let name = match id {
        SOUND_USER_PREFERRED_ALERT => "dialog-warning",
        _ => return None,
    };
    for ext in ["oga", "ogg", "wav"] {
        let p = format!("/usr/share/sounds/freedesktop/stereo/{name}.{ext}");
        if std::path::Path::new(&p).exists() {
            return Some(p);
        }
    }
    None
}

fn play_alert(id: u32, completion: Option<*mut u8>) {
    let loaded = lock(&SOUNDS).as_ref().map(|m| m.contains_key(&id)).unwrap_or(false);
    if !loaded {
        if let Some(path) = alert_theme_sound(id) {
            if let Some((pcm, rate, channels)) = load_pcm(&path) {
                lock(&SOUNDS).get_or_insert_with(HashMap::new).insert(id, Sound { pcm: Arc::new(pcm), rate, channels, is_ui: true, complete_if_app_dies: false, completion: None });
            }
        }
    }
    play_id(id, completion);
}

pub unsafe extern "C" fn AudioServicesPlaySystemSound(id: u32) {
    play_id(id, None);
}
pub unsafe extern "C" fn AudioServicesPlaySystemSoundWithCompletion(id: u32, block: *mut u8) {
    play_id(id, Some(block));
}
pub unsafe extern "C" fn AudioServicesPlayAlertSound(id: u32) {
    play_alert(id, None);
}
pub unsafe extern "C" fn AudioServicesPlayAlertSoundWithCompletion(id: u32, block: *mut u8) {
    play_alert(id, Some(block));
}
pub unsafe extern "C" fn AudioServicesAddSystemSoundCompletion(id: u32, _rl: u64, _mode: u64, func: u64, user: u64) -> OSStatus {
    match lock(&SOUNDS).as_mut().and_then(|m| m.get_mut(&id)) {
        Some(s) => {
            s.completion = Some((func, user));
            NO_ERR
        }
        None => -1501,
    }
}
pub unsafe extern "C" fn AudioServicesRemoveSystemSoundCompletion(id: u32) {
    if let Some(s) = lock(&SOUNDS).as_mut().and_then(|m| m.get_mut(&id)) {
        s.completion = None;
    }
}

const P_IS_UI: u32 = fourcc(b"isui");
const P_COMPLETE_IF_DIES: u32 = fourcc(b"ifdi");

pub unsafe extern "C" fn AudioServicesGetPropertyInfo(prop: u32, spec_size: u32, spec: *const u8, size: *mut u32, writable: *mut u32) -> OSStatus {
    if (prop != P_IS_UI && prop != P_COMPLETE_IF_DIES) || spec_size < 4 || spec.is_null() {
        return err(b"pty?");
    }
    if !size.is_null() {
        *size = 4;
    }
    if !writable.is_null() {
        *writable = 1;
    }
    NO_ERR
}
pub unsafe extern "C" fn AudioServicesGetProperty(prop: u32, spec_size: u32, spec: *const u8, size: *mut u32, data: *mut u8) -> OSStatus {
    if (prop != P_IS_UI && prop != P_COMPLETE_IF_DIES) || spec_size < 4 || spec.is_null() || size.is_null() || data.is_null() {
        return err(b"pty?");
    }
    let id = (spec as *const u32).read_unaligned();
    let v = lock(&SOUNDS).as_ref().and_then(|m| m.get(&id).map(|s| if prop == P_IS_UI { s.is_ui } else { s.complete_if_app_dies }));
    let Some(v) = v else { return -1501 };
    (data as *mut u32).write_unaligned(v as u32);
    *size = 4;
    NO_ERR
}
pub unsafe extern "C" fn AudioServicesSetProperty(prop: u32, spec_size: u32, spec: *const u8, n: u32, data: *const u8) -> OSStatus {
    if (prop != P_IS_UI && prop != P_COMPLETE_IF_DIES) || spec_size < 4 || spec.is_null() || n < 4 || data.is_null() {
        return err(b"pty?");
    }
    let id = (spec as *const u32).read_unaligned();
    let v = (data as *const u32).read_unaligned() != 0;
    match lock(&SOUNDS).as_mut().and_then(|m| m.get_mut(&id)) {
        Some(s) => {
            if prop == P_IS_UI {
                s.is_ui = v;
            } else {
                s.complete_if_app_dies = v;
            }
            NO_ERR
        }
        None => -1501,
    }
}

// ---------------------------------------------------------------- CoreAudioClock (`CAClock*`)

#[repr(C)]
#[derive(Clone, Copy)]
pub struct CaClockTime {
    pub format: u32,
    pub reserved: u32,
    pub payload: [u8; 24],
}

const CLOCK_UNKNOWN_PROPERTY: OSStatus = -66816;
const CLOCK_CANNOT_SET: OSStatus = -66813;

struct CaClockState {
    running: bool,
    started_at: std::time::Instant,
    base_seconds: f64,
    start_seconds: f64,
    play_rate: f64,
    tempo_bpm: f64,
    sample_rate: f64,
    timebase_source: u32,
    sync_mode: u32,
}

impl CaClockState {
    fn new() -> Self {
        Self {
            running: false,
            started_at: std::time::Instant::now(),
            base_seconds: 0.0,
            start_seconds: 0.0,
            play_rate: 1.0,
            tempo_bpm: 120.0,
            sample_rate: 48000.0,
            timebase_source: fourcc(b"host"),
            sync_mode: fourcc(b"intr"),
        }
    }

    fn current_seconds(&self) -> f64 {
        if self.running {
            self.base_seconds + self.started_at.elapsed().as_secs_f64() * self.play_rate
        } else {
            self.base_seconds
        }
    }

    fn encode_time(&self, format: u32, seconds: f64) -> CaClockTime {
        let mut t = CaClockTime { format, reserved: 0, payload: [0u8; 24] };
        match format {
            x if x == fourcc(b"host") => {
                let ns = (seconds.max(0.0) * 1e9) as u64;
                t.payload[..8].copy_from_slice(&ns.to_ne_bytes());
            }
            x if x == fourcc(b"smpl") => {
                let v = seconds * self.sample_rate;
                t.payload[..8].copy_from_slice(&v.to_ne_bytes());
            }
            x if x == fourcc(b"beat") => {
                let v = seconds * (self.tempo_bpm / 60.0);
                t.payload[..8].copy_from_slice(&v.to_ne_bytes());
            }
            _ => {
                t.payload[..8].copy_from_slice(&seconds.to_ne_bytes());
            }
        }
        t
    }

    fn decode_seconds(&self, t: &CaClockTime) -> f64 {
        let mut b = [0u8; 8];
        b.copy_from_slice(&t.payload[..8]);
        match t.format {
            x if x == fourcc(b"host") => u64::from_ne_bytes(b) as f64 / 1e9,
            x if x == fourcc(b"smpl") => f64::from_ne_bytes(b) / self.sample_rate.max(1.0),
            x if x == fourcc(b"beat") => f64::from_ne_bytes(b) / (self.tempo_bpm.max(1.0) / 60.0),
            _ => f64::from_ne_bytes(b),
        }
    }
}

static CLOCKS: Mutex<Option<HashMap<u64, CaClockState>>> = Mutex::new(None);
static NEXT_CLOCK: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0x434C_0001);

pub unsafe extern "C" fn CAClockNew(_flags: u32, out: *mut u64) -> OSStatus {
    if out.is_null() {
        return PARAM_ERR;
    }
    let id = NEXT_CLOCK.fetch_add(1, Ordering::SeqCst);
    lock(&CLOCKS).get_or_insert_with(HashMap::new).insert(id, CaClockState::new());
    *out = id;
    NO_ERR
}

pub unsafe extern "C" fn CAClockDispose(clock: u64) -> OSStatus {
    if lock(&CLOCKS).as_mut().and_then(|m| m.remove(&clock)).is_some() { NO_ERR } else { PARAM_ERR }
}

pub unsafe extern "C" fn CAClockStart(clock: u64) -> OSStatus {
    let mut g = lock(&CLOCKS);
    let Some(c) = g.as_mut().and_then(|m| m.get_mut(&clock)) else { return PARAM_ERR };
    if !c.running {
        c.started_at = std::time::Instant::now();
        c.start_seconds = c.base_seconds;
        c.running = true;
    }
    NO_ERR
}

pub unsafe extern "C" fn CAClockStop(clock: u64) -> OSStatus {
    let mut g = lock(&CLOCKS);
    let Some(c) = g.as_mut().and_then(|m| m.get_mut(&clock)) else { return PARAM_ERR };
    if c.running {
        c.base_seconds = c.current_seconds();
        c.running = false;
    }
    NO_ERR
}

pub unsafe extern "C" fn CAClockGetCurrentTime(clock: u64, fmt: u32, out: *mut CaClockTime) -> OSStatus {
    if out.is_null() {
        return PARAM_ERR;
    }
    let g = lock(&CLOCKS);
    let Some(c) = g.as_ref().and_then(|m| m.get(&clock)) else { return PARAM_ERR };
    *out = c.encode_time(fmt, c.current_seconds());
    NO_ERR
}

pub unsafe extern "C" fn CAClockSetCurrentTime(clock: u64, t: *const CaClockTime) -> OSStatus {
    if t.is_null() {
        return PARAM_ERR;
    }
    let mut g = lock(&CLOCKS);
    let Some(c) = g.as_mut().and_then(|m| m.get_mut(&clock)) else { return PARAM_ERR };
    c.base_seconds = c.decode_seconds(&*t);
    c.started_at = std::time::Instant::now();
    NO_ERR
}

pub unsafe extern "C" fn CAClockGetStartTime(clock: u64, fmt: u32, out: *mut CaClockTime) -> OSStatus {
    if out.is_null() {
        return PARAM_ERR;
    }
    let g = lock(&CLOCKS);
    let Some(c) = g.as_ref().and_then(|m| m.get(&clock)) else { return PARAM_ERR };
    *out = c.encode_time(fmt, c.start_seconds);
    NO_ERR
}

pub unsafe extern "C" fn CAClockGetPropertyInfo(
    _clock: u64,
    prop: u32,
    out_size: *mut u32,
    out_writable: *mut u8,
) -> OSStatus {
    let (sz, wr) = match prop {
        x if x == fourcc(b"itbs") || x == fourcc(b"synm") => (4u32, 1u8),
        x if x == fourcc(b"plrt") || x == fourcc(b"tmpo") || x == fourcc(b"srte") => (8u32, 1u8),
        _ => return CLOCK_UNKNOWN_PROPERTY,
    };
    if !out_size.is_null() {
        *out_size = sz;
    }
    if !out_writable.is_null() {
        *out_writable = wr;
    }
    NO_ERR
}

pub unsafe extern "C" fn CAClockGetProperty(
    clock: u64,
    prop: u32,
    io_size: *mut u32,
    out_data: *mut u8,
) -> OSStatus {
    if io_size.is_null() || out_data.is_null() {
        return PARAM_ERR;
    }
    let g = lock(&CLOCKS);
    let Some(c) = g.as_ref().and_then(|m| m.get(&clock)) else { return PARAM_ERR };
    if prop == fourcc(b"itbs") && *io_size >= 4 {
        (out_data as *mut u32).write_unaligned(c.timebase_source);
        *io_size = 4;
    } else if prop == fourcc(b"synm") && *io_size >= 4 {
        (out_data as *mut u32).write_unaligned(c.sync_mode);
        *io_size = 4;
    } else if prop == fourcc(b"plrt") && *io_size >= 8 {
        (out_data as *mut f64).write_unaligned(c.play_rate);
        *io_size = 8;
    } else if prop == fourcc(b"tmpo") && *io_size >= 8 {
        (out_data as *mut f64).write_unaligned(c.tempo_bpm);
        *io_size = 8;
    } else if prop == fourcc(b"srte") && *io_size >= 8 {
        (out_data as *mut f64).write_unaligned(c.sample_rate);
        *io_size = 8;
    } else {
        return CLOCK_UNKNOWN_PROPERTY;
    }
    NO_ERR
}

pub unsafe extern "C" fn CAClockSetProperty(
    clock: u64,
    prop: u32,
    size: u32,
    data: *const u8,
) -> OSStatus {
    if data.is_null() {
        return PARAM_ERR;
    }
    let mut g = lock(&CLOCKS);
    let Some(c) = g.as_mut().and_then(|m| m.get_mut(&clock)) else { return PARAM_ERR };
    if prop == fourcc(b"itbs") && size >= 4 {
        c.timebase_source = (data as *const u32).read_unaligned();
    } else if prop == fourcc(b"synm") && size >= 4 {
        // Only the internal clock drives this implementation (no MIDI or SMPTE sync).
        let mode = (data as *const u32).read_unaligned();
        if mode != fourcc(b"intr") {
            return CLOCK_CANNOT_SET;
        }
        c.sync_mode = mode;
    } else if prop == fourcc(b"plrt") && size >= 8 {
        c.play_rate = (data as *const f64).read_unaligned();
    } else if prop == fourcc(b"tmpo") && size >= 8 {
        c.tempo_bpm = (data as *const f64).read_unaligned();
    } else if prop == fourcc(b"srte") && size >= 8 {
        c.sample_rate = (data as *const f64).read_unaligned();
    } else {
        return CLOCK_UNKNOWN_PROPERTY;
    }
    NO_ERR
}

pub fn register_symbols(syms: &mut HashMap<&'static str, usize>) {
    let entries: &[(&'static str, *const ())] = &[
        ("_AudioServicesCreateSystemSoundID", AudioServicesCreateSystemSoundID as *const ()),
        ("_AudioServicesDisposeSystemSoundID", AudioServicesDisposeSystemSoundID as *const ()),
        ("_AudioServicesPlaySystemSound", AudioServicesPlaySystemSound as *const ()),
        ("_AudioServicesPlaySystemSoundWithCompletion", AudioServicesPlaySystemSoundWithCompletion as *const ()),
        ("_AudioServicesPlayAlertSound", AudioServicesPlayAlertSound as *const ()),
        ("_AudioServicesPlayAlertSoundWithCompletion", AudioServicesPlayAlertSoundWithCompletion as *const ()),
        ("_AudioServicesAddSystemSoundCompletion", AudioServicesAddSystemSoundCompletion as *const ()),
        ("_AudioServicesRemoveSystemSoundCompletion", AudioServicesRemoveSystemSoundCompletion as *const ()),
        ("_AudioServicesGetPropertyInfo", AudioServicesGetPropertyInfo as *const ()),
        ("_AudioServicesGetProperty", AudioServicesGetProperty as *const ()),
        ("_AudioServicesSetProperty", AudioServicesSetProperty as *const ()),
        ("_CAClockNew", CAClockNew as *const ()),
        ("_CAClockDispose", CAClockDispose as *const ()),
        ("_CAClockSetProperty", CAClockSetProperty as *const ()),
        ("_CAClockGetProperty", CAClockGetProperty as *const ()),
        ("_CAClockGetPropertyInfo", CAClockGetPropertyInfo as *const ()),
        ("_CAClockStart", CAClockStart as *const ()),
        ("_CAClockStop", CAClockStop as *const ()),
        ("_CAClockGetCurrentTime", CAClockGetCurrentTime as *const ()),
        ("_CAClockSetCurrentTime", CAClockSetCurrentTime as *const ()),
        ("_CAClockGetStartTime", CAClockGetStartTime as *const ()),
    ];
    syms.extend(entries.iter().map(|&(name, f)| (name, f as usize)));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn system_sound_plays_the_file_to_the_default_output() {
        backend::force_null();
        let dev = backend::null_device("system sound sink", true);
        backend::null_set_default_output(dev);
        let dir = std::env::var("TMPDIR").unwrap_or_else(|_| "/tmp".into());
        let path = format!("{dir}/obuntu-sound-{}.wav", std::process::id());
        // 0.25 s of 800 Hz, 16-bit mono 16 kHz
        let n = 4000usize;
        let samples: Vec<i16> = (0..n).map(|i| ((i as f64 * 800.0 * 2.0 * std::f64::consts::PI / 16000.0).sin() * 12000.0) as i16).collect();
        let url = cf::url_from_path(&path);
        unsafe {
            let fmt = Asbd::pcm_s16(16000.0, 1, true);
            let mut af = 0u64;
            assert_eq!(file::AudioFileCreateWithURL(url, file::FT_WAVE, &fmt, 0, &mut af), 0);
            let mut np = n as u32;
            assert_eq!(file::AudioFileWritePackets(af, 0, (n * 2) as u32, std::ptr::null(), 0, &mut np, samples.as_ptr() as *const u8), 0);
            file::AudioFileClose(af);
            let mut id = 0u32;
            assert_eq!(AudioServicesCreateSystemSoundID(url, &mut id), 0);
            let prop_spec = id;
            let mut v = 0u32;
            let mut sz = 4u32;
            assert_eq!(AudioServicesGetProperty(P_IS_UI, 4, &prop_spec as *const u32 as *const u8, &mut sz, &mut v as *mut u32 as *mut u8), 0);
            assert_eq!(v, 1);
            let pcm = lock(&SOUNDS).as_ref().unwrap().get(&id).unwrap().pcm.clone();
            assert!(play_blocking(pcm, 16000, 1));
            assert_eq!(AudioServicesDisposeSystemSoundID(id), 0);
        }
        let (frames, rate, ch) = backend::null_captured(dev).unwrap();
        assert_eq!((rate, ch), (16000, 1));
        let peak = frames.iter().fold(0f32, |m, v| m.max(v.abs()));
        assert!((peak - 12000.0 / 32768.0).abs() < 0.01, "peak {peak}");
        assert!(frames.len() >= n, "played {} of {n} frames", frames.len());
        let _ = std::fs::remove_file(&path);
    }
}
