//! AVCaptureDevice (cameras and microphones), AVCaptureDeviceFormat, AVFrameRateRange,
//! AVCaptureDeviceDiscoverySession, AVCaptureDeviceInput and the CoreMediaIO device list.

#![allow(non_snake_case, dead_code, clippy::missing_safety_doc)]

use super::camera::{self, Camera};
use super::privacy::{self, Kind};
use super::util::*;
use crate::frameworks::audio::backend;
use crate::frameworks::coremedia::format;
use crate::frameworks::coremedia::time::{self, CMTime};
use crate::frameworks::corefoundation::cf::{self, CFTypeRef};
use std::sync::Mutex;

pub const MEDIA_VIDEO: &str = "vide";
pub const MEDIA_AUDIO: &str = "soun";
pub const ERR_NOT_AUTHORIZED: i64 = -11852;
pub const ERR_DEVICE_NOT_CONNECTED: i64 = -11814;

#[derive(Clone, Debug)]
pub enum DevKind {
    Camera(Camera),
    Mic(u32),
}

#[derive(Default)]
pub struct DeviceState {
    pub uid: String,
    pub name: String,
    pub model: String,
    pub kind: Option<DevKind>,
    pub active_format: u64,
    pub min_frame_duration: Option<CMTime>,
    pub formats: Vec<u64>,
}

static DEVICES: States<DeviceState> = States::new();
static FORMATS: States<FormatState> = States::new();
static RANGES: States<(f64, f64)> = States::new();
static CACHE: Mutex<Vec<(String, u64)>> = Mutex::new(Vec::new());

#[derive(Default)]
pub struct FormatState {
    pub w: u32,
    pub h: u32,
    pub fps_min: f64,
    pub fps_max: f64,
    pub pix: i32,
    pub desc: usize,
    pub cam: Option<Camera>,
    pub cam_fmt: Option<camera::CamFormat>,
    pub range: u64,
}

pub fn device_state(obj: u64) -> Option<std::sync::Arc<Mutex<DeviceState>>> {
    DEVICES.peek(obj)
}

fn device_for(uid: &str, name: &str, model: &str, kind: DevKind) -> u64 {
    let mut c = lock(&CACHE);
    if let Some((_, o)) = c.iter().find(|(u, _)| u == uid) {
        // refresh the formats of an existing object (cameras publish them late)
        let o = *o;
        if let Some(st) = DEVICES.peek(o) {
            lock(&st).kind = Some(kind);
        }
        return o;
    }
    let obj = send(cls("AVCaptureDevice"), "new", &[]);
    {
        let st = DEVICES.of(obj);
        let mut g = lock(&st);
        g.uid = uid.to_string();
        g.name = name.to_string();
        g.model = model.to_string();
        g.kind = Some(kind);
    }
    c.push((uid.to_string(), obj));
    obj
}

pub fn video_devices() -> Vec<u64> {
    camera::list().into_iter().map(|cam| device_for(&cam.uid.clone(), &cam.name.clone(), &cam.model.clone(), DevKind::Camera(cam))).collect()
}
pub fn audio_devices() -> Vec<u64> {
    backend::devices().into_iter().filter(|d| d.in_ch > 0).map(|d| device_for(&d.uid, &d.name, &d.name, DevKind::Mic(d.id))).collect()
}

fn media_devices(media: &str) -> Vec<u64> {
    match media {
        MEDIA_VIDEO => video_devices(),
        MEDIA_AUDIO => audio_devices(),
        _ => Vec::new(),
    }
}

fn media_of(o: u64) -> &'static str {
    match DEVICES.peek(o).and_then(|s| lock(&s).kind.clone()) {
        Some(DevKind::Camera(_)) => MEDIA_VIDEO,
        Some(DevKind::Mic(_)) => MEDIA_AUDIO,
        None => "",
    }
}

fn privacy_kind(media: &str) -> Option<Kind> {
    match media {
        MEDIA_VIDEO => Some(Kind::Camera),
        MEDIA_AUDIO => Some(Kind::Microphone),
        _ => None,
    }
}

// ---- AVCaptureDevice class methods

