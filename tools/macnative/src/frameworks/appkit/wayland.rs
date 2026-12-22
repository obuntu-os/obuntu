//! Wayland client for AppKit windows (libwayland-client and libxkbcommon via dlopen).
//!
//! Protocols: wl_compositor/wl_surface, wl_shm (double-buffered ARGB8888),
//! xdg-shell toplevels, xdg-decoration (server side: Hyprland draws borders),
//! wp_fractional_scale + wp_viewporter (else wl_surface buffer scale),
//! wp_cursor_shape, wl_seat (pointer, keyboard with xkb keymap and key repeat),
//! wl_data_device (clipboard), xdg_activation, zwp_text_input_v3 (IME), wl_output.
//! Interface tables for the non-core protocols are written from the protocol XML.
//!
//! Everything runs on the main thread. A helper thread only polls the display
//! fd and signals a CFRunLoop source; reading and dispatching happen in it.

#![allow(non_upper_case_globals, dead_code)]

use super::backend::SurfaceInfo;
use super::input;
use super::window;
use std::collections::HashMap;
use std::ffi::{c_char, c_void, CStr, CString};
use std::sync::{Arc, Condvar, Mutex, OnceLock};

// ---------------------------------------------------------------------------
// libwayland ABI

#[repr(C)]
pub struct WlMessage {
    name: *const c_char,
    signature: *const c_char,
    types: *const *const WlInterface,
}
#[repr(C)]
pub struct WlInterface {
    name: *const c_char,
    version: i32,
    method_count: i32,
    methods: *const WlMessage,
    event_count: i32,
    events: *const WlMessage,
}
unsafe impl Sync for WlInterface {}
unsafe impl Sync for WlMessage {}
struct Types<const N: usize>([*const WlInterface; N]);
unsafe impl<const N: usize> Sync for Types<N> {}

#[repr(C)]
#[derive(Clone, Copy)]
union Arg {
    i: i32,
    u: u32,
    s: *const c_char,
    o: *mut c_void,
    n: u32,
    h: i32,
}
#[repr(C)]
struct WlArray {
    size: usize,
    alloc: usize,
    data: *mut c_void,
}

type P = *mut c_void;

struct Lib {
    display_connect: unsafe extern "C" fn(*const c_char) -> P,
    display_get_fd: unsafe extern "C" fn(P) -> i32,
    display_dispatch_pending: unsafe extern "C" fn(P) -> i32,
    display_prepare_read: unsafe extern "C" fn(P) -> i32,
    display_read_events: unsafe extern "C" fn(P) -> i32,
    display_cancel_read: unsafe extern "C" fn(P),
    display_flush: unsafe extern "C" fn(P) -> i32,
    display_roundtrip: unsafe extern "C" fn(P) -> i32,
    display_get_error: unsafe extern "C" fn(P) -> i32,
    marshal: unsafe extern "C" fn(P, u32, *const WlInterface, u32, u32, *mut Arg) -> P,
    add_listener: unsafe extern "C" fn(P, *const c_void, P) -> i32,
    destroy: unsafe extern "C" fn(P),
    get_version: unsafe extern "C" fn(P) -> u32,
    registry_if: *const WlInterface,
    compositor_if: *const WlInterface,
    surface_if: *const WlInterface,
    region_if: *const WlInterface,
    shm_if: *const WlInterface,
    shm_pool_if: *const WlInterface,
    buffer_if: *const WlInterface,
    seat_if: *const WlInterface,
    pointer_if: *const WlInterface,
    keyboard_if: *const WlInterface,
    output_if: *const WlInterface,
    callback_if: *const WlInterface,
    ddm_if: *const WlInterface,
    data_device_if: *const WlInterface,
    data_source_if: *const WlInterface,
    data_offer_if: *const WlInterface,
}
unsafe impl Send for Lib {}
unsafe impl Sync for Lib {}

struct Xkb {
    context_new: unsafe extern "C" fn(u32) -> P,
    keymap_new_from_string: unsafe extern "C" fn(P, *const c_char, u32, u32) -> P,
    keymap_unref: unsafe extern "C" fn(P),
    state_new: unsafe extern "C" fn(P) -> P,
    state_unref: unsafe extern "C" fn(P),
    state_update_mask: unsafe extern "C" fn(P, u32, u32, u32, u32, u32, u32) -> u32,
    state_key_get_utf8: unsafe extern "C" fn(P, u32, *mut c_char, usize) -> i32,
    state_mod_name_is_active: unsafe extern "C" fn(P, *const c_char, u32) -> i32,
    keymap_key_repeats: unsafe extern "C" fn(P, u32) -> i32,
}
unsafe impl Send for Xkb {}
unsafe impl Sync for Xkb {}

extern "C" {
    fn dlopen(name: *const c_char, flags: i32) -> P;
    fn dlsym(h: P, name: *const c_char) -> P;
    fn memfd_create(name: *const c_char, flags: u32) -> i32;
    fn ftruncate(fd: i32, len: i64) -> i32;
    fn mmap(addr: P, len: usize, prot: i32, flags: i32, fd: i32, off: i64) -> P;
    fn munmap(addr: P, len: usize) -> i32;
    fn close(fd: i32) -> i32;
    fn read(fd: i32, buf: *mut c_void, n: usize) -> isize;
    fn write(fd: i32, buf: *const c_void, n: usize) -> isize;
    fn pipe2(fds: *mut i32, flags: i32) -> i32;
    fn poll(fds: *mut PollFd, n: u64, timeout: i32) -> i32;
}
#[repr(C)]
struct PollFd {
    fd: i32,
    events: i16,
    revents: i16,
}

fn sym(h: P, name: &str) -> Option<P> {
    let c = CString::new(name).ok()?;
    let p = unsafe { dlsym(h, c.as_ptr()) };
    if p.is_null() { None } else { Some(p) }
}

fn lib() -> Option<&'static Lib> {
    static L: OnceLock<Option<Lib>> = OnceLock::new();
    L.get_or_init(|| {
        let name = CString::new("libwayland-client.so.0").ok()?;
        let h = unsafe { dlopen(name.as_ptr(), 2) };
        if h.is_null() {
            return None;
        }
        macro_rules! f {
            ($n:expr) => {
                unsafe { std::mem::transmute(sym(h, $n)?) }
            };
        }
        Some(Lib {
            display_connect: f!("wl_display_connect"),
            display_get_fd: f!("wl_display_get_fd"),
            display_dispatch_pending: f!("wl_display_dispatch_pending"),
            display_prepare_read: f!("wl_display_prepare_read"),
            display_read_events: f!("wl_display_read_events"),
            display_cancel_read: f!("wl_display_cancel_read"),
            display_flush: f!("wl_display_flush"),
            display_roundtrip: f!("wl_display_roundtrip"),
            display_get_error: f!("wl_display_get_error"),
            marshal: f!("wl_proxy_marshal_array_flags"),
            add_listener: f!("wl_proxy_add_listener"),
            destroy: f!("wl_proxy_destroy"),
            get_version: f!("wl_proxy_get_version"),
            registry_if: sym(h, "wl_registry_interface")? as *const WlInterface,
            compositor_if: sym(h, "wl_compositor_interface")? as *const WlInterface,
            surface_if: sym(h, "wl_surface_interface")? as *const WlInterface,
            region_if: sym(h, "wl_region_interface")? as *const WlInterface,
            shm_if: sym(h, "wl_shm_interface")? as *const WlInterface,
            shm_pool_if: sym(h, "wl_shm_pool_interface")? as *const WlInterface,
            buffer_if: sym(h, "wl_buffer_interface")? as *const WlInterface,
            seat_if: sym(h, "wl_seat_interface")? as *const WlInterface,
            pointer_if: sym(h, "wl_pointer_interface")? as *const WlInterface,
            keyboard_if: sym(h, "wl_keyboard_interface")? as *const WlInterface,
            output_if: sym(h, "wl_output_interface")? as *const WlInterface,
            callback_if: sym(h, "wl_callback_interface")? as *const WlInterface,
            ddm_if: sym(h, "wl_data_device_manager_interface")? as *const WlInterface,
            data_device_if: sym(h, "wl_data_device_interface")? as *const WlInterface,
            data_source_if: sym(h, "wl_data_source_interface")? as *const WlInterface,
            data_offer_if: sym(h, "wl_data_offer_interface")? as *const WlInterface,
        })
    })
    .as_ref()
}

fn xkb() -> Option<&'static Xkb> {
    static X: OnceLock<Option<Xkb>> = OnceLock::new();
    X.get_or_init(|| {
        let name = CString::new("libxkbcommon.so.0").ok()?;
        let h = unsafe { dlopen(name.as_ptr(), 2) };
        if h.is_null() {
            return None;
        }
        macro_rules! f {
            ($n:expr) => {
                unsafe { std::mem::transmute(sym(h, $n)?) }
            };
        }
        Some(Xkb {
            context_new: f!("xkb_context_new"),
            keymap_new_from_string: f!("xkb_keymap_new_from_string"),
            keymap_unref: f!("xkb_keymap_unref"),
            state_new: f!("xkb_state_new"),
            state_unref: f!("xkb_state_unref"),
            state_update_mask: f!("xkb_state_update_mask"),
            state_key_get_utf8: f!("xkb_state_key_get_utf8"),
            state_mod_name_is_active: f!("xkb_state_mod_name_is_active"),
            keymap_key_repeats: f!("xkb_keymap_key_repeats"),
        })
    })
    .as_ref()
}

// ---------------------------------------------------------------------------
// Protocol tables (from xdg-shell.xml, xdg-decoration-unstable-v1.xml,
// fractional-scale-v1.xml, viewporter.xml, cursor-shape-v1.xml,
// xdg-activation-v1.xml, text-input-unstable-v3.xml).

const N: *const WlInterface = std::ptr::null();

macro_rules! cs {
    ($s:expr) => {
        concat!($s, "\0").as_ptr() as *const c_char
    };
}
macro_rules! msg {
    ($name:expr, $sig:expr, $types:expr) => {
        WlMessage { name: cs!($name), signature: cs!($sig), types: $types }
    };
}

// Core interfaces live in libwayland; their addresses are only known at runtime,
// so type slots that name them are filled in by `fix_types` before first use.
static mut T_NULL: [*const WlInterface; 8] = [N; 8];
static mut T_WM_POSITIONER: [*const WlInterface; 1] = [N];
static mut T_WM_XDG_SURFACE: [*const WlInterface; 2] = [N; 2];
static mut T_XS_TOPLEVEL: [*const WlInterface; 1] = [N];
static mut T_XS_POPUP: [*const WlInterface; 3] = [N; 3];
static mut T_TL_PARENT: [*const WlInterface; 1] = [N];
static mut T_TL_SEAT: [*const WlInterface; 4] = [N; 4];
static mut T_TL_OUTPUT: [*const WlInterface; 1] = [N];
static mut T_POP_SEAT: [*const WlInterface; 2] = [N; 2];
static mut T_POP_POS: [*const WlInterface; 2] = [N; 2];
static mut T_DEC_GET: [*const WlInterface; 2] = [N; 2];
static mut T_FS_GET: [*const WlInterface; 2] = [N; 2];
static mut T_VP_GET: [*const WlInterface; 2] = [N; 2];
static mut T_CS_GET: [*const WlInterface; 2] = [N; 2];
static mut T_ACT_TOKEN: [*const WlInterface; 1] = [N];
static mut T_ACT_ACTIVATE: [*const WlInterface; 2] = [N; 2];
static mut T_TOK_SERIAL: [*const WlInterface; 2] = [N; 2];
static mut T_TOK_SURFACE: [*const WlInterface; 1] = [N];
static mut T_TI_GET: [*const WlInterface; 2] = [N; 2];
static mut T_TI_SURFACE: [*const WlInterface; 1] = [N];

macro_rules! tp {
    ($t:ident) => {
        unsafe { (&raw const $t) as *const *const WlInterface }
    };
}

static XDG_WM_BASE_REQ: [WlMessage; 4] = [
    msg!("destroy", "", tp!(T_NULL)),
    msg!("create_positioner", "n", tp!(T_WM_POSITIONER)),
    msg!("get_xdg_surface", "no", tp!(T_WM_XDG_SURFACE)),
    msg!("pong", "u", tp!(T_NULL)),
];
static XDG_WM_BASE_EV: [WlMessage; 1] = [msg!("ping", "u", tp!(T_NULL))];
pub static XDG_WM_BASE_IF: WlInterface = WlInterface { name: cs!("xdg_wm_base"), version: 6, method_count: 4, methods: XDG_WM_BASE_REQ.as_ptr(), event_count: 1, events: XDG_WM_BASE_EV.as_ptr() };

