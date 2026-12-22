//! MediaPlayer: MPNowPlayingInfoCenter, MPRemoteCommandCenter, MPMediaItemArtwork, and remote
//! command/event classes, published on the session D-Bus as an MPRIS2 player (`org.mpris.MediaPlayer2`).

#![allow(non_snake_case, dead_code, clippy::missing_safety_doc)]

pub mod dbus;
pub mod mpris;

use crate::frameworks::audio::consts;
use crate::frameworks::avfoundation::util::*;
use crate::frameworks::corefoundation::cf::{bridge, CFTypeRef};
use crate::frameworks::coregraphics::cg::geom::{CGPoint, CGRect, CGSize};
use crate::frameworks::objc;
use dbus::V;
use mpris::{Cmd, Server, State};
use std::sync::{Arc, Mutex, Once};

// MPNowPlayingPlaybackState
pub const PLAYBACK_UNKNOWN: u64 = 0;
pub const PLAYBACK_PLAYING: u64 = 1;
pub const PLAYBACK_PAUSED: u64 = 2;
pub const PLAYBACK_STOPPED: u64 = 3;
pub const PLAYBACK_INTERRUPTED: u64 = 4;

// MPRepeatType / MPShuffleType
pub const REPEAT_OFF: i64 = 1;
pub const REPEAT_ONE: i64 = 2;
pub const REPEAT_ALL: i64 = 3;
pub const SHUFFLE_OFF: i64 = 1;
pub const SHUFFLE_ITEMS: i64 = 2;
pub const SHUFFLE_COLLECTIONS: i64 = 3;

struct Bridge {
    server: Option<Server>,
    shadow: State,
    custom_bus: Option<(String, String)>, // (bus_address, bus_name) for isolated tests
    info_dict: u64,
    playback_state: u64,
    track_seq: u64,
    last_track_key: (String, String, String),
}

impl Bridge {
    fn new() -> Self {
        let id = app_identity();
        let mut shadow = State::new(&id);
        shadow.desktop_entry = bridge::bundle_identifier_string();
        Bridge {
            server: None,
            shadow,
            custom_bus: None,
            info_dict: 0,
            playback_state: PLAYBACK_UNKNOWN,
            track_seq: 0,
            last_track_key: (String::new(), String::new(), String::new()),
        }
    }
}

static BRIDGE: Mutex<Option<Bridge>> = Mutex::new(None);

fn app_identity() -> String {
    bridge::bundle_identifier_string()
        .and_then(|b| b.rsplit('.').next().map(|s| s.to_string()))
        .filter(|s| !s.is_empty())
        .or_else(|| {
            std::env::args()
                .next()
                .and_then(|a| std::path::Path::new(&a).file_stem().map(|f| f.to_string_lossy().into_owned()))
        })
        .unwrap_or_else(|| "ObuntuMacApp".into())
}

fn bus_slug() -> String {
    let raw = bridge::bundle_identifier_string().unwrap_or_else(app_identity);
    let s: String = raw
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { '_' })
        .collect();
    let trimmed = s.trim_matches('_');
    if trimmed.is_empty() { "obuntu_mac".into() } else { trimmed.to_string() }
}

fn ensure_server_locked(b: &mut Bridge) {
    if b.server.is_some() {
        return;
    }
    // Never touch the user's real session bus during off-screen tests unless an explicit private
    // bus address was configured via `connect_for_test` or `OBUNTU_MAC_MPRIS_BUS`.
    let env_bus = std::env::var("OBUNTU_MAC_MPRIS_BUS").ok().filter(|s| !s.is_empty());
    let offscreen = std::env::var_os("OBUNTU_MAC_OFFSCREEN").is_some();
    let (addr_opt, primary_name) = if let Some((addr, name)) = &b.custom_bus {
        (Some(addr.clone()), name.clone())
    } else if let Some(addr) = env_bus {
        (Some(addr), format!("org.mpris.MediaPlayer2.{}", bus_slug()))
    } else if offscreen {
        return;
    } else {
        (None, format!("org.mpris.MediaPlayer2.{}", bus_slug()))
    };

    let st = b.shadow.clone();
    let cb: Arc<dyn Fn(Cmd) + Send + Sync> = Arc::new(dispatch_mpris_cmd);
    let started = Server::start(addr_opt.as_deref(), &primary_name, st.clone(), cb.clone()).or_else(|_| {
        let fallback = format!("{primary_name}.instance{}", std::process::id());
        Server::start(addr_opt.as_deref(), &fallback, st, cb)
    });
    if let Ok(srv) = started {
        b.server = Some(srv);
    }
}

fn update_mpris(f: impl FnOnce(&mut State)) {
    let mut guard = lock(&BRIDGE);
    let b = guard.get_or_insert_with(Bridge::new);
    f(&mut b.shadow);
    ensure_server_locked(b);
    if let Some(srv) = &b.server {
        let snap = b.shadow.clone();
        srv.update(|s| *s = snap);
    }
}

/// Point MediaPlayer at an isolated private D-Bus daemon (for unit tests).
pub fn connect_for_test(address: Option<&str>, bus_name: &str) {
    let mut guard = lock(&BRIDGE);
    let b = guard.get_or_insert_with(Bridge::new);
    b.server = None;
    b.custom_bus = address.map(|a| (a.to_string(), bus_name.to_string()));
    if address.is_some() {
        ensure_server_locked(b);
    }
}

// ------------------------------------------------------------------ MPMediaItemArtwork

struct ArtworkState {
    bounds: CGSize,
    image: u64,
    handler: u64,
}
impl Default for ArtworkState {
    fn default() -> Self {
        ArtworkState { bounds: CGSize { width: 512.0, height: 512.0 }, image: 0, handler: 0 }
    }
}
static ARTWORKS: States<ArtworkState> = States::new();

unsafe extern "C" fn art_init_handler(this: u64, _s: u64, size: CGSize, handler: u64) -> u64 {
    let st = ARTWORKS.of(this);
    let mut g = lock(&st);
    g.bounds = if size.width > 0.0 && size.height > 0.0 { size } else { CGSize { width: 512.0, height: 512.0 } };
    g.handler = if handler != 0 { copy_block(handler) } else { 0 };
    this
}
unsafe extern "C" fn art_init_image(this: u64, _s: u64, img: u64) -> u64 {
    retain(img);
    let sz = if img != 0 && responds(img, "size") {
        let sel = objc::selector("size");
        let imp = objc::find_method_imp(img, sel);
        if imp != 0 {
            let f: extern "C" fn(u64, u64) -> CGSize = std::mem::transmute(imp);
            f(img, sel)
        } else {
            CGSize { width: 512.0, height: 512.0 }
        }
    } else {
        CGSize { width: 512.0, height: 512.0 }
    };
    let st = ARTWORKS.of(this);
    let mut g = lock(&st);
    g.bounds = if sz.width > 0.0 && sz.height > 0.0 { sz } else { CGSize { width: 512.0, height: 512.0 } };
    g.image = img;
    this
}
unsafe extern "C" fn art_bounds(this: u64, _s: u64) -> CGRect {
    let sz = lock(&ARTWORKS.of(this)).bounds;
    CGRect { origin: CGPoint { x: 0.0, y: 0.0 }, size: sz }
}
unsafe extern "C" fn art_image_size(this: u64, _s: u64, size: CGSize) -> u64 {
    let (img, handler, bounds) = {
        let st = ARTWORKS.of(this);
        let g = lock(&st);
        (g.image, g.handler, g.bounds)
    };
    if img != 0 {
        return img;
    }
    if handler != 0 {
        let fp = ((handler as *const u8).add(16) as *const u64).read_unaligned();
        if fp != 0 {
            let ask = if size.width > 0.0 && size.height > 0.0 { size } else { bounds };
            let f: extern "C" fn(u64, CGSize) -> u64 = std::mem::transmute(fp);
            return f(handler, ask);
        }
    }
    0
}

