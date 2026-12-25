//! `AVPlayer`, `AVQueuePlayer` and `AVPlayerLooper`: a thread per player decodes the current
//! item, plays its sound against a timebase and shows each picture when it is due.

use super::asset::{self, Track};
use super::display::Picture;
use super::playeritem::{self as item, ITEMS};
use super::playerlayer;
use super::reader::{self, Source};
use super::renderers::{self as audio, observe, timebase_of, Timebase};
use super::util::*;
use crate::time::{self, CMTime, CMTimeRange};
use crate::{cv, sample};
use obuntu_abi_objc::dispatch::msg_f32;
use obuntu_bridge_audio::args::swift_entry_addr;
use obuntu_bridge_audio::cf::{self, CFTypeRef};
use obuntu_bridge_audio::ff::MediaKind;
use std::collections::VecDeque;
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

// AVPlayerActionAtItemEnd
const ADVANCE: i64 = 0;
const PAUSE: i64 = 1;
// AVPlayerTimeControlStatus
const PAUSED: i64 = 0;
const WAITING: i64 = 1;
const PLAYING: i64 = 2;

struct Seek {
    to: CMTime,
    handler: Block,
}

#[derive(Default)]
struct Core {
    item: Strong,
    waiting: VecDeque<Strong>,
    rate: f32,
    /// Counts the times an item was made current, so the same one can be played again.
    turn: u64,
    seek: Option<Seek>,
    /// Where the seek being carried out goes: the clock is not there yet.
    seeking: Option<CMTime>,
    at_end: i64,
    minimize_stalling: bool,
    status: i64,
    time_status: i64,
    layers: Vec<u64>,
    last: Option<Arc<Picture>>,
    looper: Weak,
    running: bool,
    stopped: bool,
}

struct Player {
    core: Mutex<Core>,
    wake: Condvar,
    /// Clock and time observers.
    sync: Strong,
    /// The sound's renderer.
    sound: Strong,
    clock: Timebase,
}
impl Default for Player {
    fn default() -> Player {
        let (sync, sound) = (new_object("AVSampleBufferRenderSynchronizer"), new_object("AVSampleBufferAudioRenderer"));
        send(sync.id(), "addRenderer:", &[sound.id()]);
        let clock = timebase_of(sound.id()).unwrap_or_else(Timebase::new);
        let core = Core { at_end: PAUSE, minimize_stalling: true, ..Core::default() };
        Player { core: Mutex::new(core), wake: Condvar::new(), sync, sound, clock }
    }
}
static PLAYERS: States<Player> = States::new();

pub fn current(player: u64) -> u64 {
    PLAYERS.get(player).map_or(0, |p| lock(&p.core).item.id())
}
pub fn now(player: u64) -> CMTime {
    let p = PLAYERS.of(player);
    let pending = {
        let c = lock(&p.core);
        c.seek.as_ref().map(|s| s.to).or(c.seeking)
    };
    pending.unwrap_or_else(|| p.clock.now())
}
pub fn seek(player: u64, to: CMTime, handler: u64) {
    if !to.is_numeric() {
        let handler = Block::copy(handler);
        return on_main(move || {
            handler.call(&[0]);
        });
    }
    let to = if to.value < 0 { time::ZERO } else { to };
    let p = PLAYERS.of(player);
    let old = lock(&p.core).seek.replace(Seek { to, handler: Block::copy(handler) });
    p.wake.notify_all();
    if let Some(s) = old {
        on_main(move || {
            s.handler.call(&[0]);
        });
    }
}

// --- the playback thread ---

/// Decoded pictures kept ahead of the clock.
const PICTURES: usize = 6;

/// A track being decoded; `done` once everything was handed out.
struct Reading {
    track: Arc<Track>,
    source: Source,
    done: bool,
}
impl Reading {
    /// The next sample buffer, or `None` at the end.
    fn next(&mut self) -> Option<CFTypeRef> {
        let b = if self.done { std::ptr::null() } else { self.source.next(&self.track) };
        self.done = b.is_null();
        (!self.done).then_some(b)
    }
}

