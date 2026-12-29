//! `AVSampleBufferRenderSynchronizer` and `AVSampleBufferAudioRenderer`: queued audio
//! samples played against a timebase through PipeWire.

use super::util::*;
use crate::sample;
use crate::time::{self, CMTime};
use crate::{block, clock, format};
use obuntu_abi_objc::dispatch::msg_f32;
use obuntu_bridge_audio::args::swift_entry_addr;
use obuntu_bridge_audio::backend::{self, OpenSpec, StreamIo};
use obuntu_bridge_audio::cf::{self, CFTypeRef};
use obuntu_bridge_audio::converter::Conv;
use obuntu_bridge_audio::guest;
use obuntu_bridge_audio::types::{Asbd, AudioBuffer};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

// --- a timebase shared by a synchronizer and its renderers ---

/// A retained `CMTimebase`.
pub struct Timebase(usize);
impl Timebase {
    pub fn new() -> Timebase {
        let mut tb: CFTypeRef = std::ptr::null();
        unsafe { clock::CMTimebaseCreateWithSourceClock(std::ptr::null(), clock::CMClockGetHostTimeClock(), &mut tb) };
        Timebase(tb as usize)
    }
    pub fn retained(tb: CFTypeRef) -> Option<Timebase> {
        (!tb.is_null()).then(|| Timebase(cf::retain(tb) as usize))
    }
    pub fn raw(&self) -> CFTypeRef {
        self.0 as CFTypeRef
    }
    pub fn now(&self) -> CMTime {
        unsafe { clock::CMTimebaseGetTime(self.raw()) }
    }
    pub fn rate(&self) -> f64 {
        unsafe { clock::CMTimebaseGetRate(self.raw()) }
    }
    pub fn set_rate(&self, rate: f64) {
        unsafe { clock::CMTimebaseSetRate(self.raw(), rate) };
    }
    pub fn set_time(&self, t: CMTime) {
        unsafe { clock::CMTimebaseSetTime(self.raw(), t) };
    }
}
impl Clone for Timebase {
    fn clone(&self) -> Timebase {
        Timebase(cf::retain(self.raw()) as usize)
    }
}
impl Drop for Timebase {
    fn drop(&mut self) {
        cf::release(self.raw());
    }
}

/// The timebase each renderer follows (audio renderers and display layers).
static FOLLOWS: States<Mutex<Option<Timebase>>> = States::new();

pub fn follow(renderer: u64, tb: Option<Timebase>) {
    *lock(&FOLLOWS.of(renderer)) = tb;
}
pub fn timebase_of(renderer: u64) -> Option<Timebase> {
    FOLLOWS.get(renderer).and_then(|t| lock(&t).clone())
}

// --- AVSampleBufferRenderSynchronizer ---

struct Observer {
    token: Strong,
    interval: Option<f64>,
    boundaries: Vec<CMTime>,
    queue: u64,
    block: Block,
    /// Media time of the previous look at the clock.
    last: Option<f64>,
}

#[derive(Default)]
struct Sync {
    timebase: Mutex<Option<Timebase>>,
    renderers: Mutex<Vec<Strong>>,
    observers: Mutex<Vec<Observer>>,
    watching: AtomicBool,
}
static SYNCS: States<Sync> = States::new();

impl Sync {
    fn timebase(&self) -> Timebase {
        lock(&self.timebase).get_or_insert_with(Timebase::new).clone()
    }
}

extern "C" fn sync_timebase(this: u64, _s: u64) -> u64 {
    SYNCS.of(this).timebase().raw() as u64
}
extern "C" fn sync_rate(this: u64, _s: u64) -> f32 {
    SYNCS.of(this).timebase().rate() as f32
}
extern "C" fn sync_set_rate(this: u64, _s: u64, rate: usize) {
    SYNCS.of(this).timebase().set_rate(msg_f32(0, rate) as f64);
}
extern "C" fn sync_add_renderer(this: u64, _s: u64, r: u64) {
    let s = SYNCS.of(this);
    follow(r, Some(s.timebase()));
    lock(&s.renderers).push(Strong::retain(r));
}
extern "C" fn sync_renderers(this: u64, _s: u64) -> u64 {
    array_of(&lock(&SYNCS.of(this).renderers))
}
/// Rate changes always apply at once.
extern "C" fn sync_delays(_this: u64, _s: u64) -> u64 {
    0
}
extern "C" fn sync_set_delays(_this: u64, _s: u64, v: u64) {
    if v & 0xff != 0 {
        trace(|| "AVSampleBufferRenderSynchronizer cannot delay rate changes; starting at once".into());
    }
}
extern "C" fn sync_add_boundary(this: u64, _s: u64, times: u64, queue: u64, block: u64) -> u64 {
    let boundaries = array_items(times).into_iter().filter_map(super::asset::value_time).collect();
    observe(this, None, boundaries, queue, block)
}
extern "C" fn sync_remove_observer(this: u64, _s: u64, token: u64) {
    let s = SYNCS.of(this);
    let mut g = lock(&s.observers);
    let gone = g.iter().position(|o| o.token.id() == token).map(|i| g.remove(i));
    drop(g);
    drop(gone);
}

