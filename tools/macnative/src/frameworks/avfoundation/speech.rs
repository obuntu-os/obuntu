//! AVSpeechSynthesizer, AVSpeechUtterance and AVSpeechSynthesisVoice over system libflite.so.1.

#![allow(non_snake_case, dead_code, clippy::missing_safety_doc)]

use super::engine::{make_audio_format, make_pcm_buffer, pcm_buf_write_interleaved_f32};
use super::util::*;
use crate::frameworks::audio::backend::{self, OpenSpec, StreamIo};
use crate::frameworks::audio::types::Asbd;
use std::collections::VecDeque;
use std::ffi::{c_char, c_int, c_void, CString};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

pub const RATE_MIN: f32 = 0.0;
pub const RATE_DEFAULT: f32 = 0.5;
pub const RATE_MAX: f32 = 1.0;

extern "C" {
    fn dlopen(path: *const c_char, flags: c_int) -> *mut c_void;
    fn dlsym(handle: *mut c_void, sym: *const c_char) -> *mut c_void;
}

const RTLD_NOW: c_int = 2;
const RTLD_GLOBAL: c_int = 0x100;

#[repr(C)]
struct CstWave {
    ty: *const c_char,
    sample_rate: c_int,
    num_samples: c_int,
    num_channels: c_int,
    samples: *const i16,
}

struct VoiceEntry {
    id: &'static str,
    name: &'static str,
    lang: &'static str,
    ptr: usize,
}

struct Flite {
    text_to_wave: unsafe extern "C" fn(*const c_char, *mut c_void) -> *mut CstWave,
    delete_wave: Option<unsafe extern "C" fn(*mut CstWave)>,
    voices: Vec<VoiceEntry>,
}

fn flite() -> Option<&'static Flite> {
    static F: OnceLock<Option<Flite>> = OnceLock::new();
    F.get_or_init(|| unsafe {
        let fl = dlopen(c"libflite.so.1".as_ptr(), RTLD_NOW | RTLD_GLOBAL);
        let ue = dlopen(c"libflite_usenglish.so.1".as_ptr(), RTLD_NOW | RTLD_GLOBAL);
        let lx = dlopen(c"libflite_cmulex.so.1".as_ptr(), RTLD_NOW | RTLD_GLOBAL);
        if fl.is_null() || ue.is_null() || lx.is_null() {
            return None;
        }
        let init_p = dlsym(fl, c"flite_init".as_ptr());
        let t2w_p = dlsym(fl, c"flite_text_to_wave".as_ptr());
        if init_p.is_null() || t2w_p.is_null() {
            return None;
        }
        let f_init: unsafe extern "C" fn() -> c_int = std::mem::transmute(init_p);
        f_init();
        let del_p = dlsym(fl, c"delete_wave".as_ptr());
        let delete_wave = if del_p.is_null() { None } else { Some(std::mem::transmute(del_p)) };

        let candidates: &[(&[u8], &[u8], &'static str, &'static str, &'static str)] = &[
            (b"libflite_cmu_us_slt.so.1\0", b"register_cmu_us_slt\0", "org.obuntu.flite.slt", "SLT", "en-US"),
            (b"libflite_cmu_us_rms.so.1\0", b"register_cmu_us_rms\0", "org.obuntu.flite.rms", "RMS", "en-US"),
            (b"libflite_cmu_us_kal16.so.1\0", b"register_cmu_us_kal16\0", "org.obuntu.flite.kal16", "Kal", "en-US"),
            (b"libflite_cmu_us_awb.so.1\0", b"register_cmu_us_awb\0", "org.obuntu.flite.awb", "AWB", "en-GB"),
        ];
        let mut voices = Vec::new();
        for (so, sym, id, name, lang) in candidates {
            let h = dlopen(so.as_ptr() as *const c_char, RTLD_NOW | RTLD_GLOBAL);
            if h.is_null() {
                continue;
            }
            let reg = dlsym(h, sym.as_ptr() as *const c_char);
            if reg.is_null() {
                continue;
            }
            let reg_fn: unsafe extern "C" fn(*const c_char) -> *mut c_void = std::mem::transmute(reg);
            let v = reg_fn(std::ptr::null());
            if !v.is_null() {
                voices.push(VoiceEntry { id, name, lang, ptr: v as usize });
            }
        }
        if voices.is_empty() {
            return None;
        }
        Some(Flite { text_to_wave: std::mem::transmute(t2w_p), delete_wave, voices })
    })
    .as_ref()
}

