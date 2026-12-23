//! NSScreen from the displays CoreGraphics tracks (Hyprland outputs, else DRM,
//! else 1920×1080); Wayland wl_output updates replace them when connected.

use super::support::*;
use crate::frameworks::corefoundation::cf::bridge;
use crate::frameworks::coregraphics::cg::display as cgdisplay;
use crate::frameworks::objc;
use std::sync::Mutex;

#[derive(Clone)]
pub struct ScrState {
    pub id: u32,
    pub frame: NSRect,
    pub scale: f64,
    pub name: String,
    pub hz: f64,
}

impl Default for ScrState {
    fn default() -> Self {
        Self { id: 0, frame: zero_rect(), scale: 1.0, name: String::new(), hz: 60.0 }
    }
}

static SCREENS: Mutex<Vec<u64>> = Mutex::new(Vec::new());

fn scr(obj: u64) -> Option<&'static mut ScrState> {
    st_of::<ScrState>(obj, "NSScreen")
}

fn make(s: ScrState) -> u64 {
    let obj = unsafe { objc::msg_send(class("NSScreen"), "alloc", &[]) };
    if let Some(x) = scr(obj) {
        *x = s;
    }
    obj
}

fn ensure() {
    if !SCREENS.lock().unwrap_or_else(|e| e.into_inner()).is_empty() {
        return;
    }
    let mut ids = [0u32; 16];
    let mut n = 0u32;
    unsafe { cgdisplay::CGGetOnlineDisplayList(16, ids.as_mut_ptr(), &mut n) };
    let mut out = Vec::new();
    for &id in ids.iter().take(n as usize) {
        let frame = unsafe { cgdisplay::CGDisplayBounds(id) };
        let px = unsafe { cgdisplay::CGDisplayPixelsWide(id) } as f64;
        let scale = if frame.size.width > 1.0 { (px / frame.size.width).max(1.0) } else { 1.0 };
        out.push(make(ScrState { id, frame, scale, name: format!("Display {id}"), hz: 60.0 }));
    }
    if out.is_empty() {
        out.push(make(ScrState { id: 1, frame: rect(0.0, 0.0, 1920.0, 1080.0), scale: 1.0, name: "Display".into(), hz: 60.0 }));
    }
    let mut g = SCREENS.lock().unwrap_or_else(|e| e.into_inner());
    if g.is_empty() {
        *g = out;
    }
}

pub fn touch() {}

pub fn main_screen() -> u64 {
    ensure();
    SCREENS.lock().unwrap_or_else(|e| e.into_inner()).first().copied().unwrap_or(0)
}
/// macOS backing scale factors are whole numbers (1x, 2x, 3x). For fractional display
/// scales (e.g. 1.25 or 1.5) macOS renders at the next whole factor and the system
/// scales the result to the display; Obuntu does the same (Wayland viewporter
/// presents the larger buffer at the logical size). Apps never see fractional scales.
pub fn mac_backing_scale(display_scale: f64) -> f64 {
    // OBUNTU_MAC_SCALE=1|2|3 forces the backing factor (user setting / diagnosis).
    if let Some(f) = std::env::var("OBUNTU_MAC_SCALE").ok().and_then(|v| v.parse::<f64>().ok()) {
        if f.is_finite() && f >= 1.0 {
            return f.round();
        }
    }
    if !display_scale.is_finite() || display_scale <= 1.0 {
        1.0
    } else {
        (display_scale - 1e-6).ceil()
    }
}

