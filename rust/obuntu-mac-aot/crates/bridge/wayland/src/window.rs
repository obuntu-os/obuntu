//! Real native Wayland client speaking the Wayland wire protocol directly over
//! `$XDG_RUNTIME_DIR/$WAYLAND_DISPLAY` for Hyprland / xdg-shell windows.

use crate::shm::{self, ShmBuffer};
use crate::wire::*;
use obuntu_telemetry::global as telemetry;
use std::os::fd::AsRawFd;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// A key press or release, translated through the compositor's keymap.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct KeyInput {
    /// Linux evdev key code.
    pub keycode: u32,
    pub pressed: bool,
    /// Text the key produces with the current modifiers / with none.
    pub text: String,
    pub text_unmodified: String,
    pub keysym: u32,
    pub repeats: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub enum WaylandEvent {
    Configure { width: u32, height: u32, serial: u32 },
    Close,
    /// Pointer entered the surface at surface-local coordinates (top-left origin).
    PointerEnter { x: f64, y: f64 },
    PointerLeave,
    PointerMotion { x: f64, y: f64 },
    /// Linux button code (`BTN_LEFT` 0x110, `BTN_RIGHT` 0x111, `BTN_MIDDLE` 0x112, ...).
    PointerButton { button: u32, pressed: bool },
    /// Scroll in surface units (positive = content moves up/left); `discrete` for wheels.
    Scroll { dx: f64, dy: f64, discrete: bool },
    KeyboardEnter,
    KeyboardLeave,
    Key(KeyInput),
    Modifiers(crate::keyboard::Modifiers),
    /// Characters per second and delay before repeating (ms); rate 0 disables repeat.
    RepeatInfo { rate: i32, delay: i32 },
    Ping(u32),
    /// The compositor ended a popup: something else was clicked.
    PopupDone { popup: u32 },
    /// Something is dragged over the window, from this program or another.
    DragEnter { x: f64, y: f64 },
    DragMotion { x: f64, y: f64 },
    DragLeave,
    DragDrop,
    /// What this window dragged was dropped, and what was done with it; 0 is nothing.
    DragDone { action: u32 },
}

extern "C" {
    #[link_name = "close"]
    fn libc_close(fd: i32) -> i32;
    fn mmap(addr: *mut std::ffi::c_void, len: usize, prot: i32, flags: i32, fd: i32, off: i64) -> *mut std::ffi::c_void;
    fn munmap(addr: *mut std::ffi::c_void, len: usize) -> i32;
}

/// Reads the XKB keymap text the compositor shares through a file descriptor.
fn read_keymap(fd: i32, size: usize) -> Option<String> {
    let p = unsafe { mmap(std::ptr::null_mut(), size, 1, 2, fd, 0) }; // PROT_READ, MAP_PRIVATE
    if p as isize == -1 || p.is_null() {
        return None;
    }
    let bytes = unsafe { std::slice::from_raw_parts(p as *const u8, size) };
    let end = bytes.iter().position(|&b| b == 0).unwrap_or(size);
    let text = String::from_utf8_lossy(&bytes[..end]).into_owned();
    unsafe { munmap(p, size) };
    Some(text)
}

#[derive(Default)]
struct GlobalIds {
    compositor: Option<(u32, u32)>,
    shm: Option<(u32, u32)>,
    xdg_wm_base: Option<(u32, u32)>,
    seat: Option<(u32, u32)>,
    cursor_shapes: Option<(u32, u32)>,
    data_devices: Option<(u32, u32)>,
    activation: Option<(u32, u32)>,
}

#[derive(Default)]
pub(crate) struct WlIds {
    registry: u32, pub(crate) compositor: u32, pub(crate) shm: u32, pub(crate) xdg_wm_base: u32,
    pub(crate) seat: u32, pointer: u32, keyboard: u32, pub(crate) surface: u32,
    pub(crate) xdg_surface: u32, xdg_toplevel: u32, shm_pool: u32, buffer: u32,
    cursor_shapes: u32, cursor_device: u32, activation: u32,
}

/// How small and how large a window may be, in pixels; 0 is no limit.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SizeLimits {
    pub min: (u32, u32),
    pub max: (u32, u32),
}

impl SizeLimits {
    fn clamp(&self, w: u32, h: u32) -> (u32, u32) {
        let one = |v: u32, min: u32, max: u32| if v == 0 { 0 } else { v.max(min).min(if max == 0 { u32::MAX } else { max.max(min) }) };
        (one(w, self.min.0, self.max.0), one(h, self.min.1, self.max.1))
    }
}

/// Real native Hyprland Wayland top-level window backed by `memfd_create` `wl_shm` buffers.
pub struct NativeWaylandWindow {
    stream: UnixStream, recv_buf: Vec<u8>, next_id: u32, pub(crate) ids: WlIds,
    pub(crate) recv_fds: std::collections::VecDeque<i32>,
    keyboard: Option<crate::keyboard::Keyboard>,
    scroll: (f64, f64, bool),
    shm: Option<ShmBuffer>, rgba_cache: Vec<u8>,
    pub title: String, pub width: u32, pub height: u32,
    pending_width: u32, pending_height: u32,
    /// Smallest and largest sizes the window may take; 0 is no limit.
    limits: SizeLimits,
    /// Buffer pixels per point, as last told to the compositor.
    buffer_scale: u32,
    /// The user is dragging an edge (`xdg_toplevel` state `resizing`), pending and current.
    pending_resizing: bool, pub resizing: bool,
    /// What the desktop makes of the window: as large as it can be, over everything.
    pending_large: (bool, bool), pub maximized: bool, pub fullscreen: bool,
    pub configured: bool, pub closed: bool, buffer_busy: bool, frame_presented: bool, last_frame: Instant,
    /// Serial of the pointer's last entry, while it is inside, and the cursor given to it.
    pointer_serial: Option<u32>, cursor_shown: Option<Cursor>,
    /// An app's own picture of a pointer that is shown, by its address, and what holds it.
    cursor_picture: (usize, Option<(u32, u32, u32, ShmBuffer)>),
    pub(crate) popups: Vec<crate::popup::Popup>,
    /// Serial of the last press of a button or key, and the surface the pointer is in.
    pub(crate) press_serial: Option<u32>,
    /// The press of a button that is still held.
    pub(crate) button_serial: Option<u32>,
    pub(crate) pointer_surface: u32,
    pub(crate) drag: crate::drag::Drag,
    /// Events that came while something else was waited for.
    pub(crate) waiting: Vec<WaylandEvent>,
    pub(crate) clipboard: crate::clipboard::Clipboard,
    /// When the app last looked at its events, and what came while it did not.
    looked: Instant,
    unseen: Vec<WireMessage>,
}

