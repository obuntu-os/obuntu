//! `AVSpeechSynthesizer`, its utterances and voices.

use super::buffers::{buffer, new_buffer, new_format, standard};
use super::flite::{self, Speech, Voice};
use super::util::*;
use obuntu_abi_darwin::sync::dispatch_get_main_queue;
use obuntu_abi_objc::dispatch::msg_f32;
use obuntu_bridge_audio::args::swift_entry_addr;
use obuntu_bridge_audio::backend::{self, OpenSpec, StreamIo};
use obuntu_bridge_audio::consts;
use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

const RATE_MIN: f32 = 0.0;
const RATE_DEFAULT: f32 = 0.5;
const RATE_MAX: f32 = 1.0;

// --- AVSpeechSynthesisVoice ---

/// Index of the voice in the library's list.
static VOICES: States<Mutex<Option<usize>>> = States::new();

fn voice_object(i: usize) -> u64 {
    let o = new_object("AVSpeechSynthesisVoice");
    *lock(&VOICES.of(o.id())) = Some(i);
    autorelease(o.into_owned())
}
fn voice(o: u64) -> Option<&'static Voice> {
    let i = VOICES.get(o).and_then(|v| *lock(&v))?;
    flite::voices().get(i)
}
/// The language the desktop is set to, as "en-GB".
fn current_language() -> String {
    let set = ["LC_ALL", "LC_MESSAGES", "LANG"].iter().filter_map(|k| std::env::var(k).ok()).find(|v| !v.is_empty());
    let tag = set.unwrap_or_default().split(['.', '@']).next().unwrap_or("").replace('_', "-");
    if matches!(tag.as_str(), "" | "C" | "POSIX") { "en-US".into() } else { tag }
}
/// A voice for a language: of the same region if there is one.
fn voice_for(language: &str) -> Option<usize> {
    let base = |l: &str| l.split('-').next().unwrap_or("").to_ascii_lowercase();
    let all = flite::voices();
    all.iter().position(|v| v.language.eq_ignore_ascii_case(language)).or_else(|| all.iter().position(|v| base(v.language) == base(language)))
}
extern "C" fn all_voices(_c: u64, _s: u64) -> u64 {
    array(&(0..flite::voices().len()).map(voice_object).collect::<Vec<_>>())
}
extern "C" fn voice_with_language(_c: u64, _s: u64, language: u64) -> u64 {
    let language = if language == 0 { current_language() } else { text(language) };
    voice_for(&language).map_or(0, voice_object)
}
extern "C" fn voice_with_id(_c: u64, _s: u64, id: u64) -> u64 {
    let id = text(id);
    flite::voices().iter().position(|v| v.id == id).map_or(0, voice_object)
}
extern "C" fn language_code(_c: u64, _s: u64) -> u64 {
    ns(&current_language())
}
extern "C" fn voice_id(this: u64, _s: u64) -> u64 {
    voice(this).map_or(0, |v| ns(v.id))
}
extern "C" fn voice_name(this: u64, _s: u64) -> u64 {
    voice(this).map_or(0, |v| ns(v.name))
}
extern "C" fn voice_language(this: u64, _s: u64) -> u64 {
    voice(this).map_or(0, |v| ns(v.language))
}
extern "C" fn voice_gender(this: u64, _s: u64) -> i64 {
    voice(this).map_or(0, |v| v.gender)
}
extern "C" fn voice_quality(_this: u64, _s: u64) -> i64 {
    1 // AVSpeechSynthesisVoiceQualityDefault, below "enhanced" and "premium"
}
extern "C" fn voice_equal(this: u64, _s: u64, other: u64) -> u64 {
    (this == other || voice(this).zip(voice(other)).is_some_and(|(a, b)| a.id == b.id)) as u64
}
extern "C" fn voice_hash(this: u64, _s: u64) -> u64 {
    VOICES.get(this).and_then(|v| *lock(&v)).map_or(0, |i| i as u64 + 1)
}

// --- AVSpeechUtterance ---

#[derive(Clone)]
struct Utterance {
    text: String,
    voice: Strong,
    rate: f32,
    pitch: f32,
    volume: f32,
    before: f64,
    after: f64,
}
impl Default for Utterance {
    fn default() -> Self {
        Utterance { text: String::new(), voice: Strong::default(), rate: RATE_DEFAULT, pitch: 1.0, volume: 1.0, before: 0.0, after: 0.0 }
    }
}
static UTTERANCES: States<Mutex<Utterance>> = States::new();