fn export_artwork_url(art: u64) -> Option<String> {
    if art == 0 || ARTWORKS.peek(art).is_none() {
        return None;
    }
    let bounds = lock(&ARTWORKS.of(art)).bounds;
    let img = unsafe { art_image_size(art, 0, bounds) };
    if img == 0 {
        return None;
    }
    let mut png_data = 0u64;
    if responds(img, "TIFFRepresentation") {
        let tiff = send(img, "TIFFRepresentation", &[]);
        if tiff != 0 && cls("NSBitmapImageRep") != 0 {
            let rep = send(cls("NSBitmapImageRep"), "imageRepWithData:", &[tiff]);
            if rep != 0 {
                png_data = send(rep, "representationUsingType:properties:", &[4, 0]);
            }
        }
    }
    let bytes = if png_data != 0 { bridge::data_bytes(png_data as CFTypeRef) } else { None }?;
    if bytes.is_empty() {
        return None;
    }
    let dir = std::env::var("TMPDIR")
        .or_else(|_| std::env::var("XDG_RUNTIME_DIR"))
        .unwrap_or_else(|_| "/tmp".into());
    let path = format!("{dir}/obuntu-mpris-art-{}.png", std::process::id());
    std::fs::write(&path, &bytes).ok()?;
    Some(format!("file://{path}"))
}

// ------------------------------------------------------------------ MPNowPlayingInfoCenter

unsafe extern "C" fn np_default(c: u64, _s: u64) -> u64 {
    static OBJ: Mutex<u64> = Mutex::new(0);
    let mut g = lock(&OBJ);
    if *g == 0 {
        *g = send(c, "new", &[]);
    }
    *g
}
unsafe extern "C" fn np_info(_this: u64, _s: u64) -> u64 {
    lock(&BRIDGE).as_ref().map(|b| b.info_dict).unwrap_or(0)
}
unsafe extern "C" fn np_state(_this: u64, _s: u64) -> u64 {
    lock(&BRIDGE).as_ref().map(|b| b.playback_state).unwrap_or(PLAYBACK_UNKNOWN)
}

fn str_from_any(d: u64, keys: &[&str]) -> Option<String> {
    for k in keys {
        let v = dict_get(d, k);
        if v != 0 {
            let s = text(v);
            if !s.is_empty() {
                return Some(s);
            }
        }
    }
    None
}
fn f64_from_any(d: u64, keys: &[&str]) -> Option<f64> {
    for k in keys {
        let v = dict_get(d, k);
        if v != 0 {
            if let Some(n) = bridge::num_as_f64(v as CFTypeRef) {
                return Some(n);
            }
        }
    }
    None
}
fn i64_from_any(d: u64, keys: &[&str]) -> Option<i64> {
    for k in keys {
        let v = dict_get(d, k);
        if v != 0 {
            if let Some(n) = bridge::num_as_i64(v as CFTypeRef) {
                return Some(n);
            }
        }
    }
    None
}

unsafe extern "C" fn np_set_info(_this: u64, _s: u64, dict: u64) {
    let copy = if dict != 0 { send(dict, "copy", &[]) } else { 0 };
    if copy == 0 {
        let explicit_state = {
            let mut guard = lock(&BRIDGE);
            let b = guard.get_or_insert_with(Bridge::new);
            release(b.info_dict);
            b.info_dict = 0;
            b.playback_state
        };
        update_mpris(|s| {
            s.metadata = vec![("mpris:trackid".into(), V::Obj("/org/mpris/MediaPlayer2/TrackList/NoTrack".into()))];
            s.position_us = 0;
            s.anchor = std::time::Instant::now();
            if explicit_state == PLAYBACK_UNKNOWN {
                s.status = "Stopped".into();
            }
        });
        return;
    }

    let title = str_from_any(copy, &["title", "MPMediaItemPropertyTitle"]);
    let artist = str_from_any(copy, &["artist", "MPMediaItemPropertyArtist"]);
    let album = str_from_any(copy, &["albumTitle", "MPMediaItemPropertyAlbumTitle"]);
    let album_artist = str_from_any(copy, &["albumArtist", "MPMediaItemPropertyAlbumArtist"]);
    let genre = str_from_any(copy, &["genre", "MPMediaItemPropertyGenre"]);
    let composer = str_from_any(copy, &["composer", "MPMediaItemPropertyComposer"]);
    let lyrics = str_from_any(copy, &["lyrics", "MPMediaItemPropertyLyrics"]);
    let duration = f64_from_any(copy, &["playbackDuration", "MPMediaItemPropertyPlaybackDuration"]);
    let elapsed = f64_from_any(copy, &["MPNowPlayingInfoPropertyElapsedPlaybackTime"]);
    let rate = f64_from_any(copy, &["MPNowPlayingInfoPropertyPlaybackRate"]);
    let track_no = i64_from_any(copy, &["albumTrackNumber", "MPMediaItemPropertyAlbumTrackNumber"]);
    let disc_no = i64_from_any(copy, &["discNumber", "MPMediaItemPropertyDiscNumber"]);
    let ext_id = str_from_any(copy, &["MPNowPlayingInfoPropertyExternalContentIdentifier", "persistentID", "MPMediaItemPropertyPersistentID"]);
    let art_obj = {
        let a = dict_get(copy, "artwork");
        if a != 0 { a } else { dict_get(copy, "MPMediaItemPropertyArtwork") }
    };
    let art_url = export_artwork_url(art_obj);
    let url_obj = {
        let u = dict_get(copy, "assetURL");
        if u != 0 { u } else { dict_get(copy, "MPNowPlayingInfoPropertyAssetURL") }
    };
    let asset_url = if url_obj != 0 {
        let s = if responds(url_obj, "absoluteString") { text(send(url_obj, "absoluteString", &[])) } else { text(url_obj) };
        if s.is_empty() { None } else { Some(s) }
    } else {
        None
    };

    let (track_path, explicit_state) = {
        let mut guard = lock(&BRIDGE);
        let b = guard.get_or_insert_with(Bridge::new);
        release(b.info_dict);
        b.info_dict = copy;
        let key = (title.clone().unwrap_or_default(), artist.clone().unwrap_or_default(), album.clone().unwrap_or_default());
        if b.track_seq == 0 || key != b.last_track_key {
            b.track_seq += 1;
            b.last_track_key = key;
        }
        let slug: String = ext_id
            .map(|id| id.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '_').collect::<String>())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| b.track_seq.to_string());
        (format!("/org/obuntu/mac/track/{slug}"), b.playback_state)
    };

    let mut md = vec![("mpris:trackid".into(), V::Obj(track_path))];
    if let Some(d) = duration {
        if d.is_finite() && d >= 0.0 {
            md.push(("mpris:length".into(), V::I64((d * 1_000_000.0).round() as i64)));
        }
    }
    if let Some(u) = art_url {
        md.push(("mpris:artUrl".into(), V::Str(u)));
    }
    if let Some(t) = title {
        md.push(("xesam:title".into(), V::Str(t)));
    }
    if let Some(a) = artist {
        md.push(("xesam:artist".into(), V::StrArray(vec![a])));
    }
    if let Some(al) = album {
        md.push(("xesam:album".into(), V::Str(al)));
    }
    if let Some(aa) = album_artist {
        md.push(("xesam:albumArtist".into(), V::StrArray(vec![aa])));
    }
    if let Some(g) = genre {
        md.push(("xesam:genre".into(), V::StrArray(vec![g])));
    }
    if let Some(c) = composer {
        md.push(("xesam:composer".into(), V::StrArray(vec![c])));
    }
    if let Some(l) = lyrics {
        md.push(("xesam:asText".into(), V::Str(l)));
    }
    if let Some(tn) = track_no {
        md.push(("xesam:trackNumber".into(), V::I32(tn as i32)));
    }
    if let Some(dn) = disc_no {
        md.push(("xesam:discNumber".into(), V::I32(dn as i32)));
    }
    if let Some(u) = asset_url {
        md.push(("xesam:url".into(), V::Str(u)));
    }

    update_mpris(|s| {
        s.metadata = md;
        if let Some(el) = elapsed {
            if el.is_finite() {
                s.position_us = (el.max(0.0) * 1_000_000.0).round() as i64;
                s.anchor = std::time::Instant::now();
            }
        }
        if let Some(r) = rate {
            if r.is_finite() && r > 0.0 {
                s.rate = r;
            }
            if explicit_state == PLAYBACK_UNKNOWN {
                s.status = if r > 0.0 { "Playing".into() } else { "Paused".into() };
            }
        }
    });
}