/// What the pointer looks like, with the numbers of `wp_cursor_shape_device_v1`.
#[repr(u32)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cursor {
    Hidden = 0,
    Arrow = 1,
    ContextMenu = 2,
    Help = 3,
    PointingHand = 4,
    Crosshair = 8,
    Text = 9,
    VerticalText = 10,
    Link = 11,
    Copy = 12,
    NotAllowed = 15,
    OpenHand = 16,
    ClosedHand = 17,
    Right = 18,
    Up = 19,
    Down = 22,
    Left = 25,
    LeftRight = 26,
    UpDown = 27,
    DiagonalUp = 28,
    DiagonalDown = 29,
    ZoomIn = 33,
    ZoomOut = 34,
}

static CURSOR: std::sync::Mutex<Cursor> = std::sync::Mutex::new(Cursor::Arrow);

/// A pointer an app drew: its pixels, and which of them points.
pub struct Picture {
    pub rgba: Vec<u8>,
    pub width: u32,
    pub height: u32,
    /// Pixels per point.
    pub scale: u32,
    /// In points.
    pub at: (i32, i32),
}
static OWN: std::sync::Mutex<Option<std::sync::Arc<Picture>>> = std::sync::Mutex::new(None);
/// Shows a picture as the pointer instead of one of the desktop's own shapes.
pub fn set_cursor_picture(p: Option<std::sync::Arc<Picture>>) {
    *OWN.lock().unwrap_or_else(|e| e.into_inner()) = p;
}

/// Sets how the pointer looks over this app's windows, from the next event pump on.
pub fn set_cursor(c: Cursor) {
    *CURSOR.lock().unwrap() = c;
}

pub fn cursor() -> Cursor {
    *CURSOR.lock().unwrap()
}

static APP_ID: std::sync::OnceLock<String> = std::sync::OnceLock::new();

/// Sets the `xdg_toplevel` app id for every window of this process (the app's bundle
/// identifier, e.g. `com.example.App`), so the compositor and dock see each Mac app as its own
/// application. Only the first call takes effect.
pub fn set_app_id(id: &str) {
    let id = id.trim();
    if !id.is_empty() {
        let _ = APP_ID.set(id.to_owned());
    }
}

/// The app id in effect: the configured bundle identifier, else the executable's file name.
pub fn app_id() -> String {
    if let Some(id) = APP_ID.get() {
        return id.clone();
    }
    std::env::current_exe()
        .ok()
        .and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
        .unwrap_or_default()
}

impl NativeWaylandWindow {
    pub fn socket_path() -> Result<PathBuf, String> {
        let display = std::env::var("WAYLAND_DISPLAY").unwrap_or_else(|_| "wayland-0".into());
        let p = PathBuf::from(&display);
        if p.is_absolute() { return Ok(p); }
        let runtime = std::env::var("XDG_RUNTIME_DIR").map_err(|_| "XDG_RUNTIME_DIR is not set".to_string())?;
        Ok(PathBuf::from(runtime).join(display))
    }

    pub fn create(title: &str, width: u32, height: u32, limits: SizeLimits) -> Result<Self, String> {
        let path = Self::socket_path()?;
        let stream = UnixStream::connect(&path)
            .map_err(|e| format!("failed to connect to Wayland socket {}: {e}", path.display()))?;
        Self::over(stream, title, width, height, limits)
    }

    /// Opens a window over a connection to a compositor.
    pub(crate) fn over(stream: UnixStream, title: &str, width: u32, height: u32, limits: SizeLimits) -> Result<Self, String> {
        let (w, h) = (width.max(1), height.max(1));
        let mut win = Self {
            stream,
            recv_buf: Vec::with_capacity(4096),
            recv_fds: std::collections::VecDeque::new(),
            keyboard: None,
            scroll: (0.0, 0.0, false),
            next_id: 2,
            ids: WlIds::default(),
            shm: None,
            rgba_cache: vec![0u8; (w as usize) * (h as usize) * 4],
            title: title.to_owned(),
            width: w,
            height: h,
            pending_width: 0,
            pending_height: 0,
            limits,
            buffer_scale: 1,
            pending_resizing: false,
            resizing: false,
            pending_large: (false, false), maximized: false, fullscreen: false,
            configured: false,
            closed: false,
            buffer_busy: false,
            frame_presented: false,
            last_frame: Instant::now(),
            pointer_serial: None,
            cursor_shown: None,
            cursor_picture: (0, None),
            popups: Vec::new(),
            press_serial: None,
            looked: Instant::now(),
            unseen: Vec::new(),
            button_serial: None,
            drag: Default::default(),
            pointer_surface: 0,
            waiting: Vec::new(),
            clipboard: Default::default(),
        };
        win.bind_globals()?;
        win.setup_xdg_surface(title)?;
        Ok(win)
    }

    /// Opens a window showing a frame; see [`Self::present_rgba`] for its size.
    pub fn open_and_present(title: &str, width: u32, height: u32, scale: u32, limits: SizeLimits, rgba: &[u8]) -> Result<Self, String> {
        let mut win = Self::create(title, width / scale, height / scale, limits)?;
        win.present_rgba(rgba, width, height, scale)?;
        Ok(win)
    }