/// Synthesize `text` into mono `f32` PCM + sample rate.
fn synthesize(text_str: &str, voice_id: &str, rate_param: f32, volume: f32) -> Option<(Vec<f32>, u32)> {
    let fl = flite()?;
    let v = fl.voices.iter().find(|v| v.id == voice_id).or_else(|| fl.voices.first())?;
    let c = CString::new(text_str.replace('\0', " ")).ok()?;
    static SYNTH_LOCK: Mutex<()> = Mutex::new(());
    let _g = lock(&SYNTH_LOCK);
    unsafe {
        let w = (fl.text_to_wave)(c.as_ptr(), v.ptr as *mut c_void);
        if w.is_null() {
            return None;
        }
        let sr = (*w).sample_rate.max(8000) as u32;
        let n = (*w).num_samples.max(0) as usize;
        let ch = (*w).num_channels.max(1) as usize;
        let raw = if (*w).samples.is_null() || n == 0 {
            Vec::new()
        } else {
            std::slice::from_raw_parts((*w).samples, n * ch)
                .chunks(ch)
                .map(|frame| (frame[0] as f32 / 32768.0) * volume.clamp(0.0, 1.0))
                .collect::<Vec<f32>>()
        };
        if let Some(del) = fl.delete_wave {
            del(w);
        }
        // AVSpeechUtterance rate: 0.5 is normal (1.0x), 0.0 is 0.5x speed, 1.0 is 2.0x speed.
        let speed = 2.0f32.powf((rate_param.clamp(0.0, 1.0) - 0.5) * 2.0);
        if (speed - 1.0).abs() < 0.02 || raw.len() < 4 {
            return Some((raw, sr));
        }
        let out_len = ((raw.len() as f32) / speed).round().max(1.0) as usize;
        let mut stretched = Vec::with_capacity(out_len);
        for i in 0..out_len {
            let pos = (i as f32) * speed;
            let idx = (pos as usize).min(raw.len() - 1);
            let frac = pos - idx as f32;
            let next = (idx + 1).min(raw.len() - 1);
            stretched.push(raw[idx] * (1.0 - frac) + raw[next] * frac);
        }
        Some((stretched, sr))
    }
}

// ------------------------------------------------------------------ AVSpeechSynthesisVoice

#[derive(Default)]
struct VoiceState {
    id: String,
    name: String,
    lang: String,
}
static VOICES: States<VoiceState> = States::new();

fn make_voice(id: &str, name: &str, lang: &str) -> u64 {
    let o = send(cls("AVSpeechSynthesisVoice"), "new", &[]);
    let st = VOICES.of(o);
    let mut g = lock(&st);
    g.id = id.to_string();
    g.name = name.to_string();
    g.lang = lang.to_string();
    autorelease(o)
}

unsafe extern "C" fn sv_voices(_c: u64, _s: u64) -> u64 {
    let Some(fl) = flite() else { return ns_array(&[]) };
    let v: Vec<u64> = fl.voices.iter().map(|e| make_voice(e.id, e.name, e.lang)).collect();
    ns_array(&v)
}
unsafe extern "C" fn sv_with_lang(_c: u64, _s: u64, lang: u64) -> u64 {
    let want = text(lang);
    let Some(fl) = flite() else { return 0 };
    let hit = fl
        .voices
        .iter()
        .find(|e| want.is_empty() || e.lang.eq_ignore_ascii_case(&want) || e.lang.split('-').next() == want.split('-').next())
        .or_else(|| fl.voices.first());
    match hit {
        Some(e) => make_voice(e.id, e.name, e.lang),
        None => 0,
    }
}
unsafe extern "C" fn sv_with_id(_c: u64, _s: u64, id: u64) -> u64 {
    let want = text(id);
    let Some(fl) = flite() else { return 0 };
    match fl.voices.iter().find(|e| e.id == want) {
        Some(e) => make_voice(e.id, e.name, e.lang),
        None => 0,
    }
}
unsafe extern "C" fn sv_cur_lang(_c: u64, _s: u64) -> u64 {
    ns("en-US")
}
unsafe extern "C" fn sv_id(this: u64, _s: u64) -> u64 {
    ns(&lock(&VOICES.of(this)).id)
}
unsafe extern "C" fn sv_name(this: u64, _s: u64) -> u64 {
    ns(&lock(&VOICES.of(this)).name)
}
unsafe extern "C" fn sv_lang(this: u64, _s: u64) -> u64 {
    ns(&lock(&VOICES.of(this)).lang)
}
unsafe extern "C" fn sv_quality(_this: u64, _s: u64) -> i64 {
    1 // AVSpeechSynthesisVoiceQualityDefault
}