pub fn scale_of(screen: u64) -> f64 {
    let s = if screen == 0 { main_screen() } else { screen };
    mac_backing_scale(scr(s).map(|x| x.scale).unwrap_or(1.0))
}
pub fn frame_of(screen: u64) -> NSRect {
    let s = if screen == 0 { main_screen() } else { screen };
    scr(s).map(|x| x.frame).unwrap_or(rect(0.0, 0.0, 1920.0, 1080.0))
}
/// Frame minus Obuntu's top bar (Quickshell, ~32 px).
pub fn visible_frame_of(screen: u64) -> NSRect {
    let f = frame_of(screen);
    rect(f.origin.x, f.origin.y, f.size.width, (f.size.height - 32.0).max(1.0))
}
pub fn screen_for_rect(r: NSRect) -> u64 {
    ensure();
    let list = SCREENS.lock().unwrap_or_else(|e| e.into_inner()).clone();
    let c = point(r.origin.x + r.size.width / 2.0, r.origin.y + r.size.height / 2.0);
    list.iter().copied().find(|s| contains(frame_of(*s), c)).or(list.first().copied()).unwrap_or(0)
}

/// Wayland wl_output: logical position/size (points) and scale.
pub fn note_output(id: u32, x: f64, y: f64, w: f64, h: f64, scale: f64, name: &str) {
    ensure();
    let mut g = SCREENS.lock().unwrap_or_else(|e| e.into_inner());
    for s in g.iter() {
        if let Some(st) = scr(*s) {
            if st.id == id || (st.name == name && !name.is_empty()) {
                st.frame = rect(x, y, w, h);
                st.scale = scale.max(1.0);
                if !name.is_empty() {
                    st.name = name.to_string();
                }
                return;
            }
        }
    }
    let o = make(ScrState { id, frame: rect(x, y, w, h), scale: scale.max(1.0), name: name.to_string(), hz: 60.0 });
    g.push(o);
}

pub fn register() {
    let _ = root("NSScreen")
        .meta("mainScreen", s_main as *const (), "@@:")
        .meta("screens", s_all as *const (), "@@:")
        .meta("deepestScreen", s_main as *const (), "@@:")
        .meta("screensHaveSeparateSpaces", ret_no as *const (), "B@:")
        .inst("frame", s_frame as *const (), "{CGRect=dddd}@:")
        .inst("visibleFrame", s_visible as *const (), "{CGRect=dddd}@:")
        .inst("backingScaleFactor", s_scale as *const (), "d@:")
        .inst("userSpaceScaleFactor", s_one as *const (), "d@:")
        .inst("depth", s_depth as *const (), "i@:")
        .inst("supportedWindowDepths", ret_zero as *const (), "^i@:")
        .inst("deviceDescription", s_device as *const (), "@@:")
        .inst("colorSpace", s_space as *const (), "@@:")
        .inst("localizedName", s_name as *const (), "@@:")
        .inst("maximumPotentialExtendedDynamicRangeColorComponentValue", s_one as *const (), "d@:")
        .inst("maximumExtendedDynamicRangeColorComponentValue", s_one as *const (), "d@:")
        .inst("maximumReferenceExtendedDynamicRangeColorComponentValue", s_zero_f as *const (), "d@:")
        .inst("maximumFramesPerSecond", s_fps as *const (), "q@:")
        .inst("minimumRefreshInterval", s_interval as *const (), "d@:")
        .inst("maximumRefreshInterval", s_interval as *const (), "d@:")
        .inst("displayUpdateGranularity", s_zero_f as *const (), "d@:")
        .inst("canRepresentDisplayGamut:", ret_yes1 as *const (), "B@:q")
        .inst("safeAreaInsets", s_insets as *const (), "{NSEdgeInsets=dddd}@:")
        .inst("auxiliaryTopLeftArea", s_zero_rect as *const (), "{CGRect=dddd}@:")
        .inst("auxiliaryTopRightArea", s_zero_rect as *const (), "{CGRect=dddd}@:")
        .inst("convertRectToBacking:", s_to_backing as *const (), "{CGRect=dddd}@:{CGRect=dddd}")
        .inst("convertRectFromBacking:", s_from_backing as *const (), "{CGRect=dddd}@:{CGRect=dddd}")
        .inst("backingAlignedRect:options:", s_aligned as *const (), "{CGRect=dddd}@:{CGRect=dddd}Q")
        .inst("displayLinkWithTarget:selector:", s_display_link as *const (), "@@:@:");
}