pub fn observe(sync: u64, interval: Option<f64>, boundaries: Vec<CMTime>, queue: u64, block: u64) -> u64 {
    let s = SYNCS.of(sync);
    let token = new_object("NSObject");
    let id = token.id();
    lock(&s.observers).push(Observer { token, interval, boundaries, queue, block: Block::copy(block), last: None });
    if !s.watching.swap(true, Ordering::SeqCst) {
        let state = Arc::downgrade(&s);
        std::thread::Builder::new()
            .name("av-time-observer".into())
            .spawn(move || {
                attach_thread();
                while let Some(s) = state.upgrade() {
                    if lock(&s.observers).is_empty() {
                        s.watching.store(false, Ordering::SeqCst);
                        return;
                    }
                    s.fire_observers();
                    drop(s);
                    std::thread::sleep(Duration::from_millis(8));
                }
            })
            .ok();
    }
    autorelease(Strong::retain(id).into_owned())
}

impl Sync {
    fn fire_observers(&self) {
        let tb = self.timebase();
        let (now, rate) = (tb.now().seconds(), tb.rate());
        let mut due: Vec<(u64, Block, Option<CMTime>)> = Vec::new();
        for o in lock(&self.observers).iter_mut() {
            match (o.interval, o.last) {
                (Some(step), last) if rate != 0.0 => {
                    // Also when time jumped backwards past the last call.
                    if last.is_none_or(|t| (now - t).abs() >= step) {
                        o.last = Some(now);
                        due.push((o.queue, o.block.clone(), Some(CMTime::new((now * 90000.0) as i64, 90000))));
                    }
                }
                (Some(_), _) => {}
                (None, last) => {
                    let crossed = |t: &CMTime| last.is_some_and(|last| (last < t.seconds()) == (t.seconds() <= now) && last != now);
                    if rate != 0.0 && o.boundaries.iter().any(crossed) {
                        due.push((o.queue, o.block.clone(), None));
                    }
                    o.last = Some(now);
                }
            }
        }
        for (queue, block, at) in due {
            run_on(queue, move || match at {
                Some(t) => call_block_with_time(&block, t),
                None => {
                    block.call(&[]);
                }
            });
        }
    }
}

/// Calls `void (^)(CMTime)`.
fn call_block_with_time(block: &Block, t: CMTime) {
    let entry = guest::block_entry(block.id());
    if entry == 0 {
        return;
    }
    if guest::is_native_code(entry) {
        let f: extern "C" fn(u64, CMTime) = unsafe { std::mem::transmute(entry as usize) };
        f(block.id(), t);
    } else {
        guest::call(entry, &[block.id(), &t as *const CMTime as u64]);
    }
}

// --- AVSampleBufferAudioRenderer ---

/// Decoded audio waiting to be played, at the stream's rate and channels.
struct Chunk {
    pcm: Vec<f32>,
    /// Presentation time of the first frame.
    pts: f64,
    /// Frames already played (fractional when the rate is not 1).
    pos: f64,
}

#[derive(Default)]
struct Playback {
    queue: VecDeque<usize>,
    chunk: Option<Chunk>,
    conv: Option<(Asbd, Conv)>,
}
impl Playback {
    fn clear(&mut self) {
        for s in self.queue.drain(..) {
            cf::release(s as CFTypeRef);
        }
        self.chunk = None;
        if let Some((_, c)) = &mut self.conv {
            c.reset();
        }
    }
    fn queued_seconds(&self) -> f64 {
        let of = |s: &usize| unsafe { sample::CMSampleBufferGetDuration(*s as CFTypeRef) }.seconds();
        self.queue.iter().map(of).filter(|d| d.is_finite()).sum()
    }
}
impl Drop for Playback {
    fn drop(&mut self) {
        self.clear();
    }
}