// ------------------------------------------------------------------ AVSpeechUtterance

struct UtterState {
    speech: String,
    voice: u64,
    rate: f32,
    pitch: f32,
    volume: f32,
}
impl Default for UtterState {
    fn default() -> Self {
        UtterState { speech: String::new(), voice: 0, rate: RATE_DEFAULT, pitch: 1.0, volume: 1.0 }
    }
}
static UTTERS: States<UtterState> = States::new();

unsafe extern "C" fn su_init_str(this: u64, _s: u64, s: u64) -> u64 {
    lock(&UTTERS.of(this)).speech = text(s);
    this
}
unsafe extern "C" fn su_make_str(c: u64, _s: u64, s: u64) -> u64 {
    autorelease(su_init_str(send(c, "alloc", &[]), 0, s))
}
unsafe extern "C" fn su_init_attr(this: u64, _s: u64, a: u64) -> u64 {
    let s = if a != 0 { send(a, "string", &[]) } else { 0 };
    su_init_str(this, 0, s)
}
unsafe extern "C" fn su_make_attr(c: u64, _s: u64, a: u64) -> u64 {
    autorelease(su_init_attr(send(c, "alloc", &[]), 0, a))
}
unsafe extern "C" fn su_string(this: u64, _s: u64) -> u64 {
    ns(&lock(&UTTERS.of(this)).speech)
}
unsafe extern "C" fn su_voice(this: u64, _s: u64) -> u64 {
    lock(&UTTERS.of(this)).voice
}
unsafe extern "C" fn su_set_voice(this: u64, _s: u64, v: u64) {
    let st = UTTERS.of(this);
    let mut g = lock(&st);
    retain(v);
    release(g.voice);
    g.voice = v;
}
unsafe extern "C" fn su_rate(this: u64, _s: u64) -> f32 {
    lock(&UTTERS.of(this)).rate
}
unsafe extern "C" fn su_set_rate(this: u64, _s: u64, r: f32) {
    lock(&UTTERS.of(this)).rate = r.clamp(RATE_MIN, RATE_MAX);
}
unsafe extern "C" fn su_pitch(this: u64, _s: u64) -> f32 {
    lock(&UTTERS.of(this)).pitch
}
unsafe extern "C" fn su_set_pitch(this: u64, _s: u64, p: f32) {
    lock(&UTTERS.of(this)).pitch = p.clamp(0.5, 2.0);
}
unsafe extern "C" fn su_vol(this: u64, _s: u64) -> f32 {
    lock(&UTTERS.of(this)).volume
}
unsafe extern "C" fn su_set_vol(this: u64, _s: u64, v: f32) {
    lock(&UTTERS.of(this)).volume = v.clamp(0.0, 1.0);
}

// ------------------------------------------------------------------ AVSpeechSynthesizer

#[derive(Default)]
struct SynthState {
    delegate: u64,
    queue: VecDeque<u64>,
    speaking: bool,
    paused: bool,
    cancel: Option<Arc<AtomicBool>>,
    worker: bool,
}
static SYNTHS: States<SynthState> = States::new();

unsafe extern "C" fn ss_delegate(this: u64, _s: u64) -> u64 {
    lock(&SYNTHS.of(this)).delegate
}
unsafe extern "C" fn ss_set_delegate(this: u64, _s: u64, d: u64) {
    lock(&SYNTHS.of(this)).delegate = d;
}
unsafe extern "C" fn ss_speaking(this: u64, _s: u64) -> u64 {
    u64::from(lock(&SYNTHS.of(this)).speaking)
}
unsafe extern "C" fn ss_paused(this: u64, _s: u64) -> u64 {
    u64::from(lock(&SYNTHS.of(this)).paused)
}

