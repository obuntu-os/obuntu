//! `MediaPlayer`: what an app plays, for the desktop to show (MPRIS), and the media keys and
//! buttons that it has the app hear.

use crate::bus::{Bus, Message, Value};
use crate::posts::later;
use obuntu_abi_darwin::{guest_call, sync};
use obuntu_abi_foundation::payload::subclass;
use obuntu_abi_foundation::props::{define_class, load, property, store, Kind};
use obuntu_abi_foundation::support::*;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::Instant;

const PATH: &str = "/org/mpris/MediaPlayer2";
const ROOT: &str = "org.mpris.MediaPlayer2";
const PLAYER: &str = "org.mpris.MediaPlayer2.Player";
const PROPERTIES: &str = "org.freedesktop.DBus.Properties";
const TRACK: &str = "/org/obuntu/track";

// --- Commands ---

/// The commands there are, with the class of each.
const COMMANDS: &[(&str, &str)] = &[
    ("playCommand", "MPRemoteCommand"),
    ("pauseCommand", "MPRemoteCommand"),
    ("stopCommand", "MPRemoteCommand"),
    ("togglePlayPauseCommand", "MPRemoteCommand"),
    ("nextTrackCommand", "MPRemoteCommand"),
    ("previousTrackCommand", "MPRemoteCommand"),
    ("enableLanguageOptionCommand", "MPRemoteCommand"),
    ("disableLanguageOptionCommand", "MPRemoteCommand"),
    ("seekForwardCommand", "MPRemoteCommand"),
    ("seekBackwardCommand", "MPRemoteCommand"),
    ("skipForwardCommand", "MPSkipIntervalCommand"),
    ("skipBackwardCommand", "MPSkipIntervalCommand"),
    ("changePlaybackPositionCommand", "MPChangePlaybackPositionCommand"),
    ("changePlaybackRateCommand", "MPChangePlaybackRateCommand"),
    ("changeRepeatModeCommand", "MPChangeRepeatModeCommand"),
    ("changeShuffleModeCommand", "MPChangeShuffleModeCommand"),
    ("ratingCommand", "MPRatingCommand"),
    ("likeCommand", "MPFeedbackCommand"),
    ("dislikeCommand", "MPFeedbackCommand"),
    ("bookmarkCommand", "MPFeedbackCommand"),
];
#[derive(Clone)]
enum Target {
    /// An object, which is not kept, and its method.
    Method(Weak, usize),
    /// A block, and what the app knows it by.
    Block(Held, Held),
}
#[derive(Default)]
struct Targets(Vec<Target>);

fn commands() -> &'static HashMap<&'static str, usize> {
    static ALL: OnceLock<HashMap<&'static str, usize>> = OnceLock::new();
    ALL.get_or_init(|| COMMANDS.iter().map(|c| (c.0, send(class(c.1), "new", &[]) as usize)).collect())
}
fn command(name: &str) -> Id {
    commands().get(name).copied().unwrap_or(0) as Id
}
fn targets(c: Id) -> Id {
    obuntu_abi_foundation::props::companion::<Targets>(c, "targets")
}
/// Whether the app hears it.
fn is_heard(name: &str) -> bool {
    let c = command(name);
    asks(c, "isEnabled", &[]) && with::<Targets, _>(targets(c), |t| !t.0.is_empty())
}
extern "C-unwind" fn center_command(_: Id, sel: Sel) -> Id {
    command(&unsafe { std::ffi::CStr::from_ptr(sel) }.to_string_lossy())
}
extern "C-unwind" fn center_shared(c: Id, _: Sel) -> Id {
    static ONE: OnceLock<usize> = OnceLock::new();
    *ONE.get_or_init(|| send(c, "new", &[]) as usize) as Id
}
extern "C-unwind" fn command_init(c: Id, _: Sel) -> Id {
    store(c, "enabled", Kind::Int, 1);
    targets(c);
    c
}
extern "C-unwind" fn command_enable(c: Id, _: Sel, on: bool) {
    store(c, "enabled", Kind::Int, on as u64);
    changed();
}
extern "C-unwind" fn command_add(c: Id, _: Sel, target: Id, action: Sel) {
    with::<Targets, _>(targets(c), |t| t.0.push(Target::Method(Weak::new(target), action as usize)));
    changed();
}
extern "C-unwind" fn command_block(c: Id, _: Sel, block: Id) -> Id {
    let name = objc_autorelease(send(class("NSObject"), "new", &[]));
    with::<Targets, _>(targets(c), |t| t.0.push(Target::Block(keep_block(block), Held::new(name))));
    changed();
    name
}
fn remove(c: Id, which: impl Fn(&Target) -> bool) {
    let gone: Vec<Target> = with::<Targets, _>(targets(c), |t| {
        let (gone, stay) = std::mem::take(&mut t.0).into_iter().partition(|t| which(t));
        t.0 = stay;
        gone
    });
    drop(gone);
    changed();
}
fn is_target(t: &Target, o: Id) -> bool {
    match t {
        Target::Method(w, _) => w.get() == o,
        Target::Block(_, name) => name.get() == o,
    }
}
extern "C-unwind" fn command_remove(c: Id, _: Sel, target: Id) {
    remove(c, |t| target.is_null() || is_target(t, target));
}
extern "C-unwind" fn command_remove_action(c: Id, _: Sel, target: Id, action: Sel) {
    remove(c, |t| (target.is_null() || is_target(t, target)) && (action.is_null() || matches!(t, Target::Method(_, a) if *a == action as usize)));
}
extern "C-unwind" fn command_changed(_: Id, _: Sel) {
    changed();
}