unsafe extern "C" fn np_set_state(_this: u64, _s: u64, st: u64) {
    {
        let mut guard = lock(&BRIDGE);
        guard.get_or_insert_with(Bridge::new).playback_state = st;
    }
    update_mpris(|s| {
        let cur_pos = s.position_now();
        s.anchor = std::time::Instant::now();
        match st {
            PLAYBACK_PLAYING => {
                s.position_us = cur_pos;
                s.status = "Playing".into();
            }
            PLAYBACK_PAUSED | PLAYBACK_INTERRUPTED => {
                s.position_us = cur_pos;
                s.status = "Paused".into();
            }
            PLAYBACK_STOPPED => {
                s.position_us = 0;
                s.status = "Stopped".into();
            }
            _ => {}
        }
    });
}

// ------------------------------------------------------------------ MPRemoteCommand & MPRemoteCommandCenter

#[derive(Clone, Copy, PartialEq, Eq)]
enum CmdSlot {
    Play,
    Pause,
    Stop,
    TogglePlayPause,
    EnableLang,
    DisableLang,
    NextTrack,
    PrevTrack,
    ChangeRate,
    ChangeRepeat,
    ChangeShuffle,
    SeekForward,
    SeekBackward,
    SkipForward,
    SkipBackward,
    ChangePosition,
    Rating,
    Like,
    Dislike,
    Bookmark,
}

struct CmdState {
    slot: Option<CmdSlot>,
    enabled: bool,
    targets: Vec<(u64, u64)>, // (target, action_sel)
    blocks: Vec<(u64, u64)>,  // (token_obj, block_ptr)
    intervals: u64,
    rates: u64,
    repeat_type: i64,
    shuffle_type: i64,
    min_rating: f32,
    max_rating: f32,
    feedback_active: bool,
    title: String,
    short_title: String,
}
impl Default for CmdState {
    fn default() -> Self {
        CmdState {
            slot: None,
            enabled: true,
            targets: Vec::new(),
            blocks: Vec::new(),
            intervals: 0,
            rates: 0,
            repeat_type: REPEAT_OFF,
            shuffle_type: SHUFFLE_OFF,
            min_rating: 0.0,
            max_rating: 5.0,
            feedback_active: false,
            title: String::new(),
            short_title: String::new(),
        }
    }
}
static CMDS: States<CmdState> = States::new();

#[derive(Default)]
struct CenterCommands {
    play: u64,
    pause: u64,
    stop: u64,
    toggle: u64,
    enable_lang: u64,
    disable_lang: u64,
    next: u64,
    prev: u64,
    rate: u64,
    repeat: u64,
    shuffle: u64,
    seek_fwd: u64,
    seek_bwd: u64,
    skip_fwd: u64,
    skip_bwd: u64,
    position: u64,
    rating: u64,
    like: u64,
    dislike: u64,
    bookmark: u64,
}
static CENTER_CMDS: Mutex<CenterCommands> = Mutex::new(CenterCommands {
    play: 0,
    pause: 0,
    stop: 0,
    toggle: 0,
    enable_lang: 0,
    disable_lang: 0,
    next: 0,
    prev: 0,
    rate: 0,
    repeat: 0,
    shuffle: 0,
    seek_fwd: 0,
    seek_bwd: 0,
    skip_fwd: 0,
    skip_bwd: 0,
    position: 0,
    rating: 0,
    like: 0,
    dislike: 0,
    bookmark: 0,
});

fn make_cmd(class_name: &str, slot: CmdSlot) -> u64 {
    let o = send(cls(class_name), "new", &[]);
    let st = CMDS.of(o);
    let mut g = lock(&st);
    g.slot = Some(slot);
    g.enabled = true;
    o
}

fn ensure_commands() -> CenterCommands {
    let mut g = lock(&CENTER_CMDS);
    if g.play == 0 {
        g.play = make_cmd("MPRemoteCommand", CmdSlot::Play);
        g.pause = make_cmd("MPRemoteCommand", CmdSlot::Pause);
        g.stop = make_cmd("MPRemoteCommand", CmdSlot::Stop);
        g.toggle = make_cmd("MPRemoteCommand", CmdSlot::TogglePlayPause);
        g.enable_lang = make_cmd("MPRemoteCommand", CmdSlot::EnableLang);
        g.disable_lang = make_cmd("MPRemoteCommand", CmdSlot::DisableLang);
        g.next = make_cmd("MPRemoteCommand", CmdSlot::NextTrack);
        g.prev = make_cmd("MPRemoteCommand", CmdSlot::PrevTrack);
        g.rate = make_cmd("MPChangePlaybackRateCommand", CmdSlot::ChangeRate);
        g.repeat = make_cmd("MPChangeRepeatModeCommand", CmdSlot::ChangeRepeat);
        g.shuffle = make_cmd("MPChangeShuffleModeCommand", CmdSlot::ChangeShuffle);
        g.seek_fwd = make_cmd("MPRemoteCommand", CmdSlot::SeekForward);
        g.seek_bwd = make_cmd("MPRemoteCommand", CmdSlot::SeekBackward);
        g.skip_fwd = make_cmd("MPSkipIntervalCommand", CmdSlot::SkipForward);
        g.skip_bwd = make_cmd("MPSkipIntervalCommand", CmdSlot::SkipBackward);
        g.position = make_cmd("MPChangePlaybackPositionCommand", CmdSlot::ChangePosition);
        g.rating = make_cmd("MPRatingCommand", CmdSlot::Rating);
        g.like = make_cmd("MPFeedbackCommand", CmdSlot::Like);
        g.dislike = make_cmd("MPFeedbackCommand", CmdSlot::Dislike);
        g.bookmark = make_cmd("MPFeedbackCommand", CmdSlot::Bookmark);
    }
    CenterCommands { ..*g }
}

fn cmd_active(cmd: u64) -> bool {
    CMDS.peek(cmd)
        .map(|s| {
            let g = lock(&s);
            g.enabled && (!g.targets.is_empty() || !g.blocks.is_empty())
        })
        .unwrap_or(false)
}