/// An item being played.
struct Playing {
    turn: u64,
    item: Strong,
    path: String,
    video: Option<Reading>,
    sound: Option<Reading>,
    pictures: VecDeque<(f64, Arc<Picture>)>,
    /// Pictures and sound before this time are skipped.
    from: f64,
    /// A picture must be shown even if the clock stands still.
    show_first: bool,
    end: f64,
    ended: bool,
}

impl Playing {
    fn open(item: Strong, turn: u64) -> Result<Playing, (i64, &'static str)> {
        let (asset, start) = {
            let i = ITEMS.of(item.id());
            let i = lock(&i);
            (i.asset.clone(), i.start)
        };
        let media = asset::media(asset.id()).ok_or((ERR_FILE_FORMAT, "This media could not be opened."))?;
        let end = media.duration.map_or(f64::INFINITY, |d| d.seconds());
        let mut p = Playing { turn, item, path: media.path.clone(), video: None, sound: None, pictures: VecDeque::new(), from: 0.0, show_first: true, end, ended: false };
        let tracks: Vec<Arc<Track>> = asset::asset_tracks(asset.id()).iter().filter_map(|t| asset::track(t.id())).collect();
        let mut failed = None;
        for t in tracks {
            let slot = if t.stream.kind == MediaKind::Video { &mut p.video } else { &mut p.sound };
            if slot.is_none() {
                match p_open(&t, &p.path) {
                    Ok(source) => *slot = Some(Reading { track: t, source, done: false }),
                    Err(e) => failed = Some(e),
                }
            }
        }
        if p.video.is_none() && p.sound.is_none() {
            return Err(failed.unwrap_or((ERR_DECODER_NOT_FOUND, "There is nothing to play in this file.")));
        }
        if let Some(t) = start.filter(|t| t.seconds() > 0.0) {
            p.seek(t);
        }
        Ok(p)
    }

    fn seek(&mut self, to: CMTime) {
        self.pictures.clear();
        self.from = to.seconds().min(self.end);
        (self.show_first, self.ended) = (true, false);
        for r in self.video.iter_mut().chain(self.sound.iter_mut()) {
            if let Ok(mut new) = p_open(&r.track, &self.path) {
                new.seek(&r.track, to);
                (r.source, r.done) = (new, false);
            }
        }
    }

    /// Decodes ahead of the clock. True when there is enough to start with.
    fn feed(&mut self, renderer: u64) -> bool {
        if let Some(video) = &mut self.video {
            while self.pictures.len() < PICTURES {
                let Some(b) = video.next() else { break };
                let at = sample::pts(b).seconds();
                let image = unsafe { sample::CMSampleBufferGetImageBuffer(b) };
                // The picture on screen at a seek's target began before it.
                if at <= self.from {
                    self.pictures.clear();
                }
                if let Some(p) = Picture::owned(cv::retain(image)) {
                    self.pictures.push_back((at, Arc::new(p)));
                }
                cf::release(b);
            }
        }
        if let Some(sound) = &mut self.sound {
            while send(renderer, "isReadyForMoreMediaData", &[]) & 0xff != 0 {
                let Some(b) = sound.next() else { break };
                let end = sample::pts(b).seconds() + unsafe { sample::CMSampleBufferGetDuration(b) }.seconds();
                if !(end <= self.from) {
                    audio::audio_enqueue(renderer, 0, b as u64);
                }
                cf::release(b);
            }
        }
        self.video.as_ref().is_none_or(|v| v.done) || !self.pictures.is_empty()
    }

    /// The picture to show at `now`, if it is a new one.
    fn due(&mut self, now: f64) -> Option<Arc<Picture>> {
        let mut due = None;
        while self.pictures.front().is_some_and(|p| p.0 <= now || self.show_first) {
            self.show_first = false;
            due = self.pictures.pop_front().map(|p| p.1);
        }
        due
    }