unsafe extern "C" fn devices_with_media_type(_c: u64, _s: u64, media: u64) -> u64 {
    ns_array(&media_devices(&text(media)))
}
unsafe extern "C" fn default_device_media(_c: u64, _s: u64, media: u64) -> u64 {
    let m = text(media);
    let list = media_devices(&m);
    if m == MEDIA_AUDIO {
        let def = backend::default_input();
        if let Some(d) = backend::device(def) {
            if let Some(o) = list.iter().find(|o| DEVICES.peek(**o).map(|s| lock(&s).uid == d.uid).unwrap_or(false)) {
                return *o;
            }
        }
    }
    list.first().copied().unwrap_or(0)
}
unsafe extern "C" fn default_device_type(c: u64, s: u64, ty: u64, media: u64, _pos: i64) -> u64 {
    let _ = ty;
    default_device_media(c, s, media)
}
unsafe extern "C" fn device_with_id(_c: u64, _s: u64, uid: u64) -> u64 {
    let want = text(uid);
    video_devices().into_iter().chain(audio_devices()).find(|o| DEVICES.peek(*o).map(|s| lock(&s).uid == want).unwrap_or(false)).unwrap_or(0)
}
unsafe extern "C" fn auth_status(_c: u64, _s: u64, media: u64) -> i64 {
    match privacy_kind(&text(media)) {
        Some(k) => privacy::status(k),
        None => privacy::NOT_DETERMINED,
    }
}
unsafe extern "C" fn request_access(_c: u64, _s: u64, media: u64, handler: u64) {
    let handler = copy_block(handler);
    let kind = privacy_kind(&text(media));
    std::thread::spawn(move || {
        crate::frameworks::tsd::ensure();
        let granted = kind.map(privacy::request).unwrap_or(false);
        call_block(handler, &[granted as u64]);
    });
}

// ---- instance properties

fn with_dev<R: Default>(this: u64, f: impl FnOnce(&DeviceState) -> R) -> R {
    DEVICES.peek(this).map(|s| f(&lock(&s))).unwrap_or_default()
}
unsafe extern "C" fn d_unique_id(this: u64, _s: u64) -> u64 {
    ns(&with_dev(this, |d| d.uid.clone()))
}
unsafe extern "C" fn d_name(this: u64, _s: u64) -> u64 {
    ns(&with_dev(this, |d| d.name.clone()))
}
unsafe extern "C" fn d_model(this: u64, _s: u64) -> u64 {
    ns(&with_dev(this, |d| d.model.clone()))
}
unsafe extern "C" fn d_manufacturer(_this: u64, _s: u64) -> u64 {
    ns("Obuntu")
}
unsafe extern "C" fn d_position(_this: u64, _s: u64) -> i64 {
    0
}
unsafe extern "C" fn d_type(this: u64, _s: u64) -> u64 {
    let t = match DEVICES.peek(this).and_then(|s| lock(&s).kind.clone()) {
        Some(DevKind::Camera(c)) => {
            if c.uid.contains("usb") || matches!(c.source, camera::Source::V4l2 { .. } | camera::Source::Test) { "AVCaptureDeviceTypeExternal" } else { "AVCaptureDeviceTypeBuiltInWideAngleCamera" }
        }
        Some(DevKind::Mic(_)) => "AVCaptureDeviceTypeMicrophone",
        None => "",
    };
    ns(t)
}
unsafe extern "C" fn d_connected(this: u64, _s: u64) -> u64 {
    u64::from(DEVICES.peek(this).is_some())
}
unsafe extern "C" fn d_has_media(this: u64, _s: u64, media: u64) -> u64 {
    u64::from(media_of(this) == text(media))
}
unsafe extern "C" fn d_lock(_this: u64, _s: u64, _err: u64) -> u64 {
    1
}
unsafe extern "C" fn d_unlock(_this: u64, _s: u64) {}
unsafe extern "C" fn d_in_use_elsewhere(_this: u64, _s: u64) -> u64 {
    0
}
unsafe extern "C" fn d_suspended(_this: u64, _s: u64) -> u64 {
    0
}
unsafe extern "C" fn d_transport(this: u64, _s: u64) -> i64 {
    match DEVICES.peek(this).and_then(|s| lock(&s).kind.clone()) {
        Some(DevKind::Camera(c)) => if matches!(c.source, camera::Source::V4l2 { .. } | camera::Source::Test) { fcc_i(b"usb ") } else { fcc_i(b"bltn") },
        Some(DevKind::Mic(id)) => backend::device(id).map(|d| d.transport as i64).unwrap_or(0),
        None => 0,
    }
}
fn fcc_i(b: &[u8; 4]) -> i64 {
    u32::from_be_bytes(*b) as i64
}

