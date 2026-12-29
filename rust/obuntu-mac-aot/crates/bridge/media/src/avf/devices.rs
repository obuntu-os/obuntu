//! `AVCaptureDevice` (cameras and microphones), its formats, discovery and inputs.

use super::camera::{self, CamFormat, Camera, Place};
use super::privacy::{self, Kind};
use super::util::*;
use crate::time::CMTime;
use crate::{cv, format};
use obuntu_bridge_audio::args::swift_entry_addr;
use obuntu_bridge_audio::cf::{self, CFTypeRef};
use obuntu_bridge_audio::ff::pix;
use obuntu_bridge_audio::{backend, pw};
use std::sync::Mutex;

pub const VIDEO: &str = "vide";
pub const AUDIO: &str = "soun";

// AVCaptureDevicePosition
const UNSPECIFIED: i64 = 0;
const BACK: i64 = 1;
const FRONT: i64 = 2;

const EXTERNAL: &str = "AVCaptureDeviceTypeExternal";
const BUILT_IN: &str = "AVCaptureDeviceTypeBuiltInWideAngleCamera";
const MICROPHONE: &str = "AVCaptureDeviceTypeMicrophone";

#[derive(Clone)]
pub enum Hardware {
    Camera(Camera),
    /// An audio device by its CoreAudio identifier.
    Microphone(u32),
}

#[derive(Default)]
pub struct Device {
    uid: String,
    hardware: Option<Hardware>,
    formats: Vec<Strong>,
    /// The app's choice; nil until it makes one.
    active: Strong,
    min_duration: Option<CMTime>,
    max_duration: Option<CMTime>,
    /// Something changed since the configuration was locked.
    changed: bool,
}
static DEVICES: States<Mutex<Device>> = States::new();
/// One object per device for the life of the app, as AVFoundation keeps them.
static KNOWN: Mutex<Vec<(String, u64)>> = Mutex::new(Vec::new());

#[derive(Default)]
struct Format {
    camera: Option<CamFormat>,
    desc: usize,
    range: Strong,
}
impl Drop for Format {
    fn drop(&mut self) {
        cf::release(self.desc as CFTypeRef);
    }
}
static FORMATS: States<Mutex<Format>> = States::new();
static RANGES: States<Mutex<(f64, f64)>> = States::new();

fn object_for(uid: &str, hardware: Hardware) -> u64 {
    let mut known = lock(&KNOWN);
    let o = match known.iter().find(|(u, _)| u == uid) {
        Some((_, o)) => *o,
        None => {
            let o = new_object("AVCaptureDevice").into_owned();
            known.push((uid.to_string(), o));
            o
        }
    };
    let d = DEVICES.of(o);
    let mut d = lock(&d);
    // A camera may publish its formats late, or come back changed.
    if let (Some(Hardware::Camera(old)), Hardware::Camera(new)) = (&d.hardware, &hardware) {
        if old.formats != new.formats {
            d.formats.clear();
        }
    }
    d.uid = uid.to_string();
    d.hardware = Some(hardware);
    o
}
pub fn cameras() -> Vec<u64> {
    camera::list().into_iter().map(|c| object_for(&c.uid.clone(), Hardware::Camera(c))).collect()
}
fn microphones() -> Vec<u64> {
    backend::devices().into_iter().filter(|d| d.in_ch > 0).map(|d| object_for(&d.uid, Hardware::Microphone(d.id))).collect()
}
/// The devices of a media type present now. Asking implies an interest in later changes.
fn devices_for(media: &str) -> Vec<u64> {
    watch();
    list(media)
}
fn list(media: &str) -> Vec<u64> {
    match media {
        VIDEO => cameras(),
        AUDIO => microphones(),
        "" => cameras().into_iter().chain(microphones()).collect(),
        _ => Vec::new(),
    }
}

pub fn hardware(device: u64) -> Option<Hardware> {
    DEVICES.get(device).and_then(|d| lock(&d).hardware.clone())
}
pub fn kind(device: u64) -> Option<Kind> {
    Some(match hardware(device)? {
        Hardware::Camera(_) => Kind::Camera,
        Hardware::Microphone(_) => Kind::Microphone,
    })
}
fn media_of(device: u64) -> &'static str {
    match kind(device) {
        Some(Kind::Camera) => VIDEO,
        Some(Kind::Microphone) => AUDIO,
        None => "",
    }
}
fn kind_for(media: u64) -> Option<Kind> {
    match text(media).as_str() {
        VIDEO => Some(Kind::Camera),
        AUDIO => Some(Kind::Microphone),
        _ => None,
    }
}