static XDG_POSITIONER_REQ: [WlMessage; 10] = [
    msg!("destroy", "", tp!(T_NULL)),
    msg!("set_size", "ii", tp!(T_NULL)),
    msg!("set_anchor_rect", "iiii", tp!(T_NULL)),
    msg!("set_anchor", "u", tp!(T_NULL)),
    msg!("set_gravity", "u", tp!(T_NULL)),
    msg!("set_constraint_adjustment", "u", tp!(T_NULL)),
    msg!("set_offset", "ii", tp!(T_NULL)),
    msg!("set_reactive", "3", tp!(T_NULL)),
    msg!("set_parent_size", "3ii", tp!(T_NULL)),
    msg!("set_parent_configure", "3u", tp!(T_NULL)),
];
pub static XDG_POSITIONER_IF: WlInterface = WlInterface { name: cs!("xdg_positioner"), version: 6, method_count: 10, methods: XDG_POSITIONER_REQ.as_ptr(), event_count: 0, events: std::ptr::null() };

static XDG_SURFACE_REQ: [WlMessage; 5] = [
    msg!("destroy", "", tp!(T_NULL)),
    msg!("get_toplevel", "n", tp!(T_XS_TOPLEVEL)),
    msg!("get_popup", "n?oo", tp!(T_XS_POPUP)),
    msg!("set_window_geometry", "iiii", tp!(T_NULL)),
    msg!("ack_configure", "u", tp!(T_NULL)),
];
static XDG_SURFACE_EV: [WlMessage; 1] = [msg!("configure", "u", tp!(T_NULL))];
pub static XDG_SURFACE_IF: WlInterface = WlInterface { name: cs!("xdg_surface"), version: 6, method_count: 5, methods: XDG_SURFACE_REQ.as_ptr(), event_count: 1, events: XDG_SURFACE_EV.as_ptr() };

static XDG_TOPLEVEL_REQ: [WlMessage; 14] = [
    msg!("destroy", "", tp!(T_NULL)),
    msg!("set_parent", "?o", tp!(T_TL_PARENT)),
    msg!("set_title", "s", tp!(T_NULL)),
    msg!("set_app_id", "s", tp!(T_NULL)),
    msg!("show_window_menu", "ouii", tp!(T_TL_SEAT)),
    msg!("move", "ou", tp!(T_TL_SEAT)),
    msg!("resize", "ouu", tp!(T_TL_SEAT)),
    msg!("set_max_size", "ii", tp!(T_NULL)),
    msg!("set_min_size", "ii", tp!(T_NULL)),
    msg!("set_maximized", "", tp!(T_NULL)),
    msg!("unset_maximized", "", tp!(T_NULL)),
    msg!("set_fullscreen", "?o", tp!(T_TL_OUTPUT)),
    msg!("unset_fullscreen", "", tp!(T_NULL)),
    msg!("set_minimized", "", tp!(T_NULL)),
];
static XDG_TOPLEVEL_EV: [WlMessage; 4] = [
    msg!("configure", "iia", tp!(T_NULL)),
    msg!("close", "", tp!(T_NULL)),
    msg!("configure_bounds", "4ii", tp!(T_NULL)),
    msg!("wm_capabilities", "5a", tp!(T_NULL)),
];
pub static XDG_TOPLEVEL_IF: WlInterface = WlInterface { name: cs!("xdg_toplevel"), version: 6, method_count: 14, methods: XDG_TOPLEVEL_REQ.as_ptr(), event_count: 4, events: XDG_TOPLEVEL_EV.as_ptr() };

static XDG_POPUP_REQ: [WlMessage; 3] = [msg!("destroy", "", tp!(T_NULL)), msg!("grab", "ou", tp!(T_POP_SEAT)), msg!("reposition", "3ou", tp!(T_POP_POS))];
static XDG_POPUP_EV: [WlMessage; 3] = [msg!("configure", "iiii", tp!(T_NULL)), msg!("popup_done", "", tp!(T_NULL)), msg!("repositioned", "3u", tp!(T_NULL))];
pub static XDG_POPUP_IF: WlInterface = WlInterface { name: cs!("xdg_popup"), version: 6, method_count: 3, methods: XDG_POPUP_REQ.as_ptr(), event_count: 3, events: XDG_POPUP_EV.as_ptr() };

static DEC_MGR_REQ: [WlMessage; 2] = [msg!("destroy", "", tp!(T_NULL)), msg!("get_toplevel_decoration", "no", tp!(T_DEC_GET))];
pub static DEC_MGR_IF: WlInterface = WlInterface { name: cs!("zxdg_decoration_manager_v1"), version: 1, method_count: 2, methods: DEC_MGR_REQ.as_ptr(), event_count: 0, events: std::ptr::null() };
static DEC_REQ: [WlMessage; 3] = [msg!("destroy", "", tp!(T_NULL)), msg!("set_mode", "u", tp!(T_NULL)), msg!("unset_mode", "", tp!(T_NULL))];
static DEC_EV: [WlMessage; 1] = [msg!("configure", "u", tp!(T_NULL))];
pub static DEC_IF: WlInterface = WlInterface { name: cs!("zxdg_toplevel_decoration_v1"), version: 1, method_count: 3, methods: DEC_REQ.as_ptr(), event_count: 1, events: DEC_EV.as_ptr() };

static FS_MGR_REQ: [WlMessage; 2] = [msg!("destroy", "", tp!(T_NULL)), msg!("get_fractional_scale", "no", tp!(T_FS_GET))];
pub static FS_MGR_IF: WlInterface = WlInterface { name: cs!("wp_fractional_scale_manager_v1"), version: 1, method_count: 2, methods: FS_MGR_REQ.as_ptr(), event_count: 0, events: std::ptr::null() };
static FS_REQ: [WlMessage; 1] = [msg!("destroy", "", tp!(T_NULL))];
static FS_EV: [WlMessage; 1] = [msg!("preferred_scale", "u", tp!(T_NULL))];
pub static FS_IF: WlInterface = WlInterface { name: cs!("wp_fractional_scale_v1"), version: 1, method_count: 1, methods: FS_REQ.as_ptr(), event_count: 1, events: FS_EV.as_ptr() };

static VPR_REQ: [WlMessage; 2] = [msg!("destroy", "", tp!(T_NULL)), msg!("get_viewport", "no", tp!(T_VP_GET))];
pub static VIEWPORTER_IF: WlInterface = WlInterface { name: cs!("wp_viewporter"), version: 1, method_count: 2, methods: VPR_REQ.as_ptr(), event_count: 0, events: std::ptr::null() };
static VP_REQ: [WlMessage; 3] = [msg!("destroy", "", tp!(T_NULL)), msg!("set_source", "ffff", tp!(T_NULL)), msg!("set_destination", "ii", tp!(T_NULL))];
pub static VIEWPORT_IF: WlInterface = WlInterface { name: cs!("wp_viewport"), version: 1, method_count: 3, methods: VP_REQ.as_ptr(), event_count: 0, events: std::ptr::null() };

static CS_MGR_REQ: [WlMessage; 3] = [msg!("destroy", "", tp!(T_NULL)), msg!("get_pointer", "no", tp!(T_CS_GET)), msg!("get_tablet_tool_v2", "no", tp!(T_CS_GET))];
pub static CS_MGR_IF: WlInterface = WlInterface { name: cs!("wp_cursor_shape_manager_v1"), version: 1, method_count: 3, methods: CS_MGR_REQ.as_ptr(), event_count: 0, events: std::ptr::null() };
static CS_DEV_REQ: [WlMessage; 2] = [msg!("destroy", "", tp!(T_NULL)), msg!("set_shape", "uu", tp!(T_NULL))];
pub static CS_DEV_IF: WlInterface = WlInterface { name: cs!("wp_cursor_shape_device_v1"), version: 1, method_count: 2, methods: CS_DEV_REQ.as_ptr(), event_count: 0, events: std::ptr::null() };

static ACT_REQ: [WlMessage; 3] = [msg!("destroy", "", tp!(T_NULL)), msg!("get_activation_token", "n", tp!(T_ACT_TOKEN)), msg!("activate", "so", tp!(T_ACT_ACTIVATE))];
pub static ACTIVATION_IF: WlInterface = WlInterface { name: cs!("xdg_activation_v1"), version: 1, method_count: 3, methods: ACT_REQ.as_ptr(), event_count: 0, events: std::ptr::null() };
static TOK_REQ: [WlMessage; 5] = [msg!("set_serial", "uo", tp!(T_TOK_SERIAL)), msg!("set_app_id", "s", tp!(T_NULL)), msg!("set_surface", "o", tp!(T_TOK_SURFACE)), msg!("commit", "", tp!(T_NULL)), msg!("destroy", "", tp!(T_NULL))];
static TOK_EV: [WlMessage; 1] = [msg!("done", "s", tp!(T_NULL))];
pub static TOKEN_IF: WlInterface = WlInterface { name: cs!("xdg_activation_token_v1"), version: 1, method_count: 5, methods: TOK_REQ.as_ptr(), event_count: 1, events: TOK_EV.as_ptr() };

static TI_MGR_REQ: [WlMessage; 2] = [msg!("destroy", "", tp!(T_NULL)), msg!("get_text_input", "no", tp!(T_TI_GET))];
pub static TI_MGR_IF: WlInterface = WlInterface { name: cs!("zwp_text_input_manager_v3"), version: 1, method_count: 2, methods: TI_MGR_REQ.as_ptr(), event_count: 0, events: std::ptr::null() };
static TI_REQ: [WlMessage; 8] = [
    msg!("destroy", "", tp!(T_NULL)),
    msg!("enable", "", tp!(T_NULL)),
    msg!("disable", "", tp!(T_NULL)),
    msg!("set_surrounding_text", "sii", tp!(T_NULL)),
    msg!("set_text_change_cause", "u", tp!(T_NULL)),
    msg!("set_content_type", "uu", tp!(T_NULL)),
    msg!("set_cursor_rectangle", "iiii", tp!(T_NULL)),
    msg!("commit", "", tp!(T_NULL)),
];
static TI_EV: [WlMessage; 6] = [
    msg!("enter", "o", tp!(T_TI_SURFACE)),
    msg!("leave", "o", tp!(T_TI_SURFACE)),
    msg!("preedit_string", "?sii", tp!(T_NULL)),
    msg!("commit_string", "?s", tp!(T_NULL)),
    msg!("delete_surrounding_text", "uu", tp!(T_NULL)),
    msg!("done", "u", tp!(T_NULL)),
];
pub static TI_IF: WlInterface = WlInterface { name: cs!("zwp_text_input_v3"), version: 1, method_count: 8, methods: TI_REQ.as_ptr(), event_count: 6, events: TI_EV.as_ptr() };

fn fix_types(l: &Lib) {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| unsafe {
        T_WM_POSITIONER = [&XDG_POSITIONER_IF];
        T_WM_XDG_SURFACE = [&XDG_SURFACE_IF, l.surface_if];
        T_XS_TOPLEVEL = [&XDG_TOPLEVEL_IF];
        T_XS_POPUP = [&XDG_POPUP_IF, &XDG_SURFACE_IF, &XDG_POSITIONER_IF];
        T_TL_PARENT = [&XDG_TOPLEVEL_IF];
        T_TL_SEAT = [l.seat_if, N, N, N];
        T_TL_OUTPUT = [l.output_if];
        T_POP_SEAT = [l.seat_if, N];
        T_POP_POS = [&XDG_POSITIONER_IF, N];
        T_DEC_GET = [&DEC_IF, &XDG_TOPLEVEL_IF];
        T_FS_GET = [&FS_IF, l.surface_if];
        T_VP_GET = [&VIEWPORT_IF, l.surface_if];
        T_CS_GET = [&CS_DEV_IF, l.pointer_if];
        T_ACT_TOKEN = [&TOKEN_IF];
        T_ACT_ACTIVATE = [N, l.surface_if];
        T_TOK_SERIAL = [N, l.seat_if];
        T_TOK_SURFACE = [l.surface_if];
        T_TI_GET = [&TI_IF, l.seat_if];
        T_TI_SURFACE = [l.surface_if];
    });
}

