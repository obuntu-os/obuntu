//! `AVAsset`, `AVURLAsset` and `AVAssetTrack`: local media files read with libavformat.

use super::util::*;
use crate::format::{self, CODEC_AV1, CODEC_H264, CODEC_HEVC, CODEC_JPEG, CODEC_VP8, CODEC_VP9};
use crate::time::{self, CMTime, CMTimeRange};
use obuntu_abi_foundation::url_date::nsurl_to_path;
use obuntu_bridge_audio::args::swift_entry_addr;
use obuntu_bridge_audio::cf::{self, CFTypeRef};
use obuntu_bridge_audio::ff::{codec, Demux, MediaKind, StreamInfo};
use obuntu_bridge_audio::types::*;
use std::ffi::c_void;
use std::sync::Mutex;

// --- NSValue ---

static VALUES: States<Mutex<Option<CMTimeRange>>> = States::new();

/// An autoreleased `NSValue` with a time range.
pub fn boxed(range: CMTimeRange) -> u64 {
    let v = new_object("NSValue");
    *lock(&VALUES.of(v.id())) = Some(range);
    autorelease(v.into_owned())
}
/// The time in an `NSValue` made with `valueWithCMTime:`.
pub fn value_time(v: u64) -> Option<CMTime> {
    VALUES.get(v).and_then(|r| lock(&r).map(|r| r.start))
}

// --- format descriptions of streams ---

/// libavcodec's identifiers of the codecs CoreMedia has codes for.
const CODECS: [(i32, u32); 16] = [
    (codec::H264, CODEC_H264),
    (codec::HEVC, CODEC_HEVC),
    (codec::VP8, CODEC_VP8),
    (codec::VP9, CODEC_VP9),
    (codec::AV1, CODEC_AV1),
    (codec::MJPEG, CODEC_JPEG),
    (codec::AAC, F_AAC),
    (codec::MP3, F_MP3),
    (codec::MP2, F_MP2),
    (codec::OPUS, F_OPUS),
    (codec::FLAC, F_FLAC),
    (codec::ALAC, F_ALAC),
    (codec::AC3, F_AC3),
    (codec::EAC3, F_EAC3),
    (codec::PCM_MULAW, F_ULAW),
    (codec::PCM_ALAW, F_ALAW),
];
fn four_cc(codec_id: i32) -> Option<u32> {
    CODECS.iter().find(|c| c.0 == codec_id).map(|c| c.1)
}
pub fn codec_for(four_cc: u32) -> Option<i32> {
    // HEVC with parameter sets in the stream shares the codec.
    let four_cc = if four_cc == crate::format::CODEC_HEVC_HEV1 { CODEC_HEVC } else { four_cc };
    CODECS.iter().find(|c| c.1 == four_cc).map(|c| c.0)
}

/// The stream's PCM layout, for uncompressed audio (libavcodec's `AV_CODEC_ID_PCM_*`).
fn pcm_format(s: &StreamInfo) -> Option<Asbd> {
    const FIRST_PCM: i32 = 65536;
    let (bits, flags) = match s.codec_id - FIRST_PCM {
        0 => (16, FF_SIGNED_INT),
        1 => (16, FF_SIGNED_INT | FF_BIG_ENDIAN),
        4 => (8, FF_SIGNED_INT),
        5 => (8, 0),
        8 => (32, FF_SIGNED_INT),
        9 => (32, FF_SIGNED_INT | FF_BIG_ENDIAN),
        12 => (24, FF_SIGNED_INT),
        13 => (24, FF_SIGNED_INT | FF_BIG_ENDIAN),
        20 => (32, FF_FLOAT | FF_BIG_ENDIAN),
        21 => (32, FF_FLOAT),
        22 => (64, FF_FLOAT | FF_BIG_ENDIAN),
        23 => (64, FF_FLOAT),
        _ => return None,
    };
    let frame = bits / 8 * s.channels.max(1);
    Some(Asbd { rate: s.sample_rate as f64, format_id: F_LPCM, flags: flags | FF_PACKED, bytes_per_packet: frame, frames_per_packet: 1, bytes_per_frame: frame, channels: s.channels.max(1), bits, reserved: 0 })
}