// --- finding devices ---

extern "C" fn devices_all(_c: u64, _s: u64) -> u64 {
    array(&devices_for(""))
}
extern "C" fn devices_with_media(_c: u64, _s: u64, media: u64) -> u64 {
    array(&devices_for(&text(media)))
}
fn default_for(media: &str) -> u64 {
    let all = devices_for(media);
    if media == AUDIO {
        let uid = backend::device(backend::default_input()).map(|d| d.uid);
        let chosen = all.iter().find(|o| DEVICES.get(**o).is_some_and(|d| Some(&lock(&d).uid) == uid.as_ref()));
        if let Some(o) = chosen {
            return *o;
        }
    }
    all.first().copied().unwrap_or(0)
}
extern "C" fn default_with_media(_c: u64, _s: u64, media: u64) -> u64 {
    default_for(&text(media))
}
extern "C" fn default_with_type(_c: u64, _s: u64, kind: u64, media: u64, position: i64) -> u64 {
    let (media, types) = (text(media), [text(kind)]);
    let fits = |o: u64| matches(o, &types, position);
    let default = default_for(&media);
    if default != 0 && fits(default) {
        return default;
    }
    devices_for(&media).into_iter().find(|o| fits(*o)).unwrap_or(0)
}
extern "C" fn preferred_camera(_c: u64, _s: u64) -> u64 {
    default_for(VIDEO)
}
extern "C" fn with_unique_id(_c: u64, _s: u64, uid: u64) -> u64 {
    let want = text(uid);
    devices_for("").into_iter().find(|o| DEVICES.get(*o).is_some_and(|d| lock(&d).uid == want)).unwrap_or(0)
}
extern "C" fn authorization(_c: u64, _s: u64, media: u64) -> i64 {
    kind_for(media).map_or(privacy::NOT_DETERMINED, privacy::status)
}
extern "C" fn request_access(_c: u64, _s: u64, media: u64, handler: u64) {
    let (kind, handler) = (kind_for(media), Block::copy(handler));
    std::thread::spawn(move || {
        attach_thread();
        let granted = kind.is_some_and(privacy::request);
        handler.call(&[granted as u64]);
    });
}

/// Whether a device is one of `types` (any, when empty) at `position`.
fn matches(device: u64, types: &[String], position: i64) -> bool {
    let t = type_of(device);
    let same = |want: &String| match want.as_str() {
        // The names these types had before macOS 14.
        "AVCaptureDeviceTypeExternalUnknown" => t == EXTERNAL,
        "AVCaptureDeviceTypeBuiltInMicrophone" => t == MICROPHONE,
        w => w == t,
    };
    (types.is_empty() || types.iter().any(same)) && (position == UNSPECIFIED || position == device_position(device, 0))
}

static DISCOVERIES: States<Mutex<(Vec<String>, String, i64)>> = States::new();
extern "C" fn discovery_make(c: u64, _s: u64, types: u64, media: u64, position: i64) -> u64 {
    let o = send(c, "new", &[]);
    *lock(&DISCOVERIES.of(o)) = (array_items(types).into_iter().map(text).collect(), text(media), position);
    autorelease(o)
}
/// The devices present now that fit the request.
extern "C" fn discovery_devices(this: u64, _s: u64) -> u64 {
    let d = DISCOVERIES.of(this);
    let (types, media, position) = lock(&d).clone();
    array(&devices_for(&media).into_iter().filter(|o| matches(*o, &types, position)).collect::<Vec<_>>())
}

// --- properties ---