fn make_format(cam: &Camera, f: &camera::CamFormat) -> u64 {
    let obj = send(cls("AVCaptureDeviceFormat"), "new", &[]);
    let desc = {
        let mut d: CFTypeRef = std::ptr::null();
        let codec = pix_to_cv(f.pix);
        unsafe { format::CMVideoFormatDescriptionCreate(std::ptr::null(), codec, f.w as i32, f.h as i32, std::ptr::null(), &mut d) };
        d as usize
    };
    let range = send(cls("AVFrameRateRange"), "new", &[]);
    *lock(&RANGES.of(range)) = (f.fps_min.max(1.0), f.fps_max.max(f.fps_min.max(1.0)));
    let st = FORMATS.of(obj);
    let mut g = lock(&st);
    g.w = f.w;
    g.h = f.h;
    g.fps_min = f.fps_min;
    g.fps_max = f.fps_max;
    g.pix = f.pix;
    g.desc = desc;
    g.cam = Some(cam.clone());
    g.cam_fmt = Some(f.clone());
    g.range = range;
    obj
}

/// CVPixelFormatType for the pictures a camera format delivers (before any conversion).
pub fn pix_to_cv(p: i32) -> u32 {
    use crate::frameworks::audio::ff::pix;
    match p {
        pix::NV12 => fcc(b"420v"),
        pix::YUV420P | pix::YUVJ420P => fcc(b"y420"),
        pix::YUYV422 | pix::YUVJ422P => fcc(b"yuvs"),
        pix::UYVY422 => fcc(b"2vuy"),
        pix::BGRA | pix::BGR0 => fcc(b"BGRA"),
        _ => fcc(b"BGRA"),
    }
}

unsafe extern "C" fn d_formats(this: u64, _s: u64) -> u64 {
    let Some(st) = DEVICES.peek(this) else { return ns_array(&[]) };
    let mut g = lock(&st);
    if g.formats.is_empty() {
        let kind = g.kind.clone();
        if let Some(DevKind::Camera(cam)) = kind {
            // refresh from the current camera list: PipeWire publishes formats shortly after the node appears
            let cam = camera::list().into_iter().find(|c| c.uid == cam.uid).unwrap_or(cam);
            g.formats = cam.formats.iter().map(|f| retain(make_format(&cam, f))).collect();
        }
    }
    ns_array(&g.formats)
}
unsafe extern "C" fn d_active_format(this: u64, s: u64) -> u64 {
    let Some(st) = DEVICES.peek(this) else { return 0 };
    let cur = lock(&st).active_format;
    if cur != 0 {
        return cur;
    }
    let fmts = array_items(d_formats(this, s));
    // default: the format closest to 1280x720
    let best = fmts.into_iter().min_by_key(|f| {
        let (w, h) = FORMATS.peek(*f).map(|x| { let g = lock(&x); (g.w as i64, g.h as i64) }).unwrap_or((0, 0));
        (w - 1280).abs() + (h - 720).abs()
    });
    if let Some(b) = best {
        lock(&st).active_format = b;
    }
    best.unwrap_or(0)
}
unsafe extern "C" fn d_set_active_format(this: u64, _s: u64, f: u64) {
    if let Some(st) = DEVICES.peek(this) {
        lock(&st).active_format = f;
    }
}
unsafe extern "C" fn d_min_duration(this: u64, s: u64) -> CMTime {
    let d = DEVICES.peek(this).and_then(|st| lock(&st).min_frame_duration);
    match d {
        Some(t) => t,
        None => {
            let af = d_active_format(this, s);
            let fps = FORMATS.peek(af).map(|x| lock(&x).fps_max).unwrap_or(30.0).clamp(1.0, 240.0).min(30.0).max(1.0);
            CMTime::new(1, fps.round() as i32)
        }
    }
}
unsafe extern "C" fn d_set_min_duration(this: u64, _s: u64, t: CMTime) {
    if let Some(st) = DEVICES.peek(this) {
        lock(&st).min_frame_duration = Some(t);
    }
}
unsafe extern "C" fn d_supports_preset(this: u64, s: u64, preset: u64) -> u64 {
    let p = text(preset);
    if media_of(this) != MEDIA_VIDEO {
        return 0;
    }
    let want = preset_size(&p);
    let fmts = array_items(d_formats(this, s));
    match want {
        None => u64::from(p == "AVCaptureSessionPresetInputPriority" || p == "AVCaptureSessionPresetHigh" || p == "AVCaptureSessionPresetMedium" || p == "AVCaptureSessionPresetLow" || p == "AVCaptureSessionPresetPhoto"),
        Some((w, h)) => u64::from(fmts.iter().any(|f| FORMATS.peek(*f).map(|x| { let g = lock(&x); g.w >= w && g.h >= h }).unwrap_or(false))),
    }
}