    fn at_end(&self, now: f64) -> bool {
        let limit = lock(&ITEMS.of(self.item.id())).end.map(|e| e.seconds());
        if limit.is_some_and(|e| now >= e) {
            return true;
        }
        let done = self.video.iter().chain(&self.sound).all(|r| r.done) && self.pictures.is_empty();
        done && (now >= self.end || self.end.is_infinite())
    }
}
/// Pictures as BGRA, sound as it is: the renderer decodes it.
fn p_open(t: &Track, path: &str) -> Result<Source, (i64, &'static str)> {
    let settings = if t.stream.kind == MediaKind::Video { dict(&[("PixelFormatType", number(cv::PF_BGRA as i64))]) } else { 0 };
    reader::open(t, settings, path)
}

impl Player {
    fn run(self: Arc<Self>, me: Weak) {
        let mut playing: Option<Playing> = None;
        loop {
            let player = me.load();
            let (item, turn, seek) = {
                let mut c = lock(&self.core);
                if c.stopped || player.id() == 0 {
                    return;
                }
                let seek = c.seek.take();
                c.seeking = seek.as_ref().map(|s| s.to);
                (c.item.clone(), c.turn, seek)
            };
            if playing.as_ref().map_or(0, |p| p.turn) != turn {
                self.halt();
                playing = self.load(&player, item, turn);
            }
            if let Some(s) = seek {
                self.halt();
                if let Some(p) = &mut playing {
                    p.seek(s.to);
                    self.clock.set_time(CMTime::new((p.from * 1e6) as i64, 1_000_000));
                    let it = p.item.clone();
                    on_main(move || notify("AVPlayerItemTimeJumpedNotification", it.id(), 0));
                }
                lock(&self.core).seeking = None;
                let there = playing.is_some();
                on_main(move || {
                    s.handler.call(&[there as u64]);
                });
            }
            if let Some(p) = &mut playing {
                self.advance(&player, p);
            }
            // Letting go of the last reference frees the player, which ends the loop.
            drop(player);
            let pause = if playing.is_some() { Duration::from_millis(4) } else { Duration::from_millis(250) };
            let c = lock(&self.core);
            if !c.stopped && c.seek.is_none() && c.turn == playing.as_ref().map_or(turn, |p| p.turn) {
                let _ = self.wake.wait_timeout(c, pause);
            }
        }
    }

    /// Stops the clock and forgets queued sound.
    fn halt(&self) {
        self.clock.set_rate(0.0);
        audio::audio_flush(self.sound.id(), 0);
    }

    fn load(&self, player: &Strong, item: Strong, turn: u64) -> Option<Playing> {
        if item.id() == 0 {
            self.show(None);
            return None;
        }
        let opened = Playing::open(item.clone(), turn);
        let from = opened.as_ref().map_or(0.0, |p| p.from);
        self.clock.set_time(CMTime::new((from * 1e6) as i64, 1_000_000));
        let failure = opened.as_ref().err().map(|(code, why)| Strong::retain(error(*code, why)));
        if failure.is_some() {
            self.show(None);
        }
        let player = player.clone();
        on_main(move || {
            change(item.id(), "status", || {
                let i = ITEMS.of(item.id());
                let mut i = lock(&i);
                i.status = if failure.is_some() { item::FAILED } else { item::READY };
                i.error = failure.unwrap_or_default();
            });
            let p = PLAYERS.of(player.id());
            let first = lock(&p.core).status == 0;
            if first {
                change(player.id(), "status", || lock(&p.core).status = 1);
            }
        });
        opened.ok()
    }

    fn show(&self, picture: Option<Arc<Picture>>) {
        let layers = {
            let mut c = lock(&self.core);
            c.last = picture.clone();
            c.layers.clone()
        };
        for l in layers {
            playerlayer::show(l, picture.clone());
        }
    }

