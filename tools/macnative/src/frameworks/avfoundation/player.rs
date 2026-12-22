//! AVAsset, AVURLAsset, AVAssetTrack, AVPlayerItem, AVPlayer, AVQueuePlayer, AVPlayerLayer,
//! AVAssetReader / AVAssetReaderTrackOutput, and AVAssetWriter / AVAssetWriterInput /
//! AVAssetWriterInputPixelBufferAdaptor.

#![allow(non_snake_case, dead_code, clippy::missing_safety_doc)]

use super::engine::asbd_from_settings;
use super::util::*;
use crate::frameworks::audio::converter::Conv;
use crate::frameworks::audio::ff::{self, AudioDecoder, Demux, MediaKind, StreamInfo};
use crate::frameworks::audio::file as afile;
use crate::frameworks::audio::types::*;
use crate::frameworks::corefoundation::cf::{self, bridge, CFTypeRef};
use crate::frameworks::coregraphics::cg::geom::{CGAffineTransform, CGPoint, CGRect, CGSize};
use crate::frameworks::coremedia::{
    block, clock, cv, format,
    sample::{self, Timing},
    time::{self, CMTime, CMTimeRange},
};
use crate::frameworks::objc;
use crate::frameworks::videotoolbox::session::{self as vt, CbRecord};
use std::collections::VecDeque;
use std::ffi::{c_void, CString};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

// ------------------------------------------------------------------ NSValue (CMTime / CMTimeRange)

static VAL_TIMES: States<Option<CMTime>> = States::new();
static VAL_RANGES: States<Option<CMTimeRange>> = States::new();

unsafe extern "C" fn nsv_make_time(c: u64, _s: u64, t: CMTime) -> u64 {
    let o = send(c, "new", &[]);
    *lock(&VAL_TIMES.of(o)) = Some(t);
    autorelease(o)
}
unsafe extern "C" fn nsv_get_time(this: u64, _s: u64) -> CMTime {
    VAL_TIMES.peek(this).and_then(|s| *lock(&s)).unwrap_or(time::INVALID)
}
unsafe extern "C" fn nsv_make_range(c: u64, _s: u64, r: CMTimeRange) -> u64 {
    let o = send(c, "new", &[]);
    *lock(&VAL_RANGES.of(o)) = Some(r);
    autorelease(o)
}
unsafe extern "C" fn nsv_get_range(this: u64, _s: u64) -> CMTimeRange {
    VAL_RANGES.peek(this).and_then(|s| *lock(&s)).unwrap_or(CMTimeRange { start: time::INVALID, duration: time::ZERO })
}

// ------------------------------------------------------------------ format description from StreamInfo

fn codec_to_fourcc(codec_id: i32, tag: u32) -> u32 {
    match codec_id {
        ff::codec::H264 => format::CODEC_H264,
        ff::codec::HEVC => format::CODEC_HEVC,
        ff::codec::VP9 => format::CODEC_VP9,
        ff::codec::VP8 => format::CODEC_VP8,
        ff::codec::AV1 => format::CODEC_AV1,
        ff::codec::MJPEG => format::CODEC_JPEG,
        ff::codec::AAC => F_AAC,
        ff::codec::MP3 => F_MP3,
        ff::codec::MP2 => F_MP2,
        ff::codec::OPUS => F_OPUS,
        ff::codec::FLAC => F_FLAC,
        ff::codec::ALAC => F_ALAC,
        ff::codec::AC3 => F_AC3,
        ff::codec::EAC3 => F_EAC3,
        ff::codec::PCM_MULAW => F_ULAW,
        ff::codec::PCM_ALAW => F_ALAW,
        _ if (65536..65600).contains(&codec_id) => F_LPCM,
        _ if tag != 0 => tag.swap_bytes(),
        _ => 0,
    }
}

fn stream_format_desc(s: &StreamInfo) -> CFTypeRef {
    match s.kind {
        MediaKind::Video => {
            let sub = codec_to_fourcc(s.codec_id, s.codec_tag);
            let ext = if !s.extradata.is_empty() && (s.codec_id == ff::codec::H264 || s.codec_id == ff::codec::HEVC) {
                let atom_name = if s.codec_id == ff::codec::HEVC { "hvcC" } else { "avcC" };
                let atom = bridge::data_new(&s.extradata, false);
                let ak = bridge::str_new(atom_name, false);
                let atoms = bridge::dict_from(&[ak], &[atom], false);
                let ek = bridge::str_new("SampleDescriptionExtensionAtoms", false);
                let d = bridge::dict_from(&[ek], &[atoms], false);
                cf::release(atom);
                cf::release(ak);
                cf::release(atoms);
                cf::release(ek);
                d
            } else {
                std::ptr::null()
            };
            let mut out: CFTypeRef = std::ptr::null();
            unsafe { format::CMVideoFormatDescriptionCreate(std::ptr::null(), if sub != 0 { sub } else { format::CODEC_H264 }, s.width as i32, s.height as i32, ext, &mut out) };
            if !ext.is_null() {
                cf::release(ext);
            }
            out
        }
        MediaKind::Audio => {
            let fmt_id = codec_to_fourcc(s.codec_id, s.codec_tag);
            let rate = s.sample_rate.max(8000) as f64;
            let ch = s.channels.max(1);
            let asbd = if fmt_id == F_LPCM {
                let bits = if s.bits_per_sample >= 24 { 32 } else { 16 };
                if bits == 16 { Asbd::pcm_s16(rate, ch, true) } else { Asbd::pcm_f32(rate, ch, true) }
            } else {
                Asbd {
                    rate,
                    format_id: if fmt_id != 0 { fmt_id } else { F_AAC },
                    flags: 0,
                    bytes_per_packet: 0,
                    frames_per_packet: if fmt_id == F_MP3 { 1152 } else { 1024 },
                    bytes_per_frame: 0,
                    channels: ch,
                    bits: 0,
                    reserved: 0,
                }
            };
            let mut out: CFTypeRef = std::ptr::null();
            unsafe {
                format::CMAudioFormatDescriptionCreate(
                    std::ptr::null(),
                    &asbd,
                    0,
                    std::ptr::null(),
                    s.extradata.len(),
                    if s.extradata.is_empty() { std::ptr::null() } else { s.extradata.as_ptr() },
                    std::ptr::null(),
                    &mut out,
                )
            };
            out
        }
        MediaKind::Other => std::ptr::null(),
    }
}

// ------------------------------------------------------------------ AVAsset & AVAssetTrack

#[derive(Clone)]
pub struct TrackInfo {
    pub id: i32,
    pub stream_index: usize,
    pub media: &'static str,
    pub width: u32,
    pub height: u32,
    pub fps: f32,
    pub duration: CMTime,
    pub bitrate: f32,
    pub stream: Option<StreamInfo>,
    pub pcm_asbd: Option<Asbd>,
    pub desc: usize,
}

pub struct AssetState {
    pub url: u64,
    pub path: String,
    pub duration: CMTime,
    pub tracks: Vec<u64>,
    pub playable: bool,
    pub readable: bool,
    pub natural_size: CGSize,
}
impl Default for AssetState {
    fn default() -> Self {
        AssetState {
            url: 0,
            path: String::new(),
            duration: time::ZERO,
            tracks: Vec::new(),
            playable: false,
            readable: false,
            natural_size: CGSize { width: 0.0, height: 0.0 },
        }
    }
}
static ASSETS: States<AssetState> = States::new();

#[derive(Default)]
struct TrackObjState {
    asset: u64,
    info: Option<TrackInfo>,
}
static TRACKS: States<TrackObjState> = States::new();

fn url_path(url: u64) -> String {
    if url == 0 {
        return String::new();
    }
    let p = text(send(url, "path", &[]));
    if !p.is_empty() {
        return p;
    }
    let s = text(send(url, "absoluteString", &[]));
    s.strip_prefix("file://").unwrap_or(&s).to_string()
}

fn load_asset(this: u64, url: u64) {
    let path = url_path(url);
    retain(url);
    let mut duration = time::ZERO;
    let mut tracks = Vec::new();
    let mut natural = CGSize { width: 0.0, height: 0.0 };
    let mut ok = false;

    if !path.is_empty() {
        if let Some(d) = Demux::open(&path) {
            ok = true;
            if d.duration_us > 0 {
                duration = CMTime::new(d.duration_us, 1_000_000);
            }
            for s in &d.streams {
                let media = match s.kind {
                    MediaKind::Video => "vide",
                    MediaKind::Audio => "soun",
                    MediaKind::Other => continue,
                };
                let tb_den = s.time_base.den.max(1);
                let tb_num = s.time_base.num.max(1) as i64;
                let tr_dur = if s.duration > 0 {
                    CMTime::new(s.duration.saturating_mul(tb_num), tb_den)
                } else {
                    duration
                };
                if tr_dur.seconds() > duration.seconds() {
                    duration = tr_dur;
                }
                if s.kind == MediaKind::Video && s.width > 0 && s.height > 0 && natural.width == 0.0 {
                    natural = CGSize { width: s.width as f64, height: s.height as f64 };
                }
                let fps = if s.frame_rate.den > 0 && s.frame_rate.num > 0 {
                    s.frame_rate.num as f32 / s.frame_rate.den as f32
                } else if s.kind == MediaKind::Video {
                    30.0
                } else {
                    0.0
                };
                let desc = stream_format_desc(s) as usize;
                let tr = send(cls("AVAssetTrack"), "new", &[]);
                {
                    let ts = TRACKS.of(tr);
                    let mut tg = lock(&ts);
                    tg.asset = this;
                    tg.info = Some(TrackInfo {
                        id: (s.index + 1) as i32,
                        stream_index: s.index,
                        media,
                        width: s.width,
                        height: s.height,
                        fps,
                        duration: tr_dur,
                        bitrate: s.bit_rate.max(0) as f32,
                        stream: Some(s.clone()),
                        pcm_asbd: None,
                        desc,
                    });
                }
                tracks.push(tr);
            }
        } else if url != 0 {
            // Fallback for pure WAV/AIFF/CAF when libavformat is absent.
            let mut ext = 0u64;
            if unsafe { afile::ExtAudioFileOpenURL(url as CFTypeRef, &mut ext) } == 0 {
                ok = true;
                let mut ffmt = Asbd::default();
                let mut sz = std::mem::size_of::<Asbd>() as u32;
                unsafe { afile::ExtAudioFileGetProperty(ext, fourcc(b"ffmt"), &mut sz, &mut ffmt as *mut Asbd as *mut u8) };
                let mut frames = 0i64;
                let mut fsz = 8u32;
                unsafe { afile::ExtAudioFileGetProperty(ext, fourcc(b"#frm"), &mut fsz, &mut frames as *mut i64 as *mut u8) };
                unsafe { afile::ExtAudioFileDispose(ext) };
                let rate = ffmt.rate.max(8000.0) as i32;
                duration = CMTime::new(frames, rate);
                let mut desc: CFTypeRef = std::ptr::null();
                unsafe { format::CMAudioFormatDescriptionCreate(std::ptr::null(), &ffmt, 0, std::ptr::null(), 0, std::ptr::null(), std::ptr::null(), &mut desc) };
                let tr = send(cls("AVAssetTrack"), "new", &[]);
                {
                    let ts = TRACKS.of(tr);
                    let mut tg = lock(&ts);
                    tg.asset = this;
                    tg.info = Some(TrackInfo {
                        id: 1,
                        stream_index: 0,
                        media: "soun",
                        width: 0,
                        height: 0,
                        fps: 0.0,
                        duration,
                        bitrate: (ffmt.bytes_per_frame as f32) * (ffmt.rate as f32) * 8.0,
                        stream: None,
                        pcm_asbd: Some(ffmt),
                        desc: desc as usize,
                    });
                }
                tracks.push(tr);
            }
        }
    }

    let st = ASSETS.of(this);
    let mut g = lock(&st);
    g.url = url;
    g.path = path;
    g.duration = duration;
    g.tracks = tracks;
    g.playable = ok;
    g.readable = ok;
    g.natural_size = natural;
}