/// Has the app hear a command, on its main thread, with what the event says besides.
fn tell(name: &'static str, event: &'static str, says: Vec<(&'static str, Kind, u64)>) {
    sync::on_main_queue(move || {
        let c = command(name);
        if !asks(c, "isEnabled", &[]) {
            return;
        }
        let e = objc_autorelease(send(class(event), "new", &[]));
        store(e, "command", Kind::Strong, c as u64);
        store(e, "timestamp", Kind::Real, (obuntu_abi_darwin::mach_ipc::mach_absolute_time() as f64 / 1e9).to_bits());
        says.into_iter().for_each(|(k, kind, v)| store(e, k, kind, v));
        let all = with::<Targets, _>(targets(c), |t| t.0.clone());
        for t in all {
            match t {
                Target::Block(b, _) => drop(call(b.get(), &[e as u64])),
                Target::Method(w, action) => {
                    let o = w.get();
                    if !o.is_null() {
                        obuntu_abi_objc::runtime::objc_msgSend(o, action as Sel, e as usize, 0, 0, 0);
                    }
                }
            }
        }
    });
}
fn plain(name: &'static str) {
    tell(name, "MPRemoteCommandEvent", vec![]);
}
fn seek_to(seconds: f64) {
    tell("changePlaybackPositionCommand", "MPChangePlaybackPositionCommandEvent", vec![("positionTime", Kind::Real, seconds.max(0.0).to_bits())]);
}

// --- What is playing ---

#[derive(Clone)]
struct Playing {
    table: Vec<(&'static str, Value)>,
    length: f64,
    elapsed: f64,
    rate: f64,
    since: Instant,
    /// 1 plays, 2 is paused, 3 is stopped.
    state: u64,
    /// What the desktop was told last, and counts up with each song.
    song: u64,
}
#[derive(Default)]
struct Now {
    playing: Option<Playing>,
    /// The state the app said, or 0.
    said: u64,
    name: Option<String>,
    told: Vec<(&'static str, Value)>,
}
fn now() -> MutexGuard<'static, Now> {
    static NOW: OnceLock<Mutex<Now>> = OnceLock::new();
    NOW.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner())
}
impl Playing {
    fn position(&self) -> f64 {
        let ran = if self.state == 1 { self.since.elapsed().as_secs_f64() * self.rate } else { 0.0 };
        let p = (self.elapsed + ran).max(0.0);
        if self.length > 0.0 { p.min(self.length) } else { p }
    }
}

const ELAPSED: &str = "MPNowPlayingInfoPropertyElapsedPlaybackTime";
const RATE: &str = "MPNowPlayingInfoPropertyPlaybackRate";
fn value(info: Id, key: &str) -> Id {
    send(info, "objectForKey:", &[text(key) as usize])
}
fn real(info: Id, key: &str) -> Option<f64> {
    let v = value(info, key);
    is_a(v, "NSNumber").then(|| asks_real(v, "doubleValue")).filter(|n| n.is_finite())
}
extern "C-unwind" fn info_center(c: Id, _: Sel) -> Id {
    center_of_info(c)
}
fn center_of_info(c: Id) -> Id {
    static ONE: OnceLock<usize> = OnceLock::new();
    *ONE.get_or_init(|| send(c, "new", &[]) as usize) as Id
}
extern "C-unwind" fn info_set(c: Id, _: Sel, info: Id) {
    store(c, "nowPlayingInfo", Kind::Copy, info as u64);
    if info.is_null() {
        let old = now().playing.take();
        drop(old);
        return changed();
    }
    let mut table: Vec<(&'static str, Value)> = Vec::new();
    for (key, name, many) in [
        ("title", "xesam:title", false),
        ("artist", "xesam:artist", true),
        ("albumTitle", "xesam:album", false),
        ("albumArtist", "xesam:albumArtist", true),
        ("genre", "xesam:genre", true),
        ("composer", "xesam:composer", true),
    ] {
        if let Some(t) = string(value(info, key)).filter(|t| !t.is_empty()) {
            table.push((name, if many { Value::strings(&[&t]) } else { t.as_str().into() }));
        }
    }
    let length = real(info, "playbackDuration").unwrap_or(0.0).max(0.0);
    if length > 0.0 {
        table.push(("mpris:length", Value::I64((length * 1e6) as i64)));
    }
    let number = real(info, "albumTrackNumber").unwrap_or(0.0);
    if number > 0.0 {
        table.push(("xesam:trackNumber", Value::I32(number as i32)));
    }
    let artwork = Held::new(value(info, "artwork"));
    let rate = real(info, RATE).unwrap_or(1.0);
    let mut n = now();
    let same = n.playing.as_ref().is_some_and(|p| p.table.iter().filter(|t| t.0 != "mpris:artUrl").eq(table.iter()));
    let song = n.playing.as_ref().map_or(1, |p| p.song + !same as u64);
    if same {
        let old = n.playing.as_ref().and_then(|p| p.table.iter().find(|t| t.0 == "mpris:artUrl").cloned());
        table.extend(old);
    }
    let known = same && table.iter().any(|t| t.0 == "mpris:artUrl");
    let state = if n.said != 0 { n.said } else if rate == 0.0 { 2 } else { 1 };
    n.playing = Some(Playing { table, length, elapsed: real(info, ELAPSED).unwrap_or(0.0), rate: if rate == 0.0 { 1.0 } else { rate }, since: Instant::now(), state, song });
    drop(n);
    if !known && !artwork.get().is_null() {
        // The app draws it, on its main thread; it is written elsewhere.
        sync::on_main_queue(move || {
            const EDGE: f64 = 512.0;
            let Some((w, h, dots)) = dots(artwork_at(artwork.get(), EDGE, EDGE)) else { return };
            later(move || picture_is(song, w, h, dots));
        });
    }
    changed();
}
fn picture_is(song: u64, w: u32, h: u32, dots: Vec<u8>) {
    let home = std::env::var("HOME").unwrap_or_default();
    let folder = std::env::var("XDG_CACHE_HOME").unwrap_or_else(|_| home + "/.cache") + "/obuntu-mac-aot/artwork";
    // Two in turn: the desktop may still be reading the last.
    let file = format!("{folder}/{}-{}.png", std::process::id(), song % 2);
    // Apps that ended leave theirs behind.
    for e in std::fs::read_dir(&folder).into_iter().flatten().flatten() {
        let owner = e.file_name().to_string_lossy().split('-').next().and_then(|p| p.parse::<u32>().ok());
        if owner.is_some_and(|p| !std::path::Path::new(&format!("/proc/{p}")).exists()) {
            let _ = std::fs::remove_file(e.path());
        }
    }
    let png = obuntu_bridge_cg::image_decode::encode_png(w, h, &dots);
    if std::fs::create_dir_all(&folder).and_then(|_| std::fs::write(&file, png)).is_err() {
        return;
    }
    if let Some(p) = now().playing.as_mut().filter(|p| p.song == song) {
        let url = format!("file://{}?{song}", file.replace('%', "%25").replace(' ', "%20").replace('?', "%3F"));
        p.table.push(("mpris:artUrl", url.as_str().into()));
    }
    changed();
}
extern "C-unwind" fn info_state(_: Id, _: Sel) -> u64 {
    now().said
}
extern "C-unwind" fn info_set_state(_: Id, _: Sel, state: u64) {
    let mut n = now();
    n.said = state;
    if let Some(p) = n.playing.as_mut() {
        p.elapsed = p.position();
        p.since = Instant::now();
        const INTERRUPTED: u64 = 4;
        p.state = match state {
            0 => p.state,
            INTERRUPTED => 2,
            s => s,
        };
    }
    drop(n);
    changed();
}

// --- Pictures of what is playing ---

/// The dots of an `NSImage`.
pub fn dots(image: Id) -> Option<(u32, u32, Vec<u8>)> {
    let m = "CGImageForProposedRect:context:hints:";
    if !responds(image, m) {
        return None;
    }
    let i = send(image, m, &[0, 0, 0]) as *const obuntu_bridge_cg::CGImage;
    unsafe { i.as_ref() }.filter(|i| i.width > 0 && i.height > 0).map(|i| (i.width, i.height, i.rgba.clone()))
}
extern "C-unwind" fn artwork_new(a: Id, _: Sel, size: obuntu_bridge_cg::CGSize, block: Id) -> Id {
    store(a, "width", Kind::Real, size.width.to_bits());
    store(a, "height", Kind::Real, size.height.to_bits());
    store(a, "block", Kind::Copy, block as u64);
    a
}
extern "C-unwind" fn artwork_of(a: Id, _: Sel, image: Id) -> Id {
    if let Some((w, h, _)) = dots(image) {
        store(a, "width", Kind::Real, (w as f64).to_bits());
        store(a, "height", Kind::Real, (h as f64).to_bits());
    }
    store(a, "image", Kind::Strong, image as u64);
    a
}
fn artwork_at(a: Id, w: f64, h: f64) -> Id {
    let image = load(a, "image") as Id;
    let block = load(a, "block") as Id;
    if !image.is_null() || block.is_null() {
        return image;
    }
    guest_call::call_c_fp(unsafe { *(block as *const usize).add(2) }, &[block as u64], &[w, h]) as Id
}
extern "C-unwind" fn artwork_image(a: Id, _: Sel, size: obuntu_bridge_cg::CGSize) -> Id {
    artwork_at(a, size.width, size.height)
}
extern "C-unwind" fn artwork_bounds(a: Id, _: Sel) -> obuntu_bridge_cg::CGRect {
    let real = |k| f64::from_bits(load(a, k));
    obuntu_bridge_cg::CGRect::new(0.0, 0.0, real("width"), real("height"))
}

// --- The desktop's side ---

fn status(state: u64) -> &'static str {
    match state {
        1 => "Playing",
        2 => "Paused",
        _ => "Stopped",
    }
}
/// What can be known of the player, but for the position, which only is told when asked.
fn properties(p: Option<&Playing>) -> Vec<(&'static str, Value)> {
    let heard = is_heard;
    let plays = heard("playCommand") || heard("togglePlayPauseCommand");
    let mut metadata = vec![("mpris:trackid", Value::Path(format!("{TRACK}/{}", p.map_or(0, |p| p.song))))];
    metadata.extend(p.map(|p| p.table.clone()).unwrap_or_default());
    vec![
        ("PlaybackStatus", status(p.map_or(3, |p| p.state)).into()),
        ("Rate", Value::F64(p.map_or(1.0, |p| p.rate))),
        ("MinimumRate", Value::F64(if heard("changePlaybackRateCommand") { 0.5 } else { 1.0 })),
        ("MaximumRate", Value::F64(if heard("changePlaybackRateCommand") { 2.0 } else { 1.0 })),
        ("Shuffle", Value::Bool(load(command("changeShuffleModeCommand"), "currentShuffleType") != 0)),
        ("LoopStatus", ["None", "Track", "Playlist"][load(command("changeRepeatModeCommand"), "currentRepeatType").min(2) as usize].into()),
        ("Metadata", Value::table(metadata)),
        ("Volume", Value::F64(1.0)),
        ("CanGoNext", Value::Bool(heard("nextTrackCommand"))),
        ("CanGoPrevious", Value::Bool(heard("previousTrackCommand"))),
        ("CanPlay", Value::Bool(plays)),
        ("CanPause", Value::Bool(heard("pauseCommand") || heard("togglePlayPauseCommand"))),
        ("CanSeek", Value::Bool(heard("changePlaybackPositionCommand"))),
        ("CanControl", Value::Bool(true)),
    ]
}
fn about() -> Vec<(&'static str, Value)> {
    vec![
        ("CanQuit", Value::Bool(true)),
        ("CanRaise", Value::Bool(true)),
        ("HasTrackList", Value::Bool(false)),
        ("Identity", crate::app_name().as_str().into()),
        ("DesktopEntry", format!("obuntu-mac-aot-{}", crate::app_id()).as_str().into()),
        ("SupportedUriSchemes", Value::strings(&[])),
        ("SupportedMimeTypes", Value::strings(&[])),
    ]
}
fn position() -> Value {
    Value::I64((now().playing.as_ref().map_or(0.0, Playing::position) * 1e6) as i64)
}

/// Something the desktop shows may have changed.
fn changed() {
    later(|| {
        let Some(bus) = Bus::session() else { return };
        update(&bus);
    });
}
fn update(bus: &Arc<Bus>) {
    let (playing, name) = {
        let n = now();
        (n.playing.clone(), n.name.clone())
    };
    match (&playing, name) {
        (None, None) => return,
        (None, Some(name)) => {
            bus.give_up(&name);
            let mut n = now();
            n.name = None;
            n.told.clear();
            return;
        }
        (Some(_), None) => {
            let clean: String = crate::app_name().to_lowercase().chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '_' }).collect();
            let name = format!("{ROOT}.{}.instance{}", if clean.starts_with(|c: char| c.is_ascii_alphabetic()) { clean } else { format!("app_{clean}") }, std::process::id());
            bus.serve(PATH, answer);
            let all = properties(playing.as_ref());
            {
                let mut n = now();
                n.told = all;
                n.name = Some(name.clone());
            }
            if !bus.own(&name) {
                now().name = None;
            }
            return;
        }
        _ => {}
    }
    let all = properties(playing.as_ref());
    let new: Vec<(&str, Value)> = {
        let mut n = now();
        let new = all.iter().filter(|p| !n.told.contains(p)).cloned().collect();
        n.told = all;
        new
    };
    if !new.is_empty() {
        bus.signal(PATH, PROPERTIES, "PropertiesChanged", vec![PLAYER.into(), Value::table(new), Value::strings(&[])]);
    } else {
        // The app says again where it is when it went somewhere else.
        bus.signal(PATH, PLAYER, "Seeked", vec![position()]);
    }
}