fn sync_capabilities() {
    let c = ensure_commands();
    let can_play = cmd_active(c.play) || cmd_active(c.toggle);
    let can_pause = cmd_active(c.pause) || cmd_active(c.toggle);
    let can_next = cmd_active(c.next);
    let can_prev = cmd_active(c.prev);
    let can_seek = cmd_active(c.position) || cmd_active(c.skip_fwd) || cmd_active(c.skip_bwd) || cmd_active(c.seek_fwd) || cmd_active(c.seek_bwd);
    let can_loop = cmd_active(c.repeat);
    let can_shuf = cmd_active(c.shuffle);
    let can_stop = cmd_active(c.stop);
    let can_rate = cmd_active(c.rate);
    let can_control = can_play || can_pause || can_next || can_prev || can_seek || can_loop || can_shuf || can_stop || can_rate;
    let rep = lock(&CMDS.of(c.repeat)).repeat_type;
    let shuf = lock(&CMDS.of(c.shuffle)).shuffle_type;

    update_mpris(|s| {
        s.can_play = can_play;
        s.can_pause = can_pause;
        s.can_go_next = can_next;
        s.can_go_previous = can_prev;
        s.can_seek = can_seek;
        s.can_set_loop = can_loop;
        s.can_set_shuffle = can_shuf;
        s.can_control = can_control;
        s.can_raise = true;
        s.loop_status = match rep {
            REPEAT_ONE => "Track".into(),
            REPEAT_ALL => "Playlist".into(),
            _ => "None".into(),
        };
        s.shuffle = shuf != SHUFFLE_OFF && shuf != 0;
    });
}

// ---- Events
#[derive(Default)]
struct EventState {
    command: u64,
    timestamp: f64,
    position: f64,
    interval: f64,
    seek_type: u64,
    rating: f32,
    rate: f32,
    negative: bool,
    repeat_type: i64,
    shuffle_type: i64,
}
static EVENTS: States<EventState> = States::new();

fn new_event(class_name: &str, command: u64, fill: impl FnOnce(&mut EventState)) -> u64 {
    let ev = send(cls(class_name), "new", &[]);
    {
        let st = EVENTS.of(ev);
        let mut g = lock(&st);
        g.command = command;
        g.timestamp = crate::frameworks::mach::absolute_time() as f64 / 1e9;
        fill(&mut g);
    }
    ev
}

fn invoke_cmd(cmd_obj: u64, event: u64) -> bool {
    let Some(st) = CMDS.peek(cmd_obj) else { return false };
    let (enabled, targets, blocks) = {
        let g = lock(&st);
        (g.enabled, g.targets.clone(), g.blocks.clone())
    };
    if !enabled || (targets.is_empty() && blocks.is_empty()) {
        return false;
    }
    for (target, sel) in targets {
        let imp = objc::find_method_imp(target, sel);
        if imp != 0 {
            let sel_str = unsafe { std::ffi::CStr::from_ptr(sel as *const i8) }.to_string_lossy();
            if sel_str.contains(':') {
                let f: extern "C" fn(u64, u64, u64) -> i64 = unsafe { std::mem::transmute(imp) };
                f(target, sel, event);
            } else {
                let f: extern "C" fn(u64, u64) -> i64 = unsafe { std::mem::transmute(imp) };
                f(target, sel);
            }
        }
    }
    for (_, b) in blocks {
        call_block(b, &[event]);
    }
    true
}

fn dispatch_mpris_cmd(cmd: Cmd) {
    crate::frameworks::tsd::ensure();
    let c = ensure_commands();
    match cmd {
        Cmd::Play => {
            let target = if cmd_active(c.play) { c.play } else { c.toggle };
            let ev = new_event("MPRemoteCommandEvent", target, |_| {});
            invoke_cmd(target, ev);
            release(ev);
        }
        Cmd::Pause => {
            let target = if cmd_active(c.pause) { c.pause } else { c.toggle };
            let ev = new_event("MPRemoteCommandEvent", target, |_| {});
            invoke_cmd(target, ev);
            release(ev);
        }
        Cmd::PlayPause => {
            let target = if cmd_active(c.toggle) {
                c.toggle
            } else {
                let playing = lock(&BRIDGE).as_ref().map(|b| b.shadow.status == "Playing").unwrap_or(false);
                if playing && cmd_active(c.pause) { c.pause } else { c.play }
            };
            let ev = new_event("MPRemoteCommandEvent", target, |_| {});
            invoke_cmd(target, ev);
            release(ev);
        }
        Cmd::Stop => {
            let target = if cmd_active(c.stop) { c.stop } else { c.pause };
            let ev = new_event("MPRemoteCommandEvent", target, |_| {});
            invoke_cmd(target, ev);
            release(ev);
        }
        Cmd::Next => {
            let ev = new_event("MPRemoteCommandEvent", c.next, |_| {});
            invoke_cmd(c.next, ev);
            release(ev);
        }
        Cmd::Previous => {
            let ev = new_event("MPRemoteCommandEvent", c.prev, |_| {});
            invoke_cmd(c.prev, ev);
            release(ev);
        }
        Cmd::SetPosition(pos_us) => {
            let secs = (pos_us.max(0) as f64) / 1_000_000.0;
            let ev = new_event("MPChangePlaybackPositionCommandEvent", c.position, |e| e.position = secs);
            invoke_cmd(c.position, ev);
            release(ev);
        }
        Cmd::Seek(off_us) => {
            if cmd_active(c.position) {
                let cur_us = lock(&BRIDGE).as_ref().map(|b| b.shadow.position_now()).unwrap_or(0);
                let target_secs = ((cur_us + off_us).max(0) as f64) / 1_000_000.0;
                let ev = new_event("MPChangePlaybackPositionCommandEvent", c.position, |e| e.position = target_secs);
                invoke_cmd(c.position, ev);
                release(ev);
            } else if off_us >= 0 && cmd_active(c.skip_fwd) {
                let iv = off_us as f64 / 1_000_000.0;
                let ev = new_event("MPSkipIntervalCommandEvent", c.skip_fwd, |e| e.interval = iv);
                invoke_cmd(c.skip_fwd, ev);
                release(ev);
            } else if off_us < 0 && cmd_active(c.skip_bwd) {
                let iv = (-off_us) as f64 / 1_000_000.0;
                let ev = new_event("MPSkipIntervalCommandEvent", c.skip_bwd, |e| e.interval = iv);
                invoke_cmd(c.skip_bwd, ev);
                release(ev);
            }
        }
        Cmd::SetRate(r) => {
            let ev = new_event("MPChangePlaybackRateCommandEvent", c.rate, |e| e.rate = r as f32);
            invoke_cmd(c.rate, ev);
            release(ev);
        }
        Cmd::SetLoop(ls) => {
            let rt = match ls.as_str() {
                "Track" => REPEAT_ONE,
                "Playlist" => REPEAT_ALL,
                _ => REPEAT_OFF,
            };
            lock(&CMDS.of(c.repeat)).repeat_type = rt;
            let ev = new_event("MPChangeRepeatModeCommandEvent", c.repeat, |e| e.repeat_type = rt);
            invoke_cmd(c.repeat, ev);
            release(ev);
            sync_capabilities();
        }
        Cmd::SetShuffle(sh) => {
            let st = if sh { SHUFFLE_ITEMS } else { SHUFFLE_OFF };
            lock(&CMDS.of(c.shuffle)).shuffle_type = st;
            let ev = new_event("MPChangeShuffleModeCommandEvent", c.shuffle, |e| e.shuffle_type = st);
            invoke_cmd(c.shuffle, ev);
            release(ev);
            sync_capabilities();
        }
        Cmd::SetVolume(v) => {
            update_mpris(|s| s.volume = v.clamp(0.0, 1.0));
        }
        Cmd::Raise => {
            let app_cls = cls("NSApplication");
            if app_cls != 0 {
                let app = send(app_cls, "sharedApplication", &[]);
                if responds(app, "activateIgnoringOtherApps:") {
                    send(app, "activateIgnoringOtherApps:", &[1]);
                }
            }
        }
        Cmd::Quit => {
            let app_cls = cls("NSApplication");
            if app_cls != 0 {
                let app = send(app_cls, "sharedApplication", &[]);
                if responds(app, "terminate:") {
                    send(app, "terminate:", &[0]);
                }
            }
        }
        Cmd::OpenUri(_) => {}
    }
}