unsafe extern "C" fn as_init_url(this: u64, _s: u64, url: u64, _opts: u64) -> u64 {
    load_asset(this, url);
    this
}
unsafe extern "C" fn as_make_url(c: u64, _s: u64, url: u64) -> u64 {
    let target = if c == cls("AVAsset") { cls("AVURLAsset") } else { c };
    autorelease(as_init_url(send(target, "alloc", &[]), 0, url, 0))
}
unsafe extern "C" fn as_make_url_opts(c: u64, _s: u64, url: u64, opts: u64) -> u64 {
    autorelease(as_init_url(send(c, "alloc", &[]), 0, url, opts))
}
unsafe extern "C" fn as_url(this: u64, _s: u64) -> u64 {
    lock(&ASSETS.of(this)).url
}
unsafe extern "C" fn as_duration(this: u64, _s: u64) -> CMTime {
    lock(&ASSETS.of(this)).duration
}
unsafe extern "C" fn as_tracks(this: u64, _s: u64) -> u64 {
    ns_array(&lock(&ASSETS.of(this)).tracks.clone())
}
unsafe extern "C" fn as_tracks_media(this: u64, _s: u64, media: u64) -> u64 {
    let want = text(media);
    let all = lock(&ASSETS.of(this)).tracks.clone();
    let hit: Vec<u64> = all
        .into_iter()
        .filter(|t| TRACKS.peek(*t).and_then(|s| lock(&s).info.as_ref().map(|i| i.media == want)).unwrap_or(false))
        .collect();
    ns_array(&hit)
}
unsafe extern "C" fn as_playable(this: u64, _s: u64) -> u64 {
    u64::from(lock(&ASSETS.of(this)).playable)
}
unsafe extern "C" fn as_readable(this: u64, _s: u64) -> u64 {
    u64::from(lock(&ASSETS.of(this)).readable)
}
unsafe extern "C" fn as_protected(_this: u64, _s: u64) -> u64 {
    0
}
unsafe extern "C" fn as_pref_rate(_this: u64, _s: u64) -> f32 {
    1.0
}
unsafe extern "C" fn as_pref_vol(_this: u64, _s: u64) -> f32 {
    1.0
}
unsafe extern "C" fn as_natural_size(this: u64, _s: u64) -> CGSize {
    lock(&ASSETS.of(this)).natural_size
}
unsafe extern "C" fn as_load_async(_this: u64, _s: u64, _keys: u64, handler: u64) {
    if handler != 0 {
        let b = copy_block(handler);
        run_on(0, move || call_block(b, &[]));
    }
}
/// AVKeyValueStatusLoaded = 2, AVKeyValueStatusFailed = 3.
unsafe extern "C" fn as_status_key(this: u64, _s: u64, _key: u64, err: u64) -> i64 {
    if lock(&ASSETS.of(this)).readable {
        2
    } else {
        set_error(err, "AVFoundationErrorDomain", -11800, "The media file could not be opened.");
        3
    }
}

// ---- AVAssetTrack
unsafe extern "C" fn tr_asset(this: u64, _s: u64) -> u64 {
    lock(&TRACKS.of(this)).asset
}
unsafe extern "C" fn tr_id(this: u64, _s: u64) -> i32 {
    lock(&TRACKS.of(this)).info.as_ref().map(|i| i.id).unwrap_or(0)
}
unsafe extern "C" fn tr_media(this: u64, _s: u64) -> u64 {
    ns(lock(&TRACKS.of(this)).info.as_ref().map(|i| i.media).unwrap_or(""))
}
unsafe extern "C" fn tr_size(this: u64, _s: u64) -> CGSize {
    lock(&TRACKS.of(this))
        .info
        .as_ref()
        .map(|i| CGSize { width: i.width as f64, height: i.height as f64 })
        .unwrap_or(CGSize { width: 0.0, height: 0.0 })
}
unsafe extern "C" fn tr_fps(this: u64, _s: u64) -> f32 {
    lock(&TRACKS.of(this)).info.as_ref().map(|i| i.fps).unwrap_or(0.0)
}
unsafe extern "C" fn tr_rate(this: u64, _s: u64) -> f32 {
    lock(&TRACKS.of(this)).info.as_ref().map(|i| i.bitrate).unwrap_or(0.0)
}
unsafe extern "C" fn tr_range(this: u64, _s: u64) -> CMTimeRange {
    let dur = lock(&TRACKS.of(this)).info.as_ref().map(|i| i.duration).unwrap_or(time::ZERO);
    CMTimeRange { start: time::ZERO, duration: dur }
}
unsafe extern "C" fn tr_descs(this: u64, _s: u64) -> u64 {
    let d = lock(&TRACKS.of(this)).info.as_ref().map(|i| i.desc as u64).unwrap_or(0);
    if d == 0 { ns_array(&[]) } else { ns_array(&[d]) }
}
unsafe extern "C" fn tr_enabled(_this: u64, _s: u64) -> u64 {
    1
}
unsafe extern "C" fn tr_transform(_this: u64, _s: u64) -> CGAffineTransform {
    CGAffineTransform { a: 1.0, b: 0.0, c: 0.0, d: 1.0, tx: 0.0, ty: 0.0 }
}

// ------------------------------------------------------------------ AVPlayerItem, AVPlayer, AVPlayerLayer

struct ItemState {
    asset: u64,
    status: i64, // 0 unknown, 1 readyToPlay, 2 failed
    error: u64,
    player: u64,
    cur_time: CMTime,
}
impl Default for ItemState {
    fn default() -> Self {
        ItemState { asset: 0, status: 0, error: 0, player: 0, cur_time: time::ZERO }
    }
}
static ITEMS: States<ItemState> = States::new();

unsafe extern "C" fn pi_init_asset(this: u64, _s: u64, asset: u64) -> u64 {
    retain(asset);
    let ok = ASSETS.peek(asset).map(|s| lock(&s).playable).unwrap_or(false);
    let st = ITEMS.of(this);
    let mut g = lock(&st);
    g.asset = asset;
    if ok {
        g.status = 1;
    } else {
        g.status = 2;
        g.error = make_error("AVFoundationErrorDomain", -11800, "Asset is not playable.");
    }
    this
}
unsafe extern "C" fn pi_make_asset(c: u64, _s: u64, asset: u64) -> u64 {
    autorelease(pi_init_asset(send(c, "alloc", &[]), 0, asset))
}
unsafe extern "C" fn pi_init_url(this: u64, _s: u64, url: u64) -> u64 {
    let asset = as_make_url(cls("AVURLAsset"), 0, url);
    pi_init_asset(this, 0, asset)
}
unsafe extern "C" fn pi_make_url(c: u64, _s: u64, url: u64) -> u64 {
    autorelease(pi_init_url(send(c, "alloc", &[]), 0, url))
}
unsafe extern "C" fn pi_asset(this: u64, _s: u64) -> u64 {
    lock(&ITEMS.of(this)).asset
}
unsafe extern "C" fn pi_status(this: u64, _s: u64) -> i64 {
    lock(&ITEMS.of(this)).status
}
unsafe extern "C" fn pi_error(this: u64, _s: u64) -> u64 {
    lock(&ITEMS.of(this)).error
}
unsafe extern "C" fn pi_duration(this: u64, _s: u64) -> CMTime {
    let a = lock(&ITEMS.of(this)).asset;
    if a != 0 { as_duration(a, 0) } else { time::ZERO }
}
unsafe extern "C" fn pi_size(this: u64, _s: u64) -> CGSize {
    let a = lock(&ITEMS.of(this)).asset;
    if a != 0 { as_natural_size(a, 0) } else { CGSize { width: 0.0, height: 0.0 } }
}
unsafe extern "C" fn pi_tracks(this: u64, _s: u64) -> u64 {
    let a = lock(&ITEMS.of(this)).asset;
    if a != 0 { as_tracks(a, 0) } else { ns_array(&[]) }
}
unsafe extern "C" fn pi_current_time(this: u64, _s: u64) -> CMTime {
    let (player, t) = {
        let st = ITEMS.of(this);
        let g = lock(&st);
        (g.player, g.cur_time)
    };
    if player != 0 { pl_current_time(player, 0) } else { t }
}
unsafe extern "C" fn pi_seek(this: u64, _s: u64, t: CMTime) {
    pi_seek_cb(this, 0, t, 0);
}
unsafe extern "C" fn pi_seek_cb(this: u64, _s: u64, t: CMTime, cb: u64) {
    let player = {
        let st = ITEMS.of(this);
        let mut g = lock(&st);
        g.cur_time = t;
        g.player
    };
    if player != 0 {
        pl_seek_cb(player, 0, t, cb);
    } else if cb != 0 {
        let b = copy_block(cb);
        run_on(0, move || call_block(b, &[1]));
    }
}
unsafe extern "C" fn pi_seek_tol_cb(this: u64, _s: u64, t: CMTime, _before: CMTime, _after: CMTime, cb: u64) {
    pi_seek_cb(this, 0, t, cb);
}

struct PlayerState {
    items: VecDeque<u64>,
    current: u64,
    sync: u64,
    audio_ren: u64,
    disp_layer: u64,
    layers: Vec<u64>,
    rate: f32,
    volume: f32,
    muted: bool,
    action_at_end: i64, // 0 advance, 1 pause, 2 none
    pump_stop: Option<Arc<AtomicBool>>,
}
impl Default for PlayerState {
    fn default() -> Self {
        PlayerState {
            items: VecDeque::new(),
            current: 0,
            sync: 0,
            audio_ren: 0,
            disp_layer: 0,
            layers: Vec::new(),
            rate: 0.0,
            volume: 1.0,
            muted: false,
            action_at_end: 1,
            pump_stop: None,
        }
    }
}
static PLAYERS: States<PlayerState> = States::new();

fn ensure_player_pipeline(this: u64) -> (u64, u64, u64) {
    let st = PLAYERS.of(this);
    let mut g = lock(&st);
    if g.sync == 0 {
        let sync = send(cls("AVSampleBufferRenderSynchronizer"), "new", &[]);
        let ar = send(cls("AVSampleBufferAudioRenderer"), "new", &[]);
        let dl = send(cls("AVSampleBufferDisplayLayer"), "new", &[]);
        send(sync, "addRenderer:", &[ar]);
        send(sync, "addRenderer:", &[dl]);
        g.sync = sync;
        g.audio_ren = ar;
        g.disp_layer = dl;
    }
    (g.sync, g.audio_ren, g.disp_layer)
}

fn stop_player_pump(this: u64) {
    if let Some(stop) = lock(&PLAYERS.of(this)).pump_stop.take() {
        stop.store(true, Ordering::SeqCst);
    }
}