extern "C" fn unique_id(this: u64, _s: u64) -> u64 {
    ns(&lock(&DEVICES.of(this)).uid)
}
/// A text the hardware knows about itself: `(camera's, microphone's)`.
fn describe(this: u64, of_camera: fn(&Camera) -> &String, of_mic: fn(&backend::Device) -> &String) -> u64 {
    match hardware(this) {
        Some(Hardware::Camera(c)) => ns(of_camera(&c)),
        Some(Hardware::Microphone(id)) => backend::device(id).map_or(0, |d| ns(of_mic(&d))),
        None => 0,
    }
}
extern "C" fn localized_name(this: u64, _s: u64) -> u64 {
    describe(this, |c| &c.name, |d| &d.name)
}
extern "C" fn model_id(this: u64, _s: u64) -> u64 {
    describe(this, |c| &c.model, |d| &d.name)
}
extern "C" fn manufacturer(this: u64, _s: u64) -> u64 {
    describe(this, |c| &c.maker, |d| &d.mfr)
}
extern "C" fn device_position(this: u64, _s: u64) -> i64 {
    match hardware(this) {
        Some(Hardware::Camera(Camera { place: Place::BuiltIn { front: Some(front) }, .. })) => if front { FRONT } else { BACK },
        _ => UNSPECIFIED,
    }
}
fn type_of(device: u64) -> &'static str {
    match hardware(device) {
        Some(Hardware::Camera(Camera { place: Place::External, .. })) => EXTERNAL,
        Some(Hardware::Camera(_)) => BUILT_IN,
        Some(Hardware::Microphone(_)) => MICROPHONE,
        None => "",
    }
}
extern "C" fn device_type(this: u64, _s: u64) -> u64 {
    ns(type_of(this))
}
pub fn camera_transport(c: &Camera) -> u32 {
    u32::from_be_bytes(if c.place == Place::External { *b"usb " } else { *b"bltn" })
}
extern "C" fn transport(this: u64, _s: u64) -> i32 {
    match hardware(this) {
        Some(Hardware::Camera(c)) => camera_transport(&c) as i32,
        Some(Hardware::Microphone(id)) => backend::device(id).map_or(0, |d| d.transport as i32),
        None => 0,
    }
}
extern "C" fn is_connected(this: u64, _s: u64) -> u64 {
    devices_for(media_of(this)).contains(&this) as u64
}
extern "C" fn has_media(this: u64, _s: u64, media: u64) -> u64 {
    (media_of(this) == text(media)) as u64
}
extern "C" fn in_use_elsewhere(this: u64, _s: u64) -> u64 {
    match hardware(this) {
        // While we capture through PipeWire, it is PipeWire that has the device open.
        Some(Hardware::Camera(c)) => (!super::capture::uses(this) && camera::in_use_by_another(&c)) as u64,
        _ => 0,
    }
}

// --- configuration ---

/// No other process contends for the settings: they apply to our own capture only.
extern "C" fn lock_configuration(this: u64, _s: u64, _err: u64) -> u64 {
    lock(&DEVICES.of(this)).changed = false;
    1
}
extern "C" fn unlock_configuration(this: u64, _s: u64) {
    if std::mem::take(&mut lock(&DEVICES.of(this)).changed) {
        super::capture::device_changed(this);
    }
}

