//! AppKit `NSWindow` backed by `obuntu-bridge-cg::CGContext` + `obuntu-bridge-wayland::NativeWaylandWindow`.

use crate::state::{
    extract_string, post_notification_and_delegate, release_objc, render_view_tree, retain_objc,
    store, ViewKind, ViewState,
};
use obuntu_abi_objc::runtime::{
    class_addMethod, class_createInstance, objc_allocateClassPair, objc_getClass, objc_msgSend,
    object_getClass, objc_registerClassPair, objc_retain, ObjcClass,
};
use obuntu_abi_objc::selector::intern_sel;
use obuntu_bridge_cg::{CGContext, CGPoint, CGRect, CGSize};
use obuntu_bridge_gpu::mtl_create_system_default_device;
use obuntu_bridge_wayland::{window_scale, write_png, write_ppm, NativeWaylandWindow, SizeLimits, WaylandEvent};
use obuntu_telemetry::global as telemetry;
use std::collections::HashMap;
use std::ffi::{c_char, c_void, CString};
use std::path::Path;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

/// `NSWindowOcclusionStateVisible`, with a bit that is set beside it.
pub const NS_WINDOW_OCCLUSION_STATE_VISIBLE: usize = 1 << 1 | 1 << 13;

pub struct WindowState {
    pub title: String,
    pub frame: CGRect,
    pub style_mask: usize,
    /// The window's own topmost view, which holds the content view.
    pub frame_view: usize,
    pub content_view: usize,
    pub content_view_controller: usize,
    pub window_controller: usize,
    pub delegate: usize,
    pub toolbar: usize,
    pub toolbar_style: isize,
    pub titlebar_separator_style: isize,
    pub collection_behavior: usize,
    pub background_color: [f32; 4],
    /// It shows a document with changes that are not saved.
    pub edited: bool,
    /// Where it is from, if it is another in the dark.
    pub background_from: usize,
    pub visible: bool,
    pub is_key: bool,
    pub is_main: bool,
    pub miniaturized: bool,
    pub tabbing_mode: isize,
    pub restorable: bool,
    pub released_when_closed: bool,
    pub movable: bool,
    pub first_responder: usize,
    /// The view made first responder when the window is first shown.
    pub initial_first_responder: usize,
    /// Pasteboard types the window accepts dropped on it.
    pub dragged_types: Vec<String>,
    /// The user is resizing the window by dragging its edge.
    pub live_resize: bool,
    pub standard_buttons: HashMap<usize, usize>,
    pub content_min_size: CGSize,
    pub content_max_size: CGSize,
    pub titlebar_appears_transparent: bool,
    pub title_visibility: isize,
    pub excluded_from_windows_menu: bool,
    pub parent_window: usize,
    pub level: isize,
    pub dirty: bool,
    pub closed: bool,
    /// The pointer goes through to what is behind.
    pub passes_pointer: bool,
    pub context: CGContext,
    pub wayland: Option<NativeWaylandWindow>,
}

/// The bitmap of a window `w` by `h` points large, at the displays' scale.
fn window_context(w: u32, h: u32) -> CGContext {
    let scale = window_scale();
    CGContext::new(w * scale, h * scale)
}

impl WindowState {
    /// The window's size in points.
    fn points(&self) -> (u32, u32) {
        (self.frame.size.width.round().max(1.0) as u32, self.frame.size.height.round().max(1.0) as u32)
    }

    /// Pixels per point of the window's bitmap.
    pub(crate) fn scale(&self) -> u32 {
        (self.context.width / self.points().0).max(1)
    }

    /// Shows the window's bitmap.
    pub(crate) fn present(&mut self) -> Result<(), String> {
        let (w, h, scale) = (self.context.width, self.context.height, self.scale());
        match self.wayland {
            Some(ref mut wl) => wl.present_rgba(self.context.pixels(), w, h, scale),
            None => Ok(()),
        }
    }

    /// Opens the window on the desktop, showing its bitmap.
    fn open(&mut self) -> Result<(), String> {
        let (w, h, scale) = (self.context.width, self.context.height, self.scale());
        let mut wl = NativeWaylandWindow::open_and_present(&self.title, w, h, scale, self.size_limits(), self.context.pixels())?;
        if self.passes_pointer {
            let _ = wl.set_pointer_passes(true);
        }
        self.wayland = Some(wl);
        Ok(())
    }

    /// The sizes the user may give the window: its own only, unless it is resizable.
    fn size_limits(&self) -> SizeLimits {
        const STYLE_RESIZABLE: usize = 1 << 3;
        let own = self.points();
        if self.style_mask & STYLE_RESIZABLE == 0 {
            return SizeLimits { min: own, max: own };
        }
        let px = |v: f64| if v >= 10_000.0 { 0 } else { v.max(0.0).round() as u32 };
        let size = |s: CGSize| (px(s.width), px(s.height));
        SizeLimits { min: size(self.content_min_size), max: size(self.content_max_size) }
    }
}

static WINDOWS: OnceLock<Mutex<HashMap<usize, WindowState>>> = OnceLock::new();

pub fn windows() -> &'static Mutex<HashMap<usize, WindowState>> {
    WINDOWS.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Has the desktop's questions answered while the main thread is busy.
fn answer_for_the_busy() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let _ = obuntu_abi_darwin::gs_tls::spawn_named("window-watch", || loop {
            std::thread::sleep(Duration::from_secs(1));
            // Who has them now looks at them itself.
            let Ok(mut all) = windows().try_lock() else { continue };
            all.values_mut().filter_map(|w| w.wayland.as_mut()).for_each(|w| w.answer_while_busy());
        });
    });
}

/// The views every window starts with: the frame view and, inside it, an empty content view.
fn default_views(win: usize, width: f64, height: f64) -> (usize, usize) {
    let make = |cls: &std::ffi::CStr| class_createInstance(objc_getClass(cls.as_ptr()), 0) as usize;
    let (frame_view, content_view) = (make(c"NSThemeFrame"), make(c"NSView"));
    let state = || {
        let mut vs = ViewState::new(ViewKind::Plain, CGRect::new(0.0, 0.0, width, height));
        vs.window = win;
        vs
    };
    let mut st = store().lock().unwrap();
    st.views.insert(frame_view, ViewState { subviews: vec![content_view], ..state() });
    st.views.insert(content_view, ViewState { superview: frame_view, ..state() });
    (frame_view, content_view)
}

/// Create an `NSWindow` (or guest `NSWindow` subclass) with explicit title, frame, and style mask.
pub fn create_window_for_class(
    cls: *const ObjcClass,
    title: &str,
    frame: CGRect,
    style_mask: usize,
) -> *mut c_void {
    let target_cls = if !cls.is_null() {
        cls
    } else {
        objc_getClass(b"NSWindow\0".as_ptr() as *const c_char)
    };
    let win = class_createInstance(target_cls, 0);
    let side = |v: f64, most: f64| if v.is_finite() { v.round().clamp(1.0, most) as u32 } else { 1 };
    let (w, h) = (side(frame.size.width, 7680.0), side(frame.size.height, 4320.0));
    let norm_frame = CGRect::new(
        if frame.origin.x.is_finite() { frame.origin.x } else { 0.0 },
        if frame.origin.y.is_finite() { frame.origin.y } else { 0.0 },
        w as f64,
        h as f64,
    );
    let (frame_view, content_view) = default_views(win as usize, w as f64, h as f64);
    let state = WindowState {
        title: title.to_owned(),
        frame: norm_frame,
        style_mask,
        frame_view,
        content_view,
        content_view_controller: 0,
        window_controller: 0,
        delegate: 0,
        toolbar: 0,
        toolbar_style: 0,
        titlebar_separator_style: 0,
        collection_behavior: 0,
        background_color: [0.11, 0.12, 0.15, 1.0],
        edited: false,
        background_from: crate::color::USUAL_WINDOW,
        visible: false,
        is_key: false,
        is_main: false,
        miniaturized: false,
        tabbing_mode: 0,
        restorable: true,
        released_when_closed: false,
        movable: true,
        first_responder: 0,
        initial_first_responder: 0,
        dragged_types: Vec::new(),
        live_resize: false,
        standard_buttons: HashMap::new(),
        content_min_size: CGSize { width: 0.0, height: 0.0 },
        content_max_size: CGSize { width: 10_000.0, height: 10_000.0 },
        titlebar_appears_transparent: false,
        title_visibility: 0,
        excluded_from_windows_menu: false,
        parent_window: 0,
        level: 0,
        dirty: true,
        closed: false,
        passes_pointer: false,
        context: window_context(w, h),
        wayland: None,
    };
    windows().lock().unwrap().insert(win as usize, state);
    win
}

/// Create an `NSWindow` with explicit title and dimensions (Rust convenience & ObjC backing).
pub fn create_window(title: &str, width: u32, height: u32) -> *mut c_void {
    let cls = objc_getClass(b"NSWindow\0".as_ptr() as *const c_char);
    let (w, h) = (width.max(64), height.max(64));
    create_window_for_class(cls, title, CGRect::new(0.0, 0.0, w as f64, h as f64), 0x0f)
}