fn start_player_pump(this: u64, start_sec: f64) {
    stop_player_pump(this);
    let (sync, ar, dl) = ensure_player_pipeline(this);
    send(ar, "flush", &[]);
    send(dl, "flush", &[]);

    let (item, asset) = {
        let st = PLAYERS.of(this);
        let g = lock(&st);
        let it = g.current;
        let a = if it != 0 { lock(&ITEMS.of(it)).asset } else { 0 };
        (it, a)
    };
    if item == 0 || asset == 0 {
        return;
    }
    let (path, tracks) = {
        let ast = ASSETS.of(asset);
        let ag = lock(&ast);
        (ag.path.clone(), ag.tracks.clone())
    };
    if path.is_empty() {
        return;
    }
    let stop = Arc::new(AtomicBool::new(false));
    lock(&PLAYERS.of(this)).pump_stop = Some(stop.clone());

    std::thread::Builder::new()
        .name("obuntu-avplayer".into())
        .spawn(move || {
            crate::frameworks::tsd::ensure();
            let tb = send(sync, "timebase", &[]) as CFTypeRef;
            if let Some(mut d) = Demux::open(&path) {
                if start_sec > 0.001 {
                    if let Some(first) = d.streams.first() {
                        let ts = (start_sec * first.time_base.den.max(1) as f64 / first.time_base.num.max(1) as f64) as i64;
                        d.seek(first.index, ts);
                    }
                }
                let mut descs: Vec<(usize, MediaKind, i32, CFTypeRef)> = Vec::new();
                for tr in &tracks {
                    if let Some(ts) = TRACKS.peek(*tr) {
                        if let Some(info) = &lock(&ts).info {
                            if let Some(st_info) = &info.stream {
                                descs.push((
                                    info.stream_index,
                                    st_info.kind,
                                    st_info.time_base.den.max(1),
                                    info.desc as CFTypeRef,
                                ));
                            }
                        }
                    }
                }
                while !stop.load(Ordering::SeqCst) {
                    // Throttle slightly ahead of the timebase so we don't buffer an entire movie at once.
                    let now_s = if tb.is_null() { 0.0 } else { unsafe { clock::CMTimebaseGetTime(tb).seconds() } };
                    let Some(pkt) = d.read() else { break };
                    let Some((_, kind, den, desc)) = descs.iter().find(|(i, ..)| *i == pkt.stream).copied() else {
                        continue;
                    };
                    if desc.is_null() {
                        continue;
                    }
                    let blk = block::from_bytes(&pkt.data);
                    let pts_ticks = if pkt.pts == i64::MIN { 0 } else { pkt.pts };
                    let dts_ticks = if pkt.dts == i64::MIN { pts_ticks } else { pkt.dts };
                    let num = d.streams.get(pkt.stream).map(|s| s.time_base.num.max(1) as i64).unwrap_or(1);
                    let pts = CMTime::new(pts_ticks.saturating_mul(num), den);
                    if pts.seconds() < start_sec - 0.5 && kind == MediaKind::Audio {
                        cf::release(blk);
                        continue;
                    }
                    while !stop.load(Ordering::SeqCst) && pts.seconds() > now_s + 1.5 {
                        std::thread::sleep(std::time::Duration::from_millis(15));
                        // mirror display layer contents onto attached AVPlayerLayers while waiting
                        mirror_player_layers(this, dl);
                        let cur = if tb.is_null() { 0.0 } else { unsafe { clock::CMTimebaseGetTime(tb).seconds() } };
                        if pts.seconds() <= cur + 1.5 {
                            break;
                        }
                    }
                    let timing = Timing {
                        duration: CMTime::new(pkt.duration.max(1).saturating_mul(num), den),
                        pts,
                        dts: CMTime::new(dts_ticks.saturating_mul(num), den),
                    };
                    let mut sb: CFTypeRef = std::ptr::null();
                    let sz = pkt.data.len();
                    unsafe { sample::CMSampleBufferCreateReady(std::ptr::null(), blk, desc, 1, 1, &timing, 1, &sz, &mut sb) };
                    cf::release(blk);
                    if !sb.is_null() {
                        match kind {
                            MediaKind::Audio => {
                                send(ar, "enqueueSampleBuffer:", &[sb as u64]);
                            }
                            MediaKind::Video => {
                                send(dl, "enqueueSampleBuffer:", &[sb as u64]);
                            }
                            MediaKind::Other => {}
                        }
                        cf::release(sb);
                    }
                    mirror_player_layers(this, dl);
                }
            } else {
                // Pure WAV/AIFF/CAF fallback via ExtAudioFile
                let url = lock(&ASSETS.of(asset)).url;
                let mut ext = 0u64;
                if url != 0 && unsafe { afile::ExtAudioFileOpenURL(url as CFTypeRef, &mut ext) } == 0 {
                    let mut ffmt = Asbd::default();
                    let mut sz = std::mem::size_of::<Asbd>() as u32;
                    unsafe { afile::ExtAudioFileGetProperty(ext, fourcc(b"ffmt"), &mut sz, &mut ffmt as *mut Asbd as *mut u8) };
                    let rate = ffmt.rate.max(8000.0) as u32;
                    let ch = ffmt.channels.clamp(1, 2);
                    let client = Asbd::pcm_f32(rate as f64, ch, true);
                    unsafe { afile::ExtAudioFileSetProperty(ext, fourcc(b"cfmt"), std::mem::size_of::<Asbd>() as u32, &client as *const Asbd as *const u8) };
                    let mut start_frame = (start_sec.max(0.0) * rate as f64) as i64;
                    if start_frame > 0 {
                        unsafe { afile::ExtAudioFileSeek(ext, start_frame) };
                    }
                    let mut desc: CFTypeRef = std::ptr::null();
                    unsafe { format::CMAudioFormatDescriptionCreate(std::ptr::null(), &client, 0, std::ptr::null(), 0, std::ptr::null(), std::ptr::null(), &mut desc) };
                    let mut abl = OwnedAbl::new(1, ch, 1024 * ch as usize * 4);
                    while !stop.load(Ordering::SeqCst) {
                        let mut nf = 1024u32;
                        abl.reset_sizes(1024 * ch as usize * 4, ch);
                        if unsafe { afile::ExtAudioFileRead(ext, &mut nf, abl.as_ptr()) } != 0 || nf == 0 {
                            break;
                        }
                        let byte_len = nf as usize * ch as usize * 4;
                        let ptr = unsafe { (*abl.as_ptr()).first.data };
                        let bytes = unsafe { std::slice::from_raw_parts(ptr, byte_len) };
                        let blk = block::from_bytes(bytes);
                        let timing = Timing {
                            duration: CMTime::new(1, rate as i32),
                            pts: CMTime::new(start_frame, rate as i32),
                            dts: time::INVALID,
                        };
                        let mut sb: CFTypeRef = std::ptr::null();
                        unsafe { sample::CMSampleBufferCreateReady(std::ptr::null(), blk, desc, nf as i64, 1, &timing, 0, std::ptr::null(), &mut sb) };
                        cf::release(blk);
                        if !sb.is_null() {
                            send(ar, "enqueueSampleBuffer:", &[sb as u64]);
                            cf::release(sb);
                        }
                        start_frame += nf as i64;
                    }
                    cf::release(desc);
                    unsafe { afile::ExtAudioFileDispose(ext) };
                }
            }

            // Wait until playback reaches the asset duration before firing end-of-item notification.
            let dur_s = unsafe { pi_duration(item, 0) }.seconds();
            while !stop.load(Ordering::SeqCst) {
                mirror_player_layers(this, dl);
                let rate = if tb.is_null() { 0.0 } else { unsafe { clock::CMTimebaseGetRate(tb) } };
                let now_s = if tb.is_null() { dur_s } else { unsafe { clock::CMTimebaseGetTime(tb).seconds() } };
                if dur_s <= 0.0 || (rate > 0.0 && now_s >= dur_s) {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(15));
            }
            if !stop.load(Ordering::SeqCst) {
                mirror_player_layers(this, dl);
                post_notification("AVPlayerItemDidPlayToEndTimeNotification", item, 0);
                let action = lock(&PLAYERS.of(this)).action_at_end;
                if action == 0 {
                    unsafe { pl_advance(this, 0) };
                } else if action == 1 {
                    unsafe { pl_pause(this, 0) };
                }
            }
        })
        .ok();
}

fn mirror_player_layers(player: u64, disp_layer: u64) {
    let contents = send(disp_layer, "contents", &[]);
    if contents == 0 {
        return;
    }
    let layers = PLAYERS.peek(player).map(|s| lock(&s).layers.clone()).unwrap_or_default();
    for l in layers {
        send(l, "setContents:", &[contents]);
    }
}

unsafe extern "C" fn pl_init(this: u64, _s: u64) -> u64 {
    ensure_player_pipeline(this);
    this
}
unsafe extern "C" fn pl_init_item(this: u64, _s: u64, item: u64) -> u64 {
    ensure_player_pipeline(this);
    pl_replace(this, 0, item);
    this
}
unsafe extern "C" fn pl_make_item(c: u64, _s: u64, item: u64) -> u64 {
    autorelease(pl_init_item(send(c, "alloc", &[]), 0, item))
}
unsafe extern "C" fn pl_init_url(this: u64, _s: u64, url: u64) -> u64 {
    let item = pi_make_url(cls("AVPlayerItem"), 0, url);
    pl_init_item(this, 0, item)
}
unsafe extern "C" fn pl_make_url(c: u64, _s: u64, url: u64) -> u64 {
    autorelease(pl_init_url(send(c, "alloc", &[]), 0, url))
}
unsafe extern "C" fn pl_replace(this: u64, _s: u64, item: u64) {
    stop_player_pump(this);
    let (sync, ar, dl) = ensure_player_pipeline(this);
    send(ar, "flush", &[]);
    send(dl, "flush", &[]);
    let tb = send(sync, "timebase", &[]) as CFTypeRef;
    clock::CMTimebaseSetTime(tb, time::ZERO);
    let rate = {
        let st = PLAYERS.of(this);
        let mut g = lock(&st);
        if g.current != 0 {
            lock(&ITEMS.of(g.current)).player = 0;
            release(g.current);
        }
        retain(item);
        g.current = item;
        if item != 0 && !g.items.contains(&item) {
            retain(item);
            g.items.push_front(item);
        }
        g.rate
    };
    if item != 0 {
        lock(&ITEMS.of(item)).player = this;
        if rate > 0.0 {
            start_player_pump(this, 0.0);
        }
    }
}
unsafe extern "C" fn pl_current_item(this: u64, _s: u64) -> u64 {
    lock(&PLAYERS.of(this)).current
}
unsafe extern "C" fn pl_play(this: u64, _s: u64) {
    pl_set_rate(this, 0, 1.0);
}
unsafe extern "C" fn pl_pause(this: u64, _s: u64) {
    pl_set_rate(this, 0, 0.0);
}
unsafe extern "C" fn pl_rate(this: u64, _s: u64) -> f32 {
    lock(&PLAYERS.of(this)).rate
}
unsafe extern "C" fn pl_set_rate(this: u64, _s: u64, rate: f32) {
    let (sync, _, _) = ensure_player_pipeline(this);
    let tb = send(sync, "timebase", &[]) as CFTypeRef;
    let cur_sec = clock::CMTimebaseGetTime(tb).seconds().max(0.0);
    let need_pump = {
        let st = PLAYERS.of(this);
        let mut g = lock(&st);
        g.rate = rate;
        rate > 0.0 && g.pump_stop.is_none() && g.current != 0
    };
    if need_pump {
        start_player_pump(this, cur_sec);
    }
    let imp = objc::find_method_imp(sync, objc::selector("setRate:"));
    if imp != 0 {
        let f: extern "C" fn(u64, u64, f32) = std::mem::transmute(imp);
        f(sync, objc::selector("setRate:"), rate);
    }
}
unsafe extern "C" fn pl_vol(this: u64, _s: u64) -> f32 {
    lock(&PLAYERS.of(this)).volume
}
unsafe extern "C" fn pl_set_vol(this: u64, _s: u64, v: f32) {
    let (_, ar, _) = ensure_player_pipeline(this);
    let vc = v.clamp(0.0, 1.0);
    lock(&PLAYERS.of(this)).volume = vc;
    let imp = objc::find_method_imp(ar, objc::selector("setVolume:"));
    if imp != 0 {
        let f: extern "C" fn(u64, u64, f32) = std::mem::transmute(imp);
        f(ar, objc::selector("setVolume:"), vc);
    }
}
unsafe extern "C" fn pl_muted(this: u64, _s: u64) -> u64 {
    u64::from(lock(&PLAYERS.of(this)).muted)
}
unsafe extern "C" fn pl_set_muted(this: u64, _s: u64, m: u64) {
    let (_, ar, _) = ensure_player_pipeline(this);
    let mv = m & 0xff != 0;
    lock(&PLAYERS.of(this)).muted = mv;
    send(ar, "setMuted:", &[u64::from(mv)]);
}
unsafe extern "C" fn pl_status(this: u64, _s: u64) -> i64 {
    let cur = lock(&PLAYERS.of(this)).current;
    if cur == 0 { 1 } else { pi_status(cur, 0) }
}
unsafe extern "C" fn pl_error(this: u64, _s: u64) -> u64 {
    let cur = lock(&PLAYERS.of(this)).current;
    if cur == 0 { 0 } else { pi_error(cur, 0) }
}
/// AVPlayerTimeControlStatusPaused = 0, Waiting = 1, Playing = 2.
unsafe extern "C" fn pl_time_status(this: u64, _s: u64) -> i64 {
    if lock(&PLAYERS.of(this)).rate > 0.0 { 2 } else { 0 }
}
unsafe extern "C" fn pl_current_time(this: u64, _s: u64) -> CMTime {
    let (sync, _, _) = ensure_player_pipeline(this);
    let tb = send(sync, "timebase", &[]) as CFTypeRef;
    clock::CMTimebaseGetTime(tb)
}
unsafe extern "C" fn pl_seek(this: u64, _s: u64, t: CMTime) {
    pl_seek_cb(this, 0, t, 0);
}
unsafe extern "C" fn pl_seek_cb(this: u64, _s: u64, t: CMTime, cb: u64) {
    let (sync, _, _) = ensure_player_pipeline(this);
    let tb = send(sync, "timebase", &[]) as CFTypeRef;
    clock::CMTimebaseSetTime(tb, t);
    let (cur, rate) = {
        let st = PLAYERS.of(this);
        let g = lock(&st);
        (g.current, g.rate)
    };
    if cur != 0 {
        lock(&ITEMS.of(cur)).cur_time = t;
        start_player_pump(this, t.seconds().max(0.0));
        if rate == 0.0 {
            stop_player_pump(this);
        }
        post_notification("AVPlayerItemTimeJumpedNotification", cur, 0);
    }
    if cb != 0 {
        let b = copy_block(cb);
        run_on(0, move || call_block(b, &[1]));
    }
}
unsafe extern "C" fn pl_seek_tol_cb(this: u64, _s: u64, t: CMTime, _b: CMTime, _a: CMTime, cb: u64) {
    pl_seek_cb(this, 0, t, cb);
}
unsafe extern "C" fn pl_add_periodic(this: u64, _s: u64, iv: CMTime, q: u64, b: u64) -> u64 {
    let (sync, _, _) = ensure_player_pipeline(this);
    let sel = objc::selector("addPeriodicTimeObserverForInterval:queue:usingBlock:");
    let imp = objc::find_method_imp(sync, sel);
    if imp == 0 {
        return 0;
    }
    let f: extern "C" fn(u64, u64, CMTime, u64, u64) -> u64 = std::mem::transmute(imp);
    f(sync, sel, iv, q, b)
}
unsafe extern "C" fn pl_add_boundary(this: u64, _s: u64, times: u64, q: u64, b: u64) -> u64 {
    let (sync, _, _) = ensure_player_pipeline(this);
    send(sync, "addBoundaryTimeObserverForTimes:queue:usingBlock:", &[times, q, b])
}
unsafe extern "C" fn pl_rem_observer(this: u64, _s: u64, tok: u64) {
    let (sync, _, _) = ensure_player_pipeline(this);
    send(sync, "removeTimeObserver:", &[tok]);
}
unsafe extern "C" fn pl_action_end(this: u64, _s: u64) -> i64 {
    lock(&PLAYERS.of(this)).action_at_end
}
unsafe extern "C" fn pl_set_action_end(this: u64, _s: u64, a: i64) {
    lock(&PLAYERS.of(this)).action_at_end = a;
}