/// `wl_proxy_marshal_array_flags`. `new_if` creates a proxy of that interface.
unsafe fn req(p: P, op: u32, new_if: *const WlInterface, args: &mut [Arg]) -> P {
    let Some(l) = lib() else { return std::ptr::null_mut() };
    if p.is_null() {
        return std::ptr::null_mut();
    }
    let ver = unsafe { (l.get_version)(p) };
    unsafe { (l.marshal)(p, op, new_if, ver, 0, args.as_mut_ptr()) }
}
unsafe fn req_v(p: P, op: u32, new_if: *const WlInterface, ver: u32, args: &mut [Arg]) -> P {
    let Some(l) = lib() else { return std::ptr::null_mut() };
    unsafe { (l.marshal)(p, op, new_if, ver, 0, args.as_mut_ptr()) }
}
/// Destructor request (also frees the proxy).
unsafe fn req_destroy(p: P, op: u32) {
    let Some(l) = lib() else { return };
    if p.is_null() {
        return;
    }
    let ver = unsafe { (l.get_version)(p) };
    unsafe { (l.marshal)(p, op, std::ptr::null(), ver, 1, [Arg { u: 0 }].as_mut_ptr()) };
}
fn ai(i: i32) -> Arg {
    Arg { i }
}
fn au(u: u32) -> Arg {
    Arg { u }
}
fn ao(o: P) -> Arg {
    Arg { o }
}
fn an() -> Arg {
    Arg { n: 0 }
}
fn ah(h: i32) -> Arg {
    Arg { h }
}
fn listen(p: P, vtable: *const c_void) {
    if let Some(l) = lib() {
        if !p.is_null() {
            unsafe { (l.add_listener)(p, vtable, std::ptr::null_mut()) };
        }
    }
}

// ---------------------------------------------------------------------------
// State

struct Buf {
    buffer: P,
    busy: bool,
    w: i32,
    h: i32,
    stride: usize,
    data: *mut u8,
    len: usize,
    cap: usize,
    fd: i32,
    pool: P,
    stale: (i32, i32, i32, i32),
}

struct Surf {
    id: u64,
    win: u64,
    surface: P,
    xdg: P,
    toplevel: P,
    decoration: P,
    fractional: P,
    viewport: P,
    configured: bool,
    pending_serial: Option<u32>,
    pending_size: (i32, i32),
    pending_states: Vec<u32>,
    deferred_configure: Option<(u32, i32, i32, bool, bool, bool, bool, bool)>,
    last_resize_at: Option<std::time::Instant>,
    frame_pending: bool,
    frame_pending_since: Option<std::time::Instant>,
    redraw_after_frame: bool,
    bufs: Vec<Buf>,
    scale120: u32,
    int_scale: i32,
    logical: (i32, i32),
    info: SurfaceInfo,
    activated: bool,
}

struct Seat {
    seat: P,
    pointer: P,
    keyboard: P,
    cursor_dev: P,
    data_device: P,
    text_input: P,
    pointer_serial: u32,
    last_serial: u32,
    pointer_surface: u64,
    keyboard_surface: u64,
    xkb_ctx: P,
    xkb_map: P,
    xkb_state: P,
    repeat_rate: i32,
    repeat_delay: i32,
    repeat_key: Option<u32>,
    repeat_timer: usize,
    cursor_shape: u32,
    axis: (f64, f64, bool, bool),
    axis_active: bool,
}

struct Offer {
    offer: P,
    mimes: Vec<String>,
}

struct Output {
    name_id: u32,
    proxy: P,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    scale: i32,
    name: String,
}

struct State {
    display: P,
    registry: P,
    compositor: P,
    shm: P,
    wm: P,
    dec_mgr: P,
    fs_mgr: P,
    viewporter: P,
    cs_mgr: P,
    ddm: P,
    activation: P,
    ti_mgr: P,
    seat: Seat,
    outputs: Vec<Output>,
    surfs: Vec<Surf>,
    selection: Option<Offer>,
    offers: Vec<Offer>,
    own_source: P,
    own_provider: Option<Arc<dyn Fn(&str) -> Option<Vec<u8>> + Send + Sync>>,
    next_id: u64,
    preedit: Option<(String, i32, i32)>,
    commit: Option<String>,
    ti_enabled: bool,
    composing: bool,
}
unsafe impl Send for State {}

static ST: Mutex<Option<State>> = Mutex::new(None);

fn with<R>(f: impl FnOnce(&mut State) -> R) -> Option<R> {
    let mut g = ST.lock().unwrap_or_else(|e| e.into_inner());
    g.as_mut().map(f)
}

fn surf_by_proxy(st: &State, surface: P) -> Option<&Surf> {
    st.surfs.iter().find(|s| s.surface == surface)
}

// ---------------------------------------------------------------------------
// Connection

pub fn connect() -> bool {
    if ST.lock().unwrap_or_else(|e| e.into_inner()).is_some() {
        return true;
    }
    let Some(l) = lib() else { return false };
    fix_types(l);
    let d = unsafe { (l.display_connect)(std::ptr::null()) };
    if d.is_null() {
        return false;
    }
    let registry = unsafe { req_v(d, 1, l.registry_if, 1, &mut [an()]) };
    *ST.lock().unwrap_or_else(|e| e.into_inner()) = Some(State {
        display: d,
        registry,
        compositor: std::ptr::null_mut(),
        shm: std::ptr::null_mut(),
        wm: std::ptr::null_mut(),
        dec_mgr: std::ptr::null_mut(),
        fs_mgr: std::ptr::null_mut(),
        viewporter: std::ptr::null_mut(),
        cs_mgr: std::ptr::null_mut(),
        ddm: std::ptr::null_mut(),
        activation: std::ptr::null_mut(),
        ti_mgr: std::ptr::null_mut(),
        seat: Seat {
            seat: std::ptr::null_mut(),
            pointer: std::ptr::null_mut(),
            keyboard: std::ptr::null_mut(),
            cursor_dev: std::ptr::null_mut(),
            data_device: std::ptr::null_mut(),
            text_input: std::ptr::null_mut(),
            pointer_serial: 0,
            last_serial: 0,
            pointer_surface: 0,
            keyboard_surface: 0,
            xkb_ctx: std::ptr::null_mut(),
            xkb_map: std::ptr::null_mut(),
            xkb_state: std::ptr::null_mut(),
            repeat_rate: 25,
            repeat_delay: 600,
            repeat_key: None,
            repeat_timer: 0,
            cursor_shape: 1,
            axis: (0.0, 0.0, false, false),
            axis_active: false,
        },
        outputs: Vec::new(),
        surfs: Vec::new(),
        selection: None,
        offers: Vec::new(),
        own_source: std::ptr::null_mut(),
        own_provider: None,
        next_id: 1,
        preedit: None,
        commit: None,
        ti_enabled: false,
        composing: false,
    });
    listen(registry, &REGISTRY_L as *const _ as *const c_void);
    unsafe { (l.display_roundtrip)(d) };
    // Second roundtrip: seat capabilities, output geometry, shm formats.
    unsafe { (l.display_roundtrip)(d) };
    let ok = with(|s| !s.compositor.is_null() && !s.shm.is_null() && !s.wm.is_null()).unwrap_or(false);
    if !ok {
        eprintln!("obuntu-mac: AppKit: the Wayland compositor lacks wl_compositor/wl_shm/xdg_wm_base; windows stay off-screen");
        *ST.lock().unwrap_or_else(|e| e.into_inner()) = None;
        return false;
    }
    true
}

fn display() -> P {
    with(|s| s.display).unwrap_or(std::ptr::null_mut())
}

// wl_registry
#[repr(C)]
struct RegistryL {
    global: unsafe extern "C" fn(P, P, u32, *const c_char, u32),
    global_remove: unsafe extern "C" fn(P, P, u32),
}
static REGISTRY_L: RegistryL = RegistryL { global: reg_global, global_remove: reg_remove };

unsafe extern "C" fn reg_global(_: P, reg: P, name: u32, iface: *const c_char, version: u32) {
    let Some(l) = lib() else { return };
    let iname = unsafe { CStr::from_ptr(iface) }.to_string_lossy().into_owned();
    let bind = |ifp: *const WlInterface, want: u32| -> P {
        let v = version.min(want);
        unsafe { req_v(reg, 0, ifp, v, &mut [au(name), Arg { s: (*ifp).name }, au(v), an()]) }
    };
    match iname.as_str() {
        "wl_compositor" => {
            let p = bind(l.compositor_if, 6);
            with(|s| s.compositor = p);
        }
        "wl_shm" => {
            let p = bind(l.shm_if, 1);
            with(|s| s.shm = p);
        }
        "xdg_wm_base" => {
            let p = bind(&XDG_WM_BASE_IF, 5);
            listen(p, &WM_L as *const _ as *const c_void);
            with(|s| s.wm = p);
        }
        "zxdg_decoration_manager_v1" => {
            let p = bind(&DEC_MGR_IF, 1);
            with(|s| s.dec_mgr = p);
        }
        "wp_fractional_scale_manager_v1" => {
            let p = bind(&FS_MGR_IF, 1);
            with(|s| s.fs_mgr = p);
        }
        "wp_viewporter" => {
            let p = bind(&VIEWPORTER_IF, 1);
            with(|s| s.viewporter = p);
        }
        "wp_cursor_shape_manager_v1" => {
            let p = bind(&CS_MGR_IF, 1);
            with(|s| s.cs_mgr = p);
        }
        "wl_data_device_manager" => {
            let p = bind(l.ddm_if, 3);
            with(|s| s.ddm = p);
        }
        "xdg_activation_v1" => {
            let p = bind(&ACTIVATION_IF, 1);
            with(|s| s.activation = p);
        }
        "zwp_text_input_manager_v3" => {
            let p = bind(&TI_MGR_IF, 1);
            with(|s| s.ti_mgr = p);
        }
        "wl_seat" => {
            let have = with(|s| !s.seat.seat.is_null()).unwrap_or(true);
            if !have {
                let p = bind(l.seat_if, 7);
                listen(p, &SEAT_L as *const _ as *const c_void);
                with(|s| s.seat.seat = p);
            }
        }
        "wl_output" => {
            let p = bind(l.output_if, 4);
            listen(p, &OUTPUT_L as *const _ as *const c_void);
            with(|s| s.outputs.push(Output { name_id: name, proxy: p, x: 0, y: 0, w: 0, h: 0, scale: 1, name: String::new() }));
        }
        _ => {}
    }
    // Late globals (seat arriving after the manager, or the reverse).
    attach_seat_extras();
}
unsafe extern "C" fn reg_remove(_: P, _: P, name: u32) {
    with(|s| s.outputs.retain(|o| o.name_id != name));
}

fn attach_seat_extras() {
    let Some(l) = lib() else { return };
    let (seat, ddm, dd, ti_mgr, ti) = with(|s| (s.seat.seat, s.ddm, s.seat.data_device, s.ti_mgr, s.seat.text_input)).unwrap_or((std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut()));
    if seat.is_null() {
        return;
    }
    if !ddm.is_null() && dd.is_null() {
        let p = unsafe { req(ddm, 1, l.data_device_if, &mut [an(), ao(seat)]) };
        listen(p, &DD_L as *const _ as *const c_void);
        with(|s| s.seat.data_device = p);
    }
    if !ti_mgr.is_null() && ti.is_null() {
        let p = unsafe { req(ti_mgr, 1, &TI_IF, &mut [an(), ao(seat)]) };
        listen(p, &TI_L as *const _ as *const c_void);
        with(|s| s.seat.text_input = p);
    }
}

// xdg_wm_base
#[repr(C)]
struct WmL {
    ping: unsafe extern "C" fn(P, P, u32),
}
static WM_L: WmL = WmL { ping: wm_ping };
unsafe extern "C" fn wm_ping(_: P, wm: P, serial: u32) {
    unsafe { req(wm, 3, std::ptr::null(), &mut [au(serial)]) };
}