/// Return the default Metal/Vulkan GPU device handle associated with AppKit Metal views.
pub fn window_metal_device() -> *mut c_void {
    mtl_create_system_default_device()
}

/// Composite the `NSWindow` background and `contentView` tree into its `CGContext` RGBA8888 buffer.
pub fn composite_window(win_ptr: usize) -> bool {
    crate::appearance::drawing(crate::appearance::of(win_ptr), || composite(win_ptr))
}
fn composite(win_ptr: usize) -> bool {
    let _drawing = crate::frames::Drawing::begin();
    crate::autolayout::before_showing(win_ptr);
    let t0 = Instant::now();
    let (bg, frame_view, w, h) = {
        let Ok(map) = windows().lock() else { return false; };
        let Some(ws) = map.get(&win_ptr) else { return false; };
        let (w, h) = ws.points();
        ((ws.background_color, ws.background_from), ws.frame_view, w, h)
    };
    let bg = crate::color::kept(bg.1).unwrap_or(bg.0);
    let mut ctx = window_context(w, h);
    let scale = ctx.width as f64 / w as f64;
    ctx.scale_ctm(scale, scale);
    // How solid the window is, with all in it.
    let alpha = f64::from_bits(obuntu_abi_foundation::props::load_or(win_ptr as *mut c_void, "alphaValue", 1.0f64.to_bits())).clamp(0.0, 1.0);
    if alpha < 1.0 {
        ctx.gstate.alpha = alpha as f32;
        ctx.begin_layer();
    }
    ctx.set_rgb_fill_color(bg[0], bg[1], bg[2], bg[3]);
    ctx.fill_rect(CGRect::new(0.0, 0.0, w as f64, h as f64));
    if frame_view != 0 {
        render_view_tree(frame_view, &mut ctx);
    }
    if alpha < 1.0 {
        ctx.end_layer();
    }
    crate::panels::draw_over(win_ptr, &mut ctx, scale);
    crate::menus::draw_over(win_ptr, &mut ctx, scale);
    crate::dragging::draw_over(win_ptr, &mut ctx);
    telemetry().record_frame_ns(t0.elapsed().as_nanos() as u64);
    let Ok(mut map) = windows().lock() else { return false; };
    if let Some(ws) = map.get_mut(&win_ptr) {
        ws.context = ctx;
        ws.dirty = false;
        true
    } else {
        false
    }
}

/// Attach a live native Hyprland Wayland window to an `NSWindow` and present its composited frame.
/// Tags this process's Wayland windows with the app's `CFBundleIdentifier` (once).
fn ensure_wayland_app_id() {
    static DONE: OnceLock<()> = OnceLock::new();
    DONE.get_or_init(|| {
        let cls = objc_getClass(c"NSBundle".as_ptr()) as *mut c_void;
        if cls.is_null() {
            return;
        }
        let main = objc_msgSend(cls, intern_sel("mainBundle"), 0, 0, 0, 0);
        if main.is_null() {
            return;
        }
        let id = objc_msgSend(main, intern_sel("bundleIdentifier"), 0, 0, 0, 0);
        if let Some(id) = obuntu_abi_foundation::strings::nsstring_to_string(id) {
            obuntu_bridge_wayland::set_app_id(&id);
        }
    });
}

/// Windows whose compositor connection failed, and when; retried after a pause rather than
/// on every pass of the event loop.
fn attach_failures() -> &'static Mutex<HashMap<usize, Instant>> {
    static F: OnceLock<Mutex<HashMap<usize, Instant>>> = OnceLock::new();
    F.get_or_init(|| Mutex::new(HashMap::new()))
}

pub fn attach_and_present_wayland(win_ptr: usize) -> Result<(), String> {
    let has_surface = windows().lock().unwrap().get(&win_ptr).is_some_and(|w| w.wayland.is_some());
    if !has_surface {
        if let Some(t) = attach_failures().lock().unwrap().get(&win_ptr) {
            if t.elapsed() < Duration::from_secs(2) {
                return Err("compositor connection failed recently".into());
            }
        }
    }
    let r = attach_and_present_wayland_inner(win_ptr);
    if r.is_err() && !has_surface {
        attach_failures().lock().unwrap().insert(win_ptr, Instant::now());
    }
    r
}

fn attach_and_present_wayland_inner(win_ptr: usize) -> Result<(), String> {
    // One that is over another is a surface of that window's.
    if crate::panels::is_seated(win_ptr) {
        composite_window(win_ptr);
        crate::panels::show(win_ptr);
        return Ok(());
    }
    ensure_wayland_app_id();
    composite_window(win_ptr);
    let mut map = windows().lock().unwrap();
    let ws = map.get_mut(&win_ptr).ok_or("unknown NSWindow pointer")?;
    if ws.wayland.is_none() {
        ws.open()?;
        answer_for_the_busy();
        crate::focus::hopes_for_keys();
    } else {
        ws.present()?;
    }
    ws.visible = true;
    Ok(())
}

/// Snapshot the composited RGBA8888 pixels of an `NSWindow` without requiring a live Wayland window.
pub fn window_rgba_snapshot(win_ptr: usize) -> Option<(u32, u32, Vec<u8>)> {
    composite_window(win_ptr);
    let map = windows().lock().ok()?;
    let ws = map.get(&win_ptr)?;
    Some((ws.context.width, ws.context.height, ws.context.pixels().to_vec()))
}

/// Save a composited `NSWindow` frame to PPM or PNG for automated visual verification.
pub fn save_window_screenshot(win_ptr: usize, path: &Path) -> std::io::Result<()> {
    if std::env::var_os("OBUNTU_MAC_TRACE_VIEWS").is_some() {
        let (root, cvc, wc, title) = windows()
            .lock()
            .ok()
            .and_then(|m| m.get(&win_ptr).map(|w| (w.frame_view, w.content_view_controller, w.window_controller, w.title.clone())))
            .unwrap_or_default();
        let cname = |o: usize| -> String {
            let c = obuntu_abi_objc::runtime::object_getClass(o as *const c_void);
            if o == 0 || c.is_null() { "nil".into() } else { unsafe { std::ffi::CStr::from_ptr(obuntu_abi_objc::runtime::class_getName(c)) }.to_string_lossy().into_owned() }
        };
        eprintln!("[views] window {win_ptr:#x} {} \"{title}\" controller={} contentViewController={}:", cname(win_ptr), cname(wc), cname(cvc));
        crate::state::dump_view_tree(root, 1);
        crate::autolayout::dump();
    }
    let Some((w, h, rgba)) = window_rgba_snapshot(win_ptr) else {
        return Err(std::io::Error::new(std::io::ErrorKind::NotFound, "unknown NSWindow"));
    };
    write_picture(path, w, h, &rgba)
}
pub(crate) fn write_picture(path: &Path, w: u32, h: u32, rgba: &[u8]) -> std::io::Result<()> {
    let is_png = path.extension().and_then(|s| s.to_str()).map(|e| e.eq_ignore_ascii_case("png")).unwrap_or(false);
    if is_png { write_png(path, w, h, rgba) } else { write_ppm(path, w, h, rgba) }
}

/// Frame-time telemetry: with `OBUNTU_MAC_TRACE_FRAMES` set, logs every window frame whose
/// composite + present exceeds one 60 Hz frame budget (or every frame when set to `all`).
fn trace_frame(id: usize, w: u32, h: u32, composite: Duration, total: Duration) {
    static MODE: OnceLock<Option<bool>> = OnceLock::new();
    let Some(all) = *MODE.get_or_init(|| std::env::var("OBUNTU_MAC_TRACE_FRAMES").ok().map(|v| v == "all")) else {
        return;
    };
    if all || total > Duration::from_micros(16_667) {
        eprintln!(
            "[frame] window={id:#x} {w}x{h} composite={:.2}ms total={:.2}ms",
            composite.as_secs_f64() * 1e3,
            total.as_secs_f64() * 1e3
        );
    }
}