// ---- AVQueuePlayer
unsafe extern "C" fn qp_init_items(this: u64, _s: u64, arr: u64) -> u64 {
    ensure_player_pipeline(this);
    let items = array_items(arr);
    {
        let st = PLAYERS.of(this);
        let mut g = lock(&st);
        g.action_at_end = 0; // advance
        for it in &items {
            retain(*it);
            g.items.push_back(*it);
        }
    }
    if let Some(&first) = items.first() {
        pl_replace(this, 0, first);
    }
    this
}
unsafe extern "C" fn qp_make_items(c: u64, _s: u64, arr: u64) -> u64 {
    autorelease(qp_init_items(send(c, "alloc", &[]), 0, arr))
}
unsafe extern "C" fn qp_items(this: u64, _s: u64) -> u64 {
    let v: Vec<u64> = lock(&PLAYERS.of(this)).items.iter().copied().collect();
    ns_array(&v)
}
unsafe extern "C" fn qp_insert(this: u64, _s: u64, item: u64, after: u64) {
    if item == 0 {
        return;
    }
    retain(item);
    let mut set_cur = false;
    {
        let st = PLAYERS.of(this);
        let mut g = lock(&st);
        if g.items.contains(&item) {
            release(item);
            return;
        }
        if after == 0 {
            g.items.push_back(item);
        } else if let Some(pos) = g.items.iter().position(|x| *x == after) {
            g.items.insert(pos + 1, item);
        } else {
            g.items.push_back(item);
        }
        if g.current == 0 {
            set_cur = true;
        }
    }
    if set_cur {
        pl_replace(this, 0, item);
    }
}
unsafe extern "C" fn qp_remove(this: u64, _s: u64, item: u64) {
    let advance = {
        let st = PLAYERS.of(this);
        let mut g = lock(&st);
        if let Some(p) = g.items.iter().position(|x| *x == item) {
            g.items.remove(p);
            release(item);
        }
        g.current == item
    };
    if advance {
        let next = lock(&PLAYERS.of(this)).items.front().copied().unwrap_or(0);
        pl_replace(this, 0, next);
    }
}
unsafe extern "C" fn qp_remove_all(this: u64, _s: u64) {
    let old: Vec<u64> = lock(&PLAYERS.of(this)).items.drain(..).collect();
    for it in old {
        release(it);
    }
    pl_replace(this, 0, 0);
}
unsafe extern "C" fn pl_advance(this: u64, _s: u64) {
    let next = {
        let st = PLAYERS.of(this);
        let mut g = lock(&st);
        if let Some(old) = g.items.pop_front() {
            release(old);
        }
        g.items.front().copied().unwrap_or(0)
    };
    pl_replace(this, 0, next);
}

// ---- AVPlayerLayer
#[derive(Default)]
struct PlayerLayerState {
    player: u64,
}
static PLAYER_LAYERS: States<PlayerLayerState> = States::new();

unsafe extern "C" fn pll_make(c: u64, _s: u64, player: u64) -> u64 {
    let layer = send(c, "layer", &[]);
    pll_set_player(layer, 0, player);
    layer
}
unsafe extern "C" fn pll_player(this: u64, _s: u64) -> u64 {
    lock(&PLAYER_LAYERS.of(this)).player
}
unsafe extern "C" fn pll_set_player(this: u64, _s: u64, player: u64) {
    let old = std::mem::replace(&mut lock(&PLAYER_LAYERS.of(this)).player, player);
    if old != 0 {
        if let Some(ps) = PLAYERS.peek(old) {
            lock(&ps).layers.retain(|x| *x != this);
        }
        release(old);
    }
    if player != 0 {
        retain(player);
        let st = PLAYERS.of(player);
        let mut g = lock(&st);
        if !g.layers.contains(&this) {
            g.layers.push(this);
        }
        let dl = g.disp_layer;
        drop(g);
        if dl != 0 {
            mirror_player_layers(player, dl);
        }
    }
}
unsafe extern "C" fn pll_gravity(this: u64, _s: u64) -> u64 {
    super::capture::gravity_from_ca(send(this, "contentsGravity", &[]))
}
unsafe extern "C" fn pll_set_gravity(this: u64, _s: u64, g: u64) {
    send(this, "setContentsGravity:", &[super::capture::gravity_to_ca(g)]);
}
unsafe extern "C" fn pll_ready(this: u64, _s: u64) -> u64 {
    u64::from(send(this, "contents", &[]) != 0 || lock(&PLAYER_LAYERS.of(this)).player != 0)
}
unsafe extern "C" fn pll_video_rect(this: u64, _s: u64) -> CGRect {
    let p = lock(&PLAYER_LAYERS.of(this)).player;
    let sz = if p != 0 {
        let cur = lock(&PLAYERS.of(p)).current;
        if cur != 0 { pi_size(cur, 0) } else { CGSize { width: 0.0, height: 0.0 } }
    } else {
        CGSize { width: 0.0, height: 0.0 }
    };
    CGRect { origin: CGPoint { x: 0.0, y: 0.0 }, size: sz }
}

// ------------------------------------------------------------------ AVAssetReader

#[derive(Default)]
struct ReaderState {
    asset: u64,
    outputs: Vec<u64>,
    status: i64, // 0 unknown, 1 reading, 2 completed, 3 failed, 4 cancelled
    error: u64,
}
static READERS: States<ReaderState> = States::new();

struct ReaderOutState {
    reader: u64,
    track: u64,
    settings: u64,
    demux: Option<Demux>,
    vt_sess: usize,
    vt_frames: Arc<Mutex<VecDeque<(CFTypeRef, CMTime, CMTime)>>>,
    audio_dec: Option<AudioDecoder>,
    ext_file: u64,
    pcm_frames: i64,
}
unsafe impl Send for ReaderOutState {}
impl Default for ReaderOutState {
    fn default() -> Self {
        ReaderOutState {
            reader: 0,
            track: 0,
            settings: 0,
            demux: None,
            vt_sess: 0,
            vt_frames: Arc::new(Mutex::new(VecDeque::new())),
            audio_dec: None,
            ext_file: 0,
            pcm_frames: 0,
        }
    }
}
static READER_OUTS: States<ReaderOutState> = States::new();

extern "C" fn reader_vt_cb(refcon: u64, _src: u64, status: i32, _flags: u32, img: CFTypeRef, pts: CMTime, dur: CMTime) {
    if status != 0 || img.is_null() {
        return;
    }
    if let Some(st) = READER_OUTS.peek(refcon) {
        let q = lock(&st).vt_frames.clone();
        cv::retain(img);
        lock(&q).push_back((img, pts, dur));
    }
}