struct Settings {
    volume: f32,
    muted: bool,
    device: u32,
    error: Strong,
    status: i64,
    pitch_algorithm: Option<Strong>,
}
impl Default for Settings {
    fn default() -> Self {
        Settings { volume: 1.0, muted: false, device: 0, error: Strong::default(), status: 0, pitch_algorithm: None }
    }
}
// AVQueuedSampleBufferRenderingStatus
pub const STATUS_RENDERING: i64 = 1;
pub const STATUS_FAILED: i64 = 2;

#[derive(Default)]
struct Audio {
    play: Mutex<Playback>,
    set: Mutex<Settings>,
    /// The open stream and its shape.
    stream: Mutex<Option<(backend::Stream, u32, u32)>>,
    request: MediaRequest,
}
static AUDIO: States<Audio> = States::new();

/// Seconds of audio to hold before asking the app to wait.
const ENOUGH_SECONDS: f64 = 1.5;

extern "C" fn audio_ready(this: u64, _s: u64) -> u64 {
    (lock(&AUDIO.of(this).play).queued_seconds() < ENOUGH_SECONDS) as u64
}
extern "C" fn audio_status(this: u64, _s: u64) -> i64 {
    lock(&AUDIO.of(this).set).status
}
extern "C" fn audio_error(this: u64, _s: u64) -> u64 {
    lock(&AUDIO.of(this).set).error.id()
}
extern "C" fn audio_volume(this: u64, _s: u64) -> f32 {
    volume(this)
}
extern "C" fn audio_set_volume(this: u64, _s: u64, v: usize) {
    set_volume(this, msg_f32(0, v));
}
pub fn volume(renderer: u64) -> f32 {
    lock(&AUDIO.of(renderer).set).volume
}
pub fn set_volume(renderer: u64, v: f32) {
    lock(&AUDIO.of(renderer).set).volume = v.clamp(0.0, 1.0);
}
extern "C" fn audio_muted(this: u64, _s: u64) -> u64 {
    lock(&AUDIO.of(this).set).muted as u64
}
extern "C" fn audio_set_muted(this: u64, _s: u64, v: u64) {
    lock(&AUDIO.of(this).set).muted = v & 0xff != 0;
}
extern "C" fn audio_timebase(this: u64, _s: u64) -> u64 {
    timebase_of(this).map_or(0, |t| t.raw() as u64)
}
extern "C" fn audio_device(this: u64, _s: u64) -> u64 {
    // nil means the default device.
    let id = lock(&AUDIO.of(this).set).device;
    backend::device(id).map_or(0, |d| ns(&d.uid))
}
extern "C" fn audio_set_device(this: u64, _s: u64, uid: u64) {
    let want = text(uid);
    let a = AUDIO.of(this);
    lock(&a.set).device = backend::devices().iter().find(|d| d.uid == want && d.out_ch > 0).map_or(0, |d| d.id);
    // Reopened on the chosen device with the next sample.
    let old = lock(&a.stream).take();
    drop(old);
}
/// Speed changes are played by resampling, which shifts the pitch ("Varispeed").
extern "C" fn audio_pitch(this: u64, _s: u64) -> u64 {
    lock(&AUDIO.of(this).set).pitch_algorithm.as_ref().map_or_else(|| ns("Varispeed"), |a| a.id())
}
extern "C" fn audio_set_pitch(this: u64, _s: u64, v: u64) {
    lock(&AUDIO.of(this).set).pitch_algorithm = Some(Strong::retain(v));
}

impl Audio {
    fn fail(&self, code: i64, why: &str) {
        let mut g = lock(&self.set);
        g.status = STATUS_FAILED;
        g.error = Strong::retain(error(code, why));
    }

    /// Opens the output for this format unless it is open already.
    fn open(self: &Arc<Self>, this: u64, fmt: &Asbd) {
        let mut stream = lock(&self.stream);
        if stream.is_some() {
            return;
        }
        let chosen = lock(&self.set).device;
        let device = if chosen != 0 { chosen } else { backend::default_output() };
        if device == 0 {
            return self.fail(ERR_UNKNOWN, "There is no audio output device.");
        }
        let (rate, channels) = (fmt.rate.max(8000.0) as u32, fmt.channels.clamp(1, 2));
        let spec = OpenSpec { device, rate, channels, frames: 512, name: backend::app_name(), role: "Movie", echo_cancel: false };
        let state = Arc::downgrade(self);
        let io = StreamIo::Out(Box::new(move |out: &mut [f32], _frames: u32| {
            out.fill(0.0);
            if let Some(a) = state.upgrade() {
                a.render(timebase_of(this), out, channels as usize, rate as f64);
            }
        }));
        match backend::open_stream(&spec, io) {
            Ok(s) => {
                s.start();
                *stream = Some((s, rate, channels));
            }
            Err(e) => self.fail(ERR_UNKNOWN, &e),
        }
    }