// wl_output
#[repr(C)]
struct OutputL {
    geometry: unsafe extern "C" fn(P, P, i32, i32, i32, i32, i32, *const c_char, *const c_char, i32),
    mode: unsafe extern "C" fn(P, P, u32, i32, i32, i32),
    done: unsafe extern "C" fn(P, P),
    scale: unsafe extern "C" fn(P, P, i32),
    name: unsafe extern "C" fn(P, P, *const c_char),
    description: unsafe extern "C" fn(P, P, *const c_char),
}
static OUTPUT_L: OutputL = OutputL { geometry: out_geometry, mode: out_mode, done: out_done, scale: out_scale, name: out_name, description: out_desc };
unsafe extern "C" fn out_geometry(_: P, o: P, x: i32, y: i32, _pw: i32, _ph: i32, _sub: i32, _make: *const c_char, _model: *const c_char, _t: i32) {
    with(|s| {
        if let Some(out) = s.outputs.iter_mut().find(|q| q.proxy == o) {
            out.x = x;
            out.y = y;
        }
    });
}
unsafe extern "C" fn out_mode(_: P, o: P, flags: u32, w: i32, h: i32, _refresh: i32) {
    if flags & 1 == 0 {
        return;
    }
    with(|s| {
        if let Some(out) = s.outputs.iter_mut().find(|q| q.proxy == o) {
            out.w = w;
            out.h = h;
        }
    });
}
unsafe extern "C" fn out_scale(_: P, o: P, f: i32) {
    with(|s| {
        if let Some(out) = s.outputs.iter_mut().find(|q| q.proxy == o) {
            out.scale = f.max(1);
        }
    });
}
unsafe extern "C" fn out_name(_: P, o: P, n: *const c_char) {
    let name = unsafe { CStr::from_ptr(n) }.to_string_lossy().into_owned();
    with(|s| {
        if let Some(out) = s.outputs.iter_mut().find(|q| q.proxy == o) {
            out.name = name;
        }
    });
}
unsafe extern "C" fn out_desc(_: P, _: P, _: *const c_char) {}
unsafe extern "C" fn out_done(_: P, o: P) {
    let info = with(|s| s.outputs.iter().find(|q| q.proxy == o).map(|q| (q.name_id, q.x, q.y, q.w, q.h, q.scale, q.name.clone()))).flatten();
    if let Some((id, x, y, w, h, scale, name)) = info {
        if w > 0 && h > 0 {
            let sc = scale.max(1) as f64;
            super::screen::note_output(id, x as f64, y as f64, w as f64 / sc, h as f64 / sc, sc, &name);
        }
    }
}

// ---------------------------------------------------------------------------
// Surfaces

#[repr(C)]
struct SurfaceL {
    enter: unsafe extern "C" fn(P, P, P),
    leave: unsafe extern "C" fn(P, P, P),
    preferred_buffer_scale: unsafe extern "C" fn(P, P, i32),
    preferred_buffer_transform: unsafe extern "C" fn(P, P, u32),
}
static SURFACE_L: SurfaceL = SurfaceL { enter: s_enter, leave: s_leave, preferred_buffer_scale: s_pref_scale, preferred_buffer_transform: s_pref_transform };
unsafe extern "C" fn s_enter(_: P, surface: P, output: P) {
    // Without fractional-scale/preferred-buffer-scale, use the output's integer scale.
    let r = with(|s| {
        let sc = s.outputs.iter().find(|o| o.proxy == output).map(|o| o.scale).unwrap_or(1);
        let surf = s.surfs.iter_mut().find(|x| x.surface == surface)?;
        if surf.fractional.is_null() && surf.int_scale != sc {
            surf.int_scale = sc;
            return Some((surf.win, sc as f64));
        }
        None
    })
    .flatten();
    if let Some((win, sc)) = r {
        window::on_scale(win, sc);
    }
}
unsafe extern "C" fn s_leave(_: P, _: P, _: P) {}
unsafe extern "C" fn s_pref_scale(_: P, surface: P, f: i32) {
    let r = with(|s| {
        let surf = s.surfs.iter_mut().find(|x| x.surface == surface)?;
        if surf.fractional.is_null() && surf.int_scale != f {
            surf.int_scale = f.max(1);
            return Some((surf.win, f.max(1) as f64));
        }
        None
    })
    .flatten();
    if let Some((win, sc)) = r {
        window::on_scale(win, sc);
    }
}
unsafe extern "C" fn s_pref_transform(_: P, _: P, _: u32) {}

#[repr(C)]
struct XdgSurfaceL {
    configure: unsafe extern "C" fn(P, P, u32),
}
static XDG_SURFACE_L: XdgSurfaceL = XdgSurfaceL { configure: xs_configure };
unsafe extern "C" fn xs_configure(_: P, xdg: P, serial: u32) {
    with(|s| {
        let Some(surf) = s.surfs.iter_mut().find(|x| x.xdg == xdg) else { return };
        let (w, h) = surf.pending_size;
        let states = std::mem::take(&mut surf.pending_states);
        surf.pending_serial = Some(serial);
        let prev_first = surf.deferred_configure.map(|c| c.6).unwrap_or(false);
        let first = !surf.configured || prev_first;
        surf.configured = true;
        let full = states.contains(&2);
        let max = states.contains(&1);
        let resizing = states.contains(&3);
        let focused = states.contains(&4);
        surf.activated = focused;
        // Coalesce burst configure events from the compositor (e.g. live Hyprland drag-resize)
        // so only the latest (serial, w, h) triggers a layout/windowDidResize/present cycle.
        surf.deferred_configure = Some((serial, w, h, full, max, resizing, focused, first));
    });
}

fn flush_deferred_configures() {
    let now = std::time::Instant::now();
    let pending: Vec<(P, u64, u32, i32, i32, bool, bool, bool, bool, bool)> = with(|s| {
        let mut out = Vec::new();
        for surf in s.surfs.iter_mut() {
            if let Some((serial, w, h, full, max, resizing, focused, first)) = surf.deferred_configure {
                // During active drag-resize, pace configure dispatch to ~70Hz unless the
                // compositor already finished the previous frame or resizing just ended,
                // keeping resize latency < 16ms while preventing resize backlogs.
                let throttle = resizing
                    && !first
                    && surf.frame_pending
                    && surf
                        .last_resize_at
                        .map(|t| now.duration_since(t) < std::time::Duration::from_millis(14))
                        .unwrap_or(false);
                if throttle {
                    continue;
                }
                surf.deferred_configure = None;
                if resizing {
                    surf.last_resize_at = Some(now);
                } else {
                    surf.last_resize_at = None;
                }
                out.push((surf.xdg, surf.win, serial, w, h, full, max, resizing, focused, first));
            }
        }
        out
    })
    .unwrap_or_default();
    for (xdg, win, serial, w, h, full, max, resizing, focused, first) in pending {
        unsafe { req(xdg, 4, std::ptr::null(), &mut [au(serial)]) };
        window::on_configure(win, w, h, full, max, resizing);
        if first {
            // Draw at the configured size now (the first buffer maps the window).
            let f = window::frame_of(win);
            window::add_dirty(win, super::support::rect(0.0, 0.0, f.size.width, f.size.height));
            window::display_now(win);
        }
        window::on_focus(win, focused);
    }
    flush();
}

#[repr(C)]
struct ToplevelL {
    configure: unsafe extern "C" fn(P, P, i32, i32, *mut WlArray),
    close: unsafe extern "C" fn(P, P),
    configure_bounds: unsafe extern "C" fn(P, P, i32, i32),
    wm_capabilities: unsafe extern "C" fn(P, P, *mut WlArray),
}
static TOPLEVEL_L: ToplevelL = ToplevelL { configure: tl_configure, close: tl_close, configure_bounds: tl_bounds, wm_capabilities: tl_caps };
unsafe extern "C" fn tl_configure(_: P, tl: P, w: i32, h: i32, states: *mut WlArray) {
    let mut v = Vec::new();
    if !states.is_null() {
        let a = unsafe { &*states };
        let n = a.size / 4;
        for i in 0..n {
            v.push(unsafe { *(a.data as *const u32).add(i) });
        }
    }
    with(|s| {
        if let Some(surf) = s.surfs.iter_mut().find(|x| x.toplevel == tl) {
            surf.pending_size = (w, h);
            surf.pending_states = v;
        }
    });
}
unsafe extern "C" fn tl_close(_: P, tl: P) {
    let win = with(|s| s.surfs.iter().find(|x| x.toplevel == tl).map(|x| x.win)).flatten();
    if let Some(w) = win {
        window::on_close_request(w);
    }
}
unsafe extern "C" fn tl_bounds(_: P, _: P, _: i32, _: i32) {}
unsafe extern "C" fn tl_caps(_: P, _: P, _: *mut WlArray) {}

#[repr(C)]
struct DecL {
    configure: unsafe extern "C" fn(P, P, u32),
}
static DEC_L: DecL = DecL { configure: dec_configure };
unsafe extern "C" fn dec_configure(_: P, _: P, _mode: u32) {}

#[repr(C)]
struct FsL {
    preferred_scale: unsafe extern "C" fn(P, P, u32),
}
static FS_L: FsL = FsL { preferred_scale: fs_scale };
unsafe extern "C" fn fs_scale(_: P, fs: P, scale120: u32) {
    let r = with(|s| {
        let surf = s.surfs.iter_mut().find(|x| x.fractional == fs)?;
        if surf.scale120 == scale120 {
            return None;
        }
        surf.scale120 = scale120;
        Some(surf.win)
    })
    .flatten();
    if let Some(w) = r {
        window::on_scale(w, scale120 as f64 / 120.0);
    }
}

#[repr(C)]
struct CallbackL {
    done: unsafe extern "C" fn(P, P, u32),
}
static FRAME_L: CallbackL = CallbackL { done: frame_done };
static FRAME_CBS: Mutex<Vec<(usize, u64)>> = Mutex::new(Vec::new());
unsafe extern "C" fn frame_done(_: P, cb: P, _t: u32) {
    if let Some(l) = lib() {
        unsafe { (l.destroy)(cb) };
    }
    let id = {
        let mut g = FRAME_CBS.lock().unwrap_or_else(|e| e.into_inner());
        let i = g.iter().position(|(c, _)| *c == cb as usize);
        i.map(|i| g.remove(i).1)
    };
    let Some(id) = id else { return };
    let redo: Vec<u64> = surf_field(id, |surf| {
        surf.frame_pending = false;
        surf.frame_pending_since = None;
        if surf.redraw_after_frame {
            surf.redraw_after_frame = false;
            vec![surf.win]
        } else {
            Vec::new()
        }
    })
    .unwrap_or_default();
    for w in redo {
        window::on_frame_ready(w);
    }
}

#[repr(C)]
struct BufferL {
    release: unsafe extern "C" fn(P, P),
}
static BUFFER_L: BufferL = BufferL { release: buf_release };
unsafe extern "C" fn buf_release(_: P, b: P) {
    with(|s| {
        for surf in s.surfs.iter_mut() {
            for buf in surf.bufs.iter_mut() {
                if buf.buffer == b {
                    buf.busy = false;
                }
            }
        }
    });
}

pub fn create_toplevel(win: u64, info: &SurfaceInfo) -> u64 {
    let Some(l) = lib() else { return 0 };
    let Some((comp, wm, dec_mgr, fs_mgr, vpr)) = with(|s| (s.compositor, s.wm, s.dec_mgr, s.fs_mgr, s.viewporter)) else { return 0 };
    let surface = unsafe { req(comp, 0, l.surface_if, &mut [an()]) };
    if surface.is_null() {
        return 0;
    }
    listen(surface, &SURFACE_L as *const _ as *const c_void);
    let xdg = unsafe { req(wm, 2, &XDG_SURFACE_IF, &mut [an(), ao(surface)]) };
    listen(xdg, &XDG_SURFACE_L as *const _ as *const c_void);
    let tl = unsafe { req(xdg, 1, &XDG_TOPLEVEL_IF, &mut [an()]) };
    listen(tl, &TOPLEVEL_L as *const _ as *const c_void);
    let decoration = if !dec_mgr.is_null() {
        let d = unsafe { req(dec_mgr, 1, &DEC_IF, &mut [an(), ao(tl)]) };
        listen(d, &DEC_L as *const _ as *const c_void);
        // Server side when the window is titled; borderless windows ask for none.
        unsafe { req(d, 1, std::ptr::null(), &mut [au(if info.decorated { 2 } else { 1 })]) };
        d
    } else {
        std::ptr::null_mut()
    };
    let (fractional, viewport) = if !fs_mgr.is_null() && !vpr.is_null() {
        let f = unsafe { req(fs_mgr, 1, &FS_IF, &mut [an(), ao(surface)]) };
        listen(f, &FS_L as *const _ as *const c_void);
        let v = unsafe { req(vpr, 1, &VIEWPORT_IF, &mut [an(), ao(surface)]) };
        (f, v)
    } else {
        (std::ptr::null_mut(), std::ptr::null_mut())
    };
    let id = with(|s| {
        let id = s.next_id;
        s.next_id += 1;
        s.surfs.push(Surf {
            id,
            win,
            surface,
            xdg,
            toplevel: tl,
            decoration,
            fractional,
            viewport,
            configured: false,
            pending_serial: None,
            pending_size: (0, 0),
            pending_states: Vec::new(),
            deferred_configure: None,
            last_resize_at: None,
            frame_pending: false,
            frame_pending_since: None,
            redraw_after_frame: false,
            bufs: Vec::new(),
            scale120: 120,
            int_scale: 1,
            logical: (info.width, info.height),
            info: info.clone(),
            activated: false,
        });
        id
    })
    .unwrap_or(0);
    apply_info(id, info, true);
    // Initial commit without a buffer; the configure that follows maps it.
    unsafe { req(surface, 6, std::ptr::null(), &mut []) };
    flush();
    id
}