/// Pump Wayland events and repaint dirty visible windows; returns count of active Wayland windows.
pub fn pump_all_windows(timeout_ms: i32) -> usize {
    crate::input::tick();
    crate::input::run_script();
    obuntu_bridge_cg::CATransaction::end_implicit();
    crate::animation::tick();
    if obuntu_bridge_cg::ca_show::run_animations() {
        obuntu_bridge_cg::publish_all_ca_contexts();
    }
    let remote_updated = obuntu_bridge_cg::any_remote_ca_context_updated()
        || obuntu_bridge_cg::take_layer_tree_dirty();
    let ids: Vec<usize> = windows().lock().unwrap().keys().copied().collect();
    let mut active_wayland = 0usize;
    if remote_updated {
        crate::pace::lively();
    }
    let mut resized_events: Vec<(usize, usize, usize, u32, u32)> = Vec::new();
    let mut close_requests: Vec<usize> = Vec::new();
    let mut live_resize_events: Vec<(usize, usize, usize, bool)> = Vec::new();
    for id in ids {
        let mut arrived = Vec::new();
        let needs_composite = {
            let mut map = windows().lock().unwrap();
            let Some(ws) = map.get_mut(&id) else { continue; };
            if ws.closed { continue; }
            if remote_updated && ws.visible {
                ws.dirty = true;
            }
            let limits = ws.size_limits();
            let mut points = ws.points();
            if let Some(ref mut wl) = ws.wayland {
                let _ = wl.set_size_limits(limits);
                if let Ok(events) = wl.pump_events(timeout_ms) {
                    for ev in events {
                        arrived.push((id, ws.frame.size.height, ev.clone()));
                        match ev {
                            WaylandEvent::Close => close_requests.push(id),
                            WaylandEvent::Configure { width, height, .. } if width > 0 && height > 0 => {
                                if points != (width, height) {
                                    points = (width, height);
                                    ws.frame.size.width = width as f64;
                                    ws.frame.size.height = height as f64;
                                    ws.context = window_context(width, height);
                                    ws.dirty = true;
                                    resized_events.push((id, ws.content_view, ws.delegate, width, height));
                                }
                            }
                            _ => {}
                        }
                    }
                }
                if wl.resizing != ws.live_resize {
                    ws.live_resize = wl.resizing;
                    live_resize_events.push((id, ws.content_view, ws.delegate, wl.resizing));
                }
                if !ws.closed { active_wayland += 1; }
            }
            ws.visible && ws.dirty && !ws.closed
        };
        if needs_composite || !arrived.is_empty() {
            crate::pace::lively();
        }
        for (id, height, ev) in arrived {
            crate::input::handle(id, height, &ev);
        }
        if needs_composite && crate::panels::is_seated(id) {
            composite_window(id);
            crate::panels::show(id);
        } else if needs_composite {
            let t0 = Instant::now();
            composite_window(id);
            let composite_time = t0.elapsed();
            let mut map = windows().lock().unwrap();
            if let Some(ws) = map.get_mut(&id) {
                let (w, h) = (ws.context.width, ws.context.height);
                let _ = ws.present();
                trace_frame(id, w, h, composite_time, t0.elapsed());
            }
        }
    }
    for id in close_requests {
        objc_msgSend(id as *mut c_void, intern_sel("performClose:"), 0, 0, 0, 0);
    }
    // A live resize starts before the first new size and ends after the last.
    let (starts, ends): (Vec<_>, Vec<_>) = live_resize_events.into_iter().partition(|e| e.3);
    for (id, content_view, delegate, _) in starts {
        post_notification_and_delegate("NSWindowWillStartLiveResizeNotification", id as *mut c_void, delegate as *mut c_void, "windowWillStartLiveResize:");
        crate::views::send_to_subtree(content_view, "viewWillStartLiveResize");
    }
    let finished = ends;
    for (id, content_view, delegate, width, height) in resized_events {
        crate::more_calls::placed(id);
        fill_window(id, content_view, width as f64, height as f64);
        post_notification_and_delegate(
            "NSWindowDidResizeNotification",
            id as *mut c_void,
            delegate as *mut c_void,
            "windowDidResize:",
        );
        crate::events::post_own(crate::events::Own::WindowMoved, id);
    }
    for (id, content_view, delegate, _) in finished {
        crate::views::send_to_subtree(content_view, "viewDidEndLiveResize");
        post_notification_and_delegate("NSWindowDidEndLiveResizeNotification", id as *mut c_void, delegate as *mut c_void, "windowDidEndLiveResize:");
    }
    active_wayland
}

/// Whether the user is resizing the window by dragging its edge.
pub fn window_in_live_resize(win: usize) -> bool {
    windows().lock().unwrap().get(&win).is_some_and(|w| w.live_resize)
}

// --- NSWindow ObjC IMPs ---

extern "C-unwind" fn win_init_rect(obj: *mut c_void, _: *const c_char, style: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let r = obuntu_abi_objc::dispatch::msg_rect_arg();
    // `-init` gives no rectangle; a window cannot be smaller than a point.
    let side = |v: f64, most: f64| if v.is_finite() { v.round().clamp(1.0, most) as u32 } else { 1 };
    let (w, h) = (side(r[2], 7680.0), side(r[3], 4320.0));
    let at = |v: f64| if v.is_finite() { v } else { 0.0 };
    let (frame_view, content_view) = default_views(obj as usize, w as f64, h as f64);
    windows().lock().unwrap().insert(obj as usize, WindowState {
        title: "Window".into(),
        frame: CGRect::new(at(r[0]), at(r[1]), w as f64, h as f64),
        style_mask: style,
        frame_view,
        content_view,
        content_view_controller: 0,
        window_controller: 0,
        delegate: 0,
        toolbar: 0,
        toolbar_style: 0,
        titlebar_separator_style: 0,
        collection_behavior: 0,
        background_color: [0.11, 0.12, 0.15, 1.0],
        edited: false,
        background_from: crate::color::USUAL_WINDOW,
        visible: false,
        is_key: false,
        is_main: false,
        miniaturized: false,
        tabbing_mode: 0,
        restorable: true,
        released_when_closed: false,
        movable: true,
        first_responder: 0,
        initial_first_responder: 0,
        dragged_types: Vec::new(),
        live_resize: false,
        standard_buttons: HashMap::new(),
        content_min_size: CGSize { width: 0.0, height: 0.0 },
        content_max_size: CGSize { width: 10_000.0, height: 10_000.0 },
        titlebar_appears_transparent: false,
        title_visibility: 0,
        excluded_from_windows_menu: false,
        parent_window: 0,
        level: 0,
        dirty: true,
        closed: false,
        passes_pointer: false,
        context: window_context(w, h),
        wayland: None,
    });
    obj
}

extern "C-unwind" fn win_init_coder(obj: *mut c_void, _: *const c_char, _coder: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    if obj.is_null() {
        return std::ptr::null_mut();
    }
    let exists = windows().lock().unwrap().contains_key(&(obj as usize));
    if !exists {
        let (frame_view, content_view) = default_views(obj as usize, 800.0, 600.0);
        windows().lock().unwrap().insert(obj as usize, WindowState {
            title: String::new(),
            frame: CGRect::new(0.0, 0.0, 800.0, 600.0),
            style_mask: 0x0f,
            frame_view,
            content_view,
            content_view_controller: 0,
            window_controller: 0,
            delegate: 0,
            toolbar: 0,
            toolbar_style: 0,
            titlebar_separator_style: 0,
            collection_behavior: 0,
            background_color: [0.11, 0.12, 0.15, 1.0],
        edited: false,
            background_from: crate::color::USUAL_WINDOW,
            visible: false,
            is_key: false,
            is_main: false,
            miniaturized: false,
            tabbing_mode: 0,
            restorable: true,
            released_when_closed: false,
            movable: true,
            first_responder: 0,
        initial_first_responder: 0,
        dragged_types: Vec::new(),
        live_resize: false,
            standard_buttons: HashMap::new(),
            content_min_size: CGSize { width: 0.0, height: 0.0 },
            content_max_size: CGSize { width: 10_000.0, height: 10_000.0 },
            titlebar_appears_transparent: false,
            title_visibility: 0,
            excluded_from_windows_menu: false,
            parent_window: 0,
            level: 0,
            dirty: true,
            closed: false,
        passes_pointer: false,
            context: window_context(800, 600),
            wayland: None,
        });
    }
    obj
}

extern "C-unwind" fn win_title(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let t = windows().lock().unwrap().get(&(obj as usize)).map(|w| w.title.clone()).unwrap_or_default();
    obuntu_abi_foundation::init_foundation_classes();
    obuntu_abi_foundation::strings::nsstring_from_str(&t)
}

extern "C-unwind" fn win_content_view_controller(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    windows().lock().unwrap().get(&(obj as usize)).map(|w| w.content_view_controller).unwrap_or(0) as *mut c_void
}

extern "C-unwind" fn win_set_content_view_controller(obj: *mut c_void, _: *const c_char, vc: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    retain_objc(vc);
    let old_vc = {
        let mut map = windows().lock().unwrap();
        if let Some(ws) = map.get_mut(&(obj as usize)) {
            let old = ws.content_view_controller;
            ws.content_view_controller = vc;
            old
        } else {
            0
        }
    };
    if vc != 0 {
        let view = objc_msgSend(vc as *mut c_void, intern_sel("view"), 0, 0, 0, 0);
        if !view.is_null() {
            objc_msgSend(obj, intern_sel("setContentView:"), view as usize, 0, 0, 0);
        }
    }
    release_objc(old_vc);
    std::ptr::null_mut()
}

extern "C-unwind" fn win_window_controller(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    windows().lock().unwrap().get(&(obj as usize)).map(|w| w.window_controller).unwrap_or(0) as *mut c_void
}

extern "C-unwind" fn win_set_window_controller(obj: *mut c_void, _: *const c_char, wc: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    if let Some(ws) = windows().lock().unwrap().get_mut(&(obj as usize)) {
        ws.window_controller = wc;
    }
    std::ptr::null_mut()
}

extern "C-unwind" fn win_toolbar(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    windows().lock().unwrap().get(&(obj as usize)).map(|w| w.toolbar).unwrap_or(0) as *mut c_void
}