pub fn preset_size(p: &str) -> Option<(u32, u32)> {
    Some(match p {
        "AVCaptureSessionPreset320x240" => (320, 240),
        "AVCaptureSessionPreset352x288" => (352, 288),
        "AVCaptureSessionPreset640x480" => (640, 480),
        "AVCaptureSessionPreset960x540" => (960, 540),
        "AVCaptureSessionPreset1280x720" | "AVCaptureSessionPresetHigh" => (1280, 720),
        "AVCaptureSessionPreset1920x1080" => (1920, 1080),
        "AVCaptureSessionPreset3840x2160" | "AVCaptureSessionPresetPhoto" => (3840, 2160),
        "AVCaptureSessionPresetMedium" => (640, 480),
        "AVCaptureSessionPresetLow" => (320, 240),
        _ => return None,
    })
}

// ---- format / frame-rate range
unsafe extern "C" fn f_desc(this: u64, _s: u64) -> u64 {
    FORMATS.peek(this).map(|x| lock(&x).desc as u64).unwrap_or(0)
}
unsafe extern "C" fn f_media(_this: u64, _s: u64) -> u64 {
    ns(MEDIA_VIDEO)
}
unsafe extern "C" fn f_ranges(this: u64, _s: u64) -> u64 {
    let r = FORMATS.peek(this).map(|x| lock(&x).range).unwrap_or(0);
    ns_array(&[r])
}
unsafe extern "C" fn fr_min(this: u64, _s: u64) -> f64 {
    RANGES.peek(this).map(|x| lock(&x).0).unwrap_or(0.0)
}
unsafe extern "C" fn fr_max(this: u64, _s: u64) -> f64 {
    RANGES.peek(this).map(|x| lock(&x).1).unwrap_or(0.0)
}
unsafe extern "C" fn fr_min_dur(this: u64, _s: u64) -> CMTime {
    let fps = RANGES.peek(this).map(|x| lock(&x).1).unwrap_or(30.0).max(1.0);
    time::CMTimeMakeWithSeconds(1.0 / fps, 90000)
}
unsafe extern "C" fn fr_max_dur(this: u64, _s: u64) -> CMTime {
    let fps = RANGES.peek(this).map(|x| lock(&x).0).unwrap_or(1.0).max(1.0);
    time::CMTimeMakeWithSeconds(1.0 / fps, 90000)
}

// ---- discovery session
#[derive(Default)]
struct Discovery {
    devices: Vec<u64>,
}
static DISCOVERY: States<Discovery> = States::new();

unsafe extern "C" fn disc_make(c: u64, _s: u64, types: u64, media: u64, _position: i64) -> u64 {
    let want: Vec<String> = array_items(types).into_iter().map(text).collect();
    let m = text(media);
    let obj = send(c, "new", &[]);
    let mut list = media_devices(if m.is_empty() { MEDIA_VIDEO } else { &m });
    list.retain(|o| {
        let t = text(d_type(*o, 0));
        want.is_empty()
            || want.iter().any(|w| {
                *w == t
                    || (w == "AVCaptureDeviceTypeExternalUnknown" && t == "AVCaptureDeviceTypeExternal")
                    || (w == "AVCaptureDeviceTypeBuiltInMicrophone" && t == "AVCaptureDeviceTypeMicrophone")
            })
    });
    lock(&DISCOVERY.of(obj)).devices = list;
    autorelease(obj)
}
unsafe extern "C" fn disc_devices(this: u64, _s: u64) -> u64 {
    ns_array(&DISCOVERY.peek(this).map(|d| lock(&d).devices.clone()).unwrap_or_default())
}

// ---- input
#[derive(Default)]
pub struct InputState {
    pub device: u64,
}
pub static INPUTS: States<InputState> = States::new();

