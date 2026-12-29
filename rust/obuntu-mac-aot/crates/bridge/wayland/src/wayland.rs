//! Direct `libwayland-client.so.0` and `libxkbcommon.so.0` dynamic bindings for native Hyprland surfaces.

use obuntu_telemetry::global as telemetry;
use std::ffi::{c_char, c_int, c_void, CStr};
use std::time::Instant;

const RTLD_LAZY: c_int = 1;
const RTLD_LOCAL: c_int = 0;

extern "C" {
    fn dlopen(filename: *const c_char, flags: c_int) -> *mut c_void;
    fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
    fn dlclose(handle: *mut c_void) -> c_int;
}

#[derive(Debug, Clone)]
pub struct WaylandCapabilities {
    pub has_libwayland_client: bool,
    pub has_libxkbcommon: bool,
    pub wayland_display_env: Option<String>,
    pub hyprland_signature: Option<String>,
}

#[derive(Debug, Clone)]
pub struct NativeSurfaceDesc {
    pub title: String,
    pub width: u32,
    pub height: u32,
    pub fractional_scale_120: u32,
    pub surface_ptr: usize,
    pub display_ptr: usize,
}

pub struct WaylandSession {
    lib_handle: *mut c_void,
    display: *mut c_void,
    disconnect_fn: Option<extern "C" fn(*mut c_void)>,
    get_fd_fn: Option<extern "C" fn(*mut c_void) -> c_int>,
    roundtrip_fn: Option<extern "C" fn(*mut c_void) -> c_int>,
    last_frame: Instant,
}

unsafe impl Send for WaylandSession {}

impl WaylandSession {
    pub fn probe_capabilities() -> WaylandCapabilities {
        let wl = unsafe { dlopen(b"libwayland-client.so.0\0".as_ptr() as *const c_char, RTLD_LAZY | RTLD_LOCAL) };
        let has_wl = !wl.is_null();
        if has_wl {
            unsafe { dlclose(wl); }
        }
        let xkb = unsafe { dlopen(b"libxkbcommon.so.0\0".as_ptr() as *const c_char, RTLD_LAZY | RTLD_LOCAL) };
        let has_xkb = !xkb.is_null();
        if has_xkb {
            unsafe { dlclose(xkb); }
        }
        WaylandCapabilities {
            has_libwayland_client: has_wl,
            has_libxkbcommon: has_xkb,
            wayland_display_env: std::env::var("WAYLAND_DISPLAY").ok(),
            hyprland_signature: std::env::var("HYPRLAND_INSTANCE_SIGNATURE").ok(),
        }
    }

    /// Connect directly to the active Hyprland Wayland compositor (`WAYLAND_DISPLAY`).
    pub fn connect() -> Result<Self, String> {
        let lib = unsafe { dlopen(b"libwayland-client.so.0\0".as_ptr() as *const c_char, RTLD_LAZY | RTLD_LOCAL) };
        if lib.is_null() {
            return Err("failed to load libwayland-client.so.0".into());
        }
        let connect_sym = unsafe { dlsym(lib, b"wl_display_connect\0".as_ptr() as *const c_char) };
        let disconnect_sym = unsafe { dlsym(lib, b"wl_display_disconnect\0".as_ptr() as *const c_char) };
        let get_fd_sym = unsafe { dlsym(lib, b"wl_display_get_fd\0".as_ptr() as *const c_char) };
        let roundtrip_sym = unsafe { dlsym(lib, b"wl_display_roundtrip\0".as_ptr() as *const c_char) };
        if connect_sym.is_null() {
            unsafe { dlclose(lib); }
            return Err("wl_display_connect symbol missing".into());
        }
        let wl_connect: extern "C" fn(*const c_char) -> *mut c_void = unsafe { std::mem::transmute(connect_sym) };
        let display = wl_connect(std::ptr::null());
        if display.is_null() {
            unsafe { dlclose(lib); }
            return Err("wl_display_connect(NULL) returned NULL (no active Wayland display)".into());
        }
        Ok(Self {
            lib_handle: lib,
            display,
            disconnect_fn: if disconnect_sym.is_null() { None } else { Some(unsafe { std::mem::transmute(disconnect_sym) }) },
            get_fd_fn: if get_fd_sym.is_null() { None } else { Some(unsafe { std::mem::transmute(get_fd_sym) }) },
            roundtrip_fn: if roundtrip_sym.is_null() { None } else { Some(unsafe { std::mem::transmute(roundtrip_sym) }) },
            last_frame: Instant::now(),
        })
    }

    pub fn display_ptr(&self) -> *mut c_void {
        self.display
    }

    pub fn fd(&self) -> Option<c_int> {
        self.get_fd_fn.map(|f| f(self.display))
    }

    pub fn roundtrip(&mut self) -> Result<i32, String> {
        let Some(f) = self.roundtrip_fn else {
            return Err("wl_display_roundtrip unavailable".into());
        };
        let rc = f(self.display);
        let dt_ns = self.last_frame.elapsed().as_nanos() as u64;
        self.last_frame = Instant::now();
        telemetry().record_frame_ns(dt_ns);
        if rc < 0 {
            Err(format!("wl_display_roundtrip failed: {rc}"))
        } else {
            Ok(rc)
        }
    }

    pub fn check_symbol_name(name: &CStr) -> bool {
        !name.to_bytes().is_empty()
    }
}

impl Drop for WaylandSession {
    fn drop(&mut self) {
        if let Some(f) = self.disconnect_fn {
            if !self.display.is_null() {
                f(self.display);
            }
        }
        if !self.lib_handle.is_null() {
            unsafe { dlclose(self.lib_handle); }
        }
    }
}
