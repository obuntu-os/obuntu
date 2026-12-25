//! `AVPlayerItem`: an asset with the state of its playback.

use super::asset;
use super::player;
use super::util::*;
use crate::time::{self, CMTime, CMTimeRange};
use obuntu_bridge_audio::args::swift_entry_addr;
use std::sync::Mutex;

// AVPlayerItemStatus
pub const READY: i64 = 1;
pub const FAILED: i64 = 2;

#[derive(Default)]
pub struct Item {
    pub asset: Strong,
    pub status: i64,
    pub error: Strong,
    /// Where playback begins and ends, when the app chose.
    pub start: Option<CMTime>,
    pub end: Option<CMTime>,
    pub player: Weak,
    pitch: Strong,
}
pub static ITEMS: States<Mutex<Item>> = States::new();

extern "C" fn init_asset(this: u64, _s: u64, asset: u64) -> u64 {
    lock(&ITEMS.of(this)).asset = Strong::retain(asset);
    this
}
extern "C" fn init_asset_keys(this: u64, s: u64, asset: u64, _keys: u64) -> u64 {
    // Everything about a file is known as soon as its asset exists.
    init_asset(this, s, asset)
}
extern "C" fn init_url(this: u64, s: u64, url: u64) -> u64 {
    init_asset(this, s, asset::asset_with_url(class("AVURLAsset"), 0, url, 0))
}
extern "C" fn make_asset(cls: u64, s: u64, asset: u64) -> u64 {
    autorelease(init_asset(alloc(cls), s, asset))
}
extern "C" fn make_asset_keys(cls: u64, s: u64, asset: u64, _keys: u64) -> u64 {
    make_asset(cls, s, asset)
}
extern "C" fn make_url(cls: u64, s: u64, url: u64) -> u64 {
    autorelease(init_url(alloc(cls), s, url))
}
/// A copy starts afresh: it is not playing in any player.
pub fn copy(item: u64) -> Strong {
    let new = new_object("AVPlayerItem");
    let (old, i) = (ITEMS.of(item), ITEMS.of(new.id()));
    let (old, mut i) = (lock(&old), lock(&i));
    i.asset = old.asset.clone();
    (i.start, i.end) = (old.start, old.end);
    i.pitch = old.pitch.clone();
    drop(i);
    new
}
extern "C" fn copy_with_zone(this: u64, _s: u64, _zone: u64) -> u64 {
    copy(this).into_owned()
}
extern "C" fn item_asset(this: u64, _s: u64) -> u64 {
    lock(&ITEMS.of(this)).asset.id()
}
extern "C" fn status(this: u64, _s: u64) -> i64 {
    lock(&ITEMS.of(this)).status
}
extern "C" fn last_error(this: u64, _s: u64) -> u64 {
    lock(&ITEMS.of(this)).error.id()
}
pub fn duration(item: u64) -> CMTime {
    let i = ITEMS.of(item);
    let (asset, status) = {
        let i = lock(&i);
        (i.asset.clone(), i.status)
    };
    if status == READY { asset::duration(asset.id()) } else { time::INDEF }
}
#[repr(C)]
#[derive(Clone, Copy)]
pub struct Size(pub f64, pub f64);
pub fn picture_size(item: u64) -> Size {
    let asset = lock(&ITEMS.of(item)).asset.clone();
    let video = asset::asset_tracks(asset.id()).into_iter().filter_map(|t| asset::track(t.id())).find(|t| t.stream.width > 0);
    video.map_or(Size(0.0, 0.0), |t| Size(t.stream.width as f64, t.stream.height as f64))
}
extern "C" fn presentation_size(this: u64, _s: u64) -> Size {
    if status(this, 0) == READY { picture_size(this) } else { Size(0.0, 0.0) }
}
/// Files are read as fast as they are played.
extern "C" fn likely_to_keep_up(this: u64, _s: u64) -> u64 {
    (status(this, 0) == READY) as u64
}
extern "C" fn buffer_empty(this: u64, _s: u64) -> u64 {
    (status(this, 0) != READY) as u64
}
extern "C" fn whole_range(this: u64, _s: u64) -> u64 {
    let d = duration(this);
    if !d.is_numeric() {
        return array(&[]);
    }
    array(&[asset::boxed(CMTimeRange { start: time::ZERO, duration: d })])
}
extern "C" fn pitch(this: u64, _s: u64) -> u64 {
    let i = ITEMS.of(this);
    let i = lock(&i);
    if i.pitch.id() == 0 { ns("Varispeed") } else { i.pitch.id() }
}
extern "C" fn set_pitch(this: u64, _s: u64, v: u64) {
    if text(v) != "Varispeed" {
        trace(|| "player: speed changes also shift the pitch".into());
    }
    lock(&ITEMS.of(this)).pitch = Strong::retain(v);
}