    fn render(&self, tb: Option<Timebase>, out: &mut [f32], ch: usize, rate: f64) {
        // Without a synchronizer samples play one after the other.
        let (speed, mut now) = tb.map_or((1.0, None), |t| (t.rate(), Some(t.now().seconds())));
        if speed <= 0.0 {
            return;
        }
        let gain = {
            let g = lock(&self.set);
            if g.muted { 0.0 } else { g.volume }
        };
        let mut p = lock(&self.play);
        let frames = out.len() / ch;
        let mut at = 0;
        while at < frames {
            if p.chunk.is_none() && !p.load(rate, ch as u32) {
                break;
            }
            let Some(c) = p.chunk.as_mut() else { break };
            let len = c.pcm.len() / ch;
            let ahead = now.map_or(0.0, |t| c.pts + c.pos / rate - t);
            if ahead > 0.002 {
                // Not due yet: silence up to its start.
                let gap = ((ahead * rate / speed).ceil() as usize).min(frames - at);
                at += gap;
                now = now.map(|t| t + gap as f64 / rate * speed);
                continue;
            }
            if ahead < -0.03 {
                // Late: catch up.
                c.pos += -ahead * rate;
            }
            while at < frames && c.pos < len as f64 {
                let i = c.pos as usize;
                let next = (i + 1).min(len - 1);
                let f = (c.pos - i as f64) as f32;
                for k in 0..ch {
                    let (a, b) = (c.pcm[i * ch + k], c.pcm[next * ch + k]);
                    out[at * ch + k] = (a + (b - a) * f) * gain;
                }
                at += 1;
                c.pos += speed;
                now = now.map(|t| t + speed / rate);
            }
            if c.pos >= len as f64 {
                p.chunk = None;
            }
        }
    }
}

impl Playback {
    /// Decodes the next queued sample buffer; false when none is left.
    fn load(&mut self, rate: f64, ch: u32) -> bool {
        while let Some(s) = self.queue.pop_front() {
            let s = s as CFTypeRef;
            let pcm = self.decode(s, rate, ch);
            let pts = sample::pts(s).seconds();
            cf::release(s);
            if let Some(pcm) = pcm.filter(|p| !p.is_empty()) {
                self.chunk = Some(Chunk { pcm, pts, pos: 0.0 });
                return true;
            }
        }
        false
    }

    fn decode(&mut self, s: CFTypeRef, rate: f64, ch: u32) -> Option<Vec<f32>> {
        let (blk, fmt, n, sizes) = sample::with(s, |b| (b.block, b.fmt, b.n, b.sizes.clone()))?;
        let (desc, bytes) = (format::fmt(fmt)?, block::bytes(blk)?);
        let asbd = desc.asbd?;
        if self.conv.as_ref().is_none_or(|(f, _)| *f != asbd) {
            let mut c = Conv::new(asbd, Asbd::pcm_f32(rate, ch, true)).ok()?;
            c.cookie = desc.cookie.clone();
            self.conv = Some((asbd, c));
        }
        let (_, conv) = self.conv.as_mut()?;
        if asbd.is_pcm() {
            let planes = asbd.n_buffers() as usize;
            let per = bytes.len() / planes;
            let frames = per / asbd.bytes_per_frame.max(1) as usize;
            let bufs: Vec<AudioBuffer> = bytes.chunks_exact(per.max(1)).take(planes).map(|p| AudioBuffer { channels: asbd.channels / planes as u32, size: per as u32, data: p.as_ptr() as *mut u8 }).collect();
            conv.feed(&bufs, frames, &[]);
        } else {
            let mut at = 0;
            let packets: Vec<(usize, usize)> = (0..n)
                .map(|i| {
                    let size = if sizes.len() == 1 { sizes[0] } else { sizes.get(i).copied().unwrap_or(bytes.len() - at) };
                    at += size;
                    (at - size, size)
                })
                .collect();
            conv.feed(&[AudioBuffer { channels: asbd.channels, size: bytes.len() as u32, data: bytes.as_ptr() as *mut u8 }], 0, &packets);
        }
        let frames = conv.available_frames();
        let mut pcm = vec![0f32; frames * ch as usize];
        let mut out = [AudioBuffer { channels: ch, size: (pcm.len() * 4) as u32, data: pcm.as_mut_ptr() as *mut u8 }];
        conv.emit(frames, &mut out);
        Some(pcm)
    }
}