unsafe extern "C" fn ss_write(this: u64, _s: u64, utter: u64, cb: u64) {
    if utter == 0 || cb == 0 {
        return;
    }
    let (txt, vid, rate, vol) = {
        let st = UTTERS.of(utter);
        let g = lock(&st);
        let vid = if g.voice != 0 { lock(&VOICES.of(g.voice)).id.clone() } else { String::new() };
        (g.speech.clone(), vid, g.rate, g.volume)
    };
    let cb = copy_block(cb);
    retain(utter);
    let delegate = lock(&SYNTHS.of(this)).delegate;
    if responds(delegate, "speechSynthesizer:didStartSpeechUtterance:") {
        send(delegate, "speechSynthesizer:didStartSpeechUtterance:", &[this, utter]);
    }
    if let Some((pcm, sr)) = synthesize(&txt, &vid, rate, vol) {
        let fmt = make_audio_format(Asbd::pcm_f32(sr as f64, 1, false));
        if !pcm.is_empty() {
            let buf = make_pcm_buffer(fmt, pcm.len() as u32);
            pcm_buf_write_interleaved_f32(buf, &pcm, pcm.len());
            call_block(cb, &[buf]);
            release(buf);
        }
        // Apple convention: a 0-length buffer marks the end of the utterance.
        let empty = make_pcm_buffer(fmt, 16);
        call_block(cb, &[empty]);
        release(empty);
        release(fmt);
    }
    if responds(delegate, "speechSynthesizer:didFinishSpeechUtterance:") {
        send(delegate, "speechSynthesizer:didFinishSpeechUtterance:", &[this, utter]);
    }
    release(utter);
}

unsafe extern "C" fn ss_speak(this: u64, _s: u64, utter: u64) {
    if utter == 0 {
        return;
    }
    retain(utter);
    let st = SYNTHS.of(this);
    let mut g = lock(&st);
    g.queue.push_back(utter);
    g.speaking = true;
    if g.worker {
        return;
    }
    g.worker = true;
    let cancel = Arc::new(AtomicBool::new(false));
    g.cancel = Some(cancel.clone());
    drop(g);

    std::thread::Builder::new()
        .name("obuntu-speech".into())
        .spawn(move || {
            crate::frameworks::tsd::ensure();
            loop {
                let next = {
                    let st = SYNTHS.of(this);
                    let mut g = lock(&st);
                    match g.queue.pop_front() {
                        Some(u) => {
                            let c = Arc::new(AtomicBool::new(false));
                            g.cancel = Some(c.clone());
                            Some((u, g.delegate, c))
                        }
                        None => {
                            g.speaking = false;
                            g.worker = false;
                            g.cancel = None;
                            None
                        }
                    }
                };
                let Some((u, delegate, cancel)) = next else { break };
                if responds(delegate, "speechSynthesizer:didStartSpeechUtterance:") {
                    send(delegate, "speechSynthesizer:didStartSpeechUtterance:", &[this, u]);
                }
                let (txt, vid, rate, vol) = {
                    let st = UTTERS.of(u);
                    let g = lock(&st);
                    let vid = if g.voice != 0 { lock(&VOICES.of(g.voice)).id.clone() } else { String::new() };
                    (g.speech.clone(), vid, g.rate, g.volume)
                };
                if let Some((pcm, sr)) = synthesize(&txt, &vid, rate, vol) {
                    let dev = backend::default_output();
                    if dev != 0 && !pcm.is_empty() {
                        let idx = Arc::new(Mutex::new(0usize));
                        let idx2 = idx.clone();
                        let total = pcm.len();
                        let spec = OpenSpec { device: dev, rate: sr, channels: 1, frames: 512, name: "AVSpeechSynthesizer", role: "Accessibility", echo_cancel: false };
                        if let Ok(stream) = backend::open_stream(
                            &spec,
                            StreamIo::Out(Box::new(move |out, _| {
                                let mut p = lock(&idx2);
                                for v in out.iter_mut() {
                                    if *p < pcm.len() {
                                        *v = pcm[*p];
                                        *p += 1;
                                    } else {
                                        *v = 0.0;
                                    }
                                }
                            })),
                        ) {
                            stream.start();
                            while *lock(&idx) < total && !cancel.load(Ordering::SeqCst) {
                                if lock(&SYNTHS.of(this)).paused {
                                    stream.stop();
                                    while lock(&SYNTHS.of(this)).paused && !cancel.load(Ordering::SeqCst) {
                                        std::thread::sleep(std::time::Duration::from_millis(15));
                                    }
                                    stream.start();
                                }
                                std::thread::sleep(std::time::Duration::from_millis(10));
                            }
                            drop(stream);
                        }
                    }
                }
                if cancel.load(Ordering::SeqCst) {
                    if responds(delegate, "speechSynthesizer:didCancelSpeechUtterance:") {
                        send(delegate, "speechSynthesizer:didCancelSpeechUtterance:", &[this, u]);
                    }
                } else if responds(delegate, "speechSynthesizer:didFinishSpeechUtterance:") {
                    send(delegate, "speechSynthesizer:didFinishSpeechUtterance:", &[this, u]);
                }
                release(u);
            }
        })
        .ok();
}