    pub(crate) fn alloc_id(&mut self) -> u32 {
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    pub(crate) fn send(&self, enc: WireEncoder) -> Result<(), String> {
        let (bytes, fd) = enc.finish();
        send_wire(self.stream.as_raw_fd(), &bytes, fd).map_err(|e| format!("wayland sendmsg: {e}"))
    }

    fn bind_globals(&mut self) -> Result<(), String> {
        self.ids.registry = self.alloc_id();
        let mut reg = WireEncoder::new(WL_DISPLAY_ID, WL_DISPLAY_GET_REGISTRY);
        reg.push_u32(self.ids.registry);
        self.send(reg)?;

        let sync_cb = self.alloc_id();
        let mut sync = WireEncoder::new(WL_DISPLAY_ID, WL_DISPLAY_SYNC);
        sync.push_u32(sync_cb);
        self.send(sync)?;

        let mut globals = GlobalIds::default();
        let mut done = false;
        let deadline = Instant::now() + Duration::from_secs(2);
        while !done && Instant::now() < deadline {
            if poll_readable(self.stream.as_raw_fd(), 200).unwrap_or(false) {
                let n = recv_wire(self.stream.as_raw_fd(), &mut self.recv_buf)
                    .map_err(|e| format!("wayland recv: {e}"))?;
                if n == 0 { return Err("wayland closed during registry sync".into()); }
                for msg in WireMessage::parse_stream(&mut self.recv_buf) {
                    if msg.object_id == self.ids.registry && msg.opcode == WL_REGISTRY_EV_GLOBAL {
                        let mut r = msg.reader();
                        if let (Some(name), Some(iface), Some(ver)) = (r.read_u32(), r.read_string(), r.read_u32()) {
                            match iface.as_str() {
                                "wl_compositor" => globals.compositor = Some((name, ver.min(4))),
                                "wl_shm" => globals.shm = Some((name, ver.min(1))),
                                "xdg_wm_base" => globals.xdg_wm_base = Some((name, ver.min(2))),
                                "wl_seat" => globals.seat = Some((name, ver.min(5))),
                                "wl_data_device_manager" => globals.data_devices = Some((name, ver.min(3))),
                                "wp_cursor_shape_manager_v1" => globals.cursor_shapes = Some((name, 1)),
                                "xdg_activation_v1" => globals.activation = Some((name, 1)),
                                _ => {}
                            }
                        }
                    } else if msg.object_id == sync_cb && msg.opcode == WL_CALLBACK_EV_DONE {
                        done = true;
                    }
                }
            }
        }
        let (cn, cv) = globals.compositor.ok_or("missing wl_compositor")?;
        let (sn, sv) = globals.shm.ok_or("missing wl_shm")?;
        let (xn, xv) = globals.xdg_wm_base.ok_or("missing xdg_wm_base")?;
        self.ids.compositor = self.bind_global(cn, "wl_compositor", cv)?;
        self.ids.shm = self.bind_global(sn, "wl_shm", sv)?;
        self.ids.xdg_wm_base = self.bind_global(xn, "xdg_wm_base", xv)?;
        if let Some((seat_n, seat_v)) = globals.seat {
            self.ids.seat = self.bind_global(seat_n, "wl_seat", seat_v)?;
        }
        if let Some((n, v)) = globals.data_devices {
            self.clipboard.manager = self.bind_global(n, "wl_data_device_manager", v)?;
            self.clipboard.version = v;
            self.open_clipboard()?;
        }
        if let Some((n, v)) = globals.cursor_shapes {
            self.ids.cursor_shapes = self.bind_global(n, "wp_cursor_shape_manager_v1", v)?;
        }
        if let Some((n, v)) = globals.activation {
            self.ids.activation = self.bind_global(n, "xdg_activation_v1", v)?;
        }
        Ok(())
    }

    fn bind_global(&mut self, name: u32, iface: &str, version: u32) -> Result<u32, String> {
        let id = self.alloc_id();
        let mut enc = WireEncoder::new(self.ids.registry, WL_REGISTRY_BIND);
        enc.push_u32(name).push_string(iface).push_u32(version).push_u32(id);
        self.send(enc)?;
        Ok(id)
    }

    fn setup_xdg_surface(&mut self, title: &str) -> Result<(), String> {
        self.ids.surface = self.alloc_id();
        let mut cs = WireEncoder::new(self.ids.compositor, WL_COMPOSITOR_CREATE_SURFACE);
        cs.push_u32(self.ids.surface);
        self.send(cs)?;

        self.ids.xdg_surface = self.alloc_id();
        let mut xs = WireEncoder::new(self.ids.xdg_wm_base, XDG_WM_BASE_GET_XDG_SURFACE);
        xs.push_u32(self.ids.xdg_surface).push_u32(self.ids.surface);
        self.send(xs)?;

        self.ids.xdg_toplevel = self.alloc_id();
        let mut tl = WireEncoder::new(self.ids.xdg_surface, XDG_SURFACE_GET_TOPLEVEL);
        tl.push_u32(self.ids.xdg_toplevel);
        self.send(tl)?;

        self.set_title(title)?;
        let mut app = WireEncoder::new(self.ids.xdg_toplevel, XDG_TOPLEVEL_SET_APP_ID);
        app.push_string(&app_id());
        self.send(app)?;
        self.send_size_limits()?;
        self.send(WireEncoder::new(self.ids.surface, WL_SURFACE_COMMIT))?;

        let deadline = Instant::now() + Duration::from_millis(1500);
        while !self.configured && !self.closed && Instant::now() < deadline {
            let _ = self.pump_events(100)?;
        }
        Ok(())
    }

    /// Lets the pointer through to what is behind the window, or not.
    pub fn set_pointer_passes(&mut self, passes: bool) -> Result<(), String> {
        // An empty region takes nothing, and none at all takes everything.
        let region = if passes { self.alloc_id() } else { 0 };
        if passes {
            let mut e = WireEncoder::new(self.ids.compositor, WL_COMPOSITOR_CREATE_REGION);
            e.push_u32(region);
            self.send(e)?;
        }
        let mut e = WireEncoder::new(self.ids.surface, WL_SURFACE_SET_INPUT_REGION);
        e.push_u32(region);
        self.send(e)?;
        if passes {
            self.send(WireEncoder::new(region, WL_REGION_DESTROY))?;
        }
        self.send(WireEncoder::new(self.ids.surface, WL_SURFACE_COMMIT))
    }
    pub fn set_title(&mut self, title: &str) -> Result<(), String> {
        self.title = title.to_owned();
        if self.ids.xdg_toplevel != 0 {
            let mut enc = WireEncoder::new(self.ids.xdg_toplevel, XDG_TOPLEVEL_SET_TITLE);
            enc.push_string(title);
            self.send(enc)?;
        }
        Ok(())
    }

    /// Tells the compositor how the window may be resized (applied with the next frame).
    /// Has the desktop bring the window to the front and give it the keys. `token` is what the
    /// desktop gave for something the person did, such as a click on a notification.
    pub fn activate(&mut self, token: &str) -> Result<(), String> {
        const XDG_ACTIVATION_V1_ACTIVATE: u16 = 2;
        if self.ids.activation == 0 {
            return Ok(());
        }
        let mut enc = WireEncoder::new(self.ids.activation, XDG_ACTIVATION_V1_ACTIVATE);
        enc.push_string(token).push_u32(self.ids.surface);
        self.send(enc)
    }

    pub fn set_size_limits(&mut self, limits: SizeLimits) -> Result<(), String> {
        if limits != self.limits {
            self.limits = limits;
            self.send_size_limits()?;
        }
        Ok(())
    }

    /// Lets the pointer take the window along, from the press that was last.
    pub fn start_move(&mut self) -> Result<(), String> {
        const XDG_TOPLEVEL_MOVE: u16 = 5;
        let Some(serial) = self.press_serial.filter(|_| self.ids.seat != 0) else { return Ok(()) };
        let mut enc = WireEncoder::new(self.ids.xdg_toplevel, XDG_TOPLEVEL_MOVE);
        enc.push_u32(self.ids.seat).push_u32(serial);
        self.send(enc)
    }

    /// Asks the desktop to make the window as large as it can be, or as it was.
    pub fn set_maximized(&mut self, on: bool) -> Result<(), String> {
        const SET: u16 = 9;
        const UNSET: u16 = 10;
        self.send(WireEncoder::new(self.ids.xdg_toplevel, if on { SET } else { UNSET }))
    }
    /// Asks for the whole screen, or to have less again.
    pub fn set_fullscreen(&mut self, on: bool) -> Result<(), String> {
        const SET: u16 = 11;
        const UNSET: u16 = 12;
        let mut enc = WireEncoder::new(self.ids.xdg_toplevel, if on { SET } else { UNSET });
        if on {
            enc.push_u32(0);
        }
        self.send(enc)
    }
    /// Asks the desktop to put the window away, in the way it does that.
    pub fn set_minimized(&mut self) -> Result<(), String> {
        const SET: u16 = 13;
        self.send(WireEncoder::new(self.ids.xdg_toplevel, SET))
    }

    fn send_size_limits(&self) -> Result<(), String> {
        for (request, (w, h)) in [(XDG_TOPLEVEL_SET_MIN_SIZE, self.limits.min), (XDG_TOPLEVEL_SET_MAX_SIZE, self.limits.max)] {
            let mut enc = WireEncoder::new(self.ids.xdg_toplevel, request);
            enc.push_i32(w as i32).push_i32(h as i32);
            self.send(enc)?;
        }
        Ok(())
    }

    fn ensure_shm_buffer(&mut self, width: u32, height: u32) -> Result<(), String> {
        if self.shm.as_ref().map(|b| b.width == width && b.height == height).unwrap_or(false) {
            return Ok(());
        }
        if self.ids.buffer != 0 { let _ = self.send(WireEncoder::new(self.ids.buffer, WL_BUFFER_DESTROY)); }
        if self.ids.shm_pool != 0 { let _ = self.send(WireEncoder::new(self.ids.shm_pool, WL_SHM_POOL_DESTROY)); }
        let shm = ShmBuffer::new(width, height).map_err(|e| format!("memfd shm: {e}"))?;
        let pool_id = self.alloc_id();
        let mut cp = WireEncoder::new(self.ids.shm, WL_SHM_CREATE_POOL);
        cp.push_u32(pool_id).push_i32(shm.byte_len() as i32).push_fd(shm.fd());
        self.send(cp)?;

        let buf_id = self.alloc_id();
        let mut cb = WireEncoder::new(pool_id, WL_SHM_POOL_CREATE_BUFFER);
        cb.push_u32(buf_id).push_i32(0).push_i32(shm.width as i32).push_i32(shm.height as i32)
            .push_i32(shm.stride()).push_u32(WL_SHM_FORMAT_ARGB8888);
        self.send(cb)?;
        self.ids.shm_pool = pool_id;
        self.ids.buffer = buf_id;
        self.shm = Some(shm);
        self.frame_presented = false;
        Ok(())
    }

    /// Shows a frame of `width` by `height` pixels, `scale` of them to a point.
    pub fn present_rgba(&mut self, rgba: &[u8], width: u32, height: u32, scale: u32) -> Result<(), String> {
        let (w, h) = (width.max(1), height.max(1));
        self.ensure_shm_buffer(w, h)?;
        (self.width, self.height) = (w / scale, h / scale);
        if scale != self.buffer_scale {
            let mut enc = WireEncoder::new(self.ids.surface, WL_SURFACE_SET_BUFFER_SCALE);
            enc.push_i32(scale as i32);
            self.send(enc)?;
            self.buffer_scale = scale;
            self.frame_presented = false;
        }
        let expected = (w as usize) * (h as usize) * 4;
        let row_bytes = (w as usize) * 4;
        let (dmg_x, dmg_y, dmg_w, dmg_h) = if self.frame_presented
            && self.rgba_cache.len() == expected
            && rgba.len() >= expected
        {
            let mut min_x = w as usize;
            let mut max_x = 0usize;
            let mut min_y = h as usize;
            let mut max_y = 0usize;
            for y in 0..h as usize {
                let off = y * row_bytes;
                let src_row = &rgba[off..off + row_bytes];
                let cache_row = &mut self.rgba_cache[off..off + row_bytes];
                if src_row == cache_row {
                    continue;
                }
                let mut lx = 0usize;
                while lx < w as usize && src_row[lx * 4..lx * 4 + 4] == cache_row[lx * 4..lx * 4 + 4] {
                    lx += 1;
                }
                let mut rx = w as usize;
                while rx > lx && src_row[(rx - 1) * 4..rx * 4] == cache_row[(rx - 1) * 4..rx * 4] {
                    rx -= 1;
                }
                if lx < rx {
                    cache_row[lx * 4..rx * 4].copy_from_slice(&src_row[lx * 4..rx * 4]);
                    if let Some(shm) = &mut self.shm {
                        shm.write_rgba_span(rgba, y, lx, rx);
                    }
                    min_x = min_x.min(lx);
                    max_x = max_x.max(rx);
                    min_y = min_y.min(y);
                    max_y = max_y.max(y + 1);
                }
            }
            if min_y >= max_y || min_x >= max_x {
                // Frame is pixel-identical to the currently attached buffer; skip redundant commit.
                return Ok(());
            }
            (min_x as i32, min_y as i32, (max_x - min_x) as i32, (max_y - min_y) as i32)
        } else {
            if let Some(shm) = &mut self.shm {
                shm.write_rgba(rgba);
            }
            self.rgba_cache.resize(expected, 0);
            let n = expected.min(rgba.len());
            self.rgba_cache[..n].copy_from_slice(&rgba[..n]);
            if n < expected {
                self.rgba_cache[n..].fill(0);
            }
            (0i32, 0i32, w as i32, h as i32)
        };

        let mut att = WireEncoder::new(self.ids.surface, WL_SURFACE_ATTACH);
        att.push_u32(self.ids.buffer).push_i32(0).push_i32(0);
        self.send(att)?;
        let mut dmg = WireEncoder::new(self.ids.surface, WL_SURFACE_DAMAGE_BUFFER);
        dmg.push_i32(dmg_x).push_i32(dmg_y).push_i32(dmg_w).push_i32(dmg_h);
        self.send(dmg)?;
        self.send(WireEncoder::new(self.ids.surface, WL_SURFACE_COMMIT))?;
        self.frame_presented = true;
        self.buffer_busy = true;
        telemetry().record_frame_ns(self.last_frame.elapsed().as_nanos() as u64);
        self.last_frame = Instant::now();
        Ok(())
    }

    /// Gives the pointer the app's current cursor while it is inside this window.
    fn show_cursor(&mut self) -> Result<(), String> {
        let (Some(serial), want) = (self.pointer_serial, cursor()) else { return Ok(()) };
        let own = OWN.lock().unwrap_or_else(|e| e.into_inner()).clone().filter(|_| want != Cursor::Hidden);
        let is = own.as_ref().map_or(0, |p| std::sync::Arc::as_ptr(p) as usize);
        if self.cursor_shown == Some(want) && self.cursor_picture.0 == is {
            return Ok(());
        }
        if let Some(p) = own {
            let surface = self.alloc_id();
            let mut e = WireEncoder::new(self.ids.compositor, WL_COMPOSITOR_CREATE_SURFACE);
            e.push_u32(surface);
            self.send(e)?;
            let mut e = WireEncoder::new(self.ids.pointer, WL_POINTER_SET_CURSOR);
            e.push_u32(serial).push_u32(surface).push_i32(p.at.0).push_i32(p.at.1);
            self.send(e)?;
            let shown = self.show_picture(surface, crate::drag::Icon { rgba: &p.rgba, width: p.width, height: p.height, scale: p.scale, at: (0, 0) })?;
            let old = std::mem::replace(&mut self.cursor_picture, (is, Some(shown)));
            self.drop_picture(old.1)?;
            self.cursor_shown = Some(want);
            return Ok(());
        }
        if want == Cursor::Hidden {
            let mut hide = WireEncoder::new(self.ids.pointer, WL_POINTER_SET_CURSOR);
            hide.push_u32(serial).push_u32(0).push_u32(0).push_u32(0);
            self.send(hide)?;
        } else if self.ids.cursor_device != 0 {
            const SET_SHAPE: u16 = 1;
            let mut shape = WireEncoder::new(self.ids.cursor_device, SET_SHAPE);
            shape.push_u32(serial).push_u32(want as u32);
            self.send(shape)?;
        }
        self.cursor_shown = Some(want);
        let old = std::mem::replace(&mut self.cursor_picture, (0, None));
        self.drop_picture(old.1)
    }
    fn drop_picture(&self, old: Option<(u32, u32, u32, ShmBuffer)>) -> Result<(), String> {
        if let Some((surface, buffer, pool, _pixels)) = old {
            for (id, op) in [(surface, WL_SURFACE_DESTROY), (buffer, WL_BUFFER_DESTROY), (pool, WL_SHM_POOL_DESTROY)] {
                self.send(WireEncoder::new(id, op))?;
            }
        }
        Ok(())
    }

    /// The descriptor that is ready when the desktop has something to say.
    pub fn descriptor(&self) -> i32 {
        self.stream.as_raw_fd()
    }
    pub fn pump_events(&mut self, timeout_ms: i32) -> Result<Vec<WaylandEvent>, String> {
        self.looked = Instant::now();
        self.show_cursor()?;
        let mut events = std::mem::take(&mut self.waiting);
        for msg in std::mem::take(&mut self.unseen) {
            self.handle_message(msg, &mut events)?;
        }
        let timeout_ms = if events.is_empty() { timeout_ms } else { 0 };
        if !poll_readable(self.stream.as_raw_fd(), timeout_ms).map_err(|e| format!("poll: {e}"))? {
            return Ok(events);
        }
        let mut fds = Vec::new();
        let n = recv_wire_fds(self.stream.as_raw_fd(), &mut self.recv_buf, &mut fds).map_err(|e| format!("recv: {e}"))?;
        self.recv_fds.extend(fds);
        if n == 0 {
            self.closed = true;
            events.push(WaylandEvent::Close);
            return Ok(events);
        }
        for msg in WireMessage::parse_stream(&mut self.recv_buf) {
            self.handle_message(msg, &mut events)?;
        }
        Ok(events)
    }

    /// Answers the desktop's question whether the app is still there, for one that is busy: it
    /// is not stuck for that, and the desktop would offer to end it. For others than the thread
    /// that looks at events. One that is busy for very long is left to the desktop after all.
    pub fn answer_while_busy(&mut self) {
        const BUSY: Duration = Duration::from_millis(1500);
        const STUCK: Duration = Duration::from_secs(90);
        if !(BUSY..STUCK).contains(&self.looked.elapsed()) {
            return;
        }
        while poll_readable(self.stream.as_raw_fd(), 0).unwrap_or(false) {
            let mut fds = Vec::new();
            // The end, or an error, is there for the app to see too.
            let Ok(1..) = recv_wire_fds(self.stream.as_raw_fd(), &mut self.recv_buf, &mut fds) else { return };
            self.recv_fds.extend(fds);
            for msg in WireMessage::parse_stream(&mut self.recv_buf) {
                let ping = msg.object_id == self.ids.xdg_wm_base && msg.opcode == XDG_WM_BASE_EV_PING;
                match msg.reader().read_u32().filter(|_| ping) {
                    Some(serial) => {
                        let mut pong = WireEncoder::new(self.ids.xdg_wm_base, XDG_WM_BASE_PONG);
                        pong.push_u32(serial);
                        let _ = self.send(pong);
                    }
                    None => self.unseen.push(msg),
                }
            }
        }
    }

    fn handle_message(&mut self, msg: WireMessage, events: &mut Vec<WaylandEvent>) -> Result<(), String> {
        let mut r = msg.reader();
        if msg.object_id == WL_DISPLAY_ID && msg.opcode == WL_DISPLAY_EV_ERROR {
            let (obj, code, text) = (r.read_u32().unwrap_or(0), r.read_u32().unwrap_or(0), r.read_string().unwrap_or_default());
            return Err(format!("wl_display error obj={obj} code={code}: {text}"));
        }
        if msg.object_id == WL_DISPLAY_ID && msg.opcode == WL_DISPLAY_EV_DELETE_ID {
            return Ok(());
        }
        if self.drag_message(&msg, events)? || self.clipboard_message(&msg)? || self.popup_message(&msg, events)? {
            return Ok(());
        }
        if msg.object_id == self.ids.xdg_wm_base && msg.opcode == XDG_WM_BASE_EV_PING {
            if let Some(serial) = r.read_u32() {
                let mut pong = WireEncoder::new(self.ids.xdg_wm_base, XDG_WM_BASE_PONG);
                pong.push_u32(serial);
                self.send(pong)?;
                events.push(WaylandEvent::Ping(serial));
            }
        } else if msg.object_id == self.ids.xdg_toplevel && msg.opcode == XDG_TOPLEVEL_EV_CONFIGURE {
            let (w, h) = (r.read_i32().unwrap_or(0).max(0) as u32, r.read_i32().unwrap_or(0).max(0) as u32);
            if w > 0 { self.pending_width = w; }
            if h > 0 { self.pending_height = h; }
            const MAXIMIZED: u32 = 1;
            const FULLSCREEN: u32 = 2;
            const RESIZING: u32 = 3;
            let states: Vec<u32> = r.read_array().map(|a| a.chunks_exact(4).map(|s| u32::from_ne_bytes(s.try_into().unwrap())).collect()).unwrap_or_default();
            self.pending_resizing = states.contains(&RESIZING);
            self.pending_large = (states.contains(&MAXIMIZED), states.contains(&FULLSCREEN));
        } else if msg.object_id == self.ids.xdg_toplevel && msg.opcode == XDG_TOPLEVEL_EV_CLOSE {
            self.closed = true;
            events.push(WaylandEvent::Close);
        } else if msg.object_id == self.ids.xdg_surface && msg.opcode == XDG_SURFACE_EV_CONFIGURE {
            if let Some(serial) = r.read_u32() {
                let mut ack = WireEncoder::new(self.ids.xdg_surface, XDG_SURFACE_ACK_CONFIGURE);
                ack.push_u32(serial);
                self.send(ack)?;
                // The compositor only suggests a size; one outside the app's limits is not taken.
                let (w, h) = self.limits.clamp(self.pending_width, self.pending_height);
                if w > 0 { self.width = w; }
                if h > 0 { self.height = h; }
                self.resizing = self.pending_resizing;
                (self.maximized, self.fullscreen) = self.pending_large;
                self.configured = true;
                events.push(WaylandEvent::Configure { width: self.width, height: self.height, serial });
            }
        } else if msg.object_id == self.ids.buffer && msg.opcode == WL_BUFFER_EV_RELEASE {
            self.buffer_busy = false;
        } else if self.ids.seat != 0 && msg.object_id == self.ids.seat && msg.opcode == WL_SEAT_EV_CAPABILITIES {
            let caps = r.read_u32().unwrap_or(0);
            if (caps & WL_SEAT_CAP_POINTER) != 0 && self.ids.pointer == 0 {
                self.ids.pointer = self.alloc_id();
                let mut gp = WireEncoder::new(self.ids.seat, WL_SEAT_GET_POINTER);
                gp.push_u32(self.ids.pointer);
                let _ = self.send(gp);
                if self.ids.cursor_shapes != 0 {
                    const GET_POINTER: u16 = 1;
                    self.ids.cursor_device = self.alloc_id();
                    let mut gd = WireEncoder::new(self.ids.cursor_shapes, GET_POINTER);
                    gd.push_u32(self.ids.cursor_device).push_u32(self.ids.pointer);
                    let _ = self.send(gd);
                }
            }
            if (caps & WL_SEAT_CAP_KEYBOARD) != 0 && self.ids.keyboard == 0 {
                self.ids.keyboard = self.alloc_id();
                let mut gk = WireEncoder::new(self.ids.seat, WL_SEAT_GET_KEYBOARD);
                gk.push_u32(self.ids.keyboard);
                let _ = self.send(gk);
            }
        } else if self.ids.pointer != 0 && msg.object_id == self.ids.pointer {
            match msg.opcode {
                WL_POINTER_EV_ENTER => {
                    let (serial, surface) = (r.read_u32(), r.read_u32());
                    self.pointer_surface = surface.unwrap_or(0);
                    let (left, top) = self.origin_of(self.pointer_surface);
                    // The pointer has no shape of ours until we give it one.
                    self.pointer_serial = serial;
                    self.cursor_shown = None;
                    if let (Some(x), Some(y)) = (r.read_fixed(), r.read_fixed()) {
                        events.push(WaylandEvent::PointerEnter { x: x + left, y: y + top });
                    }
                }
                WL_POINTER_EV_LEAVE => {
                    self.pointer_serial = None;
                    events.push(WaylandEvent::PointerLeave);
                }
                WL_POINTER_EV_MOTION => {
                    let _ = r.read_u32();
                    let (left, top) = self.origin_of(self.pointer_surface);
                    if let (Some(x), Some(y)) = (r.read_fixed(), r.read_fixed()) {
                        events.push(WaylandEvent::PointerMotion { x: x + left, y: y + top });
                    }
                }
                WL_POINTER_EV_BUTTON => {
                    let (serial, _) = (r.read_u32(), r.read_u32());
                    if let (Some(button), Some(st)) = (r.read_u32(), r.read_u32()) {
                        if st != 0 {
                            self.press_serial = serial;
                        }
                        self.button_serial = serial.filter(|_| st != 0);
                        events.push(WaylandEvent::PointerButton { button, pressed: st != 0 });
                    }
                }
                WL_POINTER_EV_AXIS => {
                    let _time = r.read_u32();
                    if let (Some(axis), Some(v)) = (r.read_u32(), r.read_fixed()) {
                        if axis == 0 { self.scroll.1 += v } else { self.scroll.0 += v }
                    }
                }
                WL_POINTER_EV_AXIS_SOURCE => {
                    self.scroll.2 = r.read_u32() == Some(0); // wheel
                }
                WL_POINTER_EV_AXIS_DISCRETE => {}
                WL_POINTER_EV_FRAME => {
                    let (dx, dy, discrete) = std::mem::take(&mut self.scroll);
                    if dx != 0.0 || dy != 0.0 {
                        events.push(WaylandEvent::Scroll { dx, dy, discrete });
                    }
                }
                _ => {}
            }
        } else if self.ids.keyboard != 0 && msg.object_id == self.ids.keyboard {
            match msg.opcode {
                WL_KEYBOARD_EV_KEYMAP => {
                    let format = r.read_u32().unwrap_or(0);
                    let size = r.read_u32().unwrap_or(0) as usize;
                    if let Some(fd) = self.recv_fds.pop_front() {
                        if format == 1 && size > 0 {
                            if let Some(text) = read_keymap(fd, size) {
                                self.keyboard = crate::keyboard::Keyboard::from_keymap_text(&text);
                                crate::keyboard::set_desktop_keymap(text.trim_end_matches('\0'));
                            }
                        }
                        unsafe { libc_close(fd) };
                    }
                }
                WL_KEYBOARD_EV_ENTER => {
                    let _serial = r.read_u32();
                    if r.read_u32() == Some(self.ids.surface) {
                        events.push(WaylandEvent::KeyboardEnter);
                    }
                }
                // A menu that takes the keys belongs to the window, which is still the one in use.
                WL_KEYBOARD_EV_LEAVE => {
                    let _serial = r.read_u32();
                    if r.read_u32() == Some(self.ids.surface) && self.popups.is_empty() {
                        events.push(WaylandEvent::KeyboardLeave);
                    }
                }
                WL_KEYBOARD_EV_KEY => {
                    let (serial, _) = (r.read_u32(), r.read_u32());
                    if let (Some(keycode), Some(st)) = (r.read_u32(), r.read_u32()) {
                        if st != 0 {
                            self.press_serial = serial;
                        }
                        if self.keyboard.is_none() {
                            self.keyboard = crate::keyboard::Keyboard::system_default();
                        }
                        let kb = self.keyboard.as_ref();
                        events.push(WaylandEvent::Key(KeyInput {
                            keycode,
                            pressed: st != 0,
                            text: kb.map(|k| k.text(keycode)).unwrap_or_default(),
                            text_unmodified: kb.map(|k| k.text_unmodified(keycode)).unwrap_or_default(),
                            keysym: kb.map(|k| k.keysym(keycode)).unwrap_or(0),
                            repeats: kb.map(|k| k.repeats(keycode)).unwrap_or(true),
                        }));
                    }
                }
                WL_KEYBOARD_EV_MODIFIERS => {
                    let _serial = r.read_u32();
                    let (d, l, k, g) = (r.read_u32().unwrap_or(0), r.read_u32().unwrap_or(0), r.read_u32().unwrap_or(0), r.read_u32().unwrap_or(0));
                    if self.keyboard.is_none() {
                        self.keyboard = crate::keyboard::Keyboard::system_default();
                    }
                    if let Some(kb) = self.keyboard.as_mut() {
                        kb.update_modifiers(d, l, k, g);
                        crate::keyboard::set_desktop_group(g);
                        events.push(WaylandEvent::Modifiers(kb.modifiers()));
                    }
                }
                WL_KEYBOARD_EV_REPEAT_INFO => {
                    let (rate, delay) = (r.read_i32().unwrap_or(25), r.read_i32().unwrap_or(600));
                    events.push(WaylandEvent::RepeatInfo { rate, delay });
                }
                _ => {}
            }
        }
        Ok(())
    }

    pub fn write_ppm_screenshot(&self, path: &Path) -> std::io::Result<()> {
        shm::write_ppm(path, self.width * self.buffer_scale, self.height * self.buffer_scale, &self.rgba_cache)
    }

    pub fn write_png_or_ppm(&self, path: &Path) -> std::io::Result<()> {
        let is_png = path.extension().and_then(|s| s.to_str()).map(|e| e.eq_ignore_ascii_case("png")).unwrap_or(false);
        if is_png { shm::write_png(path, self.width * self.buffer_scale, self.height * self.buffer_scale, &self.rgba_cache) } else { shm::write_ppm(path, self.width * self.buffer_scale, self.height * self.buffer_scale, &self.rgba_cache) }
    }
}

impl Drop for NativeWaylandWindow {
    fn drop(&mut self) {
        while let Some(p) = self.popups.last().map(|p| p.surface()) {
            self.close_popup(p);
        }
        for (id, op) in [
            (self.ids.xdg_toplevel, XDG_TOPLEVEL_DESTROY),
            (self.ids.xdg_surface, XDG_SURFACE_DESTROY),
            (self.ids.buffer, WL_BUFFER_DESTROY),
            (self.ids.shm_pool, WL_SHM_POOL_DESTROY),
            (self.ids.surface, WL_SURFACE_DESTROY),
            (self.ids.xdg_wm_base, XDG_WM_BASE_DESTROY),
        ] {
            if id != 0 { let _ = self.send(WireEncoder::new(id, op)); }
        }
    }
}

#[cfg(test)]
mod app_id_tests {
    #[test]
    fn app_id_uses_bundle_identifier_once_set() {
        super::set_app_id("   ");
        assert!(!super::app_id().is_empty(), "falls back to the executable name, never empty");
        super::set_app_id("com.example.Notes");
        super::set_app_id("com.example.Other");
        assert_eq!(super::app_id(), "com.example.Notes");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clipboard::tests::Compositor;

    #[test]
    fn a_busy_app_answers_the_desktop_and_misses_nothing() {
        let (ours, theirs) = UnixStream::pair().unwrap();
        let (tell, go) = std::sync::mpsc::channel::<()>();
        let server = std::thread::spawn(move || {
            let mut c = Compositor::new(theirs);
            c.serve(Duration::from_millis(300));
            let base = c.of("xdg_wm_base");
            let pings = |c: &Compositor| c.asked.iter().filter(|a| a.0 == "xdg_wm_base" && a.1 == XDG_WM_BASE_PONG).map(|a| a.2[0]).collect::<Vec<_>>();
            for serial in [41, 42] {
                c.say(base, XDG_WM_BASE_EV_PING, |e| {
                    e.push_u32(serial);
                });
            }
            let pointer = c.of("pointer");
            c.say(pointer, 1, |e| {
                e.push_u32(5).push_u32(1);
            });
            c.serve(Duration::from_millis(100));
            let before = pings(&c);
            tell.send(()).unwrap();
            c.serve(Duration::from_millis(400));
            (before, pings(&c))
        });
        let mut w = NativeWaylandWindow::over(ours, "busy", 100, 100, SizeLimits::default()).unwrap();
        w.pump_events(0).unwrap();
        go.recv().unwrap();
        // It has looked just now, so its own turn will do.
        w.answer_while_busy();
        assert!(w.unseen.is_empty());
        w.looked -= Duration::from_secs(120);
        w.answer_while_busy();
        assert!(w.unseen.is_empty(), "one that is stuck is left to the desktop");
        w.looked += Duration::from_secs(110);
        w.answer_while_busy();
        let (before, after) = server.join().unwrap();
        assert_eq!((before, after), (vec![], vec![41, 42]));
        let seen = w.pump_events(0).unwrap();
        assert!(seen.contains(&WaylandEvent::PointerLeave), "{seen:?}");
    }

    #[test]
    fn present_rgba_skips_identical_frames_and_sends_tight_damage_rects() {
        let (ours, theirs) = UnixStream::pair().unwrap();
        let (done_tx, done_rx) = std::sync::mpsc::channel::<()>();
        let server = std::thread::spawn(move || {
            let mut c = Compositor::new(theirs);
            c.serve(Duration::from_millis(200));
            let _ = done_rx.recv_timeout(Duration::from_secs(2));
            c.serve(Duration::from_millis(150));
            c.asked
                .into_iter()
                .filter(|a| a.0 == "surface" && a.1 == WL_SURFACE_DAMAGE_BUFFER)
                .map(|a| (a.2[0] as i32, a.2[1] as i32, a.2[2] as i32, a.2[3] as i32))
                .collect::<Vec<_>>()
        });
        let mut w = NativeWaylandWindow::over(ours, "dirty", 64, 48, SizeLimits::default()).unwrap();
        let mut frame = vec![0x20u8; 64 * 48 * 4];
        // Frame 1: full damage (0, 0, 64, 48)
        w.present_rgba(&frame, 64, 48, 1).unwrap();
        // Frame 2: pixel-identical -> skipped (no second damage/commit)
        w.present_rgba(&frame, 64, 48, 1).unwrap();
        // Frame 3: touch pixels (10..14, 20..22) -> tight damage (10, 20, 4, 2)
        for y in 20..22usize {
            for x in 10..14usize {
                let o = (y * 64 + x) * 4;
                frame[o..o + 4].copy_from_slice(&[0xff, 0x80, 0x40, 0xff]);
            }
        }
        w.present_rgba(&frame, 64, 48, 1).unwrap();
        let _ = done_tx.send(());
        drop(w);
        let damages = server.join().unwrap();
        assert_eq!(damages, vec![(0, 0, 64, 48), (10, 20, 4, 2)]);
    }
}