fn answer(m: &Message) -> Option<Vec<Value>> {
    let arg = |i: usize| m.body.get(i);
    let name = |i: usize| arg(i).and_then(Value::text).unwrap_or_default();
    let (playing, state, at) = {
        let n = now();
        let p = n.playing.as_ref();
        (p.cloned(), p.map_or(3, |p| p.state), p.map_or(0.0, Playing::position))
    };
    let all = |interface: &str| match interface {
        ROOT => about(),
        PLAYER => {
            let mut v = properties(playing.as_ref());
            v.push(("Position", position()));
            v
        }
        _ => vec![],
    };
    match (m.interface.as_str(), m.member.as_str()) {
        (PROPERTIES, "GetAll") => return Some(vec![Value::table(all(name(0)))]),
        (PROPERTIES, "Get") => return all(name(0)).into_iter().find(|p| p.0 == name(1)).map(|p| vec![p.1.variant()]),
        (PROPERTIES, "Set") => match (name(1), arg(2)) {
            ("Rate", Some(Value::Variant(v))) => {
                if let Value::F64(r) = **v {
                    tell("changePlaybackRateCommand", "MPChangePlaybackRateCommandEvent", vec![("playbackRate", Kind::Real, r.to_bits())]);
                }
            }
            ("Shuffle", Some(v)) => {
                const ITEMS: u64 = 1;
                let on = v.number().unwrap_or(0) != 0;
                tell("changeShuffleModeCommand", "MPChangeShuffleModeCommandEvent", vec![("shuffleType", Kind::Int, on as u64 * ITEMS)]);
            }
            ("LoopStatus", Some(v)) => {
                let kind = ["None", "Track", "Playlist"].iter().position(|k| v.text() == Some(k)).unwrap_or(0);
                tell("changeRepeatModeCommand", "MPChangeRepeatModeCommandEvent", vec![("repeatType", Kind::Int, kind as u64)]);
            }
            _ => return None,
        },
        ("org.freedesktop.DBus.Introspectable", "Introspect") => return Some(vec![INTROSPECTION.into()]),
        ("org.freedesktop.DBus.Peer", "Ping") => {}
        (ROOT, "Raise") => sync::on_main_queue(crate::activate),
        (ROOT, "Quit") => sync::on_main_queue(|| {
            send(crate::application(), "terminate:", &[0]);
        }),
        (PLAYER, "Next") => plain("nextTrackCommand"),
        (PLAYER, "Previous") => plain("previousTrackCommand"),
        (PLAYER, "Stop") => plain(if is_heard("stopCommand") { "stopCommand" } else { "pauseCommand" }),
        (PLAYER, "Play") if state == 1 => {}
        (PLAYER, "Pause") if state != 1 => {}
        (PLAYER, "Play") => plain(if is_heard("playCommand") { "playCommand" } else { "togglePlayPauseCommand" }),
        (PLAYER, "Pause") => plain(if is_heard("pauseCommand") { "pauseCommand" } else { "togglePlayPauseCommand" }),
        (PLAYER, "PlayPause") => plain(match state {
            _ if is_heard("togglePlayPauseCommand") => "togglePlayPauseCommand",
            1 => "pauseCommand",
            _ => "playCommand",
        }),
        (PLAYER, "Seek") => seek_to(at + arg(0)?.number()? as f64 / 1e6),
        (PLAYER, "SetPosition") => {
            // It is for a song that may be over by now.
            if name(0) == format!("{TRACK}/{}", playing.as_ref().map_or(0, |p| p.song)) {
                seek_to(arg(1)?.number()? as f64 / 1e6);
            }
        }
        _ => return None,
    }
    Some(vec![])
}
const INTROSPECTION: &str = r#"<!DOCTYPE node PUBLIC "-//freedesktop//DTD D-BUS Object Introspection 1.0//EN" "http://www.freedesktop.org/standards/dbus/1.0/introspect.dtd">
<node>
<interface name="org.freedesktop.DBus.Properties">
<method name="Get"><arg type="s" direction="in"/><arg type="s" direction="in"/><arg type="v" direction="out"/></method>
<method name="GetAll"><arg type="s" direction="in"/><arg type="a{sv}" direction="out"/></method>
<method name="Set"><arg type="s" direction="in"/><arg type="s" direction="in"/><arg type="v" direction="in"/></method>
<signal name="PropertiesChanged"><arg type="s"/><arg type="a{sv}"/><arg type="as"/></signal>
</interface>
<interface name="org.mpris.MediaPlayer2">
<method name="Raise"/><method name="Quit"/>
<property name="CanQuit" type="b" access="read"/><property name="CanRaise" type="b" access="read"/><property name="HasTrackList" type="b" access="read"/>
<property name="Identity" type="s" access="read"/><property name="DesktopEntry" type="s" access="read"/>
<property name="SupportedUriSchemes" type="as" access="read"/><property name="SupportedMimeTypes" type="as" access="read"/>
</interface>
<interface name="org.mpris.MediaPlayer2.Player">
<method name="Next"/><method name="Previous"/><method name="Pause"/><method name="PlayPause"/><method name="Stop"/><method name="Play"/>
<method name="Seek"><arg name="Offset" type="x" direction="in"/></method>
<method name="SetPosition"><arg name="TrackId" type="o" direction="in"/><arg name="Position" type="x" direction="in"/></method>
<signal name="Seeked"><arg name="Position" type="x"/></signal>
<property name="PlaybackStatus" type="s" access="read"/><property name="LoopStatus" type="s" access="readwrite"/><property name="Rate" type="d" access="readwrite"/>
<property name="Shuffle" type="b" access="readwrite"/><property name="Metadata" type="a{sv}" access="read"/><property name="Volume" type="d" access="read"/>
<property name="Position" type="x" access="read"/><property name="MinimumRate" type="d" access="read"/><property name="MaximumRate" type="d" access="read"/>
<property name="CanGoNext" type="b" access="read"/><property name="CanGoPrevious" type="b" access="read"/><property name="CanPlay" type="b" access="read"/>
<property name="CanPause" type="b" access="read"/><property name="CanSeek" type="b" access="read"/><property name="CanControl" type="b" access="read"/>
</interface>
</node>"#;