extern "C" fn utterance_init(this: u64, _s: u64, string: u64) -> u64 {
    lock(&UTTERANCES.of(this)).text = text(string);
    this
}
extern "C" fn utterance_make(cls: u64, s: u64, string: u64) -> u64 {
    autorelease(utterance_init(alloc(cls), s, string))
}
extern "C" fn utterance_init_attributed(this: u64, s: u64, string: u64) -> u64 {
    utterance_init(this, s, send(string, "string", &[]))
}
extern "C" fn utterance_make_attributed(cls: u64, s: u64, string: u64) -> u64 {
    autorelease(utterance_init_attributed(alloc(cls), s, string))
}
extern "C" fn utterance_text(this: u64, _s: u64) -> u64 {
    ns(&lock(&UTTERANCES.of(this)).text)
}
extern "C" fn utterance_voice(this: u64, _s: u64) -> u64 {
    lock(&UTTERANCES.of(this)).voice.id()
}
extern "C" fn utterance_set_voice(this: u64, _s: u64, v: u64) {
    lock(&UTTERANCES.of(this)).voice = Strong::retain(v);
}
macro_rules! level {
    ($get:ident, $set:ident, $field:ident, $min:expr, $max:expr) => {
        extern "C" fn $get(this: u64, _s: u64) -> f32 {
            lock(&UTTERANCES.of(this)).$field
        }
        extern "C" fn $set(this: u64, _s: u64, v: usize) {
            lock(&UTTERANCES.of(this)).$field = msg_f32(0, v).clamp($min, $max);
        }
    };
}
level!(utterance_rate, utterance_set_rate, rate, RATE_MIN, RATE_MAX);
level!(utterance_pitch, utterance_set_pitch, pitch, 0.5, 2.0);
level!(utterance_volume, utterance_set_volume, volume, 0.0, 1.0);
extern "C" fn utterance_before(this: u64, _s: u64) -> f64 {
    lock(&UTTERANCES.of(this)).before
}
extern "C" fn utterance_after(this: u64, _s: u64) -> f64 {
    lock(&UTTERANCES.of(this)).after
}
obuntu_bridge_audio::by_value! { @method
    obuntu_av_utterance_set_before: |a, this| {
        let v = a.f64();
        lock(&UTTERANCES.of(this)).before = v.max(0.0);
    }
    obuntu_av_utterance_set_after: |a, this| {
        let v = a.f64();
        lock(&UTTERANCES.of(this)).after = v.max(0.0);
    }
}

fn speak(u: &Utterance) -> Option<Speech> {
    let voice = voice(u.voice.id()).or_else(|| flite::voices().get(voice_for(&current_language()).unwrap_or(0)))?;
    // Half to double speed over the range, normal in the middle.
    flite::synthesize(&u.text, voice, 2f32.powf(2.0 * (u.rate - RATE_DEFAULT)), u.pitch)
}

// --- AVSpeechSynthesizer ---

/// Where speech is to stop or pause.
#[derive(Clone, Copy, PartialEq)]
enum Boundary {
    Now,
    Word,
}

#[derive(Default)]
struct Queue {
    waiting: VecDeque<Strong>,
    speaking: bool,
    paused: bool,
    pause: Option<Boundary>,
    stop: Option<Boundary>,
}
#[derive(Default)]
struct Synthesizer {
    delegate: Mutex<Weak>,
    queue: Mutex<Queue>,
    wake: Condvar,
}
static SYNTHESIZERS: States<Synthesizer> = States::new();

/// Tells the delegate on the main queue, where apps expect it.
fn tell(this: &Strong, s: &Synthesizer, selector: &'static str, utterance: &Strong, range: Option<(usize, usize)>) {
    let (this, utterance, delegate) = (this.clone(), utterance.clone(), lock(&s.delegate).load());
    if !responds(delegate.id(), selector) {
        return;
    }
    run_on(dispatch_get_main_queue() as u64, move || {
        let args = match range {
            Some((at, len)) => vec![this.id(), at as u64, len as u64, utterance.id()],
            None => vec![this.id(), utterance.id()],
        };
        send(delegate.id(), selector, &args);
    });
}

impl Synthesizer {
    /// Waits, unless told to stop. True when stopped.
    fn wait(&self, seconds: f64) -> bool {
        let g = lock(&self.queue);
        let waiting = self.wake.wait_timeout_while(g, Duration::from_secs_f64(seconds), |q| q.stop.is_none());
        waiting.map_or(true, |(q, _)| q.stop.is_some())
    }

    fn run(&self, this: &Weak) {
        loop {
            let (me, utterance) = {
                let mut q = lock(&self.queue);
                q.stop = None;
                match (this.load(), q.waiting.pop_front()) {
                    (me, Some(u)) if me.id() != 0 => (me, u),
                    _ => {
                        q.speaking = false;
                        q.paused = false;
                        return;
                    }
                }
            };
            let u = lock(&UTTERANCES.of(utterance.id())).clone();
            tell(&me, self, "speechSynthesizer:didStartSpeechUtterance:", &utterance, None);
            let stopped = self.wait(u.before) || self.play(&me, &utterance, &u) || self.wait(u.after);
            let done = if stopped { "speechSynthesizer:didCancelSpeechUtterance:" } else { "speechSynthesizer:didFinishSpeechUtterance:" };
            tell(&me, self, done, &utterance, None);
        }
    }