/// CoreVideo's name for the pictures a camera format delivers.
fn cv_format(p: i32) -> u32 {
    match p {
        pix::NV12 => cv::PF_NV12_VIDEO,
        pix::YUV420P => cv::PF_I420,
        pix::YUVJ422P => u32::from_be_bytes(*b"jpeg"),
        pix::YUYV422 => cv::PF_YUY2,
        pix::UYVY422 => cv::PF_2VUY,
        pix::RGBA | pix::RGB0 => cv::PF_32RGBA,
        pix::RGB24 => 24,
        pix::BGR24 => u32::from_be_bytes(*b"24BG"),
        _ => cv::PF_BGRA,
    }
}
fn new_format(f: &CamFormat) -> Strong {
    let o = new_object("AVCaptureDeviceFormat");
    let range = new_object("AVFrameRateRange");
    *lock(&RANGES.of(range.id())) = (f.fps_min, f.fps_max);
    *lock(&FORMATS.of(o.id())) = Format { camera: Some(f.clone()), desc: format::new_video(cv_format(f.pix), f.w as i32, f.h as i32, std::ptr::null()) as usize, range };
    o
}
fn format_objects(device: u64) -> Vec<Strong> {
    let d = DEVICES.of(device);
    let mut d = lock(&d);
    if let (true, Some(Hardware::Camera(c))) = (d.formats.is_empty(), &d.hardware) {
        d.formats = c.formats.iter().map(new_format).collect();
    }
    d.formats.clone()
}
fn camera_format(format: u64) -> Option<CamFormat> {
    FORMATS.get(format).and_then(|f| lock(&f).camera.clone())
}
extern "C" fn formats(this: u64, _s: u64) -> u64 {
    array_of(&format_objects(this))
}
/// The offered format closest to a size: fastest first, then uncompressed ones.
pub fn closest(formats: &[CamFormat], w: u32, h: u32) -> Option<&CamFormat> {
    formats.iter().min_by_key(|f| (f.w.abs_diff(w) + f.h.abs_diff(h), -(f.fps_max.min(30.0) as i64), f.pix == pix::YUVJ422P))
}
extern "C" fn active_format(this: u64, _s: u64) -> u64 {
    let chosen = lock(&DEVICES.of(this)).active.id();
    if chosen != 0 {
        return chosen;
    }
    let objects = format_objects(this);
    let all: Vec<CamFormat> = objects.iter().filter_map(|o| camera_format(o.id())).collect();
    let best = closest(&all, 1280, 720).and_then(|b| all.iter().position(|f| f == b));
    best.map_or(0, |i| objects[i].id())
}
extern "C" fn set_active_format(this: u64, _s: u64, f: u64) {
    let d = DEVICES.of(this);
    let mut d = lock(&d);
    if d.formats.iter().any(|x| x.id() == f) {
        d.active = Strong::retain(f);
        // As on macOS, a new format brings its own frame rates.
        (d.min_duration, d.max_duration) = (None, None);
        d.changed = true;
    }
}
/// The format the app chose, if it did.
pub fn chosen_format(device: u64) -> Option<CamFormat> {
    let id = lock(&DEVICES.of(device)).active.id();
    camera_format(id)
}
/// A session preset replaces an earlier choice of format.
pub fn forget_format(device: u64) {
    lock(&DEVICES.of(device)).active = Strong::default();
}

fn duration_of(fps: f64) -> CMTime {
    if fps <= 0.0 { crate::time::INVALID } else { CMTime::new((1000.0 * 1000.0 / fps).round() as i64, 1_000_000) }
}
/// Frames per second to run a camera at in `format`.
pub fn frame_rate(device: u64, format: &CamFormat) -> u32 {
    let fastest = lock(&DEVICES.of(device)).min_duration.map(|d| 1.0 / d.seconds()).filter(|f| f.is_finite());
    let max = if format.fps_max > 0.0 { format.fps_max } else { 30.0 };
    fastest.unwrap_or(30.0).clamp(format.fps_min.max(1.0).min(max), max).round() as u32
}

pub fn preset_size(preset: &str) -> Option<(u32, u32)> {
    let size = preset.strip_prefix("AVCaptureSessionPreset")?;
    Some(match size {
        "Low" => (320, 240),
        "Medium" => (640, 480),
        "High" | "" => (1280, 720),
        "Photo" => (u32::MAX / 4, u32::MAX / 4),
        "iFrame960x540" => (960, 540),
        "iFrame1280x720" => (1280, 720),
        _ => {
            let (w, h) = size.split_once('x')?;
            (w.parse().ok()?, h.parse().ok()?)
        }
    })
}
pub fn supports_preset(device: u64, preset: &str) -> bool {
    let Some(Hardware::Camera(c)) = hardware(device) else {
        return kind(device).is_some() && ["High", "Medium", "Low"].iter().any(|p| preset.ends_with(p));
    };
    match preset {
        "AVCaptureSessionPresetInputPriority" | "AVCaptureSessionPresetHigh" | "AVCaptureSessionPresetMedium" | "AVCaptureSessionPresetLow" | "AVCaptureSessionPresetPhoto" => true,
        _ => preset_size(preset).is_some_and(|(w, h)| c.formats.iter().any(|f| f.w == w && f.h == h)),
    }
}
extern "C" fn supports_session_preset(this: u64, _s: u64, preset: u64) -> u64 {
    supports_preset(this, &text(preset)) as u64
}

// --- formats and frame-rate ranges ---