    fn advance(&self, player: &Strong, p: &mut Playing) {
        if p.ended {
            if lock(&self.core).rate == 0.0 {
                self.set_time_status(player, PAUSED);
            }
            return;
        }
        let primed = p.feed(self.sound.id());
        let now = self.clock.now().seconds();
        if let Some(picture) = p.due(now) {
            self.show(Some(picture));
        }
        let (wanted, rate) = {
            // Decided and applied under one lock, so a pause is never undone.
            let c = lock(&self.core);
            let wanted = c.rate as f64;
            let rate = if primed || self.clock.rate() != 0.0 { wanted } else { 0.0 };
            if self.clock.rate() != rate {
                self.clock.set_rate(rate);
            }
            (wanted, rate)
        };
        self.set_time_status(player, if wanted == 0.0 { PAUSED } else if rate == 0.0 { WAITING } else { PLAYING });
        if rate > 0.0 && p.at_end(now) {
            p.ended = true;
            self.finished(player, p);
        }
    }

    fn set_time_status(&self, player: &Strong, status: i64) {
        // Told once per change, in order.
        if std::mem::replace(&mut *lock(&TOLD.of(player.id())), status) == status {
            return;
        }
        let player = player.clone();
        on_main(move || {
            let p = PLAYERS.of(player.id());
            change(player.id(), "timeControlStatus", || lock(&p.core).time_status = status);
        });
    }

    fn finished(&self, player: &Strong, p: &Playing) {
        let item = p.item.clone();
        on_main(move || notify("AVPlayerItemDidPlayToEndTimeNotification", item.id(), 0));
        let (at_end, looper) = {
            let c = lock(&self.core);
            (c.at_end, c.looper.load())
        };
        if let Some(next) = next_loop(looper.id()) {
            lock(&self.core).waiting.push_back(next);
        }
        match at_end {
            ADVANCE => next_item(player.id()),
            PAUSE => {
                self.clock.set_rate(0.0);
                set_rate_of(player.clone(), 0.0);
            }
            // The clock runs on past the end.
            _ => {}
        }
    }
}
/// The time control status last reported by the playback thread.
static TOLD: States<Mutex<i64>> = States::new();

/// Changes the rate and tells observers, on the main queue.
fn set_rate_of(player: Strong, rate: f32) {
    let p = PLAYERS.of(player.id());
    lock(&p.core).rate = rate;
    on_main(move || change(player.id(), "rate", || {}));
}

fn make_current(this: u64, item: u64) {
    let p = PLAYERS.of(this);
    if item != 0 {
        lock(&ITEMS.of(item)).player = Weak::new(this);
    }
    let old = {
        let mut c = lock(&p.core);
        c.turn += 1;
        std::mem::replace(&mut c.item, Strong::retain(item))
    };
    drop(old);
    let start = !std::mem::replace(&mut lock(&p.core).running, true);
    p.wake.notify_all();
    if start {
        let me = Weak::new(this);
        std::thread::Builder::new()
            .name("av-player".into())
            .spawn(move || {
                attach_thread();
                p.run(me);
            })
            .ok();
    }
}
/// Plays the next waiting item, or nothing.
fn next_item(player: u64) {
    let next = lock(&PLAYERS.of(player).core).waiting.pop_front().unwrap_or_default();
    let player = Strong::retain(player);
    if next.id() == 0 {
        set_rate_of(player.clone(), 0.0);
    }
    make_current(player.id(), next.id());
    on_main(move || change(player.id(), "currentItem", || {}));
}

// --- AVPlayer ---