extern "C-unwind" fn win_set_toolbar(obj: *mut c_void, _: *const c_char, tb: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let before = crate::toolbar::above_content(obj as usize);
    retain_objc(tb);
    let old = windows().lock().unwrap().get_mut(&(obj as usize)).map_or(0, |ws| std::mem::replace(&mut ws.toolbar, tb));
    crate::toolbar::was_set(obj as usize, old as *mut c_void, before);
    release_objc(old);
    std::ptr::null_mut()
}

extern "C-unwind" fn win_set_style_mask(obj: *mut c_void, _: *const c_char, mask: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    if let Some(ws) = windows().lock().unwrap().get_mut(&(obj as usize)) {
        ws.style_mask = mask;
    }
    std::ptr::null_mut()
}

extern "C-unwind" fn win_collection_behavior(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    windows().lock().unwrap().get(&(obj as usize)).map(|w| w.collection_behavior).unwrap_or(0) as *mut c_void
}

extern "C-unwind" fn win_set_collection_behavior(obj: *mut c_void, _: *const c_char, cb: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    if let Some(ws) = windows().lock().unwrap().get_mut(&(obj as usize)) {
        ws.collection_behavior = cb;
    }
    std::ptr::null_mut()
}

extern "C-unwind" fn win_toolbar_style(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    windows().lock().unwrap().get(&(obj as usize)).map(|w| w.toolbar_style).unwrap_or(0) as usize as *mut c_void
}

extern "C-unwind" fn win_set_toolbar_style(obj: *mut c_void, _: *const c_char, s: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    if let Some(ws) = windows().lock().unwrap().get_mut(&(obj as usize)) {
        ws.toolbar_style = s as isize;
    }
    std::ptr::null_mut()
}

extern "C-unwind" fn win_titlebar_separator_style(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    windows().lock().unwrap().get(&(obj as usize)).map(|w| w.titlebar_separator_style).unwrap_or(0) as usize as *mut c_void
}

extern "C-unwind" fn win_set_titlebar_separator_style(obj: *mut c_void, _: *const c_char, s: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    if let Some(ws) = windows().lock().unwrap().get_mut(&(obj as usize)) {
        ws.titlebar_separator_style = s as isize;
    }
    std::ptr::null_mut()
}

extern "C-unwind" fn win_set_title(obj: *mut c_void, _: *const c_char, title_ptr: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let title = extract_string(title_ptr as *const c_void);
    if let Some(ws) = windows().lock().unwrap().get_mut(&(obj as usize)) {
        ws.title = title;
        show_title(ws);
    }
    std::ptr::null_mut()
}
/// What the desktop calls a window: a document with changes says so, as in a Mac's title bar.
fn show_title(ws: &mut WindowState) {
    let title = if ws.edited { format!("{} — Edited", ws.title) } else { ws.title.clone() };
    if let Some(wl) = &mut ws.wayland {
        let _ = wl.set_title(&title);
    }
}
extern "C-unwind" fn win_set_edited(obj: *mut c_void, _: *const c_char, on: bool) {
    if let Some(ws) = windows().lock().unwrap().get_mut(&(obj as usize)).filter(|w| w.edited != on) {
        ws.edited = on;
        show_title(ws);
    }
}
extern "C-unwind" fn win_is_edited(obj: *mut c_void, _: *const c_char) -> bool {
    windows().lock().unwrap().get(&(obj as usize)).is_some_and(|w| w.edited)
}

extern "C-unwind" fn win_content_view(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    windows().lock().unwrap().get(&(obj as usize)).map(|w| w.content_view).unwrap_or(0) as *mut c_void
}

extern "C-unwind" fn win_set_content_view(obj: *mut c_void, _: *const c_char, view_ptr: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    retain_objc(view_ptr);
    let (old_view, win_size) = {
        let mut map = windows().lock().unwrap();
        if let Some(ws) = map.get_mut(&(obj as usize)) {
            let old = ws.content_view;
            ws.content_view = view_ptr;
            ws.dirty = true;
            (old, (ws.frame.size.width, ws.frame.size.height))
        } else {
            (0, (800.0, 600.0))
        }
    };
    crate::views::attach_content_view_to_window(
        obj,
        old_view,
        view_ptr as *mut c_void,
        CGRect::new(0.0, 0.0, win_size.0, win_size.1 - crate::toolbar::above_content(obj as usize)),
    );
    release_objc(old_view);
    crate::toolbar::place(obj as usize);
    std::ptr::null_mut()
}

extern "C-unwind" fn win_set_bg_color(obj: *mut c_void, _: *const c_char, col_ptr: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let col = crate::color::rgba(col_ptr);
    let from = crate::color::source_of(col_ptr);
    if let (Some(c), Some(ws)) = (col, windows().lock().unwrap().get_mut(&(obj as usize))) {
        (ws.background_color, ws.background_from) = (c, from);
        ws.dirty = true;
    }
    std::ptr::null_mut()
}

fn post_window_visible_notifications(win: *mut c_void, delegate: *mut c_void, became_key: bool) {
    post_notification_and_delegate(
        "NSWindowDidChangeOcclusionStateNotification",
        win,
        delegate,
        "windowDidChangeOcclusionState:",
    );
    post_notification_and_delegate(
        "NSWindowDidExposeNotification",
        win,
        delegate,
        "windowDidExpose:",
    );
    if became_key {
        post_notification_and_delegate(
            "NSWindowDidBecomeKeyNotification",
            win,
            delegate,
            "windowDidBecomeKey:",
        );
        post_notification_and_delegate(
            "NSWindowDidBecomeMainNotification",
            win,
            delegate,
            "windowDidBecomeMain:",
        );
    }
}

extern "C-unwind" fn win_miniaturize(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let delegate = {
        let mut map = windows().lock().unwrap();
        if let Some(ws) = map.get_mut(&(obj as usize)) {
            ws.miniaturized = true;
            if let Some(Err(e)) = ws.wayland.as_mut().map(NativeWaylandWindow::set_minimized) {
                eprintln!("[appkit] the window cannot be put away: {e}");
            }
            ws.visible = false;
            ws.is_key = false;
            ws.delegate as *mut c_void
        } else {
            std::ptr::null_mut()
        }
    };
    post_notification_and_delegate(
        "NSWindowDidChangeOcclusionStateNotification",
        obj,
        delegate,
        "windowDidChangeOcclusionState:",
    );
    post_notification_and_delegate(
        "NSWindowDidMiniaturizeNotification",
        obj,
        delegate,
        "windowDidMiniaturize:",
    );
    std::ptr::null_mut()
}

extern "C-unwind" fn win_deminiaturize(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let delegate = {
        let mut map = windows().lock().unwrap();
        if let Some(ws) = map.get_mut(&(obj as usize)) {
            ws.miniaturized = false;
            ws.visible = true;
            ws.is_key = true;
            ws.is_main = true;
            ws.dirty = true;
            ws.delegate as *mut c_void
        } else {
            std::ptr::null_mut()
        }
    };
    composite_window(obj as usize);
    post_notification_and_delegate(
        "NSWindowDidDeminiaturizeNotification",
        obj,
        delegate,
        "windowDidDeminiaturize:",
    );
    post_window_visible_notifications(obj, delegate, true);
    std::ptr::null_mut()
}

extern "C" fn win_frame_stret(sret: *mut c_void, obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize) -> *mut c_void {
    let r = windows()
        .lock()
        .unwrap()
        .get(&(obj as usize))
        .map(|w| [w.frame.origin.x, w.frame.origin.y, w.frame.size.width, w.frame.size.height])
        .unwrap_or([0.0, 0.0, 1280.0, 720.0]);
    if !sret.is_null() {
        unsafe { std::ptr::copy_nonoverlapping(r.as_ptr(), sret as *mut f64, 4); }
    }
    sret
}