    /// Plays one utterance; true when it was stopped early.
    fn play(&self, me: &Strong, utterance: &Strong, u: &Utterance) -> bool {
        let Some(speech) = speak(u) else {
            trace(|| "speech: no voice is installed".into());
            return true;
        };
        let (total, rate) = (speech.samples.len(), speech.rate);
        let played = Arc::new(AtomicUsize::new(0));
        let (at, samples, volume) = (played.clone(), speech.samples, u.volume);
        let io = StreamIo::Out(Box::new(move |out: &mut [f32], _| {
            let from = at.load(Ordering::SeqCst);
            let n = out.len().min(samples.len().saturating_sub(from));
            for (o, s) in out.iter_mut().zip(&samples[from.min(samples.len())..]) {
                *o = s * volume;
            }
            out[n..].fill(0.0);
            at.store(from + n, Ordering::SeqCst);
        }));
        let spec = OpenSpec { device: backend::default_output(), rate, channels: 1, frames: 512, name: backend::app_name(), role: "Accessibility", echo_cancel: false };
        let stream = match backend::open_stream(&spec, io) {
            Ok(s) => s,
            Err(e) => {
                trace(|| format!("speech: {e}"));
                return true;
            }
        };
        stream.start();
        let mut words = speech.words.into_iter().peekable();
        loop {
            let at = played.load(Ordering::SeqCst);
            let mut new_word = false;
            while let Some((range, _)) = words.next_if(|w| w.1 <= at) {
                new_word = true;
                tell(me, self, "speechSynthesizer:willSpeakRangeOfSpeechString:utterance:", utterance, Some((range.start, range.len())));
            }
            let due = |b: Option<Boundary>| b == Some(Boundary::Now) || (b.is_some() && new_word);
            let mut q = lock(&self.queue);
            if due(q.stop) {
                return true;
            }
            if at >= total {
                break;
            }
            if due(q.pause) {
                q.pause = None;
                q.paused = true;
                stream.stop();
                tell(me, self, "speechSynthesizer:didPauseSpeechUtterance:", utterance, None);
                while q.paused && q.stop.is_none() {
                    q = self.wake.wait(q).unwrap_or_else(|e| e.into_inner());
                }
                if q.stop.is_some() {
                    return true;
                }
                tell(me, self, "speechSynthesizer:didContinueSpeechUtterance:", utterance, None);
                stream.start();
            }
            let _ = self.wake.wait_timeout(q, Duration::from_millis(8));
        }
        // Let the last samples reach the speaker.
        self.wait(1024.0 / rate as f64)
    }
}
impl Drop for Synthesizer {
    fn drop(&mut self) {
        self.wake.notify_all();
    }
}

extern "C" fn delegate(this: u64, _s: u64) -> u64 {
    autorelease(lock(&SYNTHESIZERS.of(this).delegate).load().into_owned())
}
extern "C" fn set_delegate(this: u64, _s: u64, d: u64) {
    *lock(&SYNTHESIZERS.of(this).delegate) = Weak::new(d);
}
extern "C" fn speak_utterance(this: u64, _s: u64, utterance: u64) {
    if utterance == 0 {
        return;
    }
    let s = SYNTHESIZERS.of(this);
    let start = {
        let mut q = lock(&s.queue);
        q.waiting.push_back(Strong::retain(utterance));
        !std::mem::replace(&mut q.speaking, true)
    };
    if start {
        let me = Weak::new(this);
        std::thread::spawn(move || {
            attach_thread();
            s.run(&me);
        });
    }
}
fn boundary(b: i64) -> Boundary {
    if b == 0 { Boundary::Now } else { Boundary::Word }
}
extern "C" fn stop(this: u64, _s: u64, b: i64) -> u64 {
    let s = SYNTHESIZERS.of(this);
    let mut q = lock(&s.queue);
    if !q.speaking {
        return 0;
    }
    q.waiting.clear();
    q.stop = Some(boundary(b));
    s.wake.notify_all();
    1
}
extern "C" fn pause(this: u64, _s: u64, b: i64) -> u64 {
    let s = SYNTHESIZERS.of(this);
    let mut q = lock(&s.queue);
    if !q.speaking || q.paused {
        return 0;
    }
    q.pause = Some(boundary(b));
    s.wake.notify_all();
    1
}
extern "C" fn resume(this: u64, _s: u64) -> u64 {
    let s = SYNTHESIZERS.of(this);
    let mut q = lock(&s.queue);
    let was = std::mem::take(&mut q.paused) | q.pause.take().is_some();
    s.wake.notify_all();
    was as u64
}
extern "C" fn is_speaking(this: u64, _s: u64) -> u64 {
    lock(&SYNTHESIZERS.of(this).queue).speaking as u64
}
extern "C" fn is_paused(this: u64, _s: u64) -> u64 {
    lock(&SYNTHESIZERS.of(this).queue).paused as u64
}
/// Hands the speech to the app as buffers; an empty one marks the end.
extern "C" fn write(_this: u64, _s: u64, utterance: u64, callback: u64) {
    const CHUNK: usize = 4096;
    let (utterance, callback) = (Strong::retain(utterance), Block::copy(callback));
    std::thread::spawn(move || {
        attach_thread();
        let u = lock(&UTTERANCES.of(utterance.id())).clone();
        let speech = speak(&u);
        let format = new_format(standard(speech.as_ref().map_or(22050.0, |s| s.rate as f64), 1));
        let samples: Vec<f32> = speech.map(|s| s.samples.iter().map(|v| v * u.volume).collect()).unwrap_or_default();
        for chunk in samples.chunks(CHUNK).chain([&[][..]]) {
            let b = new_buffer(format.id(), chunk.len().max(1) as u32);
            if let Some(b) = buffer(b.id()) {
                b.fill_f32(chunk);
            }
            callback.call(&[b.id()]);
        }
    });
}