extern "C" fn init_item(this: u64, _s: u64, item: u64) -> u64 {
    if item != 0 {
        make_current(this, item);
    }
    this
}
extern "C" fn init_url(this: u64, s: u64, url: u64) -> u64 {
    init_item(this, s, send(class("AVPlayerItem"), "playerItemWithURL:", &[url]))
}
extern "C" fn make_item(cls: u64, s: u64, item: u64) -> u64 {
    autorelease(init_item(send(alloc(cls), "init", &[]), s, item))
}
extern "C" fn make_url(cls: u64, s: u64, url: u64) -> u64 {
    autorelease(init_url(send(alloc(cls), "init", &[]), s, url))
}
extern "C" fn current_item(this: u64, _s: u64) -> u64 {
    current(this)
}
extern "C" fn replace_item(this: u64, _s: u64, item: u64) {
    if current(this) != item {
        change(this, "currentItem", || make_current(this, item));
    }
}
extern "C" fn rate(this: u64, _s: u64) -> f32 {
    lock(&PLAYERS.of(this).core).rate
}
fn play_at(this: u64, rate: f32) {
    if rate < 0.0 {
        return trace(|| "player: playing backwards is not supported".into());
    }
    let p = PLAYERS.of(this);
    change(this, "rate", || {
        let mut c = lock(&p.core);
        c.rate = rate;
        if rate == 0.0 {
            // Pausing takes effect before the call returns.
            p.clock.set_rate(0.0);
        }
    });
    p.wake.notify_all();
}
extern "C" fn set_rate(this: u64, _s: u64, v: usize) {
    play_at(this, msg_f32(0, v));
}
extern "C" fn play(this: u64, _s: u64) {
    play_at(this, 1.0);
}
extern "C" fn pause(this: u64, _s: u64) {
    play_at(this, 0.0);
}
extern "C" fn status(this: u64, _s: u64) -> i64 {
    lock(&PLAYERS.of(this).core).status
}
/// A player itself does not fail; its items do.
extern "C" fn no_error(_this: u64, _s: u64) -> u64 {
    0
}
extern "C" fn time_control(this: u64, _s: u64) -> i64 {
    lock(&PLAYERS.of(this).core).time_status
}
extern "C" fn waiting_reason(this: u64, _s: u64) -> u64 {
    let p = PLAYERS.of(this);
    let c = lock(&p.core);
    match (c.rate > 0.0, c.item.id() == 0, c.time_status == PLAYING) {
        (true, true, _) => ns("AVPlayerWaitingWithNoItemToPlayReason"),
        (true, false, false) => ns("AVPlayerWaitingToMinimizeStallsReason"),
        _ => 0,
    }
}
extern "C" fn at_end(this: u64, _s: u64) -> i64 {
    lock(&PLAYERS.of(this).core).at_end
}
extern "C" fn set_at_end(this: u64, _s: u64, v: i64) {
    lock(&PLAYERS.of(this).core).at_end = v;
}
extern "C" fn minimizes_stalling(this: u64, _s: u64) -> u64 {
    lock(&PLAYERS.of(this).core).minimize_stalling as u64
}
/// Local files start at once either way.
extern "C" fn set_minimizes_stalling(this: u64, _s: u64, v: u64) {
    lock(&PLAYERS.of(this).core).minimize_stalling = v & 0xff != 0;
}
extern "C" fn remove_observer(this: u64, _s: u64, token: u64) {
    send(PLAYERS.of(this).sync.id(), "removeTimeObserver:", &[token]);
}
extern "C" fn add_boundary(this: u64, _s: u64, times: u64, queue: u64, block: u64) -> u64 {
    send(PLAYERS.of(this).sync.id(), "addBoundaryTimeObserverForTimes:queue:usingBlock:", &[times, main_if_none(queue), block])
}
fn main_if_none(queue: u64) -> u64 {
    if queue == 0 { obuntu_abi_darwin::sync::dispatch_get_main_queue() as u64 } else { queue }
}
/// Properties of the sound renderer that players have too.
macro_rules! sound {
    ($get:ident, $set:ident, $getter:literal, $setter:literal) => {
        extern "C" fn $get(this: u64, _s: u64) -> u64 {
            send(PLAYERS.of(this).sound.id(), $getter, &[])
        }
        extern "C" fn $set(this: u64, _s: u64, v: u64) {
            send(PLAYERS.of(this).sound.id(), $setter, &[v]);
        }
    };
}
sound!(muted, set_muted, "isMuted", "setMuted:");
sound!(device, set_device, "audioOutputDeviceUniqueID", "setAudioOutputDeviceUniqueID:");
extern "C" fn volume(this: u64, _s: u64) -> f32 {
    audio::volume(PLAYERS.of(this).sound.id())
}
extern "C" fn set_volume(this: u64, _s: u64, v: usize) {
    audio::set_volume(PLAYERS.of(this).sound.id(), msg_f32(0, v));
}