unsafe extern "C" fn input_make(c: u64, _s: u64, dev: u64, err: u64) -> u64 {
    let obj = send(c, "alloc", &[]);
    autorelease(send(obj, "initWithDevice:error:", &[dev, err]))
}
unsafe extern "C" fn input_init(this: u64, _s: u64, dev: u64, err: u64) -> u64 {
    let media = media_of(dev);
    let Some(kind) = privacy_kind(media) else {
        set_error(err, "AVFoundationErrorDomain", ERR_DEVICE_NOT_CONNECTED, "The device is not available.");
        return 0;
    };
    // the first use asks the user (Obuntu's privacy form); a "no" is remembered
    let allowed = match privacy::status(kind) {
        privacy::AUTHORIZED => true,
        privacy::DENIED => false,
        _ => privacy::request(kind),
    };
    if !allowed {
        set_error(err, "AVFoundationErrorDomain", ERR_NOT_AUTHORIZED, "Access to the device was not allowed.");
        return 0;
    }
    retain(dev);
    lock(&INPUTS.of(this)).device = dev;
    this
}
unsafe extern "C" fn input_device(this: u64, _s: u64) -> u64 {
    INPUTS.peek(this).map(|s| lock(&s).device).unwrap_or(0)
}

// ---- CoreMediaIO: camera list for apps that enumerate devices the CMIO way

const CMIO_SYSTEM: u32 = 1;
const CMIO_BASE: u32 = 0x2000;

fn cmio_cameras() -> Vec<Camera> {
    camera::list()
}

fn cmio_prop(obj: u32, sel: u32) -> Option<Vec<u8>> {
    let cams = cmio_cameras();
    let u32s = |v: &[u32]| v.iter().flat_map(|x| x.to_ne_bytes()).collect::<Vec<u8>>();
    let cfstr = |s: &str| (cf::string::from_str(s) as u64).to_ne_bytes().to_vec();
    if obj == CMIO_SYSTEM {
        return match &sel.to_be_bytes() {
            b"dev#" => Some(u32s(&(0..cams.len() as u32).map(|i| CMIO_BASE + i).collect::<Vec<_>>())),
            b"clas" => Some(u32s(&[u32::from_be_bytes(*b"asys")])),
            _ => None,
        };
    }
    let cam = cams.get(obj.checked_sub(CMIO_BASE)? as usize)?;
    match &sel.to_be_bytes() {
        b"uid " => Some(cfstr(&cam.uid)),
        b"lnam" => Some(cfstr(&cam.name)),
        b"muid" => Some(cfstr(&cam.model)),
        b"lmak" => Some(cfstr("Obuntu")),
        b"tran" => Some(u32s(&[if matches!(cam.source, camera::Source::V4l2 { .. } | camera::Source::Test) { u32::from_be_bytes(*b"usb ") } else { u32::from_be_bytes(*b"bltn") }])),
        b"livn" => Some(u32s(&[1])),
        b"gone" => Some(u32s(&[0])),
        b"clas" => Some(u32s(&[u32::from_be_bytes(*b"adev")])),
        _ => None,
    }
}

#[repr(C)]
pub struct CmioAddr {
    pub selector: u32,
    pub scope: u32,
    pub element: u32,
}