extern "C" fn format_description(this: u64, _s: u64) -> u64 {
    lock(&FORMATS.of(this)).desc as u64
}
extern "C" fn format_media(_this: u64, _s: u64) -> u64 {
    ns(VIDEO)
}
extern "C" fn format_ranges(this: u64, _s: u64) -> u64 {
    array(&[lock(&FORMATS.of(this)).range.id()])
}
/// Cameras here have no segmentation of their own, so portrait and similar effects are
/// neither supported nor active.
extern "C" fn no_effect(_this: u64, _s: u64) -> u64 {
    0
}
extern "C" fn range_min(this: u64, _s: u64) -> f64 {
    lock(&RANGES.of(this)).0
}
extern "C" fn range_max(this: u64, _s: u64) -> f64 {
    lock(&RANGES.of(this)).1
}

fn active_range(device: u64) -> (f64, f64) {
    camera_format(active_format(device, 0)).map_or((0.0, 0.0), |f| (f.fps_min, f.fps_max))
}
obuntu_bridge_audio::by_value! { @method
    obuntu_av_range_min_duration: big |a, this| {
        a.ret_val(duration_of(lock(&RANGES.of(this)).1));
    }
    obuntu_av_range_max_duration: big |a, this| {
        a.ret_val(duration_of(lock(&RANGES.of(this)).0));
    }
    obuntu_av_device_min_duration: big |a, this| {
        let set = lock(&DEVICES.of(this)).min_duration;
        a.ret_val(set.unwrap_or_else(|| duration_of(active_range(this).1.min(30.0))));
    }
    obuntu_av_device_max_duration: big |a, this| {
        let set = lock(&DEVICES.of(this)).max_duration;
        a.ret_val(set.unwrap_or_else(|| duration_of(active_range(this).1.min(30.0))));
    }
    obuntu_av_device_set_min_duration: |a, this| {
        let t = a.val::<CMTime>();
        let d = DEVICES.of(this);
        let mut d = lock(&d);
        // An invalid time asks for the format's default.
        d.min_duration = (t.is_numeric() && t.value > 0).then_some(t);
        d.changed = true;
    }
    obuntu_av_device_set_max_duration: |a, this| {
        let t = a.val::<CMTime>();
        lock(&DEVICES.of(this)).max_duration = (t.is_numeric() && t.value > 0).then_some(t);
    }
}

// --- AVCaptureDeviceInput ---

static INPUTS: States<Mutex<u64>> = States::new();
/// The device behind an input, or 0.
pub fn input_source(input: u64) -> u64 {
    INPUTS.get(input).map_or(0, |d| *lock(&d))
}
extern "C" fn input_make(c: u64, _s: u64, device: u64, err: u64) -> u64 {
    autorelease(send(alloc(c), "initWithDevice:error:", &[device, err]))
}
extern "C" fn input_init(this: u64, _s: u64, device: u64, err: u64) -> u64 {
    let refusal = match kind(device) {
        None => Some((ERR_DEVICE_NOT_CONNECTED, "The device is not available.")),
        // When the user was not asked yet, the session asks and starts once they agree.
        Some(k) if privacy::status(k) == privacy::DENIED => Some((ERR_NOT_AUTHORIZED, "Access to the device was not allowed.")),
        Some(_) => None,
    };
    if let Some((code, why)) = refusal {
        set_error(err, code, why);
        release_self(this);
        return 0;
    }
    *lock(&INPUTS.of(this)) = device;
    this
}
extern "C" fn input_device(this: u64, _s: u64) -> u64 {
    input_source(this)
}

// --- plugging and unplugging ---

static PRESENT: Mutex<Vec<u64>> = Mutex::new(Vec::new());