unsafe extern "C" fn ss_stop(this: u64, _s: u64, _boundary: i64) -> u64 {
    let st = SYNTHS.of(this);
    let mut g = lock(&st);
    let was = g.speaking;
    for u in g.queue.drain(..) {
        release(u);
    }
    if let Some(c) = &g.cancel {
        c.store(true, Ordering::SeqCst);
    }
    g.paused = false;
    u64::from(was)
}
unsafe extern "C" fn ss_pause(this: u64, _s: u64, _boundary: i64) -> u64 {
    let st = SYNTHS.of(this);
    let mut g = lock(&st);
    if g.speaking {
        g.paused = true;
        1
    } else {
        0
    }
}
unsafe extern "C" fn ss_continue(this: u64, _s: u64) -> u64 {
    let st = SYNTHS.of(this);
    let mut g = lock(&st);
    if g.paused {
        g.paused = false;
        1
    } else {
        0
    }
}

pub fn register() {
    define(
        "AVSpeechSynthesisVoice",
        "NSObject",
        &[
            ("speechVoices", sv_voices as Imp, "@@:", true),
            ("voiceWithLanguage:", sv_with_lang as Imp, "@@:@", true),
            ("voiceWithIdentifier:", sv_with_id as Imp, "@@:@", true),
            ("currentLanguageCode", sv_cur_lang as Imp, "@@:", true),
            ("identifier", sv_id as Imp, "@@:", false),
            ("name", sv_name as Imp, "@@:", false),
            ("language", sv_lang as Imp, "@@:", false),
            ("quality", sv_quality as Imp, "q@:", false),
        ],
    );
    define(
        "AVSpeechUtterance",
        "NSObject",
        &[
            ("initWithString:", su_init_str as Imp, "@@:@", false),
            ("speechUtteranceWithString:", su_make_str as Imp, "@@:@", true),
            ("initWithAttributedString:", su_init_attr as Imp, "@@:@", false),
            ("speechUtteranceWithAttributedString:", su_make_attr as Imp, "@@:@", true),
            ("speechString", su_string as Imp, "@@:", false),
            ("voice", su_voice as Imp, "@@:", false),
            ("setVoice:", su_set_voice as Imp, "v@:@", false),
            ("rate", su_rate as Imp, "f@:", false),
            ("setRate:", su_set_rate as Imp, "v@:f", false),
            ("pitchMultiplier", su_pitch as Imp, "f@:", false),
            ("setPitchMultiplier:", su_set_pitch as Imp, "v@:f", false),
            ("volume", su_vol as Imp, "f@:", false),
            ("setVolume:", su_set_vol as Imp, "v@:f", false),
        ],
    );
    define(
        "AVSpeechSynthesizer",
        "NSObject",
        &[
            ("delegate", ss_delegate as Imp, "@@:", false),
            ("setDelegate:", ss_set_delegate as Imp, "v@:@", false),
            ("isSpeaking", ss_speaking as Imp, "B@:", false),
            ("isPaused", ss_paused as Imp, "B@:", false),
            ("speakUtterance:", ss_speak as Imp, "v@:@", false),
            ("writeUtterance:toBufferCallback:", ss_write as Imp, "v@:@@?", false),
            ("stopSpeakingAtBoundary:", ss_stop as Imp, "B@:q", false),
            ("pauseSpeakingAtBoundary:", ss_pause as Imp, "B@:q", false),
            ("continueSpeaking", ss_continue as Imp, "B@:", false),
        ],
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn speech_synthesizer_produces_real_flite_waveform() {
        crate::frameworks::foundation::ensure();
        crate::frameworks::avfoundation::engine::register();
        register();
        backend::force_null();
        if flite().is_none() {
            eprintln!("SKIP speech: libflite.so.1 not installed");
            return;
        }
        let voices = array_items(send(cls("AVSpeechSynthesisVoice"), "speechVoices", &[]));
        assert!(!voices.is_empty());
        let (pcm, sr) = synthesize("Obuntu Mac audio test", "", RATE_DEFAULT, 1.0).expect("flite synthesis");
        assert_eq!(sr, 16000);
        assert!(pcm.len() > 8000, "synthesized {} samples", pcm.len());
        assert!(pcm.iter().any(|s| s.abs() > 0.02), "waveform must contain non-silent speech");
    }
}