pub unsafe extern "C" fn CMIOObjectGetPropertyData(obj: u32, a: *const CmioAddr, _qsize: u32, _qual: *const u8, size: u32, used: *mut u32, data: *mut u8) -> i32 {
    if a.is_null() || data.is_null() {
        return -1;
    }
    let Some(v) = cmio_prop(obj, (*a).selector) else { return u32::from_be_bytes(*b"who?") as i32 };
    if (size as usize) < v.len() {
        return u32::from_be_bytes(*b"!siz") as i32;
    }
    std::ptr::copy_nonoverlapping(v.as_ptr(), data, v.len());
    if !used.is_null() {
        *used = v.len() as u32;
    }
    0
}
pub unsafe extern "C" fn CMIOObjectGetPropertyDataSize(obj: u32, a: *const CmioAddr, _qsize: u32, _qual: *const u8, out: *mut u32) -> i32 {
    if a.is_null() || out.is_null() {
        return -1;
    }
    match cmio_prop(obj, (*a).selector) {
        Some(v) => {
            *out = v.len() as u32;
            0
        }
        None => u32::from_be_bytes(*b"who?") as i32,
    }
}
pub unsafe extern "C" fn CMIOObjectHasProperty(obj: u32, a: *const CmioAddr) -> u8 {
    u8::from(!a.is_null() && cmio_prop(obj, (*a).selector).is_some())
}
pub unsafe extern "C" fn CMIOObjectIsPropertySettable(obj: u32, a: *const CmioAddr, settable: *mut u8) -> i32 {
    if a.is_null() || settable.is_null() {
        return -1;
    }
    if cmio_prop(obj, (*a).selector).is_none() {
        return u32::from_be_bytes(*b"who?") as i32;
    }
    *settable = 0;
    0
}
pub unsafe extern "C" fn CMIOObjectSetPropertyData(obj: u32, a: *const CmioAddr, _qsize: u32, _qual: *const u8, _size: u32, _data: *const u8) -> i32 {
    if a.is_null() {
        return -1;
    }
    if cmio_prop(obj, (*a).selector).is_none() {
        return u32::from_be_bytes(*b"who?") as i32;
    }
    u32::from_be_bytes(*b"nope") as i32
}
pub unsafe extern "C" fn CMIOObjectShow(obj: u32) {
    if let Some(v) = cmio_prop(obj, u32::from_be_bytes(*b"lnam")) {
        if v.len() == 8 {
            let cf_s = u64::from_ne_bytes([v[0], v[1], v[2], v[3], v[4], v[5], v[6], v[7]]) as CFTypeRef;
            let name = cf::string::to_string(cf_s).unwrap_or_default();
            cf::release(cf_s);
            eprintln!("CMIOObject({obj:#x}): {name}");
            return;
        }
    }
    eprintln!("CMIOObject({obj:#x})");
}

struct CmioListener {
    obj: u32,
    sel: u32,
    scope: u32,
    elem: u32,
    func: u64,
    client: u64,
    queue: u64,
    block: u64,
}
static CMIO_LISTENERS: Mutex<Vec<CmioListener>> = Mutex::new(Vec::new());
static KNOWN_UIDS: Mutex<Option<Vec<(String, u64)>>> = Mutex::new(None);

fn fire_cmio_system_devices() {
    let addr = CmioAddr { selector: u32::from_be_bytes(*b"dev#"), scope: u32::from_be_bytes(*b"glob"), element: 0 };
    let wild = u32::from_be_bytes(*b"****");
    let list: Vec<(u64, u64, u64, u64)> = lock(&CMIO_LISTENERS)
        .iter()
        .filter(|l| l.obj == CMIO_SYSTEM && (l.sel == addr.selector || l.sel == wild))
        .map(|l| (l.func, l.client, l.queue, l.block))
        .collect();
    for (func, client, queue, block) in list {
        if func != 0 {
            let f: extern "C" fn(u32, u32, *const CmioAddr, u64) -> i32 = unsafe { std::mem::transmute(func) };
            f(CMIO_SYSTEM, 1, &addr, client);
        } else if block != 0 {
            run_on(queue, move || {
                let a = CmioAddr { selector: u32::from_be_bytes(*b"dev#"), scope: u32::from_be_bytes(*b"glob"), element: 0 };
                let fp = unsafe { ((block as *const u8).add(16) as *const u64).read_unaligned() };
                if fp != 0 {
                    let fp = crate::rosetta::bridge::ensure_host_callable(fp);
                    let f: extern "C" fn(u64, u32, *const CmioAddr) = unsafe { std::mem::transmute(fp) };
                    f(block, 1, &a);
                }
            });
        }
    }
}

fn on_pw_devices(c: crate::frameworks::audio::pw::Change) {
    if !matches!(c, crate::frameworks::audio::pw::Change::Devices) {
        return;
    }
    crate::frameworks::tsd::ensure();
    let current: Vec<(String, u64)> = video_devices()
        .into_iter()
        .chain(audio_devices())
        .filter_map(|o| DEVICES.peek(o).map(|s| (lock(&s).uid.clone(), o)))
        .collect();
    let (added, removed) = {
        let mut g = lock(&KNOWN_UIDS);
        let Some(prev) = g.as_mut() else {
            *g = Some(current);
            return;
        };
        let added: Vec<u64> = current.iter().filter(|(u, _)| !prev.iter().any(|(pu, _)| pu == u)).map(|(_, o)| *o).collect();
        let removed: Vec<u64> = prev.iter().filter(|(pu, _)| !current.iter().any(|(u, _)| u == pu)).map(|(_, o)| *o).collect();
        *prev = current;
        (added, removed)
    };
    for o in &added {
        post_notification("AVCaptureDeviceWasConnectedNotification", *o, 0);
    }
    for o in &removed {
        post_notification("AVCaptureDeviceWasDisconnectedNotification", *o, 0);
    }
    if !added.is_empty() || !removed.is_empty() {
        fire_cmio_system_devices();
    }
}