// ---- MPRemoteCommand methods
unsafe extern "C" fn rc_enabled(this: u64, _s: u64) -> u64 {
    u64::from(lock(&CMDS.of(this)).enabled)
}
unsafe extern "C" fn rc_set_enabled(this: u64, _s: u64, v: u64) {
    lock(&CMDS.of(this)).enabled = v & 0xff != 0;
    sync_capabilities();
}
unsafe extern "C" fn rc_add_target(this: u64, _s: u64, target: u64, action: u64) {
    if target == 0 || action == 0 {
        return;
    }
    let st = CMDS.of(this);
    let mut g = lock(&st);
    if !g.targets.contains(&(target, action)) {
        g.targets.push((target, action));
    }
    drop(g);
    sync_capabilities();
}
unsafe extern "C" fn rc_rem_target_action(this: u64, _s: u64, target: u64, action: u64) {
    let st = CMDS.of(this);
    let mut g = lock(&st);
    if action == 0 {
        g.targets.retain(|(t, _)| *t != target);
    } else {
        g.targets.retain(|(t, a)| !(*t == target && *a == action));
    }
    drop(g);
    sync_capabilities();
}
unsafe extern "C" fn rc_rem_target(this: u64, _s: u64, target: u64) {
    let st = CMDS.of(this);
    let mut g = lock(&st);
    if target == 0 {
        g.targets.clear();
        for (tok, _) in g.blocks.drain(..) {
            release(tok);
        }
    } else {
        g.targets.retain(|(t, _)| *t != target);
        let mut i = 0;
        while i < g.blocks.len() {
            if g.blocks[i].0 == target {
                let (tok, _) = g.blocks.remove(i);
                release(tok);
            } else {
                i += 1;
            }
        }
    }
    drop(g);
    sync_capabilities();
}
unsafe extern "C" fn rc_add_handler(this: u64, _s: u64, block: u64) -> u64 {
    if block == 0 {
        return 0;
    }
    let tok = send(cls("NSObject"), "new", &[]);
    let b = copy_block(block);
    lock(&CMDS.of(this)).blocks.push((tok, b));
    sync_capabilities();
    tok
}

// Subclass properties
unsafe extern "C" fn rc_intervals(this: u64, _s: u64) -> u64 {
    let iv = lock(&CMDS.of(this)).intervals;
    if iv != 0 { iv } else { ns_array(&[ns_number_f(15.0)]) }
}
unsafe extern "C" fn rc_set_intervals(this: u64, _s: u64, arr: u64) {
    let c = if arr != 0 { send(arr, "copy", &[]) } else { 0 };
    let st = CMDS.of(this);
    let mut g = lock(&st);
    release(g.intervals);
    g.intervals = c;
}
unsafe extern "C" fn rc_rates(this: u64, _s: u64) -> u64 {
    let r = lock(&CMDS.of(this)).rates;
    if r != 0 { r } else { ns_array(&[ns_number_f(1.0)]) }
}
unsafe extern "C" fn rc_set_rates(this: u64, _s: u64, arr: u64) {
    let c = if arr != 0 { send(arr, "copy", &[]) } else { 0 };
    let st = CMDS.of(this);
    let mut g = lock(&st);
    release(g.rates);
    g.rates = c;
}
unsafe extern "C" fn rc_repeat(this: u64, _s: u64) -> i64 {
    lock(&CMDS.of(this)).repeat_type
}
unsafe extern "C" fn rc_set_repeat(this: u64, _s: u64, r: i64) {
    lock(&CMDS.of(this)).repeat_type = r;
    sync_capabilities();
}
unsafe extern "C" fn rc_shuffle(this: u64, _s: u64) -> i64 {
    lock(&CMDS.of(this)).shuffle_type
}
unsafe extern "C" fn rc_set_shuffle(this: u64, _s: u64, s: i64) {
    lock(&CMDS.of(this)).shuffle_type = s;
    sync_capabilities();
}
unsafe extern "C" fn rc_min_rating(this: u64, _s: u64) -> f32 {
    lock(&CMDS.of(this)).min_rating
}
unsafe extern "C" fn rc_set_min_rating(this: u64, _s: u64, v: f32) {
    lock(&CMDS.of(this)).min_rating = v;
}
unsafe extern "C" fn rc_max_rating(this: u64, _s: u64) -> f32 {
    lock(&CMDS.of(this)).max_rating
}
unsafe extern "C" fn rc_set_max_rating(this: u64, _s: u64, v: f32) {
    lock(&CMDS.of(this)).max_rating = v;
}
unsafe extern "C" fn rc_fb_active(this: u64, _s: u64) -> u64 {
    u64::from(lock(&CMDS.of(this)).feedback_active)
}
unsafe extern "C" fn rc_set_fb_active(this: u64, _s: u64, v: u64) {
    lock(&CMDS.of(this)).feedback_active = v & 0xff != 0;
}
unsafe extern "C" fn rc_fb_title(this: u64, _s: u64) -> u64 {
    ns(&lock(&CMDS.of(this)).title)
}
unsafe extern "C" fn rc_set_fb_title(this: u64, _s: u64, s: u64) {
    lock(&CMDS.of(this)).title = text(s);
}
unsafe extern "C" fn rc_fb_short(this: u64, _s: u64) -> u64 {
    ns(&lock(&CMDS.of(this)).short_title)
}
unsafe extern "C" fn rc_set_fb_short(this: u64, _s: u64, s: u64) {
    lock(&CMDS.of(this)).short_title = text(s);
}

// Event getters
unsafe extern "C" fn ev_cmd(this: u64, _s: u64) -> u64 {
    lock(&EVENTS.of(this)).command
}
unsafe extern "C" fn ev_ts(this: u64, _s: u64) -> f64 {
    lock(&EVENTS.of(this)).timestamp
}
unsafe extern "C" fn ev_pos(this: u64, _s: u64) -> f64 {
    lock(&EVENTS.of(this)).position
}
unsafe extern "C" fn ev_interval(this: u64, _s: u64) -> f64 {
    lock(&EVENTS.of(this)).interval
}
unsafe extern "C" fn ev_seek_type(this: u64, _s: u64) -> u64 {
    lock(&EVENTS.of(this)).seek_type
}
unsafe extern "C" fn ev_rating(this: u64, _s: u64) -> f32 {
    lock(&EVENTS.of(this)).rating
}
unsafe extern "C" fn ev_rate(this: u64, _s: u64) -> f32 {
    lock(&EVENTS.of(this)).rate
}
unsafe extern "C" fn ev_neg(this: u64, _s: u64) -> u64 {
    u64::from(lock(&EVENTS.of(this)).negative)
}
unsafe extern "C" fn ev_repeat(this: u64, _s: u64) -> i64 {
    lock(&EVENTS.of(this)).repeat_type
}
unsafe extern "C" fn ev_shuffle(this: u64, _s: u64) -> i64 {
    lock(&EVENTS.of(this)).shuffle_type
}
unsafe extern "C" fn ev_preserves(_this: u64, _s: u64) -> u64 {
    0
}

// Center getters
unsafe extern "C" fn cc_shared(c: u64, _s: u64) -> u64 {
    static OBJ: Mutex<u64> = Mutex::new(0);
    let mut g = lock(&OBJ);
    if *g == 0 {
        *g = send(c, "new", &[]);
    }
    *g
}
macro_rules! cc_getter {
    ($fn_name:ident, $field:ident) => {
        unsafe extern "C" fn $fn_name(_this: u64, _s: u64) -> u64 {
            ensure_commands().$field
        }
    };
}
cc_getter!(cc_play, play);
cc_getter!(cc_pause, pause);
cc_getter!(cc_stop, stop);
cc_getter!(cc_toggle, toggle);
cc_getter!(cc_enable_lang, enable_lang);
cc_getter!(cc_disable_lang, disable_lang);
cc_getter!(cc_next, next);
cc_getter!(cc_prev, prev);
cc_getter!(cc_rate, rate);
cc_getter!(cc_repeat, repeat);
cc_getter!(cc_shuffle, shuffle);
cc_getter!(cc_seek_fwd, seek_fwd);
cc_getter!(cc_seek_bwd, seek_bwd);
cc_getter!(cc_skip_fwd, skip_fwd);
cc_getter!(cc_skip_bwd, skip_bwd);
cc_getter!(cc_position, position);
cc_getter!(cc_rating, rating);
cc_getter!(cc_like, like);
cc_getter!(cc_dislike, dislike);
cc_getter!(cc_bookmark, bookmark);