obuntu_bridge_audio::by_value! { @method
    obuntu_av_player_time: big |a, this| {
        a.ret_val(now(this));
    }
    obuntu_av_player_seek: |a, this| {
        let t = a.val::<CMTime>();
        seek(this, t, 0);
    }
    obuntu_av_player_seek_handler: |a, this| {
        let (t, handler) = (a.val::<CMTime>(), a.int());
        seek(this, t, handler);
    }
    obuntu_av_player_seek_tolerance: |a, this| {
        // Seeks are always exact.
        let t = a.val::<CMTime>();
        seek(this, t, 0);
    }
    obuntu_av_player_seek_tolerance_handler: |a, this| {
        let (t, _before, _after, handler) = (a.val::<CMTime>(), a.val::<CMTime>(), a.val::<CMTime>(), a.int());
        seek(this, t, handler);
    }
    obuntu_av_player_add_periodic: |a, this| {
        let (interval, queue, block) = (a.val::<CMTime>(), a.int(), a.int());
        let sync = PLAYERS.of(this).sync.id();
        a.ret_int(observe(sync, Some(interval.seconds().max(0.001)), Vec::new(), main_if_none(queue), block));
    }
    obuntu_av_looper_make: |a, cls| {
        let (player, template, range) = (a.int(), a.int(), a.val::<CMTimeRange>());
        a.ret_int(autorelease(start_looping(alloc(cls), player, template, Some(range))));
    }
    obuntu_av_looper_init: |a, this| {
        let (player, template, range) = (a.int(), a.int(), a.val::<CMTimeRange>());
        a.ret_int(start_looping(this, player, template, Some(range)));
    }
}

/// Connects a layer to the player whose pictures it shows; it starts with the current one.
pub fn attach(player: u64, layer: u64) {
    let p = PLAYERS.of(player);
    let last = {
        let mut c = lock(&p.core);
        c.layers.push(layer);
        c.last.clone()
    };
    if last.is_some() {
        playerlayer::show(layer, last);
    }
}
pub fn detach(player: u64, layer: u64) {
    if let Some(p) = PLAYERS.get(player) {
        lock(&p.core).layers.retain(|l| *l != layer);
    }
}

// --- AVQueuePlayer ---