pub extern "C" fn audio_enqueue(this: u64, _s: u64, s: u64) {
    let a = AUDIO.of(this);
    let fmt = unsafe { sample::CMSampleBufferGetFormatDescription(s as CFTypeRef) };
    let Some(asbd) = format::fmt(fmt).and_then(|f| f.asbd) else {
        return a.fail(ERR_DECODE_FAILED, "The sample buffer has no audio format.");
    };
    if Conv::new(asbd, Asbd::pcm_f32(48000.0, 2, true)).is_err() {
        return a.fail(ERR_DECODER_NOT_FOUND, "There is no decoder for this audio format.");
    }
    {
        let mut g = lock(&a.set);
        if g.status != STATUS_FAILED {
            g.status = STATUS_RENDERING;
        }
    }
    lock(&a.play).queue.push_back(cf::retain(s as CFTypeRef) as usize);
    a.open(this, &asbd);
}
pub extern "C" fn audio_flush(this: u64, _s: u64) {
    let a = AUDIO.of(this);
    lock(&a.play).clear();
    let mut g = lock(&a.set);
    g.status = 0;
    g.error = Strong::default();
}
extern "C" fn audio_request(this: u64, _s: u64, queue: u64, block: u64) {
    let a = AUDIO.of(this);
    let state = Arc::downgrade(&a);
    a.request.start(queue, block, move || state.upgrade().map(|a| lock(&a.play).queued_seconds() < ENOUGH_SECONDS));
}
extern "C" fn audio_stop_request(this: u64, _s: u64) {
    AUDIO.of(this).request.stop();
}

/// `requestMediaDataWhenReadyOnQueue:usingBlock:`: calls a block while more data is wanted.
#[derive(Default)]
pub struct MediaRequest(Mutex<Option<Arc<AtomicBool>>>);
impl MediaRequest {
    /// `wants_more` returns `None` once the renderer is gone.
    pub fn start(&self, queue: u64, block: u64, wants_more: impl Fn() -> Option<bool> + Send + 'static) {
        self.stop();
        let active = Arc::new(AtomicBool::new(true));
        *lock(&self.0) = Some(active.clone());
        let block = Block::copy(block);
        std::thread::Builder::new()
            .name("av-media-request".into())
            .spawn(move || {
                attach_thread();
                while active.load(Ordering::SeqCst) {
                    match wants_more() {
                        None => return,
                        Some(false) => {}
                        Some(true) => {
                            // One call at a time: the block fills the queue before it returns.
                            let (done, returned) = std::sync::mpsc::channel();
                            let (block, active) = (block.clone(), active.clone());
                            run_on(queue, move || {
                                if active.load(Ordering::SeqCst) {
                                    block.call(&[]);
                                }
                                let _ = done.send(());
                            });
                            if returned.recv().is_err() {
                                return;
                            }
                        }
                    }
                    std::thread::sleep(Duration::from_millis(5));
                }
            })
            .ok();
    }
    pub fn stop(&self) {
        if let Some(active) = lock(&self.0).take() {
            active.store(false, Ordering::SeqCst);
        }
    }
}
impl Drop for MediaRequest {
    fn drop(&mut self) {
        self.stop();
    }
}