pub fn init_hotplug_hooks() {
    crate::frameworks::audio::pw::set_change_hook(on_pw_devices);
}

pub unsafe extern "C" fn CMIOObjectAddPropertyListener(obj: u32, a: *const CmioAddr, func: u64, client: u64) -> i32 {
    if a.is_null() || func == 0 {
        return -1;
    }
    init_hotplug_hooks();
    let a = &*a;
    lock(&CMIO_LISTENERS).push(CmioListener { obj, sel: a.selector, scope: a.scope, elem: a.element, func, client, queue: 0, block: 0 });
    0
}
pub unsafe extern "C" fn CMIOObjectRemovePropertyListener(obj: u32, a: *const CmioAddr, func: u64, client: u64) -> i32 {
    if a.is_null() {
        return -1;
    }
    let a = &*a;
    lock(&CMIO_LISTENERS).retain(|l| !(l.obj == obj && l.sel == a.selector && l.func == func && l.client == client));
    0
}
pub unsafe extern "C" fn CMIOObjectAddPropertyListenerBlock(obj: u32, a: *const CmioAddr, queue: u64, block: u64) -> i32 {
    if a.is_null() || block == 0 {
        return -1;
    }
    init_hotplug_hooks();
    let a = &*a;
    let b = copy_block(block);
    lock(&CMIO_LISTENERS).push(CmioListener { obj, sel: a.selector, scope: a.scope, elem: a.element, func: 0, client: 0, queue, block: b });
    0
}
pub unsafe extern "C" fn CMIOObjectRemovePropertyListenerBlock(obj: u32, a: *const CmioAddr, _queue: u64, block: u64) -> i32 {
    if a.is_null() {
        return -1;
    }
    let a = &*a;
    lock(&CMIO_LISTENERS).retain(|l| !(l.obj == obj && l.sel == a.selector && l.func == 0 && (l.block == block || l.block != 0)));
    0
}