pub fn ensure() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        crate::frameworks::foundation::ensure();
        define(
            "MPMediaItemArtwork",
            "NSObject",
            &[
                ("initWithBoundsSize:requestHandler:", art_init_handler as Imp, "@@:{CGSize=dd}@?", false),
                ("initWithImage:", art_init_image as Imp, "@@:@", false),
                ("bounds", art_bounds as Imp, "{CGRect={CGPoint=dd}{CGSize=dd}}@:", false),
                ("imageCropRect", art_bounds as Imp, "{CGRect={CGPoint=dd}{CGSize=dd}}@:", false),
                ("imageWithSize:", art_image_size as Imp, "@@:{CGSize=dd}", false),
            ],
        );
        define(
            "MPNowPlayingInfoCenter",
            "NSObject",
            &[
                ("defaultCenter", np_default as Imp, "@@:", true),
                ("nowPlayingInfo", np_info as Imp, "@@:", false),
                ("setNowPlayingInfo:", np_set_info as Imp, "v@:@", false),
                ("playbackState", np_state as Imp, "Q@:", false),
                ("setPlaybackState:", np_set_state as Imp, "v@:Q", false),
            ],
        );
        define(
            "MPRemoteCommand",
            "NSObject",
            &[
                ("isEnabled", rc_enabled as Imp, "B@:", false),
                ("setEnabled:", rc_set_enabled as Imp, "v@:B", false),
                ("addTarget:action:", rc_add_target as Imp, "v@:@:", false),
                ("removeTarget:action:", rc_rem_target_action as Imp, "v@:@:", false),
                ("removeTarget:", rc_rem_target as Imp, "v@:@", false),
                ("addTargetWithHandler:", rc_add_handler as Imp, "@@:@?", false),
            ],
        );
        define(
            "MPSkipIntervalCommand",
            "MPRemoteCommand",
            &[
                ("preferredIntervals", rc_intervals as Imp, "@@:", false),
                ("setPreferredIntervals:", rc_set_intervals as Imp, "v@:@", false),
            ],
        );
        define(
            "MPChangePlaybackRateCommand",
            "MPRemoteCommand",
            &[
                ("supportedPlaybackRates", rc_rates as Imp, "@@:", false),
                ("setSupportedPlaybackRates:", rc_set_rates as Imp, "v@:@", false),
            ],
        );
        define("MPChangePlaybackPositionCommand", "MPRemoteCommand", &[]);
        define(
            "MPChangeRepeatModeCommand",
            "MPRemoteCommand",
            &[
                ("currentRepeatType", rc_repeat as Imp, "q@:", false),
                ("setCurrentRepeatType:", rc_set_repeat as Imp, "v@:q", false),
            ],
        );
        define(
            "MPChangeShuffleModeCommand",
            "MPRemoteCommand",
            &[
                ("currentShuffleType", rc_shuffle as Imp, "q@:", false),
                ("setCurrentShuffleType:", rc_set_shuffle as Imp, "v@:q", false),
            ],
        );
        define(
            "MPRatingCommand",
            "MPRemoteCommand",
            &[
                ("minimumRating", rc_min_rating as Imp, "f@:", false),
                ("setMinimumRating:", rc_set_min_rating as Imp, "v@:f", false),
                ("maximumRating", rc_max_rating as Imp, "f@:", false),
                ("setMaximumRating:", rc_set_max_rating as Imp, "v@:f", false),
            ],
        );
        define(
            "MPFeedbackCommand",
            "MPRemoteCommand",
            &[
                ("isActive", rc_fb_active as Imp, "B@:", false),
                ("setActive:", rc_set_fb_active as Imp, "v@:B", false),
                ("localizedTitle", rc_fb_title as Imp, "@@:", false),
                ("setLocalizedTitle:", rc_set_fb_title as Imp, "v@:@", false),
                ("localizedShortTitle", rc_fb_short as Imp, "@@:", false),
                ("setLocalizedShortTitle:", rc_set_fb_short as Imp, "v@:@", false),
            ],
        );

        define(
            "MPRemoteCommandEvent",
            "NSObject",
            &[("command", ev_cmd as Imp, "@@:", false), ("timestamp", ev_ts as Imp, "d@:", false)],
        );
        define("MPChangePlaybackPositionCommandEvent", "MPRemoteCommandEvent", &[("positionTime", ev_pos as Imp, "d@:", false)]);
        define("MPSkipIntervalCommandEvent", "MPRemoteCommandEvent", &[("interval", ev_interval as Imp, "d@:", false)]);
        define("MPSeekCommandEvent", "MPRemoteCommandEvent", &[("type", ev_seek_type as Imp, "Q@:", false)]);
        define("MPRatingCommandEvent", "MPRemoteCommandEvent", &[("rating", ev_rating as Imp, "f@:", false)]);
        define("MPChangePlaybackRateCommandEvent", "MPRemoteCommandEvent", &[("playbackRate", ev_rate as Imp, "f@:", false)]);
        define("MPFeedbackCommandEvent", "MPRemoteCommandEvent", &[("isNegative", ev_neg as Imp, "B@:", false)]);
        define(
            "MPChangeRepeatModeCommandEvent",
            "MPRemoteCommandEvent",
            &[("repeatType", ev_repeat as Imp, "q@:", false), ("preservesRepeatMode", ev_preserves as Imp, "B@:", false)],
        );
        define(
            "MPChangeShuffleModeCommandEvent",
            "MPRemoteCommandEvent",
            &[("shuffleType", ev_shuffle as Imp, "q@:", false), ("preservesShuffleMode", ev_preserves as Imp, "B@:", false)],
        );

        define(
            "MPRemoteCommandCenter",
            "NSObject",
            &[
                ("sharedCommandCenter", cc_shared as Imp, "@@:", true),
                ("playCommand", cc_play as Imp, "@@:", false),
                ("pauseCommand", cc_pause as Imp, "@@:", false),
                ("stopCommand", cc_stop as Imp, "@@:", false),
                ("togglePlayPauseCommand", cc_toggle as Imp, "@@:", false),
                ("enableLanguageOptionCommand", cc_enable_lang as Imp, "@@:", false),
                ("disableLanguageOptionCommand", cc_disable_lang as Imp, "@@:", false),
                ("nextTrackCommand", cc_next as Imp, "@@:", false),
                ("previousTrackCommand", cc_prev as Imp, "@@:", false),
                ("changePlaybackRateCommand", cc_rate as Imp, "@@:", false),
                ("changeRepeatModeCommand", cc_repeat as Imp, "@@:", false),
                ("changeShuffleModeCommand", cc_shuffle as Imp, "@@:", false),
                ("seekForwardCommand", cc_seek_fwd as Imp, "@@:", false),
                ("seekBackwardCommand", cc_seek_bwd as Imp, "@@:", false),
                ("skipForwardCommand", cc_skip_fwd as Imp, "@@:", false),
                ("skipBackwardCommand", cc_skip_bwd as Imp, "@@:", false),
                ("changePlaybackPositionCommand", cc_position as Imp, "@@:", false),
                ("ratingCommand", cc_rating as Imp, "@@:", false),
                ("likeCommand", cc_like as Imp, "@@:", false),
                ("dislikeCommand", cc_dislike as Imp, "@@:", false),
                ("bookmarkCommand", cc_bookmark as Imp, "@@:", false),
            ],
        );
    });
}