fn surf_field<R>(id: u64, f: impl FnOnce(&mut Surf) -> R) -> Option<R> {
    with(|s| s.surfs.iter_mut().find(|x| x.id == id).map(f)).flatten()
}

fn apply_info(id: u64, info: &SurfaceInfo, first: bool) {
    let Some((tl, old, parent)) = surf_field(id, |s| (s.toplevel, std::mem::replace(&mut s.info, info.clone()), info.parent_surface)) else { return };
    let cstr = |t: &str| CString::new(t.replace('\0', "")).unwrap_or_default();
    if first || old.title != info.title {
        let t = cstr(&info.title);
        unsafe { req(tl, 2, std::ptr::null(), &mut [Arg { s: t.as_ptr() }]) };
    }
    if first || old.app_id != info.app_id {
        let a = cstr(&info.app_id);
        unsafe { req(tl, 3, std::ptr::null(), &mut [Arg { s: a.as_ptr() }]) };
    }
    if first || old.min != info.min || old.resizable != info.resizable {
        let (mw, mh) = if info.resizable { info.min } else { (info.width, info.height) };
        unsafe { req(tl, 8, std::ptr::null(), &mut [ai(mw.max(0)), ai(mh.max(0))]) };
    }
    if first || old.max != info.max || old.resizable != info.resizable {
        let (xw, xh) = if info.resizable { info.max } else { (info.width, info.height) };
        unsafe { req(tl, 7, std::ptr::null(), &mut [ai(xw.max(0)), ai(xh.max(0))]) };
    }
    if first || old.parent_surface != parent {
        let ptl = if parent != 0 { surf_field(parent, |s| s.toplevel).unwrap_or(std::ptr::null_mut()) } else { std::ptr::null_mut() };
        unsafe { req(tl, 1, std::ptr::null(), &mut [ao(ptl)]) };
    }
    if !first && old.fullscreen != info.fullscreen {
        set_fullscreen(id, info.fullscreen);
    }
    if !first && old.maximized != info.maximized {
        set_maximized(id, info.maximized);
    }
    if !first && (old.width != info.width || old.height != info.height) {
        surf_field(id, |s| s.logical = (info.width, info.height));
    }
}

pub fn update(id: u64, info: &SurfaceInfo) {
    apply_info(id, info, false);
    flush();
}

pub fn destroy(id: u64) {
    TOKEN_TARGET.lock().unwrap_or_else(|e| e.into_inner()).retain(|(_, wid)| *wid != id);
    FRAME_CBS.lock().unwrap_or_else(|e| e.into_inner()).retain(|(_, wid)| *wid != id);
    let s = with(|st| {
        let i = st.surfs.iter().position(|x| x.id == id)?;
        let removed = st.surfs.remove(i);
        if st.seat.pointer_surface == id {
            st.seat.pointer_surface = 0;
        }
        if st.seat.keyboard_surface == id {
            st.seat.keyboard_surface = 0;
        }
        Some(removed)
    })
    .flatten();
    let Some(s) = s else { return };
    let Some(l) = lib() else { return };
    for b in &s.bufs {
        unsafe {
            req_destroy(b.buffer, 0);
            req_destroy(b.pool, 1);
            munmap(b.data as P, b.cap);
            close(b.fd);
        }
    }
    unsafe {
        if !s.viewport.is_null() {
            req_destroy(s.viewport, 0);
        }
        if !s.fractional.is_null() {
            req_destroy(s.fractional, 0);
        }
        if !s.decoration.is_null() {
            req_destroy(s.decoration, 0);
        }
        req_destroy(s.toplevel, 0);
        req_destroy(s.xdg, 0);
        req_destroy(s.surface, 0);
    }
    let _ = l;
    flush();
}

pub fn surface_scale(id: u64) -> Option<f64> {
    surf_field(id, |s| if !s.fractional.is_null() { s.scale120 as f64 / 120.0 } else { s.int_scale as f64 })
}

fn new_buffer(shm: P, w: i32, h: i32) -> Option<Buf> {
    let Some(l) = lib() else { return None };
    let stride = w as usize * 4;
    let len = stride * h as usize;
    // Over-allocate medium/large window SHM pools to a 2 MiB boundary so live
    // drag-resizing reuses the already-mapped memfd + wl_shm_pool with zero page faults.
    let cap = if len > 256 * 1024 { (len + 0x1f_ffff) & !0x1f_ffff } else { len.max(4096) };
    let name = CString::new("obuntu-mac-shm").ok()?;
    let fd = unsafe { memfd_create(name.as_ptr(), 1) };
    if fd < 0 {
        return None;
    }
    if unsafe { ftruncate(fd, cap as i64) } != 0 {
        unsafe { close(fd) };
        return None;
    }
    let data = unsafe { mmap(std::ptr::null_mut(), cap, 3, 1, fd, 0) };
    if data as isize == -1 {
        unsafe { close(fd) };
        return None;
    }
    let pool = unsafe { req(shm, 0, l.shm_pool_if, &mut [an(), ah(fd), ai(cap as i32)]) };
    // WL_SHM_FORMAT_ARGB8888 = 0
    let buffer = unsafe { req(pool, 0, l.buffer_if, &mut [an(), ai(0), ai(w), ai(h), ai(stride as i32), au(0)]) };
    listen(buffer, &BUFFER_L as *const _ as *const c_void);
    Some(Buf { buffer, busy: false, w, h, stride, data: data as *mut u8, len, cap, fd, pool, stale: (0, 0, w, h) })
}

fn union_damage(a: (i32, i32, i32, i32), b: (i32, i32, i32, i32)) -> (i32, i32, i32, i32) {
    if a.2 <= 0 || a.3 <= 0 {
        return b;
    }
    if b.2 <= 0 || b.3 <= 0 {
        return a;
    }
    let x0 = a.0.min(b.0);
    let y0 = a.1.min(b.1);
    let x1 = a.0.saturating_add(a.2).max(b.0.saturating_add(b.2));
    let y1 = a.1.saturating_add(a.3).max(b.1.saturating_add(b.3));
    (x0, y0, x1.saturating_sub(x0), y1.saturating_sub(y0))
}

/// RGBA premultiplied (row 0 top) → ARGB8888 little endian (B, G, R, A), damaged rows only.
fn copy_bgra(dst: *mut u8, stride: usize, src: &[u8], w: i32, h: i32, damage: (i32, i32, i32, i32)) {
    let (dx, dy, dw, dh) = damage;
    if dw <= 0 || dh <= 0 || w <= 0 || h <= 0 {
        return;
    }
    let x0 = dx.clamp(0, w) as usize;
    let y0 = dy.clamp(0, h) as usize;
    let x1 = dx.saturating_add(dw).clamp(0, w) as usize;
    let y1 = dy.saturating_add(dh).clamp(0, h) as usize;
    if x1 <= x0 || y1 <= y0 {
        return;
    }
    let w_u = w as usize;
    if y1 * w_u * 4 > src.len() {
        return;
    }
    let count = x1 - x0;
    let pairs = count / 2;
    let rem = count & 1;
    let src_base = src.as_ptr();
    for y in y0..y1 {
        unsafe {
            let mut sp = src_base.add((y * w_u + x0) * 4) as *const u64;
            let mut dp = dst.add(y * stride + x0 * 4) as *mut u64;
            let mut i = 0usize;
            while i < pairs {
                let v = sp.read_unaligned();
                let swapped = (v & 0xff00_ff00_ff00_ff00)
                    | ((v & 0x0000_00ff_0000_00ff) << 16)
                    | ((v >> 16) & 0x0000_00ff_0000_00ff);
                dp.write_unaligned(swapped);
                sp = sp.add(1);
                dp = dp.add(1);
                i += 1;
            }
            if rem != 0 {
                let p = (sp as *const u32).read_unaligned();
                (dp as *mut u32).write_unaligned((p & 0xff00_ff00) | ((p & 0x0000_00ff) << 16) | ((p >> 16) & 0x0000_00ff));
            }
        }
    }
}

/// If the compositor has not yet signaled `frame_done` for our last commit,
/// mark `redraw_after_frame` and return `true` so AppKit skips redundant
/// off-VSync drawing and composites the freshest frame when `frame_done` fires.
pub fn defer_if_busy(id: u64) -> bool {
    surf_field(id, |s| {
        if s.configured && s.frame_pending {
            // Safety release if the compositor withheld frame_done (e.g. occluded workspace).
            if let Some(t) = s.frame_pending_since {
                if t.elapsed() >= std::time::Duration::from_millis(100) {
                    s.frame_pending = false;
                    s.frame_pending_since = None;
                    return false;
                }
            }
            s.redraw_after_frame = true;
            true
        } else {
            false
        }
    })
    .unwrap_or(false)
}

pub fn present(id: u64, px: &[u8], pw: i32, ph: i32, scale: f64, damage: (i32, i32, i32, i32)) {
    let Some(l) = lib() else { return };
    let Some(shm) = with(|s| s.shm) else { return };
    let lw = (pw as f64 / scale).round() as i32;
    let lh = (ph as f64 / scale).round() as i32;
    // Not mapped yet, or the compositor still shows our last frame: repaint on frame_done.
    // Never defer when the logical window size changed (ack_configure requires a matching
    // buffer commit immediately so Hyprland updates the resized surface without stalling).
    let ready = surf_field(id, |s| {
        if !s.configured {
            return false;
        }
        let size_changed = s.logical != (lw, lh);
        if s.frame_pending && !size_changed {
            let timed_out = s
                .frame_pending_since
                .map(|t| t.elapsed() >= std::time::Duration::from_millis(100))
                .unwrap_or(false);
            if !timed_out {
                s.redraw_after_frame = true;
                return false;
            }
            s.frame_pending = false;
            s.frame_pending_since = None;
        }
        true
    })
    .unwrap_or(false);
    if !ready {
        return;
    }
    // Pick a free buffer of the right size, or reuse an idle SHM pool whose capacity
    // fits (pw, ph) without destroying/re-faulting memfd + mmap during live drag-resize.
    let need = (pw as usize) * (ph as usize) * 4;
    let stride_new = (pw as usize) * 4;
    let slot = surf_field(id, |s| {
        if let Some(i) = s.bufs.iter().position(|b| !b.busy && b.w == pw && b.h == ph) {
            return Some(i);
        }
        if let Some(i) = s.bufs.iter().position(|b| !b.busy && b.cap >= need) {
            let b = &mut s.bufs[i];
            unsafe {
                req_destroy(b.buffer, 0);
                let buffer = req(b.pool, 0, l.buffer_if, &mut [an(), ai(0), ai(pw), ai(ph), ai(stride_new as i32), au(0)]);
                listen(buffer, &BUFFER_L as *const _ as *const c_void);
                b.buffer = buffer;
                b.w = pw;
                b.h = ph;
                b.stride = stride_new;
                b.len = need;
                b.stale = (0, 0, pw, ph);
            }
            return Some(i);
        }
        s.bufs.retain(|b| {
            if b.w != pw || b.h != ph {
                if !b.busy {
                    unsafe {
                        req_destroy(b.buffer, 0);
                        req_destroy(b.pool, 1);
                        munmap(b.data as P, b.cap);
                        close(b.fd);
                    }
                    return false;
                }
            }
            true
        });
        None
    })
    .flatten();
    let slot = match slot {
        Some(i) => i,
        None => {
            let Some(b) = new_buffer(shm, pw, ph) else { return };
            surf_field(id, |s| {
                s.bufs.push(b);
                s.bufs.len() - 1
            })
            .unwrap_or(0)
        }
    };
    let Some((surface, buffer, data, stride, viewport, fractional, logical, copy_rect)) = surf_field(id, |s| {
        for other in s.bufs.iter_mut() {
            other.stale = union_damage(other.stale, damage);
        }
        let b = &mut s.bufs[slot];
        b.busy = true;
        let copy_rect = std::mem::replace(&mut b.stale, (0, 0, 0, 0));
        (s.surface, b.buffer, b.data, b.stride, s.viewport, s.fractional, s.logical, copy_rect)
    }) else {
        return;
    };
    copy_bgra(data, stride, px, pw, ph, copy_rect);
    let lw = (pw as f64 / scale).round() as i32;
    let lh = (ph as f64 / scale).round() as i32;
    unsafe {
        req(surface, 1, std::ptr::null(), &mut [ao(buffer), ai(0), ai(0)]);
        if !viewport.is_null() && !fractional.is_null() {
            req(viewport, 2, std::ptr::null(), &mut [ai(lw.max(1)), ai(lh.max(1))]);
        } else {
            req(surface, 8, std::ptr::null(), &mut [ai(scale.round().max(1.0) as i32)]);
        }
        let (dx, dy, dw, dh) = damage;
        if (l.get_version)(surface) >= 4 {
            // damage_buffer takes buffer coordinates.
            req(surface, 9, std::ptr::null(), &mut [ai(dx), ai(dy), ai(dw), ai(dh)]);
        } else {
            req(surface, 2, std::ptr::null(), &mut [ai((dx as f64 / scale) as i32), ai((dy as f64 / scale) as i32), ai((dw as f64 / scale).ceil() as i32 + 1), ai((dh as f64 / scale).ceil() as i32 + 1)]);
        }
        let cb = req(surface, 3, l.callback_if, &mut [an()]);
        listen(cb, &FRAME_L as *const _ as *const c_void);
        FRAME_CBS.lock().unwrap_or_else(|e| e.into_inner()).push((cb as usize, id));
        req(surface, 6, std::ptr::null(), &mut []);
    }
    let _ = logical;
    surf_field(id, |s| {
        s.frame_pending = true;
        s.frame_pending_since = Some(std::time::Instant::now());
        s.logical = (lw, lh);
    });
    crate::telemetry::inc_wl_present();
    flush();
}

