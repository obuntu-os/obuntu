//! ScreenCaptureKit (`SCShareableContent`, `SCDisplay`, `SCWindow`, `SCRunningApplication`,
//! `SCContentFilter`, `SCStreamConfiguration`, `SCStream`, `SCScreenshotManager`,
//! `SCContentSharingPicker*`) and `CGDisplayStream*` backed by `org.freedesktop.portal.ScreenCast`
//! (Obuntu's `/usr/local/bin/obuntu-share-picker`) + PipeWire video stream delivering
//! IOSurface-backed `CVPixelBuffer`s.
//!
//! Extension CF type slots used: 201 (`CGDisplayStream`), 202 (`CGDisplayStreamUpdate`).

#![allow(non_snake_case, dead_code, clippy::missing_safety_doc)]

pub mod portal;

use crate::frameworks::audio::backend::{self, host_time_ns, OpenSpec, StreamIo};
use crate::frameworks::audio::ff::pix;
use crate::frameworks::audio::types::Asbd;
use crate::frameworks::avfoundation::util::{self, Imp, States};
use crate::frameworks::corefoundation::{self, cf::{self, bridge, CFTypeRef}};
use crate::frameworks::coregraphics::cg::{
    display,
    geom::{CGPoint, CGRect, CGSize, CG_RECT_ZERO},
    image,
};
use crate::frameworks::coremedia::{
    block,
    cv,
    format,
    obj::{self, lock},
    sample::{self, Timing},
    time::{self, CMTime},
};
use crate::frameworks::objc;
use crate::frameworks::videotoolbox::{
    codec::{self, Frame, Scaler},
    session::{ff_for_cv, frame_to_pixel_buffer},
};
use std::collections::VecDeque;
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

extern "C" {
    fn getpid() -> i32;
}

const ERR_DOMAIN: &str = "com.apple.ScreenCaptureKit.SCStreamErrorDomain";
const SC_ERR_ATTEMPT_TO_START: i64 = -3807;
const SC_ERR_ATTEMPT_TO_STOP: i64 = -3808;
const SC_ERR_INTERNAL: i64 = -3815;
const SC_ERR_INVALID_PARAMETER: i64 = -3816;

// SCStreamOutputType
const OUTPUT_SCREEN: i64 = 0;
const OUTPUT_AUDIO: i64 = 1;
const OUTPUT_MIC: i64 = 2;

// CGDisplayStreamFrameStatus
pub const FRAME_STATUS_COMPLETE: i32 = 0;
pub const FRAME_STATUS_IDLE: i32 = 1;
pub const FRAME_STATUS_BLANK: i32 = 2;
pub const FRAME_STATUS_STOPPED: i32 = 3;

static READY: OnceLock<()> = OnceLock::new();

pub fn ensure() {
    READY.get_or_init(|| {
        crate::frameworks::foundation::ensure();
        register_classes();
    });
}

fn fp(f: *const ()) -> u64 {
    f as u64
}

fn def_class(name: &str, sup: &str, methods: &[(bool, &str, Imp, &str)]) -> u64 {
    let sc = if sup.is_empty() || sup == "NSObject" { 0 } else { objc::class_by_name(sup) };
    let c = objc::define_class(name, sc, 0);
    for (meta, sel, imp, ty) in methods {
        objc::add_method(c, sel, *imp as u64, ty, *meta);
    }
    c
}