/// A new format description, or null for a codec CoreMedia has no name for.
fn describe(s: &StreamInfo) -> CFTypeRef {
    match s.kind {
        MediaKind::Video => {
            let Some(sub) = four_cc(s.codec_id) else { return std::ptr::null() };
            let atom = match sub {
                CODEC_H264 => "avcC",
                CODEC_HEVC => "hvcC",
                CODEC_VP9 => "vpcC",
                CODEC_AV1 => "av1C",
                _ => "",
            };
            let ext = if atom.is_empty() || s.extradata.is_empty() {
                std::ptr::null()
            } else {
                cf::dict_owned(vec![("SampleDescriptionExtensionAtoms", cf::dict_owned(vec![(atom, cf::data_new(&s.extradata))]))])
            };
            let d = format::new_video(sub, s.width as i32, s.height as i32, ext);
            cf::release(ext);
            d
        }
        MediaKind::Audio => {
            let asbd = match (pcm_format(s), four_cc(s.codec_id)) {
                (Some(pcm), _) => pcm,
                (None, Some(format_id)) => {
                    let frames = match format_id {
                        F_MP3 | F_MP2 => 1152,
                        F_AC3 | F_EAC3 => 1536,
                        F_OPUS => 960,
                        F_ALAC | F_FLAC => 4096,
                        F_ULAW | F_ALAW => 1,
                        _ => 1024,
                    };
                    let packet = if frames == 1 { s.channels } else { 0 };
                    Asbd { rate: s.sample_rate as f64, format_id, flags: 0, bytes_per_packet: packet, frames_per_packet: frames, bytes_per_frame: packet, channels: s.channels.max(1), bits: 0, reserved: 0 }
                }
                _ => return std::ptr::null(),
            };
            format::new_audio(asbd, &s.extradata, &[], std::ptr::null())
        }
        MediaKind::Other => std::ptr::null(),
    }
}

// --- state ---

/// What is known about a file, read once when the asset is made.
#[derive(Default)]
pub struct Media {
    pub path: String,
    pub duration: Option<CMTime>,
    pub streams: Vec<StreamInfo>,
}

#[derive(Default)]
struct Asset {
    url: Mutex<Strong>,
    media: Mutex<Option<std::sync::Arc<Media>>>,
    tracks: Mutex<Vec<Strong>>,
}
static ASSETS: States<Asset> = States::new();

pub struct Track {
    pub stream: StreamInfo,
    desc: usize,
    asset: Weak,
}
impl Track {
    /// The stream's format description (borrowed), or null.
    pub fn desc(&self) -> CFTypeRef {
        self.desc as CFTypeRef
    }
    /// Stream time as a `CMTime`.
    pub fn time(&self, ticks: i64) -> CMTime {
        stream_time(&self.stream, ticks)
    }
}
impl Drop for Track {
    fn drop(&mut self) {
        cf::release(self.desc());
    }
}
static TRACKS: States<Mutex<Option<std::sync::Arc<Track>>>> = States::new();

/// `ticks` of a stream's clock; `INVALID` when the container gives none.
pub fn stream_time(s: &StreamInfo, ticks: i64) -> CMTime {
    if ticks == i64::MIN || s.time_base.den <= 0 {
        return time::INVALID;
    }
    CMTime::new(ticks.saturating_mul(s.time_base.num as i64), s.time_base.den)
}

pub fn track(t: u64) -> Option<std::sync::Arc<Track>> {
    TRACKS.get(t).and_then(|t| lock(&t).clone())
}
/// The file behind an asset, when it could be read.
pub fn media(asset: u64) -> Option<std::sync::Arc<Media>> {
    ASSETS.get(asset).and_then(|a| lock(&a.media).clone())
}
pub fn asset_tracks(asset: u64) -> Vec<Strong> {
    ASSETS.get(asset).map(|a| lock(&a.tracks).clone()).unwrap_or_default()
}

fn probe(path: &str) -> Option<Media> {
    let d = Demux::open(path)?;
    let streams = d.streams.clone();
    let longest = streams.iter().map(|s| stream_time(s, s.duration)).filter(|t| t.is_numeric() && t.value > 0).max_by(|a, b| a.seconds().total_cmp(&b.seconds()));
    let duration = (d.duration_us > 0).then(|| CMTime::new(d.duration_us, 1_000_000)).or(longest);
    Some(Media { path: path.to_string(), duration, streams })
}