fn seek(item: u64, t: CMTime, handler: u64) {
    let i = ITEMS.of(item);
    let player = lock(&i).player.load();
    if player.id() != 0 && player::current(player.id()) == item {
        return player::seek(player.id(), t, handler);
    }
    lock(&i).start = Some(t);
    let handler = Block::copy(handler);
    on_main(move || {
        handler.call(&[1]);
    });
}
obuntu_bridge_audio::by_value! { @method
    obuntu_av_item_duration: big |a, this| {
        a.ret_val(duration(this));
    }
    obuntu_av_item_time: big |a, this| {
        let i = ITEMS.of(this);
        let (player, start) = {
            let i = lock(&i);
            (i.player.load(), i.start)
        };
        let playing = player.id() != 0 && player::current(player.id()) == this;
        a.ret_val(if playing { player::now(player.id()) } else { start.unwrap_or(crate::time::ZERO) });
    }
    obuntu_av_item_seek: |a, this| {
        let t = a.val::<CMTime>();
        seek(this, t, 0);
    }
    obuntu_av_item_seek_handler: |a, this| {
        let (t, handler) = (a.val::<CMTime>(), a.int());
        seek(this, t, handler);
    }
    obuntu_av_item_seek_tolerance: |a, this| {
        let (t, _before, _after, handler) = (a.val::<CMTime>(), a.val::<CMTime>(), a.val::<CMTime>(), a.int());
        seek(this, t, handler);
    }
    obuntu_av_item_end: big |a, this| {
        a.ret_val(lock(&ITEMS.of(this)).end.unwrap_or(crate::time::INVALID));
    }
    obuntu_av_item_set_end: |a, this| {
        let t = a.val::<CMTime>();
        lock(&ITEMS.of(this)).end = t.is_numeric().then_some(t);
    }
}

pub fn register() {
    crate::forget_on_dealloc!(ITEMS);
    let entry = |addr: usize| addr as Imp;
    define(
        "AVPlayerItem",
        "NSObject",
        &[
            ("playerItemWithURL:", make_url as Imp),
            ("playerItemWithAsset:", make_asset as Imp),
            ("playerItemWithAsset:automaticallyLoadedAssetKeys:", make_asset_keys as Imp),
        ],
        &[
            ("initWithURL:", init_url as Imp),
            ("initWithAsset:", init_asset as Imp),
            ("initWithAsset:automaticallyLoadedAssetKeys:", init_asset_keys as Imp),
            ("copyWithZone:", copy_with_zone as Imp),
            ("asset", item_asset as Imp),
            ("status", status as Imp),
            ("error", last_error as Imp),
            ("duration", entry(swift_entry_addr!(obuntu_av_item_duration))),
            ("currentTime", entry(swift_entry_addr!(obuntu_av_item_time))),
            ("seekToTime:", entry(swift_entry_addr!(obuntu_av_item_seek))),
            ("seekToTime:completionHandler:", entry(swift_entry_addr!(obuntu_av_item_seek_handler))),
            ("seekToTime:toleranceBefore:toleranceAfter:completionHandler:", entry(swift_entry_addr!(obuntu_av_item_seek_tolerance))),
            ("forwardPlaybackEndTime", entry(swift_entry_addr!(obuntu_av_item_end))),
            ("setForwardPlaybackEndTime:", entry(swift_entry_addr!(obuntu_av_item_set_end))),
            ("presentationSize", presentation_size as Imp),
            ("isPlaybackLikelyToKeepUp", likely_to_keep_up as Imp),
            ("isPlaybackBufferFull", likely_to_keep_up as Imp),
            ("isPlaybackBufferEmpty", buffer_empty as Imp),
            ("loadedTimeRanges", whole_range as Imp),
            ("seekableTimeRanges", whole_range as Imp),
            ("audioTimePitchAlgorithm", pitch as Imp),
            ("setAudioTimePitchAlgorithm:", set_pitch as Imp),
        ],
    );
}