extern "C" fn queue_init(this: u64, _s: u64) -> u64 {
    lock(&PLAYERS.of(this).core).at_end = ADVANCE;
    this
}
extern "C" fn queue_init_items(this: u64, s: u64, items: u64) -> u64 {
    queue_init(this, s);
    for i in array_items(items) {
        insert_item(this, s, i, 0);
    }
    this
}
extern "C" fn queue_make_items(cls: u64, s: u64, items: u64) -> u64 {
    autorelease(queue_init_items(alloc(cls), s, items))
}
fn all_items(this: u64) -> Vec<Strong> {
    let p = PLAYERS.of(this);
    let c = lock(&p.core);
    [&c.item].into_iter().filter(|i| i.id() != 0).chain(&c.waiting).cloned().collect()
}
extern "C" fn queue_items(this: u64, _s: u64) -> u64 {
    array_of(&all_items(this))
}
extern "C" fn can_insert(this: u64, _s: u64, item: u64, after: u64) -> u64 {
    let all = all_items(this);
    let has = |i: u64| all.iter().any(|x| x.id() == i);
    (item != 0 && !has(item) && (after == 0 || has(after))) as u64
}
extern "C" fn insert_item(this: u64, s: u64, item: u64, after: u64) {
    if can_insert(this, s, item, after) == 0 {
        return;
    }
    let p = PLAYERS.of(this);
    if current(this) == 0 {
        return change(this, "currentItem", || make_current(this, item));
    }
    let mut c = lock(&p.core);
    let at = if after == c.item.id() { 0 } else { c.waiting.iter().position(|i| i.id() == after).map_or(c.waiting.len(), |i| i + 1) };
    c.waiting.insert(at, Strong::retain(item));
}
extern "C" fn remove_item(this: u64, s: u64, item: u64) {
    if current(this) == item {
        return next(this, s);
    }
    let p = PLAYERS.of(this);
    let mut c = lock(&p.core);
    let gone = c.waiting.iter().position(|i| i.id() == item).and_then(|i| c.waiting.remove(i));
    drop(c);
    drop(gone);
}
extern "C" fn remove_all(this: u64, _s: u64) {
    let gone = std::mem::take(&mut lock(&PLAYERS.of(this).core).waiting);
    drop(gone);
    replace_item(this, 0, 0);
}
extern "C" fn next(this: u64, _s: u64) {
    next_item(this);
}

// --- AVPlayerLooper ---

#[derive(Default)]
struct Looper {
    player: Weak,
    template: Strong,
    range: Option<CMTimeRange>,
    count: i64,
    stopped: bool,
}
static LOOPERS: States<Mutex<Looper>> = States::new();

fn start_looping(this: u64, player: u64, template: u64, range: Option<CMTimeRange>) -> u64 {
    // An invalid range stands for the whole item.
    let range = range.filter(|r| r.start.is_numeric() && r.duration.is_numeric() && r.duration.value > 0);
    *lock(&LOOPERS.of(this)) = Looper { player: Weak::new(player), template: Strong::retain(template), range, count: 0, stopped: false };
    lock(&PLAYERS.of(player).core).looper = Weak::new(this);
    let first = one_loop(&lock(&LOOPERS.of(this)));
    insert_item(player, 0, first.id(), 0);
    this
}
fn one_loop(l: &Looper) -> Strong {
    let copy = item::copy(l.template.id());
    if let Some(r) = l.range {
        let i = ITEMS.of(copy.id());
        let mut i = lock(&i);
        i.start = Some(r.start);
        i.end = Some(time::CMTimeRangeGetEnd(r));
    }
    copy
}
/// The item for another round, while looping is on.
fn next_loop(looper: u64) -> Option<Strong> {
    let l = LOOPERS.get(looper)?;
    let mut l = lock(&l);
    if l.stopped {
        return None;
    }
    l.count += 1;
    Some(one_loop(&l))
}
extern "C" fn looper_make(cls: u64, _s: u64, player: u64, template: u64) -> u64 {
    autorelease(start_looping(alloc(cls), player, template, None))
}
extern "C" fn looper_init(this: u64, _s: u64, player: u64, template: u64) -> u64 {
    start_looping(this, player, template, None)
}
extern "C" fn looper_stop(this: u64, _s: u64) {
    lock(&LOOPERS.of(this)).stopped = true;
}
extern "C" fn looper_count(this: u64, _s: u64) -> i64 {
    lock(&LOOPERS.of(this)).count
}
extern "C" fn looper_status(this: u64, _s: u64) -> i64 {
    const READY: i64 = 1;
    const CANCELLED: i64 = 3;
    if lock(&LOOPERS.of(this)).stopped { CANCELLED } else { READY }
}
extern "C" fn looper_items(this: u64, _s: u64) -> u64 {
    let player = lock(&LOOPERS.of(this)).player.load();
    if player.id() == 0 { array(&[]) } else { queue_items(player.id(), 0) }
}