pub fn register() {
    define(
        "AVCaptureDevice",
        "NSObject",
        &[
            ("devicesWithMediaType:", devices_with_media_type as Imp, "@@:@", true),
            ("defaultDeviceWithMediaType:", default_device_media as Imp, "@@:@", true),
            ("defaultDeviceWithDeviceType:mediaType:position:", default_device_type as Imp, "@@:@@q", true),
            ("deviceWithUniqueID:", device_with_id as Imp, "@@:@", true),
            ("authorizationStatusForMediaType:", auth_status as Imp, "q@:@", true),
            ("requestAccessForMediaType:completionHandler:", request_access as Imp, "v@:@@?", true),
            ("uniqueID", d_unique_id as Imp, "@@:", false),
            ("localizedName", d_name as Imp, "@@:", false),
            ("modelID", d_model as Imp, "@@:", false),
            ("manufacturer", d_manufacturer as Imp, "@@:", false),
            ("position", d_position as Imp, "q@:", false),
            ("deviceType", d_type as Imp, "@@:", false),
            ("isConnected", d_connected as Imp, "B@:", false),
            ("hasMediaType:", d_has_media as Imp, "B@:@", false),
            ("lockForConfiguration:", d_lock as Imp, "B@:^@", false),
            ("unlockForConfiguration", d_unlock as Imp, "v@:", false),
            ("isInUseByAnotherApplication", d_in_use_elsewhere as Imp, "B@:", false),
            ("isSuspended", d_suspended as Imp, "B@:", false),
            ("transportType", d_transport as Imp, "i@:", false),
            ("formats", d_formats as Imp, "@@:", false),
            ("activeFormat", d_active_format as Imp, "@@:", false),
            ("setActiveFormat:", d_set_active_format as Imp, "v@:@", false),
            ("activeVideoMinFrameDuration", d_min_duration as Imp, "{CMTime=qiIq}@:", false),
            ("setActiveVideoMinFrameDuration:", d_set_min_duration as Imp, "v@:{CMTime=qiIq}", false),
            ("supportsAVCaptureSessionPreset:", d_supports_preset as Imp, "B@:@", false),
        ],
    );
    define(
        "AVCaptureDeviceFormat",
        "NSObject",
        &[("formatDescription", f_desc as Imp, "@@:", false), ("mediaType", f_media as Imp, "@@:", false), ("videoSupportedFrameRateRanges", f_ranges as Imp, "@@:", false)],
    );
    define(
        "AVFrameRateRange",
        "NSObject",
        &[
            ("minFrameRate", fr_min as Imp, "d@:", false),
            ("maxFrameRate", fr_max as Imp, "d@:", false),
            ("minFrameDuration", fr_min_dur as Imp, "{CMTime=qiIq}@:", false),
            ("maxFrameDuration", fr_max_dur as Imp, "{CMTime=qiIq}@:", false),
        ],
    );
    define("AVCaptureDeviceDiscoverySession", "NSObject", &[("discoverySessionWithDeviceTypes:mediaType:position:", disc_make as Imp, "@@:@@q", true), ("devices", disc_devices as Imp, "@@:", false)]);
    define(
        "AVCaptureInput",
        "NSObject",
        &[],
    );
    define(
        "AVCaptureDeviceInput",
        "AVCaptureInput",
        &[("deviceInputWithDevice:error:", input_make as Imp, "@@:@^@", true), ("initWithDevice:error:", input_init as Imp, "@@:@^@", false), ("device", input_device as Imp, "@@:", false)],
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn camera_and_microphone_devices_are_listed_with_a_privacy_gate() {
        crate::frameworks::foundation::ensure();
        register();
        backend::force_null();
        backend::null_device("Test microphone", false);
        let dir = std::env::var("TMPDIR").unwrap_or_else(|_| "/tmp".into());
        std::env::set_var("OBUNTU_MAC_PRIVACY_FILE", format!("{dir}/obuntu-dev-priv-{}", std::process::id()));
        let media_a = ns("soun");
        let mics = array_items(send(cls("AVCaptureDevice"), "devicesWithMediaType:", &[media_a]));
        assert!(!mics.is_empty());
        let first = mics[0];
        assert_eq!(text(send(first, "localizedName", &[])).is_empty(), false);
        assert_eq!(text(send(first, "deviceType", &[])), "AVCaptureDeviceTypeMicrophone");
        assert_eq!(send(first, "hasMediaType:", &[ns("soun")]) & 1, 1);
        // not decided yet
        assert_eq!(send(cls("AVCaptureDevice"), "authorizationStatusForMediaType:", &[ns("soun")]) as i64, privacy::NOT_DETERMINED);
        // a "no" fails input creation with the not-authorised error
        std::env::set_var("OBUNTU_MAC_PRIVACY_ANSWER", "deny");
        let mut err: u64 = 0;
        let inp = send(cls("AVCaptureDeviceInput"), "deviceInputWithDevice:error:", &[first, &mut err as *mut u64 as u64]);
        assert_eq!(inp, 0);
        assert_ne!(err, 0);
        assert_eq!(send(err, "code", &[]) as i64, ERR_NOT_AUTHORIZED);
        assert_eq!(send(cls("AVCaptureDevice"), "authorizationStatusForMediaType:", &[ns("soun")]) as i64, privacy::DENIED);
        std::env::remove_var("OBUNTU_MAC_PRIVACY_ANSWER");
        // camera list is whatever this machine has; each device has a name and formats with ranges
        let cams = array_items(send(cls("AVCaptureDevice"), "devicesWithMediaType:", &[ns("vide")]));
        eprintln!("{} camera(s) visible to AVCaptureDevice", cams.len());
        for c in cams {
            assert!(!text(send(c, "localizedName", &[])).is_empty());
            let fmts = array_items(send(c, "formats", &[]));
            for f in fmts.iter().take(3) {
                let ranges = array_items(send(*f, "videoSupportedFrameRateRanges", &[]));
                assert_eq!(ranges.len(), 1);
            }
        }
        std::env::remove_var("OBUNTU_MAC_PRIVACY_FILE");
    }
}