extern "C-unwind" fn win_backing_scale(_: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> f64 {
    window_scale() as f64
}

/// `convertRectToBacking:`: points to pixels.
extern "C-unwind" fn win_rect_to_backing(_: *mut c_void, _: *const c_char, r: CGRect) -> CGRect {
    let s = window_scale() as f64;
    CGRect::new(r.origin.x * s, r.origin.y * s, r.size.width * s, r.size.height * s)
}

/// `convertRectFromBacking:`: pixels to points.
extern "C-unwind" fn win_rect_from_backing(_: *mut c_void, _: *const c_char, r: CGRect) -> CGRect {
    let s = window_scale() as f64;
    CGRect::new(r.origin.x / s, r.origin.y / s, r.size.width / s, r.size.height / s)
}

extern "C-unwind" fn win_convert_point_from_screen(obj: *mut c_void, _: *const c_char, x: f64, y: f64) -> CGPoint {
    let (ox, oy) = windows()
        .lock()
        .unwrap()
        .get(&(obj as usize))
        .map(|w| (w.frame.origin.x, w.frame.origin.y))
        .unwrap_or((0.0, 0.0));
    CGPoint {
        x: if x.is_finite() { x - ox } else { 0.0 },
        y: if y.is_finite() { y - oy } else { 0.0 },
    }
}

extern "C-unwind" fn win_convert_point_to_screen(obj: *mut c_void, _: *const c_char, x: f64, y: f64) -> CGPoint {
    let (ox, oy) = windows()
        .lock()
        .unwrap()
        .get(&(obj as usize))
        .map(|w| (w.frame.origin.x, w.frame.origin.y))
        .unwrap_or((0.0, 0.0));
    CGPoint {
        x: if x.is_finite() { x + ox } else { ox },
        y: if y.is_finite() { y + oy } else { oy },
    }
}

extern "C-unwind" fn win_number(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    ((obj as usize) & 0x7fff_ffff).max(1) as *mut c_void
}

extern "C-unwind" fn win_screen(_: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let cls = objc_getClass(b"NSScreen\0".as_ptr() as *const c_char);
    if cls.is_null() {
        std::ptr::null_mut()
    } else {
        objc_msgSend(cls as *mut c_void, intern_sel("mainScreen"), 0, 0, 0, 0)
    }
}

/// The space the window's colours are in for the app; what is shown is converted by the desktop.
extern "C-unwind" fn win_set_color_space(obj: *mut c_void, _: *const c_char, space: *mut c_void) {
    obuntu_abi_foundation::props::store(obj, "colorSpace", obuntu_abi_foundation::props::Kind::Strong, space as u64);
}
extern "C-unwind" fn win_set_ignores_mouse(obj: *mut c_void, _: *const c_char, on: bool) {
    if let Some(ws) = windows().lock().unwrap().get_mut(&(obj as usize)) {
        ws.passes_pointer = on;
        if let Some(wl) = &mut ws.wayland {
            let _ = wl.set_pointer_passes(on);
        }
    }
}
extern "C-unwind" fn win_ignores_mouse(obj: *mut c_void, _: *const c_char) -> bool {
    windows().lock().unwrap().get(&(obj as usize)).is_some_and(|w| w.passes_pointer)
}
extern "C-unwind" fn win_color_space(w: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let own = obuntu_abi_foundation::props::load(w, "colorSpace") as *mut c_void;
    if !own.is_null() {
        return own;
    }
    let cls = objc_getClass(b"NSColorSpace\0".as_ptr() as *const c_char);
    if cls.is_null() {
        std::ptr::null_mut()
    } else {
        let cs = objc_msgSend(cls as *mut c_void, intern_sel("sRGBColorSpace"), 0, 0, 0, 0);
        if cs.is_null() { class_createInstance(cls, 0) } else { cs }
    }
}

extern "C-unwind" fn win_display(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    composite_window(obj as usize);
    let mut map = windows().lock().unwrap();
    if let Some(ws) = map.get_mut(&(obj as usize)) {
        let _ = ws.present();
    }
    std::ptr::null_mut()
}

extern "C-unwind" fn win_is_visible(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let vis = windows()
        .lock()
        .unwrap()
        .get(&(obj as usize))
        .map(|w| w.visible && !w.closed && !w.miniaturized)
        .unwrap_or(false);
    (vis as usize) as *mut c_void
}

extern "C-unwind" fn win_occlusion_state(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let vis = windows()
        .lock()
        .unwrap()
        .get(&(obj as usize))
        .map(|w| w.visible && !w.closed && !w.miniaturized)
        .unwrap_or(false);
    (if vis { NS_WINDOW_OCCLUSION_STATE_VISIBLE } else { 0 }) as *mut c_void
}

extern "C-unwind" fn win_is_key(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let k = windows().lock().unwrap().get(&(obj as usize)).map(|w| w.is_key && !w.closed).unwrap_or(false);
    (k as usize) as *mut c_void
}

extern "C-unwind" fn win_is_main(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let m = windows()
        .lock()
        .unwrap()
        .get(&(obj as usize))
        .map(|w| (w.is_main || w.is_key) && !w.closed)
        .unwrap_or(false);
    (m as usize) as *mut c_void
}

extern "C-unwind" fn win_is_miniaturized(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let m = windows().lock().unwrap().get(&(obj as usize)).map(|w| w.miniaturized).unwrap_or(false);
    (m as usize) as *mut c_void
}

extern "C-unwind" fn win_true(_: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    1usize as *mut c_void
}

extern "C-unwind" fn win_style_mask(_: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    0xfusize as *mut c_void // Titled | Closable | Miniaturizable | Resizable
}

extern "C-unwind" fn win_set_delegate(obj: *mut c_void, _: *const c_char, del: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    if let Some(ws) = windows().lock().unwrap().get_mut(&(obj as usize)) {
        ws.delegate = del;
    }
    std::ptr::null_mut()
}

extern "C-unwind" fn win_delegate(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    windows().lock().unwrap().get(&(obj as usize)).map(|w| w.delegate).unwrap_or(0) as *mut c_void
}

extern "C-unwind" fn win_set_tabbing_mode(obj: *mut c_void, _: *const c_char, mode: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    if let Some(ws) = windows().lock().unwrap().get_mut(&(obj as usize)) { ws.tabbing_mode = mode as isize; }
    std::ptr::null_mut()
}
extern "C-unwind" fn win_tabbing_mode(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    windows().lock().unwrap().get(&(obj as usize)).map(|w| w.tabbing_mode).unwrap_or(0) as usize as *mut c_void
}
extern "C-unwind" fn win_set_restorable(obj: *mut c_void, _: *const c_char, flag: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    if let Some(ws) = windows().lock().unwrap().get_mut(&(obj as usize)) { ws.restorable = flag != 0; }
    std::ptr::null_mut()
}
extern "C-unwind" fn win_is_restorable(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let r = windows().lock().unwrap().get(&(obj as usize)).map(|w| w.restorable).unwrap_or(true);
    usize::from(r) as *mut c_void
}
extern "C-unwind" fn win_disable_snapshot_restoration(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    if let Some(ws) = windows().lock().unwrap().get_mut(&(obj as usize)) { ws.restorable = false; }
    std::ptr::null_mut()
}
extern "C-unwind" fn win_set_released_when_closed(obj: *mut c_void, _: *const c_char, flag: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    if let Some(ws) = windows().lock().unwrap().get_mut(&(obj as usize)) { ws.released_when_closed = flag != 0; }
    std::ptr::null_mut()
}
extern "C-unwind" fn win_is_released_when_closed(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let r = windows().lock().unwrap().get(&(obj as usize)).map(|w| w.released_when_closed).unwrap_or(false);
    usize::from(r) as *mut c_void
}
extern "C-unwind" fn win_set_movable(obj: *mut c_void, _: *const c_char, flag: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    if let Some(ws) = windows().lock().unwrap().get_mut(&(obj as usize)) { ws.movable = flag != 0; }
    std::ptr::null_mut()
}
extern "C-unwind" fn win_is_movable(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let m = windows().lock().unwrap().get(&(obj as usize)).map(|w| w.movable).unwrap_or(true);
    usize::from(m) as *mut c_void
}
extern "C-unwind" fn win_make_first_responder(obj: *mut c_void, _: *const c_char, resp: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    if let Some(ws) = windows().lock().unwrap().get_mut(&(obj as usize)) {
        ws.first_responder = resp;
    }
    1usize as *mut c_void
}
extern "C-unwind" fn win_first_responder(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let fr = windows().lock().unwrap().get(&(obj as usize)).map(|w| w.first_responder).unwrap_or(0);
    if fr != 0 { fr as *mut c_void } else { obj }
}
extern "C-unwind" fn win_standard_window_button(obj: *mut c_void, _: *const c_char, kind: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    if let Some(&existing) = windows().lock().unwrap().get(&(obj as usize)).and_then(|w| w.standard_buttons.get(&kind)) {
        return existing as *mut c_void;
    }
    let btn = crate::views::make_button("", CGRect::new(8.0 + (kind as f64) * 20.0, 6.0, 14.0, 14.0));
    objc_retain(btn);
    if let Some(ws) = windows().lock().unwrap().get_mut(&(obj as usize)) {
        ws.standard_buttons.insert(kind, btn as usize);
    }
    btn
}
extern "C-unwind" fn win_set_content_min_size(obj: *mut c_void, _: *const c_char, w: f64, h: f64) {
    if !w.is_finite() || !h.is_finite() { return; }
    if let Some(ws) = windows().lock().unwrap().get_mut(&(obj as usize)) {
        ws.content_min_size = CGSize { width: w.max(0.0), height: h.max(0.0) };
    }
}
extern "C-unwind" fn win_content_min_size(obj: *mut c_void, _: *const c_char) -> CGSize {
    windows().lock().unwrap().get(&(obj as usize)).map(|w| w.content_min_size).unwrap_or(CGSize { width: 0.0, height: 0.0 })
}
extern "C-unwind" fn win_set_content_max_size(obj: *mut c_void, _: *const c_char, w: f64, h: f64) {
    if !w.is_finite() || !h.is_finite() { return; }
    if let Some(ws) = windows().lock().unwrap().get_mut(&(obj as usize)) {
        ws.content_max_size = CGSize { width: w.max(0.0), height: h.max(0.0) };
    }
}
extern "C-unwind" fn win_content_max_size(obj: *mut c_void, _: *const c_char) -> CGSize {
    windows().lock().unwrap().get(&(obj as usize)).map(|w| w.content_max_size).unwrap_or(CGSize { width: 10_000.0, height: 10_000.0 })
}
extern "C-unwind" fn win_is_zoomed(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    usize::from(large(obj as usize).0) as *mut c_void
}
/// Whether the desktop has a window as large as it can be, and over everything.
pub(crate) fn large(win: usize) -> (bool, bool) {
    windows().lock().unwrap().get(&win).and_then(|w| w.wayland.as_ref()).map_or((false, false), |w| (w.maximized, w.fullscreen))
}
/// Asks the desktop for either.
pub(crate) fn make_large(win: usize, on: bool, whole_screen: bool) {
    if let Some(w) = windows().lock().unwrap().get_mut(&win).and_then(|w| w.wayland.as_mut()) {
        let r = if whole_screen { w.set_fullscreen(on) } else { w.set_maximized(on) };
        if let Err(e) = r {
            eprintln!("[appkit] the window's size cannot be changed: {e}");
        }
    }
}
extern "C-unwind" fn win_set_titlebar_transparent(obj: *mut c_void, _: *const c_char, flag: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    if let Some(ws) = windows().lock().unwrap().get_mut(&(obj as usize)) { ws.titlebar_appears_transparent = flag != 0; }
    std::ptr::null_mut()
}
extern "C-unwind" fn win_titlebar_transparent(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let v = windows().lock().unwrap().get(&(obj as usize)).map(|w| w.titlebar_appears_transparent).unwrap_or(false);
    usize::from(v) as *mut c_void
}
extern "C-unwind" fn win_set_title_visibility(obj: *mut c_void, _: *const c_char, vis: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    if let Some(ws) = windows().lock().unwrap().get_mut(&(obj as usize)) { ws.title_visibility = vis as isize; }
    std::ptr::null_mut()
}
extern "C-unwind" fn win_title_visibility(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    windows().lock().unwrap().get(&(obj as usize)).map(|w| w.title_visibility).unwrap_or(0) as usize as *mut c_void
}
extern "C-unwind" fn win_set_excluded_win_menu(obj: *mut c_void, _: *const c_char, flag: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    if let Some(ws) = windows().lock().unwrap().get_mut(&(obj as usize)) { ws.excluded_from_windows_menu = flag != 0; }
    std::ptr::null_mut()
}
extern "C-unwind" fn win_excluded_win_menu(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let v = windows().lock().unwrap().get(&(obj as usize)).map(|w| w.excluded_from_windows_menu).unwrap_or(false);
    usize::from(v) as *mut c_void
}
extern "C-unwind" fn win_parent_window(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    windows().lock().unwrap().get(&(obj as usize)).map(|w| w.parent_window).unwrap_or(0) as *mut c_void
}
extern "C-unwind" fn win_set_level(obj: *mut c_void, _: *const c_char, lvl: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    if let Some(ws) = windows().lock().unwrap().get_mut(&(obj as usize)) { ws.level = lvl as isize; }
    std::ptr::null_mut()
}
extern "C-unwind" fn win_level(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    windows().lock().unwrap().get(&(obj as usize)).map(|w| w.level).unwrap_or(0) as usize as *mut c_void
}

/// `setFrameOrigin:`: moves the window, keeping its size.
extern "C-unwind" fn win_set_frame_origin(obj: *mut c_void, _: *const c_char, x: usize, y: usize) {
    let (x, y) = (obuntu_abi_objc::dispatch::msg_f64(0, x), obuntu_abi_objc::dispatch::msg_f64(1, y));
    if !(x.is_finite() && y.is_finite()) {
        return;
    }
    let moved = {
        let mut map = windows().lock().unwrap();
        map.get_mut(&(obj as usize)).filter(|w| (w.frame.origin.x, w.frame.origin.y) != (x, y)).map(|w| {
            w.frame.origin.x = x;
            w.frame.origin.y = y;
            w.delegate
        })
    };
    if let Some(delegate) = moved {
        post_notification_and_delegate("NSWindowDidMoveNotification", obj, delegate as *mut c_void, "windowDidMove:");
        crate::panels::moved(obj as usize);
    }
}

extern "C-unwind" fn win_set_initial_first_responder(obj: *mut c_void, _: *const c_char, view: usize) {
    if let Some(w) = windows().lock().unwrap().get_mut(&(obj as usize)) {
        w.initial_first_responder = view;
    }
}

extern "C-unwind" fn win_initial_first_responder(obj: *mut c_void, _: *const c_char) -> usize {
    windows().lock().unwrap().get(&(obj as usize)).map(|w| w.initial_first_responder).unwrap_or(0)
}

extern "C-unwind" fn win_register_dragged_types(obj: *mut c_void, _: *const c_char, types: *mut c_void) {
    let names = crate::views::string_array(types);
    if let Some(w) = windows().lock().unwrap().get_mut(&(obj as usize)) {
        for n in names {
            if !w.dragged_types.contains(&n) {
                w.dragged_types.push(n);
            }
        }
    }
}

extern "C-unwind" fn win_unregister_dragged_types(obj: *mut c_void, _: *const c_char) {
    if let Some(w) = windows().lock().unwrap().get_mut(&(obj as usize)) {
        w.dragged_types.clear();
    }
}

extern "C-unwind" fn win_set_frame(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let [x, y, w, h] = obuntu_abi_objc::dispatch::msg_rect_arg();
    resize_window(obj, CGRect::new(x, y, w, h));
    std::ptr::null_mut()
}

/// `setContentSize:`: the content's bottom-left corner stays where it is.
extern "C-unwind" fn win_set_content_size(obj: *mut c_void, _: *const c_char, w: f64, h: f64) {
    let origin = windows().lock().unwrap().get(&(obj as usize)).map(|w| w.frame.origin);
    if let Some(o) = origin {
        resize_window(obj, CGRect::new(o.x, o.y, w, h + crate::toolbar::above_content(obj as usize)));
    }
}
/// Puts a window somewhere, as large as this.
pub(crate) fn set_frame(win: usize, r: CGRect) {
    resize_window(win as *mut c_void, r);
}
/// Makes a window as large as this, all of it, where it is.
pub(crate) fn set_frame_size(win: usize, w: f64, h: f64) {
    let origin = windows().lock().unwrap().get(&win).map(|w| w.frame.origin);
    if let Some(o) = origin {
        resize_window(win as *mut c_void, CGRect::new(o.x, o.y, w, h));
    }
}
/// Puts a window's content and toolbar where they belong.
pub(crate) fn refill(win: usize) {
    let known = windows().lock().unwrap().get(&win).map(|w| (w.content_view, w.frame.size));
    if let Some((c, s)) = known {
        fill_window(win, c, s.width, s.height);
    }
}

/// Sizes a window's frame view and content view to it.
fn fill_window(win: usize, content_view: usize, w: f64, h: f64) {
    let frame_view = windows().lock().unwrap().get(&win).map_or(0, |ws| ws.frame_view);
    let all = CGRect::new(0.0, 0.0, w, h);
    crate::views::set_view_frame(frame_view as *mut c_void, all);
    if content_view != 0 {
        crate::views::change_view_frame(content_view as *mut c_void, CGRect::new(0.0, 0.0, w, (h - crate::toolbar::above_content(win)).max(0.0)));
    }
    crate::toolbar::place(win);
}

pub(crate) fn resize_window(obj: *mut c_void, r: CGRect) {
    if ![r.origin.x, r.origin.y, r.size.width, r.size.height].iter().all(|v| v.is_finite()) {
        return;
    }
    let (w, h) = (r.size.width.round().clamp(1.0, 8192.0) as u32, r.size.height.round().clamp(1.0, 8192.0) as u32);
    let changed = {
        let mut map = windows().lock().unwrap();
        map.get_mut(&(obj as usize)).map(|ws| {
            let (resized, moved) = (ws.points() != (w, h), (ws.frame.origin.x, ws.frame.origin.y) != (r.origin.x, r.origin.y));
            ws.frame = CGRect::new(r.origin.x, r.origin.y, w as f64, h as f64);
            if resized {
                ws.context = window_context(w, h);
                ws.dirty = true;
            }
            (ws.content_view, ws.delegate as *mut c_void, resized, moved)
        })
    };
    let Some((content_view, delegate, resized, moved)) = changed else { return };
    fill_window(obj as usize, content_view, w as f64, h as f64);
    if moved || resized {
        crate::more_calls::placed(obj as usize);
    }
    if moved {
        post_notification_and_delegate("NSWindowDidMoveNotification", obj, delegate, "windowDidMove:");
    }
    if resized {
        post_notification_and_delegate("NSWindowDidResizeNotification", obj, delegate, "windowDidResize:");
    }
    if moved || resized {
        crate::events::post_own(crate::events::Own::WindowMoved, obj as usize);
        crate::panels::moved(obj as usize);
    }
}

extern "C-unwind" fn win_center(obj: *mut c_void, _: *const c_char) {
    let scr = win_screen(obj, std::ptr::null(), 0, 0, 0, 0);
    let sf = crate::extra_classes::screen_frame_rect(scr);
    let moved = {
        let mut map = windows().lock().unwrap();
        map.get_mut(&(obj as usize)).and_then(|w| {
            let x = (sf.origin.x + (sf.size.width - w.frame.size.width) * 0.5).floor();
            let y = (sf.origin.y + (sf.size.height - w.frame.size.height) * 0.5).floor();
            if (w.frame.origin.x, w.frame.origin.y) != (x, y) {
                w.frame.origin.x = x;
                w.frame.origin.y = y;
                Some(w.delegate)
            } else {
                None
            }
        })
    };
    if let Some(delegate) = moved {
        post_notification_and_delegate("NSWindowDidMoveNotification", obj, delegate as *mut c_void, "windowDidMove:");
        crate::panels::moved(obj as usize);
    }
}

/// A window's content is all of it but the toolbar, which is on top.
extern "C-unwind" fn win_content_rect(win: *mut c_void, _: *const c_char, r: CGRect) -> CGRect {
    CGRect::new(r.origin.x, r.origin.y, r.size.width, (r.size.height - crate::toolbar::above_content(win as usize)).max(0.0))
}
extern "C-unwind" fn win_frame_rect(win: *mut c_void, _: *const c_char, r: CGRect) -> CGRect {
    CGRect::new(r.origin.x, r.origin.y, r.size.width, r.size.height + crate::toolbar::above_content(win as usize))
}
/// The part of the content that nothing of the window lies over.
extern "C-unwind" fn win_clear_rect(win: *mut c_void, _: *const c_char) -> CGRect {
    let size = windows().lock().unwrap().get(&(win as usize)).map_or(CGSize { width: 0.0, height: 0.0 }, |w| w.frame.size);
    CGRect::new(0.0, 0.0, size.width, (size.height - crate::toolbar::height(win as usize)).max(0.0))
}
/// The pointer takes the window along until the button is let go of.
extern "C-unwind" fn win_drag(win: *mut c_void, _: *const c_char, _: *mut c_void) {
    if let Some(w) = windows().lock().unwrap().get_mut(&(win as usize)).and_then(|w| w.wayland.as_mut()) {
        if let Err(e) = w.start_move() {
            eprintln!("[AppKit] the window could not be moved: {e}");
        }
    }
}
extern "C-unwind" fn win_cls_with_content_vc(
    cls: *mut c_void,
    _: *const c_char,
    vc: usize,
    _: usize,
    _: usize,
    _: usize,
) -> *mut c_void {
    let mut rect = CGRect::new(100.0, 100.0, 800.0, 600.0);
    if vc != 0 {
        let view = objc_msgSend(vc as *mut c_void, intern_sel("view"), 0, 0, 0, 0);
        if !view.is_null() {
            if let Some(vs) = store().lock().unwrap().views.get(&(view as usize)) {
                if vs.frame.size.width >= 64.0 && vs.frame.size.height >= 64.0 {
                    rect.size = vs.frame.size;
                }
            }
        }
    }
    const STYLE: usize = 0x0f; // Titled | Closable | Miniaturizable | Resizable
    let c = cls as *const ObjcClass;
    let plain = objc_getClass(b"NSWindow\0".as_ptr() as *const c_char);
    let sel = intern_sel("initWithContentRect:styleMask:backing:defer:");
    let imp = obuntu_abi_objc::runtime::class_getMethodImplementation(c, sel);
    let plain_imp = obuntu_abi_objc::runtime::class_getMethodImplementation(plain, sel);
    let win = if c != plain && imp != plain_imp && !imp.is_null() {
        let new = objc_msgSend(cls, intern_sel("alloc"), 0, 0, 0, 0);
        if new.is_null() {
            return std::ptr::null_mut();
        }
        let r: Vec<u8> = [rect.origin.x, rect.origin.y, rect.size.width, rect.size.height]
            .iter()
            .flat_map(|v| v.to_le_bytes())
            .collect();
        let word = |v: u64| v.to_le_bytes().to_vec();
        let types = b"@@:{CGRect={CGPoint=dd}{CGSize=dd}}QQB";
        let made = obuntu_abi_foundation::invocation::call_typed(
            new,
            sel,
            imp,
            types,
            &[r, word(STYLE as u64), word(2), vec![0u8]],
        );
        u64::from_le_bytes(made.try_into().unwrap_or_default()) as *mut c_void
    } else {
        create_window_for_class(c, "", rect, STYLE)
    };
    if !win.is_null() && vc != 0 {
        objc_msgSend(win, intern_sel("setContentViewController:"), vc, 0, 0, 0);
    }
    win
}

extern "C-unwind" fn win_cls_rect_identity(_: *mut c_void, _: *const c_char, r: CGRect, _style: usize) -> CGRect {
    r
}

static ALLOWS_AUTOMATIC_TABBING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

extern "C-unwind" fn win_set_allows_tabbing(_: *mut c_void, _: *const c_char, allow: bool) {
    ALLOWS_AUTOMATIC_TABBING.store(allow, std::sync::atomic::Ordering::Release);
}

extern "C-unwind" fn win_allows_tabbing(_: *mut c_void, _: *const c_char) -> bool {
    ALLOWS_AUTOMATIC_TABBING.load(std::sync::atomic::Ordering::Acquire)
}

extern "C-unwind" fn win_with_content_view_controller(cls: *mut c_void, _: *const c_char, vc: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let view = if vc != 0 { objc_msgSend(vc as *mut c_void, intern_sel("view"), 0, 0, 0, 0) } else { std::ptr::null_mut() };
    let (mut w, mut h) = if !view.is_null() {
        crate::state::store()
            .lock()
            .ok()
            .and_then(|s| s.views.get(&(view as usize)).map(|v| (v.frame.size.width, v.frame.size.height)))
            .unwrap_or((480.0, 300.0))
    } else {
        (480.0, 300.0)
    };
    if w < 1.0 { w = 480.0; }
    if h < 1.0 { h = 300.0; }
    let win = create_window_for_class(cls as *const ObjcClass, "", CGRect::new(0.0, 0.0, w, h), 0x0f);
    if vc != 0 {
        objc_msgSend(win, intern_sel("setContentViewController:"), vc, 0, 0, 0);
    }
    win
}

pub fn register_window_class(responder: *const ObjcClass) -> *const ObjcClass {
    let cname = CString::new("NSWindow").unwrap();
    let cls = objc_allocateClassPair(responder, cname.as_ptr(), 0);
    let methods: [(&str, *const c_void); 19] = [
        ("init", win_init_rect as *const c_void),
        ("initWithContentRect:styleMask:backing:defer:", win_init_rect as *const c_void),
        ("initWithCoder:", win_init_coder as *const c_void),
        ("title", win_title as *const c_void),
        ("setTitle:", win_set_title as *const c_void),
        ("setDocumentEdited:", win_set_edited as *const c_void),
        ("isDocumentEdited", win_is_edited as *const c_void),
        ("contentView", win_content_view as *const c_void),
        ("setContentView:", win_set_content_view as *const c_void),
        ("contentViewController", win_content_view_controller as *const c_void),
        ("setContentViewController:", win_set_content_view_controller as *const c_void),
        ("windowController", win_window_controller as *const c_void),
        ("setWindowController:", win_set_window_controller as *const c_void),
        ("toolbar", win_toolbar as *const c_void),
        ("setToolbar:", win_set_toolbar as *const c_void),
        ("setBackgroundColor:", win_set_bg_color as *const c_void),
        ("display", win_display as *const c_void),
        ("displayIfNeeded", win_display as *const c_void),
        ("isVisible", win_is_visible as *const c_void),
    ];
    for (sel, imp) in methods { class_addMethod(cls, intern_sel(sel), imp, std::ptr::null()); }
    crate::window_order::register(cls);
    class_addMethod(cls, intern_sel("frame"), win_frame_stret as *const c_void, std::ptr::null());
    // Window frames here are their content rects: decorations are drawn by the compositor
    // outside the surface, so the frame/content conversions are the identity.
    class_addMethod(cls, intern_sel("contentRectForFrameRect:"), win_content_rect as *const c_void, std::ptr::null());
    class_addMethod(cls, intern_sel("frameRectForContentRect:"), win_frame_rect as *const c_void, std::ptr::null());
    class_addMethod(cls, intern_sel("contentLayoutRect"), win_clear_rect as *const c_void, std::ptr::null());
    class_addMethod(cls, intern_sel("performWindowDragWithEvent:"), win_drag as *const c_void, std::ptr::null());
    class_addMethod(cls, intern_sel("setMinSize:"), win_set_content_min_size as *const c_void, std::ptr::null());
    class_addMethod(cls, intern_sel("minSize"), win_content_min_size as *const c_void, std::ptr::null());
    class_addMethod(cls, intern_sel("setMaxSize:"), win_set_content_max_size as *const c_void, std::ptr::null());
    class_addMethod(cls, intern_sel("maxSize"), win_content_max_size as *const c_void, std::ptr::null());
    let meta = object_getClass(cls as *const c_void) as *mut ObjcClass;
    if !meta.is_null() {
        class_addMethod(meta, intern_sel("windowWithContentViewController:"), win_cls_with_content_vc as *const c_void, std::ptr::null());
        class_addMethod(meta, intern_sel("contentRectForFrameRect:styleMask:"), win_cls_rect_identity as *const c_void, std::ptr::null());
        class_addMethod(meta, intern_sel("frameRectForContentRect:styleMask:"), win_cls_rect_identity as *const c_void, std::ptr::null());
        class_addMethod(meta, intern_sel("setAllowsAutomaticWindowTabbing:"), win_set_allows_tabbing as *const c_void, std::ptr::null());
        class_addMethod(meta, intern_sel("allowsAutomaticWindowTabbing"), win_allows_tabbing as *const c_void, std::ptr::null());
        class_addMethod(meta, intern_sel("windowWithContentViewController:"), win_with_content_view_controller as *const c_void, std::ptr::null());
    }
    class_addMethod(cls, intern_sel("convertRectToBacking:"), win_rect_to_backing as *const c_void, std::ptr::null());
    class_addMethod(cls, intern_sel("convertRectFromBacking:"), win_rect_from_backing as *const c_void, std::ptr::null());
    class_addMethod(cls, intern_sel("convertPointFromScreen:"), win_convert_point_from_screen as *const c_void, std::ptr::null());
    class_addMethod(cls, intern_sel("convertPointToScreen:"), win_convert_point_to_screen as *const c_void, std::ptr::null());
    class_addMethod(cls, intern_sel("backingScaleFactor"), win_backing_scale as *const c_void, std::ptr::null());
    class_addMethod(cls, intern_sel("windowNumber"), win_number as *const c_void, std::ptr::null());
    class_addMethod(cls, intern_sel("screen"), win_screen as *const c_void, std::ptr::null());
    class_addMethod(cls, intern_sel("colorSpace"), win_color_space as *const c_void, std::ptr::null());
    class_addMethod(cls, intern_sel("setColorSpace:"), win_set_color_space as *const c_void, std::ptr::null());
    class_addMethod(cls, intern_sel("setIgnoresMouseEvents:"), win_set_ignores_mouse as *const c_void, std::ptr::null());
    class_addMethod(cls, intern_sel("ignoresMouseEvents"), win_ignores_mouse as *const c_void, std::ptr::null());
    class_addMethod(cls, intern_sel("initWithContentRect:styleMask:backing:defer:screen:"), win_init_rect as *const c_void, std::ptr::null());
    class_addMethod(cls, intern_sel("occlusionState"), win_occlusion_state as *const c_void, std::ptr::null());
    class_addMethod(cls, intern_sel("isKeyWindow"), win_is_key as *const c_void, std::ptr::null());
    class_addMethod(cls, intern_sel("isMainWindow"), win_is_main as *const c_void, std::ptr::null());
    class_addMethod(cls, intern_sel("isMiniaturized"), win_is_miniaturized as *const c_void, std::ptr::null());
    class_addMethod(cls, intern_sel("miniaturize:"), win_miniaturize as *const c_void, std::ptr::null());
    class_addMethod(cls, intern_sel("deminiaturize:"), win_deminiaturize as *const c_void, std::ptr::null());
    class_addMethod(cls, intern_sel("isOnActiveSpace"), win_true as *const c_void, std::ptr::null());
    class_addMethod(cls, intern_sel("setFrame:display:"), win_set_frame as *const c_void, std::ptr::null());
    class_addMethod(cls, intern_sel("setContentSize:"), win_set_content_size as *const c_void, std::ptr::null());
    class_addMethod(cls, intern_sel("setFrameOrigin:"), win_set_frame_origin as *const c_void, std::ptr::null());
    class_addMethod(cls, intern_sel("setInitialFirstResponder:"), win_set_initial_first_responder as *const c_void, std::ptr::null());
    class_addMethod(cls, intern_sel("initialFirstResponder"), win_initial_first_responder as *const c_void, std::ptr::null());
    class_addMethod(cls, intern_sel("registerForDraggedTypes:"), win_register_dragged_types as *const c_void, std::ptr::null());
    class_addMethod(cls, intern_sel("unregisterDraggedTypes"), win_unregister_dragged_types as *const c_void, std::ptr::null());
    class_addMethod(cls, intern_sel("setFrame:display:animate:"), win_set_frame as *const c_void, std::ptr::null());
    class_addMethod(cls, intern_sel("collectionBehavior"), win_collection_behavior as *const c_void, std::ptr::null());
    class_addMethod(cls, intern_sel("setCollectionBehavior:"), win_set_collection_behavior as *const c_void, std::ptr::null());
    class_addMethod(cls, intern_sel("toolbarStyle"), win_toolbar_style as *const c_void, std::ptr::null());
    class_addMethod(cls, intern_sel("setToolbarStyle:"), win_set_toolbar_style as *const c_void, std::ptr::null());
    class_addMethod(cls, intern_sel("titlebarSeparatorStyle"), win_titlebar_separator_style as *const c_void, std::ptr::null());
    class_addMethod(cls, intern_sel("setTitlebarSeparatorStyle:"), win_set_titlebar_separator_style as *const c_void, std::ptr::null());
    class_addMethod(cls, intern_sel("styleMask"), win_style_mask as *const c_void, std::ptr::null());
    class_addMethod(cls, intern_sel("setStyleMask:"), win_set_style_mask as *const c_void, std::ptr::null());
    class_addMethod(cls, intern_sel("setDelegate:"), win_set_delegate as *const c_void, std::ptr::null());
    class_addMethod(cls, intern_sel("delegate"), win_delegate as *const c_void, std::ptr::null());
    class_addMethod(cls, intern_sel("setTabbingMode:"), win_set_tabbing_mode as *const c_void, std::ptr::null());
    class_addMethod(cls, intern_sel("tabbingMode"), win_tabbing_mode as *const c_void, std::ptr::null());
    class_addMethod(cls, intern_sel("setRestorable:"), win_set_restorable as *const c_void, std::ptr::null());
    class_addMethod(cls, intern_sel("isRestorable"), win_is_restorable as *const c_void, std::ptr::null());
    class_addMethod(cls, intern_sel("disableSnapshotRestoration"), win_disable_snapshot_restoration as *const c_void, std::ptr::null());
    class_addMethod(cls, intern_sel("setReleasedWhenClosed:"), win_set_released_when_closed as *const c_void, std::ptr::null());
    class_addMethod(cls, intern_sel("isReleasedWhenClosed"), win_is_released_when_closed as *const c_void, std::ptr::null());
    class_addMethod(cls, intern_sel("setMovable:"), win_set_movable as *const c_void, std::ptr::null());
    class_addMethod(cls, intern_sel("isMovable"), win_is_movable as *const c_void, std::ptr::null());
    class_addMethod(cls, intern_sel("makeFirstResponder:"), win_make_first_responder as *const c_void, std::ptr::null());
    class_addMethod(cls, intern_sel("firstResponder"), win_first_responder as *const c_void, std::ptr::null());
    class_addMethod(cls, intern_sel("standardWindowButton:"), win_standard_window_button as *const c_void, std::ptr::null());
    class_addMethod(cls, intern_sel("setContentMinSize:"), win_set_content_min_size as *const c_void, std::ptr::null());
    class_addMethod(cls, intern_sel("contentMinSize"), win_content_min_size as *const c_void, std::ptr::null());
    class_addMethod(cls, intern_sel("setContentMaxSize:"), win_set_content_max_size as *const c_void, std::ptr::null());
    class_addMethod(cls, intern_sel("contentMaxSize"), win_content_max_size as *const c_void, std::ptr::null());
    class_addMethod(cls, intern_sel("isZoomed"), win_is_zoomed as *const c_void, std::ptr::null());
    class_addMethod(cls, intern_sel("setTitlebarAppearsTransparent:"), win_set_titlebar_transparent as *const c_void, std::ptr::null());
    class_addMethod(cls, intern_sel("titlebarAppearsTransparent"), win_titlebar_transparent as *const c_void, std::ptr::null());
    class_addMethod(cls, intern_sel("setTitleVisibility:"), win_set_title_visibility as *const c_void, std::ptr::null());
    class_addMethod(cls, intern_sel("titleVisibility"), win_title_visibility as *const c_void, std::ptr::null());
    class_addMethod(cls, intern_sel("setExcludedFromWindowsMenu:"), win_set_excluded_win_menu as *const c_void, std::ptr::null());
    class_addMethod(cls, intern_sel("isExcludedFromWindowsMenu"), win_excluded_win_menu as *const c_void, std::ptr::null());
    class_addMethod(cls, intern_sel("parentWindow"), win_parent_window as *const c_void, std::ptr::null());
    class_addMethod(cls, intern_sel("setLevel:"), win_set_level as *const c_void, std::ptr::null());
    class_addMethod(cls, intern_sel("level"), win_level as *const c_void, std::ptr::null());
    class_addMethod(
        cls,
        intern_sel("displayLinkWithTarget:selector:"),
        crate::extra_classes::create_display_link_for_target_selector as *const c_void,
        std::ptr::null(),
    );
    class_addMethod(cls, intern_sel("center"), win_center as *const c_void, std::ptr::null());
    objc_registerClassPair(cls);
    cls
}