obuntu_bridge_audio::by_value! { @method
    obuntu_av_sync_set_rate_time: |a, this| {
        let (rate, t) = (a.f32(), a.val::<CMTime>());
        let tb = SYNCS.of(this).timebase();
        if t.is_numeric() {
            tb.set_time(t);
        }
        tb.set_rate(rate as f64);
    }
    obuntu_av_sync_set_rate_time_host: |a, this| {
        let (rate, t, host) = (a.f32(), a.val::<CMTime>(), a.val::<CMTime>());
        let tb = SYNCS.of(this).timebase();
        unsafe { clock::CMTimebaseSetRateAndAnchorTime(tb.raw(), rate as f64, t, host) };
    }
    obuntu_av_sync_current_time: big |a, this| {
        a.ret_val(SYNCS.of(this).timebase().now());
    }
    obuntu_av_sync_remove_renderer: |a, this| {
        let (r, at, handler) = (a.int(), a.val::<CMTime>(), Block::copy(a.int()));
        let s = SYNCS.of(this);
        let tb = s.timebase();
        let wait = at.seconds() - tb.now().seconds();
        let remove = move || {
            let mut g = lock(&s.renderers);
            let gone = g.iter().position(|x| x.id() == r).map(|i| g.remove(i));
            drop(g);
            if gone.is_some() {
                follow(r, None);
            }
            handler.call(&[gone.is_some() as u64]);
        };
        if at.is_numeric() && wait > 0.0 && tb.rate() > 0.0 {
            let delay = Duration::from_secs_f64(wait / tb.rate());
            std::thread::spawn(move || {
                attach_thread();
                std::thread::sleep(delay);
                remove();
            });
        } else {
            run_on(0, remove);
        }
    }
    obuntu_av_sync_add_periodic: |a, this| {
        let (interval, queue, block) = (a.val::<CMTime>(), a.int(), a.int());
        a.ret_int(observe(this, Some(interval.seconds().max(0.001)), Vec::new(), queue, block));
    }
    obuntu_av_audio_flush_from: |a, this| {
        let (from, handler) = (a.val::<CMTime>(), Block::copy(a.int()));
        let audio = AUDIO.of(this);
        {
            let mut p = lock(&audio.play);
            // Keep what plays before that time.
            let (keep, gone): (Vec<usize>, Vec<usize>) = p.queue.drain(..).partition(|s| time::CMTimeCompare(sample::pts(*s as CFTypeRef), from) < 0);
            p.queue.extend(keep);
            for s in gone {
                cf::release(s as CFTypeRef);
            }
        }
        run_on(0, move || {
            handler.call(&[1]);
        });
    }
}

pub fn register() {
    crate::forget_on_dealloc!(FOLLOWS, SYNCS, AUDIO);
    let entry = |addr: usize| addr as Imp;
    define(
        "AVSampleBufferRenderSynchronizer",
        "NSObject",
        &[],
        &[
            ("timebase", sync_timebase as Imp),
            ("rate", sync_rate as Imp),
            ("setRate:", sync_set_rate as Imp),
            ("setRate:time:", entry(swift_entry_addr!(obuntu_av_sync_set_rate_time))),
            ("setRate:time:atHostTime:", entry(swift_entry_addr!(obuntu_av_sync_set_rate_time_host))),
            ("currentTime", entry(swift_entry_addr!(obuntu_av_sync_current_time))),
            ("addRenderer:", sync_add_renderer as Imp),
            ("removeRenderer:atTime:completionHandler:", entry(swift_entry_addr!(obuntu_av_sync_remove_renderer))),
            ("renderers", sync_renderers as Imp),
            ("delaysRateChangeUntilHasSufficientMediaData", sync_delays as Imp),
            ("setDelaysRateChangeUntilHasSufficientMediaData:", sync_set_delays as Imp),
            ("addPeriodicTimeObserverForInterval:queue:usingBlock:", entry(swift_entry_addr!(obuntu_av_sync_add_periodic))),
            ("addBoundaryTimeObserverForTimes:queue:usingBlock:", sync_add_boundary as Imp),
            ("removeTimeObserver:", sync_remove_observer as Imp),
        ],
    );
    define(
        "AVSampleBufferAudioRenderer",
        "NSObject",
        &[],
        &[
            ("enqueueSampleBuffer:", audio_enqueue as Imp),
            ("flush", audio_flush as Imp),
            ("flushFromSourceTime:completionHandler:", entry(swift_entry_addr!(obuntu_av_audio_flush_from))),
            ("isReadyForMoreMediaData", audio_ready as Imp),
            ("status", audio_status as Imp),
            ("error", audio_error as Imp),
            ("volume", audio_volume as Imp),
            ("setVolume:", audio_set_volume as Imp),
            ("isMuted", audio_muted as Imp),
            ("setMuted:", audio_set_muted as Imp),
            ("timebase", audio_timebase as Imp),
            ("audioOutputDeviceUniqueID", audio_device as Imp),
            ("setAudioOutputDeviceUniqueID:", audio_set_device as Imp),
            ("audioTimePitchAlgorithm", audio_pitch as Imp),
            ("setAudioTimePitchAlgorithm:", audio_set_pitch as Imp),
            ("requestMediaDataWhenReadyOnQueue:usingBlock:", audio_request as Imp),
            ("stopRequestingMediaData", audio_stop_request as Imp),
        ],
    );
}
