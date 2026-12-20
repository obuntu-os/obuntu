//! CoreVideo (`CVDisplayLink`, `CVPixelBuffer`, `IOSurface` backing) and QuartzCore
//! `CADisplayLink` ObjC class for 60Hz frame pacing and GPU/video surface interop.

use crate::ca_animation::CACurrentMediaTime;
use obuntu_abi_darwin::runloop::{
    cf_absolute_time_now, cf_runloop_add_timer, cf_runloop_get_current, cf_runloop_remove_timer,
    cf_runloop_timer_create, cf_runloop_timer_invalidate, cf_runloop_wake_up,
};
use obuntu_abi_objc::runtime::{
    class_addMethod, class_add_class_method, class_createInstance, is_objc_instance,
    objc_allocateClassPair, objc_getClass, objc_msgSend, objc_registerClassPair, object_getClass,
    ObjcClass,
};
use obuntu_abi_objc::selector::intern_sel;
use std::collections::HashMap;
use std::ffi::{c_char, c_void, CString};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::thread::JoinHandle;
use std::time::Duration;

// --- CoreVideo ABI Types ---

pub type CVReturn = i32;
pub const K_CV_RETURN_SUCCESS: CVReturn = 0;
pub const K_CV_RETURN_ERROR: CVReturn = -6660;
pub const K_CV_RETURN_INVALID_ARGUMENT: CVReturn = -6661;
pub const K_CV_RETURN_DISPLAY_LINK_ALREADY_RUNNING: CVReturn = -6671;
pub const K_CV_RETURN_DISPLAY_LINK_NOT_RUNNING: CVReturn = -6672;

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct CVSMPTETime {
    pub subframes: i16,
    pub subframe_divisor: i16,
    pub counter: u32,
    pub time_type: u32,
    pub flags: u32,
    pub hours: i16,
    pub minutes: i16,
    pub seconds: i16,
    pub frames: i16,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct CVTimeStamp {
    pub version: u32,
    pub video_time_scale: i32,
    pub video_time: i64,
    pub host_time: u64,
    pub rate_scalar: f64,
    pub video_refresh_period: i64,
    pub smpte_time: CVSMPTETime,
    pub flags: u64,
    pub reserved: u64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct CVTime {
    pub time_value: i64,
    pub time_scale: i32,
    pub flags: i32,
}

pub type CVDisplayLinkOutputCallback = extern "C" fn(
    display_link: *mut c_void,
    in_now: *const CVTimeStamp,
    in_output_time: *const CVTimeStamp,
    flags_in: u64,
    flags_out: *mut u64,
    user_info: *mut c_void,
) -> CVReturn;

const K_CV_TIME_STAMP_VIDEO_HOST_TIME_VALID: u64 = 0x3;
const K_CV_TIME_STAMP_RATE_SCALAR_VALID: u64 = 0x10;
const K_CV_TIME_STAMP_VIDEO_REFRESH_PERIOD_VALID: u64 = 0x8;

fn make_cv_timestamp_at(frame_idx: i64, host_ns: u64) -> CVTimeStamp {
    CVTimeStamp {
        version: 0,
        video_time_scale: 60000,
        video_time: frame_idx * 1000,
        host_time: host_ns,
        rate_scalar: 1.0,
        video_refresh_period: 1000, // 1000 / 60000 = 1/60 s
        smpte_time: CVSMPTETime::default(),
        flags: K_CV_TIME_STAMP_VIDEO_HOST_TIME_VALID
            | K_CV_TIME_STAMP_RATE_SCALAR_VALID
            | K_CV_TIME_STAMP_VIDEO_REFRESH_PERIOD_VALID,
        reserved: 0,
    }
}

fn make_cv_timestamp(frame_idx: i64) -> CVTimeStamp {
    make_cv_timestamp_at(frame_idx, obuntu_abi_darwin::mach_ipc::mach_absolute_time())
}

// --- CVDisplayLink ---

struct DisplayLinkShared {
    running: AtomicBool,
    stop_signal: (Mutex<bool>, Condvar),
    callback: Mutex<(Option<CVDisplayLinkOutputCallback>, usize)>,
}

pub struct CVDisplayLink {
    pub display_id: u32,
    refcount: AtomicUsize,
    shared: Arc<DisplayLinkShared>,
    worker: Mutex<Option<JoinHandle<()>>>,
}

impl CVDisplayLink {
    fn new(display_id: u32) -> Self {
        Self {
            display_id,
            refcount: AtomicUsize::new(1),
            shared: Arc::new(DisplayLinkShared {
                running: AtomicBool::new(false),
                stop_signal: (Mutex::new(false), Condvar::new()),
                callback: Mutex::new((None, 0)),
            }),
            worker: Mutex::new(None),
        }
    }

    fn stop_internal(&self) -> bool {
        if !self.shared.running.swap(false, Ordering::SeqCst) {
            return false;
        }
        {
            let mut stopped = self.shared.stop_signal.0.lock().unwrap();
            *stopped = true;
            self.shared.stop_signal.1.notify_all();
        }
        if let Some(handle) = self.worker.lock().unwrap().take() {
            let _ = handle.join();
        }
        true
    }
}

#[allow(non_snake_case)]
pub extern "C" fn CVDisplayLinkCreateWithCGDisplay(
    display_id: u32,
    display_link_out: *mut *mut c_void,
) -> CVReturn {
    if display_link_out.is_null() {
        return K_CV_RETURN_INVALID_ARGUMENT;
    }
    let dl = Box::into_raw(Box::new(CVDisplayLink::new(display_id))) as *mut c_void;
    unsafe { *display_link_out = dl };
    K_CV_RETURN_SUCCESS
}

#[allow(non_snake_case)]
pub extern "C" fn CVDisplayLinkCreateWithActiveCGDisplays(
    display_link_out: *mut *mut c_void,
) -> CVReturn {
    CVDisplayLinkCreateWithCGDisplay(1, display_link_out)
}

#[allow(non_snake_case)]
pub extern "C" fn CVDisplayLinkSetOutputCallback(
    display_link: *mut c_void,
    callback: Option<CVDisplayLinkOutputCallback>,
    user_info: *mut c_void,
) -> CVReturn {
    if display_link.is_null() {
        return K_CV_RETURN_INVALID_ARGUMENT;
    }
    let dl = unsafe { &*(display_link as *const CVDisplayLink) };
    let mut cb = dl.shared.callback.lock().unwrap();
    *cb = (callback, user_info as usize);
    K_CV_RETURN_SUCCESS
}

#[allow(non_snake_case)]
pub extern "C" fn CVDisplayLinkStart(display_link: *mut c_void) -> CVReturn {
    if display_link.is_null() {
        return K_CV_RETURN_INVALID_ARGUMENT;
    }
    let dl = unsafe { &*(display_link as *const CVDisplayLink) };
    if dl.shared.running.swap(true, Ordering::SeqCst) {
        return K_CV_RETURN_DISPLAY_LINK_ALREADY_RUNNING;
    }
    {
        let mut stopped = dl.shared.stop_signal.0.lock().unwrap();
        *stopped = false;
    }
    let shared = Arc::clone(&dl.shared);
    let link_addr = display_link as usize;
    let handle = std::thread::Builder::new()
        .name("cv-display-link".into())
        .spawn(move || {
            let _ = obuntu_abi_darwin::gs_tls::ensure_darwin_gs_tls();
            let interval = Duration::from_micros(16_667);
            let mut frame: i64 = 0;
            if std::env::var_os("OBUNTU_MAC_TRACE_METAL").is_some() {
                eprintln!("[cv-displaylink] started link={link_addr:#x}");
            }
            loop {
                if !shared.running.load(Ordering::Acquire) {
                    break;
                }
                let (cb_opt, user_addr) = *shared.callback.lock().unwrap();
                if let Some(cb) = cb_opt {
                    let now_ns = obuntu_abi_darwin::mach_ipc::mach_absolute_time();
                    let now_ts = make_cv_timestamp_at(frame, now_ns);
                    let out_ts = make_cv_timestamp_at(frame + 1, now_ns.saturating_add(16_666_667));
                    let mut flags_out: u64 = 0;
                    if frame < 3 && std::env::var_os("OBUNTU_MAC_TRACE_METAL").is_some() {
                        eprintln!("[cv-displaylink] tick#{frame} link={link_addr:#x} cb={:#x}", cb as usize);
                    }
                    let _ = cb(
                        link_addr as *mut c_void,
                        &now_ts,
                        &out_ts,
                        0,
                        &mut flags_out,
                        user_addr as *mut c_void,
                    );
                }
                frame += 1;
                let guard = shared.stop_signal.0.lock().unwrap();
                if *guard || !shared.running.load(Ordering::Acquire) {
                    break;
                }
                let _ = shared.stop_signal.1.wait_timeout(guard, interval);
            }
        });
    match handle {
        Ok(h) => {
            *dl.worker.lock().unwrap() = Some(h);
            K_CV_RETURN_SUCCESS
        }
        Err(_) => {
            dl.shared.running.store(false, Ordering::SeqCst);
            K_CV_RETURN_ERROR
        }
    }
}

#[allow(non_snake_case)]
pub extern "C" fn CVDisplayLinkStop(display_link: *mut c_void) -> CVReturn {
    if display_link.is_null() {
        return K_CV_RETURN_INVALID_ARGUMENT;
    }
    let dl = unsafe { &*(display_link as *const CVDisplayLink) };
    if dl.stop_internal() {
        K_CV_RETURN_SUCCESS
    } else {
        K_CV_RETURN_DISPLAY_LINK_NOT_RUNNING
    }
}

#[allow(non_snake_case)]
pub extern "C" fn CVDisplayLinkIsRunning(display_link: *mut c_void) -> bool {
    if display_link.is_null() {
        return false;
    }
    let dl = unsafe { &*(display_link as *const CVDisplayLink) };
    dl.shared.running.load(Ordering::Acquire)
}

#[allow(non_snake_case)]
pub extern "C" fn CVDisplayLinkRetain(display_link: *mut c_void) -> *mut c_void {
    if !display_link.is_null() {
        unsafe { (*(display_link as *const CVDisplayLink)).refcount.fetch_add(1, Ordering::Relaxed) };
    }
    display_link
}

#[allow(non_snake_case)]
pub extern "C" fn CVDisplayLinkRelease(display_link: *mut c_void) {
    if display_link.is_null() {
        return;
    }
    let dl = unsafe { &*(display_link as *const CVDisplayLink) };
    if dl.refcount.fetch_sub(1, Ordering::AcqRel) <= 1 {
        dl.stop_internal();
        drop(unsafe { Box::from_raw(display_link as *mut CVDisplayLink) });
    }
}

#[allow(non_snake_case)]
pub extern "C" fn CVDisplayLinkGetNominalOutputVideoRefreshPeriod(_display_link: *mut c_void) -> CVTime {
    CVTime { time_value: 1000, time_scale: 60000, flags: 0 }
}

#[allow(non_snake_case)]
pub extern "C" fn CVDisplayLinkGetActualOutputVideoRefreshPeriod(_display_link: *mut c_void) -> f64 {
    1.0 / 60.0
}

#[allow(non_snake_case)]
pub extern "C" fn CVDisplayLinkGetCurrentCGDisplay(display_link: *mut c_void) -> u32 {
    if display_link.is_null() {
        return 1;
    }
    let dl = unsafe { &*(display_link as *const CVDisplayLink) };
    if dl.display_id != 0 { dl.display_id } else { 1 }
}

#[allow(non_snake_case)]
pub extern "C" fn CVDisplayLinkSetCurrentCGDisplay(display_link: *mut c_void, display_id: u32) -> i32 {
    if !display_link.is_null() {
        let dl = unsafe { &mut *(display_link as *mut CVDisplayLink) };
        dl.display_id = if display_id != 0 { display_id } else { 1 };
    }
    0
}

#[allow(non_snake_case)]
pub extern "C" fn CVDisplayLinkGetCurrentTime(_display_link: *mut c_void, out_time: *mut CVTimeStamp) -> i32 {
    if !out_time.is_null() {
        let now_s = CACurrentMediaTime();
        let frame = (now_s * 60.0) as i64;
        unsafe { *out_time = make_cv_timestamp(frame); }
    }
    0
}

// --- CVPixelBuffer & IOSurface Backing ---

#[repr(C)]
#[derive(Debug)]
pub struct IOSurfaceHandle {
    pub width: usize,
    pub height: usize,
    pub bytes_per_row: usize,
    pub pixel_format: u32,
    pub base_address: *mut u8,
}

pub struct CVPixelBuffer {
    pub width: usize,
    pub height: usize,
    pub bytes_per_row: usize,
    pub pixel_format: u32,
    pub data: Vec<u8>,
    pub io_surface: Box<IOSurfaceHandle>,
    lock_count: AtomicUsize,
    refcount: AtomicUsize,
}

fn bytes_per_pixel_for_format(pixel_format: u32) -> usize {
    match pixel_format {
        0x4C30_3038 => 1, // kCVPixelFormatType_OneComponent8 ('L008')
        0x3243_3038 => 2, // kCVPixelFormatType_TwoComponent8 ('2C08')
        24 => 3,          // kCVPixelFormatType_24RGB
        0x5247_6841 => 8, // kCVPixelFormatType_64RGBAHalf ('RGhA')
        0x5247_6641 => 16, // kCVPixelFormatType_128RGBAFloat ('RGfA')
        _ => 4,           // BGRA8 / RGBA8 / ARGB8 default
    }
}

#[allow(non_snake_case)]
pub extern "C" fn CVPixelBufferCreate(
    _allocator: *const c_void,
    width: usize,
    height: usize,
    pixel_format_type: u32,
    _pixel_buffer_attributes: *const c_void,
    pixel_buffer_out: *mut *mut c_void,
) -> CVReturn {
    if pixel_buffer_out.is_null() || width == 0 || height == 0 {
        return K_CV_RETURN_INVALID_ARGUMENT;
    }
    let bpp = bytes_per_pixel_for_format(pixel_format_type);
    // Align bytes_per_row to 16 bytes (Apple IOSurface/CoreVideo convention).
    let raw_row = width.saturating_mul(bpp);
    let bytes_per_row = (raw_row + 15) & !15;
    let total = bytes_per_row.saturating_mul(height);
    let mut data = vec![0u8; total];
    let base_address = data.as_mut_ptr();
    let io_surface = Box::new(IOSurfaceHandle {
        width,
        height,
        bytes_per_row,
        pixel_format: pixel_format_type,
        base_address,
    });
    let pb = Box::new(CVPixelBuffer {
        width,
        height,
        bytes_per_row,
        pixel_format: pixel_format_type,
        data,
        io_surface,
        lock_count: AtomicUsize::new(0),
        refcount: AtomicUsize::new(1),
    });
    unsafe { *pixel_buffer_out = Box::into_raw(pb) as *mut c_void };
    K_CV_RETURN_SUCCESS
}

#[allow(non_snake_case)]
pub extern "C" fn CVPixelBufferGetWidth(pb: *const c_void) -> usize {
    if pb.is_null() { 0 } else { unsafe { (*(pb as *const CVPixelBuffer)).width } }
}

#[allow(non_snake_case)]
pub extern "C" fn CVPixelBufferGetHeight(pb: *const c_void) -> usize {
    if pb.is_null() { 0 } else { unsafe { (*(pb as *const CVPixelBuffer)).height } }
}

#[allow(non_snake_case)]
pub extern "C" fn CVPixelBufferGetBytesPerRow(pb: *const c_void) -> usize {
    if pb.is_null() { 0 } else { unsafe { (*(pb as *const CVPixelBuffer)).bytes_per_row } }
}

#[allow(non_snake_case)]
pub extern "C" fn CVPixelBufferGetPixelFormatType(pb: *const c_void) -> u32 {
    if pb.is_null() { 0 } else { unsafe { (*(pb as *const CVPixelBuffer)).pixel_format } }
}

#[allow(non_snake_case)]
pub extern "C" fn CVPixelBufferGetDataSize(pb: *const c_void) -> usize {
    if pb.is_null() { 0 } else { unsafe { (*(pb as *const CVPixelBuffer)).data.len() } }
}

#[allow(non_snake_case)]
pub extern "C" fn CVPixelBufferLockBaseAddress(pb: *mut c_void, _lock_flags: u64) -> CVReturn {
    if pb.is_null() {
        return K_CV_RETURN_INVALID_ARGUMENT;
    }
    unsafe { (*(pb as *const CVPixelBuffer)).lock_count.fetch_add(1, Ordering::AcqRel) };
    K_CV_RETURN_SUCCESS
}

#[allow(non_snake_case)]
pub extern "C" fn CVPixelBufferUnlockBaseAddress(pb: *mut c_void, _unlock_flags: u64) -> CVReturn {
    if pb.is_null() {
        return K_CV_RETURN_INVALID_ARGUMENT;
    }
    let lc = &unsafe { &*(pb as *const CVPixelBuffer) }.lock_count;
    let mut cur = lc.load(Ordering::Acquire);
    while cur > 0 {
        match lc.compare_exchange_weak(cur, cur - 1, Ordering::AcqRel, Ordering::Acquire) {
            Ok(_) => break,
            Err(v) => cur = v,
        }
    }
    K_CV_RETURN_SUCCESS
}

#[allow(non_snake_case)]
pub extern "C" fn CVPixelBufferGetBaseAddress(pb: *mut c_void) -> *mut c_void {
    if pb.is_null() {
        std::ptr::null_mut()
    } else {
        unsafe { (*(pb as *mut CVPixelBuffer)).data.as_mut_ptr() as *mut c_void }
    }
}

#[allow(non_snake_case)]
pub extern "C" fn CVPixelBufferGetIOSurface(pb: *mut c_void) -> *mut c_void {
    if pb.is_null() {
        std::ptr::null_mut()
    } else {
        unsafe { (&mut *(*(pb as *mut CVPixelBuffer)).io_surface) as *mut IOSurfaceHandle as *mut c_void }
    }
}

#[allow(non_snake_case)]
pub extern "C" fn CVPixelBufferRetain(pb: *mut c_void) -> *mut c_void {
    if !pb.is_null() {
        unsafe { (*(pb as *const CVPixelBuffer)).refcount.fetch_add(1, Ordering::Relaxed) };
    }
    pb
}

#[allow(non_snake_case)]
pub extern "C" fn CVPixelBufferRelease(pb: *mut c_void) {
    if pb.is_null() {
        return;
    }
    let prev = unsafe { (*(pb as *const CVPixelBuffer)).refcount.fetch_sub(1, Ordering::AcqRel) };
    if prev <= 1 {
        drop(unsafe { Box::from_raw(pb as *mut CVPixelBuffer) });
    }
}

// --- CADisplayLink Objective-C Class ---

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CAFrameRateRange {
    pub minimum: f32,
    pub maximum: f32,
    pub preferred: f32,
}

impl Default for CAFrameRateRange {
    fn default() -> Self {
        Self { minimum: 60.0, maximum: 60.0, preferred: 60.0 }
    }
}

#[repr(C)]
struct CfRunLoopTimerCtx {
    version: isize,
    info: *mut c_void,
    retain: *const c_void,
    release: *const c_void,
    copy_description: *const c_void,
}

#[derive(Debug, Clone)]
pub struct CADisplayLinkState {
    pub target: usize,
    pub selector: usize,
    pub paused: bool,
    pub preferred_fps: i64,
    pub frame_interval: i64,
    pub frame_rate_range: CAFrameRateRange,
    pub last_timestamp: f64,
    pub invalidated: bool,
    pub in_runloop: bool,
    pub timer: usize,
    pub runloop: usize,
}

impl Default for CADisplayLinkState {
    fn default() -> Self {
        Self {
            target: 0,
            selector: 0,
            paused: false,
            preferred_fps: 60,
            frame_interval: 1,
            frame_rate_range: CAFrameRateRange::default(),
            last_timestamp: CACurrentMediaTime(),
            invalidated: false,
            in_runloop: false,
            timer: 0,
            runloop: 0,
        }
    }
}

impl CADisplayLinkState {
    pub fn frame_duration(&self) -> f64 {
        let fps = if self.preferred_fps > 0 {
            self.preferred_fps as f64
        } else {
            60.0 / (self.frame_interval.max(1) as f64)
        };
        1.0 / fps.max(1.0)
    }
}

static DISPLAY_LINKS: OnceLock<Mutex<HashMap<usize, CADisplayLinkState>>> = OnceLock::new();
static CA_DISPLAY_LINK_CLS: OnceLock<usize> = OnceLock::new();

fn dl_store() -> &'static Mutex<HashMap<usize, CADisplayLinkState>> {
    DISPLAY_LINKS.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Construct a `CADisplayLink` ObjC instance directly for `(target, selector)` (used by
/// AppKit's `NSScreen`/`NSWindow`/`NSView` `-displayLinkWithTarget:selector:`).
pub fn make_display_link_for_target(target: usize, selector: usize) -> *mut c_void {
    let cls = init_cadisplaylink_class();
    let inst = class_createInstance(cls, 0);
    if !inst.is_null() {
        let st = CADisplayLinkState {
            target,
            selector,
            ..CADisplayLinkState::default()
        };
        dl_store().lock().unwrap().insert(inst as usize, st);
    }
    inst
}

extern "C" fn cadl_with_target_sel(
    _cls: *mut c_void,
    _sel: *const c_char,
    target: usize,
    selector: usize,
    _: usize,
    _: usize,
) -> *mut c_void {
    make_display_link_for_target(target, selector)
}

extern "C" fn cadl_timer_callback(_timer: *mut c_void, info: *mut c_void) {
    if !info.is_null() {
        let _ = cadisplaylink_fire_frame(info);
    }
}

fn detach_displaylink_timer(timer: usize, runloop: usize, mode: *const c_void) {
    if timer != 0 {
        cf_runloop_timer_invalidate(timer as *mut c_void);
        if runloop != 0 {
            cf_runloop_remove_timer(runloop as *mut c_void, timer as *mut c_void, mode);
        }
    }
}

extern "C" fn cadl_add_to_runloop(
    obj: *mut c_void,
    _: *const c_char,
    runloop_obj: usize,
    mode: usize,
    _: usize,
    _: usize,
) -> *mut c_void {
    let cf_rl = if runloop_obj > 0x1000 && is_objc_instance(runloop_obj as *const c_void) {
        let p = objc_msgSend(
            runloop_obj as *mut c_void,
            intern_sel("getCFRunLoop"),
            0, 0, 0, 0,
        );
        if !p.is_null() { p } else { cf_runloop_get_current() }
    } else {
        cf_runloop_get_current()
    };

    let (old_timer, old_rl, interval) = {
        let mut map = dl_store().lock().unwrap();
        let st = map.entry(obj as usize).or_default();
        if st.invalidated {
            return std::ptr::null_mut();
        }
        let prev_t = st.timer;
        let prev_rl = st.runloop;
        st.timer = 0;
        st.runloop = 0;
        st.in_runloop = true;
        (prev_t, prev_rl, st.frame_duration())
    };

    detach_displaylink_timer(old_timer, old_rl, mode as *const c_void);

    let ctx = CfRunLoopTimerCtx {
        version: 0,
        info: obj,
        retain: std::ptr::null(),
        release: std::ptr::null(),
        copy_description: std::ptr::null(),
    };
    let fire_date = cf_absolute_time_now() + interval;
    let timer = cf_runloop_timer_create(
        std::ptr::null(),
        fire_date,
        interval,
        0,
        0,
        cadl_timer_callback as *const c_void,
        &ctx as *const CfRunLoopTimerCtx as *const c_void,
    );
    if timer.is_null() {
        return std::ptr::null_mut();
    }

    let still_valid = {
        let mut map = dl_store().lock().unwrap();
        if let Some(st) = map.get_mut(&(obj as usize)) {
            if !st.invalidated && st.in_runloop {
                st.timer = timer as usize;
                st.runloop = cf_rl as usize;
                true
            } else {
                false
            }
        } else {
            false
        }
    };

    if still_valid {
        cf_runloop_add_timer(cf_rl, timer, mode as *const c_void);
        cf_runloop_wake_up(cf_rl);
    } else {
        cf_runloop_timer_invalidate(timer);
    }
    std::ptr::null_mut()
}

extern "C" fn cadl_remove_from_runloop(
    obj: *mut c_void,
    _: *const c_char,
    _: usize,
    mode: usize,
    _: usize,
    _: usize,
) -> *mut c_void {
    let (timer, rl) = {
        let mut map = dl_store().lock().unwrap();
        if let Some(st) = map.get_mut(&(obj as usize)) {
            st.in_runloop = false;
            let t = st.timer;
            let r = st.runloop;
            st.timer = 0;
            st.runloop = 0;
            (t, r)
        } else {
            (0, 0)
        }
    };
    detach_displaylink_timer(timer, rl, mode as *const c_void);
    std::ptr::null_mut()
}

extern "C" fn cadl_invalidate(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let (timer, rl) = {
        let mut map = dl_store().lock().unwrap();
        if let Some(st) = map.get_mut(&(obj as usize)) {
            st.invalidated = true;
            st.in_runloop = false;
            st.target = 0;
            let t = st.timer;
            let r = st.runloop;
            st.timer = 0;
            st.runloop = 0;
            (t, r)
        } else {
            (0, 0)
        }
    };
    detach_displaylink_timer(timer, rl, std::ptr::null());
    std::ptr::null_mut()
}

extern "C" fn cadl_timestamp(obj: *mut c_void, _: *const c_char) -> f64 {
    dl_store()
        .lock()
        .unwrap()
        .get(&(obj as usize))
        .map(|s| s.last_timestamp)
        .unwrap_or_else(|| CACurrentMediaTime())
}

extern "C" fn cadl_duration(obj: *mut c_void, _: *const c_char) -> f64 {
    dl_store()
        .lock()
        .unwrap()
        .get(&(obj as usize))
        .map(|s| s.frame_duration())
        .unwrap_or(1.0 / 60.0)
}

extern "C" fn cadl_target_timestamp(obj: *mut c_void, _: *const c_char) -> f64 {
    dl_store()
        .lock()
        .unwrap()
        .get(&(obj as usize))
        .map(|s| s.last_timestamp + s.frame_duration())
        .unwrap_or_else(|| CACurrentMediaTime() + 1.0 / 60.0)
}

extern "C" fn cadl_is_paused(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let p = dl_store().lock().unwrap().get(&(obj as usize)).map(|s| s.paused).unwrap_or(false);
    usize::from(p) as *mut c_void
}

extern "C" fn cadl_set_paused(obj: *mut c_void, _: *const c_char, v: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let paused = (v & 0xff) != 0;
    let wake_rl = {
        let mut map = dl_store().lock().unwrap();
        let st = map.entry(obj as usize).or_default();
        st.paused = paused;
        if !paused && st.in_runloop && st.runloop != 0 {
            st.runloop
        } else {
            0
        }
    };
    if wake_rl != 0 {
        cf_runloop_wake_up(wake_rl as *mut c_void);
    }
    std::ptr::null_mut()
}

extern "C" fn cadl_get_fps(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let fps = dl_store().lock().unwrap().get(&(obj as usize)).map(|s| s.preferred_fps).unwrap_or(60);
    fps as usize as *mut c_void
}

extern "C" fn cadl_set_fps(obj: *mut c_void, _: *const c_char, v: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    dl_store().lock().unwrap().entry(obj as usize).or_default().preferred_fps = v as i64;
    std::ptr::null_mut()
}

extern "C" fn cadl_get_interval(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let iv = dl_store().lock().unwrap().get(&(obj as usize)).map(|s| s.frame_interval).unwrap_or(1);
    iv as usize as *mut c_void
}

extern "C" fn cadl_set_interval(obj: *mut c_void, _: *const c_char, v: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    dl_store().lock().unwrap().entry(obj as usize).or_default().frame_interval = (v as i64).max(1);
    std::ptr::null_mut()
}

extern "C" fn cadl_preferred_frame_rate_range(obj: *mut c_void, _: *const c_char) -> CAFrameRateRange {
    dl_store()
        .lock()
        .unwrap()
        .get(&(obj as usize))
        .map(|s| s.frame_rate_range)
        .unwrap_or_default()
}

extern "C" fn cadl_set_preferred_frame_rate_range(
    obj: *mut c_void,
    _: *const c_char,
    range: CAFrameRateRange,
) {
    let mut map = dl_store().lock().unwrap();
    let st = map.entry(obj as usize).or_default();
    st.frame_rate_range = range;
    if range.preferred.is_finite() && range.preferred >= 1.0 && range.preferred <= 240.0 {
        st.preferred_fps = range.preferred.round() as i64;
    } else if range.maximum.is_finite() && range.maximum >= 1.0 && range.maximum <= 240.0 {
        st.preferred_fps = range.maximum.round() as i64;
    }
}

extern "C" fn cadl_dealloc(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let removed = dl_store().lock().unwrap().remove(&(obj as usize));
    if let Some(st) = removed {
        detach_displaylink_timer(st.timer, st.runloop, std::ptr::null());
    }
    std::ptr::null_mut()
}

/// Drive one `CADisplayLink` frame tick if active and unpaused. Returns `true` if fired.
pub fn cadisplaylink_fire_frame(link: *mut c_void) -> bool {
    let (target, sel) = {
        let mut map = dl_store().lock().unwrap();
        let Some(st) = map.get_mut(&(link as usize)) else { return false };
        if st.invalidated || st.paused || st.target == 0 || st.selector == 0 {
            return false;
        }
        st.last_timestamp = CACurrentMediaTime();
        (st.target, st.selector)
    };
    let _ = objc_msgSend(target as *mut c_void, sel as *const c_char, link as usize, 0, 0, 0);
    true
}

pub fn init_cadisplaylink_class() -> *const ObjcClass {
    *CA_DISPLAY_LINK_CLS.get_or_init(|| {
        let cname = CString::new("CADisplayLink").unwrap();
        let existing = objc_getClass(cname.as_ptr());
        if !existing.is_null() {
            return existing as usize;
        }
        let cls = objc_allocateClassPair(std::ptr::null(), cname.as_ptr(), 0);
        class_add_class_method(
            cls,
            intern_sel("displayLinkWithTarget:selector:"),
            cadl_with_target_sel as *const c_void,
        );
        let methods: &[(&str, *const c_void)] = &[
            ("addToRunLoop:forMode:", cadl_add_to_runloop as *const c_void),
            ("removeFromRunLoop:forMode:", cadl_remove_from_runloop as *const c_void),
            ("invalidate", cadl_invalidate as *const c_void),
            ("timestamp", cadl_timestamp as *const c_void),
            ("duration", cadl_duration as *const c_void),
            ("targetTimestamp", cadl_target_timestamp as *const c_void),
            ("isPaused", cadl_is_paused as *const c_void),
            ("paused", cadl_is_paused as *const c_void),
            ("setPaused:", cadl_set_paused as *const c_void),
            ("preferredFramesPerSecond", cadl_get_fps as *const c_void),
            ("setPreferredFramesPerSecond:", cadl_set_fps as *const c_void),
            ("preferredFrameRateRange", cadl_preferred_frame_rate_range as *const c_void),
            ("setPreferredFrameRateRange:", cadl_set_preferred_frame_rate_range as *const c_void),
            ("frameInterval", cadl_get_interval as *const c_void),
            ("setFrameInterval:", cadl_set_interval as *const c_void),
            ("dealloc", cadl_dealloc as *const c_void),
        ];
        for &(sel, imp) in methods {
            class_addMethod(cls, intern_sel(sel), imp, std::ptr::null());
        }
        objc_registerClassPair(cls);
        cls as usize
    }) as *const ObjcClass
}

static CA_METAL_DISPLAY_LINK_CLS: OnceLock<usize> = OnceLock::new();

extern "C" fn camdl_init_with_metal_layer(
    obj: *mut c_void,
    _: *const c_char,
    _layer: usize,
    _: usize,
    _: usize,
    _: usize,
) -> *mut c_void {
    dl_store().lock().unwrap().entry(obj as usize).or_default();
    obj
}

extern "C" fn camdl_set_delegate(
    obj: *mut c_void,
    _: *const c_char,
    del: usize,
    _: usize,
    _: usize,
    _: usize,
) -> *mut c_void {
    let mut map = dl_store().lock().unwrap();
    let st = map.entry(obj as usize).or_default();
    st.target = del;
    st.selector = intern_sel("metalDisplayLink:needsUpdate:") as usize;
    std::ptr::null_mut()
}

extern "C" fn camdl_delegate(
    obj: *mut c_void,
    _: *const c_char,
    _: usize,
    _: usize,
    _: usize,
    _: usize,
) -> *mut c_void {
    dl_store().lock().unwrap().get(&(obj as usize)).map(|s| s.target).unwrap_or(0) as *mut c_void
}

extern "C" fn camdl_get_latency(_: *mut c_void, _: *const c_char) -> f32 {
    1.0
}

extern "C" fn camdl_set_latency(
    _: *mut c_void,
    _: *const c_char,
    _: usize,
    _: usize,
    _: usize,
    _: usize,
) -> *mut c_void {
    std::ptr::null_mut()
}

pub fn init_cametaldisplaylink_class() -> *const ObjcClass {
    *CA_METAL_DISPLAY_LINK_CLS.get_or_init(|| {
        let cname = CString::new("CAMetalDisplayLink").unwrap();
        let existing = objc_getClass(cname.as_ptr());
        if !existing.is_null() {
            return existing as usize;
        }
        let parent = init_cadisplaylink_class();
        let cls = objc_allocateClassPair(parent, cname.as_ptr(), 0);
        for &(sel, imp) in &[
            ("initWithMetalLayer:", camdl_init_with_metal_layer as *const c_void),
            ("delegate", camdl_delegate as *const c_void),
            ("setDelegate:", camdl_set_delegate as *const c_void),
            ("preferredFrameLatency", camdl_get_latency as *const c_void),
            ("setPreferredFrameLatency:", camdl_set_latency as *const c_void),
        ] {
            class_addMethod(cls, intern_sel(sel), imp, std::ptr::null());
        }
        objc_registerClassPair(cls);
        cls as usize
    }) as *const ObjcClass
}

pub extern "C" fn sls_get_display_link(_conn: u32, _display: u32) -> *mut c_void {
    std::ptr::null_mut()
}

pub fn register_symbols(syms: &mut HashMap<&'static str, usize>) {
    let dl_cls = init_cadisplaylink_class();
    let dl_meta = object_getClass(dl_cls as *const c_void);
    let mdl_cls = init_cametaldisplaylink_class();
    let mdl_meta = object_getClass(mdl_cls as *const c_void);
    let entries: &[(&'static str, usize)] = &[
        ("_CVDisplayLinkCreateWithActiveCGDisplays", CVDisplayLinkCreateWithActiveCGDisplays as *const () as usize),
        ("_CVDisplayLinkCreateWithCGDisplay", CVDisplayLinkCreateWithCGDisplay as *const () as usize),
        ("_CVDisplayLinkSetOutputCallback", CVDisplayLinkSetOutputCallback as *const () as usize),
        ("_CVDisplayLinkStart", CVDisplayLinkStart as *const () as usize),
        ("_CVDisplayLinkStop", CVDisplayLinkStop as *const () as usize),
        ("_CVDisplayLinkIsRunning", CVDisplayLinkIsRunning as *const () as usize),
        ("_CVDisplayLinkRetain", CVDisplayLinkRetain as *const () as usize),
        ("_CVDisplayLinkRelease", CVDisplayLinkRelease as *const () as usize),
        ("_CVDisplayLinkGetNominalOutputVideoRefreshPeriod", CVDisplayLinkGetNominalOutputVideoRefreshPeriod as *const () as usize),
        ("_CVDisplayLinkGetActualOutputVideoRefreshPeriod", CVDisplayLinkGetActualOutputVideoRefreshPeriod as *const () as usize),
        ("_CVDisplayLinkGetCurrentCGDisplay", CVDisplayLinkGetCurrentCGDisplay as *const () as usize),
        ("_CVDisplayLinkSetCurrentCGDisplay", CVDisplayLinkSetCurrentCGDisplay as *const () as usize),
        ("_CVDisplayLinkGetCurrentTime", CVDisplayLinkGetCurrentTime as *const () as usize),
        ("_CVPixelBufferCreate", CVPixelBufferCreate as *const () as usize),
        ("_CVPixelBufferGetWidth", CVPixelBufferGetWidth as *const () as usize),
        ("_CVPixelBufferGetHeight", CVPixelBufferGetHeight as *const () as usize),
        ("_CVPixelBufferGetBytesPerRow", CVPixelBufferGetBytesPerRow as *const () as usize),
        ("_CVPixelBufferGetPixelFormatType", CVPixelBufferGetPixelFormatType as *const () as usize),
        ("_CVPixelBufferGetDataSize", CVPixelBufferGetDataSize as *const () as usize),
        ("_CVPixelBufferLockBaseAddress", CVPixelBufferLockBaseAddress as *const () as usize),
        ("_CVPixelBufferUnlockBaseAddress", CVPixelBufferUnlockBaseAddress as *const () as usize),
        ("_CVPixelBufferGetBaseAddress", CVPixelBufferGetBaseAddress as *const () as usize),
        ("_CVPixelBufferGetIOSurface", CVPixelBufferGetIOSurface as *const () as usize),
        ("_CVPixelBufferRetain", CVPixelBufferRetain as *const () as usize),
        ("_CVPixelBufferRelease", CVPixelBufferRelease as *const () as usize),
        ("_OBJC_CLASS_$_CADisplayLink", dl_cls as usize),
        ("_OBJC_METACLASS_$_CADisplayLink", dl_meta as usize),
        ("_OBJC_CLASS_$_CAMetalDisplayLink", mdl_cls as usize),
        ("_OBJC_METACLASS_$_CAMetalDisplayLink", mdl_meta as usize),
        ("_SLSGetDisplayLink", sls_get_display_link as *const () as usize),
        ("_CGDisplayIOServicePort", cg_display_io_service_port as *const () as usize),
        ("_kCVPixelBufferMetalCompatibilityKey", (&K_CV_METAL_KEY as *const usize) as usize),
        ("_kCVPixelBufferOpenGLCompatibilityKey", (&K_CV_OPENGL_KEY as *const usize) as usize),
    ];
    for &(k, v) in entries {
        syms.insert(k, v);
    }
}

static K_CV_METAL_KEY: usize = 0;
static K_CV_OPENGL_KEY: usize = 0;
pub extern "C" fn cg_display_io_service_port(_display: u32) -> u32 { 0 }

#[cfg(test)]
mod tests {
    use super::*;
    use obuntu_abi_darwin::runloop::cf_runloop_pump_current;
    use obuntu_abi_objc::runtime::{class_getMethodImplementation, objc_alloc_init, objc_release};

    #[test]
    fn cadisplaylink_returns_real_f64_timestamps_and_fires_via_cfrunloop_pump() {
        static TICKS: AtomicUsize = AtomicUsize::new(0);
        static LAST_TS_NONZERO: AtomicBool = AtomicBool::new(false);

        extern "C" fn on_vsync(
            _target: *mut c_void,
            _sel: *const c_char,
            link: usize,
            _: usize,
            _: usize,
            _: usize,
        ) -> *mut c_void {
            let link_ptr = link as *mut c_void;
            let cls = object_getClass(link_ptr);
            let ts_imp = class_getMethodImplementation(cls, intern_sel("timestamp"));
            let ts_fn: extern "C" fn(*mut c_void, *const c_char) -> f64 =
                unsafe { std::mem::transmute(ts_imp) };
            let ts = ts_fn(link_ptr, intern_sel("timestamp"));
            if ts.is_finite() && ts > 0.0 {
                LAST_TS_NONZERO.store(true, Ordering::Release);
            }
            TICKS.fetch_add(1, Ordering::SeqCst);
            std::ptr::null_mut()
        }

        let tname = CString::new("ObuntuVSyncPumpTarget").unwrap();
        let tcls = objc_allocateClassPair(std::ptr::null(), tname.as_ptr(), 0);
        let tick_sel = intern_sel("onVSync:");
        class_addMethod(tcls, tick_sel, on_vsync as *const c_void, std::ptr::null());
        objc_registerClassPair(tcls);
        let target = objc_alloc_init(tcls);

        let link = make_display_link_for_target(target as usize, tick_sel as usize);
        assert!(!link.is_null());

        // Verify f64 ABI getters return real positive values in xmm0
        let cls = object_getClass(link);
        let ts_fn: extern "C" fn(*mut c_void, *const c_char) -> f64 =
            unsafe { std::mem::transmute(class_getMethodImplementation(cls, intern_sel("timestamp"))) };
        let dur_fn: extern "C" fn(*mut c_void, *const c_char) -> f64 =
            unsafe { std::mem::transmute(class_getMethodImplementation(cls, intern_sel("duration"))) };
        let tgt_fn: extern "C" fn(*mut c_void, *const c_char) -> f64 =
            unsafe { std::mem::transmute(class_getMethodImplementation(cls, intern_sel("targetTimestamp"))) };

        let ts0 = ts_fn(link, intern_sel("timestamp"));
        let dur = dur_fn(link, intern_sel("duration"));
        let tgt = tgt_fn(link, intern_sel("targetTimestamp"));
        assert!(ts0 > 0.0, "timestamp must be > 0.0, got {ts0}");
        assert!((dur - 1.0 / 60.0).abs() < 1e-6, "60Hz duration expected, got {dur}");
        assert!((tgt - (ts0 + dur)).abs() < 1e-6, "targetTimestamp must equal timestamp + duration");

        // Verify preferredFrameRateRange getter/setter
        let set_rng: extern "C" fn(*mut c_void, *const c_char, CAFrameRateRange) = unsafe {
            std::mem::transmute(class_getMethodImplementation(cls, intern_sel("setPreferredFrameRateRange:")))
        };
        let get_rng: extern "C" fn(*mut c_void, *const c_char) -> CAFrameRateRange = unsafe {
            std::mem::transmute(class_getMethodImplementation(cls, intern_sel("preferredFrameRateRange")))
        };
        let r = CAFrameRateRange { minimum: 30.0, maximum: 120.0, preferred: 60.0 };
        set_rng(link, intern_sel("setPreferredFrameRateRange:"), r);
        assert_eq!(get_rng(link, intern_sel("preferredFrameRateRange")), r);

        // Schedule on current CFRunLoop and pump after ~25ms -> timer must fire automatically!
        TICKS.store(0, Ordering::SeqCst);
        objc_msgSend(link, intern_sel("addToRunLoop:forMode:"), 0, 0, 0, 0);
        std::thread::sleep(Duration::from_millis(25));
        let _ = cf_runloop_pump_current(4);
        assert!(TICKS.load(Ordering::SeqCst) >= 1, "CADisplayLink CFRunLoopTimer must fire via cf_runloop_pump_current");
        assert!(LAST_TS_NONZERO.load(Ordering::Acquire), "timestamp inside VSync callback must be > 0");

        // Invalidate stops further ticks
        objc_msgSend(link, intern_sel("invalidate"), 0, 0, 0, 0);
        let after_inv = TICKS.load(Ordering::SeqCst);
        std::thread::sleep(Duration::from_millis(25));
        let _ = cf_runloop_pump_current(4);
        assert_eq!(TICKS.load(Ordering::SeqCst), after_inv, "invalidated CADisplayLink must not fire again");

        objc_release(link);
        objc_release(target);
    }
}