pub fn resolve(name: &str) -> Option<u64> {
    let raw = name.strip_prefix('_').unwrap_or(name);
    if let Some(c) = raw.strip_prefix("OBJC_CLASS_$_") {
        // MPS* belongs to MetalPerformanceShaders, not MediaPlayer (except MPSkipIntervalCommand*).
        if c.starts_with("MP") && (!c.starts_with("MPS") || c.starts_with("MPSkip")) {
            ensure();
            let cls = objc::class_by_name(c);
            return (cls != 0).then_some(cls);
        }
        return None;
    }
    if let Some(c) = raw.strip_prefix("OBJC_METACLASS_$_") {
        if c.starts_with("MP") && (!c.starts_with("MPS") || c.starts_with("MPSkip")) {
            ensure();
            let cls = objc::class_by_name(c);
            return (cls != 0).then_some(objc::class_metaclass(cls));
        }
        return None;
    }
    if !raw.starts_with("MP") {
        return None;
    }
    ensure();
    let val = match raw {
        "MPMediaItemPropertyPersistentID" => "persistentID",
        "MPMediaItemPropertyMediaType" => "mediaType",
        "MPMediaItemPropertyTitle" => "title",
        "MPMediaItemPropertyAlbumTitle" => "albumTitle",
        "MPMediaItemPropertyAlbumPersistentID" => "albumPersistentID",
        "MPMediaItemPropertyArtist" => "artist",
        "MPMediaItemPropertyArtistPersistentID" => "artistPersistentID",
        "MPMediaItemPropertyAlbumArtist" => "albumArtist",
        "MPMediaItemPropertyAlbumArtistPersistentID" => "albumArtistPersistentID",
        "MPMediaItemPropertyGenre" => "genre",
        "MPMediaItemPropertyGenrePersistentID" => "genrePersistentID",
        "MPMediaItemPropertyComposer" => "composer",
        "MPMediaItemPropertyComposerPersistentID" => "composerPersistentID",
        "MPMediaItemPropertyPlaybackDuration" => "playbackDuration",
        "MPMediaItemPropertyAlbumTrackNumber" => "albumTrackNumber",
        "MPMediaItemPropertyAlbumTrackCount" => "albumTrackCount",
        "MPMediaItemPropertyDiscNumber" => "discNumber",
        "MPMediaItemPropertyDiscCount" => "discCount",
        "MPMediaItemPropertyArtwork" => "artwork",
        "MPMediaItemPropertyIsExplicit" => "explicit",
        "MPMediaItemPropertyLyrics" => "lyrics",
        "MPMediaItemPropertyIsCompilation" => "compilation",
        "MPMediaItemPropertyReleaseDate" => "releaseDate",
        "MPMediaItemPropertyBeatsPerMinute" => "beatsPerMinute",
        "MPMediaItemPropertyComments" => "comments",
        "MPMediaItemPropertyAssetURL" => "assetURL",
        "MPMediaItemPropertyIsCloudItem" => "isCloudItem",
        "MPMediaItemPropertyHasProtectedAsset" => "hasProtectedAsset",
        "MPMediaItemPropertyPodcastTitle" => "podcastTitle",
        "MPMediaItemPropertyPlayCount" => "playCount",
        "MPMediaItemPropertySkipCount" => "skipCount",
        "MPMediaItemPropertyRating" => "rating",
        "MPMediaItemPropertyLastPlayedDate" => "lastPlayedDate",
        "MPMediaItemPropertyUserGrouping" => "userGrouping",
        "MPMediaItemPropertyBookmarkTime" => "bookmarkTime",
        "MPNowPlayingInfoPropertyElapsedPlaybackTime"
        | "MPNowPlayingInfoPropertyPlaybackRate"
        | "MPNowPlayingInfoPropertyDefaultPlaybackRate"
        | "MPNowPlayingInfoPropertyPlaybackQueueIndex"
        | "MPNowPlayingInfoPropertyPlaybackQueueCount"
        | "MPNowPlayingInfoPropertyChapterNumber"
        | "MPNowPlayingInfoPropertyChapterCount"
        | "MPNowPlayingInfoPropertyIsLiveStream"
        | "MPNowPlayingInfoPropertyAvailableLanguageOptions"
        | "MPNowPlayingInfoPropertyCurrentLanguageOptions"
        | "MPNowPlayingInfoCollectionIdentifier"
        | "MPNowPlayingInfoPropertyExternalContentIdentifier"
        | "MPNowPlayingInfoPropertyExternalUserProfileIdentifier"
        | "MPNowPlayingInfoPropertyServiceIdentifier"
        | "MPNowPlayingInfoPropertyPlaybackProgress"
        | "MPNowPlayingInfoPropertyMediaType"
        | "MPNowPlayingInfoPropertyAssetURL"
        | "MPNowPlayingInfoPropertyCurrentPlaybackDate" => raw,
        _ => return None,
    };
    Some(consts::str_cell(raw, val))
}

#[cfg(test)]
mod tests {
    use super::*;
    use dbus::{Conn, R};
    use std::io::{BufRead, BufReader};
    use std::process::{Child, Command, Stdio};

    struct PrivateBus {
        child: Child,
        address: String,
    }
    impl Drop for PrivateBus {
        fn drop(&mut self) {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }

    fn spawn_private_bus() -> Option<PrivateBus> {
        let dir = std::env::var("TMPDIR").unwrap_or_else(|_| "/tmp".into());
        let conf = format!("{dir}/obuntu-mp-bus-{}.conf", std::process::id());
        std::fs::write(
            &conf,
            format!(
                "<!DOCTYPE busconfig PUBLIC \"-//freedesktop//DTD D-Bus Bus Configuration 1.0//EN\" \
                 \"http://www.freedesktop.org/standards/dbus/1.0/busconfig.dtd\">\
                 <busconfig><type>session</type><listen>unix:tmpdir={dir}</listen><auth>EXTERNAL</auth>\
                 <policy context=\"default\"><allow send_destination=\"*\" eavesdrop=\"true\"/>\
                 <allow eavesdrop=\"true\"/><allow own=\"*\"/></policy></busconfig>"
            ),
        )
        .ok()?;
        let mut child = Command::new("dbus-daemon")
            .stdin(Stdio::null())
            .args([&format!("--config-file={conf}"), "--print-address", "--nofork"])
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .ok()?;
        let mut line = String::new();
        BufReader::new(child.stdout.take()?).read_line(&mut line).ok()?;
        let _ = std::fs::remove_file(&conf);
        let address = line.trim().to_string();
        if address.is_empty() {
            let _ = child.kill();
            return None;
        }
        Some(PrivateBus { child, address })
    }

    static SEEN_ACTIONS: Mutex<Vec<(String, f64)>> = Mutex::new(Vec::new());

    unsafe extern "C" fn on_play(_this: u64, _s: u64, _ev: u64) -> i64 {
        lock(&SEEN_ACTIONS).push(("play".into(), 0.0));
        let center = send(cls("MPNowPlayingInfoCenter"), "defaultCenter", &[]);
        send(center, "setPlaybackState:", &[PLAYBACK_PLAYING]);
        0
    }
    unsafe extern "C" fn on_pause(_this: u64, _s: u64, _ev: u64) -> i64 {
        lock(&SEEN_ACTIONS).push(("pause".into(), 0.0));
        let center = send(cls("MPNowPlayingInfoCenter"), "defaultCenter", &[]);
        send(center, "setPlaybackState:", &[PLAYBACK_PAUSED]);
        0
    }
    unsafe extern "C" fn on_next(_this: u64, _s: u64, _ev: u64) -> i64 {
        lock(&SEEN_ACTIONS).push(("next".into(), 0.0));
        0
    }
    unsafe extern "C" fn on_pos(_this: u64, _s: u64, ev: u64) -> i64 {
        let sel = objc::selector("positionTime");
        let imp = objc::find_method_imp(ev, sel);
        let f: extern "C" fn(u64, u64) -> f64 = std::mem::transmute(imp);
        let pos = f(ev, sel);
        lock(&SEEN_ACTIONS).push(("pos".into(), pos));
        0
    }