unsafe extern "C" fn s_display_link(_this: u64, _: u64, target: u64, sel: u64) -> u64 {
    crate::frameworks::quartzcore::anim::create_display_link(target, sel)
}

unsafe extern "C" fn ret_yes1(_: u64, _: u64, _: u64) -> u64 { 1 }
unsafe extern "C" fn s_main(_: u64, _: u64) -> u64 { main_screen() }
unsafe extern "C" fn s_all(_: u64, _: u64) -> u64 {
    ensure();
    let v = SCREENS.lock().unwrap_or_else(|e| e.into_inner()).clone();
    array_of(&v)
}
unsafe extern "C" fn s_frame(this: u64, _: u64) -> NSRect { frame_of(this) }
unsafe extern "C" fn s_visible(this: u64, _: u64) -> NSRect { visible_frame_of(this) }
unsafe extern "C" fn s_scale(this: u64, _: u64) -> f64 { scale_of(this) }
unsafe extern "C" fn s_one(_: u64, _: u64) -> f64 { 1.0 }
unsafe extern "C" fn s_zero_f(_: u64, _: u64) -> f64 { 0.0 }
unsafe extern "C" fn s_depth(_: u64, _: u64) -> i32 { 0x208 }
unsafe extern "C" fn s_fps(this: u64, _: u64) -> i64 { scr(this).map(|s| s.hz.round() as i64).unwrap_or(60) }
unsafe extern "C" fn s_interval(this: u64, _: u64) -> f64 { 1.0 / scr(this).map(|s| s.hz).unwrap_or(60.0).max(1.0) }
unsafe extern "C" fn s_name(this: u64, _: u64) -> u64 { ns(&scr(this).map(|s| s.name.clone()).unwrap_or_default()) }
unsafe extern "C" fn s_space(_: u64, _: u64) -> u64 { super::graphics::srgb_space() }
unsafe extern "C" fn s_device(this: u64, _: u64) -> u64 {
    let st = scr(this).cloned().unwrap_or_default();
    let k = |s: &str| bridge::str_new(s, false);
    let size_val = unsafe { objc::msg_send(class("NSValue"), "valueWithSize:", &[]) };
    let _ = size_val;
    let keys = [k("NSScreenNumber"), k("NSDeviceIsScreen"), k("NSDeviceBitsPerSample"), k("NSDeviceColorSpaceName")];
    let vals = [bridge::num_i64(st.id as i64), bridge::str_new("YES", false), bridge::num_i64(8), bridge::str_new("NSCalibratedRGBColorSpace", false)];
    let d = bridge::dict_from(&keys, &vals, false);
    objc::push_autorelease(d as u64)
}
#[repr(C)]
struct Insets(f64, f64, f64, f64);
unsafe extern "C" fn s_insets(_: u64, _: u64) -> Insets { Insets(0.0, 0.0, 0.0, 0.0) }
unsafe extern "C" fn s_zero_rect(_: u64, _: u64) -> NSRect { zero_rect() }
unsafe extern "C" fn s_to_backing(this: u64, _: u64, r: NSRect) -> NSRect {
    let s = scale_of(this);
    rect(r.origin.x * s, r.origin.y * s, r.size.width * s, r.size.height * s)
}
unsafe extern "C" fn s_from_backing(this: u64, _: u64, r: NSRect) -> NSRect {
    let s = scale_of(this);
    rect(r.origin.x / s, r.origin.y / s, r.size.width / s, r.size.height / s)
}
unsafe extern "C" fn s_aligned(this: u64, _: u64, r: NSRect, _: u64) -> NSRect {
    let s = scale_of(this);
    let x0 = (r.origin.x * s).round() / s;
    let y0 = (r.origin.y * s).round() / s;
    let x1 = ((r.origin.x + r.size.width) * s).round() / s;
    let y1 = ((r.origin.y + r.size.height) * s).round() / s;
    rect(x0, y0, x1 - x0, y1 - y0)
}