extern "C" fn init_with_url(this: u64, _s: u64, url: u64, _options: u64) -> u64 {
    let a = ASSETS.of(this);
    *lock(&a.url) = Strong::retain(url);
    // Streaming over the network is not supported: only files have media.
    let path = nsurl_to_path(url as *const c_void).filter(|p| std::path::Path::new(p).is_file());
    let Some(media) = path.and_then(|p| probe(&p)) else { return this };
    for stream in media.streams.iter().filter(|s| s.kind != MediaKind::Other) {
        let t = new_object("AVAssetTrack");
        *lock(&TRACKS.of(t.id())) = Some(std::sync::Arc::new(Track { stream: stream.clone(), desc: describe(stream) as usize, asset: Weak::new(this) }));
        lock(&a.tracks).push(t);
    }
    *lock(&a.media) = Some(std::sync::Arc::new(media));
    this
}
pub extern "C" fn asset_with_url(cls: u64, s: u64, url: u64, options: u64) -> u64 {
    let cls = if cls == class("AVAsset") { class("AVURLAsset") } else { cls };
    autorelease(init_with_url(alloc(cls), s, url, options))
}
extern "C" fn asset_url(this: u64, _s: u64) -> u64 {
    lock(&ASSETS.of(this).url).id()
}
extern "C" fn tracks(this: u64, _s: u64) -> u64 {
    array_of(&asset_tracks(this))
}
fn media_type(k: MediaKind) -> &'static str {
    match k {
        MediaKind::Video => "vide",
        MediaKind::Audio => "soun",
        MediaKind::Other => "",
    }
}
extern "C" fn tracks_of_type(this: u64, _s: u64, media: u64) -> u64 {
    let want = text(media);
    let of_type = |t: &Strong| track(t.id()).is_some_and(|t| media_type(t.stream.kind) == want);
    array_of(&asset_tracks(this).into_iter().filter(of_type).collect::<Vec<_>>())
}
extern "C" fn is_readable(this: u64, _s: u64) -> u64 {
    media(this).is_some() as u64
}
/// Playable when at least one track has a decoder.
extern "C" fn is_playable(this: u64, _s: u64) -> u64 {
    asset_tracks(this).iter().any(|t| track(t.id()).is_some_and(|t| !t.desc().is_null())) as u64
}
extern "C" fn load_values(this: u64, _s: u64, _keys: u64, handler: u64) {
    // Everything was read when the asset was made; the handler may assume a later call.
    let (_keep, handler) = (Strong::retain(this), Block::copy(handler));
    run_on(0, move || {
        handler.call(&[]);
    });
}
extern "C" fn value_status(this: u64, _s: u64, _key: u64, err: u64) -> i64 {
    const LOADED: i64 = 2;
    const FAILED: i64 = 3;
    if media(this).is_some() {
        return LOADED;
    }
    set_error(err, ERR_FILE_FORMAT, "This media could not be opened.");
    FAILED
}

extern "C" fn track_asset(this: u64, _s: u64) -> u64 {
    autorelease(track(this).map_or(0, |t| t.asset.load().into_owned()))
}
extern "C" fn track_id(this: u64, _s: u64) -> i32 {
    track(this).map_or(0, |t| t.stream.index as i32 + 1)
}
extern "C" fn track_media_type(this: u64, _s: u64) -> u64 {
    ns(track(this).map_or("", |t| media_type(t.stream.kind)))
}
extern "C" fn track_has_type(this: u64, _s: u64, media: u64) -> u64 {
    track(this).is_some_and(|t| media_type(t.stream.kind) == text(media)) as u64
}
extern "C" fn track_fps(this: u64, _s: u64) -> f32 {
    track(this).filter(|t| t.stream.frame_rate.den > 0).map_or(0.0, |t| t.stream.frame_rate.num as f32 / t.stream.frame_rate.den as f32)
}
extern "C" fn track_bit_rate(this: u64, _s: u64) -> f32 {
    track(this).map_or(0.0, |t| t.stream.bit_rate as f32)
}
extern "C" fn track_descriptions(this: u64, _s: u64) -> u64 {
    let d = track(this).map_or(0, |t| t.desc() as u64);
    if d == 0 { array(&[]) } else { array(&[d]) }
}
extern "C" fn track_enabled(this: u64, _s: u64) -> u64 {
    track(this).is_none_or(|t| t.stream.enabled) as u64
}
#[repr(C)]
#[derive(Clone, Copy)]
pub struct Size {
    pub w: f64,
    pub h: f64,
}
extern "C" fn track_size(this: u64, _s: u64) -> Size {
    track(this).map_or(Size { w: 0.0, h: 0.0 }, |t| Size { w: t.stream.width as f64, h: t.stream.height as f64 })
}

