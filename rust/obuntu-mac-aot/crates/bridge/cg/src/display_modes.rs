//! What a program may ask of a display's mode. The desktop decides how a display is set, so there
//! is one mode to choose from, the one in use, and the brightness curve cannot be changed.

use crate::*;
use std::collections::HashMap;
use std::ffi::c_void;

const DONE: i32 = 0;
const FAILURE: i32 = 1000;
const ILLEGAL: i32 = 1001;
const CANNOT: i32 = 1006;
const NONE_FREE: i32 = 1011;

extern "C" fn usable(m: *const c_void) -> bool {
    !m.is_null()
}
extern "C" fn io_flags(m: *const c_void) -> u32 {
    const VALID: u32 = 1;
    const SAFE: u32 = 2;
    const DEFAULT: u32 = 4;
    if m.is_null() { 0 } else { VALID | SAFE | DEFAULT }
}
extern "C" fn mode_number(m: *const c_void) -> i32 {
    // Each way a display can be set has a number, and this is all there is to tell one by.
    cg_display_mode_pixel_width(m) as i32 * 31 + cg_display_mode_pixel_height(m) as i32 + cg_display_mode_refresh(m) as i32
}
extern "C" fn keep(_: *const c_void, m: *const c_void) -> *const c_void {
    cg_display_mode_retain(m as *mut c_void)
}
extern "C" fn leave(_: *const c_void, m: *const c_void) {
    cg_display_mode_release(m as *mut c_void);
}
extern "C" fn all_modes(id: u32, _options: *const c_void) -> *mut c_void {
    let m = cg_display_copy_mode(id);
    if m.is_null() {
        return m;
    }
    // version, retain, release, description, equal
    let calls = [0, keep as *const () as usize, leave as *const () as usize, 0, 0];
    let a = obuntu_abi_darwin::cf::cf_array_create(std::ptr::null(), &(m as *const c_void), 1, calls.as_ptr().cast());
    cg_display_mode_release(m);
    a
}
extern "C" fn set_mode(id: u32, m: *const c_void, _options: *const c_void) -> i32 {
    let now = cg_display_copy_mode(id);
    if now.is_null() || m.is_null() {
        return ILLEGAL;
    }
    let same = mode_number(m) == mode_number(now);
    cg_display_mode_release(now);
    if same { DONE } else { FAILURE }
}
extern "C" fn restore() {
    // Nothing was changed.
}
/// Keeps other programs from drawing on a display. None can draw over another's full-screen
/// window here, so a program has that already.
extern "C" fn capture(id: u32) -> i32 {
    if cg_display_exists(id) != 0 { DONE } else { ILLEGAL }
}
extern "C" fn capture_all() -> i32 {
    DONE
}
extern "C" fn shield() -> i32 {
    i32::MAX - 19
}
extern "C" fn no_fade(_seconds: f32, _token: *mut u32) -> i32 {
    NONE_FREE
}
extern "C" fn cannot_fade(_: u32) -> i32 {
    CANNOT
}
/// The curve as it is: straight.
extern "C" fn get_curve(id: u32, room: u32, r: *mut f32, g: *mut f32, b: *mut f32, n: *mut u32) -> i32 {
    if cg_display_exists(id) == 0 {
        return ILLEGAL;
    }
    let size = room.min(256);
    for i in 0..size {
        for c in [r, g, b].into_iter().filter(|c| !c.is_null()) {
            // SAFETY: the caller's tables of `room` numbers.
            unsafe { *c.add(i as usize) = i as f32 / size.saturating_sub(1).max(1) as f32 };
        }
    }
    if !n.is_null() {
        // SAFETY: the caller's variable.
        unsafe { *n = size };
    }
    DONE
}
extern "C" fn set_curve(_: u32, _: u32, _: *const f32, _: *const f32, _: *const f32) -> i32 {
    CANNOT
}
extern "C" fn display_named(uuid: *const c_void) -> u32 {
    let want = obuntu_abi_darwin::cf_extra::cf_uuid_get_uuid_bytes(uuid).bytes;
    obuntu_bridge_wayland::displays().iter().map(|d| d.id).find(|id| id.to_be_bytes() == want[12..]).unwrap_or(0)
}

pub fn symbols(syms: &mut HashMap<&'static str, usize>) {
    type P = *const c_void;
    let all: [(&'static str, P); 20] = [
        ("_CGDisplayModeIsUsableForDesktopGUI", usable as P),
        ("_CGDisplayModeGetIOFlags", io_flags as P),
        ("_CGDisplayModeGetIODisplayModeID", mode_number as P),
        ("_CGDisplayCopyAllDisplayModes", all_modes as P),
        ("_CGDisplaySetDisplayMode", set_mode as P),
        ("_CGRestorePermanentDisplayConfiguration", restore as P),
        ("_CGDisplayCapture", capture as P),
        ("_CGDisplayRelease", capture as P),
        ("_CGCaptureAllDisplays", capture_all as P),
        ("_CGReleaseAllDisplays", capture_all as P),
        ("_CGShieldingWindowLevel", shield as P),
        ("_CGAcquireDisplayFadeReservation", no_fade as P),
        ("_CGReleaseDisplayFadeReservation", cannot_fade as P),
        ("_CGDisplayFade", cannot_fade as P),
        ("_CGGetDisplayTransferByTable", get_curve as P),
        ("_CGSetDisplayTransferByTable", set_curve as P),
        ("_CGDisplayRestoreColorSyncSettings", restore as P),
        ("_CGDisplayGetDisplayIDFromUUID", display_named as P),
        ("_CGDisplayGammaTableCapacity", curve_size as P),
        ("_CGDisplayIsCaptured", cg_display_false as P),
    ];
    syms.extend(all.map(|(n, f)| (n, f as usize)));
}
extern "C" fn curve_size(_: u32) -> u32 {
    256
}