pub fn register(syms: &mut HashMap<&'static str, usize>) {
    let define = |name: &str, parent: &str| define_class(name, class(parent) as *const _);
    let c = define("MPRemoteCommand", "NSObject");
    property(c, "enabled", Kind::Int, Some("isEnabled"), 1);
    methods(c as Id, &[
        ("init", command_init as P),
        ("addTarget:action:", command_add as P),
        ("addTargetWithHandler:", command_block as P),
        ("removeTarget:", command_remove as P),
        ("removeTarget:action:", command_remove_action as P),
    ]);
    obuntu_abi_foundation::payload::override_method(c, "setEnabled:", command_enable as P);
    let more: [(&str, &str, Kind); 9] = [
        ("MPSkipIntervalCommand", "preferredIntervals", Kind::Copy),
        ("MPChangePlaybackPositionCommand", "", Kind::Int),
        ("MPChangePlaybackRateCommand", "supportedPlaybackRates", Kind::Copy),
        ("MPChangeRepeatModeCommand", "currentRepeatType", Kind::Int),
        ("MPChangeShuffleModeCommand", "currentShuffleType", Kind::Int),
        ("MPRatingCommand", "minimumRating", Kind::Int),
        ("MPRatingCommand", "maximumRating", Kind::Int),
        ("MPFeedbackCommand", "active", Kind::Int),
        ("MPFeedbackCommand", "localizedTitle", Kind::Copy),
    ];
    for (name, key, kind) in more {
        let c = if class(name).is_null() { define(name, "MPRemoteCommand") } else { class(name) as *mut _ };
        match key {
            "" => {}
            "active" => property(c, key, kind, Some("isActive"), 0),
            // Numbers with a fraction, unlike all else here.
            "minimumRating" | "maximumRating" => property(c, key, Kind::Real, None, 0),
            _ => property(c, key, kind, None, 0),
        }
    }
    let c = define("MPRemoteCommandEvent", "NSObject");
    property(c, "command", Kind::Strong, None, 0);
    property(c, "timestamp", Kind::Real, None, 0);
    for (name, key, kind) in [
        ("MPSkipIntervalCommandEvent", "interval", Kind::Real),
        ("MPSeekCommandEvent", "type", Kind::Int),
        ("MPRatingCommandEvent", "rating", Kind::Real),
        ("MPFeedbackCommandEvent", "negative", Kind::Int),
        ("MPChangePlaybackPositionCommandEvent", "positionTime", Kind::Real),
        ("MPChangePlaybackRateCommandEvent", "playbackRate", Kind::Real),
        ("MPChangeRepeatModeCommandEvent", "repeatType", Kind::Int),
        ("MPChangeShuffleModeCommandEvent", "shuffleType", Kind::Int),
    ] {
        let c = define(name, "MPRemoteCommandEvent");
        property(c, key, kind, (key == "negative").then_some("isNegative"), 0);
        if key.ends_with("Type") {
            property(c, if key.starts_with('r') { "preservesRepeatMode" } else { "preservesShuffleMode" }, Kind::Int, None, 1);
        }
    }
    // A rate is a float, not a double, in a command's event.
    extern "C-unwind" fn rate(e: Id, _: Sel) -> f32 {
        f64::from_bits(load(e, "playbackRate")) as f32
    }
    obuntu_abi_foundation::payload::override_method(class("MPChangePlaybackRateCommandEvent") as *mut _, "playbackRate", rate as P);

    let c = subclass("MPRemoteCommandCenter", "NSObject");
    class_methods(c, &[("sharedCommandCenter", center_shared as P)]);
    COMMANDS.iter().for_each(|n| methods(c, &[(n.0, center_command as P)]));
    for (name, m) in [("MPChangeRepeatModeCommand", "setCurrentRepeatType:"), ("MPChangeShuffleModeCommand", "setCurrentShuffleType:")] {
        extern "C-unwind" fn set(c: Id, sel: Sel, v: u64) {
            let repeat = unsafe { std::ffi::CStr::from_ptr(sel) }.to_bytes().starts_with(b"setCurrentRepeat");
            store(c, if repeat { "currentRepeatType" } else { "currentShuffleType" }, Kind::Int, v);
            command_changed(c, sel);
        }
        obuntu_abi_foundation::payload::override_method(class(name) as *mut _, m, set as P);
    }

    let c = define("MPNowPlayingInfoCenter", "NSObject");
    property(c, "nowPlayingInfo", Kind::Copy, None, 0);
    class_methods(c as Id, &[("defaultCenter", info_center as P)]);
    obuntu_abi_foundation::payload::override_method(c, "setNowPlayingInfo:", info_set as P);
    methods(c as Id, &[("playbackState", info_state as P), ("setPlaybackState:", info_set_state as P)]);
    let c = define("MPMediaItemArtwork", "NSObject");
    methods(c as Id, &[("initWithBoundsSize:requestHandler:", artwork_new as P), ("initWithImage:", artwork_of as P), ("imageWithSize:", artwork_image as P), ("bounds", artwork_bounds as P)]);

    crate::publish(syms, &[
        "MPRemoteCommand", "MPSkipIntervalCommand", "MPChangePlaybackPositionCommand", "MPChangePlaybackRateCommand", "MPChangeRepeatModeCommand", "MPChangeShuffleModeCommand",
        "MPRatingCommand", "MPFeedbackCommand", "MPRemoteCommandEvent", "MPSkipIntervalCommandEvent", "MPSeekCommandEvent", "MPRatingCommandEvent", "MPFeedbackCommandEvent",
        "MPChangePlaybackPositionCommandEvent", "MPChangePlaybackRateCommandEvent", "MPChangeRepeatModeCommandEvent", "MPChangeShuffleModeCommandEvent", "MPRemoteCommandCenter",
        "MPNowPlayingInfoCenter", "MPMediaItemArtwork",
    ]);
    crate::constants(syms, &[
        ("_MPMediaItemPropertyTitle", "title"),
        ("_MPMediaItemPropertyArtist", "artist"),
        ("_MPMediaItemPropertyAlbumTitle", "albumTitle"),
        ("_MPMediaItemPropertyAlbumArtist", "albumArtist"),
        ("_MPMediaItemPropertyAlbumTrackNumber", "albumTrackNumber"),
        ("_MPMediaItemPropertyAlbumTrackCount", "albumTrackCount"),
        ("_MPMediaItemPropertyGenre", "genre"),
        ("_MPMediaItemPropertyComposer", "composer"),
        ("_MPMediaItemPropertyPlaybackDuration", "playbackDuration"),
        ("_MPMediaItemPropertyArtwork", "artwork"),
        ("_MPMediaItemPropertyMediaType", "mediaType"),
        ("_MPMediaItemPropertyPersistentID", "persistentID"),
        ("_MPNowPlayingInfoPropertyElapsedPlaybackTime", ELAPSED),
        ("_MPNowPlayingInfoPropertyPlaybackRate", RATE),
    ]);
}