unsafe extern "C" fn ar_init(this: u64, _s: u64, asset: u64, err: u64) -> u64 {
    let ok = ASSETS.peek(asset).map(|s| lock(&s).readable).unwrap_or(false);
    if !ok {
        set_error(err, "AVFoundationErrorDomain", -11800, "Asset is not readable.");
        return 0;
    }
    retain(asset);
    lock(&READERS.of(this)).asset = asset;
    this
}
unsafe extern "C" fn ar_make(c: u64, _s: u64, asset: u64, err: u64) -> u64 {
    autorelease(ar_init(send(c, "alloc", &[]), 0, asset, err))
}
unsafe extern "C" fn ar_asset(this: u64, _s: u64) -> u64 {
    lock(&READERS.of(this)).asset
}
unsafe extern "C" fn ar_status(this: u64, _s: u64) -> i64 {
    lock(&READERS.of(this)).status
}
unsafe extern "C" fn ar_error(this: u64, _s: u64) -> u64 {
    lock(&READERS.of(this)).error
}
unsafe extern "C" fn ar_outputs(this: u64, _s: u64) -> u64 {
    ns_array(&lock(&READERS.of(this)).outputs.clone())
}
unsafe extern "C" fn ar_can_add(this: u64, _s: u64, out: u64) -> u64 {
    u64::from(out != 0 && lock(&READERS.of(this)).status == 0)
}
unsafe extern "C" fn ar_add_out(this: u64, _s: u64, out: u64) {
    if out == 0 {
        return;
    }
    retain(out);
    lock(&READERS.of(this)).outputs.push(out);
    lock(&READER_OUTS.of(out)).reader = this;
}
unsafe extern "C" fn ar_start(this: u64, _s: u64) -> u64 {
    let (asset, outputs) = {
        let st = READERS.of(this);
        let g = lock(&st);
        if g.status != 0 {
            return 0;
        }
        (g.asset, g.outputs.clone())
    };
    let (path, url) = {
        let ast = ASSETS.of(asset);
        let ag = lock(&ast);
        (ag.path.clone(), ag.url)
    };
    for out in outputs {
        let os = READER_OUTS.of(out);
        let mut og = lock(&os);
        if let Some(d) = Demux::open(&path) {
            og.demux = Some(d);
        } else if url != 0 {
            let mut ext = 0u64;
            if afile::ExtAudioFileOpenURL(url as CFTypeRef, &mut ext) == 0 {
                let dst = if og.settings != 0 { asbd_from_settings(og.settings) } else { Asbd::pcm_f32(48000.0, 2, true) };
                afile::ExtAudioFileSetProperty(ext, fourcc(b"cfmt"), std::mem::size_of::<Asbd>() as u32, &dst as *const Asbd as *const u8);
                og.ext_file = ext;
            }
        }
    }
    lock(&READERS.of(this)).status = 1;
    1
}
unsafe extern "C" fn ar_cancel(this: u64, _s: u64) {
    lock(&READERS.of(this)).status = 4;
}

unsafe extern "C" fn aro_init(this: u64, _s: u64, track: u64, settings: u64) -> u64 {
    retain(track);
    retain(settings);
    let st = READER_OUTS.of(this);
    let mut g = lock(&st);
    g.track = track;
    g.settings = settings;
    this
}
unsafe extern "C" fn aro_make(c: u64, _s: u64, track: u64, settings: u64) -> u64 {
    autorelease(aro_init(send(c, "alloc", &[]), 0, track, settings))
}
unsafe extern "C" fn aro_track(this: u64, _s: u64) -> u64 {
    lock(&READER_OUTS.of(this)).track
}
unsafe extern "C" fn aro_settings(this: u64, _s: u64) -> u64 {
    lock(&READER_OUTS.of(this)).settings
}
unsafe extern "C" fn aro_media(this: u64, _s: u64) -> u64 {
    let tr = lock(&READER_OUTS.of(this)).track;
    tr_media(tr, 0)
}

fn pop_decoded_video_sb(q: &Arc<Mutex<VecDeque<(CFTypeRef, CMTime, CMTime)>>>) -> Option<u64> {
    let (img, pts, dur) = lock(q).pop_front()?;
    let mut desc: CFTypeRef = std::ptr::null();
    unsafe { format::CMVideoFormatDescriptionCreateForImageBuffer(std::ptr::null(), img, &mut desc) };
    let timing = Timing { duration: dur, pts, dts: time::INVALID };
    let mut sb: CFTypeRef = std::ptr::null();
    unsafe { sample::CMSampleBufferCreateReadyWithImageBuffer(std::ptr::null(), img, desc, &timing, &mut sb) };
    cf::release(desc);
    if cv::refcounted() {
        cv::release(img);
    }
    if sb.is_null() { None } else { Some(sb as u64) }
}

unsafe extern "C" fn aro_copy_next(this: u64, _s: u64) -> u64 {
    let st = READER_OUTS.of(this);
    let (reader, track, settings, q) = {
        let g = lock(&st);
        (g.reader, g.track, g.settings, g.vt_frames.clone())
    };
    if reader != 0 && lock(&READERS.of(reader)).status != 1 {
        return 0;
    }
    if let Some(sb) = pop_decoded_video_sb(&q) {
        return sb;
    }
    let Some(tinfo) = TRACKS.peek(track).and_then(|s| lock(&s).info.clone()) else { return 0 };

    // ExtAudioFile fallback path
    let ext_file = lock(&st).ext_file;
    if ext_file != 0 {
        let dst = if settings != 0 { asbd_from_settings(settings) } else { tinfo.pcm_asbd.unwrap_or_else(|| Asbd::pcm_f32(48000.0, 2, true)) };
        let ch = dst.channels.max(1);
        let bpf = dst.bytes_per_frame.max(2) as usize;
        let mut abl = OwnedAbl::new(dst.n_buffers(), if dst.non_interleaved() { 1 } else { ch }, 1024 * bpf);
        let mut nf = 1024u32;
        if afile::ExtAudioFileRead(ext_file, &mut nf, abl.as_ptr()) != 0 || nf == 0 {
            if reader != 0 {
                lock(&READERS.of(reader)).status = 2;
            }
            return 0;
        }
        let mut bytes = Vec::new();
        for b in AudioBufferList::buffers(abl.as_ptr()) {
            bytes.extend_from_slice(std::slice::from_raw_parts(b.data, (nf as usize * bpf).min(b.size as usize)));
        }
        let blk = block::from_bytes(&bytes);
        let mut desc: CFTypeRef = std::ptr::null();
        format::CMAudioFormatDescriptionCreate(std::ptr::null(), &dst, 0, std::ptr::null(), 0, std::ptr::null(), std::ptr::null(), &mut desc);
        let start = {
            let mut g = lock(&st);
            let p = g.pcm_frames;
            g.pcm_frames += nf as i64;
            p
        };
        let timing = Timing { duration: CMTime::new(1, dst.rate as i32), pts: CMTime::new(start, dst.rate as i32), dts: time::INVALID };
        let mut sb: CFTypeRef = std::ptr::null();
        sample::CMSampleBufferCreateReady(std::ptr::null(), blk, desc, nf as i64, 1, &timing, 0, std::ptr::null(), &mut sb);
        cf::release(blk);
        cf::release(desc);
        return sb as u64;
    }

    loop {
        let pkt = {
            let mut g = lock(&st);
            let Some(d) = g.demux.as_mut() else { return 0 };
            d.read()
        };
        let Some(pkt) = pkt else {
            let sess = lock(&st).vt_sess;
            if sess != 0 {
                vt::VTDecompressionSessionFinishDelayedFrames(sess as CFTypeRef);
                vt::VTDecompressionSessionWaitForAsynchronousFrames(sess as CFTypeRef);
                if let Some(sb) = pop_decoded_video_sb(&q) {
                    return sb;
                }
            }
            if reader != 0 {
                lock(&READERS.of(reader)).status = 2;
            }
            return 0;
        };
        if pkt.stream != tinfo.stream_index {
            continue;
        }
        let Some(sinfo) = &tinfo.stream else { return 0 };
        let num = sinfo.time_base.num.max(1) as i64;
        let den = sinfo.time_base.den.max(1);
        let pts = CMTime::new(if pkt.pts == i64::MIN { 0 } else { pkt.pts }.saturating_mul(num), den);
        let dts = CMTime::new(if pkt.dts == i64::MIN { 0 } else { pkt.dts }.saturating_mul(num), den);
        let dur = CMTime::new(pkt.duration.max(1).saturating_mul(num), den);

        if settings == 0 {
            let blk = block::from_bytes(&pkt.data);
            let timing = Timing { duration: dur, pts, dts };
            let sz = pkt.data.len();
            let mut sb: CFTypeRef = std::ptr::null();
            sample::CMSampleBufferCreateReady(std::ptr::null(), blk, tinfo.desc as CFTypeRef, 1, 1, &timing, 1, &sz, &mut sb);
            cf::release(blk);
            return sb as u64;
        }

        if tinfo.media == "vide" {
            let sess = {
                let mut g = lock(&st);
                if g.vt_sess == 0 {
                    let want_pf = dict_get(settings, "PixelFormatType");
                    let pf = if want_pf != 0 { bridge::num_as_i64(want_pf as CFTypeRef).unwrap_or(cv::PF_BGRA as i64) } else { cv::PF_BGRA as i64 };
                    let attrs = ns_dict(&[("PixelFormatType", ns_number_i(pf))]);
                    let rec = CbRecord { func: reader_vt_cb as usize as u64, refcon: this };
                    let mut s: CFTypeRef = std::ptr::null();
                    if vt::VTDecompressionSessionCreate(std::ptr::null(), tinfo.desc as CFTypeRef, std::ptr::null(), attrs as CFTypeRef, &rec, &mut s) == 0 {
                        g.vt_sess = s as usize;
                    }
                }
                g.vt_sess
            };
            if sess == 0 {
                return 0;
            }
            let blk = block::from_bytes(&pkt.data);
            let timing = Timing { duration: dur, pts, dts };
            let sz = pkt.data.len();
            let mut comp: CFTypeRef = std::ptr::null();
            sample::CMSampleBufferCreateReady(std::ptr::null(), blk, tinfo.desc as CFTypeRef, 1, 1, &timing, 1, &sz, &mut comp);
            cf::release(blk);
            if !comp.is_null() {
                vt::VTDecompressionSessionDecodeFrame(sess as CFTypeRef, comp, 0, 0, std::ptr::null_mut());
                cf::release(comp);
            }
            if let Some(sb) = pop_decoded_video_sb(&q) {
                return sb;
            }
            continue;
        } else if tinfo.media == "soun" {
            let mut pcm = Vec::new();
            let (dec_rate, dec_ch) = {
                let mut g = lock(&st);
                if g.audio_dec.is_none() {
                    g.audio_dec = AudioDecoder::open(sinfo.codec_id, sinfo.sample_rate.max(8000), sinfo.channels.max(1), &sinfo.extradata);
                }
                let Some(dec) = g.audio_dec.as_mut() else { return 0 };
                dec.decode(&pkt.data, &mut pcm);
                (dec.rate.max(8000), dec.channels.max(1))
            };
            if pcm.is_empty() {
                continue;
            }
            let native = Asbd::pcm_f32(dec_rate as f64, dec_ch, true);
            let dst = asbd_from_settings(settings);
            let frames_in = pcm.len() / dec_ch as usize;
            let bytes = if dst == native {
                std::slice::from_raw_parts(pcm.as_ptr() as *const u8, pcm.len() * 4).to_vec()
            } else if let Ok(mut conv) = Conv::new(native, dst) {
                let ab = AudioBuffer { channels: dec_ch, size: (pcm.len() * 4) as u32, data: pcm.as_mut_ptr() as *mut u8 };
                conv.feed(&[ab], frames_in, &[]);
                let n = conv.available_frames();
                let total_b = n * dst.bytes_per_frame.max(1) as usize * if dst.non_interleaved() { dst.channels as usize } else { 1 };
                let mut buf = vec![0u8; total_b];
                let mut abs: Vec<AudioBuffer> = if dst.non_interleaved() {
                    let per = n * dst.bytes_per_frame as usize;
                    (0..dst.channels as usize).map(|i| AudioBuffer { channels: 1, size: per as u32, data: buf.as_mut_ptr().add(i * per) }).collect()
                } else {
                    vec![AudioBuffer { channels: dst.channels, size: buf.len() as u32, data: buf.as_mut_ptr() }]
                };
                let got = conv.emit(n, &mut abs);
                buf.truncate(got * dst.bytes_per_frame.max(1) as usize * if dst.non_interleaved() { dst.channels as usize } else { 1 });
                buf
            } else {
                continue;
            };
            let frames_out = bytes.len() / (dst.bytes_per_frame.max(1) as usize * if dst.non_interleaved() { dst.channels as usize } else { 1 });
            if frames_out == 0 {
                continue;
            }
            let start = {
                let mut g = lock(&st);
                let p = g.pcm_frames;
                g.pcm_frames += frames_out as i64;
                p
            };
            let blk = block::from_bytes(&bytes);
            let mut desc: CFTypeRef = std::ptr::null();
            format::CMAudioFormatDescriptionCreate(std::ptr::null(), &dst, 0, std::ptr::null(), 0, std::ptr::null(), std::ptr::null(), &mut desc);
            let timing = Timing { duration: CMTime::new(1, dst.rate as i32), pts: CMTime::new(start, dst.rate as i32), dts: time::INVALID };
            let mut sb: CFTypeRef = std::ptr::null();
            sample::CMSampleBufferCreateReady(std::ptr::null(), blk, desc, frames_out as i64, 1, &timing, 0, std::ptr::null(), &mut sb);
            cf::release(blk);
            cf::release(desc);
            return sb as u64;
        }
    }
}