fn str_cell(text: &'static str) -> u64 {
    static CELLS: OnceLock<Mutex<Vec<(&'static str, u64)>>> = OnceLock::new();
    let mut g = lock(CELLS.get_or_init(|| Mutex::new(Vec::new())));
    if let Some((_, a)) = g.iter().find(|(t, _)| *t == text) {
        return *a;
    }
    let cell: &'static AtomicU64 = Box::leak(Box::new(AtomicU64::new(bridge::str_immortal(text) as u64)));
    let a = cell as *const AtomicU64 as u64;
    g.push((text, a));
    a
}

pub fn resolve(name: &str) -> Option<u64> {
    ensure();
    let n = name.strip_prefix('_').unwrap_or(name);
    Some(match n {
        "CGDisplayStreamGetTypeID" => fp(CGDisplayStreamGetTypeID as *const ()),
        "CGDisplayStreamUpdateGetTypeID" => fp(CGDisplayStreamUpdateGetTypeID as *const ()),
        "CGDisplayStreamCreate" => fp(CGDisplayStreamCreate as *const ()),
        "CGDisplayStreamCreateWithDispatchQueue" => fp(CGDisplayStreamCreateWithDispatchQueue as *const ()),
        "CGDisplayStreamStart" => fp(CGDisplayStreamStart as *const ()),
        "CGDisplayStreamStop" => fp(CGDisplayStreamStop as *const ()),
        "CGDisplayStreamGetRunLoopSource" => fp(CGDisplayStreamGetRunLoopSource as *const ()),
        "CGDisplayStreamUpdateGetRects" => fp(CGDisplayStreamUpdateGetRects as *const ()),
        "CGDisplayStreamUpdateCreateMergedUpdate" => fp(CGDisplayStreamUpdateCreateMergedUpdate as *const ()),
        "CGDisplayStreamUpdateGetMovedRectsDelta" => fp(CGDisplayStreamUpdateGetMovedRectsDelta as *const ()),
        "CGDisplayStreamUpdateGetDropCount" => fp(CGDisplayStreamUpdateGetDropCount as *const ()),
        _ => return constant(n),
    })
}

fn constant(n: &str) -> Option<u64> {
    let text = match n {
        "SCStreamErrorDomain" => ERR_DOMAIN,
        "SCStreamFrameInfoStatus" => "SCStreamFrameInfoStatus",
        "SCStreamFrameInfoDisplayTime" => "SCStreamFrameInfoDisplayTime",
        "SCStreamFrameInfoScaleFactor" => "SCStreamFrameInfoScaleFactor",
        "SCStreamFrameInfoContentScale" => "SCStreamFrameInfoContentScale",
        "SCStreamFrameInfoContentRect" => "SCStreamFrameInfoContentRect",
        "SCStreamFrameInfoDirtyRects" => "SCStreamFrameInfoDirtyRects",
        "SCStreamFrameInfoScreenRect" => "SCStreamFrameInfoScreenRect",
        "SCStreamFrameInfoBoundingRect" => "SCStreamFrameInfoBoundingRect",
        "SCStreamFrameInfoPresenterOverlayContentRect" => "SCStreamFrameInfoPresenterOverlayContentRect",
        "kCGDisplayStreamSourceRect" => "CGDisplayStreamSourceRect",
        "kCGDisplayStreamDestinationRect" => "CGDisplayStreamDestinationRect",
        "kCGDisplayStreamPreserveAspectRatio" => "CGDisplayStreamPreserveAspectRatio",
        "kCGDisplayStreamColorSpace" => "CGDisplayStreamColorSpace",
        "kCGDisplayStreamMinimumFrameTime" => "CGDisplayStreamMinimumFrameTime",
        "kCGDisplayStreamShowCursor" => "CGDisplayStreamShowCursor",
        "kCGDisplayStreamQueueDepth" => "CGDisplayStreamQueueDepth",
        "kCGDisplayStreamYCbCrMatrix" => "CGDisplayStreamYCbCrMatrix",
        "kCGDisplayStreamYCbCrMatrix_ITU_R_709_2" => "ITU_R_709_2",
        "kCGDisplayStreamYCbCrMatrix_ITU_R_601_4" => "ITU_R_601_4",
        "kCGDisplayStreamYCbCrMatrix_SMPTE_240M_1995" => "SMPTE_240M_1995",
        _ => return None,
    };
    Some(str_cell(text))
}

// ------------------------------------------------------------------ Frame scaling & SampleBuffer helpers

fn crop_bgra_or_scale(
    src: &Frame,
    source_rect: Option<CGRect>,
    out_w: usize,
    out_h: usize,
    dst_fmt: u32,
    scaler: &mut Scaler,
) -> CFTypeRef {
    let out_w = out_w.clamp(2, 8192);
    let out_h = out_h.clamp(2, 8192);
    let dst_fmt = if ff_for_cv(dst_fmt).is_some() { dst_fmt } else { cv::PF_BGRA };

    // Optional sourceRect crop in source pixel coordinates.
    let cropped: Option<Frame> = source_rect.and_then(|r| {
        if r.size.width <= 1.0 || r.size.height <= 1.0 || src.fmt != pix::BGRA {
            return None;
        }
        let sx = (r.origin.x.max(0.0) as usize).min(src.w.saturating_sub(2));
        let sy = (r.origin.y.max(0.0) as usize).min(src.h.saturating_sub(2));
        let sw = ((r.size.width as usize).max(2)).min(src.w - sx);
        let sh = ((r.size.height as usize).max(2)).min(src.h - sy);
        if sx == 0 && sy == 0 && sw == src.w && sh == src.h {
            return None;
        }
        let s_stride = src.strides[0];
        let d_stride = sw * 4;
        let mut buf = vec![0u8; d_stride * sh];
        for y in 0..sh {
            let s_off = (sy + y) * s_stride + sx * 4;
            let e_off = (s_off + d_stride).min(src.planes[0].len());
            if e_off > s_off {
                buf[y * d_stride..y * d_stride + (e_off - s_off)].copy_from_slice(&src.planes[0][s_off..e_off]);
            }
        }
        Some(Frame {
            tag: src.tag,
            w: sw,
            h: sh,
            fmt: pix::BGRA,
            planes: vec![buf],
            strides: vec![d_stride],
            key: true,
        })
    });
    let f = cropped.as_ref().unwrap_or(src);

    if f.w == out_w && f.h == out_h {
        if f.fmt == pix::BGRA && dst_fmt == cv::PF_BGRA {
            return cv::create_bgra(out_w, out_h, &f.planes[0], f.strides[0]);
        }
        return frame_to_pixel_buffer(f, dst_fmt, scaler);
    }

    let (dff, full) = ff_for_cv(dst_fmt).unwrap_or((pix::BGRA, true));
    let dims = codec::plane_dims(dff, out_w, out_h);
    if dims.is_empty() {
        return std::ptr::null();
    }
    let src_ptrs: Vec<(*const u8, usize)> = f.planes.iter().zip(f.strides.iter()).map(|(p, s)| (p.as_ptr(), *s)).collect();
    let mut bufs: Vec<Vec<u8>> = dims.iter().map(|(pw, ph, bps)| vec![0u8; pw * bps * ph]).collect();
    let dst_ptrs: Vec<(*mut u8, usize)> = bufs
        .iter_mut()
        .zip(dims.iter())
        .map(|(b, (pw, _, bps))| (b.as_mut_ptr(), pw * bps))
        .collect();
    if !scaler.convert(&src_ptrs, f.fmt, f.w, f.h, &dst_ptrs, dff, out_w, out_h, full) {
        return std::ptr::null();
    }
    let scaled = Frame {
        tag: f.tag,
        w: out_w,
        h: out_h,
        fmt: dff,
        strides: dims.iter().map(|(pw, _, bps)| pw * bps).collect(),
        planes: bufs,
        key: true,
    };
    if dff == pix::BGRA && dst_fmt == cv::PF_BGRA {
        cv::create_bgra(out_w, out_h, &scaled.planes[0], scaled.strides[0])
    } else {
        frame_to_pixel_buffer(&scaled, dst_fmt, scaler)
    }
}

unsafe fn pixel_buffer_to_sample_buffer(
    pb: CFTypeRef,
    pts: CMTime,
    dur: CMTime,
    content_rect: CGRect,
    scale: f64,
) -> CFTypeRef {
    if pb.is_null() {
        return std::ptr::null();
    }
    let mut vfmt: CFTypeRef = std::ptr::null();
    if format::CMVideoFormatDescriptionCreateForImageBuffer(std::ptr::null(), pb, &mut vfmt) != 0 || vfmt.is_null() {
        return std::ptr::null();
    }
    let timing = Timing { duration: dur, pts, dts: time::INVALID };
    let mut sb: CFTypeRef = std::ptr::null();
    let rc = sample::CMSampleBufferCreateReadyWithImageBuffer(std::ptr::null(), pb, vfmt, &timing, &mut sb);
    cf::release(vfmt);
    if rc != 0 || sb.is_null() {
        return std::ptr::null();
    }

    // Populate SCStreamFrameInfo* dictionary on sample attachments[0].
    let arr = sample::CMSampleBufferGetSampleAttachmentsArray(sb, 1);
    if !arr.is_null() && bridge::arr_count(arr) > 0 {
        let dict = bridge::arr_get(arr, 0);
        if !dict.is_null() {
            let set_kv = |k: &str, v: CFTypeRef| {
                let ks = bridge::str_new(k, false);
                bridge::dict_set(dict, ks, v);
                cf::release(ks);
            };
            let v_status = bridge::num_i64(0); // SCFrameStatusComplete
            let v_time = bridge::num_i64(host_time_ns() as i64);
            let v_scale = bridge::num_f64(scale.max(1.0));
            let rdict = display::rect_dict(content_rect);
            let dirty = bridge::arr_new(&[rdict], false);

            set_kv("SCStreamFrameInfoStatus", v_status);
            set_kv("SCStreamFrameInfoDisplayTime", v_time);
            set_kv("SCStreamFrameInfoScaleFactor", v_scale);
            set_kv("SCStreamFrameInfoContentScale", v_scale);
            set_kv("SCStreamFrameInfoContentRect", rdict);
            set_kv("SCStreamFrameInfoBoundingRect", rdict);
            set_kv("SCStreamFrameInfoScreenRect", rdict);
            set_kv("SCStreamFrameInfoDirtyRects", dirty);

            for o in [v_status, v_time, v_scale, rdict, dirty] {
                cf::release(o);
            }
        }
    }
    sb
}

unsafe fn audio_pcm_to_sample_buffer(interleaved: &[f32], frames: u32, rate: u32, channels: u32, pts_frames: u64) -> CFTypeRef {
    if frames == 0 || channels == 0 {
        return std::ptr::null();
    }
    let asbd = Asbd::pcm_f32(rate as f64, channels, true);
    let mut afmt: CFTypeRef = std::ptr::null();
    if format::CMAudioFormatDescriptionCreate(
        std::ptr::null(),
        &asbd,
        0,
        std::ptr::null(),
        0,
        std::ptr::null(),
        std::ptr::null(),
        &mut afmt,
    ) != 0
        || afmt.is_null()
    {
        return std::ptr::null();
    }
    let byte_len = interleaved.len() * 4;
    let bb = block::from_bytes(std::slice::from_raw_parts(interleaved.as_ptr() as *const u8, byte_len));
    let timing = Timing {
        duration: time::CMTimeMake(frames as i64, rate as i32),
        pts: time::CMTimeMake(pts_frames as i64, rate as i32),
        dts: time::INVALID,
    };
    let frame_size = (channels * 4) as usize;
    let mut sb: CFTypeRef = std::ptr::null();
    let rc = sample::CMSampleBufferCreateReady(
        std::ptr::null(),
        bb,
        afmt,
        frames as i64,
        1,
        &timing,
        1,
        &frame_size,
        &mut sb,
    );
    cf::release(bb);
    cf::release(afmt);
    if rc == 0 { sb } else { std::ptr::null() }
}

// ------------------------------------------------------------------ Objective-C classes

#[derive(Clone)]
struct DisplayState {
    id: u32,
    width: i64,
    height: i64,
    frame: CGRect,
    scale: f64,
}
impl Default for DisplayState {
    fn default() -> Self {
        Self { id: 1, width: 1920, height: 1080, frame: CG_RECT_ZERO, scale: 1.0 }
    }
}
static DISPLAYS: States<DisplayState> = States::new();

#[derive(Clone, Default)]
struct AppState {
    bundle_id: String,
    name: String,
    pid: i32,
}
static APPS: States<AppState> = States::new();

#[derive(Clone)]
struct WinState {
    id: u32,
    frame: CGRect,
    title: String,
    app: u64,
    onscreen: bool,
    active: bool,
    layer: i64,
}
impl Default for WinState {
    fn default() -> Self {
        Self { id: 0, frame: CG_RECT_ZERO, title: String::new(), app: 0, onscreen: true, active: true, layer: 0 }
    }
}
static WINDOWS: States<WinState> = States::new();

#[derive(Default)]
struct ContentState {
    displays: Vec<u64>,
    windows: Vec<u64>,
    apps: Vec<u64>,
}
static CONTENTS: States<ContentState> = States::new();

#[derive(Clone)]
struct FilterState {
    style: i64, // 1 = Display, 2 = Window
    display_id: u32,
    window_id: u32,
    rect: CGRect,
    scale: f32,
    include_menu_bar: bool,
}
impl Default for FilterState {
    fn default() -> Self {
        Self {
            style: 1,
            display_id: 1,
            window_id: 0,
            rect: CGRect { origin: CGPoint { x: 0.0, y: 0.0 }, size: CGSize { width: 1920.0, height: 1080.0 } },
            scale: 1.0,
            include_menu_bar: true,
        }
    }
}
static FILTERS: States<FilterState> = States::new();

#[derive(Clone)]
struct ConfigState {
    width: usize,
    height: usize,
    min_frame_interval: CMTime,
    pixel_format: u32,
    scales_to_fit: bool,
    preserves_aspect: bool,
    shows_cursor: bool,
    bg_color: u64,
    source_rect: CGRect,
    dest_rect: CGRect,
    queue_depth: i64,
    color_space: u64,
    color_matrix: u64,
    captures_audio: bool,
    sample_rate: i64,
    channel_count: i64,
    excludes_own_audio: bool,
    capture_mic: bool,
    mic_device_id: String,
}
impl Default for ConfigState {
    fn default() -> Self {
        Self {
            width: 1920,
            height: 1080,
            min_frame_interval: time::CMTimeMake(1, 60),
            pixel_format: cv::PF_BGRA,
            scales_to_fit: true,
            preserves_aspect: true,
            shows_cursor: true,
            bg_color: 0,
            source_rect: CG_RECT_ZERO,
            dest_rect: CG_RECT_ZERO,
            queue_depth: 3,
            color_space: 0,
            color_matrix: 0,
            captures_audio: false,
            sample_rate: 48000,
            channel_count: 2,
            excludes_own_audio: false,
            capture_mic: false,
            mic_device_id: String::new(),
        }
    }
}
static CONFIGS: States<ConfigState> = States::new();

#[derive(Clone)]
struct OutputSlot {
    target: u64,
    ty: i64,
    queue: u64,
}

#[derive(Default)]
struct StreamState {
    filter: u64,
    config: u64,
    delegate: u64,
    outputs: Vec<OutputSlot>,
    running: bool,
    video_cap: Option<portal::VideoCapture>,
    audio_stream: Option<backend::Stream>,
    mic_stream: Option<backend::Stream>,
}
unsafe impl Send for StreamState {}
static STREAMS: States<StreamState> = States::new();

#[derive(Default)]
struct PickerCfgState {
    modes: u64,
    excluded_win_ids: u64,
    excluded_bundles: u64,
    allows_changing: bool,
}
static PICKER_CFGS: States<PickerCfgState> = States::new();

#[derive(Default)]
struct PickerState {
    active: bool,
    default_cfg: u64,
    max_streams: i64,
    observers: Vec<u64>,
}
static PICKER: Mutex<PickerState> = Mutex::new(PickerState {
    active: false,
    default_cfg: 0,
    max_streams: 8,
    observers: Vec::new(),
});

// ---- SCDisplay

fn make_sc_display(id: u32) -> u64 {
    let o = util::send(util::cls("SCDisplay"), "new", &[]);
    let pw = unsafe { display::CGDisplayPixelsWide(id) }.max(640) as i64;
    let ph = unsafe { display::CGDisplayPixelsHigh(id) }.max(480) as i64;
    let mut bounds = unsafe { display::CGDisplayBounds(id) };
    if bounds.size.width <= 0.0 || bounds.size.height <= 0.0 {
        bounds = CGRect {
            origin: CGPoint { x: 0.0, y: 0.0 },
            size: CGSize { width: pw as f64, height: ph as f64 },
        };
    }
    let scale = (pw as f64 / bounds.size.width.max(1.0)).max(1.0);
    *lock(&DISPLAYS.of(o)) = DisplayState { id, width: pw, height: ph, frame: bounds, scale };
    o
}

extern "C" fn disp_id(this: u64, _s: u64) -> u32 {
    lock(&DISPLAYS.of(this)).id
}
extern "C" fn disp_w(this: u64, _s: u64) -> i64 {
    lock(&DISPLAYS.of(this)).width
}
extern "C" fn disp_h(this: u64, _s: u64) -> i64 {
    lock(&DISPLAYS.of(this)).height
}
extern "C" fn disp_frame(this: u64, _s: u64) -> CGRect {
    lock(&DISPLAYS.of(this)).frame
}

// ---- SCRunningApplication

fn make_current_app() -> u64 {
    let o = util::send(util::cls("SCRunningApplication"), "new", &[]);
    let main_bundle = util::send(util::cls("NSBundle"), "mainBundle", &[]);
    let bid = util::text(util::send(main_bundle, "bundleIdentifier", &[]));
    let bid = if bid.is_empty() { "org.obuntu.mac.app".to_string() } else { bid };
    let pinfo = util::send(util::cls("NSProcessInfo"), "processInfo", &[]);
    let pname = util::text(util::send(pinfo, "processName", &[]));
    let pname = if pname.is_empty() { "ObuntuApp".to_string() } else { pname };
    let pid = unsafe { getpid() };
    *lock(&APPS.of(o)) = AppState { bundle_id: bid, name: pname, pid };
    o
}

extern "C" fn app_bundle_id(this: u64, _s: u64) -> u64 {
    util::ns(&lock(&APPS.of(this)).bundle_id)
}
extern "C" fn app_name(this: u64, _s: u64) -> u64 {
    util::ns(&lock(&APPS.of(this)).name)
}
extern "C" fn app_pid(this: u64, _s: u64) -> i32 {
    lock(&APPS.of(this)).pid
}

// ---- SCWindow

extern "C" fn win_id(this: u64, _s: u64) -> u32 {
    lock(&WINDOWS.of(this)).id
}
extern "C" fn win_frame(this: u64, _s: u64) -> CGRect {
    lock(&WINDOWS.of(this)).frame
}
extern "C" fn win_title(this: u64, _s: u64) -> u64 {
    util::ns(&lock(&WINDOWS.of(this)).title)
}
extern "C" fn win_app(this: u64, _s: u64) -> u64 {
    lock(&WINDOWS.of(this)).app
}
extern "C" fn win_onscreen(this: u64, _s: u64) -> u8 {
    u8::from(lock(&WINDOWS.of(this)).onscreen)
}
extern "C" fn win_active(this: u64, _s: u64) -> u8 {
    u8::from(lock(&WINDOWS.of(this)).active)
}
extern "C" fn win_layer(this: u64, _s: u64) -> i64 {
    lock(&WINDOWS.of(this)).layer
}
extern "C" fn win_dealloc(this: u64, _s: u64) {
    if let Some(st) = WINDOWS.remove(this) {
        util::release(lock(&st).app);
    }
}

// ---- SCShareableContent & SCShareableContentInfo

fn build_shareable_content(onscreen_only: bool) -> u64 {
    let content = util::send(util::cls("SCShareableContent"), "new", &[]);
    let mut ids = [0u32; 16];
    let mut n_disp = 0u32;
    unsafe { display::CGGetActiveDisplayList(16, ids.as_mut_ptr(), &mut n_disp) };
    let count = (n_disp as usize).min(ids.len());
    let mut disps = Vec::new();
    if count == 0 {
        disps.push(make_sc_display(unsafe { display::CGMainDisplayID() }));
    } else {
        for &id in &ids[..count] {
            disps.push(make_sc_display(id));
        }
    }

    let app = make_current_app();
    let apps = vec![app];

    let mut wins = Vec::new();
    if let Some(f) = coregraphics_sym("CGWindowListCopyWindowInfo") {
        let copy_fn: unsafe extern "C" fn(u32, u32) -> CFTypeRef = unsafe { std::mem::transmute(f) };
        let wlist = unsafe { copy_fn(0, 0) };
        if !wlist.is_null() {
            for wd in bridge::arr_values(wlist) {
                let wid = dict_num_i64(wd, "kCGWindowNumber").unwrap_or(0) as u32;
                let onscreen = dict_bool(wd, "kCGWindowIsOnscreen").unwrap_or(true);
                if onscreen_only && !onscreen {
                    continue;
                }
                let title = dict_str(wd, "kCGWindowName").unwrap_or_default();
                let layer = dict_num_i64(wd, "kCGWindowLayer").unwrap_or(0);
                let bounds_d = util::dict_get(wd as u64, "kCGWindowBounds") as CFTypeRef;
                let frame = display::rect_from_dict(bounds_d).unwrap_or(CGRect {
                    origin: CGPoint { x: 0.0, y: 0.0 },
                    size: CGSize { width: 1280.0, height: 800.0 },
                });
                let wo = util::send(util::cls("SCWindow"), "new", &[]);
                util::retain(app);
                *lock(&WINDOWS.of(wo)) = WinState {
                    id: wid,
                    frame,
                    title,
                    app,
                    onscreen,
                    active: true,
                    layer,
                };
                wins.push(wo);
            }
            cf::release(wlist);
        }
    }

    *lock(&CONTENTS.of(content)) = ContentState { displays: disps, windows: wins, apps };
    content
}

fn coregraphics_sym(name: &str) -> Option<u64> {
    crate::frameworks::coregraphics::resolve(name)
}

fn dict_num_i64(d: CFTypeRef, k: &str) -> Option<i64> {
    let ks = bridge::str_new(k, false);
    let v = bridge::dict_get(d, ks);
    cf::release(ks);
    bridge::num_as_i64(v)
}
fn dict_num_f64(d: CFTypeRef, k: &str) -> Option<f64> {
    let ks = bridge::str_new(k, false);
    let v = bridge::dict_get(d, ks);
    cf::release(ks);
    bridge::num_as_f64(v)
}
fn dict_bool(d: CFTypeRef, k: &str) -> Option<bool> {
    let ks = bridge::str_new(k, false);
    let v = bridge::dict_get(d, ks);
    cf::release(ks);
    if v.is_null() { None } else { Some(bridge::bool_of(v)) }
}
fn dict_str(d: CFTypeRef, k: &str) -> Option<String> {
    let ks = bridge::str_new(k, false);
    let v = bridge::dict_get(d, ks);
    cf::release(ks);
    bridge::str_text(v)
}

fn deliver_shareable_content(onscreen_only: bool, handler: u64) {
    let blk = util::copy_block(handler);
    if blk == 0 {
        return;
    }
    util::run_on(0, move || {
        let c = build_shareable_content(onscreen_only);
        util::call_block(blk, &[c, 0]);
        util::release(c);
        crate::frameworks::blocks::release(blk as *mut u8);
    });
}

extern "C" fn sc_get_content(_cls: u64, _s: u64, handler: u64) {
    deliver_shareable_content(false, handler);
}
extern "C" fn sc_get_content_opts(_cls: u64, _s: u64, _excl_desktop: u8, onscreen_only: u8, handler: u64) {
    deliver_shareable_content(onscreen_only != 0, handler);
}
extern "C" fn sc_get_content_rel(_cls: u64, _s: u64, _excl_desktop: u8, _ref_win: u64, handler: u64) {
    deliver_shareable_content(true, handler);
}
extern "C" fn sc_info_for_filter(_cls: u64, _s: u64, filter: u64) -> u64 {
    let info = util::send(util::cls("SCShareableContentInfo"), "new", &[]);
    let fs = lock(&FILTERS.of(filter)).clone();
    *lock(&FILTERS.of(info)) = fs;
    util::autorelease(info)
}
extern "C" fn sc_displays(this: u64, _s: u64) -> u64 {
    util::ns_array(&lock(&CONTENTS.of(this)).displays)
}
extern "C" fn sc_windows(this: u64, _s: u64) -> u64 {
    util::ns_array(&lock(&CONTENTS.of(this)).windows)
}
extern "C" fn sc_apps(this: u64, _s: u64) -> u64 {
    util::ns_array(&lock(&CONTENTS.of(this)).apps)
}
extern "C" fn sc_dealloc(this: u64, _s: u64) {
    if let Some(st) = CONTENTS.remove(this) {
        let g = lock(&st);
        for &o in g.displays.iter().chain(g.windows.iter()).chain(g.apps.iter()) {
            util::release(o);
        }
    }
}

// ---- SCContentFilter

extern "C" fn filt_init_win(this: u64, _s: u64, win: u64) -> u64 {
    let ws = lock(&WINDOWS.of(win)).clone();
    *lock(&FILTERS.of(this)) = FilterState {
        style: 2,
        display_id: 0,
        window_id: ws.id,
        rect: ws.frame,
        scale: 1.0,
        include_menu_bar: false,
    };
    this
}
extern "C" fn filt_init_disp2(this: u64, _s: u64, disp: u64, _wins: u64) -> u64 {
    let ds = lock(&DISPLAYS.of(disp)).clone();
    *lock(&FILTERS.of(this)) = FilterState {
        style: 1,
        display_id: ds.id,
        window_id: 0,
        rect: ds.frame,
        scale: ds.scale as f32,
        include_menu_bar: true,
    };
    this
}
extern "C" fn filt_init_disp3(this: u64, _s: u64, disp: u64, _apps: u64, _wins: u64) -> u64 {
    filt_init_disp2(this, _s, disp, _wins)
}
extern "C" fn filt_style(this: u64, _s: u64) -> i64 {
    lock(&FILTERS.of(this)).style
}
extern "C" fn filt_scale(this: u64, _s: u64) -> f32 {
    lock(&FILTERS.of(this)).scale
}
extern "C" fn filt_rect(this: u64, _s: u64) -> CGRect {
    lock(&FILTERS.of(this)).rect
}
extern "C" fn filt_menu(this: u64, _s: u64) -> u8 {
    u8::from(lock(&FILTERS.of(this)).include_menu_bar)
}
extern "C" fn filt_set_menu(this: u64, _s: u64, v: u8) {
    lock(&FILTERS.of(this)).include_menu_bar = v != 0;
}

// ---- SCStreamConfiguration

extern "C" fn cfg_init(this: u64, _s: u64) -> u64 {
    let _ = CONFIGS.of(this);
    this
}
extern "C" fn cfg_w(this: u64, _s: u64) -> usize {
    lock(&CONFIGS.of(this)).width
}
extern "C" fn cfg_set_w(this: u64, _s: u64, w: usize) {
    lock(&CONFIGS.of(this)).width = w.max(2);
}
extern "C" fn cfg_h(this: u64, _s: u64) -> usize {
    lock(&CONFIGS.of(this)).height
}
extern "C" fn cfg_set_h(this: u64, _s: u64, h: usize) {
    lock(&CONFIGS.of(this)).height = h.max(2);
}
extern "C" fn cfg_mfi(this: u64, _s: u64) -> CMTime {
    lock(&CONFIGS.of(this)).min_frame_interval
}
extern "C" fn cfg_set_mfi(this: u64, _s: u64, t: CMTime) {
    if t.is_valid() && t.seconds() > 0.0 {
        lock(&CONFIGS.of(this)).min_frame_interval = t;
    }
}
extern "C" fn cfg_pfmt(this: u64, _s: u64) -> u32 {
    lock(&CONFIGS.of(this)).pixel_format
}
extern "C" fn cfg_set_pfmt(this: u64, _s: u64, f: u32) {
    lock(&CONFIGS.of(this)).pixel_format = f;
}
extern "C" fn cfg_scales(this: u64, _s: u64) -> u8 {
    u8::from(lock(&CONFIGS.of(this)).scales_to_fit)
}
extern "C" fn cfg_set_scales(this: u64, _s: u64, v: u8) {
    lock(&CONFIGS.of(this)).scales_to_fit = v != 0;
}
extern "C" fn cfg_aspect(this: u64, _s: u64) -> u8 {
    u8::from(lock(&CONFIGS.of(this)).preserves_aspect)
}
extern "C" fn cfg_set_aspect(this: u64, _s: u64, v: u8) {
    lock(&CONFIGS.of(this)).preserves_aspect = v != 0;
}
extern "C" fn cfg_cursor(this: u64, _s: u64) -> u8 {
    u8::from(lock(&CONFIGS.of(this)).shows_cursor)
}
extern "C" fn cfg_set_cursor(this: u64, _s: u64, v: u8) {
    lock(&CONFIGS.of(this)).shows_cursor = v != 0;
}
extern "C" fn cfg_bg(this: u64, _s: u64) -> u64 {
    lock(&CONFIGS.of(this)).bg_color
}
extern "C" fn cfg_set_bg(this: u64, _s: u64, c: u64) {
    if c != 0 {
        cf::retain(c as CFTypeRef);
    }
    let st = CONFIGS.of(this);
    let old = std::mem::replace(&mut lock(&st).bg_color, c);
    if old != 0 {
        cf::release(old as CFTypeRef);
    }
}
extern "C" fn cfg_src_rect(this: u64, _s: u64) -> CGRect {
    lock(&CONFIGS.of(this)).source_rect
}
extern "C" fn cfg_set_src_rect(this: u64, _s: u64, r: CGRect) {
    lock(&CONFIGS.of(this)).source_rect = r;
}
extern "C" fn cfg_dst_rect(this: u64, _s: u64) -> CGRect {
    lock(&CONFIGS.of(this)).dest_rect
}
extern "C" fn cfg_set_dst_rect(this: u64, _s: u64, r: CGRect) {
    lock(&CONFIGS.of(this)).dest_rect = r;
}
extern "C" fn cfg_qdepth(this: u64, _s: u64) -> i64 {
    lock(&CONFIGS.of(this)).queue_depth
}
extern "C" fn cfg_set_qdepth(this: u64, _s: u64, d: i64) {
    lock(&CONFIGS.of(this)).queue_depth = d.max(1);
}
extern "C" fn cfg_cspace(this: u64, _s: u64) -> u64 {
    lock(&CONFIGS.of(this)).color_space
}
extern "C" fn cfg_set_cspace(this: u64, _s: u64, s: u64) {
    if s != 0 {
        cf::retain(s as CFTypeRef);
    }
    let st = CONFIGS.of(this);
    let old = std::mem::replace(&mut lock(&st).color_space, s);
    if old != 0 {
        cf::release(old as CFTypeRef);
    }
}
extern "C" fn cfg_cmat(this: u64, _s: u64) -> u64 {
    lock(&CONFIGS.of(this)).color_matrix
}
extern "C" fn cfg_set_cmat(this: u64, _s: u64, s: u64) {
    if s != 0 {
        cf::retain(s as CFTypeRef);
    }
    let st = CONFIGS.of(this);
    let old = std::mem::replace(&mut lock(&st).color_matrix, s);
    if old != 0 {
        cf::release(old as CFTypeRef);
    }
}
extern "C" fn cfg_audio(this: u64, _s: u64) -> u8 {
    u8::from(lock(&CONFIGS.of(this)).captures_audio)
}
extern "C" fn cfg_set_audio(this: u64, _s: u64, v: u8) {
    lock(&CONFIGS.of(this)).captures_audio = v != 0;
}
extern "C" fn cfg_srate(this: u64, _s: u64) -> i64 {
    lock(&CONFIGS.of(this)).sample_rate
}
extern "C" fn cfg_set_srate(this: u64, _s: u64, r: i64) {
    lock(&CONFIGS.of(this)).sample_rate = r.clamp(8000, 192000);
}
extern "C" fn cfg_ch(this: u64, _s: u64) -> i64 {
    lock(&CONFIGS.of(this)).channel_count
}
extern "C" fn cfg_set_ch(this: u64, _s: u64, c: i64) {
    lock(&CONFIGS.of(this)).channel_count = c.clamp(1, 8);
}
extern "C" fn cfg_excl_audio(this: u64, _s: u64) -> u8 {
    u8::from(lock(&CONFIGS.of(this)).excludes_own_audio)
}
extern "C" fn cfg_set_excl_audio(this: u64, _s: u64, v: u8) {
    lock(&CONFIGS.of(this)).excludes_own_audio = v != 0;
}
extern "C" fn cfg_mic(this: u64, _s: u64) -> u8 {
    u8::from(lock(&CONFIGS.of(this)).capture_mic)
}
extern "C" fn cfg_set_mic(this: u64, _s: u64, v: u8) {
    lock(&CONFIGS.of(this)).capture_mic = v != 0;
}
extern "C" fn cfg_mic_id(this: u64, _s: u64) -> u64 {
    util::ns(&lock(&CONFIGS.of(this)).mic_device_id)
}
extern "C" fn cfg_set_mic_id(this: u64, _s: u64, s: u64) {
    lock(&CONFIGS.of(this)).mic_device_id = util::text(s);
}

// ---- SCStream

extern "C" fn str_init(this: u64, _s: u64, filter: u64, cfg: u64, delegate: u64) -> u64 {
    util::retain(filter);
    util::retain(cfg);
    let st = STREAMS.of(this);
    let mut g = lock(&st);
    g.filter = filter;
    g.config = cfg;
    g.delegate = delegate;
    this
}

extern "C" fn str_add_output(this: u64, _s: u64, output: u64, ty: i64, queue: u64, err_out: u64) -> u8 {
    if output == 0 || !matches!(ty, OUTPUT_SCREEN | OUTPUT_AUDIO | OUTPUT_MIC) {
        util::set_error(err_out, ERR_DOMAIN, SC_ERR_INVALID_PARAMETER, "Invalid SCStreamOutput or type");
        return 0;
    }
    let st = STREAMS.of(this);
    let mut g = lock(&st);
    g.outputs.retain(|o| !(o.target == output && o.ty == ty));
    util::retain(output);
    g.outputs.push(OutputSlot { target: output, ty, queue });
    1
}

extern "C" fn str_remove_output(this: u64, _s: u64, output: u64, ty: i64, _err_out: u64) -> u8 {
    let st = STREAMS.of(this);
    let mut g = lock(&st);
    let mut removed = false;
    g.outputs.retain(|o| {
        if o.target == output && o.ty == ty {
            util::release(o.target);
            removed = true;
            false
        } else {
            true
        }
    });
    u8::from(removed)
}

extern "C" fn str_update_filter(this: u64, _s: u64, filter: u64, handler: u64) {
    util::retain(filter);
    let st = STREAMS.of(this);
    let old = std::mem::replace(&mut lock(&st).filter, filter);
    util::release(old);
    complete_err(handler, 0);
}

extern "C" fn str_update_cfg(this: u64, _s: u64, cfg: u64, handler: u64) {
    util::retain(cfg);
    let st = STREAMS.of(this);
    let old = std::mem::replace(&mut lock(&st).config, cfg);
    util::release(old);
    complete_err(handler, 0);
}

fn complete_err(handler: u64, err: u64) {
    let blk = util::copy_block(handler);
    if blk == 0 {
        return;
    }
    if err != 0 {
        util::retain(err);
    }
    util::run_on(0, move || {
        util::call_block(blk, &[err]);
        if err != 0 {
            util::release(err);
        }
        crate::frameworks::blocks::release(blk as *mut u8);
    });
}

fn start_audio_pipe(stream_obj: u64, st: Arc<Mutex<StreamState>>, rate: u32, ch: u32, out_type: i64) -> Option<backend::Stream> {
    let dev = backend::default_input();
    let spec = OpenSpec {
        device: dev,
        rate,
        channels: ch,
        frames: 512,
        name: "obuntu-mac SCStream audio",
        role: "Capture",
        echo_cancel: false,
    };
    let mut pts_frames = 0u64;
    let s = backend::open_stream(
        &spec,
        StreamIo::In(Box::new(move |buf: &[f32], frames: u32| {
            crate::frameworks::tsd::ensure();
            let slots: Vec<OutputSlot> = lock(&st)
                .outputs
                .iter()
                .filter(|o| o.ty == out_type)
                .cloned()
                .collect();
            if slots.is_empty() {
                pts_frames += frames as u64;
                return;
            }
            let sb = unsafe { audio_pcm_to_sample_buffer(buf, frames, rate, ch, pts_frames) };
            pts_frames += frames as u64;
            if sb.is_null() {
                return;
            }
            for slot in slots {
                cf::retain(sb);
                let sb_u = sb as u64;
                let target = slot.target;
                util::retain(target);
                util::retain(stream_obj);
                util::run_on(slot.queue, move || {
                    if util::responds(target, "stream:didOutputSampleBuffer:ofType:") {
                        util::send(target, "stream:didOutputSampleBuffer:ofType:", &[stream_obj, sb_u, out_type as u64]);
                    }
                    cf::release(sb_u as CFTypeRef);
                    util::release(target);
                    util::release(stream_obj);
                });
            }
            cf::release(sb);
        })),
    )
    .ok()?;
    s.start();
    Some(s)
}

extern "C" fn str_start(this: u64, _s: u64, handler: u64) {
    let st = STREAMS.of(this);
    let (filt_obj, cfg_obj, already) = {
        let g = lock(&st);
        (g.filter, g.config, g.running)
    };
    if already {
        let e = util::make_error(ERR_DOMAIN, SC_ERR_ATTEMPT_TO_START, "SCStream is already capturing");
        complete_err(handler, e);
        return;
    }

    let fs = if filt_obj != 0 { lock(&FILTERS.of(filt_obj)).clone() } else { FilterState::default() };
    let cs = if cfg_obj != 0 { lock(&CONFIGS.of(cfg_obj)).clone() } else { ConfigState::default() };
    let source_types = if fs.style == 2 { portal::SOURCE_WINDOW } else { portal::SOURCE_MONITOR };
    let fps = {
        let s = cs.min_frame_interval.seconds();
        if s > 0.0 && s.is_finite() {
            (1.0 / s).round().clamp(1.0, 240.0) as u32
        } else {
            60
        }
    };

    let st_cb = st.clone();
    let stream_obj = this;
    let mut scaler = Scaler::new();
    let mut t0_ns: Option<u64> = None;

    let res = portal::start_video(
        source_types,
        cs.shows_cursor,
        cs.width as u32,
        cs.height as u32,
        fps,
        Box::new(move |frame: Frame| {
            crate::frameworks::tsd::ensure();
            let (cfg_now, filt_now, slots): (ConfigState, FilterState, Vec<OutputSlot>) = {
                let g = lock(&st_cb);
                if !g.running {
                    return;
                }
                let cn = if g.config != 0 { lock(&CONFIGS.of(g.config)).clone() } else { ConfigState::default() };
                let fn_ = if g.filter != 0 { lock(&FILTERS.of(g.filter)).clone() } else { FilterState::default() };
                let outs = g.outputs.iter().filter(|o| o.ty == OUTPUT_SCREEN).cloned().collect();
                (cn, fn_, outs)
            };
            if slots.is_empty() {
                return;
            }
            let src_rect = if cfg_now.source_rect.size.width > 1.0 && cfg_now.source_rect.size.height > 1.0 {
                Some(cfg_now.source_rect)
            } else {
                None
            };
            let pb = crop_bgra_or_scale(&frame, src_rect, cfg_now.width, cfg_now.height, cfg_now.pixel_format, &mut scaler);
            if pb.is_null() {
                return;
            }
            let now = host_time_ns();
            let base = *t0_ns.get_or_insert(now);
            let pts = time::CMTimeMake((now.saturating_sub(base)) as i64, 1_000_000_000);
            let dur = cfg_now.min_frame_interval;
            let content_rect = if cfg_now.dest_rect.size.width > 1.0 && cfg_now.dest_rect.size.height > 1.0 {
                cfg_now.dest_rect
            } else {
                CGRect {
                    origin: CGPoint { x: 0.0, y: 0.0 },
                    size: CGSize { width: cfg_now.width as f64, height: cfg_now.height as f64 },
                }
            };
            let sb = unsafe { pixel_buffer_to_sample_buffer(pb, pts, dur, content_rect, filt_now.scale as f64) };
            if cv::refcounted() || sb.is_null() {
                cv::release(pb);
            }
            if sb.is_null() {
                return;
            }
            for slot in slots {
                cf::retain(sb);
                let sb_u = sb as u64;
                let target = slot.target;
                util::retain(target);
                util::retain(stream_obj);
                util::run_on(slot.queue, move || {
                    if util::responds(target, "stream:didOutputSampleBuffer:ofType:") {
                        util::send(target, "stream:didOutputSampleBuffer:ofType:", &[stream_obj, sb_u, OUTPUT_SCREEN as u64]);
                    }
                    cf::release(sb_u as CFTypeRef);
                    util::release(target);
                    util::release(stream_obj);
                });
            }
            cf::release(sb);
        }),
    );

    match res {
        Ok(vcap) => {
            let audio_s = if cs.captures_audio {
                start_audio_pipe(this, st.clone(), cs.sample_rate as u32, cs.channel_count as u32, OUTPUT_AUDIO)
            } else {
                None
            };
            let mic_s = if cs.capture_mic {
                start_audio_pipe(this, st.clone(), cs.sample_rate as u32, cs.channel_count as u32, OUTPUT_MIC)
            } else {
                None
            };
            let mut g = lock(&st);
            g.running = true;
            g.video_cap = Some(vcap);
            g.audio_stream = audio_s;
            g.mic_stream = mic_s;
            drop(g);
            complete_err(handler, 0);
        }
        Err(msg) => {
            let delegate = lock(&st).delegate;
            let err = util::make_error(ERR_DOMAIN, SC_ERR_INTERNAL, &msg);
            if util::responds(delegate, "stream:didStopWithError:") {
                util::send(delegate, "stream:didStopWithError:", &[this, err]);
            }
            complete_err(handler, err);
        }
    }
}

extern "C" fn str_stop(this: u64, _s: u64, handler: u64) {
    let st = STREAMS.of(this);
    let (was_running, vcap, aud, mic) = {
        let mut g = lock(&st);
        let r = g.running;
        g.running = false;
        (r, g.video_cap.take(), g.audio_stream.take(), g.mic_stream.take())
    };
    drop(vcap);
    drop(aud);
    drop(mic);
    if !was_running {
        let e = util::make_error(ERR_DOMAIN, SC_ERR_ATTEMPT_TO_STOP, "SCStream is not running");
        complete_err(handler, e);
        return;
    }
    complete_err(handler, 0);
}

extern "C" fn str_dealloc(this: u64, _s: u64) {
    if let Some(st) = STREAMS.remove(this) {
        let mut g = lock(&st);
        g.running = false;
        let _ = g.video_cap.take();
        let _ = g.audio_stream.take();
        let _ = g.mic_stream.take();
        util::release(g.filter);
        util::release(g.config);
        for o in g.outputs.drain(..) {
            util::release(o.target);
        }
    }
}

// ---- SCScreenshotManager

fn capture_single_frame(filter: u64, cfg: u64) -> Result<(CFTypeRef, CGRect, f64), String> {
    let fs = if filter != 0 { lock(&FILTERS.of(filter)).clone() } else { FilterState::default() };
    let cs = if cfg != 0 { lock(&CONFIGS.of(cfg)).clone() } else { ConfigState::default() };
    let source_types = if fs.style == 2 { portal::SOURCE_WINDOW } else { portal::SOURCE_MONITOR };

    let got: Arc<Mutex<Option<Frame>>> = Arc::new(Mutex::new(None));
    let got_w = got.clone();
    let cap = portal::start_video(
        source_types,
        cs.shows_cursor,
        cs.width as u32,
        cs.height as u32,
        30,
        Box::new(move |frame: Frame| {
            let mut g = lock(&got_w);
            if g.is_none() {
                *g = Some(frame);
            }
        }),
    )?;

    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
    while lock(&got).is_none() && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    drop(cap);

    let frame = lock(&got).take().ok_or_else(|| "Timed out capturing frame".to_string())?;
    let mut scaler = Scaler::new();
    let src_rect = if cs.source_rect.size.width > 1.0 && cs.source_rect.size.height > 1.0 {
        Some(cs.source_rect)
    } else {
        None
    };
    let pb = crop_bgra_or_scale(&frame, src_rect, cs.width, cs.height, cs.pixel_format, &mut scaler);
    if pb.is_null() {
        return Err("Failed to convert screenshot frame".into());
    }
    let rect = CGRect {
        origin: CGPoint { x: 0.0, y: 0.0 },
        size: CGSize { width: cs.width as f64, height: cs.height as f64 },
    };
    Ok((pb, rect, fs.scale as f64))
}

extern "C" fn shot_sample_buf(_cls: u64, _s: u64, filter: u64, cfg: u64, handler: u64) {
    let blk = util::copy_block(handler);
    if blk == 0 {
        return;
    }
    util::retain(filter);
    util::retain(cfg);
    util::run_on(0, move || {
        match capture_single_frame(filter, cfg) {
            Ok((pb, rect, scale)) => {
                let sb = unsafe {
                    pixel_buffer_to_sample_buffer(pb, time::ZERO, time::CMTimeMake(1, 60), rect, scale)
                };
                if cv::refcounted() || sb.is_null() {
                    cv::release(pb);
                }
                util::call_block(blk, &[sb as u64, 0]);
                cf::release(sb);
            }
            Err(msg) => {
                let err = util::make_error(ERR_DOMAIN, SC_ERR_INTERNAL, &msg);
                util::call_block(blk, &[0, err]);
            }
        }
        util::release(filter);
        util::release(cfg);
        crate::frameworks::blocks::release(blk as *mut u8);
    });
}

unsafe fn bgra_pb_to_cgimage(pb: CFTypeRef) -> CFTypeRef {
    let w = cv::width(pb);
    let h = cv::height(pb);
    if w == 0 || h == 0 {
        return std::ptr::null();
    }
    cv::lock_base(pb);
    let base = cv::base(pb, 0);
    let bpr = cv::bytes_per_row(pb, 0);
    let mut rgba = vec![0u8; w * h * 4];
    if !base.is_null() && bpr >= w * 4 {
        for y in 0..h {
            let row = std::slice::from_raw_parts(base.add(y * bpr), w * 4);
            for x in 0..w {
                let s = x * 4;
                let d = (y * w + x) * 4;
                rgba[d] = row[s + 2];     // R
                rgba[d + 1] = row[s + 1]; // G
                rgba[d + 2] = row[s];     // B
                rgba[d + 3] = row[s + 3]; // A
            }
        }
    }
    cv::unlock_base(pb);
    let prov = image::CGDataProviderCreateWithData(std::ptr::null_mut(), rgba.as_ptr(), rgba.len(), None);
    let img = image::CGImageCreate(
        w,
        h,
        8,
        32,
        w * 4,
        std::ptr::null(),
        image::ALPHA_PREMUL_LAST,
        prov,
        std::ptr::null(),
        true,
        0,
    );
    cf::release(prov);
    img
}

extern "C" fn shot_image(_cls: u64, _s: u64, filter: u64, cfg: u64, handler: u64) {
    let blk = util::copy_block(handler);
    if blk == 0 {
        return;
    }
    util::retain(filter);
    util::retain(cfg);
    util::run_on(0, move || {
        // Ensure BGRA pixel buffer for CGImage creation.
        let tmp_cfg = util::send(util::cls("SCStreamConfiguration"), "new", &[]);
        if cfg != 0 {
            let mut c = lock(&CONFIGS.of(cfg)).clone();
            c.pixel_format = cv::PF_BGRA;
            *lock(&CONFIGS.of(tmp_cfg)) = c;
        }
        match capture_single_frame(filter, tmp_cfg) {
            Ok((pb, _, _)) => {
                let img = unsafe { bgra_pb_to_cgimage(pb) };
                cv::release(pb);
                util::call_block(blk, &[img as u64, 0]);
                cf::release(img);
            }
            Err(msg) => {
                let err = util::make_error(ERR_DOMAIN, SC_ERR_INTERNAL, &msg);
                util::call_block(blk, &[0, err]);
            }
        }
        util::release(tmp_cfg);
        util::release(filter);
        util::release(cfg);
        crate::frameworks::blocks::release(blk as *mut u8);
    });
}

extern "C" fn shot_image_rect(cls: u64, s: u64, rect: CGRect, handler: u64) {
    let disp = make_sc_display(unsafe { display::CGMainDisplayID() });
    let filt = util::send(util::send(util::cls("SCContentFilter"), "alloc", &[]), "initWithDisplay:excludingWindows:", &[disp, util::ns_array(&[])]);
    let cfg = util::send(util::cls("SCStreamConfiguration"), "new", &[]);
    {
        let st = CONFIGS.of(cfg);
        let mut g = lock(&st);
        g.width = (rect.size.width.max(2.0)) as usize;
        g.height = (rect.size.height.max(2.0)) as usize;
        g.source_rect = rect;
    }
    shot_image(cls, s, filt, cfg, handler);
    util::release(cfg);
    util::release(filt);
    util::release(disp);
}

// ---- SCContentSharingPicker & SCContentSharingPickerConfiguration

extern "C" fn picker_shared(_cls: u64, _s: u64) -> u64 {
    static SHARED: OnceLock<u64> = OnceLock::new();
    *SHARED.get_or_init(|| {
        let o = util::send(util::cls("SCContentSharingPicker"), "new", &[]);
        let cfg = util::send(util::cls("SCContentSharingPickerConfiguration"), "new", &[]);
        lock(&PICKER).default_cfg = cfg;
        o
    })
}
extern "C" fn picker_active(_this: u64, _s: u64) -> u8 {
    u8::from(lock(&PICKER).active)
}
extern "C" fn picker_set_active(_this: u64, _s: u64, v: u8) {
    lock(&PICKER).active = v != 0;
}
extern "C" fn picker_def_cfg(_this: u64, _s: u64) -> u64 {
    lock(&PICKER).default_cfg
}
extern "C" fn picker_set_def_cfg(_this: u64, _s: u64, c: u64) {
    util::retain(c);
    let old = std::mem::replace(&mut lock(&PICKER).default_cfg, c);
    util::release(old);
}
extern "C" fn picker_max(_this: u64, _s: u64) -> i64 {
    lock(&PICKER).max_streams
}
extern "C" fn picker_set_max(_this: u64, _s: u64, n: i64) {
    lock(&PICKER).max_streams = n.max(1);
}
extern "C" fn picker_add_obs(_this: u64, _s: u64, obs: u64) {
    if obs != 0 {
        let mut g = lock(&PICKER);
        if !g.observers.contains(&obs) {
            g.observers.push(obs);
        }
    }
}
extern "C" fn picker_rem_obs(_this: u64, _s: u64, obs: u64) {
    lock(&PICKER).observers.retain(|x| *x != obs);
}
extern "C" fn picker_present(this: u64, _s: u64) {
    picker_present_stream(this, _s, 0);
}
extern "C" fn picker_present_stream(this: u64, _s: u64, stream: u64) {
    let observers = lock(&PICKER).observers.clone();
    let disp = make_sc_display(unsafe { display::CGMainDisplayID() });
    let filt = util::send(
        util::send(util::cls("SCContentFilter"), "alloc", &[]),
        "initWithDisplay:excludingWindows:",
        &[disp, util::ns_array(&[])],
    );
    for obs in observers {
        if util::responds(obs, "contentSharingPicker:didUpdateWithFilter:forStream:") {
            util::send(obs, "contentSharingPicker:didUpdateWithFilter:forStream:", &[this, filt, stream]);
        }
    }
    util::release(filt);
    util::release(disp);
}
extern "C" fn picker_present_style(this: u64, s: u64, stream: u64, _style: i64) {
    picker_present_stream(this, s, stream);
}

extern "C" fn pcfg_init(this: u64, _s: u64) -> u64 {
    lock(&PICKER_CFGS.of(this)).allows_changing = true;
    this
}
extern "C" fn pcfg_modes(this: u64, _s: u64) -> u64 {
    lock(&PICKER_CFGS.of(this)).modes
}
extern "C" fn pcfg_set_modes(this: u64, _s: u64, m: u64) {
    lock(&PICKER_CFGS.of(this)).modes = m;
}
extern "C" fn pcfg_wins(this: u64, _s: u64) -> u64 {
    let v = lock(&PICKER_CFGS.of(this)).excluded_win_ids;
    if v == 0 { util::ns_array(&[]) } else { v }
}
extern "C" fn pcfg_set_wins(this: u64, _s: u64, a: u64) {
    util::retain(a);
    let st = PICKER_CFGS.of(this);
    let old = std::mem::replace(&mut lock(&st).excluded_win_ids, a);
    util::release(old);
}
extern "C" fn pcfg_bundles(this: u64, _s: u64) -> u64 {
    let v = lock(&PICKER_CFGS.of(this)).excluded_bundles;
    if v == 0 { util::ns_array(&[]) } else { v }
}
extern "C" fn pcfg_set_bundles(this: u64, _s: u64, a: u64) {
    util::retain(a);
    let st = PICKER_CFGS.of(this);
    let old = std::mem::replace(&mut lock(&st).excluded_bundles, a);
    util::release(old);
}
extern "C" fn pcfg_allows(this: u64, _s: u64) -> u8 {
    u8::from(lock(&PICKER_CFGS.of(this)).allows_changing)
}
extern "C" fn pcfg_set_allows(this: u64, _s: u64, v: u8) {
    lock(&PICKER_CFGS.of(this)).allows_changing = v != 0;
}

fn register_classes() {
    def_class(
        "SCDisplay",
        "NSObject",
        &[
            (false, "displayID", disp_id as Imp, "I@:"),
            (false, "width", disp_w as Imp, "q@:"),
            (false, "height", disp_h as Imp, "q@:"),
            (false, "frame", disp_frame as Imp, "{CGRect={CGPoint=dd}{CGSize=dd}}@:"),
        ],
    );

    def_class(
        "SCRunningApplication",
        "NSObject",
        &[
            (false, "bundleIdentifier", app_bundle_id as Imp, "@@:"),
            (false, "applicationName", app_name as Imp, "@@:"),
            (false, "processID", app_pid as Imp, "i@:"),
        ],
    );

    def_class(
        "SCWindow",
        "NSObject",
        &[
            (false, "windowID", win_id as Imp, "I@:"),
            (false, "frame", win_frame as Imp, "{CGRect={CGPoint=dd}{CGSize=dd}}@:"),
            (false, "title", win_title as Imp, "@@:"),
            (false, "owningApplication", win_app as Imp, "@@:"),
            (false, "isOnScreen", win_onscreen as Imp, "B@:"),
            (false, "onScreen", win_onscreen as Imp, "B@:"),
            (false, "isActive", win_active as Imp, "B@:"),
            (false, "windowLayer", win_layer as Imp, "q@:"),
            (false, "dealloc", win_dealloc as Imp, "v@:"),
        ],
    );

    def_class(
        "SCShareableContentInfo",
        "NSObject",
        &[
            (false, "style", filt_style as Imp, "q@:"),
            (false, "pointPixelScale", filt_scale as Imp, "f@:"),
            (false, "contentRect", filt_rect as Imp, "{CGRect={CGPoint=dd}{CGSize=dd}}@:"),
        ],
    );

    def_class(
        "SCShareableContent",
        "NSObject",
        &[
            (true, "getShareableContentWithCompletionHandler:", sc_get_content as Imp, "v@:@?"),
            (true, "currentProcessShareableContentWithCompletionHandler:", sc_get_content as Imp, "v@:@?"),
            (
                true,
                "getShareableContentExcludingDesktopWindows:onScreenWindowsOnly:completionHandler:",
                sc_get_content_opts as Imp,
                "v@:BB@?",
            ),
            (
                true,
                "getShareableContentExcludingDesktopWindows:onScreenWindowsOnlyBelowWindow:completionHandler:",
                sc_get_content_rel as Imp,
                "v@:B@@?",
            ),
            (
                true,
                "getShareableContentExcludingDesktopWindows:onScreenWindowsOnlyAboveWindow:completionHandler:",
                sc_get_content_rel as Imp,
                "v@:B@@?",
            ),
            (true, "infoForFilter:", sc_info_for_filter as Imp, "@@:@"),
            (false, "displays", sc_displays as Imp, "@@:"),
            (false, "windows", sc_windows as Imp, "@@:"),
            (false, "applications", sc_apps as Imp, "@@:"),
            (false, "dealloc", sc_dealloc as Imp, "v@:"),
        ],
    );

    def_class(
        "SCContentFilter",
        "NSObject",
        &[
            (false, "initWithDesktopIndependentWindow:", filt_init_win as Imp, "@@:@"),
            (false, "initWithDisplay:excludingWindows:", filt_init_disp2 as Imp, "@@:@@"),
            (false, "initWithDisplay:includingWindows:", filt_init_disp2 as Imp, "@@:@@"),
            (false, "initWithDisplay:includingApplications:exceptingWindows:", filt_init_disp3 as Imp, "@@:@@@"),
            (false, "initWithDisplay:excludingApplications:exceptingWindows:", filt_init_disp3 as Imp, "@@:@@@"),
            (false, "style", filt_style as Imp, "q@:"),
            (false, "pointPixelScale", filt_scale as Imp, "f@:"),
            (false, "contentRect", filt_rect as Imp, "{CGRect={CGPoint=dd}{CGSize=dd}}@:"),
            (false, "includeMenuBar", filt_menu as Imp, "B@:"),
            (false, "setIncludeMenuBar:", filt_set_menu as Imp, "v@:B"),
        ],
    );

    def_class(
        "SCStreamConfiguration",
        "NSObject",
        &[
            (false, "init", cfg_init as Imp, "@@:"),
            (false, "width", cfg_w as Imp, "Q@:"),
            (false, "setWidth:", cfg_set_w as Imp, "v@:Q"),
            (false, "height", cfg_h as Imp, "Q@:"),
            (false, "setHeight:", cfg_set_h as Imp, "v@:Q"),
            (false, "minimumFrameInterval", cfg_mfi as Imp, "{CMTime=qiIq}@:"),
            (false, "setMinimumFrameInterval:", cfg_set_mfi as Imp, "v@:{CMTime=qiIq}"),
            (false, "pixelFormat", cfg_pfmt as Imp, "I@:"),
            (false, "setPixelFormat:", cfg_set_pfmt as Imp, "v@:I"),
            (false, "scalesToFit", cfg_scales as Imp, "B@:"),
            (false, "setScalesToFit:", cfg_set_scales as Imp, "v@:B"),
            (false, "preservesAspectRatio", cfg_aspect as Imp, "B@:"),
            (false, "setPreservesAspectRatio:", cfg_set_aspect as Imp, "v@:B"),
            (false, "showsCursor", cfg_cursor as Imp, "B@:"),
            (false, "setShowsCursor:", cfg_set_cursor as Imp, "v@:B"),
            (false, "backgroundColor", cfg_bg as Imp, "@@:"),
            (false, "setBackgroundColor:", cfg_set_bg as Imp, "v@:@"),
            (false, "sourceRect", cfg_src_rect as Imp, "{CGRect={CGPoint=dd}{CGSize=dd}}@:"),
            (false, "setSourceRect:", cfg_set_src_rect as Imp, "v@:{CGRect={CGPoint=dd}{CGSize=dd}}"),
            (false, "destinationRect", cfg_dst_rect as Imp, "{CGRect={CGPoint=dd}{CGSize=dd}}@:"),
            (false, "setDestinationRect:", cfg_set_dst_rect as Imp, "v@:{CGRect={CGPoint=dd}{CGSize=dd}}"),
            (false, "queueDepth", cfg_qdepth as Imp, "q@:"),
            (false, "setQueueDepth:", cfg_set_qdepth as Imp, "v@:q"),
            (false, "colorSpaceName", cfg_cspace as Imp, "@@:"),
            (false, "setColorSpaceName:", cfg_set_cspace as Imp, "v@:@"),
            (false, "colorMatrix", cfg_cmat as Imp, "@@:"),
            (false, "setColorMatrix:", cfg_set_cmat as Imp, "v@:@"),
            (false, "capturesAudio", cfg_audio as Imp, "B@:"),
            (false, "setCapturesAudio:", cfg_set_audio as Imp, "v@:B"),
            (false, "sampleRate", cfg_srate as Imp, "q@:"),
            (false, "setSampleRate:", cfg_set_srate as Imp, "v@:q"),
            (false, "channelCount", cfg_ch as Imp, "q@:"),
            (false, "setChannelCount:", cfg_set_ch as Imp, "v@:q"),
            (false, "excludesCurrentProcessAudio", cfg_excl_audio as Imp, "B@:"),
            (false, "setExcludesCurrentProcessAudio:", cfg_set_excl_audio as Imp, "v@:B"),
            (false, "captureMicrophone", cfg_mic as Imp, "B@:"),
            (false, "setCaptureMicrophone:", cfg_set_mic as Imp, "v@:B"),
            (false, "microphoneCaptureDeviceID", cfg_mic_id as Imp, "@@:"),
            (false, "setMicrophoneCaptureDeviceID:", cfg_set_mic_id as Imp, "v@:@"),
        ],
    );

    def_class(
        "SCStream",
        "NSObject",
        &[
            (false, "initWithFilter:configuration:delegate:", str_init as Imp, "@@:@@@"),
            (false, "addStreamOutput:type:sampleHandlerQueue:error:", str_add_output as Imp, "B@:@q@^@"),
            (false, "removeStreamOutput:type:error:", str_remove_output as Imp, "B@:@q^@"),
            (false, "updateContentFilter:completionHandler:", str_update_filter as Imp, "v@:@@?"),
            (false, "updateConfiguration:completionHandler:", str_update_cfg as Imp, "v@:@@?"),
            (false, "startCaptureWithCompletionHandler:", str_start as Imp, "v@:@?"),
            (false, "stopCaptureWithCompletionHandler:", str_stop as Imp, "v@:@?"),
            (false, "dealloc", str_dealloc as Imp, "v@:"),
        ],
    );

    def_class(
        "SCScreenshotManager",
        "NSObject",
        &[
            (true, "captureSampleBufferWithFilter:configuration:completionHandler:", shot_sample_buf as Imp, "v@:@@@?"),
            (true, "captureImageWithFilter:configuration:completionHandler:", shot_image as Imp, "v@:@@@?"),
            (true, "captureImageInRect:completionHandler:", shot_image_rect as Imp, "v@:{CGRect={CGPoint=dd}{CGSize=dd}}@?"),
        ],
    );

    def_class(
        "SCContentSharingPickerConfiguration",
        "NSObject",
        &[
            (false, "init", pcfg_init as Imp, "@@:"),
            (false, "allowedPickerModes", pcfg_modes as Imp, "Q@:"),
            (false, "setAllowedPickerModes:", pcfg_set_modes as Imp, "v@:Q"),
            (false, "excludedWindowIDs", pcfg_wins as Imp, "@@:"),
            (false, "setExcludedWindowIDs:", pcfg_set_wins as Imp, "v@:@"),
            (false, "excludedBundleIDs", pcfg_bundles as Imp, "@@:"),
            (false, "setExcludedBundleIDs:", pcfg_set_bundles as Imp, "v@:@"),
            (false, "allowsChangingSelectedContent", pcfg_allows as Imp, "B@:"),
            (false, "setAllowsChangingSelectedContent:", pcfg_set_allows as Imp, "v@:B"),
        ],
    );

    def_class(
        "SCContentSharingPicker",
        "NSObject",
        &[
            (true, "sharedPicker", picker_shared as Imp, "@@:"),
            (false, "isActive", picker_active as Imp, "B@:"),
            (false, "setActive:", picker_set_active as Imp, "v@:B"),
            (false, "defaultConfiguration", picker_def_cfg as Imp, "@@:"),
            (false, "setDefaultConfiguration:", picker_set_def_cfg as Imp, "v@:@"),
            (false, "maximumStreamCount", picker_max as Imp, "q@:"),
            (false, "setMaximumStreamCount:", picker_set_max as Imp, "v@:q"),
            (false, "addObserver:", picker_add_obs as Imp, "v@:@"),
            (false, "removeObserver:", picker_rem_obs as Imp, "v@:@"),
            (false, "present", picker_present as Imp, "v@:"),
            (false, "presentForStream:", picker_present_stream as Imp, "v@:@"),
            (false, "presentForStream:usingContentStyle:", picker_present_style as Imp, "v@:@q"),
        ],
    );
}

// ------------------------------------------------------------------ CGDisplayStream (CF slots 201 & 202)

struct DisplayStreamUpdate {
    rects: Vec<CGRect>,
    dropped: usize,
}

fn update_tid() -> u16 {
    crate::cg_type_id!(202, update_destroy, obj::ptr_equal, obj::ptr_hash, update_describe)
}
fn update_destroy(p: CFTypeRef) {
    unsafe { obj::free::<DisplayStreamUpdate>(p) }
}
fn update_describe(_: CFTypeRef) -> String {
    "<CGDisplayStreamUpdate>".into()
}

fn make_update(rects: Vec<CGRect>, dropped: usize) -> CFTypeRef {
    obj::new(update_tid(), DisplayStreamUpdate { rects, dropped })
}

struct PendingRlFrame {
    status: i32,
    display_time: u64,
    surface: CFTypeRef,
    update: CFTypeRef,
}
unsafe impl Send for PendingRlFrame {}

struct RlHub {
    handler: u64,
    queue: Mutex<VecDeque<PendingRlFrame>>,
    runloops: Mutex<Vec<u64>>,
}
unsafe impl Send for RlHub {}
unsafe impl Sync for RlHub {}

struct DisplayStreamBody {
    display: u32,
    width: usize,
    height: usize,
    pixel_format: u32,
    source_rect: Option<CGRect>,
    show_cursor: bool,
    fps: u32,
    dispatch_queue: Option<u64>,
    handler: u64,
    rl_source: CFTypeRef,
    rl_hub: *mut RlHub,
    running: Arc<AtomicBool>,
    cap: Option<portal::VideoCapture>,
}
unsafe impl Send for DisplayStreamBody {}
unsafe impl Sync for DisplayStreamBody {}

struct DisplayStreamObj {
    b: Mutex<DisplayStreamBody>,
}

fn dstream_tid() -> u16 {
    crate::cg_type_id!(201, dstream_destroy, obj::ptr_equal, obj::ptr_hash, dstream_describe)
}

fn dstream_destroy(p: CFTypeRef) {
    if let Some(s) = obj::get::<DisplayStreamObj>(p, dstream_tid()) {
        let mut b = lock(&s.b);
        b.running.store(false, Ordering::SeqCst);
        let _ = b.cap.take();
        if !b.rl_source.is_null() {
            if let Some(inv) = cf_sym("CFRunLoopSourceInvalidate") {
                let f: unsafe extern "C" fn(CFTypeRef) = unsafe { std::mem::transmute(inv) };
                unsafe { f(b.rl_source) };
            }
            cf::release(b.rl_source);
            b.rl_source = std::ptr::null();
        }
        if !b.rl_hub.is_null() {
            let hub = unsafe { Box::from_raw(b.rl_hub) };
            b.rl_hub = std::ptr::null_mut();
            for item in lock(&hub.queue).drain(..) {
                if !item.surface.is_null() {
                    cf::release(item.surface);
                }
                if !item.update.is_null() {
                    cf::release(item.update);
                }
            }
        }
        if b.handler != 0 {
            crate::frameworks::blocks::release(b.handler as *mut u8);
            b.handler = 0;
        }
    }
    unsafe { obj::free::<DisplayStreamObj>(p) }
}

fn dstream_describe(_: CFTypeRef) -> String {
    "<CGDisplayStream>".into()
}

fn cf_sym(name: &str) -> Option<u64> {
    corefoundation::resolve(name)
}

#[repr(C)]
struct CfRlSourceContext {
    version: i64,
    info: *mut c_void,
    retain: Option<extern "C" fn(*const c_void) -> *const c_void>,
    release: Option<extern "C" fn(*const c_void)>,
    copy_description: Option<extern "C" fn(*const c_void) -> CFTypeRef>,
    equal: Option<extern "C" fn(*const c_void, *const c_void) -> u8>,
    hash: Option<extern "C" fn(*const c_void) -> u64>,
    schedule: Option<extern "C" fn(*mut c_void, CFTypeRef, CFTypeRef)>,
    cancel: Option<extern "C" fn(*mut c_void, CFTypeRef, CFTypeRef)>,
    perform: Option<extern "C" fn(*mut c_void)>,
}

extern "C" fn rl_schedule(info: *mut c_void, rl: CFTypeRef, _mode: CFTypeRef) {
    if info.is_null() || rl.is_null() {
        return;
    }
    let hub = unsafe { &*(info as *const RlHub) };
    let mut g = lock(&hub.runloops);
    let r = rl as u64;
    if !g.contains(&r) {
        g.push(r);
    }
}

extern "C" fn rl_cancel(info: *mut c_void, rl: CFTypeRef, _mode: CFTypeRef) {
    if info.is_null() || rl.is_null() {
        return;
    }
    let hub = unsafe { &*(info as *const RlHub) };
    lock(&hub.runloops).retain(|x| *x != rl as u64);
}

extern "C" fn rl_perform(info: *mut c_void) {
    crate::frameworks::tsd::ensure();
    if info.is_null() {
        return;
    }
    let hub = unsafe { &*(info as *const RlHub) };
    loop {
        let next = lock(&hub.queue).pop_front();
        let Some(item) = next else { break };
        if hub.handler != 0 {
            util::call_block(
                hub.handler,
                &[item.status as u64, item.display_time, item.surface as u64, item.update as u64],
            );
        }
        if !item.surface.is_null() {
            cf::release(item.surface);
        }
        if !item.update.is_null() {
            cf::release(item.update);
        }
    }
}

fn signal_rl_source(rl_source: CFTypeRef, hub: &RlHub) {
    if rl_source.is_null() {
        return;
    }
    if let Some(sig) = cf_sym("CFRunLoopSourceSignal") {
        let f: unsafe extern "C" fn(CFTypeRef) = unsafe { std::mem::transmute(sig) };
        unsafe { f(rl_source) };
    }
    if let Some(wake) = cf_sym("CFRunLoopWakeUp") {
        let f: unsafe extern "C" fn(CFTypeRef) = unsafe { std::mem::transmute(wake) };
        for rl in lock(&hub.runloops).iter().copied() {
            if rl != 0 {
                unsafe { f(rl as CFTypeRef) };
            }
        }
    }
}

pub unsafe extern "C" fn CGDisplayStreamGetTypeID() -> usize {
    dstream_tid() as usize
}

pub unsafe extern "C" fn CGDisplayStreamUpdateGetTypeID() -> usize {
    update_tid() as usize
}

fn create_display_stream_inner(
    display_id: u32,
    out_w: usize,
    out_h: usize,
    pixel_format: i32,
    properties: CFTypeRef,
    dispatch_queue: Option<u64>,
    handler: *mut u8,
) -> CFTypeRef {
    if out_w == 0 || out_h == 0 || handler.is_null() {
        return std::ptr::null();
    }
    let fmt = if pixel_format == 0 { cv::PF_BGRA } else { pixel_format as u32 };
    let mut source_rect = None;
    let mut show_cursor = true;
    let mut fps = 60u32;

    if !properties.is_null() {
        let sr_d = util::dict_get(properties as u64, "CGDisplayStreamSourceRect") as CFTypeRef;
        if let Some(r) = display::rect_from_dict(sr_d) {
            if r.size.width > 1.0 && r.size.height > 1.0 {
                source_rect = Some(r);
            }
        }
        if let Some(sc) = dict_bool(properties, "CGDisplayStreamShowCursor") {
            show_cursor = sc;
        }
        if let Some(mft) = dict_num_f64(properties, "CGDisplayStreamMinimumFrameTime") {
            if mft > 0.0 && mft.is_finite() {
                fps = (1.0 / mft).round().clamp(1.0, 240.0) as u32;
            }
        }
    }

    let h_copy = util::copy_block(handler as u64);
    let mut rl_source: CFTypeRef = std::ptr::null();
    let mut rl_hub: *mut RlHub = std::ptr::null_mut();

    if dispatch_queue.is_none() {
        let hub = Box::into_raw(Box::new(RlHub {
            handler: h_copy,
            queue: Mutex::new(VecDeque::new()),
            runloops: Mutex::new(Vec::new()),
        }));
        let ctx = CfRlSourceContext {
            version: 0,
            info: hub as *mut c_void,
            retain: None,
            release: None,
            copy_description: None,
            equal: None,
            hash: None,
            schedule: Some(rl_schedule),
            cancel: Some(rl_cancel),
            perform: Some(rl_perform),
        };
        if let Some(create_fn) = cf_sym("CFRunLoopSourceCreate") {
            let f: unsafe extern "C" fn(CFTypeRef, i64, *const CfRlSourceContext) -> CFTypeRef =
                unsafe { std::mem::transmute(create_fn) };
            rl_source = unsafe { f(std::ptr::null(), 0, &ctx) };
        }
        rl_hub = hub;
    }

    obj::new(
        dstream_tid(),
        DisplayStreamObj {
            b: Mutex::new(DisplayStreamBody {
                display: display_id,
                width: out_w,
                height: out_h,
                pixel_format: fmt,
                source_rect,
                show_cursor,
                fps,
                dispatch_queue,
                handler: h_copy,
                rl_source,
                rl_hub,
                running: Arc::new(AtomicBool::new(false)),
                cap: None,
            }),
        },
    )
}

pub unsafe extern "C" fn CGDisplayStreamCreate(
    display_id: u32,
    out_w: usize,
    out_h: usize,
    pixel_format: i32,
    properties: CFTypeRef,
    handler: *mut u8,
) -> CFTypeRef {
    create_display_stream_inner(display_id, out_w, out_h, pixel_format, properties, None, handler)
}

pub unsafe extern "C" fn CGDisplayStreamCreateWithDispatchQueue(
    display_id: u32,
    out_w: usize,
    out_h: usize,
    pixel_format: i32,
    properties: CFTypeRef,
    queue: u64,
    handler: *mut u8,
) -> CFTypeRef {
    create_display_stream_inner(display_id, out_w, out_h, pixel_format, properties, Some(queue), handler)
}

pub unsafe extern "C" fn CGDisplayStreamGetRunLoopSource(stream: CFTypeRef) -> CFTypeRef {
    let Some(s) = obj::get::<DisplayStreamObj>(stream, dstream_tid()) else {
        return std::ptr::null();
    };
    lock(&s.b).rl_source
}

pub unsafe extern "C" fn CGDisplayStreamStart(stream: CFTypeRef) -> i32 {
    let Some(s) = obj::get::<DisplayStreamObj>(stream, dstream_tid()) else {
        return 1002; // kCGErrorInvalidContext
    };
    let (w, h, fmt, src_rect, show_cursor, fps, dq, handler, rl_source, rl_hub, running) = {
        let b = lock(&s.b);
        if b.running.load(Ordering::SeqCst) {
            return 1000; // already running
        }
        let _ = b.display;
        (
            b.width,
            b.height,
            b.pixel_format,
            b.source_rect,
            b.show_cursor,
            b.fps,
            b.dispatch_queue,
            b.handler,
            b.rl_source as usize,
            b.rl_hub as usize,
            b.running.clone(),
        )
    };

    running.store(true, Ordering::SeqCst);
    let run_cb = running.clone();
    let mut scaler = Scaler::new();

    let cap = match portal::start_video(
        portal::SOURCE_MONITOR,
        show_cursor,
        w as u32,
        h as u32,
        fps,
        Box::new(move |frame: Frame| {
            crate::frameworks::tsd::ensure();
            if !run_cb.load(Ordering::SeqCst) {
                return;
            }
            let pb = crop_bgra_or_scale(&frame, src_rect, w, h, fmt, &mut scaler);
            if pb.is_null() {
                return;
            }
            let surf = cv::iosurface(pb);
            if surf.is_null() {
                cv::release(pb);
                return;
            }
            cf::retain(surf);
            cv::release(pb);

            let full_rect = CGRect {
                origin: CGPoint { x: 0.0, y: 0.0 },
                size: CGSize { width: w as f64, height: h as f64 },
            };
            let upd = make_update(vec![full_rect], 0);
            let disp_time = host_time_ns();

            if let Some(q) = dq {
                let surf_u = surf as u64;
                let upd_u = upd as u64;
                let r_flag = run_cb.clone();
                util::run_on(q, move || {
                    if r_flag.load(Ordering::SeqCst) && handler != 0 {
                        util::call_block(handler, &[FRAME_STATUS_COMPLETE as u64, disp_time, surf_u, upd_u]);
                    }
                    cf::release(surf_u as CFTypeRef);
                    cf::release(upd_u as CFTypeRef);
                });
            } else if rl_hub != 0 {
                let hub = unsafe { &*(rl_hub as *const RlHub) };
                {
                    let mut q = lock(&hub.queue);
                    // Bound pending frames if runloop isn't being pumped yet.
                    while q.len() >= 4 {
                        if let Some(old) = q.pop_front() {
                            if !old.surface.is_null() {
                                cf::release(old.surface);
                            }
                            if !old.update.is_null() {
                                cf::release(old.update);
                            }
                        }
                    }
                    q.push_back(PendingRlFrame {
                        status: FRAME_STATUS_COMPLETE,
                        display_time: disp_time,
                        surface: surf,
                        update: upd,
                    });
                }
                signal_rl_source(rl_source as CFTypeRef, hub);
            } else {
                cf::release(surf);
                cf::release(upd);
            }
        }),
    ) {
        Ok(c) => c,
        Err(_) => {
            running.store(false, Ordering::SeqCst);
            return 1000;
        }
    };

    lock(&s.b).cap = Some(cap);
    0
}

pub unsafe extern "C" fn CGDisplayStreamStop(stream: CFTypeRef) -> i32 {
    let Some(s) = obj::get::<DisplayStreamObj>(stream, dstream_tid()) else {
        return 1002;
    };
    let (was_running, cap, dq, handler, rl_source, rl_hub) = {
        let mut b = lock(&s.b);
        let was = b.running.swap(false, Ordering::SeqCst);
        (was, b.cap.take(), b.dispatch_queue, b.handler, b.rl_source as usize, b.rl_hub as usize)
    };
    drop(cap);
    if !was_running {
        return 1000;
    }
    let now = host_time_ns();
    if let Some(q) = dq {
        if handler != 0 {
            util::run_on(q, move || {
                util::call_block(handler, &[FRAME_STATUS_STOPPED as u64, now, 0, 0]);
            });
        }
    } else if rl_hub != 0 {
        let hub = unsafe { &*(rl_hub as *const RlHub) };
        lock(&hub.queue).push_back(PendingRlFrame {
            status: FRAME_STATUS_STOPPED,
            display_time: now,
            surface: std::ptr::null(),
            update: std::ptr::null(),
        });
        signal_rl_source(rl_source as CFTypeRef, hub);
    }
    0
}

pub unsafe extern "C" fn CGDisplayStreamUpdateGetRects(
    update: CFTypeRef,
    rect_type: i32,
    rect_count: *mut usize,
) -> *const CGRect {
    let Some(u) = obj::get::<DisplayStreamUpdate>(update, update_tid()) else {
        if !rect_count.is_null() {
            *rect_count = 0;
        }
        return std::ptr::null();
    };
    // rect_type 1 = MovedRects (none moved); 0 = Refreshed, 2 = Dirty, 3 = ReducedDirty
    if rect_type == 1 || u.rects.is_empty() {
        if !rect_count.is_null() {
            *rect_count = 0;
        }
        return std::ptr::null();
    }
    if !rect_count.is_null() {
        *rect_count = u.rects.len();
    }
    u.rects.as_ptr()
}

pub unsafe extern "C" fn CGDisplayStreamUpdateCreateMergedUpdate(
    first: CFTypeRef,
    second: CFTypeRef,
) -> CFTypeRef {
    let mut rects = Vec::new();
    let mut dropped = 0usize;
    if let Some(a) = obj::get::<DisplayStreamUpdate>(first, update_tid()) {
        rects.extend_from_slice(&a.rects);
        dropped += a.dropped;
    }
    if let Some(b) = obj::get::<DisplayStreamUpdate>(second, update_tid()) {
        for r in &b.rects {
            if !rects.contains(r) {
                rects.push(*r);
            }
        }
        dropped += b.dropped;
    }
    make_update(rects, dropped)
}

pub unsafe extern "C" fn CGDisplayStreamUpdateGetMovedRectsDelta(
    _update: CFTypeRef,
    dx: *mut f64,
    dy: *mut f64,
) {
    if !dx.is_null() {
        *dx = 0.0;
    }
    if !dy.is_null() {
        *dy = 0.0;
    }
}

pub unsafe extern "C" fn CGDisplayStreamUpdateGetDropCount(update: CFTypeRef) -> usize {
    obj::get::<DisplayStreamUpdate>(update, update_tid()).map(|u| u.dropped).unwrap_or(0)
}

// ------------------------------------------------------------------ Tests

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frameworks::iokit;
    use crate::frameworks::mediaplayer::dbus::{self, Conn, Msg, R, V};
    use std::io::{BufRead, BufReader};
    use std::process::{Child, Command, Stdio};
    use std::sync::atomic::AtomicUsize;

    #[repr(C)]
    struct RawBlockDesc {
        reserved: u64,
        size: u64,
    }
    #[repr(C)]
    struct RawBlock {
        isa: *const u8,
        flags: i32,
        reserved: i32,
        invoke: usize,
        desc: *const RawBlockDesc,
        tag: u64,
    }
    static RAW_DESC: RawBlockDesc = RawBlockDesc {
        reserved: 0,
        size: std::mem::size_of::<RawBlock>() as u64,
    };

    fn stack_block(invoke: usize, tag: u64) -> RawBlock {
        RawBlock {
            isa: &crate::frameworks::blocks::NS_GLOBAL,
            flags: 1 << 28, // IS_GLOBAL
            reserved: 0,
            invoke,
            desc: &RAW_DESC,
            tag,
        }
    }

    struct PrivateBus {
        addr: String,
        child: Child,
    }
    impl PrivateBus {
        fn spawn() -> Option<Self> {
            let mut child = Command::new("dbus-daemon")
                .args(["--session", "--nofork", "--print-address"])
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .spawn()
                .ok()?;
            let out = child.stdout.take()?;
            let mut line = String::new();
            BufReader::new(out).read_line(&mut line).ok()?;
            let addr = line.trim().to_string();
            if addr.is_empty() {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
            Some(Self { addr, child })
        }
    }
    impl Drop for PrivateBus {
        fn drop(&mut self) {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }

    #[test]
    fn symbols_and_objc_classes_resolve() {
        ensure();
        for cls_name in [
            "SCShareableContent",
            "SCShareableContentInfo",
            "SCDisplay",
            "SCWindow",
            "SCRunningApplication",
            "SCContentFilter",
            "SCStreamConfiguration",
            "SCStream",
            "SCScreenshotManager",
            "SCContentSharingPicker",
            "SCContentSharingPickerConfiguration",
        ] {
            let sym = format!("_OBJC_CLASS_$_{cls_name}");
            let addr = crate::frameworks::resolve(&sym).unwrap_or(0);
            assert_ne!(addr, 0, "{sym} must resolve");
            assert_eq!(addr, util::cls(cls_name));
        }

        for sym in [
            "_SCStreamErrorDomain",
            "_SCStreamFrameInfoStatus",
            "_SCStreamFrameInfoDisplayTime",
            "_SCStreamFrameInfoScaleFactor",
            "_SCStreamFrameInfoContentScale",
            "_SCStreamFrameInfoContentRect",
            "_SCStreamFrameInfoDirtyRects",
            "_SCStreamFrameInfoScreenRect",
            "_SCStreamFrameInfoBoundingRect",
            "_SCStreamFrameInfoPresenterOverlayContentRect",
            "_CGDisplayStreamCreate",
            "_CGDisplayStreamCreateWithDispatchQueue",
            "_CGDisplayStreamStart",
            "_CGDisplayStreamStop",
            "_CGDisplayStreamGetRunLoopSource",
            "_CGDisplayStreamUpdateGetRects",
            "_CGDisplayStreamUpdateCreateMergedUpdate",
            "_kCGDisplayStreamColorSpace",
            "_kCGDisplayStreamDestinationRect",
            "_kCGDisplayStreamMinimumFrameTime",
            "_kCGDisplayStreamPreserveAspectRatio",
            "_kCGDisplayStreamShowCursor",
        ] {
            assert!(crate::frameworks::resolve(sym).is_some(), "{sym} must resolve");
        }

        // SystemConfiguration symbols must NOT be hijacked by screencapture::resolve.
        assert!(resolve("_SCNetworkReachabilityCreateWithName").is_none());
        assert!(resolve("_SCDynamicStoreCreate").is_none());
    }

    extern "C" {
        fn pipe(fds: *mut i32) -> i32;
        fn read(fd: i32, buf: *mut c_void, count: usize) -> isize;
        fn write(fd: i32, buf: *const c_void, count: usize) -> isize;
        fn close(fd: i32) -> i32;
    }

    #[test]
    fn portal_screencast_handshake_over_private_dbus() {
        if dbus::api().is_none() {
            eprintln!("SKIP portal test: libdbus-1 not installed");
            return;
        }
        let Some(bus) = PrivateBus::spawn() else {
            eprintln!("SKIP portal test: dbus-daemon not installed");
            return;
        };

        // Create a real unix pipe so the mock portal passes read-end fd via OpenPipeWireRemote.
        let mut fds = [-1i32; 2];
        assert_eq!(unsafe { pipe(fds.as_mut_ptr()) }, 0);
        let magic = b"PWREMOTE";
        assert_eq!(unsafe { write(fds[1], magic.as_ptr() as *const c_void, magic.len()) }, 8);

        let srv_addr = bus.addr.clone();
        let remote_fd = fds[0];
        let closed_sessions = Arc::new(AtomicUsize::new(0));
        let closed_w = closed_sessions.clone();
        let stop_srv = Arc::new(AtomicBool::new(false));
        let stop_w = stop_srv.clone();
        let ready = Arc::new(AtomicBool::new(false));
        let ready_w = ready.clone();

        let srv_thread = std::thread::spawn(move || {
            let conn = Conn::open(Some(&srv_addr)).expect("open mock portal conn");
            assert!(conn.request_name("org.freedesktop.portal.Desktop").expect("own portal name"));
            let sess_path = "/org/freedesktop/portal/desktop/session/mock/s1".to_string();

            conn.set_handler(Box::new(move |c: &Conn, m: &Msg| -> bool {
                if m.kind() != dbus::TYPE_METHOD_CALL {
                    return false;
                }
                let iface = m.interface();
                let mem = m.member();
                if iface == "org.freedesktop.portal.Session" && mem == "Close" {
                    closed_w.fetch_add(1, Ordering::SeqCst);
                    c.reply(m, &[]);
                    return true;
                }
                if iface != "org.freedesktop.portal.ScreenCast" {
                    return false;
                }
                let find_tok = |args: &[R], idx: usize| -> String {
                    if let Some(R::Dict(d)) = args.get(idx) {
                        for (k, v) in d {
                            if k == "handle_token" {
                                let mut cur = v;
                                while let R::Variant(inner) = cur {
                                    cur = inner;
                                }
                                if let R::Str(s) = cur {
                                    return s.clone();
                                }
                            }
                        }
                    }
                    "tok".into()
                };
                let args = m.args();
                match mem.as_str() {
                    "CreateSession" => {
                        let tok = find_tok(&args, 0);
                        let rpath = format!("/org/freedesktop/portal/desktop/request/mock/{tok}");
                        c.reply(m, &[V::Obj(rpath.clone())]);
                        c.signal(
                            &rpath,
                            "org.freedesktop.portal.Request",
                            "Response",
                            &[
                                V::U32(0),
                                V::Dict(vec![("session_handle".into(), V::Str(sess_path.clone()))]),
                            ],
                        );
                        true
                    }
                    "SelectSources" => {
                        let tok = find_tok(&args, 1);
                        let rpath = format!("/org/freedesktop/portal/desktop/request/mock/{tok}");
                        c.reply(m, &[V::Obj(rpath.clone())]);
                        c.signal(
                            &rpath,
                            "org.freedesktop.portal.Request",
                            "Response",
                            &[V::U32(0), V::Dict(Vec::new())],
                        );
                        true
                    }
                    "Start" => {
                        let tok = find_tok(&args, 2);
                        let rpath = format!("/org/freedesktop/portal/desktop/request/mock/{tok}");
                        c.reply(m, &[V::Obj(rpath.clone())]);
                        let stream_entry = V::Struct(vec![
                            V::U32(77),
                            V::Dict(vec![("size".into(), V::Struct(vec![V::I32(1280), V::I32(720)]))]),
                        ]);
                        let streams = V::TypedArray("(ua{sv})".into(), vec![stream_entry]);
                        c.signal(
                            &rpath,
                            "org.freedesktop.portal.Request",
                            "Response",
                            &[
                                V::U32(0),
                                V::Dict(vec![("streams".into(), streams)]),
                            ],
                        );
                        true
                    }
                    "OpenPipeWireRemote" => {
                        c.reply(m, &[V::Fd(remote_fd)]);
                        true
                    }
                    _ => false,
                }
            }));

            ready_w.store(true, Ordering::SeqCst);
            while !stop_w.load(Ordering::SeqCst) {
                conn.pump(15);
            }
        });

        while !ready.load(Ordering::SeqCst) {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }

        portal::set_portal_bus_for_test(Some(bus.addr.clone()));
        let sess_res = portal::PortalSession::negotiate(portal::SOURCE_MONITOR, true);
        portal::set_portal_bus_for_test(None);

        let mut sess = sess_res.expect("PortalSession::negotiate must succeed");
        assert_eq!(sess.node_id, 77);
        assert_eq!(sess.size, Some((1280, 720)));
        let got_fd = sess.take_fd().expect("must receive PipeWire remote fd");
        let mut rbuf = [0u8; 8];
        assert_eq!(unsafe { read(got_fd, rbuf.as_mut_ptr() as *mut c_void, 8) }, 8);
        assert_eq!(&rbuf, magic);
        unsafe { close(got_fd) };

        // Dropping PortalSession sends org.freedesktop.portal.Session.Close.
        drop(sess);
        let t0 = std::time::Instant::now();
        while closed_sessions.load(Ordering::SeqCst) == 0 && t0.elapsed().as_millis() < 1000 {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert_eq!(closed_sessions.load(Ordering::SeqCst), 1);

        stop_srv.store(true, Ordering::SeqCst);
        let _ = srv_thread.join();
        unsafe {
            close(fds[0]);
            close(fds[1]);
        }
    }

    static SHARE_CONTENT: Mutex<u64> = Mutex::new(0);
    extern "C" fn on_share_content(_blk: *mut RawBlock, content: u64, err: u64) {
        assert_eq!(err, 0);
        util::retain(content);
        *lock(&SHARE_CONTENT) = content;
    }

    static STREAM_ERR: Mutex<Option<u64>> = Mutex::new(None);
    extern "C" fn on_stream_err(_blk: *mut RawBlock, err: u64) {
        *lock(&STREAM_ERR) = Some(err);
    }

    static SC_FRAMES: Mutex<Vec<(usize, usize, u8)>> = Mutex::new(Vec::new());
    extern "C" fn test_sc_output(_this: u64, _s: u64, _stream: u64, sbuf: u64, ty: i64) {
        if ty != OUTPUT_SCREEN || sbuf == 0 {
            return;
        }
        unsafe {
            let pb = sample::CMSampleBufferGetImageBuffer(sbuf as CFTypeRef);
            assert!(!pb.is_null(), "sample buffer must wrap a CVPixelBuffer");
            let surf = cv::iosurface(pb);
            assert!(!surf.is_null(), "CVPixelBuffer must be IOSurface-backed");
            let view = iokit::bytes_of(surf).expect("IOSurface must have mapped memory");
            let px0 = *view.ptr;

            // Check SCStreamFrameInfoStatus attachment == 0 (Complete).
            let arr = sample::CMSampleBufferGetSampleAttachmentsArray(sbuf as CFTypeRef, 0);
            assert!(!arr.is_null());
            let dict = bridge::arr_get(arr, 0);
            let k = bridge::str_new("SCStreamFrameInfoStatus", false);
            let st = bridge::num_as_i64(bridge::dict_get(dict, k));
            cf::release(k);
            assert_eq!(st, Some(0));

            lock(&SC_FRAMES).push((view.width, view.height, px0));
        }
    }

    static SHOT_SB: Mutex<u64> = Mutex::new(0);
    extern "C" fn on_shot_sb(_blk: *mut RawBlock, sb: u64, err: u64) {
        assert_eq!(err, 0);
        cf::retain(sb as CFTypeRef);
        *lock(&SHOT_SB) = sb;
    }

    static SHOT_IMG: Mutex<u64> = Mutex::new(0);
    extern "C" fn on_shot_img(_blk: *mut RawBlock, img: u64, err: u64) {
        assert_eq!(err, 0);
        cf::retain(img as CFTypeRef);
        *lock(&SHOT_IMG) = img;
    }

    #[test]
    fn scstream_and_screenshot_deliver_iosurface_backed_sample_buffers() {
        crate::frameworks::tsd::ensure();
        ensure();
        backend::force_null();

        static OUT_CLS: OnceLock<u64> = OnceLock::new();
        let out_cls = *OUT_CLS.get_or_init(|| {
            def_class(
                "ObuntuTestSCOutput",
                "NSObject",
                &[(false, "stream:didOutputSampleBuffer:ofType:", test_sc_output as Imp, "v@:@@q")],
            )
        });

        // 1. Enumerate SCShareableContent.
        *lock(&SHARE_CONTENT) = 0;
        let b_share = stack_block(on_share_content as usize, 0);
        util::send(
            util::cls("SCShareableContent"),
            "getShareableContentWithCompletionHandler:",
            &[&b_share as *const RawBlock as u64],
        );
        let t0 = std::time::Instant::now();
        while *lock(&SHARE_CONTENT) == 0 && t0.elapsed().as_millis() < 1500 {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let content = *lock(&SHARE_CONTENT);
        assert_ne!(content, 0);
        let displays = util::array_items(util::send(content, "displays", &[]));
        assert!(!displays.is_empty(), "must report at least 1 SCDisplay");
        let disp0 = displays[0];
        assert!(util::send(disp0, "width", &[]) as i64 >= 640);

        // 2. Build SCContentFilter and SCStreamConfiguration (160x90 BGRA @ 60fps).
        let filt = util::send(
            util::send(util::cls("SCContentFilter"), "alloc", &[]),
            "initWithDisplay:excludingWindows:",
            &[disp0, util::ns_array(&[])],
        );
        let cfg = util::send(util::cls("SCStreamConfiguration"), "new", &[]);
        util::send(cfg, "setWidth:", &[160]);
        util::send(cfg, "setHeight:", &[90]);
        util::send(cfg, "setPixelFormat:", &[cv::PF_BGRA as u64]);

        // 3. Start SCStream and verify IOSurface-backed CMSampleBuffers arrive.
        let stream = util::send(
            util::send(util::cls("SCStream"), "alloc", &[]),
            "initWithFilter:configuration:delegate:",
            &[filt, cfg, 0],
        );
        let delegate = util::send(out_cls, "new", &[]);
        let mut err_ptr: u64 = 0;
        let ok = util::send(
            stream,
            "addStreamOutput:type:sampleHandlerQueue:error:",
            &[delegate, OUTPUT_SCREEN as u64, 0, &mut err_ptr as *mut u64 as u64],
        );
        assert_eq!(ok & 0xff, 1);
        assert_eq!(err_ptr, 0);

        lock(&SC_FRAMES).clear();
        *lock(&STREAM_ERR) = None;
        let b_start = stack_block(on_stream_err as usize, 0);
        util::send(stream, "startCaptureWithCompletionHandler:", &[&b_start as *const RawBlock as u64]);

        let t1 = std::time::Instant::now();
        while lock(&SC_FRAMES).len() < 3 && t1.elapsed().as_millis() < 2000 {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert_eq!(*lock(&STREAM_ERR), Some(0));
        let frames = lock(&SC_FRAMES).clone();
        assert!(frames.len() >= 3, "expected >= 3 SCStream frames, got {}", frames.len());
        assert_eq!(frames[0].0, 160);
        assert_eq!(frames[0].1, 90);

        *lock(&STREAM_ERR) = None;
        let b_stop = stack_block(on_stream_err as usize, 0);
        util::send(stream, "stopCaptureWithCompletionHandler:", &[&b_stop as *const RawBlock as u64]);
        let t2 = std::time::Instant::now();
        while lock(&STREAM_ERR).is_none() && t2.elapsed().as_millis() < 1000 {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert_eq!(*lock(&STREAM_ERR), Some(0));

        // 4. Test SCScreenshotManager (both CMSampleBuffer and CGImage).
        *lock(&SHOT_SB) = 0;
        let b_sb = stack_block(on_shot_sb as usize, 0);
        util::send(
            util::cls("SCScreenshotManager"),
            "captureSampleBufferWithFilter:configuration:completionHandler:",
            &[filt, cfg, &b_sb as *const RawBlock as u64],
        );
        let t3 = std::time::Instant::now();
        while *lock(&SHOT_SB) == 0 && t3.elapsed().as_millis() < 1500 {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let sbuf = *lock(&SHOT_SB) as CFTypeRef;
        assert!(!sbuf.is_null());
        let pb = unsafe { sample::CMSampleBufferGetImageBuffer(sbuf) };
        assert_eq!(cv::width(pb), 160);
        assert_eq!(cv::height(pb), 90);
        assert!(!cv::iosurface(pb).is_null());
        cf::release(sbuf);

        *lock(&SHOT_IMG) = 0;
        let b_img = stack_block(on_shot_img as usize, 0);
        util::send(
            util::cls("SCScreenshotManager"),
            "captureImageWithFilter:configuration:completionHandler:",
            &[filt, cfg, &b_img as *const RawBlock as u64],
        );
        let t4 = std::time::Instant::now();
        while *lock(&SHOT_IMG) == 0 && t4.elapsed().as_millis() < 1500 {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let img = *lock(&SHOT_IMG) as CFTypeRef;
        assert!(!img.is_null());
        let body = image::image_body(img).expect("must be a real CGImage");
        assert_eq!((body.w, body.h), (160, 90));
        cf::release(img);

        util::release(delegate);
        util::release(stream);
        util::release(cfg);
        util::release(filt);
        util::release(content);
    }

    static DS_SURFACES: Mutex<Vec<(usize, usize, usize)>> = Mutex::new(Vec::new());
    static DS_STOPPED: AtomicBool = AtomicBool::new(false);

    extern "C" fn on_ds_frame(
        _blk: *mut RawBlock,
        status: i32,
        _disp_time: u64,
        surface: CFTypeRef,
        update: CFTypeRef,
    ) {
        if status == FRAME_STATUS_STOPPED {
            DS_STOPPED.store(true, Ordering::SeqCst);
            return;
        }
        if status == FRAME_STATUS_COMPLETE && !surface.is_null() {
            let view = iokit::bytes_of(surface).expect("valid IOSurface");
            let mut n_rects = 0usize;
            let rects = unsafe { CGDisplayStreamUpdateGetRects(update, 2, &mut n_rects) };
            assert!(!rects.is_null() && n_rects == 1);
            let r = unsafe { *rects };
            assert_eq!((r.size.width as usize, r.size.height as usize), (view.width, view.height));
            lock(&DS_SURFACES).push((view.width, view.height, n_rects));
        }
    }

    #[test]
    fn cg_display_stream_delivers_iosurfaces_and_dirty_rects() {
        crate::frameworks::tsd::ensure();
        ensure();

        lock(&DS_SURFACES).clear();
        DS_STOPPED.store(false, Ordering::SeqCst);
        let blk = stack_block(on_ds_frame as usize, 0);

        unsafe {
            let ds = CGDisplayStreamCreateWithDispatchQueue(
                display::CGMainDisplayID(),
                128,
                72,
                cv::PF_BGRA as i32,
                std::ptr::null(),
                0,
                &blk as *const RawBlock as *mut u8,
            );
            assert!(!ds.is_null());
            assert_eq!(cf::type_id(ds), CGDisplayStreamGetTypeID());
            assert_eq!(CGDisplayStreamStart(ds), 0);

            let t0 = std::time::Instant::now();
            while lock(&DS_SURFACES).len() < 2 && t0.elapsed().as_millis() < 1500 {
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            assert!(lock(&DS_SURFACES).len() >= 2);
            assert_eq!(lock(&DS_SURFACES)[0], (128, 72, 1));

            assert_eq!(CGDisplayStreamStop(ds), 0);
            let t1 = std::time::Instant::now();
            while !DS_STOPPED.load(Ordering::SeqCst) && t1.elapsed().as_millis() < 1000 {
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            assert!(DS_STOPPED.load(Ordering::SeqCst));
            cf::release(ds);

            // RunLoop-backed CGDisplayStreamCreate produces a valid CFRunLoopSourceRef.
            let ds_rl = CGDisplayStreamCreate(
                display::CGMainDisplayID(),
                64,
                64,
                cv::PF_BGRA as i32,
                std::ptr::null(),
                &blk as *const RawBlock as *mut u8,
            );
            assert!(!ds_rl.is_null());
            assert!(!CGDisplayStreamGetRunLoopSource(ds_rl).is_null());
            cf::release(ds_rl);
        }
    }
}
