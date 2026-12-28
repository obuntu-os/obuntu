//! Speech with the system's flite library: voices, and text to samples with word timing.

use super::util::lock;
use obuntu_bridge_audio::dl;
use std::ffi::{c_char, c_int, c_void, CStr, CString};
use std::ops::Range;
use std::sync::{Mutex, OnceLock};

#[repr(C)]
struct Wave {
    kind: *const c_char,
    rate: c_int,
    samples: c_int,
    channels: c_int,
    data: *const i16,
}

/// The start of flite's `cst_voice`.
#[repr(C)]
struct RawVoice {
    name: *const c_char,
    features: *mut c_void,
}

type Object = *mut c_void;

struct Api {
    synth_text: unsafe extern "C" fn(*const c_char, *mut RawVoice) -> Object,
    utt_wave: unsafe extern "C" fn(Object) -> *const Wave,
    delete_utterance: unsafe extern "C" fn(Object),
    relation: unsafe extern "C" fn(Object, *const c_char) -> Object,
    head: unsafe extern "C" fn(Object) -> Object,
    next: unsafe extern "C" fn(Object) -> Object,
    item_text: unsafe extern "C" fn(Object, *const c_char) -> *const c_char,
    item_float: unsafe extern "C" fn(Object, *const c_char) -> f32,
    set_float: unsafe extern "C-unwind" fn(*mut c_void, *const c_char, f32),
    get_float: unsafe extern "C-unwind" fn(*mut c_void, *const c_char, f32) -> f32,
}

pub struct Voice {
    pub id: &'static str,
    pub name: &'static str,
    pub language: &'static str,
    /// AVSpeechSynthesisVoiceGender
    pub gender: i64,
    raw: usize,
    /// Mean pitch in hertz.
    pitch: f32,
}

struct Flite {
    api: Api,
    voices: Vec<Voice>,
}
unsafe impl Send for Flite {}
unsafe impl Sync for Flite {}

/// Library, registration function, identifier, name, language, gender and mean pitch.
const VOICES: [(&str, &str, &str, &str, &str, i64, f32); 4] = [
    ("libflite_cmu_us_slt.so.1", "register_cmu_us_slt", "org.obuntu.speech.slt", "Susan", "en-US", 2, 180.0),
    ("libflite_cmu_us_rms.so.1", "register_cmu_us_rms", "org.obuntu.speech.rms", "Robert", "en-US", 1, 100.0),
    ("libflite_cmu_us_kal16.so.1", "register_cmu_us_kal16", "org.obuntu.speech.kal", "Kal", "en-US", 1, 95.0),
    ("libflite_cmu_us_awb.so.1", "register_cmu_us_awb", "org.obuntu.speech.awb", "Alan", "en-GB", 1, 120.0),
];

unsafe fn get<F: Copy>(lib: &dl::Lib, name: &str) -> Option<F> {
    let p = lib.sym(name);
    (!p.is_null()).then(|| std::mem::transmute_copy::<*mut c_void, F>(&p))
}

fn load() -> Option<Flite> {
    let lib = dl::Lib::open_global(&["libflite.so.1"])?;
    // The voices look these up without naming them.
    dl::Lib::open_global(&["libflite_usenglish.so.1"])?;
    dl::Lib::open_global(&["libflite_cmulex.so.1"])?;
    unsafe {
        let init: unsafe extern "C" fn() -> c_int = get(&lib, "flite_init")?;
        init();
        let api = Api {
            synth_text: get(&lib, "flite_synth_text")?,
            utt_wave: get(&lib, "utt_wave")?,
            delete_utterance: get(&lib, "delete_utterance")?,
            relation: get(&lib, "utt_relation")?,
            head: get(&lib, "relation_head")?,
            next: get(&lib, "item_next")?,
            item_text: get(&lib, "ffeature_string")?,
            item_float: get(&lib, "ffeature_float")?,
            set_float: get(&lib, "feat_set_float")?,
            get_float: get(&lib, "get_param_float")?,
        };
        let mut voices = Vec::new();
        for (file, register, id, name, language, gender, usual) in VOICES {
            let Some(l) = dl::Lib::open(&[file]) else { continue };
            let Some(make) = get::<unsafe extern "C" fn(*const c_char) -> *mut RawVoice>(&l, register) else { continue };
            let raw = make(std::ptr::null());
            if !raw.is_null() {
                let pitch = (api.get_float)((*raw).features, c"int_f0_target_mean".as_ptr(), usual);
                voices.push(Voice { id, name, language, gender, raw: raw as usize, pitch });
            }
        }
        (!voices.is_empty()).then_some(Flite { api, voices })
    }
}
fn flite() -> Option<&'static Flite> {
    static F: OnceLock<Option<Flite>> = OnceLock::new();
    F.get_or_init(load).as_ref()
}

pub fn voices() -> &'static [Voice] {
    flite().map_or(&[], |f| &f.voices)
}