pub fn register() {
    on_dealloc(|this| {
        // The worker holds the state: tell it to end.
        if let Some(s) = SYNTHESIZERS.get(this) {
            let mut q = lock(&s.queue);
            q.waiting.clear();
            q.stop = Some(Boundary::Now);
            s.wake.notify_all();
        }
    });
    crate::forget_on_dealloc!(VOICES, UTTERANCES, SYNTHESIZERS);
    let entry = |addr: usize| addr as Imp;
    define(
        "AVSpeechSynthesisVoice",
        "NSObject",
        &[
            ("speechVoices", all_voices as Imp),
            ("voiceWithLanguage:", voice_with_language as Imp),
            ("voiceWithIdentifier:", voice_with_id as Imp),
            ("currentLanguageCode", language_code as Imp),
        ],
        &[
            ("identifier", voice_id as Imp),
            ("name", voice_name as Imp),
            ("language", voice_language as Imp),
            ("gender", voice_gender as Imp),
            ("quality", voice_quality as Imp),
            ("isEqual:", voice_equal as Imp),
            ("hash", voice_hash as Imp),
        ],
    );
    define(
        "AVSpeechUtterance",
        "NSObject",
        &[("speechUtteranceWithString:", utterance_make as Imp), ("speechUtteranceWithAttributedString:", utterance_make_attributed as Imp)],
        &[
            ("initWithString:", utterance_init as Imp),
            ("initWithAttributedString:", utterance_init_attributed as Imp),
            ("speechString", utterance_text as Imp),
            ("voice", utterance_voice as Imp),
            ("setVoice:", utterance_set_voice as Imp),
            ("rate", utterance_rate as Imp),
            ("setRate:", utterance_set_rate as Imp),
            ("pitchMultiplier", utterance_pitch as Imp),
            ("setPitchMultiplier:", utterance_set_pitch as Imp),
            ("volume", utterance_volume as Imp),
            ("setVolume:", utterance_set_volume as Imp),
            ("preUtteranceDelay", utterance_before as Imp),
            ("setPreUtteranceDelay:", entry(swift_entry_addr!(obuntu_av_utterance_set_before))),
            ("postUtteranceDelay", utterance_after as Imp),
            ("setPostUtteranceDelay:", entry(swift_entry_addr!(obuntu_av_utterance_set_after))),
        ],
    );
    define(
        "AVSpeechSynthesizer",
        "NSObject",
        &[],
        &[
            ("delegate", delegate as Imp),
            ("setDelegate:", set_delegate as Imp),
            ("speakUtterance:", speak_utterance as Imp),
            ("stopSpeakingAtBoundary:", stop as Imp),
            ("pauseSpeakingAtBoundary:", pause as Imp),
            ("continueSpeaking", resume as Imp),
            ("isSpeaking", is_speaking as Imp),
            ("isPaused", is_paused as Imp),
            ("writeUtterance:toBufferCallback:", write as Imp),
        ],
    );
}

pub fn register_symbols(syms: &mut HashMap<&'static str, usize>) {
    for (name, v) in [("_AVSpeechUtteranceMinimumSpeechRate", RATE_MIN), ("_AVSpeechUtteranceDefaultSpeechRate", RATE_DEFAULT), ("_AVSpeechUtteranceMaximumSpeechRate", RATE_MAX)] {
        syms.insert(name, consts::value_cell(v) as usize);
    }
}