pub fn activate(id: u64) {
    let Some((act, seat, serial)) = with(|s| (s.activation, s.seat.seat, s.seat.last_serial)) else { return };
    if act.is_null() {
        return;
    }
    let Some(surface) = surf_field(id, |s| s.surface) else { return };
    if surface.is_null() {
        return;
    }
    let tok = unsafe { req(act, 1, &TOKEN_IF, &mut [an()]) };
    if tok.is_null() {
        return;
    }
    listen(tok, &TOKEN_L as *const _ as *const c_void);
    // Store window id (NOT raw wl_surface pointer) so if the window closes before
    // token_done arrives we never pass a destroyed wl_surface to xdg_activation_v1.activate.
    TOKEN_TARGET.lock().unwrap_or_else(|e| e.into_inner()).push((tok as usize, id));
    unsafe {
        if !seat.is_null() && serial != 0 {
            req(tok, 0, std::ptr::null(), &mut [au(serial), ao(seat)]);
        }
        req(tok, 2, std::ptr::null(), &mut [ao(surface)]);
        req(tok, 3, std::ptr::null(), &mut []);
    }
    flush();
}
static TOKEN_TARGET: Mutex<Vec<(usize, u64)>> = Mutex::new(Vec::new());
#[repr(C)]
struct TokenL {
    done: unsafe extern "C" fn(P, P, *const c_char),
}
static TOKEN_L: TokenL = TokenL { done: token_done };
unsafe extern "C" fn token_done(_: P, tok: P, token: *const c_char) {
    let target_id = {
        let mut g = TOKEN_TARGET.lock().unwrap_or_else(|e| e.into_inner());
        let i = g.iter().position(|(t, _)| *t == tok as usize);
        i.map(|i| g.remove(i).1)
    };
    let act = with(|s| s.activation).unwrap_or(std::ptr::null_mut());
    let token_ok = !token.is_null() && !unsafe { CStr::from_ptr(token) }.to_bytes().is_empty();
    if let Some(id) = target_id {
        if !act.is_null() && token_ok {
            if let Some(surface) = surf_field(id, |s| s.surface) {
                if !surface.is_null() {
                    unsafe { req(act, 2, std::ptr::null(), &mut [Arg { s: token }, ao(surface)]) };
                }
            }
        }
    }
    unsafe { req_destroy(tok, 4) };
    flush();
}

pub fn minimize(id: u64) {
    if let Some(tl) = surf_field(id, |s| s.toplevel) {
        unsafe { req(tl, 13, std::ptr::null(), &mut []) };
        flush();
    }
}
pub fn set_maximized(id: u64, on: bool) {
    if let Some(tl) = surf_field(id, |s| s.toplevel) {
        unsafe { req(tl, if on { 9 } else { 10 }, std::ptr::null(), &mut []) };
        flush();
    }
}
pub fn set_fullscreen(id: u64, on: bool) {
    if let Some(tl) = surf_field(id, |s| s.toplevel) {
        unsafe {
            if on {
                req(tl, 11, std::ptr::null(), &mut [ao(std::ptr::null_mut())]);
            } else {
                req(tl, 12, std::ptr::null(), &mut []);
            }
        }
        flush();
    }
}
pub fn begin_move(id: u64) {
    let Some((seat, serial)) = with(|s| (s.seat.seat, s.seat.pointer_serial)) else { return };
    if let Some(tl) = surf_field(id, |s| s.toplevel) {
        unsafe { req(tl, 5, std::ptr::null(), &mut [ao(seat), au(serial)]) };
        flush();
    }
}

pub fn flush() {
    let d = display();
    if let Some(l) = lib() {
        if !d.is_null() {
            unsafe { (l.display_flush)(d) };
        }
    }
}

/// Read whatever is on the socket (without blocking) and dispatch it.
pub fn dispatch_nonblocking() {
    let d = display();
    let Some(l) = lib() else { return };
    if d.is_null() {
        return;
    }
    unsafe {
        if (l.display_get_error)(d) != 0 {
            return;
        }
        while (l.display_prepare_read)(d) != 0 {
            if (l.display_dispatch_pending)(d) < 0 {
                break;
            }
        }
        (l.display_flush)(d);
        let mut p = PollFd { fd: (l.display_get_fd)(d), events: 1, revents: 0 };
        if poll(&mut p, 1, 0) > 0 && p.revents & 1 != 0 {
            (l.display_read_events)(d);
        } else {
            (l.display_cancel_read)(d);
        }
        (l.display_dispatch_pending)(d);
        let err = (l.display_get_error)(d);
        if err != 0 {
            static LOGGED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
            if !LOGGED.swap(true, std::sync::atomic::Ordering::Relaxed) {
                eprintln!("obuntu-mac: AppKit: Wayland connection error {err}");
            }
        }
    }
    flush_deferred_configures();
}

// ---------------------------------------------------------------------------
// Run loop integration: a thread polls the display fd and signals our source.

struct Watch {
    src: u64,
    rl: u64,
    gate: Mutex<bool>,
    cv: Condvar,
}
static WATCH: OnceLock<Watch> = OnceLock::new();

extern "C" fn watch_perform(_: u64) {
    dispatch_nonblocking();
    if let Some(w) = WATCH.get() {
        *w.gate.lock().unwrap_or_else(|e| e.into_inner()) = true;
        w.cv.notify_all();
    }
}

#[repr(C)]
struct SourceCtx {
    version: i64,
    info: u64,
    retain: u64,
    release: u64,
    desc: u64,
    equal: u64,
    hash: u64,
    schedule: u64,
    cancel: u64,
    perform: Option<extern "C" fn(u64)>,
}