// ------------------------------------------------------------------ AVAssetWriter

struct WriterState {
    url: u64,
    path: String,
    file_type: String,
    inputs: Vec<u64>,
    status: i64, // 0 unknown, 1 writing, 2 completed, 3 failed, 4 cancelled
    error: u64,
    start_time: Option<CMTime>,
    mux_ctx: *mut c_void,
    header_written: bool,
    ext_audio: u64,
}
unsafe impl Send for WriterState {}
impl Default for WriterState {
    fn default() -> Self {
        WriterState {
            url: 0,
            path: String::new(),
            file_type: String::new(),
            inputs: Vec::new(),
            status: 0,
            error: 0,
            start_time: None,
            mux_ctx: std::ptr::null_mut(),
            header_written: false,
            ext_audio: 0,
        }
    }
}
static WRITERS: States<WriterState> = States::new();

struct WriterInputState {
    writer: u64,
    media: String,
    settings: u64,
    realtime: bool,
    finished: bool,
    stream_idx: i32,
    comp_sess: usize,
    width: i32,
    height: i32,
    codec: u32,
    next_dts_90k: i64,
    encoded: Arc<Mutex<Vec<CFTypeRef>>>,
}
unsafe impl Send for WriterInputState {}
impl Default for WriterInputState {
    fn default() -> Self {
        WriterInputState {
            writer: 0,
            media: String::new(),
            settings: 0,
            realtime: false,
            finished: false,
            stream_idx: -1,
            comp_sess: 0,
            width: 0,
            height: 0,
            codec: format::CODEC_H264,
            next_dts_90k: 0,
            encoded: Arc::new(Mutex::new(Vec::new())),
        }
    }
}
static WRITER_INS: States<WriterInputState> = States::new();

#[derive(Default)]
struct AdaptorState {
    input: u64,
    attrs: u64,
    pool: usize,
}
static ADAPTORS: States<AdaptorState> = States::new();

extern "C" fn writer_comp_cb(refcon: u64, _src: u64, status: i32, _flags: u32, sb: CFTypeRef) {
    if status != 0 || sb.is_null() {
        return;
    }
    if let Some(st) = WRITER_INS.peek(refcon) {
        let enc = lock(&st).encoded.clone();
        cf::retain(sb);
        lock(&enc).push(sb);
    }
}

unsafe fn ensure_mux_header(writer: u64, first_desc: CFTypeRef) -> bool {
    let ws = WRITERS.of(writer);
    let mut wg = lock(&ws);
    if wg.header_written {
        return true;
    }
    let (Some(f), Some(ff)) = (ff::fmt(), ff::get()) else { return false };
    let fmt_name = match wg.file_type.as_str() {
        "com.apple.quicktime-movie" => "mov",
        "com.apple.m4a-audio" => "ipod",
        _ => "mp4",
    };
    let cfmt = CString::new(fmt_name).unwrap_or_default();
    let cpath = CString::new(wg.path.as_str()).unwrap_or_default();
    let mut ctx: *mut c_void = std::ptr::null_mut();
    if (f.avf.avformat_alloc_output_context2)(&mut ctx, std::ptr::null(), cfmt.as_ptr(), cpath.as_ptr()) < 0 || ctx.is_null() {
        return false;
    }
    let inputs = wg.inputs.clone();
    for inp in inputs {
        let is = WRITER_INS.of(inp);
        let mut ig = lock(&is);
        if ig.media != "vide" {
            continue;
        }
        let st = (f.avf.avformat_new_stream)(ctx, std::ptr::null());
        if st.is_null() {
            continue;
        }
        let idx = ff::get_i32(st, 8);
        ig.stream_idx = idx;
        // time_base = 1 / 90000
        ff::set_i32(st, 32, 1);
        ff::set_i32(st, 36, 90000);
        let par = ff::get_ptr(st, 16);
        ff::set_i32(par, 0, 0); // AVMEDIA_TYPE_VIDEO
        let cid = if ig.codec == format::CODEC_JPEG { ff::codec::MJPEG } else { ff::codec::H264 };
        ff::set_i32(par, 4, cid);
        ff::set_i32(par, 8, 0); // codec_tag
        ff::set_i32(par, 44, ff::pix::YUV420P);
        ff::set_i32(par, 72, ig.width.max(16));
        ff::set_i32(par, 76, ig.height.max(16));
        if !first_desc.is_null() {
            if let Some(fd) = format::fmt(first_desc) {
                if let Some((_, avcc)) = format::atom_bytes(fd.ext, "avcC") {
                    let p = (ff.avu.av_mallocz)(avcc.len() + 64) as *mut u8;
                    if !p.is_null() {
                        std::ptr::copy_nonoverlapping(avcc.as_ptr(), p, avcc.len());
                        ff::set_ptr(par, 16, p as *const c_void);
                        ff::set_i32(par, 24, avcc.len() as i32);
                    }
                }
            }
        }
    }
    let pb_slot = (ctx as *mut u8).add(32) as *mut *mut c_void;
    if (f.avf.avio_open)(pb_slot, cpath.as_ptr(), 2) < 0 {
        (f.avf.avformat_free_context)(ctx);
        return false;
    }
    if (f.avf.avformat_write_header)(ctx, std::ptr::null_mut()) < 0 {
        (f.avf.avio_closep)(pb_slot);
        (f.avf.avformat_free_context)(ctx);
        return false;
    }
    wg.mux_ctx = ctx;
    wg.header_written = true;
    true
}

unsafe fn mux_encoded_sb(writer: u64, inp: u64, stream_idx: i32, sb: CFTypeRef) -> bool {
    let desc = sample::CMSampleBufferGetFormatDescription(sb);
    if !ensure_mux_header(writer, desc) {
        return false;
    }
    let sidx = if stream_idx >= 0 {
        stream_idx
    } else if inp != 0 {
        lock(&WRITER_INS.of(inp)).stream_idx.max(0)
    } else {
        0
    };
    let (Some(f), Some(ff)) = (ff::fmt(), ff::get()) else { return false };
    let blk = sample::CMSampleBufferGetDataBuffer(sb);
    let Some(bytes) = block::bytes(blk) else { return false };
    let pts = sample::pts(sb);
    let raw_dts = sample::CMSampleBufferGetDecodeTimeStamp(sb);
    let dur = sample::CMSampleBufferGetDuration(sb);
    let start_s = lock(&WRITERS.of(writer)).start_time.map(|t| t.seconds()).unwrap_or(0.0);
    let pts_90k = (((pts.seconds() - start_s).max(0.0)) * 90000.0).round() as i64;
    let dur_90k = (dur.seconds().max(0.001) * 90000.0).round() as i64;
    let dts_90k = if inp != 0 {
        let is = WRITER_INS.of(inp);
        let mut ig = lock(&is);
        let candidate = if raw_dts.is_numeric() {
            (((raw_dts.seconds() - start_s) * 90000.0).round() as i64).min(pts_90k)
        } else {
            ig.next_dts_90k.min(pts_90k)
        };
        let d = candidate.max(ig.next_dts_90k);
        ig.next_dts_90k = d + dur_90k.max(1);
        d
    } else {
        pts_90k
    };

    let pkt = (ff.avc.av_packet_alloc)();
    if pkt.is_null() {
        return false;
    }
    let ok = if (ff.avc.av_new_packet)(pkt, bytes.len() as i32) >= 0 {
        let dp = ff::get_ptr(pkt, ff::pk::DATA) as *mut u8;
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), dp, bytes.len());
        ff::set_i64(pkt, ff::pk::PTS, pts_90k.max(dts_90k));
        ff::set_i64(pkt, ff::pk::DTS, dts_90k);
        ff::set_i64(pkt, ff::pk::DURATION, dur_90k);
        ff::set_i32(pkt, 36, sidx);
        ff::set_i32(pkt, ff::pk::FLAGS, ff::PKT_FLAG_KEY);
        let ctx = lock(&WRITERS.of(writer)).mux_ctx;
        !ctx.is_null() && (f.avf.av_interleaved_write_frame)(ctx, pkt) >= 0
    } else {
        false
    };
    let mut p = pkt;
    (ff.avc.av_packet_free)(&mut p);
    ok
}