pub fn register() {
    on_dealloc(|this| {
        if let Some(p) = PLAYERS.get(this) {
            lock(&p.core).stopped = true;
            p.clock.set_rate(0.0);
            p.wake.notify_all();
        }
    });
    crate::forget_on_dealloc!(PLAYERS, TOLD, LOOPERS);
    let entry = |addr: usize| addr as Imp;
    define(
        "AVPlayer",
        "NSObject",
        &[("playerWithURL:", make_url as Imp), ("playerWithPlayerItem:", make_item as Imp)],
        &[
            ("initWithURL:", init_url as Imp),
            ("initWithPlayerItem:", init_item as Imp),
            ("currentItem", current_item as Imp),
            ("replaceCurrentItemWithPlayerItem:", replace_item as Imp),
            ("play", play as Imp),
            ("pause", pause as Imp),
            ("rate", rate as Imp),
            ("setRate:", set_rate as Imp),
            ("playImmediatelyAtRate:", set_rate as Imp),
            ("status", status as Imp),
            ("error", no_error as Imp),
            ("timeControlStatus", time_control as Imp),
            ("reasonForWaitingToPlay", waiting_reason as Imp),
            ("actionAtItemEnd", at_end as Imp),
            ("setActionAtItemEnd:", set_at_end as Imp),
            ("automaticallyWaitsToMinimizeStalling", minimizes_stalling as Imp),
            ("setAutomaticallyWaitsToMinimizeStalling:", set_minimizes_stalling as Imp),
            ("volume", volume as Imp),
            ("setVolume:", set_volume as Imp),
            ("isMuted", muted as Imp),
            ("setMuted:", set_muted as Imp),
            ("audioOutputDeviceUniqueID", device as Imp),
            ("setAudioOutputDeviceUniqueID:", set_device as Imp),
            ("currentTime", entry(swift_entry_addr!(obuntu_av_player_time))),
            ("seekToTime:", entry(swift_entry_addr!(obuntu_av_player_seek))),
            ("seekToTime:completionHandler:", entry(swift_entry_addr!(obuntu_av_player_seek_handler))),
            ("seekToTime:toleranceBefore:toleranceAfter:", entry(swift_entry_addr!(obuntu_av_player_seek_tolerance))),
            ("seekToTime:toleranceBefore:toleranceAfter:completionHandler:", entry(swift_entry_addr!(obuntu_av_player_seek_tolerance_handler))),
            ("addPeriodicTimeObserverForInterval:queue:usingBlock:", entry(swift_entry_addr!(obuntu_av_player_add_periodic))),
            ("addBoundaryTimeObserverForTimes:queue:usingBlock:", add_boundary as Imp),
            ("removeTimeObserver:", remove_observer as Imp),
        ],
    );
    define(
        "AVQueuePlayer",
        "AVPlayer",
        &[("queuePlayerWithItems:", queue_make_items as Imp)],
        &[
            ("init", queue_init as Imp),
            ("initWithItems:", queue_init_items as Imp),
            ("items", queue_items as Imp),
            ("canInsertItem:afterItem:", can_insert as Imp),
            ("insertItem:afterItem:", insert_item as Imp),
            ("removeItem:", remove_item as Imp),
            ("removeAllItems", remove_all as Imp),
            ("advanceToNextItem", next as Imp),
        ],
    );
    define(
        "AVPlayerLooper",
        "NSObject",
        &[("playerLooperWithPlayer:templateItem:", looper_make as Imp), ("playerLooperWithPlayer:templateItem:timeRange:", entry(swift_entry_addr!(obuntu_av_looper_make)))],
        &[
            ("initWithPlayer:templateItem:", looper_init as Imp),
            ("initWithPlayer:templateItem:timeRange:", entry(swift_entry_addr!(obuntu_av_looper_init))),
            ("disableLooping", looper_stop as Imp),
            ("loopCount", looper_count as Imp),
            ("status", looper_status as Imp),
            ("loopingPlayerItems", looper_items as Imp),
        ],
    );
}