pub struct Speech {
    pub samples: Vec<f32>,
    pub rate: u32,
    /// Where each word is in the text (UTF-16 units) and when it starts, in samples.
    pub words: Vec<(Range<usize>, usize)>,
}

/// Speaks `text`: `speed` and `pitch` are factors of the voice's own.
pub fn synthesize(text: &str, voice: &Voice, speed: f32, pitch: f32) -> Option<Speech> {
    // The library keeps settings in the voice.
    static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());
    let _g = lock(&ONE_AT_A_TIME);
    let api = &flite()?.api;
    let c = CString::new(plain(text)).ok()?;
    unsafe {
        let raw = voice.raw as *mut RawVoice;
        (api.set_float)((*raw).features, c"duration_stretch".as_ptr(), 1.0 / speed.clamp(0.1, 10.0));
        (api.set_float)((*raw).features, c"int_f0_target_mean".as_ptr(), voice.pitch * pitch);
        let utterance = (api.synth_text)(c.as_ptr(), raw);
        if utterance.is_null() {
            return None;
        }
        let speech = (api.utt_wave)(utterance).as_ref().filter(|w| w.rate > 0 && !w.data.is_null()).map(|w| {
            let step = w.channels.max(1) as usize;
            let data = std::slice::from_raw_parts(w.data, w.samples.max(0) as usize * step);
            Speech { samples: data.iter().step_by(step).map(|s| *s as f32 / 32768.0).collect(), rate: w.rate as u32, words: words(api, utterance, text, w.rate as f32) }
        });
        (api.delete_utterance)(utterance);
        speech
    }
}

/// flite reads ASCII: typographic characters become plain ones, others a space.
fn plain(text: &str) -> String {
    let one = |c: char| match c {
        '\u{2018}' | '\u{2019}' => '\'',
        '\u{201c}' | '\u{201d}' => '"',
        '\u{2013}' | '\u{2014}' => ',',
        'à'..='å' => 'a',
        'è'..='ë' => 'e',
        'ì'..='ï' => 'i',
        'ò'..='ö' => 'o',
        'ù'..='ü' => 'u',
        'ç' => 'c',
        'ñ' => 'n',
        c if c.is_ascii() && c != '\0' => c,
        _ => ' ',
    };
    text.chars().map(one).collect()
}

unsafe fn words(api: &Api, utterance: Object, text: &str, rate: f32) -> Vec<(Range<usize>, usize)> {
    let mut out = Vec::new();
    // `plain` keeps one character per character.
    let spoken: Vec<char> = plain(text).chars().collect();
    let units: Vec<usize> = text.chars().scan(0, |at, c| { let here = *at; *at += c.len_utf16(); Some(here) }).chain([text.encode_utf16().count()]).collect();
    let mut from = 0;
    let mut token = (api.head)((api.relation)(utterance, c"Token".as_ptr()));
    while !token.is_null() {
        let name: Vec<char> = CStr::from_ptr((api.item_text)(token, c"name".as_ptr())).to_string_lossy().chars().collect();
        // The end of the sound before the token's first one.
        let start = (api.item_float)(token, c"daughter1.R:SylStructure.daughter1.daughter1.R:Segment.p.end".as_ptr());
        let found = (from..spoken.len()).find(|i| !name.is_empty() && spoken[*i..].starts_with(&name));
        if let Some(i) = found {
            from = i + name.len();
            out.push((units[i]..units[from], (start * rate).max(0.0) as usize));
        }
        token = (api.next)(token);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn speed_pitch_and_word_times() {
        let Some(v) = voices().first() else {
            eprintln!("SKIP: libflite is not installed");
            return;
        };
        let say = |speed, pitch| synthesize("Caf\u{e9} \u{1f600} seven “apples”", v, speed, pitch).unwrap();
        let normal = say(1.0, 1.0);
        let words: Vec<_> = normal.words.iter().map(|w| w.0.clone()).collect();
        // The emoji is two UTF-16 units.
        assert_eq!(words, [0..4, 8..13, 15..21]);
        assert!(normal.words.windows(2).all(|w| w[0].1 < w[1].1) && normal.words[2].1 < normal.samples.len());
        let ratio = say(2.0, 1.0).samples.len() as f64 / normal.samples.len() as f64;
        assert!((0.4..0.65).contains(&ratio), "{ratio}");
        // Zero crossings follow the pitch of the voiced parts.
        let pitch = |s: &Speech| dominant(&s.samples, s.rate);
        let (low, high) = (pitch(&normal), pitch(&say(1.0, 1.6)));
        assert!(high > low * 1.3, "{low} Hz and {high} Hz");
    }

    /// The pitch with the strongest autocorrelation, 70 to 400 Hz.
    fn dominant(s: &[f32], rate: u32) -> f64 {
        let score = |lag: usize| s.iter().zip(&s[lag..]).map(|(a, b)| (a * b) as f64).sum::<f64>();
        let lags = rate as usize / 400..rate as usize / 70;
        let best = lags.max_by(|a, b| score(*a).total_cmp(&score(*b))).unwrap();
        rate as f64 / best as f64
    }
}