unsafe extern "C" fn aw_init(this: u64, _s: u64, url: u64, ftype: u64, err: u64) -> u64 {
    let path = url_path(url);
    if path.is_empty() {
        set_error(err, "AVFoundationErrorDomain", -11800, "Invalid output URL.");
        return 0;
    }
    let _ = std::fs::remove_file(&path);
    retain(url);
    let st = WRITERS.of(this);
    let mut g = lock(&st);
    g.url = url;
    g.path = path;
    g.file_type = text(ftype);
    this
}
unsafe extern "C" fn aw_make(c: u64, _s: u64, url: u64, ftype: u64, err: u64) -> u64 {
    autorelease(aw_init(send(c, "alloc", &[]), 0, url, ftype, err))
}
unsafe extern "C" fn aw_url(this: u64, _s: u64) -> u64 {
    lock(&WRITERS.of(this)).url
}
unsafe extern "C" fn aw_ftype(this: u64, _s: u64) -> u64 {
    ns(&lock(&WRITERS.of(this)).file_type)
}
unsafe extern "C" fn aw_status(this: u64, _s: u64) -> i64 {
    lock(&WRITERS.of(this)).status
}
unsafe extern "C" fn aw_error(this: u64, _s: u64) -> u64 {
    lock(&WRITERS.of(this)).error
}
unsafe extern "C" fn aw_inputs(this: u64, _s: u64) -> u64 {
    ns_array(&lock(&WRITERS.of(this)).inputs.clone())
}
unsafe extern "C" fn aw_can_add(this: u64, _s: u64, inp: u64) -> u64 {
    u64::from(inp != 0 && lock(&WRITERS.of(this)).status == 0)
}
unsafe extern "C" fn aw_add_in(this: u64, _s: u64, inp: u64) {
    if inp == 0 {
        return;
    }
    retain(inp);
    lock(&WRITERS.of(this)).inputs.push(inp);
    lock(&WRITER_INS.of(inp)).writer = this;
}
unsafe extern "C" fn aw_start(this: u64, _s: u64) -> u64 {
    let st = WRITERS.of(this);
    let mut g = lock(&st);
    if g.status != 0 {
        return 0;
    }
    // Pure audio WAV/AIFF/CAF writer check
    let is_pcm_file = matches!(
        g.file_type.as_str(),
        "com.microsoft.waveform-audio" | "public.aiff-audio" | "public.aifc-audio" | "com.apple.coreaudio-format"
    );
    if is_pcm_file {
        if let Some(&inp) = g.inputs.first() {
            let settings = lock(&WRITER_INS.of(inp)).settings;
            let asbd = if settings != 0 { asbd_from_settings(settings) } else { Asbd::pcm_s16(48000.0, 2, true) };
            let ty = match g.file_type.as_str() {
                "public.aiff-audio" => fourcc(b"AIFF"),
                "com.apple.coreaudio-format" => fourcc(b"caff"),
                _ => fourcc(b"WAVE"),
            };
            let mut ext = 0u64;
            if afile::ExtAudioFileCreateWithURL(g.url as CFTypeRef, ty, &asbd, std::ptr::null(), 1, &mut ext) == 0 {
                g.ext_audio = ext;
            }
        }
    }
    g.status = 1;
    1
}
unsafe extern "C" fn aw_start_sess(this: u64, _s: u64, t: CMTime) {
    lock(&WRITERS.of(this)).start_time = Some(t);
}
unsafe extern "C" fn aw_end_sess(_this: u64, _s: u64, _t: CMTime) {}
unsafe extern "C" fn aw_cancel(this: u64, _s: u64) {
    let st = WRITERS.of(this);
    let mut g = lock(&st);
    g.status = 4;
    if g.ext_audio != 0 {
        afile::ExtAudioFileDispose(g.ext_audio);
        g.ext_audio = 0;
    }
}
unsafe extern "C" fn aw_finish(this: u64, _s: u64) -> u64 {
    let inputs = lock(&WRITERS.of(this)).inputs.clone();
    for inp in inputs {
        let (sess, enc, sidx) = {
            let is = WRITER_INS.of(inp);
            let mut ig = lock(&is);
            ig.finished = true;
            (ig.comp_sess, ig.encoded.clone(), ig.stream_idx)
        };
        if sess != 0 {
            vt::VTCompressionSessionCompleteFrames(sess as CFTypeRef, time::INVALID);
            let pending: Vec<CFTypeRef> = lock(&enc).drain(..).collect();
            for sb in pending {
                let idx = if sidx >= 0 { sidx } else { lock(&WRITER_INS.of(inp)).stream_idx };
                mux_encoded_sb(this, inp, idx, sb);
                cf::release(sb);
            }
            vt::VTCompressionSessionInvalidate(sess as CFTypeRef);
            cf::release(sess as CFTypeRef);
            lock(&WRITER_INS.of(inp)).comp_sess = 0;
        }
    }
    let st = WRITERS.of(this);
    let mut g = lock(&st);
    if g.ext_audio != 0 {
        afile::ExtAudioFileDispose(g.ext_audio);
        g.ext_audio = 0;
    }
    if !g.mux_ctx.is_null() {
        if let Some(f) = ff::fmt() {
            let ctx = g.mux_ctx;
            if g.header_written {
                (f.avf.av_write_trailer)(ctx);
            }
            let pb_slot = (ctx as *mut u8).add(32) as *mut *mut c_void;
            (f.avf.avio_closep)(pb_slot);
            (f.avf.avformat_free_context)(ctx);
        }
        g.mux_ctx = std::ptr::null_mut();
    }
    g.status = 2;
    1
}
unsafe extern "C" fn aw_finish_cb(this: u64, _s: u64, handler: u64) {
    aw_finish(this, 0);
    if handler != 0 {
        let b = copy_block(handler);
        run_on(0, move || call_block(b, &[]));
    }
}

// ---- AVAssetWriterInput
unsafe extern "C" fn awi_init(this: u64, _s: u64, media: u64, settings: u64) -> u64 {
    retain(settings);
    let mut w = 640i32;
    let mut h = 480i32;
    let mut codec = format::CODEC_H264;
    if settings != 0 {
        let wv = dict_get(settings, "AVVideoWidthKey");
        if wv != 0 {
            w = bridge::num_as_i64(wv as CFTypeRef).unwrap_or(640) as i32;
        }
        let hv = dict_get(settings, "AVVideoHeightKey");
        if hv != 0 {
            h = bridge::num_as_i64(hv as CFTypeRef).unwrap_or(480) as i32;
        }
        let cv_k = dict_get(settings, "AVVideoCodecKey");
        if cv_k != 0 && text(cv_k) == "jpeg" {
            codec = format::CODEC_JPEG;
        }
    }
    let st = WRITER_INS.of(this);
    let mut g = lock(&st);
    g.media = text(media);
    g.settings = settings;
    g.width = w;
    g.height = h;
    g.codec = codec;
    this
}
unsafe extern "C" fn awi_make(c: u64, _s: u64, media: u64, settings: u64) -> u64 {
    autorelease(awi_init(send(c, "alloc", &[]), 0, media, settings))
}
unsafe extern "C" fn awi_media(this: u64, _s: u64) -> u64 {
    ns(&lock(&WRITER_INS.of(this)).media)
}
unsafe extern "C" fn awi_settings(this: u64, _s: u64) -> u64 {
    lock(&WRITER_INS.of(this)).settings
}
unsafe extern "C" fn awi_ready(this: u64, _s: u64) -> u64 {
    let st = WRITER_INS.of(this);
    let g = lock(&st);
    u64::from(!g.finished && (g.writer == 0 || lock(&WRITERS.of(g.writer)).status == 1))
}
unsafe extern "C" fn awi_rt(this: u64, _s: u64) -> u64 {
    u64::from(lock(&WRITER_INS.of(this)).realtime)
}
unsafe extern "C" fn awi_set_rt(this: u64, _s: u64, v: u64) {
    lock(&WRITER_INS.of(this)).realtime = v & 0xff != 0;
}
unsafe extern "C" fn awi_finish(this: u64, _s: u64) {
    lock(&WRITER_INS.of(this)).finished = true;
}

unsafe fn append_pixel_buffer_to_input(inp: u64, img: CFTypeRef, pts: CMTime) -> bool {
    if img.is_null() {
        return false;
    }
    let (writer, sess, enc) = {
        let is = WRITER_INS.of(inp);
        let mut ig = lock(&is);
        if ig.finished || ig.writer == 0 {
            return false;
        }
        let w = if ig.width > 0 { ig.width } else { cv::width(img) as i32 };
        let h = if ig.height > 0 { ig.height } else { cv::height(img) as i32 };
        ig.width = w;
        ig.height = h;
        if ig.comp_sess == 0 {
            let mut s: CFTypeRef = std::ptr::null();
            if vt::VTCompressionSessionCreate(
                std::ptr::null(),
                w,
                h,
                ig.codec,
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null(),
                writer_comp_cb as usize as u64,
                inp,
                &mut s,
            ) == 0
            {
                let k = bridge::str_new("AllowFrameReordering", false);
                let v = bridge::num_bool(false);
                vt::VTSessionSetProperty(s, k, v);
                cf::release(k);
                cf::release(v);
                ig.comp_sess = s as usize;
            }
        }
        (ig.writer, ig.comp_sess, ig.encoded.clone())
    };
    if sess == 0 {
        return false;
    }
    if vt::VTCompressionSessionEncodeFrame(sess as CFTypeRef, img, pts, CMTime::new(1, 30), std::ptr::null(), 0, std::ptr::null_mut()) != 0 {
        return false;
    }
    let ready: Vec<CFTypeRef> = lock(&enc).drain(..).collect();
    let mut ok = true;
    for sb in ready {
        let sidx = lock(&WRITER_INS.of(inp)).stream_idx;
        if !mux_encoded_sb(writer, inp, sidx, sb) {
            ok = false;
        }
        cf::release(sb);
    }
    ok
}

unsafe extern "C" fn awi_append(this: u64, _s: u64, sb: u64) -> u64 {
    if sb == 0 {
        return 0;
    }
    let sbr = sb as CFTypeRef;
    let (writer, media) = {
        let st = WRITER_INS.of(this);
        let g = lock(&st);
        (g.writer, g.media.clone())
    };
    if writer == 0 || lock(&WRITERS.of(writer)).status != 1 {
        return 0;
    }
    if media == "vide" {
        let img = sample::CMSampleBufferGetImageBuffer(sbr);
        if !img.is_null() {
            return u64::from(append_pixel_buffer_to_input(this, img, sample::pts(sbr)));
        }
        let sidx = lock(&WRITER_INS.of(this)).stream_idx;
        return u64::from(mux_encoded_sb(writer, this, sidx, sbr));
    }
    if media == "soun" {
        let ext = lock(&WRITERS.of(writer)).ext_audio;
        if ext != 0 {
            let fmt = sample::CMSampleBufferGetFormatDescription(sbr);
            let blk = sample::CMSampleBufferGetDataBuffer(sbr);
            if let (Some(asbd), Some(bytes)) = (format::fmt(fmt).and_then(|f| f.asbd), block::bytes(blk)) {
                afile::ExtAudioFileSetProperty(ext, fourcc(b"cfmt"), std::mem::size_of::<Asbd>() as u32, &asbd as *const Asbd as *const u8);
                let frames = sample::CMSampleBufferGetNumSamples(sbr).max(0) as u32;
                let mut abl = [0u64; 3];
                abl[0] = 1;
                abl[1] = (asbd.channels.max(1) as u64) | ((bytes.len() as u64) << 32);
                abl[2] = bytes.as_ptr() as u64;
                return u64::from(afile::ExtAudioFileWrite(ext, frames, abl.as_mut_ptr() as *mut AudioBufferList) == 0);
            }
        }
    }
    0
}

// ---- AVAssetWriterInputPixelBufferAdaptor
unsafe extern "C" fn awa_init(this: u64, _s: u64, inp: u64, attrs: u64) -> u64 {
    retain(inp);
    retain(attrs);
    let (w, h) = {
        let is = WRITER_INS.of(inp);
        let g = lock(&is);
        (g.width.max(16), g.height.max(16))
    };
    let spec = ns_dict(&[("Width", ns_number_i(w as i64)), ("Height", ns_number_i(h as i64)), ("PixelFormatType", ns_number_i(cv::PF_BGRA as i64))]);
    let mut pool = 0usize;
    if let Some(fp) = crate::frameworks::corevideo::resolve("_CVPixelBufferPoolCreate") {
        let f: unsafe extern "C" fn(*mut u8, CFTypeRef, CFTypeRef, *mut usize) -> i32 = std::mem::transmute(fp);
        f(std::ptr::null_mut(), std::ptr::null(), spec as CFTypeRef, &mut pool);
    }
    let st = ADAPTORS.of(this);
    let mut g = lock(&st);
    g.input = inp;
    g.attrs = attrs;
    g.pool = pool;
    this
}
unsafe extern "C" fn awa_make(c: u64, _s: u64, inp: u64, attrs: u64) -> u64 {
    autorelease(awa_init(send(c, "alloc", &[]), 0, inp, attrs))
}
unsafe extern "C" fn awa_input(this: u64, _s: u64) -> u64 {
    lock(&ADAPTORS.of(this)).input
}
unsafe extern "C" fn awa_attrs(this: u64, _s: u64) -> u64 {
    lock(&ADAPTORS.of(this)).attrs
}
unsafe extern "C" fn awa_pool(this: u64, _s: u64) -> u64 {
    lock(&ADAPTORS.of(this)).pool as u64
}
unsafe extern "C" fn awa_append(this: u64, _s: u64, pb: u64, pts: CMTime) -> u64 {
    let inp = lock(&ADAPTORS.of(this)).input;
    u64::from(append_pixel_buffer_to_input(inp, pb as CFTypeRef, pts))
}