/// An asset's duration (`INDEF` when the file does not say).
pub fn duration(asset: u64) -> CMTime {
    match media(asset) {
        Some(m) => m.duration.unwrap_or(time::INDEF),
        None => time::ZERO,
    }
}

obuntu_bridge_audio::by_value! { @method
    obuntu_av_asset_duration: big |a, this| {
        a.ret_val(duration(this));
    }
    obuntu_av_track_range: big |a, this| {
        let range = track(this).map(|t| {
            let d = t.time(t.stream.duration);
            CMTimeRange { start: t.time(t.stream.start), duration: if d.value > 0 { d } else { duration(t.asset.load().id()) } }
        });
        a.ret_val(range.unwrap_or(CMTimeRange { start: INVALID_TIME, duration: INVALID_TIME }));
    }
    obuntu_av_value_with_time: |a, _this| {
        let t = a.val::<CMTime>();
        a.ret_int(boxed(CMTimeRange { start: t, duration: time::INVALID }));
    }
    obuntu_av_value_with_range: |a, _this| {
        let r = a.val::<CMTimeRange>();
        a.ret_int(boxed(r));
    }
    obuntu_av_value_time: big |a, this| {
        a.ret_val(value_time(this).unwrap_or(INVALID_TIME));
    }
    obuntu_av_value_range: big |a, this| {
        a.ret_val(VALUES.get(this).and_then(|r| *lock(&r)).unwrap_or(CMTimeRange { start: INVALID_TIME, duration: INVALID_TIME }));
    }
}
const INVALID_TIME: CMTime = time::INVALID;

pub fn register() {
    crate::forget_on_dealloc!(ASSETS, TRACKS, VALUES);
    let entry = |addr: usize| addr as Imp;
    // Foundation's own class, when there is one.
    define("NSValue", "NSObject", &[], &[]);
    extend(
        "NSValue",
        &[("valueWithCMTime:", entry(swift_entry_addr!(obuntu_av_value_with_time))), ("valueWithCMTimeRange:", entry(swift_entry_addr!(obuntu_av_value_with_range)))],
        &[("CMTimeValue", entry(swift_entry_addr!(obuntu_av_value_time))), ("CMTimeRangeValue", entry(swift_entry_addr!(obuntu_av_value_range)))],
    );
    define(
        "AVAsset",
        "NSObject",
        &[("assetWithURL:", asset_with_url as Imp)],
        &[
            ("duration", entry(swift_entry_addr!(obuntu_av_asset_duration))),
            ("tracks", tracks as Imp),
            ("tracksWithMediaType:", tracks_of_type as Imp),
            ("isPlayable", is_playable as Imp),
            ("isReadable", is_readable as Imp),
            ("loadValuesAsynchronouslyForKeys:completionHandler:", load_values as Imp),
            ("statusOfValueForKey:error:", value_status as Imp),
        ],
    );
    define(
        "AVURLAsset",
        "AVAsset",
        &[("URLAssetWithURL:options:", asset_with_url as Imp)],
        &[("initWithURL:options:", init_with_url as Imp), ("URL", asset_url as Imp)],
    );
    define(
        "AVAssetTrack",
        "NSObject",
        &[],
        &[
            ("asset", track_asset as Imp),
            ("trackID", track_id as Imp),
            ("mediaType", track_media_type as Imp),
            ("hasMediaCharacteristic:", track_has_type as Imp),
            ("naturalSize", track_size as Imp),
            ("nominalFrameRate", track_fps as Imp),
            ("estimatedDataRate", track_bit_rate as Imp),
            ("timeRange", entry(swift_entry_addr!(obuntu_av_track_range))),
            ("formatDescriptions", track_descriptions as Imp),
            ("isEnabled", track_enabled as Imp),
        ],
    );
}