pub fn attach(rl: u64, common: u64) {
    let d = display();
    let Some(l) = lib() else { return };
    if d.is_null() || WATCH.get().is_some() {
        return;
    }
    let cf = |n: &str| crate::frameworks::corefoundation::resolve(n).unwrap_or(0);
    let create: extern "C" fn(u64, i64, *const SourceCtx) -> u64 = unsafe { std::mem::transmute(cf("_CFRunLoopSourceCreate")) };
    let ctx = SourceCtx { version: 0, info: 0, retain: 0, release: 0, desc: 0, equal: 0, hash: 0, schedule: 0, cancel: 0, perform: Some(watch_perform) };
    let src = create(0, 0, &ctx);
    let add: extern "C" fn(u64, u64, u64) = unsafe { std::mem::transmute(cf("_CFRunLoopAddSource")) };
    add(rl, src, common);
    let _ = WATCH.set(Watch { src, rl, gate: Mutex::new(true), cv: Condvar::new() });
    let fd = unsafe { (l.display_get_fd)(d) };
    let signal: extern "C" fn(u64) = unsafe { std::mem::transmute(cf("_CFRunLoopSourceSignal")) };
    let wakeup: extern "C" fn(u64) = unsafe { std::mem::transmute(cf("_CFRunLoopWakeUp")) };
    std::thread::Builder::new()
        .name("obuntu-wayland-watch".into())
        .spawn(move || loop {
            let w = WATCH.get().unwrap();
            {
                let mut g = w.gate.lock().unwrap_or_else(|e| e.into_inner());
                while !*g {
                    g = w.cv.wait(g).unwrap_or_else(|e| e.into_inner());
                }
                *g = false;
            }
            let mut p = PollFd { fd, events: 1, revents: 0 };
            let r = unsafe { poll(&mut p, 1, -1) };
            if r < 0 {
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            if p.revents & (8 | 16) != 0 {
                // Hang-up: the compositor went away.
                signal(w.src);
                wakeup(w.rl);
                return;
            }
            signal(w.src);
            wakeup(w.rl);
        })
        .ok();
}

// ---------------------------------------------------------------------------
// Seat: pointer and keyboard

#[repr(C)]
struct SeatL {
    capabilities: unsafe extern "C" fn(P, P, u32),
    name: unsafe extern "C" fn(P, P, *const c_char),
}
static SEAT_L: SeatL = SeatL { capabilities: seat_caps, name: seat_name };
unsafe extern "C" fn seat_caps(_: P, seat: P, caps: u32) {
    let Some(l) = lib() else { return };
    let (ptr, kbd, cs_mgr) = with(|s| (s.seat.pointer, s.seat.keyboard, s.cs_mgr)).unwrap_or((std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut()));
    if caps & 1 != 0 && ptr.is_null() {
        let p = unsafe { req(seat, 0, l.pointer_if, &mut [an()]) };
        listen(p, &POINTER_L as *const _ as *const c_void);
        let dev = if !cs_mgr.is_null() { unsafe { req(cs_mgr, 1, &CS_DEV_IF, &mut [an(), ao(p)]) } } else { std::ptr::null_mut() };
        with(|s| {
            s.seat.pointer = p;
            s.seat.cursor_dev = dev;
        });
    }
    if caps & 2 != 0 && kbd.is_null() {
        let k = unsafe { req(seat, 1, l.keyboard_if, &mut [an()]) };
        listen(k, &KEYBOARD_L as *const _ as *const c_void);
        with(|s| s.seat.keyboard = k);
    }
    attach_seat_extras();
}
unsafe extern "C" fn seat_name(_: P, _: P, _: *const c_char) {}

fn win_for_surface(surface: P) -> (u64, u64) {
    with(|s| surf_by_proxy(s, surface).map(|x| (x.id, x.win))).flatten().unwrap_or((0, 0))
}
fn fixed(f: i32) -> f64 {
    f as f64 / 256.0
}

#[repr(C)]
struct PointerL {
    enter: unsafe extern "C" fn(P, P, u32, P, i32, i32),
    leave: unsafe extern "C" fn(P, P, u32, P),
    motion: unsafe extern "C" fn(P, P, u32, i32, i32),
    button: unsafe extern "C" fn(P, P, u32, u32, u32, u32),
    axis: unsafe extern "C" fn(P, P, u32, u32, i32),
    frame: unsafe extern "C" fn(P, P),
    axis_source: unsafe extern "C" fn(P, P, u32),
    axis_stop: unsafe extern "C" fn(P, P, u32, u32),
    axis_discrete: unsafe extern "C" fn(P, P, u32, i32),
    axis_value120: unsafe extern "C" fn(P, P, u32, i32),
    axis_relative_direction: unsafe extern "C" fn(P, P, u32, u32),
}
static POINTER_L: PointerL = PointerL {
    enter: p_enter,
    leave: p_leave,
    motion: p_motion,
    button: p_button,
    axis: p_axis,
    frame: p_frame,
    axis_source: p_axis_source,
    axis_stop: p_axis_stop,
    axis_discrete: p_axis_discrete,
    axis_value120: p_axis_v120,
    axis_relative_direction: p_axis_dir,
};
unsafe extern "C" fn p_enter(_: P, _: P, serial: u32, surface: P, x: i32, y: i32) {
    let (id, win) = win_for_surface(surface);
    with(|s| {
        s.seat.pointer_serial = serial;
        s.seat.pointer_surface = id;
    });
    if win != 0 {
        apply_cursor();
        input::pointer_enter(win, fixed(x), fixed(y));
    }
}
unsafe extern "C" fn p_leave(_: P, _: P, _serial: u32, surface: P) {
    let (_, win) = win_for_surface(surface);
    with(|s| s.seat.pointer_surface = 0);
    if win != 0 {
        input::pointer_leave(win);
    }
}
fn pointer_win() -> u64 {
    let id = with(|s| s.seat.pointer_surface).unwrap_or(0);
    with(|s| s.surfs.iter().find(|x| x.id == id).map(|x| x.win)).flatten().unwrap_or(0)
}
unsafe extern "C" fn p_motion(_: P, _: P, _t: u32, x: i32, y: i32) {
    let win = pointer_win();
    if win != 0 {
        input::pointer_motion(win, fixed(x), fixed(y));
    }
}
unsafe extern "C" fn p_button(_: P, _: P, serial: u32, _t: u32, button: u32, state: u32) {
    with(|s| {
        s.seat.pointer_serial = serial;
        s.seat.last_serial = serial;
    });
    let win = pointer_win();
    if win != 0 {
        input::pointer_button(win, button, state == 1);
    }
}
unsafe extern "C" fn p_axis(_: P, _: P, _t: u32, axis: u32, value: i32) {
    with(|s| {
        if axis == 0 {
            s.seat.axis.1 += fixed(value);
        } else {
            s.seat.axis.0 += fixed(value);
        }
    });
}
unsafe extern "C" fn p_axis_source(_: P, _: P, source: u32) {
    // 0 wheel, 1 finger, 2 continuous, 3 wheel tilt: fingers/continuous are precise.
    with(|s| s.seat.axis.2 = source == 1 || source == 2);
}
unsafe extern "C" fn p_axis_stop(_: P, _: P, _t: u32, _axis: u32) {
    with(|s| s.seat.axis.3 = true);
}
unsafe extern "C" fn p_axis_discrete(_: P, _: P, axis: u32, v: i32) {
    with(|s| {
        // Discrete clicks (e.g. 1 notch = 15 logical px) if compositor omits wl_pointer::axis.
        if axis == 0 && s.seat.axis.1 == 0.0 {
            s.seat.axis.1 += (v as f64) * 15.0;
        } else if axis != 0 && s.seat.axis.0 == 0.0 {
            s.seat.axis.0 += (v as f64) * 15.0;
        }
    });
}
unsafe extern "C" fn p_axis_v120(_: P, _: P, axis: u32, v: i32) {
    with(|s| {
        if axis == 0 && s.seat.axis.1 == 0.0 {
            s.seat.axis.1 += (v as f64 / 120.0) * 15.0;
        } else if axis != 0 && s.seat.axis.0 == 0.0 {
            s.seat.axis.0 += (v as f64 / 120.0) * 15.0;
        }
    });
}
unsafe extern "C" fn p_axis_dir(_: P, _: P, _axis: u32, _d: u32) {}
unsafe extern "C" fn p_frame(_: P, _: P) {
    let (dx, dy, precise, stop, was_active) = with(|s| {
        let a = s.seat.axis;
        s.seat.axis = (0.0, 0.0, false, false);
        let was = s.seat.axis_active;
        if a.2 {
            s.seat.axis_active = !a.3;
        } else if a.3 {
            s.seat.axis_active = false;
        }
        (a.0, a.1, a.2, a.3, was)
    })
    .unwrap_or((0.0, 0.0, false, false, false));
    let win = pointer_win();
    if win == 0 || (dx == 0.0 && dy == 0.0 && !stop) {
        return;
    }
    let is_precise = precise || (stop && was_active);
    // Wheel clicks arrive as ~15 px per notch on Wayland; scale to ~3 lines / ~100 px per notch
    // (or ~1.5x boost for smooth touchpad gestures so scrolling through long lists feels native).
    let (dx, dy) = if is_precise { (dx * 1.5, dy * 1.5) } else { (dx / 5.0, dy / 5.0) };
    let phase = if is_precise {
        if stop {
            8 // NSEventPhaseEnded
        } else if !was_active {
            1 // NSEventPhaseBegan
        } else {
            4 // NSEventPhaseChanged
        }
    } else {
        0
    };
    input::pointer_axis(win, dx, dy, is_precise, phase, 0);
}

fn shape_id(name: &str) -> u32 {
    match name {
        "default" => 1,
        "context-menu" => 2,
        "help" => 3,
        "pointer" => 4,
        "progress" => 5,
        "wait" => 6,
        "cell" => 7,
        "crosshair" => 8,
        "text" => 9,
        "vertical-text" => 10,
        "alias" => 11,
        "copy" => 12,
        "move" => 13,
        "no-drop" => 14,
        "not-allowed" => 15,
        "grab" => 16,
        "grabbing" => 17,
        "e-resize" => 18,
        "n-resize" => 19,
        "s-resize" => 22,
        "w-resize" => 25,
        "ew-resize" => 26,
        "ns-resize" => 27,
        "col-resize" => 30,
        "row-resize" => 31,
        "zoom-in" => 33,
        "zoom-out" => 34,
        _ => 1,
    }
}
pub fn set_cursor(name: &str) {
    let id = if name == "none" { 0 } else { shape_id(name) };
    with(|s| s.seat.cursor_shape = id);
    apply_cursor();
}
fn apply_cursor() {
    let Some((dev, ptr, serial, shape)) = with(|s| (s.seat.cursor_dev, s.seat.pointer, s.seat.pointer_serial, s.seat.cursor_shape)) else { return };
    unsafe {
        if shape == 0 {
            // Hidden: wl_pointer.set_cursor with a null surface.
            if !ptr.is_null() {
                req(ptr, 0, std::ptr::null(), &mut [au(serial), ao(std::ptr::null_mut()), ai(0), ai(0)]);
            }
        } else if !dev.is_null() {
            req(dev, 1, std::ptr::null(), &mut [au(serial), au(shape)]);
        }
    }
    flush();
}

#[repr(C)]
struct KeyboardL {
    keymap: unsafe extern "C" fn(P, P, u32, i32, u32),
    enter: unsafe extern "C" fn(P, P, u32, P, *mut WlArray),
    leave: unsafe extern "C" fn(P, P, u32, P),
    key: unsafe extern "C" fn(P, P, u32, u32, u32, u32),
    modifiers: unsafe extern "C" fn(P, P, u32, u32, u32, u32, u32),
    repeat_info: unsafe extern "C" fn(P, P, i32, i32),
}
static KEYBOARD_L: KeyboardL = KeyboardL { keymap: k_keymap, enter: k_enter, leave: k_leave, key: k_key, modifiers: k_mods, repeat_info: k_repeat };

unsafe extern "C" fn k_keymap(_: P, _: P, format: u32, fd: i32, size: u32) {
    let x = xkb();
    if format != 1 || x.is_none() {
        unsafe { close(fd) };
        return;
    }
    let x = x.unwrap();
    let map = unsafe { mmap(std::ptr::null_mut(), size as usize, 1, 2, fd, 0) };
    unsafe { close(fd) };
    if map as isize == -1 {
        return;
    }
    let ctx = with(|s| {
        if s.seat.xkb_ctx.is_null() {
            s.seat.xkb_ctx = unsafe { (x.context_new)(0) };
        }
        s.seat.xkb_ctx
    })
    .unwrap_or(std::ptr::null_mut());
    let km = unsafe { (x.keymap_new_from_string)(ctx, map as *const c_char, 1, 0) };
    unsafe { munmap(map, size as usize) };
    if km.is_null() {
        return;
    }
    let state = unsafe { (x.state_new)(km) };
    with(|s| {
        if !s.seat.xkb_state.is_null() {
            unsafe { (x.state_unref)(s.seat.xkb_state) };
        }
        if !s.seat.xkb_map.is_null() {
            unsafe { (x.keymap_unref)(s.seat.xkb_map) };
        }
        s.seat.xkb_map = km;
        s.seat.xkb_state = state;
    });
}
unsafe extern "C" fn k_enter(_: P, _: P, serial: u32, surface: P, _keys: *mut WlArray) {
    let (id, win) = win_for_surface(surface);
    with(|s| {
        s.seat.keyboard_surface = id;
        s.seat.last_serial = serial;
    });
    if win != 0 {
        input::focus(win, true);
    }
}
unsafe extern "C" fn k_leave(_: P, _: P, _serial: u32, surface: P) {
    let (_, win) = win_for_surface(surface);
    stop_repeat();
    with(|s| s.seat.keyboard_surface = 0);
    if win != 0 {
        input::focus(win, false);
    }
}
fn key_text(key: u32) -> Option<String> {
    let x = xkb()?;
    let st = with(|s| s.seat.xkb_state).unwrap_or(std::ptr::null_mut());
    if st.is_null() {
        return None;
    }
    let ctrl = CString::new("Control").ok()?;
    // With Ctrl standing in for Command, AppKit wants the plain character (Cmd+C → "c").
    if unsafe { (x.state_mod_name_is_active)(st, ctrl.as_ptr(), 8) } > 0 {
        return None;
    }
    let mut buf = [0 as c_char; 64];
    let n = unsafe { (x.state_key_get_utf8)(st, key + 8, buf.as_mut_ptr(), buf.len()) };
    if n <= 0 {
        return None;
    }
    Some(unsafe { CStr::from_ptr(buf.as_ptr()) }.to_string_lossy().into_owned())
}
fn keyboard_win() -> u64 {
    let id = with(|s| s.seat.keyboard_surface).unwrap_or(0);
    with(|s| s.surfs.iter().find(|x| x.id == id).map(|x| x.win)).flatten().unwrap_or(0)
}
unsafe extern "C" fn k_key(_: P, _: P, serial: u32, _t: u32, key: u32, state: u32) {
    with(|s| s.seat.last_serial = serial);
    let win = keyboard_win();
    let pressed = state == 1;
    let txt = if pressed { key_text(key) } else { None };
    input::key(win, key, pressed, txt.as_deref(), false);
    if pressed {
        start_repeat(key);
    } else if with(|s| s.seat.repeat_key == Some(key)).unwrap_or(false) {
        stop_repeat();
    }
}
unsafe extern "C" fn k_mods(_: P, _: P, serial: u32, dep: u32, lat: u32, lock: u32, group: u32) {
    let Some(x) = xkb() else { return };
    with(|s| s.seat.last_serial = serial);
    let st = with(|s| s.seat.xkb_state).unwrap_or(std::ptr::null_mut());
    if st.is_null() {
        return;
    }
    unsafe { (x.state_update_mask)(st, dep, lat, lock, 0, 0, group) };
    let active = |n: &str| {
        let c = CString::new(n).unwrap_or_default();
        unsafe { (x.state_mod_name_is_active)(st, c.as_ptr(), 8) > 0 }
    };
    let m = input::mac_mods(active("Shift"), active("Control"), active("Mod1"), active("Mod4"), active("Lock"));
    input::modifiers(m);
}
unsafe extern "C" fn k_repeat(_: P, _: P, rate: i32, delay: i32) {
    with(|s| {
        s.seat.repeat_rate = rate;
        s.seat.repeat_delay = delay;
    });
}

extern "C" fn repeat_fire(_t: crate::frameworks::corefoundation::cf::CFTypeRef, _: *mut c_void) {
    let key = with(|s| s.seat.repeat_key).flatten();
    let Some(key) = key else { return };
    let win = keyboard_win();
    if win == 0 {
        stop_repeat();
        return;
    }
    let txt = key_text(key);
    input::key(win, key, true, txt.as_deref(), true);
}
fn start_repeat(key: u32) {
    stop_repeat();
    let (rate, delay, km) = with(|s| (s.seat.repeat_rate, s.seat.repeat_delay, s.seat.xkb_map)).unwrap_or((0, 0, std::ptr::null_mut()));
    if rate <= 0 {
        return;
    }
    if let Some(x) = xkb() {
        if !km.is_null() && unsafe { (x.keymap_key_repeats)(km, key + 8) } == 0 {
            return;
        }
    }
    use crate::frameworks::corefoundation::cf::bridge;
    let t = bridge::timer_create(bridge::date_now() + delay as f64 / 1000.0, 1.0 / rate as f64, repeat_fire);
    bridge::timer_add(bridge::rl_main(), t, crate::frameworks::corefoundation::cf::bridge::rl_default_mode());
    let common = crate::frameworks::corefoundation::resolve("_kCFRunLoopCommonModes").map(|a| unsafe { *(a as *const u64) }).unwrap_or(0);
    if common != 0 {
        bridge::timer_add(bridge::rl_main(), t, common as _);
    }
    with(|s| {
        s.seat.repeat_key = Some(key);
        s.seat.repeat_timer = t as usize;
    });
}
fn stop_repeat() {
    let t = with(|s| {
        s.seat.repeat_key = None;
        std::mem::take(&mut s.seat.repeat_timer)
    })
    .unwrap_or(0);
    if t != 0 {
        crate::frameworks::corefoundation::cf::bridge::timer_invalidate(t as _);
        crate::frameworks::corefoundation::cf::release(t as _);
    }
}

// ---------------------------------------------------------------------------
// Clipboard (wl_data_device)

#[repr(C)]
struct DataDeviceL {
    data_offer: unsafe extern "C" fn(P, P, P),
    enter: unsafe extern "C" fn(P, P, u32, P, i32, i32, P),
    leave: unsafe extern "C" fn(P, P),
    motion: unsafe extern "C" fn(P, P, u32, i32, i32),
    drop: unsafe extern "C" fn(P, P),
    selection: unsafe extern "C" fn(P, P, P),
}
static DD_L: DataDeviceL = DataDeviceL { data_offer: dd_offer, enter: dd_enter, leave: dd_leave, motion: dd_motion, drop: dd_drop, selection: dd_selection };
#[repr(C)]
struct OfferL {
    offer: unsafe extern "C" fn(P, P, *const c_char),
    source_actions: unsafe extern "C" fn(P, P, u32),
    action: unsafe extern "C" fn(P, P, u32),
}
static OFFER_L: OfferL = OfferL { offer: of_mime, source_actions: of_src_actions, action: of_action };
unsafe extern "C" fn dd_offer(_: P, _: P, offer: P) {
    listen(offer, &OFFER_L as *const _ as *const c_void);
    with(|s| s.offers.push(Offer { offer, mimes: Vec::new() }));
}
unsafe extern "C" fn of_mime(_: P, offer: P, mime: *const c_char) {
    let m = unsafe { CStr::from_ptr(mime) }.to_string_lossy().into_owned();
    with(|s| {
        if let Some(o) = s.offers.iter_mut().find(|o| o.offer == offer) {
            o.mimes.push(m);
        }
    });
}
unsafe extern "C" fn of_src_actions(_: P, _: P, _: u32) {}
unsafe extern "C" fn of_action(_: P, _: P, _: u32) {}
unsafe extern "C" fn dd_enter(_: P, _: P, _serial: u32, _surface: P, _x: i32, _y: i32, offer: P) {
    // Drag and drop into windows is not implemented: release the offer.
    with(|s| s.offers.retain(|o| o.offer != offer));
    if !offer.is_null() {
        unsafe { req_destroy(offer, 2) };
    }
}
unsafe extern "C" fn dd_leave(_: P, _: P) {}
unsafe extern "C" fn dd_motion(_: P, _: P, _: u32, _: i32, _: i32) {}
unsafe extern "C" fn dd_drop(_: P, _: P) {}
unsafe extern "C" fn dd_selection(_: P, _: P, offer: P) {
    let old = with(|s| {
        let new = if offer.is_null() {
            None
        } else {
            let i = s.offers.iter().position(|o| o.offer == offer);
            i.map(|i| s.offers.remove(i))
        };
        std::mem::replace(&mut s.selection, new)
    })
    .flatten();
    if let Some(o) = old {
        if o.offer != offer {
            unsafe { req_destroy(o.offer, 2) };
        }
    }
}

pub fn selection_types() -> Option<Vec<String>> {
    with(|s| s.selection.as_ref().map(|o| o.mimes.clone()).unwrap_or_default())
}

pub fn selection_read(mime: &str) -> Option<Vec<u8>> {
    let offer = with(|s| s.selection.as_ref().filter(|o| o.mimes.iter().any(|m| m == mime)).map(|o| o.offer)).flatten()?;
    let mut fds = [0i32; 2];
    if unsafe { pipe2(fds.as_mut_ptr(), 0o2000000) } != 0 {
        return None;
    }
    let m = CString::new(mime).ok()?;
    unsafe { req(offer, 1, std::ptr::null(), &mut [Arg { s: m.as_ptr() }, ah(fds[1])]) };
    unsafe { close(fds[1]) };
    flush();
    let mut out = Vec::new();
    let mut buf = [0u8; 65536];
    loop {
        let mut p = PollFd { fd: fds[0], events: 1, revents: 0 };
        if unsafe { poll(&mut p, 1, 2000) } <= 0 {
            break;
        }
        let n = unsafe { read(fds[0], buf.as_mut_ptr() as *mut c_void, buf.len()) };
        if n <= 0 {
            break;
        }
        out.extend_from_slice(&buf[..n as usize]);
    }
    unsafe { close(fds[0]) };
    Some(out)
}

#[repr(C)]
struct SourceL {
    target: unsafe extern "C" fn(P, P, *const c_char),
    send: unsafe extern "C" fn(P, P, *const c_char, i32),
    cancelled: unsafe extern "C" fn(P, P),
    dnd_drop_performed: unsafe extern "C" fn(P, P),
    dnd_finished: unsafe extern "C" fn(P, P),
    action: unsafe extern "C" fn(P, P, u32),
}
static SOURCE_L: SourceL = SourceL { target: src_target, send: src_send, cancelled: src_cancelled, dnd_drop_performed: src_nop, dnd_finished: src_nop, action: src_action };
unsafe extern "C" fn src_target(_: P, _: P, _: *const c_char) {}
unsafe extern "C" fn src_nop(_: P, _: P) {}
unsafe extern "C" fn src_action(_: P, _: P, _: u32) {}
unsafe extern "C" fn src_send(_: P, src: P, mime: *const c_char, fd: i32) {
    let m = unsafe { CStr::from_ptr(mime) }.to_string_lossy().into_owned();
    let provider = with(|s| if s.own_source == src { s.own_provider.clone() } else { None }).flatten();
    if let Some(p) = provider {
        if let Some(bytes) = p(&m) {
            let mut off = 0;
            while off < bytes.len() {
                let n = unsafe { write(fd, bytes[off..].as_ptr() as *const c_void, bytes.len() - off) };
                if n <= 0 {
                    break;
                }
                off += n as usize;
            }
        }
    }
    unsafe { close(fd) };
}
unsafe extern "C" fn src_cancelled(_: P, src: P) {
    with(|s| {
        if s.own_source == src {
            s.own_source = std::ptr::null_mut();
            s.own_provider = None;
        }
    });
    unsafe { req_destroy(src, 1) };
}

pub fn set_selection(mimes: &[String], data: Arc<dyn Fn(&str) -> Option<Vec<u8>> + Send + Sync>) -> bool {
    let Some(l) = lib() else { return false };
    let Some((ddm, dd, serial)) = with(|s| (s.ddm, s.seat.data_device, s.seat.last_serial)) else { return false };
    // Wayland rejects wl_data_device.set_selection without a valid input serial (e.g.
    // headless helper processes like Chromium/WebView2 browser subprocesses); return
    // false so backend.rs falls back to wl-copy via data-control protocol.
    if ddm.is_null() || dd.is_null() || serial == 0 {
        return false;
    }
    let src = unsafe { req(ddm, 0, l.data_source_if, &mut [an()]) };
    listen(src, &SOURCE_L as *const _ as *const c_void);
    let mut all: Vec<String> = mimes.to_vec();
    all.push(format!("application/x-obuntu-mac-owner-{}", std::process::id()));
    for m in &all {
        let c = CString::new(m.as_str()).unwrap_or_default();
        unsafe { req(src, 0, std::ptr::null(), &mut [Arg { s: c.as_ptr() }]) };
    }
    with(|s| {
        s.own_source = src;
        s.own_provider = Some(data);
    });
    unsafe { req(dd, 1, std::ptr::null(), &mut [ao(src), au(serial)]) };
    flush();
    true
}

// ---------------------------------------------------------------------------
// Text input (IME) — zwp_text_input_v3

#[repr(C)]
struct TextInputL {
    enter: unsafe extern "C" fn(P, P, P),
    leave: unsafe extern "C" fn(P, P, P),
    preedit_string: unsafe extern "C" fn(P, P, *const c_char, i32, i32),
    commit_string: unsafe extern "C" fn(P, P, *const c_char),
    delete_surrounding_text: unsafe extern "C" fn(P, P, u32, u32),
    done: unsafe extern "C" fn(P, P, u32),
}
static TI_L: TextInputL = TextInputL { enter: ti_enter, leave: ti_leave, preedit_string: ti_preedit, commit_string: ti_commit, delete_surrounding_text: ti_delete, done: ti_done };
unsafe extern "C" fn ti_enter(_: P, ti: P, _surface: P) {
    let enabled = with(|s| s.ti_enabled).unwrap_or(false);
    if enabled {
        unsafe {
            req(ti, 1, std::ptr::null(), &mut []);
            req(ti, 7, std::ptr::null(), &mut []);
        }
        flush();
    }
}
unsafe extern "C" fn ti_leave(_: P, _: P, _: P) {
    with(|s| s.composing = false);
}
unsafe extern "C" fn ti_preedit(_: P, _: P, text: *const c_char, begin: i32, end: i32) {
    let t = if text.is_null() { String::new() } else { unsafe { CStr::from_ptr(text) }.to_string_lossy().into_owned() };
    with(|s| s.preedit = Some((t, begin, end)));
}
unsafe extern "C" fn ti_commit(_: P, _: P, text: *const c_char) {
    let t = if text.is_null() { None } else { Some(unsafe { CStr::from_ptr(text) }.to_string_lossy().into_owned()) };
    with(|s| s.commit = t);
}
unsafe extern "C" fn ti_delete(_: P, _: P, _before: u32, _after: u32) {}
unsafe extern "C" fn ti_done(_: P, _: P, _serial: u32) {
    let (pre, commit) = with(|s| (s.preedit.take(), s.commit.take())).unwrap_or((None, None));
    let client = super::text::current_client();
    if client == 0 {
        return;
    }
    use crate::frameworks::objc;
    if let Some(c) = commit {
        let t = super::support::ns(&c);
        if super::support::responds(client, "insertText:replacementRange:") {
            unsafe { objc::msg_send(client, "insertText:replacementRange:", &[t, i64::MAX as u64, 0]) };
        } else {
            unsafe { objc::msg_send(client, "insertText:", &[t]) };
        }
    }
    let composing = pre.as_ref().map(|p| !p.0.is_empty()).unwrap_or(false);
    with(|s| s.composing = composing);
    if let Some((t, begin, end)) = pre {
        if super::support::responds(client, "setMarkedText:selectedRange:replacementRange:") {
            // Byte offsets → UTF-16 offsets.
            let to16 = |b: i32| t.get(..(b.max(0) as usize).min(t.len())).map(|p| p.encode_utf16().count()).unwrap_or(0) as u64;
            let (b, e) = (to16(begin), to16(end));
            let f: extern "C" fn(u64, u64, u64, u64, u64, u64, u64) = unsafe { std::mem::transmute(objc::resolve("_objc_msgSend").unwrap_or(0)) };
            f(client, objc::selector("setMarkedText:selectedRange:replacementRange:"), super::support::ns(&t), b, e.saturating_sub(b), i64::MAX as u64, 0);
        }
    }
}

pub fn text_input_enable(on: bool) {
    let Some(ti) = with(|s| {
        s.ti_enabled = on;
        s.seat.text_input
    }) else {
        return;
    };
    if ti.is_null() {
        return;
    }
    unsafe {
        req(ti, if on { 1 } else { 2 }, std::ptr::null(), &mut []);
        req(ti, 7, std::ptr::null(), &mut []);
    }
    flush();
}
pub fn text_input_composing() -> bool {
    with(|s| s.composing).unwrap_or(false)
}
pub fn text_input_reset() {
    with(|s| {
        s.preedit = None;
        s.composing = false;
    });
    text_input_enable(false);
    text_input_enable(true);
}
pub fn text_input_cursor(_surface: u64, x: f64, y: f64, w: f64, h: f64) {
    let Some(ti) = with(|s| if s.ti_enabled { s.seat.text_input } else { std::ptr::null_mut() }) else { return };
    if ti.is_null() {
        return;
    }
    unsafe {
        req(ti, 6, std::ptr::null(), &mut [ai(x.round() as i32), ai(y.round() as i32), ai(w.round().max(1.0) as i32), ai(h.round().max(1.0) as i32)]);
        req(ti, 7, std::ptr::null(), &mut []);
    }
    flush();
}

#[allow(dead_code)]
fn _unused(_: HashMap<u8, u8>) {}