pub fn register() {
    let nsv = cls("NSValue");
    if nsv != 0 {
        objc::add_method(nsv, "valueWithCMTime:", nsv_make_time as usize as u64, "@@:{CMTime=qiIq}", true);
        objc::add_method(nsv, "CMTimeValue", nsv_get_time as usize as u64, "{CMTime=qiIq}@:", false);
        objc::add_method(nsv, "valueWithCMTimeRange:", nsv_make_range as usize as u64, "@@:{CMTimeRange={CMTime=qiIq}{CMTime=qiIq}}", true);
        objc::add_method(nsv, "CMTimeRangeValue", nsv_get_range as usize as u64, "{CMTimeRange={CMTime=qiIq}{CMTime=qiIq}}@:", false);
    }
    let asset_methods: &[(&str, Imp, &str, bool)] = &[
        ("assetWithURL:", as_make_url as Imp, "@@:@", true),
        ("duration", as_duration as Imp, "{CMTime=qiIq}@:", false),
        ("tracks", as_tracks as Imp, "@@:", false),
        ("tracksWithMediaType:", as_tracks_media as Imp, "@@:@", false),
        ("isPlayable", as_playable as Imp, "B@:", false),
        ("isReadable", as_readable as Imp, "B@:", false),
        ("hasProtectedContent", as_protected as Imp, "B@:", false),
        ("preferredRate", as_pref_rate as Imp, "f@:", false),
        ("preferredVolume", as_pref_vol as Imp, "f@:", false),
        ("naturalSize", as_natural_size as Imp, "{CGSize=dd}@:", false),
        ("loadValuesAsynchronouslyForKeys:completionHandler:", as_load_async as Imp, "v@:@@?", false),
        ("statusOfValueForKey:error:", as_status_key as Imp, "q@:@^@", false),
    ];
    define("AVAsset", "NSObject", asset_methods);
    define(
        "AVURLAsset",
        "AVAsset",
        &[
            ("URLAssetWithURL:options:", as_make_url_opts as Imp, "@@:@@", true),
            ("assetWithURL:", as_make_url as Imp, "@@:@", true),
            ("initWithURL:options:", as_init_url as Imp, "@@:@@", false),
            ("URL", as_url as Imp, "@@:", false),
        ],
    );
    define(
        "AVAssetTrack",
        "NSObject",
        &[
            ("asset", tr_asset as Imp, "@@:", false),
            ("trackID", tr_id as Imp, "i@:", false),
            ("mediaType", tr_media as Imp, "@@:", false),
            ("naturalSize", tr_size as Imp, "{CGSize=dd}@:", false),
            ("nominalFrameRate", tr_fps as Imp, "f@:", false),
            ("estimatedDataRate", tr_rate as Imp, "f@:", false),
            ("timeRange", tr_range as Imp, "{CMTimeRange={CMTime=qiIq}{CMTime=qiIq}}@:", false),
            ("formatDescriptions", tr_descs as Imp, "@@:", false),
            ("isEnabled", tr_enabled as Imp, "B@:", false),
            ("preferredTransform", tr_transform as Imp, "{CGAffineTransform=dddddd}@:", false),
        ],
    );
    define(
        "AVPlayerItem",
        "NSObject",
        &[
            ("playerItemWithURL:", pi_make_url as Imp, "@@:@", true),
            ("playerItemWithAsset:", pi_make_asset as Imp, "@@:@", true),
            ("initWithURL:", pi_init_url as Imp, "@@:@", false),
            ("initWithAsset:", pi_init_asset as Imp, "@@:@", false),
            ("asset", pi_asset as Imp, "@@:", false),
            ("status", pi_status as Imp, "q@:", false),
            ("error", pi_error as Imp, "@@:", false),
            ("duration", pi_duration as Imp, "{CMTime=qiIq}@:", false),
            ("currentTime", pi_current_time as Imp, "{CMTime=qiIq}@:", false),
            ("presentationSize", pi_size as Imp, "{CGSize=dd}@:", false),
            ("tracks", pi_tracks as Imp, "@@:", false),
            ("seekToTime:", pi_seek as Imp, "v@:{CMTime=qiIq}", false),
            ("seekToTime:completionHandler:", pi_seek_cb as Imp, "v@:{CMTime=qiIq}@?", false),
            ("seekToTime:toleranceBefore:toleranceAfter:completionHandler:", pi_seek_tol_cb as Imp, "v@:{CMTime=qiIq}{CMTime=qiIq}{CMTime=qiIq}@?", false),
        ],
    );
    define(
        "AVPlayer",
        "NSObject",
        &[
            ("init", pl_init as Imp, "@@:", false),
            ("playerWithURL:", pl_make_url as Imp, "@@:@", true),
            ("playerWithPlayerItem:", pl_make_item as Imp, "@@:@", true),
            ("initWithURL:", pl_init_url as Imp, "@@:@", false),
            ("initWithPlayerItem:", pl_init_item as Imp, "@@:@", false),
            ("currentItem", pl_current_item as Imp, "@@:", false),
            ("replaceCurrentItemWithPlayerItem:", pl_replace as Imp, "v@:@", false),
            ("play", pl_play as Imp, "v@:", false),
            ("pause", pl_pause as Imp, "v@:", false),
            ("rate", pl_rate as Imp, "f@:", false),
            ("setRate:", pl_set_rate as Imp, "v@:f", false),
            ("volume", pl_vol as Imp, "f@:", false),
            ("setVolume:", pl_set_vol as Imp, "v@:f", false),
            ("isMuted", pl_muted as Imp, "B@:", false),
            ("setMuted:", pl_set_muted as Imp, "v@:B", false),
            ("status", pl_status as Imp, "q@:", false),
            ("error", pl_error as Imp, "@@:", false),
            ("timeControlStatus", pl_time_status as Imp, "q@:", false),
            ("currentTime", pl_current_time as Imp, "{CMTime=qiIq}@:", false),
            ("seekToTime:", pl_seek as Imp, "v@:{CMTime=qiIq}", false),
            ("seekToTime:completionHandler:", pl_seek_cb as Imp, "v@:{CMTime=qiIq}@?", false),
            ("seekToTime:toleranceBefore:toleranceAfter:completionHandler:", pl_seek_tol_cb as Imp, "v@:{CMTime=qiIq}{CMTime=qiIq}{CMTime=qiIq}@?", false),
            ("addPeriodicTimeObserverForInterval:queue:usingBlock:", pl_add_periodic as Imp, "@@:{CMTime=qiIq}@@?", false),
            ("addBoundaryTimeObserverForTimes:queue:usingBlock:", pl_add_boundary as Imp, "@@:@@@?", false),
            ("removeTimeObserver:", pl_rem_observer as Imp, "v@:@", false),
            ("actionAtItemEnd", pl_action_end as Imp, "q@:", false),
            ("setActionAtItemEnd:", pl_set_action_end as Imp, "v@:q", false),
        ],
    );
    define(
        "AVQueuePlayer",
        "AVPlayer",
        &[
            ("queuePlayerWithItems:", qp_make_items as Imp, "@@:@", true),
            ("initWithItems:", qp_init_items as Imp, "@@:@", false),
            ("items", qp_items as Imp, "@@:", false),
            ("insertItem:afterItem:", qp_insert as Imp, "v@:@@", false),
            ("removeItem:", qp_remove as Imp, "v@:@", false),
            ("removeAllItems", qp_remove_all as Imp, "v@:", false),
            ("advanceToNextItem", pl_advance as Imp, "v@:", false),
        ],
    );
    define(
        "AVPlayerLayer",
        "CALayer",
        &[
            ("playerLayerWithPlayer:", pll_make as Imp, "@@:@", true),
            ("player", pll_player as Imp, "@@:", false),
            ("setPlayer:", pll_set_player as Imp, "v@:@", false),
            ("videoGravity", pll_gravity as Imp, "@@:", false),
            ("setVideoGravity:", pll_set_gravity as Imp, "v@:@", false),
            ("isReadyForDisplay", pll_ready as Imp, "B@:", false),
            ("videoRect", pll_video_rect as Imp, "{CGRect={CGPoint=dd}{CGSize=dd}}@:", false),
        ],
    );
    define(
        "AVAssetReader",
        "NSObject",
        &[
            ("assetReaderWithAsset:error:", ar_make as Imp, "@@:@^@", true),
            ("initWithAsset:error:", ar_init as Imp, "@@:@^@", false),
            ("asset", ar_asset as Imp, "@@:", false),
            ("status", ar_status as Imp, "q@:", false),
            ("error", ar_error as Imp, "@@:", false),
            ("outputs", ar_outputs as Imp, "@@:", false),
            ("canAddOutput:", ar_can_add as Imp, "B@:@", false),
            ("addOutput:", ar_add_out as Imp, "v@:@", false),
            ("startReading", ar_start as Imp, "B@:", false),
            ("cancelReading", ar_cancel as Imp, "v@:", false),
        ],
    );
    define(
        "AVAssetReaderOutput",
        "NSObject",
        &[
            ("mediaType", aro_media as Imp, "@@:", false),
            ("copyNextSampleBuffer", aro_copy_next as Imp, "^{opaqueCMSampleBuffer=}@:", false),
        ],
    );
    define(
        "AVAssetReaderTrackOutput",
        "AVAssetReaderOutput",
        &[
            ("assetReaderTrackOutputWithTrack:outputSettings:", aro_make as Imp, "@@:@@", true),
            ("initWithTrack:outputSettings:", aro_init as Imp, "@@:@@", false),
            ("track", aro_track as Imp, "@@:", false),
            ("outputSettings", aro_settings as Imp, "@@:", false),
        ],
    );
    define(
        "AVAssetWriter",
        "NSObject",
        &[
            ("assetWriterWithURL:fileType:error:", aw_make as Imp, "@@:@@^@", true),
            ("initWithURL:outputFileType:error:", aw_init as Imp, "@@:@@^@", false),
            ("outputURL", aw_url as Imp, "@@:", false),
            ("outputFileType", aw_ftype as Imp, "@@:", false),
            ("status", aw_status as Imp, "q@:", false),
            ("error", aw_error as Imp, "@@:", false),
            ("inputs", aw_inputs as Imp, "@@:", false),
            ("canAddInput:", aw_can_add as Imp, "B@:@", false),
            ("addInput:", aw_add_in as Imp, "v@:@", false),
            ("startWriting", aw_start as Imp, "B@:", false),
            ("startSessionAtSourceTime:", aw_start_sess as Imp, "v@:{CMTime=qiIq}", false),
            ("endSessionAtSourceTime:", aw_end_sess as Imp, "v@:{CMTime=qiIq}", false),
            ("cancelWriting", aw_cancel as Imp, "v@:", false),
            ("finishWriting", aw_finish as Imp, "B@:", false),
            ("finishWritingWithCompletionHandler:", aw_finish_cb as Imp, "v@:@?", false),
        ],
    );
    define(
        "AVAssetWriterInput",
        "NSObject",
        &[
            ("assetWriterInputWithMediaType:outputSettings:", awi_make as Imp, "@@:@@", true),
            ("initWithMediaType:outputSettings:", awi_init as Imp, "@@:@@", false),
            ("mediaType", awi_media as Imp, "@@:", false),
            ("outputSettings", awi_settings as Imp, "@@:", false),
            ("isReadyForMoreMediaData", awi_ready as Imp, "B@:", false),
            ("expectsMediaDataInRealTime", awi_rt as Imp, "B@:", false),
            ("setExpectsMediaDataInRealTime:", awi_set_rt as Imp, "v@:B", false),
            ("appendSampleBuffer:", awi_append as Imp, "B@:^{opaqueCMSampleBuffer=}", false),
            ("markAsFinished", awi_finish as Imp, "v@:", false),
        ],
    );
    define(
        "AVAssetWriterInputPixelBufferAdaptor",
        "NSObject",
        &[
            ("assetWriterInputPixelBufferAdaptorWithAssetWriterInput:sourcePixelBufferAttributes:", awa_make as Imp, "@@:@@", true),
            ("initWithAssetWriterInput:sourcePixelBufferAttributes:", awa_init as Imp, "@@:@@", false),
            ("assetWriterInput", awa_input as Imp, "@@:", false),
            ("sourcePixelBufferAttributes", awa_attrs as Imp, "@@:", false),
            ("pixelBufferPool", awa_pool as Imp, "^{__CVPixelBufferPool=}@:", false),
            ("appendPixelBuffer:withPresentationTime:", awa_append as Imp, "B@:^{__CVBuffer=}{CMTime=qiIq}", false),
        ],
    );
}