    #[test]
    fn objc_now_playing_and_remote_commands_round_trip_over_private_dbus_mpris2() {
        ensure();
        crate::frameworks::appkit::ensure();
        for sym in [
            "_OBJC_CLASS_$_MPNowPlayingInfoCenter",
            "_OBJC_CLASS_$_MPRemoteCommandCenter",
            "_OBJC_CLASS_$_MPMediaItemArtwork",
            "_MPMediaItemPropertyTitle",
            "_MPMediaItemPropertyArtist",
            "_MPMediaItemPropertyAlbumTitle",
            "_MPMediaItemPropertyPlaybackDuration",
            "_MPMediaItemPropertyArtwork",
            "_MPNowPlayingInfoPropertyElapsedPlaybackTime",
            "_MPNowPlayingInfoPropertyPlaybackRate",
            "_MPNowPlayingInfoPropertyMediaType",
        ] {
            assert!(resolve(sym).is_some(), "{sym} must resolve");
        }
        if dbus::api().is_none() {
            eprintln!("SKIP mediaplayer: libdbus-1 not installed");
            return;
        }
        let Some(bus) = spawn_private_bus() else {
            eprintln!("SKIP mediaplayer: dbus-daemon not available");
            return;
        };

        let dest = "org.mpris.MediaPlayer2.obuntu_mp_objc_test";
        connect_for_test(Some(&bus.address), dest);

        define(
            "ObuntuTestMPTarget",
            "NSObject",
            &[
                ("onPlay:", on_play as Imp, "q@:@", false),
                ("onPause:", on_pause as Imp, "q@:@", false),
                ("onNext:", on_next as Imp, "q@:@", false),
                ("onPos:", on_pos as Imp, "q@:@", false),
            ],
        );
        let target = send(cls("ObuntuTestMPTarget"), "new", &[]);
        let rcc = send(cls("MPRemoteCommandCenter"), "sharedCommandCenter", &[]);
        send(send(rcc, "playCommand", &[]), "addTarget:action:", &[target, objc::selector("onPlay:")]);
        send(send(rcc, "pauseCommand", &[]), "addTarget:action:", &[target, objc::selector("onPause:")]);
        send(send(rcc, "nextTrackCommand", &[]), "addTarget:action:", &[target, objc::selector("onNext:")]);
        send(send(rcc, "changePlaybackPositionCommand", &[]), "addTarget:action:", &[target, objc::selector("onPos:")]);

        // Publish track info through MPNowPlayingInfoCenter using the resolved SDK key symbols.
        let k_title = unsafe { *(resolve("_MPMediaItemPropertyTitle").unwrap() as *const u64) };
        let k_artist = unsafe { *(resolve("_MPMediaItemPropertyArtist").unwrap() as *const u64) };
        let k_album = unsafe { *(resolve("_MPMediaItemPropertyAlbumTitle").unwrap() as *const u64) };
        let k_dur = unsafe { *(resolve("_MPMediaItemPropertyPlaybackDuration").unwrap() as *const u64) };
        let k_el = unsafe { *(resolve("_MPNowPlayingInfoPropertyElapsedPlaybackTime").unwrap() as *const u64) };
        let k_rate = unsafe { *(resolve("_MPNowPlayingInfoPropertyPlaybackRate").unwrap() as *const u64) };
        let info = bridge::dict_from(
            &[
                k_title as CFTypeRef,
                k_artist as CFTypeRef,
                k_album as CFTypeRef,
                k_dur as CFTypeRef,
                k_el as CFTypeRef,
                k_rate as CFTypeRef,
            ],
            &[
                ns("Midnight City") as CFTypeRef,
                ns("M83") as CFTypeRef,
                ns("Hurry Up, We're Dreaming") as CFTypeRef,
                ns_number_f(243.5) as CFTypeRef,
                ns_number_f(12.0) as CFTypeRef,
                ns_number_f(1.0) as CFTypeRef,
            ],
            false,
        ) as u64;
        let np = send(cls("MPNowPlayingInfoCenter"), "defaultCenter", &[]);
        send(np, "setNowPlayingInfo:", &[info]);
        send(np, "setPlaybackState:", &[PLAYBACK_PAUSED]);

        // External MPRIS2 client inspects properties and drives commands over the private D-Bus.
        let client = Conn::open(Some(&bus.address)).expect("dbus client");
        let get_prop = |prop: &str| {
            client
                .call(
                    dest,
                    mpris::OBJECT,
                    "org.freedesktop.DBus.Properties",
                    "Get",
                    &[V::Str(mpris::PLAYER.into()), V::Str(prop.into())],
                    2000,
                )
                .unwrap()
        };
        assert_eq!(get_prop("PlaybackStatus"), vec![R::Variant(Box::new(R::Str("Paused".into())))]);
        assert_eq!(get_prop("CanPlay"), vec![R::Variant(Box::new(R::Bool(true)))]);
        assert_eq!(get_prop("CanGoNext"), vec![R::Variant(Box::new(R::Bool(true)))]);
        assert_eq!(get_prop("CanSeek"), vec![R::Variant(Box::new(R::Bool(true)))]);

        let R::Variant(md_v) = &get_prop("Metadata")[0] else { panic!("variant") };
        let R::Dict(entries) = md_v.as_ref() else { panic!("dict") };
        assert_eq!(
            entries.iter().find(|(k, _)| k == "xesam:title").map(|(_, v)| v.clone()),
            Some(R::Variant(Box::new(R::Str("Midnight City".into()))))
        );
        assert_eq!(
            entries.iter().find(|(k, _)| k == "xesam:artist").map(|(_, v)| v.clone()),
            Some(R::Variant(Box::new(R::Array(vec![R::Str("M83".into())]))))
        );
        assert_eq!(
            entries.iter().find(|(k, _)| k == "mpris:length").map(|(_, v)| v.clone()),
            Some(R::Variant(Box::new(R::I64(243_500_000))))
        );

        lock(&SEEN_ACTIONS).clear();
        client.call(dest, mpris::OBJECT, mpris::PLAYER, "Play", &[], 2000).unwrap();
        assert_eq!(get_prop("PlaybackStatus"), vec![R::Variant(Box::new(R::Str("Playing".into())))]);
        client.call(dest, mpris::OBJECT, mpris::PLAYER, "Next", &[], 2000).unwrap();
        client
            .call(
                dest,
                mpris::OBJECT,
                mpris::PLAYER,
                "SetPosition",
                &[V::Obj("/org/obuntu/mac/track/1".into()), V::I64(90_250_000)],
                2000,
            )
            .unwrap();
        client.call(dest, mpris::OBJECT, mpris::PLAYER, "Pause", &[], 2000).unwrap();
        assert_eq!(get_prop("PlaybackStatus"), vec![R::Variant(Box::new(R::Str("Paused".into())))]);

        let actions = lock(&SEEN_ACTIONS).clone();
        assert_eq!(actions.len(), 4);
        assert_eq!(actions[0].0, "play");
        assert_eq!(actions[1].0, "next");
        assert_eq!(actions[2].0, "pos");
        assert!((actions[2].1 - 90.25).abs() < 1e-3);
        assert_eq!(actions[3].0, "pause");

        connect_for_test(None, "");
    }
}