fn on_change(change: pw::Change) {
    if change != pw::Change::Devices {
        return;
    }
    // Not on PipeWire's own thread: listing devices talks to it.
    run_on(0, || {
        let now = list("");
        let before = std::mem::replace(&mut *lock(&PRESENT), now.clone());
        let missing = |from: &[u64], of: &[u64]| of.iter().copied().filter(|o| !from.contains(o)).collect::<Vec<_>>();
        let (added, removed) = (missing(&before, &now), missing(&now, &before));
        for o in &added {
            notify("AVCaptureDeviceWasConnectedNotification", *o, 0);
        }
        for o in &removed {
            notify("AVCaptureDeviceWasDisconnectedNotification", *o, 0);
        }
        if !added.is_empty() || !removed.is_empty() {
            super::cmio::devices_changed();
        }
    });
}
/// Starts reporting devices that come and go.
pub fn watch() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        *lock(&PRESENT) = list("");
        pw::set_change_hook(on_change);
    });
}
pub fn register() {
    crate::forget_on_dealloc!(DEVICES, FORMATS, RANGES, DISCOVERIES, INPUTS);
    let entry = |addr: usize| addr as Imp;
    define(
        "AVCaptureDevice",
        "NSObject",
        &[
            ("devices", devices_all as Imp),
            ("devicesWithMediaType:", devices_with_media as Imp),
            ("defaultDeviceWithMediaType:", default_with_media as Imp),
            ("defaultDeviceWithDeviceType:mediaType:position:", default_with_type as Imp),
            ("systemPreferredCamera", preferred_camera as Imp),
            ("deviceWithUniqueID:", with_unique_id as Imp),
            ("authorizationStatusForMediaType:", authorization as Imp),
            ("requestAccessForMediaType:completionHandler:", request_access as Imp),
        ],
        &[
            ("uniqueID", unique_id as Imp),
            ("localizedName", localized_name as Imp),
            ("modelID", model_id as Imp),
            ("manufacturer", manufacturer as Imp),
            ("position", device_position as Imp),
            ("deviceType", device_type as Imp),
            ("transportType", transport as Imp),
            ("isConnected", is_connected as Imp),
            ("hasMediaType:", has_media as Imp),
            ("isInUseByAnotherApplication", in_use_elsewhere as Imp),
            ("lockForConfiguration:", lock_configuration as Imp),
            ("unlockForConfiguration", unlock_configuration as Imp),
            ("formats", formats as Imp),
            ("activeFormat", active_format as Imp),
            ("setActiveFormat:", set_active_format as Imp),
            ("activeVideoMinFrameDuration", entry(swift_entry_addr!(obuntu_av_device_min_duration))),
            ("setActiveVideoMinFrameDuration:", entry(swift_entry_addr!(obuntu_av_device_set_min_duration))),
            ("activeVideoMaxFrameDuration", entry(swift_entry_addr!(obuntu_av_device_max_duration))),
            ("setActiveVideoMaxFrameDuration:", entry(swift_entry_addr!(obuntu_av_device_set_max_duration))),
            ("supportsAVCaptureSessionPreset:", supports_session_preset as Imp),
            ("isPortraitEffectActive", no_effect as Imp),
            ("isCenterStageActive", no_effect as Imp),
            ("isStudioLightActive", no_effect as Imp),
        ],
    );
    define(
        "AVCaptureDeviceFormat",
        "NSObject",
        &[],
        &[
            ("formatDescription", format_description as Imp),
            ("mediaType", format_media as Imp),
            ("videoSupportedFrameRateRanges", format_ranges as Imp),
            ("isPortraitEffectSupported", no_effect as Imp),
            ("isCenterStageSupported", no_effect as Imp),
            ("isStudioLightSupported", no_effect as Imp),
        ],
    );
    define(
        "AVFrameRateRange",
        "NSObject",
        &[],
        &[
            ("minFrameRate", range_min as Imp),
            ("maxFrameRate", range_max as Imp),
            ("minFrameDuration", entry(swift_entry_addr!(obuntu_av_range_min_duration))),
            ("maxFrameDuration", entry(swift_entry_addr!(obuntu_av_range_max_duration))),
        ],
    );
    define(
        "AVCaptureDeviceDiscoverySession",
        "NSObject",
        &[("discoverySessionWithDeviceTypes:mediaType:position:", discovery_make as Imp)],
        &[("devices", discovery_devices as Imp)],
    );
    define("AVCaptureInput", "NSObject", &[], &[]);
    define(
        "AVCaptureDeviceInput",
        "AVCaptureInput",
        &[("deviceInputWithDevice:error:", input_make as Imp)],
        &[("initWithDevice:error:", input_init as Imp), ("device", input_device as Imp)],
    );
}
