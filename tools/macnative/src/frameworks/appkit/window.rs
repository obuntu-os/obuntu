//! NSWindow, NSPanel, NSWindowController, NSViewController.
//!
//! Each window owns a frame view (NSThemeFrame / NSNextStepFrame) whose only
//! subview is the content view. The frame view's coordinates are the window's
//! base coordinates. Decorations are server-side (Hyprland), so the content
//! rect and the frame rect are the same size.
//!
//! Drawing goes into a CG bitmap (RGBA, premultiplied) at the backing scale;
//! `backend` presents it (Wayland wl_shm, or memory + PNG dumps off-screen).

use super::backend;
use super::event::{self, Ev};
use super::graphics;
use super::keys;
use super::support::*;
use super::view;
use crate::frameworks::corefoundation::cf;
use crate::frameworks::coregraphics::cg::{color as cgcolor, context as cg, path as cgpath};
use crate::frameworks::objc;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::Mutex;

static NEXT_NUM: AtomicI64 = AtomicI64::new(1);

pub struct WinState {
    pub frame: NSRect,
    pub frame_view: u64,
    pub content: u64,
    pub title: String,
    pub subtitle: String,
    pub style: u64,
    pub delegate: u64,
    pub visible: bool,
    pub key: bool,
    pub main: bool,
    pub level: i64,
    pub alpha: f64,
    pub opaque: bool,
    pub has_shadow: bool,
    pub background: u64,
    pub min: NSSize,
    pub max: NSSize,
    pub content_min: NSSize,
    pub content_max: NSSize,
    pub released_when_closed: bool,
    pub accepts_mouse_moved: bool,
    pub ignores_mouse: bool,
    pub number: i64,
    pub first: u64,
    pub initial_first: u64,
    pub scale: f64,
    pub px: Vec<u8>,
    pub cg: usize,
    pub pw: i32,
    pub ph: i32,
    pub surface: u64,
    pub collection: u64,
    pub toolbar: u64,
    pub appearance: u64,
    pub movable: bool,
    pub movable_by_bg: bool,
    pub titlebar_transparent: bool,
    pub title_visibility: i64,
    pub tabbing_mode: i64,
    pub tabbing_id: u64,
    pub parent: u64,
    pub children: Vec<u64>,
    pub sheet: u64,
    pub sheet_parent: u64,
    pub hides_on_deactivate: bool,
    pub can_hide: bool,
    pub zoomed: bool,
    pub mini: bool,
    pub fullscreen: bool,
    pub restorable: bool,
    pub autodisplay: bool,
    pub dirty: NSRect,
    pub needs_display: bool,
    pub drawn_once: bool,
    pub controller: u64,
    pub autosave: u64,
    pub represented_url: u64,
    pub represented_filename: u64,
    pub edited: bool,
    pub mouse_down_view: u64,
    pub mouse_inside: bool,
    pub default_button_cell: u64,
    pub animation_behavior: i64,
    pub sharing_type: i64,
    pub depth_limit: i64,
    pub color_space: u64,
    pub content_aspect: NSSize,
    pub resize_increments: NSSize,
    pub prevents_termination: bool,
    pub closed: bool,
    pub panel: bool,
    pub floating: bool,
    pub becomes_key_only_if_needed: bool,
    pub works_when_modal: bool,
    pub last_click: (f64, f64, f64, i64),
    pub tracking_inside: Vec<u64>,
    pub disable_flush: i64,
    pub identifier: u64,
    pub app_id: String,
    pub occlusion_visible: bool,
    pub layer_only_dirty: bool,
    pub in_live_resize: bool,
    pub layer_scratch: Vec<u8>,
}

impl Default for WinState {
    fn default() -> Self {
        Self {
            frame: zero_rect(),
            frame_view: 0,
            content: 0,
            title: String::new(),
            subtitle: String::new(),
            style: 0,
            delegate: 0,
            visible: false,
            key: false,
            main: false,
            level: 0,
            alpha: 1.0,
            opaque: true,
            has_shadow: true,
            background: 0,
            min: size(0.0, 0.0),
            max: size(f64::MAX, f64::MAX),
            content_min: size(0.0, 0.0),
            content_max: size(f64::MAX, f64::MAX),
            released_when_closed: true,
            accepts_mouse_moved: false,
            ignores_mouse: false,
            number: 0,
            first: 0,
            initial_first: 0,
            scale: 1.0,
            px: Vec::new(),
            cg: 0,
            pw: 0,
            ph: 0,
            surface: 0,
            collection: 0,
            toolbar: 0,
            appearance: 0,
            movable: true,
            movable_by_bg: false,
            titlebar_transparent: false,
            title_visibility: 0,
            tabbing_mode: 0,
            tabbing_id: 0,
            parent: 0,
            children: Vec::new(),
            sheet: 0,
            sheet_parent: 0,
            hides_on_deactivate: false,
            can_hide: true,
            zoomed: false,
            mini: false,
            fullscreen: false,
            restorable: true,
            autodisplay: true,
            dirty: zero_rect(),
            needs_display: true,
            drawn_once: false,
            controller: 0,
            autosave: 0,
            represented_url: 0,
            represented_filename: 0,
            edited: false,
            mouse_down_view: 0,
            mouse_inside: false,
            default_button_cell: 0,
            animation_behavior: 0,
            sharing_type: 1,
            depth_limit: 0,
            color_space: 0,
            content_aspect: size(0.0, 0.0),
            resize_increments: size(1.0, 1.0),
            prevents_termination: false,
            closed: false,
            panel: false,
            floating: false,
            becomes_key_only_if_needed: false,
            works_when_modal: false,
            last_click: (0.0, 0.0, 0.0, 0),
            tracking_inside: Vec::new(),
            disable_flush: 0,
            identifier: 0,
            app_id: String::new(),
            occlusion_visible: false,
            layer_only_dirty: false,
            in_live_resize: false,
            layer_scratch: Vec::new(),
        }
    }
}

pub fn ws(win: u64) -> Option<&'static mut WinState> {
    st_of::<WinState>(win, "NSWindow")
}

/// All windows in creation order (the app's window list).
static ALL: Mutex<Vec<u64>> = Mutex::new(Vec::new());
/// Front-to-back order of visible windows.
static ORDER: Mutex<Vec<u64>> = Mutex::new(Vec::new());

pub fn all() -> Vec<u64> {
    ALL.lock().unwrap_or_else(|e| e.into_inner()).clone()
}
pub fn ordered() -> Vec<u64> {
    let mut o = ORDER.lock().unwrap_or_else(|e| e.into_inner()).clone();
    for w in all() {
        if !o.contains(&w) {
            o.push(w);
        }
    }
    o
}
fn to_front(win: u64) {
    let mut o = ORDER.lock().unwrap_or_else(|e| e.into_inner());
    o.retain(|w| *w != win);
    o.insert(0, win);
}
fn remove_order(win: u64) {
    ORDER.lock().unwrap_or_else(|e| e.into_inner()).retain(|w| *w != win);
}

pub fn by_number(n: i64) -> u64 {
    if n <= 0 {
        return 0;
    }
    all().into_iter().find(|w| ws(*w).map(|s| s.number == n).unwrap_or(false)).unwrap_or(0)
}
pub fn number_of(win: u64) -> i64 {
    ws(win).map(|w| w.number).unwrap_or(0)
}
pub fn frame_of(win: u64) -> NSRect {
    ws(win).map(|w| w.frame).unwrap_or_else(zero_rect)
}
pub fn content_of(win: u64) -> u64 {
    ws(win).map(|w| w.content).unwrap_or(0)
}
pub fn frame_view_of(win: u64) -> u64 {
    ws(win).map(|w| w.frame_view).unwrap_or(0)
}
pub fn scale_of(win: u64) -> f64 {
    ws(win).map(|w| w.scale).unwrap_or(1.0)
}
pub fn key_window() -> u64 {
    all().into_iter().find(|w| ws(*w).map(|s| s.key).unwrap_or(false)).unwrap_or(0)
}
pub fn main_window() -> u64 {
    all().into_iter().find(|w| ws(*w).map(|s| s.main).unwrap_or(false)).unwrap_or(0)
}
pub fn first_responder(win: u64) -> u64 {
    ws(win).map(|w| w.first).unwrap_or(0)
}
pub fn surface_of(win: u64) -> u64 {
    ws(win).map(|w| w.surface).unwrap_or(0)
}
pub fn by_surface(id: u64) -> u64 {
    if id == 0 {
        return 0;
    }
    all().into_iter().find(|w| ws(*w).map(|s| s.surface == id).unwrap_or(false)).unwrap_or(0)
}

/// Pixel (RGBA, premultiplied) of the backing store; y = 0 is the top row.
pub fn backing_pixel(win: u64, x: i32, y: i32) -> [u8; 4] {
    let Some(w) = ws(win) else { return [0; 4] };
    if x < 0 || y < 0 || x >= w.pw || y >= w.ph {
        return [0; 4];
    }
    let i = (y as usize * w.pw as usize + x as usize) * 4;
    if i + 4 > w.px.len() {
        return [0; 4];
    }
    [w.px[i], w.px[i + 1], w.px[i + 2], w.px[i + 3]]
}
pub fn backing_size(win: u64) -> (i32, i32) {
    ws(win).map(|w| (w.pw, w.ph)).unwrap_or((0, 0))
}
pub fn backing_pixels(win: u64) -> Option<(Vec<u8>, i32, i32)> {
    ws(win).map(|w| (w.px.clone(), w.pw, w.ph))
}
pub fn backing_context(win: u64) -> cf::CFTypeRef {
    ensure_backing(win);
    ws(win).map(|w| w.cg as cf::CFTypeRef).unwrap_or(std::ptr::null())
}

fn ensure_backing(win: u64) -> bool {
    ensure_backing_inner(win, true)
}

fn ensure_backing_inner(win: u64, preserve_old: bool) -> bool {
    let Some(w) = ws(win) else { return false };
    let scale = w.scale.max(1.0);
    let pw = (w.frame.size.width * scale).round().max(1.0) as i32;
    let ph = (w.frame.size.height * scale).round().max(1.0) as i32;
    if w.pw == pw && w.ph == ph && w.cg != 0 {
        return false;
    }
    if w.cg != 0 {
        cf::release(w.cg as cf::CFTypeRef);
        w.cg = 0;
    }
    let need = pw as usize * ph as usize * 4;
    // Over-allocate medium/large window backing stores to a 2 MiB boundary so live
    // drag-resizing reuses the existing allocation in-place with zero heap churn.
    let target_cap = if need > 256 * 1024 { (need + 0x1f_ffff) & !0x1f_ffff } else { need.max(4096) };
    if preserve_old && !w.px.is_empty() && w.pw > 0 && w.ph > 0 {
        let old = std::mem::take(&mut w.px);
        let (ow, oh) = (w.pw, w.ph);
        let mut next = Vec::with_capacity(target_cap);
        next.resize(need, 0);
        for y in 0..oh.min(ph) as usize {
            let n = ow.min(pw) as usize * 4;
            let so = y * ow as usize * 4;
            let d = y * pw as usize * 4;
            if so + n <= old.len() {
                next[d..d + n].copy_from_slice(&old[so..so + n]);
            }
        }
        w.px = next;
    } else {
        if w.px.capacity() < target_cap {
            let cur_len = w.px.len();
            w.px.reserve(target_cap - cur_len);
        }
        w.px.resize(need, 0);
    }
    w.pw = pw;
    w.ph = ph;
    let cs = unsafe { cgcolor::CGColorSpaceCreateDeviceRGB() };
    let ctx = unsafe { cg::CGBitmapContextCreate(w.px.as_mut_ptr(), pw as usize, ph as usize, 8, pw as usize * 4, cs, 1) };
    cf::release(cs);
    if !ctx.is_null() {
        unsafe { cg::CGContextScaleCTM(ctx, scale, scale) };
    }
    w.cg = ctx as usize;
    w.dirty = rect(0.0, 0.0, w.frame.size.width, w.frame.size.height);
    w.needs_display = true;
    true
}

// ---------------------------------------------------------------------------
// Display cycle

/// Add a dirty rect (window coordinates) and schedule a display pass.
pub fn add_dirty(win: u64, r: NSRect) {
    let Some(w) = ws(win) else { return };
    w.dirty = view::union(w.dirty, r);
    w.needs_display = true;
    w.layer_only_dirty = false;
    super::app::schedule_display();
}

pub fn on_frame_ready(win: u64) {
    let Some(w) = ws(win) else { return };
    if w.visible {
        if w.dirty.size.width <= 0.0 || w.dirty.size.height <= 0.0 {
            w.dirty = rect(0.0, 0.0, w.frame.size.width, w.frame.size.height);
            w.layer_only_dirty = true;
        }
        w.needs_display = true;
        super::app::schedule_display();
    }
}

pub fn invalidate_view(v: u64) {
    let w = view::window_of(v);
    if w != 0 {
        add_dirty(w, view::window_rect(v));
    }
}

pub fn view_resized(v: u64) {
    let w = view::window_of(v);
    if w != 0 && frame_view_of(w) == v {
        let _ = w;
    }
}

pub fn view_removed(win: u64, v: u64) {
    let Some(w) = ws(win) else { return };
    let inside = |x: u64| {
        let mut c = x;
        for _ in 0..256 {
            if c == 0 {
                return false;
            }
            if c == v {
                return true;
            }
            c = view::superview(c);
        }
        false
    };
    if w.first != 0 && inside(w.first) {
        w.first = win;
    }
    if w.mouse_down_view != 0 && inside(w.mouse_down_view) {
        w.mouse_down_view = 0;
    }
}

pub fn view_removed_everywhere(v: u64) {
    for win in all() {
        if let Some(w) = ws(win) {
            if w.first == v {
                w.first = win;
            }
            if w.mouse_down_view == v {
                w.mouse_down_view = 0;
            }
            if w.initial_first == v {
                w.initial_first = 0;
            }
        }
    }
}

pub fn invalidate_all_visible() {
    for win in all() {
        let Some(w) = ws(win) else { continue };
        if !w.visible {
            continue;
        }
        let r = rect(0.0, 0.0, w.frame.size.width, w.frame.size.height);
        let was_clean = !w.needs_display;
        w.dirty = view::union(w.dirty, r);
        w.needs_display = true;
        if was_clean {
            w.layer_only_dirty = true;
        }
        super::app::schedule_display();
    }
}

/// Run the display pass for every window that needs one (called before the run loop waits).
pub fn display_pending() {
    crate::frameworks::quartzcore::anim::flush_implicit_commit_handlers();
    for win in all() {
        let need = ws(win).map(|w| w.visible && w.needs_display && w.autodisplay).unwrap_or(false);
        if need {
            unsafe { objc::msg_send(win, "displayIfNeeded", &[]) };
        }
    }
}

pub fn display_now(win: u64) {
    let (drawn_once, surface, layer_only, need_resize) = match ws(win) {
        Some(w) => {
            let scale = w.scale.max(1.0);
            let pw = (w.frame.size.width * scale).round().max(1.0) as i32;
            let ph = (w.frame.size.height * scale).round().max(1.0) as i32;
            (w.drawn_once, w.surface, w.layer_only_dirty, w.pw != pw || w.ph != ph || w.cg == 0)
        }
        None => return,
    };
    // Lock normal repaints to the Wayland compositor's VSync (`wl_surface::frame`),
    // while committing coalesced window resizes immediately so Hyprland receives the
    // matching buffer for `ack_configure` without waiting for a stale frame_done.
    if drawn_once && !need_resize && surface != 0 && backend::defer_if_busy(surface) {
        return;
    }
    let t0 = std::time::Instant::now();
    if !layer_only {
        sync_window_toolbar(win);
    }
    let fv = frame_view_of(win);
    if fv != 0 && !layer_only {
        view::layout_tree(fv);
    }
    let laid_out = t0.elapsed();
    let resized_backing = ensure_backing_inner(win, false);
    let (ctx, dirty, bg, opaque, fsize) = {
        let Some(w) = ws(win) else { return };
        let full = rect(0.0, 0.0, w.frame.size.width, w.frame.size.height);
        let d = view::intersect(if w.dirty.size.width > 0.0 { w.dirty } else { full }, full);
        let d = if !w.drawn_once || resized_backing { full } else { d };
        (w.cg as cf::CFTypeRef, d, w.background, w.opaque, w.frame.size)
    };
    if ctx.is_null() {
        return;
    }
    let mut pixel_damage: Option<(i32, i32, i32, i32)> = None;
    let mut skip_present = false;
    let mut views = None;
    if dirty.size.width > 0.0 && dirty.size.height > 0.0 {
        let fast_res = if (layer_only || resized_backing) && drawn_once {
            composite_layers_fast_direct(win, fv, fsize, resized_backing)
        } else {
            FastLayerResult::NotApplicable
        };
        match fast_res {
            FastLayerResult::Unchanged if !resized_backing => {
                skip_present = true;
            }
            FastLayerResult::Unchanged => {}
            FastLayerResult::Updated([dx, dy, dw, dh]) => {
                pixel_damage = Some((dx as i32, dy as i32, dw as i32, dh as i32));
            }
            FastLayerResult::NotApplicable => {
                crate::frameworks::quartzcore::invalidate_composite_cache(win);
                let bgc = if bg != 0 { bg } else { super::graphics::window_background_color() };
                let [r, g, b, a] = graphics::rgba_of(bgc);
                let eff_a = if opaque { 1.0 } else { a };
                unsafe {
                    cg::CGContextSaveGState(ctx);
                    cg::CGContextClipToRect(ctx, dirty);
                    if eff_a < 0.999 {
                        cg::CGContextClearRect(ctx, dirty);
                    }
                }
                if eff_a > 0.0 {
                    unsafe {
                        cg::CGContextSetRGBFillColor(ctx, r, g, b, eff_a);
                        cg::CGContextFillRect(ctx, dirty);
                    }
                }
                if fv != 0 {
                    view::draw_tree(fv, ctx, dirty, view::Aff::ID);
                }
                unsafe { cg::CGContextRestoreGState(ctx) };
                views = Some(t0.elapsed());
                composite_layers(win, fv, fsize);
            }
        }
    }
    let composed = t0.elapsed();
    let first = !ws(win).map(|w| w.drawn_once).unwrap_or(true);
    if let Some(w) = ws(win) {
        w.dirty = zero_rect();
        w.needs_display = false;
        w.layer_only_dirty = false;
        w.drawn_once = true;
    }
    if !skip_present || first {
        present_with_damage(win, dirty, pixel_damage, first);
    }
    if first && debug() && fv != 0 {
        fn dump_v(v: u64, depth: usize) {
            if depth > 12 { return; }
            let f = view::frame(v);
            let h = view::get(v).map(|s| s.hidden).unwrap_or(false);
            let cls = class_name(v);
            let indent = "  ".repeat(depth);
            eprintln!("obuntu-mac: [ui] {indent}{cls} frame=({:.0},{:.0},{:.0},{:.0}) hidden={h}", f.origin.x, f.origin.y, f.size.width, f.size.height);
            for s in view::subviews(v) {
                dump_v(s, depth + 1);
            }
        }
        let title = ws(win).map(|w| w.title.clone()).unwrap_or_default();
        eprintln!("obuntu-mac: [ui] === Window {win:#x} title={title:?} ===");
        dump_v(fv, 0);
    }
    let all = t0.elapsed();
    crate::telemetry::note_appkit_draw(all.as_micros() as u64, || {
        let v = views.unwrap_or(laid_out);
        let ms = |d: std::time::Duration| d.as_secs_f64() * 1000.0;
        format!(
            "layout {:.0} views {:.0} layers {:.0} present {:.0}",
            ms(laid_out), ms(v - laid_out), ms(composed - v), ms(all - composed)
        )
    });
}

fn collect_root_layers(fv: u64) -> Vec<(u64, u64, NSRect)> {
    let mut list = Vec::new();
    view::layer_views(fv, &mut list);
    if list.is_empty() {
        return list;
    }
    let layer_ids: Vec<u64> = list.iter().map(|(_, l, _)| *l).collect();
    list.into_iter()
        .filter(|(_, l, _)| {
            let mut cur = crate::frameworks::quartzcore::superlayer_of(*l);
            for _ in 0..64 {
                if cur == 0 {
                    return true;
                }
                if layer_ids.contains(&cur) {
                    return false;
                }
                cur = crate::frameworks::quartzcore::superlayer_of(cur);
            }
            true
        })
        .collect()
}

enum FastLayerResult {
    NotApplicable,
    Unchanged,
    Updated([u32; 4]),
}

/// Fast path for hosted/GPU layer updates: when a single full-window root layer
/// covers the backing store, composite incrementally directly into `w.px` in place
/// (touching ONLY the changed dirty rectangle, or skipping completely if unchanged).
fn composite_layers_fast_direct(win: u64, fv: u64, fsize: NSSize, force_full: bool) -> FastLayerResult {
    if fv == 0 {
        return FastLayerResult::NotApplicable;
    }
    let roots = collect_root_layers(fv);
    let renderable: Vec<(u64, NSRect)> = roots
        .into_iter()
        .filter(|(_, l, _)| crate::frameworks::quartzcore::has_renderable_content(*l))
        .map(|(_, l, r)| (l, r))
        .collect();
    if renderable.len() != 1 {
        return FastLayerResult::NotApplicable;
    }
    let (layer, r) = renderable[0];
    let scale = scale_of(win);
    let pw = (r.size.width * scale).round().max(1.0) as i32;
    let ph = (r.size.height * scale).round().max(1.0) as i32;
    crate::frameworks::quartzcore::set_hosted_sizes_for_roots(&[layer], pw as u32, ph as u32);
    let x0 = (r.origin.x * scale).round() as i32;
    let y0 = ((fsize.height - r.origin.y - r.size.height) * scale).round() as i32;
    let Some(w) = ws(win) else { return FastLayerResult::NotApplicable };
    if x0 != 0 || y0 != 0 || pw != w.pw || ph != w.ph {
        return FastLayerResult::NotApplicable;
    }
    let stride = (pw as usize) * 4;
    match crate::frameworks::quartzcore::composite_incremental_scaled(
        win,
        layer,
        pw as u32,
        ph as u32,
        scale,
        None,
        &mut w.px,
        stride,
        force_full,
    ) {
        crate::frameworks::quartzcore::CompositeOutcome::Unchanged => FastLayerResult::Unchanged,
        crate::frameworks::quartzcore::CompositeOutcome::Updated(d) => FastLayerResult::Updated(d),
    }
}

/// CALayer trees hosted by layer-backed views are composited over the CPU drawing.
fn composite_layers(win: u64, fv: u64, fsize: NSSize) {
    if fv == 0 {
        return;
    }
    let roots = collect_root_layers(fv);
    if roots.is_empty() {
        return;
    }
    {
        let sc = scale_of(win).max(1.0);
        for &(_, l, r) in &roots {
            let pw = (r.size.width * sc).round().max(1.0) as u32;
            let ph = (r.size.height * sc).round().max(1.0) as u32;
            crate::frameworks::quartzcore::set_hosted_sizes_for_roots(&[l], pw, ph);
        }
    }
    let scale = scale_of(win);
    for (_v, layer, r) in roots {
        if !crate::frameworks::quartzcore::has_renderable_content(layer) {
            continue;
        }
        let pw = (r.size.width * scale).round().max(1.0) as u32;
        let ph = (r.size.height * scale).round().max(1.0) as u32;
        let x0 = (r.origin.x * scale).round() as i32;
        let y0 = ((fsize.height - r.origin.y - r.size.height) * scale).round() as i32;
        let need = (pw as usize) * (ph as usize) * 4;
        let Some(w) = ws(win) else { return };
        let target_cap = if need > 256 * 1024 { (need + 0x1f_ffff) & !0x1f_ffff } else { need.max(4096) };
        if w.layer_scratch.capacity() < target_cap {
            let cur_len = w.layer_scratch.len();
            w.layer_scratch.reserve(target_cap - cur_len);
        }
        if w.layer_scratch.len() < need {
            w.layer_scratch.resize(need, 0);
        }
        let target = crate::frameworks::quartzcore::RenderTarget {
            width: pw,
            height: ph,
            scale,
            stride: pw * 4,
            pixels: w.layer_scratch.as_mut_ptr(),
            vk_image: 0,
            vk_old_layout: 0,
        };
        let _ = crate::frameworks::quartzcore::render_to(layer, &target);
        let scratch_ptr = w.layer_scratch.as_ptr();
        let scratch_slice = unsafe { std::slice::from_raw_parts(scratch_ptr, need) };
        blend_into(&mut w.px, w.pw, w.ph, scratch_slice, pw as i32, ph as i32, x0, y0);
    }
}

/// Write to the log what each part of a window draws, to find what is missing or in the
/// way: sizes, positions and how much of it is covered and lit. Never the picture itself.
pub fn log_layers(win: u64) {
    let (fv, scale) = (frame_view_of(win), scale_of(win).max(1.0));
    let Some(w) = ws(win) else { return };
    let share = |px: &[u8]| {
        let (mut covered, mut lit) = (0usize, 0usize);
        for p in px.chunks_exact(4) {
            covered += usize::from(p[3] > 8);
            lit += usize::from(p[0].max(p[1]).max(p[2]) > 40);
        }
        let n = (px.len() / 4).max(1);
        format!("covered {}% lit {}%", covered * 100 / n, lit * 100 / n)
    };
    eprintln!("obuntu-mac: [layers] window {} {}x{} visible={} on screen: {}", w.number, w.pw, w.ph, w.visible, share(&w.px));
    for (view, layer, r) in collect_root_layers(fv) {
        let (pw, ph) = ((r.size.width * scale).round().max(1.0) as u32, (r.size.height * scale).round().max(1.0) as u32);
        let mut px = vec![0u8; pw as usize * ph as usize * 4];
        let target = crate::frameworks::quartzcore::RenderTarget {
            width: pw, height: ph, scale, stride: pw * 4, pixels: px.as_mut_ptr(), vk_image: 0, vk_old_layout: 0,
        };
        let _ = crate::frameworks::quartzcore::render_to(layer, &target);
        eprintln!(
            "obuntu-mac: [layers]   {} at {:.0},{:.0} {pw}x{ph}: {}",
            class_name(view), r.origin.x, r.origin.y, share(&px)
        );
        crate::frameworks::quartzcore::log_tree(layer, 2);
    }
}

pub fn blend_into(dst: &mut [u8], dw: i32, dh: i32, src: &[u8], sw: i32, sh: i32, x0: i32, y0: i32) {
    let dx0 = x0.max(0);
    let dy0 = y0.max(0);
    let dx1 = (x0 + sw).min(dw);
    let dy1 = (y0 + sh).min(dh);
    if dx1 <= dx0 || dy1 <= dy0 {
        return;
    }
    let sx0 = (dx0 - x0) as usize;
    let sy0 = (dy0 - y0) as usize;
    let cw = (dx1 - dx0) as usize;
    let ch = (dy1 - dy0) as usize;
    let dw_u = dw as usize;
    let sw_u = sw as usize;
    let src_base = src.as_ptr();
    let dst_base = dst.as_mut_ptr();
    let src_len = src.len();
    let dst_len = dst.len();
    for ry in 0..ch {
        let so = ((sy0 + ry) * sw_u + sx0) * 4;
        let do_ = ((dy0 as usize + ry) * dw_u + dx0 as usize) * 4;
        if so + cw * 4 > src_len || do_ + cw * 4 > dst_len {
            continue;
        }
        unsafe {
            let sp = src_base.add(so);
            let dp = dst_base.add(do_);
            let mut x = 0usize;
            while x < cw {
                if x + 2 <= cw {
                    let pair = (sp.add(x * 4) as *const u64).read_unaligned();
                    let alphas = pair & 0xff00_0000_ff00_0000;
                    if alphas == 0xff00_0000_ff00_0000 {
                        (dp.add(x * 4) as *mut u64).write_unaligned(pair);
                        x += 2;
                        continue;
                    } else if alphas == 0 {
                        x += 2;
                        continue;
                    }
                }
                let o = x * 4;
                let a = *sp.add(o + 3) as u32;
                if a == 255 {
                    (dp.add(o) as *mut u32).write_unaligned((sp.add(o) as *const u32).read_unaligned());
                } else if a != 0 {
                    let inv = 255 - a;
                    *dp.add(o) = ((*sp.add(o) as u32) + ((*dp.add(o) as u32) * inv + 127) / 255).min(255) as u8;
                    *dp.add(o + 1) = ((*sp.add(o + 1) as u32) + ((*dp.add(o + 1) as u32) * inv + 127) / 255).min(255) as u8;
                    *dp.add(o + 2) = ((*sp.add(o + 2) as u32) + ((*dp.add(o + 2) as u32) * inv + 127) / 255).min(255) as u8;
                    *dp.add(o + 3) = ((*sp.add(o + 3) as u32) + ((*dp.add(o + 3) as u32) * inv + 127) / 255).min(255) as u8;
                }
                x += 1;
            }
        }
    }
}

fn has_visual_effect_view(v: u64, depth: usize) -> bool {
    if v == 0 || depth > 32 {
        return false;
    }
    if class_name(v) == "NSVisualEffectView" {
        return true;
    }
    for sub in view::subviews(v) {
        if has_visual_effect_view(sub, depth + 1) {
            return true;
        }
    }
    false
}

/// Flatten translucent pixels (e.g. macOS NSVisualEffectView / vibrancy sidebar tint)
/// over an opaque window background inside `[dx, dy, dw, dh]` so raw desktop wallpaper
/// never bleeds through opaque or vibrancy-backed windows on Wayland.
fn flatten_opaque_rect(px: &mut [u8], pw: i32, ph: i32, damage: (i32, i32, i32, i32), bg_rgba: [f64; 4]) {
    let x0 = damage.0.clamp(0, pw) as usize;
    let y0 = damage.1.clamp(0, ph) as usize;
    let x1 = damage.0.saturating_add(damage.2).clamp(0, pw) as usize;
    let y1 = damage.1.saturating_add(damage.3).clamp(0, ph) as usize;
    if x1 <= x0 || y1 <= y0 {
        return;
    }
    let br = (bg_rgba[0] * 255.0).round().clamp(0.0, 255.0) as u32;
    let bg = (bg_rgba[1] * 255.0).round().clamp(0.0, 255.0) as u32;
    let bb = (bg_rgba[2] * 255.0).round().clamp(0.0, 255.0) as u32;
    let stride = (pw as usize) * 4;
    for y in y0..y1 {
        let row = y * stride;
        for x in x0..x1 {
            let o = row + x * 4;
            if o + 4 > px.len() {
                break;
            }
            let a = px[o + 3] as u32;
            if a == 255 {
                continue;
            }
            let inv = 255 - a;
            // Source pixels in w.px are premultiplied RGBA; composite over opaque bg.
            px[o] = (px[o] as u32 + (br * inv + 127) / 255).min(255) as u8;
            px[o + 1] = (px[o + 1] as u32 + (bg * inv + 127) / 255).min(255) as u8;
            px[o + 2] = (px[o + 2] as u32 + (bb * inv + 127) / 255).min(255) as u8;
            px[o + 3] = 255;
        }
    }
}

fn present_with_damage(win: u64, dirty: NSRect, pixel_damage: Option<(i32, i32, i32, i32)>, first: bool) {
    let fv = frame_view_of(win);
    let has_vev = has_visual_effect_view(fv, 0);
    let Some(w) = ws(win) else { return };
    if !w.visible {
        return;
    }
    if w.surface == 0 {
        return;
    }
    let s = w.scale;
    let damage = pixel_damage.unwrap_or_else(|| {
        (
            (dirty.origin.x * s).floor() as i32,
            ((w.frame.size.height - dirty.origin.y - dirty.size.height) * s).floor() as i32,
            (dirty.size.width * s).ceil() as i32 + 1,
            (dirty.size.height * s).ceil() as i32 + 1,
        )
    });
    if w.opaque || has_vev {
        let raw_bg = if w.background != 0 { graphics::rgba_of(w.background) } else { [0.0; 4] };
        let bg_rgba = if raw_bg[3] > 0.05 {
            raw_bg
        } else {
            graphics::rgba_of(super::graphics::window_background_color())
        };
        let (pw, ph) = (w.pw, w.ph);
        flatten_opaque_rect(&mut w.px, pw, ph, damage, bg_rgba);
    }
    backend::present(w.surface, &w.px, w.pw, w.ph, s, damage, first);
}

// ---------------------------------------------------------------------------
// Showing, hiding, key/main

fn surface_info(win: u64) -> backend::SurfaceInfo {
    let w = ws(win).expect("window");
    let floating = w.floating || w.level >= 3; // NSFloatingWindowLevel = 3 (e.g. Spotify Mini Player / NSPanel)
    let explicit_parent = if w.parent != 0 { surface_of(w.parent) } else { 0 };
    // For floating panels / Mini Player without an explicit parentWindow, attach to the
    // app's main visible normal-level window so Wayland compositors (Hyprland) float it
    // cleanly at its requested size instead of tiling it across the workspace.
    let parent_surface = if explicit_parent != 0 {
        explicit_parent
    } else if floating {
        ordered()
            .into_iter()
            .find(|&other| {
                other != win
                    && ws(other)
                        .map(|o| o.visible && o.surface != 0 && o.level < 3 && !o.floating)
                        .unwrap_or(false)
            })
            .map(surface_of)
            .unwrap_or(0)
    } else {
        0
    };
    let app_id_base = if w.app_id.is_empty() { bundle_id() } else { w.app_id.clone() };
    let app_id = if floating { format!("{app_id_base}.floating") } else { app_id_base };
    backend::SurfaceInfo {
        title: w.title.clone(),
        app_id,
        width: w.frame.size.width.round().max(1.0) as i32,
        height: w.frame.size.height.round().max(1.0) as i32,
        min: (w.content_min.width.max(w.min.width).round() as i32, w.content_min.height.max(w.min.height).round() as i32),
        max: (clamp_max(w.content_max.width.min(w.max.width)), clamp_max(w.content_max.height.min(w.max.height))),
        resizable: w.style & 8 != 0,
        // Request Wayland server-side decorations for every normal titled/closable/resizable
        // top-level window so Hyprland wraps it identically to native Linux apps; keep pure
        // borderless overlays (style == 0) undecorated.
        decorated: w.style & (1 | 2 | 4 | 8) != 0,
        // Only true popups (menus/tooltips with an explicit parent) should use xdg_popup;
        // floating panels / Mini Player must be xdg_toplevel so clicking elsewhere doesn't dismiss them.
        popup: w.style & 1 == 0 && w.parent != 0 && !floating,
        parent_surface,
        x: w.frame.origin.x,
        y: w.frame.origin.y,
        fullscreen: w.fullscreen,
        maximized: w.zoomed,
        number: w.number,
    }
}
fn clamp_max(v: f64) -> i32 {
    if v >= 100000.0 || !v.is_finite() { 0 } else { v.round() as i32 }
}

pub fn order_front(win: u64, make_key: bool) {
    let was_visible = ws(win).map(|w| w.visible).unwrap_or(false);
    if ws(win).is_none() {
        return;
    }
    if !was_visible {
        if let Some(w) = ws(win) {
            w.visible = true;
            w.closed = false;
            let mut all = ALL.lock().unwrap_or_else(|e| e.into_inner());
            if !all.contains(&win) {
                all.push(win); // shown again after it was closed
            }
            w.needs_display = true;
            w.drawn_once = false;
            w.occlusion_visible = true;
        }
        if surface_of(win) == 0 {
            let info = surface_info(win);
            let id = backend::create(win, &info);
            if let Some(w) = ws(win) {
                w.surface = id;
                if let Some(sc) = backend::surface_scale(id) {
                    w.scale = sc;
                }
            }
        }
        to_front(win);
        let fr = frame_of(win);
        add_dirty(win, rect(0.0, 0.0, fr.size.width, fr.size.height));
        post_notification("NSWindowDidChangeOcclusionStateNotification", win);
        let d = ws(win).map(|w| w.delegate).unwrap_or(0);
        if d != 0 && responds(d, "windowDidChangeOcclusionState:") {
            let n = make_note("NSWindowDidChangeOcclusionStateNotification", win);
            unsafe { objc::msg_send(d, "windowDidChangeOcclusionState:", &[n]) };
        }
        let fv = frame_view_of(win);
        if fv != 0 {
            view::set_window(fv, win);
        }
    } else {
        to_front(win);
    }
    let can_key = unsafe { objc::msg_send(win, "canBecomeKeyWindow", &[]) } != 0;
    if make_key && can_key {
        unsafe { objc::msg_send(win, "makeKeyWindow", &[]) };
        if unsafe { objc::msg_send(win, "canBecomeMainWindow", &[]) } != 0 {
            unsafe { objc::msg_send(win, "makeMainWindow", &[]) };
        }
    }
    if !was_visible {
        // The first frame is drawn right away so the compositor maps the window.
        unsafe { objc::msg_send(win, "displayIfNeeded", &[]) };
    }
}

pub fn order_out(win: u64) {
    let was = ws(win).map(|w| w.visible).unwrap_or(false);
    if !was {
        return;
    }
    let (key, main) = ws(win).map(|w| (w.key, w.main)).unwrap_or((false, false));
    if let Some(w) = ws(win) {
        w.visible = false;
        w.occlusion_visible = false;
    }
    remove_order(win);
    let sid = surface_of(win);
    if sid != 0 {
        backend::destroy(sid);
        if let Some(w) = ws(win) {
            w.surface = 0;
        }
    }
    if key {
        unsafe { objc::msg_send(win, "resignKeyWindow", &[]) };
    }
    if main {
        unsafe { objc::msg_send(win, "resignMainWindow", &[]) };
    }
    post_notification("NSWindowDidChangeOcclusionStateNotification", win);
    // Pass key status to the next visible window.
    if key {
        if let Some(next) = ordered().into_iter().find(|w| *w != win && ws(*w).map(|s| s.visible).unwrap_or(false)) {
            if unsafe { objc::msg_send(next, "canBecomeKeyWindow", &[]) } != 0 {
                unsafe { objc::msg_send(next, "makeKeyWindow", &[]) };
            }
        }
    }
}

fn become_key(win: u64) {
    let old = key_window();
    if old == win {
        return;
    }
    if old != 0 {
        unsafe { objc::msg_send(old, "resignKeyWindow", &[]) };
    }
    if let Some(w) = ws(win) {
        w.key = true;
    }
    let first = first_responder(win);
    if first == 0 {
        let init = ws(win).map(|w| w.initial_first).unwrap_or(0);
        if init != 0 {
            unsafe { objc::msg_send(win, "makeFirstResponder:", &[init]) };
        } else if let Some(w) = ws(win) {
            w.first = win;
        }
    }
    unsafe { objc::msg_send(win, "becomeKeyWindow", &[]) };
    let d = ws(win).map(|w| w.delegate).unwrap_or(0);
    notify(d, "windowDidBecomeKey:", "NSWindowDidBecomeKeyNotification", win);
    super::app::window_became_key(win);
    add_dirty(win, rect(0.0, 0.0, frame_of(win).size.width, frame_of(win).size.height));
    backend::activate(surface_of(win));
}

pub fn set_frame(win: u64, r: NSRect, display: bool, from_compositor: bool) {
    let (old, fv, content) = match ws(win) {
        Some(w) => (w.frame, w.frame_view, w.content),
        None => return,
    };
    let r = if from_compositor {
        rect(r.origin.x, r.origin.y, r.size.width.max(1.0), r.size.height.max(1.0))
    } else {
        constrain(win, r)
    };
    let moved = old.origin.x != r.origin.x || old.origin.y != r.origin.y;
    let resized = old.size.width != r.size.width || old.size.height != r.size.height;
    if let Some(w) = ws(win) {
        w.frame = r;
    }
    if resized {
        if fv != 0 {
            unsafe { send_r(fv, "setFrame:", rect(0.0, 0.0, r.size.width, r.size.height)) };
            sync_window_toolbar(win);
            if content != 0 && view::superview(content) == fv {
                let cr = content_rect_in_frame(win);
                if !rect_eq(view::frame(content), cr) {
                    unsafe { send_r(content, "setFrame:", cr) };
                }
            }
        }
        if let Some(w) = ws(win) {
            let sc = w.scale.max(1.0);
            let pw = (r.size.width * sc).round().max(1.0) as u32;
            let ph = (r.size.height * sc).round().max(1.0) as u32;
            let roots: Vec<u64> = if fv != 0 {
                collect_root_layers(fv).into_iter().map(|(_, l, _)| l).collect()
            } else {
                Vec::new()
            };
            if !roots.is_empty() {
                crate::frameworks::quartzcore::set_hosted_sizes_for_roots(&roots, pw, ph);
            }
        }
        if std::env::var_os("OBUNTU_MAC_TRACE_RESIZE").is_some() {
            let cf = if content != 0 { view::frame(content) } else { zero_rect() };
            let subs = if content != 0 { view::subviews(content) } else { Vec::new() };
            let sub_info: Vec<String> = subs.iter().map(|&s| {
                let sf = view::frame(s);
                format!("{s:#x}({:.0}x{:.0})", sf.size.width, sf.size.height)
            }).collect();
            eprintln!("resize win={win:#x} -> {:.0}x{:.0} content={:.0}x{:.0} subs={sub_info:?}", r.size.width, r.size.height, cf.size.width, cf.size.height);
        }
        add_dirty(win, rect(0.0, 0.0, r.size.width, r.size.height));
        if !from_compositor {
            let sid = surface_of(win);
            if sid != 0 {
                backend::update(sid, &surface_info(win));
            }
        }
        let d = ws(win).map(|w| w.delegate).unwrap_or(0);
        notify(d, "windowDidResize:", "NSWindowDidResizeNotification", win);
    }
    if moved {
        let d = ws(win).map(|w| w.delegate).unwrap_or(0);
        notify(d, "windowDidMove:", "NSWindowDidMoveNotification", win);
    }
    if display && resized {
        unsafe { objc::msg_send(win, "displayIfNeeded", &[]) };
    }
}

fn constrain(win: u64, r: NSRect) -> NSRect {
    let Some(w) = ws(win) else { return r };
    let mut r = r;
    let minw = w.min.width.max(w.content_min.width);
    let minh = w.min.height.max(w.content_min.height);
    let maxw = w.max.width.min(w.content_max.width);
    let maxh = w.max.height.min(w.content_max.height);
    r.size.width = r.size.width.max(minw).min(maxw.max(minw)).max(1.0);
    r.size.height = r.size.height.max(minh).min(maxh.max(minh)).max(1.0);
    r
}

fn content_rect_in_frame(win: u64) -> NSRect {
    let fr = frame_of(win);
    let th = toolbar_height(win);
    rect(0.0, 0.0, fr.size.width, (fr.size.height - th).max(1.0))
}

pub fn is_in_live_resize(win: u64) -> bool {
    ws(win).map(|w| w.in_live_resize).unwrap_or(false)
}

/// Inject a synthetic left-click at top-left window pixel coords `(x_top, y_top)` for `obuntu-mac diag click`.
pub fn synthetic_click(win_num: i64, x_top: f64, y_top: f64) -> bool {
    let win = if win_num > 0 {
        by_number(win_num)
    } else {
        ordered()
            .into_iter()
            .find(|&w| ws(w).map(|s| s.visible).unwrap_or(false))
            .unwrap_or(0)
    };
    if win == 0 {
        return false;
    }
    let fr = frame_of(win);
    let num = number_of(win);
    let y = (fr.size.height - y_top).max(0.0);
    let mv = event::make_mouse(event::MOUSE_MOVED, x_top, y, win, num, 0, 0);
    let dn = event::make_mouse(event::LEFT_DOWN, x_top, y, win, num, 0, 1);
    let up = event::make_mouse(event::LEFT_UP, x_top, y, win, num, 0, 1);
    event::post(mv, false);
    event::post(dn, false);
    event::post(up, false);
    true
}

/// Inject synthetic keyDown/keyUp events for a UTF-8 string into a window (`obuntu-mac diag type`).
pub fn synthetic_type(win_num: i64, text: &str) -> bool {
    let win = if win_num > 0 {
        by_number(win_num)
    } else {
        ordered()
            .into_iter()
            .find(|&w| ws(w).map(|s| s.visible).unwrap_or(false))
            .unwrap_or(0)
    };
    if win == 0 {
        return false;
    }
    let num = number_of(win);
    for ch in text.chars() {
        let (key, s) = match ch {
            '\n' | '\r' => (36u16, "\r".to_string()),
            '\t' => (48u16, "\t".to_string()),
            _ => (0u16, ch.to_string()),
        };
        let dn = event::make_key(event::KEY_DOWN, key, &s, 0, win, num, false);
        let up = event::make_key(event::KEY_UP, key, &s, 0, win, num, false);
        event::post(dn, false);
        event::post(up, false);
    }
    true
}

/// Live read-only AppKit window/view/layer tree dump as JSON for `obuntu-mac diag views <pid>`.
pub fn dump_window_tree_json() -> String {
    fn dump_view(v: u64, depth: usize, out: &mut String) {
        if v == 0 || depth > 24 {
            out.push_str("null");
            return;
        }
        let cls = objc::class_name_of_object(v);
        let Some(st) = view::get(v) else {
            out.push_str(&format!("{{\"ptr\":\"{v:#x}\",\"class\":\"{}\"}}", crate::telemetry::json_escape(&cls)));
            return;
        };
        let layer_info = if st.layer != 0 {
            let lcls = objc::class_name_of_object(st.layer);
            format!("\"{}@{:#x}\"", crate::telemetry::json_escape(&lcls), st.layer)
        } else {
            "null".to_string()
        };
        out.push_str(&format!(
            "{{\"ptr\":\"{v:#x}\",\"class\":\"{}\",\"frame\":[{:.0},{:.0},{:.0},{:.0}],\"hidden\":{},\"alpha\":{:.2},\"wants_layer\":{},\"layer\":{layer_info},\"subviews\":[",
            crate::telemetry::json_escape(&cls),
            st.frame.origin.x, st.frame.origin.y, st.frame.size.width, st.frame.size.height,
            st.hidden, st.alpha, st.wants_layer
        ));
        for (i, &sub) in st.subviews.iter().take(64).enumerate() {
            if i > 0 {
                out.push(',');
            }
            dump_view(sub, depth + 1, out);
        }
        out.push_str("]}");
    }

    let mut out = String::from("[");
    for (i, win) in all().into_iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        let cls = objc::class_name_of_object(win);
        let Some(st) = ws(win) else {
            out.push_str(&format!("{{\"ptr\":\"{win:#x}\",\"class\":\"{}\"}}", crate::telemetry::json_escape(&cls)));
            continue;
        };
        let title = st.title.clone();
        let content = st.content;
        out.push_str(&format!(
            "{{\"ptr\":\"{win:#x}\",\"number\":{},\"class\":\"{}\",\"title\":\"{}\",\"visible\":{},\"key\":{},\"floating\":{},\"level\":{},\"style\":{},\"in_live_resize\":{},\"frame\":[{:.0},{:.0},{:.0},{:.0}],\"content_view\":",
            st.number,
            crate::telemetry::json_escape(&cls),
            crate::telemetry::json_escape(&title),
            st.visible, st.key, st.floating, st.level, st.style, st.in_live_resize,
            st.frame.origin.x, st.frame.origin.y, st.frame.size.width, st.frame.size.height
        ));
        dump_view(content, 0, &mut out);
        out.push('}');
    }
    out.push(']');
    out
}

fn notify_live_resize_views(v: u64, sel: &str) {
    if v == 0 {
        return;
    }
    unsafe { objc::msg_send(v, sel, &[]) };
    for s in view::subviews(v) {
        notify_live_resize_views(s, sel);
    }
}

/// The compositor resized the window (xdg_toplevel configure).
pub fn on_configure(win: u64, w: i32, h: i32, fullscreen: bool, maximized: bool, resizing: bool) {
    crate::telemetry::inc_resize_event();
    if crate::telemetry::trace_resize() {
        eprintln!(
            "obuntu-diag[resize] pid={} win={win:#x} {w}x{h} full={fullscreen} max={maximized} live={resizing}",
            std::process::id()
        );
    }
    let Some(st) = ws(win) else { return };
    let was_full = st.fullscreen;
    let was_live = st.in_live_resize;
    st.zoomed = maximized;
    if resizing && !was_live {
        st.in_live_resize = true;
        let d = st.delegate;
        let fv = st.frame_view;
        notify(d, "windowWillStartLiveResize:", "NSWindowWillStartLiveResizeNotification", win);
        notify_live_resize_views(fv, "viewWillStartLiveResize");
    }
    if fullscreen != was_full {
        let d = ws(win).map(|s| s.delegate).unwrap_or(0);
        if let Some(s) = ws(win) {
            s.fullscreen = fullscreen;
        }
        if fullscreen {
            notify(d, "windowWillEnterFullScreen:", "NSWindowWillEnterFullScreenNotification", win);
        } else {
            notify(d, "windowWillExitFullScreen:", "NSWindowWillExitFullScreenNotification", win);
        }
    }
    if w > 0 && h > 0 {
        let fr = frame_of(win);
        // Keep the top edge where it was (AppKit origin is bottom left).
        let top = fr.origin.y + fr.size.height;
        let nr = rect(fr.origin.x, top - h as f64, w as f64, h as f64);
        // Configure events are already coalesced per dispatch batch in wayland.rs;
        // commit the single latest size immediately so ack_configure never stalls Hyprland.
        set_frame(win, nr, true, true);
    }
    if !resizing && was_live {
        if let Some(s) = ws(win) {
            s.in_live_resize = false;
        }
        let (d, fv) = ws(win).map(|s| (s.delegate, s.frame_view)).unwrap_or((0, 0));
        notify_live_resize_views(fv, "viewDidEndLiveResize");
        notify(d, "windowDidEndLiveResize:", "NSWindowDidEndLiveResizeNotification", win);
    }
    if fullscreen != was_full {
        let d = ws(win).map(|s| s.delegate).unwrap_or(0);
        if fullscreen {
            notify(d, "windowDidEnterFullScreen:", "NSWindowDidEnterFullScreenNotification", win);
        } else {
            notify(d, "windowDidExitFullScreen:", "NSWindowDidExitFullScreenNotification", win);
        }
    }
}

pub fn on_scale(win: u64, scale: f64) {
    let scale = super::screen::mac_backing_scale(scale);
    let Some(w) = ws(win) else { return };
    if (w.scale - scale).abs() < 1e-6 || scale <= 0.0 {
        return;
    }
    w.scale = scale;
    w.cg = {
        if w.cg != 0 {
            cf::release(w.cg as cf::CFTypeRef);
        }
        0
    };
    w.pw = 0;
    w.ph = 0;
    ensure_backing(win);
    let d = ws(win).map(|s| s.delegate).unwrap_or(0);
    notify(d, "windowDidChangeBackingProperties:", "NSWindowDidChangeBackingPropertiesNotification", win);
    fn walk(v: u64) {
        tell(v, "viewDidChangeBackingProperties", &[]);
        for s in view::subviews(v) {
            walk(s);
        }
    }
    let fv = frame_view_of(win);
    if fv != 0 {
        walk(fv);
    }
    add_dirty(win, rect(0.0, 0.0, frame_of(win).size.width, frame_of(win).size.height));
}

/// The compositor asked to close (xdg_toplevel close / window-manager close button).
pub fn on_close_request(win: u64) {
    static LAST_REJECT: Mutex<Option<(u64, std::time::Instant)>> = Mutex::new(None);
    let visible_before: Vec<u64> = all()
        .into_iter()
        .filter(|w| ws(*w).map(|s| s.visible && !s.closed).unwrap_or(false))
        .collect();
    unsafe { objc::msg_send(win, "performClose:", &[0]) };
    if super::backend::is_wayland() {
        let still_visible = ws(win).map(|s| s.visible && !s.closed).unwrap_or(false);
        let visible_after: Vec<u64> = all()
            .into_iter()
            .filter(|w| ws(*w).map(|s| s.visible && !s.closed).unwrap_or(false))
            .collect();
        let new_prompt_opened = visible_after.iter().any(|w| !visible_before.contains(w));
        if still_visible && !new_prompt_opened {
            // Respect the first windowShouldClose: == NO (e.g. async close / save check),
            // but if the user clicks close a second time within 5 seconds, honor the close.
            let mut lr = LAST_REJECT.lock().unwrap_or_else(|e| e.into_inner());
            let force = matches!(*lr, Some((w, t)) if w == win && t.elapsed() < std::time::Duration::from_secs(5));
            if force {
                *lr = None;
                drop(lr);
                close_window(win);
            } else {
                *lr = Some((win, std::time::Instant::now()));
            }
        } else {
            *LAST_REJECT.lock().unwrap_or_else(|e| e.into_inner()) = None;
        }
        let any_visible = all().into_iter().any(|w| ws(w).map(|s| s.visible && !s.closed).unwrap_or(false));
        if !any_visible && !new_prompt_opened {
            super::app::terminate_after_compositor_close();
        }
    }
}

/// Keyboard focus moved to/away from this window's surface.
pub fn on_focus(win: u64, focused: bool) {
    if focused {
        if unsafe { objc::msg_send(win, "canBecomeKeyWindow", &[]) } != 0 {
            unsafe { objc::msg_send(win, "makeKeyWindow", &[]) };
            if unsafe { objc::msg_send(win, "canBecomeMainWindow", &[]) } != 0 {
                unsafe { objc::msg_send(win, "makeMainWindow", &[]) };
            }
        }
        super::app::activate_from_backend();
    } else if ws(win).map(|w| w.key).unwrap_or(false) {
        unsafe { objc::msg_send(win, "resignKeyWindow", &[]) };
        if all().iter().all(|w| !ws(*w).map(|s| s.key).unwrap_or(false)) {
            super::app::deactivate_from_backend();
        }
    }
}

pub fn close_window(win: u64) {
    if ws(win).map(|w| w.closed).unwrap_or(true) {
        return;
    }
    retain_obj(win);
    let d = ws(win).map(|w| w.delegate).unwrap_or(0);
    notify(d, "windowWillClose:", "NSWindowWillCloseNotification", win);
    order_out(win);
    let (release, children) = match ws(win) {
        Some(w) => {
            w.closed = true;
            // AppKit contract: an NSWindow owned by an NSWindowController is NOT
            // released on close; the window controller manages its lifetime.
            (w.released_when_closed && w.controller == 0, std::mem::take(&mut w.children))
        }
        None => (false, Vec::new()),
    };
    for c in children {
        unsafe { objc::msg_send(c, "close", &[]) };
    }
    ALL.lock().unwrap_or_else(|e| e.into_inner()).retain(|w| *w != win);
    super::app::window_closed(win);
    if release {
        release_obj(win);
    }
    release_obj(win);
}

// ---------------------------------------------------------------------------
// Event dispatch (NSWindow -sendEvent:)

pub fn send_event(win: u64, ev: u64) {
    let Some(e) = event::get(ev) else { return };
    match e.ty {
        event::LEFT_DOWN | event::RIGHT_DOWN | event::OTHER_DOWN => mouse_down(win, ev, &e),
        event::LEFT_UP | event::RIGHT_UP | event::OTHER_UP | event::LEFT_DRAGGED | event::RIGHT_DRAGGED | event::OTHER_DRAGGED => {
            let target = ws(win).map(|w| w.mouse_down_view).filter(|v| *v != 0).unwrap_or_else(|| hit_view(win, &e));
            let sel = match e.ty {
                event::LEFT_UP => "mouseUp:",
                event::RIGHT_UP => "rightMouseUp:",
                event::OTHER_UP => "otherMouseUp:",
                event::LEFT_DRAGGED => "mouseDragged:",
                event::RIGHT_DRAGGED => "rightMouseDragged:",
                _ => "otherMouseDragged:",
            };
            if matches!(e.ty, event::LEFT_DRAGGED | event::RIGHT_DRAGGED | event::OTHER_DRAGGED) {
                update_tracking(win, ev, &e, true);
            }
            if target != 0 {
                unsafe { objc::msg_send(target, sel, &[ev]) };
            }
            if matches!(e.ty, event::LEFT_UP | event::RIGHT_UP | event::OTHER_UP) && event::buttons() == 0 {
                if let Some(w) = ws(win) {
                    w.mouse_down_view = 0;
                }
            }
        }
        event::MOUSE_MOVED => {
            let got = update_tracking(win, ev, &e, false);
            let accepts = ws(win).map(|w| w.accepts_mouse_moved).unwrap_or(false);
            if accepts {
                let fr = first_responder(win);
                if fr != 0 && !got.contains(&fr) {
                    unsafe { objc::msg_send(fr, "mouseMoved:", &[ev]) };
                }
            }
            update_cursor(win, &e);
        }
        event::MOUSE_ENTERED | event::MOUSE_EXITED => {
            let area = e.tracking_area;
            if area != 0 {
                let owner = view::track(area).map(|t| t.owner).unwrap_or(0);
                if owner != 0 {
                    unsafe { objc::msg_send(owner, if e.ty == event::MOUSE_ENTERED { "mouseEntered:" } else { "mouseExited:" }, &[ev]) };
                }
            } else if e.ty == event::MOUSE_EXITED {
                update_tracking(win, ev, &Ev { x: -1.0e9, y: -1.0e9, ..e.clone() }, false);
            }
        }
        event::SCROLL | event::MAGNIFY | event::GESTURE => {
            let target = hit_view(win, &e);
            let sel = match e.ty {
                event::SCROLL => "scrollWheel:",
                event::MAGNIFY => "magnifyWithEvent:",
                _ => "beginGestureWithEvent:",
            };
            if target != 0 {
                unsafe { objc::msg_send(target, sel, &[ev]) };
            }
        }
        event::KEY_DOWN | event::KEY_UP | event::FLAGS_CHANGED => {
            let fr = first_responder(win);
            let target = if fr != 0 { fr } else { win };
            let sel = match e.ty {
                event::KEY_DOWN => "keyDown:",
                event::KEY_UP => "keyUp:",
                _ => "flagsChanged:",
            };
            unsafe { objc::msg_send(target, sel, &[ev]) };
        }
        event::CURSOR_UPDATE => {}
        _ => {}
    }
}

fn hit_view(win: u64, e: &Ev) -> u64 {
    let fv = frame_view_of(win);
    if fv == 0 {
        return 0;
    }
    let h = view::hit(fv, point(e.x, e.y));
    if h != 0 { h } else { content_of(win) }
}

fn mouse_down(win: u64, ev: u64, e: &Ev) {
    let target = hit_view(win, e);
    if let Some(w) = ws(win) {
        w.mouse_down_view = target;
    }
    if !ws(win).map(|w| w.key).unwrap_or(false) && unsafe { objc::msg_send(win, "canBecomeKeyWindow", &[]) } != 0 {
        unsafe { objc::msg_send(win, "makeKeyAndOrderFront:", &[0]) };
    }
    if target != 0 && e.ty == event::LEFT_DOWN {
        let accepts = unsafe { objc::msg_send(target, "acceptsFirstResponder", &[]) } != 0;
        if accepts && first_responder(win) != target {
            unsafe { objc::msg_send(win, "makeFirstResponder:", &[target]) };
        }
    }
    let sel = match e.ty {
        event::LEFT_DOWN => "mouseDown:",
        event::RIGHT_DOWN => "rightMouseDown:",
        _ => "otherMouseDown:",
    };
    if target != 0 {
        unsafe { objc::msg_send(target, sel, &[ev]) };
    }
}

/// Deliver tracking-area enter/exit/moved. Returns the owners that received mouseMoved:.
fn update_tracking(win: u64, ev: u64, e: &Ev, dragging: bool) -> Vec<u64> {
    let fv = frame_view_of(win);
    let mut areas = Vec::new();
    view::tracking_areas_in(fv, &mut areas);
    let key = ws(win).map(|w| w.key).unwrap_or(false);
    let mut moved_to = Vec::new();
    let p = point(e.x, e.y);
    for (v, area) in areas {
        let Some(t) = view::track(area).map(|t| t.clone()) else { continue };
        let active = t.options & 0x80 != 0 || t.options & 0x40 != 0 || (t.options & 0x20 != 0 && key) || (t.options & 0x10 != 0 && first_responder(win) == v);
        if !active {
            continue;
        }
        if dragging && t.options & 0x400 == 0 {
            continue;
        }
        let r = if t.options & 0x200 != 0 { view::visible_rect(v) } else { t.rect };
        let local = view::convert_point(p, 0, v);
        let inside = contains(r, local) && !view::get(v).map(|s| s.hidden).unwrap_or(true);
        if inside != t.inside {
            if let Some(tt) = view::track(area) {
                tt.inside = inside;
            }
            if t.options & 0x01 != 0 && t.owner != 0 {
                let ty = if inside { event::MOUSE_ENTERED } else { event::MOUSE_EXITED };
                let ne = event::make(Ev { ty, tracking_area: area, user_data: t.user, ..e.clone() });
                unsafe { objc::msg_send(t.owner, if inside { "mouseEntered:" } else { "mouseExited:" }, &[ne]) };
            }
            if t.options & 0x04 != 0 && inside && t.owner != 0 {
                let ne = event::make(Ev { ty: event::CURSOR_UPDATE, tracking_area: area, ..e.clone() });
                unsafe { objc::msg_send(t.owner, "cursorUpdate:", &[ne]) };
            }
        }
        if inside && t.options & 0x02 != 0 && t.owner != 0 && !dragging && !moved_to.contains(&t.owner) {
            unsafe { objc::msg_send(t.owner, "mouseMoved:", &[ev]) };
            moved_to.push(t.owner);
        }
    }
    moved_to
}

fn update_cursor(win: u64, e: &Ev) {
    // Cursor rects (addCursorRect:cursor:) of the view under the pointer.
    let fv = frame_view_of(win);
    let mut v = view::hit(fv, point(e.x, e.y));
    for _ in 0..64 {
        if v == 0 {
            break;
        }
        if let Some(s) = view::get(v) {
            let local = view::convert_point(point(e.x, e.y), 0, v);
            if let Some((_, c)) = s.cursor_rects.iter().find(|(r, _)| contains(*r, local)) {
                unsafe { objc::msg_send(*c, "set", &[]) };
                return;
            }
        }
        v = view::superview(v);
    }
}

#[derive(Default)]
struct WinExtra {
    excl_menu: bool,
    rep_url: u64,
    rep_fn: u64,
    init_fr: u64,
    tab_id: u64,
}
static WIN_EXTRA: std::sync::LazyLock<std::sync::Mutex<std::collections::HashMap<u64, WinExtra>>> =
    std::sync::LazyLock::new(|| std::sync::Mutex::new(std::collections::HashMap::new()));

unsafe extern "C" fn nop2(_: u64, _: u64, _: u64, _: u64) {}
unsafe extern "C" fn ret_zero_f64_1(_: u64, _: u64, _: u64) -> f64 { 0.0 }
unsafe extern "C" fn w_self(this: u64, _: u64) -> u64 { this }
unsafe extern "C" fn w_empty_arr(_: u64, _: u64) -> u64 { empty_array() }
unsafe extern "C" fn w_empty_str(_: u64, _: u64) -> u64 { ns("") }
unsafe extern "C" fn w_init_fr(this: u64, _: u64) -> u64 { WIN_EXTRA.lock().unwrap().get(&this).map(|e| e.init_fr).unwrap_or(0) }
unsafe extern "C" fn w_set_init_fr(this: u64, _: u64, v: u64) { WIN_EXTRA.lock().unwrap().entry(this).or_default().init_fr = v; }
unsafe extern "C" fn w_tab_id(this: u64, _: u64) -> u64 { WIN_EXTRA.lock().unwrap().get(&this).map(|e| e.tab_id).unwrap_or(0) }
unsafe extern "C" fn w_set_tab_id(this: u64, _: u64, v: u64) {
    if v != 0 { objc::retain_object(v); }
    let mut g = WIN_EXTRA.lock().unwrap();
    let e = g.entry(this).or_default();
    let old = e.tab_id;
    e.tab_id = v;
    drop(g);
    if old != 0 { objc::release_object(old); }
}
unsafe extern "C" fn w_set_excl_menu(this: u64, _: u64, v: u8) { WIN_EXTRA.lock().unwrap().entry(this).or_default().excl_menu = v != 0; }
unsafe extern "C" fn w_excl_menu(this: u64, _: u64) -> u8 { u8::from(WIN_EXTRA.lock().unwrap().get(&this).map(|e| e.excl_menu).unwrap_or(false)) }
unsafe extern "C" fn w_set_rep_url(this: u64, _: u64, v: u64) {
    if v != 0 { objc::retain_object(v); }
    let mut g = WIN_EXTRA.lock().unwrap();
    let e = g.entry(this).or_default();
    if e.rep_url != 0 { objc::release_object(e.rep_url); }
    e.rep_url = v;
}
unsafe extern "C" fn w_rep_url(this: u64, _: u64) -> u64 { WIN_EXTRA.lock().unwrap().get(&this).map(|e| e.rep_url).unwrap_or(0) }
unsafe extern "C" fn w_set_rep_fn(this: u64, _: u64, v: u64) {
    if v != 0 { objc::retain_object(v); }
    let mut g = WIN_EXTRA.lock().unwrap();
    let e = g.entry(this).or_default();
    if e.rep_fn != 0 { objc::release_object(e.rep_fn); }
    e.rep_fn = v;
}
unsafe extern "C" fn w_rep_fn(this: u64, _: u64) -> u64 { WIN_EXTRA.lock().unwrap().get(&this).map(|e| e.rep_fn).unwrap_or(0) }

// ---------------------------------------------------------------------------
// Registration

pub fn register() {
    // Frame views. NSThemeFrame for titled windows, NSNextStepFrame for borderless;
    // Chromium and others subclass/swizzle these, so they are real classes.
    let _ = sub("NSFrameView", "NSView")
        .inst("isFlipped", ret_no as *const (), "B@:")
        .inst("isOpaque", ret_no as *const (), "B@:")
        .inst("_titlebarHeight", fv_zero_f as *const (), "d@:")
        .inst("titlebarHeight", fv_zero_f as *const (), "d@:")
        .inst("contentRectForFrameRect:styleMask:", fv_identity as *const (), "{CGRect=dddd}@:{CGRect=dddd}Q")
        .inst("frameRectForContentRect:styleMask:", fv_identity as *const (), "{CGRect=dddd}@:{CGRect=dddd}Q");
    let _ = sub("NSTitledFrame", "NSFrameView");
    let _ = sub("NSThemeFrame", "NSTitledFrame");
    let _ = sub("NSNextStepFrame", "NSFrameView");
    let _ = sub("_NSThemeWidget", "NSButton");
    let _ = sub("_NSThemeCloseWidget", "_NSThemeWidget");
    let _ = sub("_NSThemeZoomWidget", "_NSThemeWidget");

    let _ = sub("NSWindow", "NSResponder")
        .meta("frameRectForContentRect:styleMask:", c_identity as *const (), "{CGRect=dddd}@:{CGRect=dddd}Q")
        .meta("contentRectForFrameRect:styleMask:", c_identity as *const (), "{CGRect=dddd}@:{CGRect=dddd}Q")
        .meta("windowNumbersWithOptions:", c_numbers as *const (), "@@:Q")
        .meta("windowNumberAtPoint:belowWindowWithWindowNumber:", c_number_at as *const (), "q@:{CGPoint=dd}q")
        .meta("defaultDepthLimit", c_depth as *const (), "i@:")
        .meta("windowWithContentViewController:", c_with_vc as *const (), "@@:@")
        .inst("init", w_init as *const (), "@@:")
        .inst("initWithContentRect:styleMask:backing:defer:", w_init_rect as *const (), "@@:{CGRect=dddd}QQB")
        .inst("initWithContentRect:styleMask:backing:defer:screen:", w_init_screen as *const (), "@@:{CGRect=dddd}QQB@")
        .inst("initWithCoder:", w_init_coder as *const (), "@@:@")
        .inst("frameRectForContentRect:", w_identity_r as *const (), "{CGRect=dddd}@:{CGRect=dddd}")
        .inst("contentRectForFrameRect:", w_identity_r as *const (), "{CGRect=dddd}@:{CGRect=dddd}")
        .inst("contentView", w_content as *const (), "@@:")
        .inst("setContentView:", w_set_content as *const (), "v@:@")
        .inst("contentViewController", w_content_vc as *const (), "@@:")
        .inst("setContentViewController:", w_set_content_vc as *const (), "v@:@")
        .inst("contentLayoutRect", w_content_layout as *const (), "{CGRect=dddd}@:")
        .inst("title", w_title as *const (), "@@:")
        .inst("setTitle:", w_set_title as *const (), "v@:@")
        .inst("subtitle", w_subtitle as *const (), "@@:")
        .inst("setSubtitle:", w_set_subtitle as *const (), "v@:@")
        .inst("setTitleWithRepresentedFilename:", w_set_title_file as *const (), "v@:@")
        .inst("representedURL", w_repr_url as *const (), "@@:")
        .inst("setRepresentedURL:", w_set_repr_url as *const (), "v@:@")
        .inst("representedFilename", w_repr_file as *const (), "@@:")
        .inst("setRepresentedFilename:", w_set_repr_file as *const (), "v@:@")
        .inst("miniwindowTitle", w_title as *const (), "@@:")
        .inst("makeKeyAndOrderFront:", w_make_key_front as *const (), "v@:@")
        .inst("orderFront:", w_order_front as *const (), "v@:@")
        .inst("orderFrontRegardless", w_order_front_regardless as *const (), "v@:")
        .inst("orderBack:", w_order_front as *const (), "v@:@")
        .inst("orderOut:", w_order_out as *const (), "v@:@")
        .inst("orderWindow:relativeTo:", w_order_window as *const (), "v@:qq")
        .inst("close", w_close as *const (), "v@:")
        .inst("performClose:", w_perform_close as *const (), "v@:@")
        .inst("miniaturize:", w_miniaturize as *const (), "v@:@")
        .inst("performMiniaturize:", w_miniaturize as *const (), "v@:@")
        .inst("deminiaturize:", w_deminiaturize as *const (), "v@:@")
        .inst("isMiniaturized", w_is_mini as *const (), "B@:")
        .inst("isMiniaturizable", w_is_miniaturizable as *const (), "B@:")
        .inst("zoom:", w_zoom as *const (), "v@:@")
        .inst("performZoom:", w_zoom as *const (), "v@:@")
        .inst("isZoomed", w_is_zoomed as *const (), "B@:")
        .inst("isZoomable", w_is_resizable as *const (), "B@:")
        .inst("isResizable", w_is_resizable as *const (), "B@:")
        .inst("isClosable", w_is_closable as *const (), "B@:")
        .inst("toggleFullScreen:", w_toggle_full as *const (), "v@:@")
        .inst("setFrame:display:", w_set_frame as *const (), "v@:{CGRect=dddd}B")
        .inst("setFrame:display:animate:", w_set_frame_anim as *const (), "v@:{CGRect=dddd}BB")
        .inst("setFrameOrigin:", w_set_origin as *const (), "v@:{CGPoint=dd}")
        .inst("setFrameTopLeftPoint:", w_set_top_left as *const (), "v@:{CGPoint=dd}")
        .inst("cascadeTopLeftFromPoint:", w_cascade as *const (), "{CGPoint=dd}@:{CGPoint=dd}")
        .inst("frame", w_frame as *const (), "{CGRect=dddd}@:")
        .inst("setContentSize:", w_set_content_size as *const (), "v@:{CGSize=dd}")
        .inst("constrainFrameRect:toScreen:", w_constrain as *const (), "{CGRect=dddd}@:{CGRect=dddd}@")
        .inst("setMinSize:", w_set_min as *const (), "v@:{CGSize=dd}")
        .inst("setMaxSize:", w_set_max as *const (), "v@:{CGSize=dd}")
        .inst("minSize", w_min as *const (), "{CGSize=dd}@:")
        .inst("maxSize", w_max as *const (), "{CGSize=dd}@:")
        .inst("setContentMinSize:", w_set_cmin as *const (), "v@:{CGSize=dd}")
        .inst("setContentMaxSize:", w_set_cmax as *const (), "v@:{CGSize=dd}")
        .inst("contentMinSize", w_cmin as *const (), "{CGSize=dd}@:")
        .inst("contentMaxSize", w_cmax as *const (), "{CGSize=dd}@:")
        .inst("setContentAspectRatio:", w_set_aspect as *const (), "v@:{CGSize=dd}")
        .inst("contentAspectRatio", w_aspect as *const (), "{CGSize=dd}@:")
        .inst("setAspectRatio:", w_set_aspect as *const (), "v@:{CGSize=dd}")
        .inst("setResizeIncrements:", w_set_incr as *const (), "v@:{CGSize=dd}")
        .inst("setContentResizeIncrements:", w_set_incr as *const (), "v@:{CGSize=dd}")
        .inst("resizeIncrements", w_incr as *const (), "{CGSize=dd}@:")
        .inst("backingScaleFactor", w_scale as *const (), "d@:")
        .inst("screen", w_screen as *const (), "@@:")
        .inst("deepestScreen", w_screen as *const (), "@@:")
        .inst("setDelegate:", w_set_del as *const (), "v@:@")
        .inst("delegate", w_del as *const (), "@@:")
        .inst("setReleasedWhenClosed:", w_set_released as *const (), "v@:B")
        .inst("isReleasedWhenClosed", w_released as *const (), "B@:")
        .inst("isVisible", w_vis as *const (), "B@:")
        .inst("isOnActiveSpace", w_vis as *const (), "B@:")
        .inst("occlusionState", w_occlusion as *const (), "Q@:")
        .inst("displayLinkWithTarget:selector:", w_display_link as *const (), "@@:@:")
        .inst("isKeyWindow", w_is_key as *const (), "B@:")
        .inst("isMainWindow", w_is_main as *const (), "B@:")
        .inst("canBecomeKeyWindow", w_can_key as *const (), "B@:")
        .inst("canBecomeMainWindow", w_can_main as *const (), "B@:")
        .inst("canBecomeVisibleWithoutLogin", ret_no as *const (), "B@:")
        .inst("makeKeyWindow", w_make_key as *const (), "v@:")
        .inst("makeMainWindow", w_make_main as *const (), "v@:")
        .inst("becomeKeyWindow", nop as *const (), "v@:")
        .inst("becomeMainWindow", nop as *const (), "v@:")
        .inst("resignKeyWindow", w_resign_key as *const (), "v@:")
        .inst("resignMainWindow", w_resign_main as *const (), "v@:")
        .inst("setLevel:", w_set_level as *const (), "v@:q")
        .inst("level", w_level as *const (), "q@:")
        .inst("setOpaque:", w_set_opaque as *const (), "v@:B")
        .inst("isOpaque", w_opaque as *const (), "B@:")
        .inst("setHasShadow:", w_set_shadow as *const (), "v@:B")
        .inst("hasShadow", w_shadow as *const (), "B@:")
        .inst("invalidateShadow", nop as *const (), "v@:")
        .inst("setBackgroundColor:", w_set_bg as *const (), "v@:@")
        .inst("backgroundColor", w_bg as *const (), "@@:")
        .inst("setAlphaValue:", w_set_alpha as *const (), "v@:d")
        .inst("alphaValue", w_alpha as *const (), "d@:")
        .inst("setMovable:", w_set_movable as *const (), "v@:B")
        .inst("isMovable", w_movable as *const (), "B@:")
        .inst("setMovableByWindowBackground:", w_set_movable_bg as *const (), "v@:B")
        .inst("isMovableByWindowBackground", w_movable_bg as *const (), "B@:")
        .inst("performWindowDragWithEvent:", w_drag as *const (), "v@:@")
        .inst("setTitlebarAppearsTransparent:", w_set_tb as *const (), "v@:B")
        .inst("titlebarAppearsTransparent", w_tb as *const (), "B@:")
        .inst("setTitleVisibility:", w_set_title_vis as *const (), "v@:q")
        .inst("titleVisibility", w_title_vis as *const (), "q@:")
        .inst("standardWindowButton:", w_std_button as *const (), "@@:Q")
        .inst("setStyleMask:", w_set_style as *const (), "v@:Q")
        .inst("styleMask", w_style as *const (), "Q@:")
        .inst("setCollectionBehavior:", w_set_coll as *const (), "v@:Q")
        .inst("collectionBehavior", w_coll as *const (), "Q@:")
        .inst("windowNumber", w_number as *const (), "q@:")
        .inst("setAcceptsMouseMovedEvents:", w_set_moved as *const (), "v@:B")
        .inst("acceptsMouseMovedEvents", w_moved as *const (), "B@:")
        .inst("registerForDraggedTypes:", super::view::register_dragged_types as *const (), "v@:@")
        .inst("unregisterDraggedTypes", super::view::unregister_dragged_types as *const (), "v@:")
        .inst("registeredDraggedTypes", super::view::registered_dragged_types as *const (), "@@:")
        .inst("setIgnoresMouseEvents:", w_set_ignore as *const (), "v@:B")
        .inst("ignoresMouseEvents", w_ignore as *const (), "B@:")
        .inst("display", w_display as *const (), "v@:")
        .inst("displayIfNeeded", w_display_if as *const (), "v@:")
        .inst("setViewsNeedDisplay:", w_set_views_need as *const (), "v@:B")
        .inst("viewsNeedDisplay", w_views_need as *const (), "B@:")
        .inst("update", nop as *const (), "v@:")
        .inst("flushWindow", nop as *const (), "v@:")
        .inst("flushWindowIfNeeded", nop as *const (), "v@:")
        .inst("disableFlushWindow", nop as *const (), "v@:")
        .inst("enableFlushWindow", nop as *const (), "v@:")
        .inst("disableScreenUpdatesUntilFlush", nop as *const (), "v@:")
        .inst("isAutodisplay", w_autodisplay as *const (), "B@:")
        .inst("setAutodisplay:", w_set_autodisplay as *const (), "v@:B")
        .inst("useOptimizedDrawing:", nop1 as *const (), "v@:B")
        .inst("graphicsContext", w_gfx as *const (), "@@:")
        .inst("convertRectToScreen:", w_to_screen as *const (), "{CGRect=dddd}@:{CGRect=dddd}")
        .inst("convertRectFromScreen:", w_from_screen as *const (), "{CGRect=dddd}@:{CGRect=dddd}")
        .inst("convertPointToScreen:", w_pt_to_screen as *const (), "{CGPoint=dd}@:{CGPoint=dd}")
        .inst("convertPointFromScreen:", w_pt_from_screen as *const (), "{CGPoint=dd}@:{CGPoint=dd}")
        .inst("convertBaseToScreen:", w_pt_to_screen as *const (), "{CGPoint=dd}@:{CGPoint=dd}")
        .inst("convertScreenToBase:", w_pt_from_screen as *const (), "{CGPoint=dd}@:{CGPoint=dd}")
        .inst("convertRectToBacking:", w_rect_to_backing as *const (), "{CGRect=dddd}@:{CGRect=dddd}")
        .inst("convertRectFromBacking:", w_rect_from_backing as *const (), "{CGRect=dddd}@:{CGRect=dddd}")
        .inst("convertPointToBacking:", w_pt_to_backing as *const (), "{CGPoint=dd}@:{CGPoint=dd}")
        .inst("convertPointFromBacking:", w_pt_from_backing as *const (), "{CGPoint=dd}@:{CGPoint=dd}")
        .inst("backingAlignedRect:options:", w_aligned as *const (), "{CGRect=dddd}@:{CGRect=dddd}Q")
        .inst("mouseLocationOutsideOfEventStream", w_mouse_loc as *const (), "{CGPoint=dd}@:")
        .inst("setAppearance:", w_set_appearance as *const (), "v@:@")
        .inst("appearance", w_appearance as *const (), "@@:")
        .inst("effectiveAppearance", w_effective_appearance as *const (), "@@:")
        .inst("center", w_center as *const (), "v@:")
        .inst("makeFirstResponder:", w_make_first as *const (), "B@:@")
        .inst("firstResponder", w_first as *const (), "@@:")
        .inst("initialFirstResponder", w_initial_first as *const (), "@@:")
        .inst("setInitialFirstResponder:", w_set_initial_first as *const (), "v@:@")
        .inst("sendEvent:", w_send as *const (), "v@:@")
        .inst("postEvent:atStart:", w_post as *const (), "v@:@B")
        .inst("nextEventMatchingMask:", w_next_event as *const (), "@@:Q")
        .inst("nextEventMatchingMask:untilDate:inMode:dequeue:", w_next_event4 as *const (), "@@:Q@@B")
        .inst("currentEvent", w_current_event as *const (), "@@:")
        .inst("keyDown:", w_key_down as *const (), "v@:@")
        .inst("performKeyEquivalent:", w_perform_key_equiv as *const (), "B@:@")
        .inst("addChildWindow:ordered:", w_add_child as *const (), "v@:@q")
        .inst("removeChildWindow:", w_remove_child as *const (), "v@:@")
        .inst("childWindows", w_children as *const (), "@@:")
        .inst("parentWindow", w_parent as *const (), "@@:")
        .inst("setParentWindow:", w_set_parent as *const (), "v@:@")
        .inst("beginSheet:completionHandler:", w_begin_sheet as *const (), "v@:@@?")
        .inst("beginCriticalSheet:completionHandler:", w_begin_sheet as *const (), "v@:@@?")
        .inst("endSheet:", w_end_sheet as *const (), "v@:@")
        .inst("endSheet:returnCode:", w_end_sheet_code as *const (), "v@:@q")
        .inst("attachedSheet", w_attached_sheet as *const (), "@@:")
        .inst("sheets", w_sheets as *const (), "@@:")
        .inst("isSheet", w_is_sheet as *const (), "B@:")
        .inst("sheetParent", w_sheet_parent as *const (), "@@:")
        .inst("setRestorable:", w_set_restorable as *const (), "v@:B")
        .inst("isRestorable", w_restorable as *const (), "B@:")
        .inst("setFrameAutosaveName:", w_set_autosave as *const (), "B@:@")
        .inst("frameAutosaveName", w_autosave as *const (), "@@:")
        .inst("stringWithSavedFrame", w_saved_frame as *const (), "@@:")
        .inst("setDocumentEdited:", w_set_edited as *const (), "v@:B")
        .inst("isDocumentEdited", w_edited as *const (), "B@:")
        .inst("setHidesOnDeactivate:", w_set_hides as *const (), "v@:B")
        .inst("hidesOnDeactivate", w_hides as *const (), "B@:")
        .inst("setCanHide:", w_set_can_hide as *const (), "v@:B")
        .inst("canHide", w_can_hide as *const (), "B@:")
        .inst("setAnimationBehavior:", w_set_anim as *const (), "v@:q")
        .inst("animationBehavior", w_anim as *const (), "q@:")
        .inst("depthLimit", c_depth as *const (), "i@:")
        .inst("setShowsResizeIndicator:", nop1 as *const (), "v@:B")
        .meta("allowsAutomaticWindowTabbing", w_cls_allows_tabbing as *const (), "B@:")
        .meta("setAllowsAutomaticWindowTabbing:", w_cls_set_allows_tabbing as *const (), "v@:B")
        .meta("userTabbingPreference", w_cls_tabbing_pref as *const (), "q@:")
        .inst("setTabbingMode:", w_set_tabbing as *const (), "v@:q")
        .inst("tabbingMode", w_tabbing as *const (), "q@:")
        .inst("setTabbingIdentifier:", w_set_tabbing_id as *const (), "v@:@")
        .inst("tabbingIdentifier", w_tabbing_id as *const (), "@@:")
        .inst("windowController", w_controller as *const (), "@@:")
        .inst("setWindowController:", w_set_controller as *const (), "v@:@")
        .inst("toolbar", w_toolbar as *const (), "@@:")
        .inst("setToolbar:", w_set_toolbar as *const (), "v@:@")
        .inst("toolbarStyle", ret_zero as *const (), "q@:")
        .inst("setToolbarStyle:", nop1 as *const (), "v@:q")
        .inst("defaultButtonCell", w_default_cell as *const (), "@@:")
        .inst("setDefaultButtonCell:", w_set_default_cell as *const (), "v@:@")
        .inst("setIsVisible:", w_set_is_visible as *const (), "v@:B")
        .inst("identifier", w_ident as *const (), "@@:")
        .inst("setIdentifier:", w_set_ident as *const (), "v@:@")
        .inst("isFloatingPanel", w_floating as *const (), "B@:")
        .inst("worksWhenModal", w_works_modal as *const (), "B@:")
        .inst("isModalPanel", ret_no as *const (), "B@:")
        .inst("setExcludedFromWindowsMenu:", w_set_excl_menu as *const (), "v@:B")
        .inst("animator", w_self as *const (), "@@:")
        .inst("keyViewSelectionDirection", ret_zero as *const (), "Q@:")
        .inst("recalculateKeyViewLoop", nop as *const (), "v@:")
        .inst("selectNextKeyView:", nop1 as *const (), "v@:@")
        .inst("selectPreviousKeyView:", nop1 as *const (), "v@:@")
        .inst("selectKeyViewFollowingView:", nop1 as *const (), "v@:@")
        .inst("selectKeyViewPrecedingView:", nop1 as *const (), "v@:@")
        .inst("initialFirstResponder", w_init_fr as *const (), "@@:")
        .inst("setInitialFirstResponder:", w_set_init_fr as *const (), "v@:@")
        .inst("sheetParent", ret_zero as *const (), "@@:")
        .inst("sheets", w_empty_arr as *const (), "@@:")
        .inst("isSheet", ret_no as *const (), "B@:")
        .inst("disableCursorRects", nop as *const (), "v@:")
        .inst("enableCursorRects", nop as *const (), "v@:")
        .inst("discardCursorRects", nop as *const (), "v@:")
        .inst("invalidateCursorRectsForView:", nop1 as *const (), "v@:@")
        .inst("resetCursorRects", nop as *const (), "v@:")
        .inst("canBecomeVisibleWithoutLogin", ret_no as *const (), "B@:")
        .inst("setCanBecomeVisibleWithoutLogin:", nop1 as *const (), "v@:B")
        .inst("displaysWhenScreenProfileChanges", ret_yes as *const (), "B@:")
        .inst("setDisplaysWhenScreenProfileChanges:", nop1 as *const (), "v@:B")
        .inst("isRestorable", ret_no as *const (), "B@:")
        .inst("setRestorable:", nop1 as *const (), "v@:B")
        .inst("disableSnapshotRestoration", nop as *const (), "v@:")
        .inst("enableSnapshotRestoration", nop as *const (), "v@:")
        .inst("setSharingType:", nop1 as *const (), "v@:Q")
        .inst("sharingType", ret_yes as *const (), "Q@:")
        .inst("setAppearanceSource:", nop1 as *const (), "v@:@")
        .inst("appearanceSource", ret_zero as *const (), "@@:")
        .inst("tabbingIdentifier", w_tab_id as *const (), "@@:")
        .inst("setTabbingIdentifier:", w_set_tab_id as *const (), "v@:@")
        .inst("tabbedWindows", w_empty_arr as *const (), "@@:")
        .inst("isExcludedFromWindowsMenu", w_excl_menu as *const (), "B@:")
        .inst("excludedFromWindowsMenu", w_excl_menu as *const (), "B@:")
        .inst("setRepresentedURL:", w_set_rep_url as *const (), "v@:@")
        .inst("representedURL", w_rep_url as *const (), "@@:")
        .inst("setRepresentedFilename:", w_set_rep_fn as *const (), "v@:@")
        .inst("representedFilename", w_rep_fn as *const (), "@@:")
        .inst("setAllowsToolTipsWhenApplicationIsInactive:", nop1 as *const (), "v@:B")
        .inst("allowsToolTipsWhenApplicationIsInactive", ret_yes as *const (), "B@:")
        .inst("setAutorecalculatesKeyViewLoop:", nop1 as *const (), "v@:B")
        .inst("autorecalculatesKeyViewLoop", ret_no as *const (), "B@:")
        .inst("setAllowsConcurrentViewDrawing:", nop1 as *const (), "v@:B")
        .inst("allowsConcurrentViewDrawing", ret_yes as *const (), "B@:")
        .inst("inLiveResize", w_in_live_resize as *const (), "B@:")
        .inst("setPreservesContentDuringLiveResize:", nop1 as *const (), "v@:B")
        .inst("preservesContentDuringLiveResize", ret_yes as *const (), "B@:")
        .inst("setPreventsApplicationTerminationWhenModal:", nop1 as *const (), "v@:B")
        .inst("preventsApplicationTerminationWhenModal", ret_no as *const (), "B@:")
        .inst("setShowsToolbarButton:", nop1 as *const (), "v@:B")
        .inst("showsToolbarButton", ret_no as *const (), "B@:")
        .inst("setContentBorderThickness:forEdge:", nop2 as *const (), "v@:dI")
        .inst("contentBorderThicknessForEdge:", ret_zero_f64_1 as *const (), "d@:I")
        .inst("setAutorecalculatesContentBorderThickness:forEdge:", nop2 as *const (), "v@:BI")
        .inst("dealloc", w_dealloc as *const (), "v@:");
    let _ = sub("NSPanel", "NSWindow")
        .inst("initWithContentRect:styleMask:backing:defer:", p_init_rect as *const (), "@@:{CGRect=dddd}QQB")
        .inst("setFloatingPanel:", p_set_floating as *const (), "v@:B")
        .inst("setBecomesKeyOnlyIfNeeded:", p_set_bkoin as *const (), "v@:B")
        .inst("becomesKeyOnlyIfNeeded", p_bkoin as *const (), "B@:")
        .inst("setWorksWhenModal:", p_set_works as *const (), "v@:B")
        .inst("canBecomeMainWindow", ret_no as *const (), "B@:");
    let _ = sub("NSColorPanel", "NSPanel")
        .meta("sharedColorPanel", cp_shared as *const (), "@@:")
        .meta("sharedColorPanelExists", cp_exists as *const (), "B@:")
        .meta("setPickerMask:", nop1 as *const (), "v@:Q")
        .meta("setPickerMode:", nop1 as *const (), "v@:q")
        .inst("color", cp_color as *const (), "@@:")
        .inst("setColor:", cp_set_color as *const (), "v@:@")
        .inst("showsAlpha", cp_shows_alpha as *const (), "B@:")
        .inst("setShowsAlpha:", cp_set_shows_alpha as *const (), "v@:B")
        .inst("mode", ret_zero as *const (), "q@:")
        .inst("setMode:", nop1 as *const (), "v@:q")
        .inst("isContinuous", ret_yes as *const (), "B@:")
        .inst("setContinuous:", nop1 as *const (), "v@:B")
        .inst("alpha", cp_alpha as *const (), "d@:")
        .inst("setTarget:", nop1 as *const (), "v@:@")
        .inst("setAction:", nop1 as *const (), "v@::")
        .inst("attachColorList:", nop1 as *const (), "v@:@")
        .inst("detachColorList:", nop1 as *const (), "v@:@");

    let _ = sub("NSWindowController", "NSResponder")
        .inst("initWithWindow:", wc_init_window as *const (), "@@:@")
        .inst("initWithWindowNibName:", wc_init_nib as *const (), "@@:@")
        .inst("initWithWindowNibName:owner:", wc_init_nib_owner as *const (), "@@:@@")
        .inst("initWithCoder:", wc_init_coder as *const (), "@@:@")
        .inst("init", wc_init as *const (), "@@:")
        .inst("window", wc_window as *const (), "@@:")
        .inst("setWindow:", wc_set_window as *const (), "v@:@")
        .inst("windowIfLoaded", wc_window_if_loaded as *const (), "@@:")
        .inst("isWindowLoaded", wc_loaded as *const (), "B@:")
        .inst("loadWindow", wc_load as *const (), "v@:")
        .inst("windowWillLoad", nop as *const (), "v@:")
        .inst("windowDidLoad", nop as *const (), "v@:")
        .inst("showWindow:", wc_show as *const (), "v@:@")
        .inst("close", wc_close as *const (), "v@:")
        .inst("dismissController:", wc_close as *const (), "v@:@")
        .inst("windowNibName", wc_nib_name as *const (), "@@:")
        .inst("owner", wc_owner as *const (), "@@:")
        .inst("storyboard", wc_storyboard as *const (), "@@:")
        .inst("setStoryboard:", wc_set_storyboard as *const (), "v@:@")
        .inst("windowFrameAutosaveName", wc_autosave as *const (), "@@:")
        .inst("setWindowFrameAutosaveName:", wc_set_autosave as *const (), "v@:@")
        .inst("shouldCascadeWindows", wc_cascade as *const (), "B@:")
        .inst("setShouldCascadeWindows:", wc_set_cascade as *const (), "v@:B")
        .inst("document", wc_document as *const (), "@@:")
        .inst("setDocument:", wc_set_document as *const (), "v@:@")
        .inst("contentViewController", wc_content_vc as *const (), "@@:")
        .inst("setContentViewController:", wc_set_content_vc as *const (), "v@:@");

    let _ = sub("NSViewController", "NSResponder")
        .inst("init", vc_init as *const (), "@@:")
        .inst("initWithNibName:bundle:", vc_init_nib as *const (), "@@:@@")
        .inst("initWithCoder:", vc_init_coder as *const (), "@@:@")
        .inst("view", vc_view as *const (), "@@:")
        .inst("setView:", vc_set_view as *const (), "v@:@")
        .inst("viewIfLoaded", vc_view_if_loaded as *const (), "@@:")
        .inst("isViewLoaded", vc_loaded as *const (), "B@:")
        .inst("loadView", vc_load_view as *const (), "v@:")
        .inst("loadViewIfNeeded", vc_load_if_needed as *const (), "v@:")
        .inst("viewDidLoad", nop as *const (), "v@:")
        .inst("viewWillAppear", nop as *const (), "v@:")
        .inst("viewDidAppear", nop as *const (), "v@:")
        .inst("viewWillDisappear", nop as *const (), "v@:")
        .inst("viewDidDisappear", nop as *const (), "v@:")
        .inst("viewWillLayout", nop as *const (), "v@:")
        .inst("viewDidLayout", nop as *const (), "v@:")
        .inst("updateViewConstraints", nop as *const (), "v@:")
        .inst("nibName", vc_nib_name as *const (), "@@:")
        .inst("nibBundle", vc_nib_bundle as *const (), "@@:")
        .inst("storyboard", vc_storyboard as *const (), "@@:")
        .inst("setStoryboard:", vc_set_storyboard as *const (), "v@:@")
        .inst("identifier", vc_ident as *const (), "@@:")
        .inst("setIdentifier:", vc_set_ident as *const (), "v@:@")
        .inst("title", vc_title as *const (), "@@:")
        .inst("setTitle:", vc_set_title as *const (), "v@:@")
        .inst("representedObject", vc_repr as *const (), "@@:")
        .inst("setRepresentedObject:", vc_set_repr as *const (), "v@:@")
        .inst("parentViewController", vc_parent as *const (), "@@:")
        .inst("childViewControllers", vc_children as *const (), "@@:")
        .inst("setChildViewControllers:", vc_set_children as *const (), "v@:@")
        .inst("addChildViewController:", vc_add_child as *const (), "v@:@")
        .inst("insertChildViewController:atIndex:", vc_insert_child as *const (), "v@:@q")
        .inst("removeChildViewControllerAtIndex:", vc_remove_child_at as *const (), "v@:q")
        .inst("removeFromParentViewController", vc_remove_from_parent as *const (), "v@:")
        .inst("preferredContentSize", vc_pref_size as *const (), "{CGSize=dd}@:")
        .inst("setPreferredContentSize:", vc_set_pref_size as *const (), "v@:{CGSize=dd}");

    let _ = sub("NSSplitView", "NSView")
        .inst("initWithCoder:", sv_init_coder as *const (), "@@:@")
        .inst("isFlipped", ret_yes as *const (), "B@:")
        .inst("drawRect:", sv_draw_rect as *const (), "v@:{CGRect=dddd}")
        .inst("delegate", sv_delegate as *const (), "@@:")
        .inst("setDelegate:", sv_set_delegate as *const (), "v@:@")
        .inst("isVertical", sv_vertical as *const (), "B@:")
        .inst("setVertical:", sv_set_vertical as *const (), "v@:B")
        .inst("dividerStyle", sv_divider_style as *const (), "q@:")
        .inst("setDividerStyle:", sv_set_divider_style as *const (), "v@:q")
        .inst("dividerThickness", sv_divider_thickness as *const (), "d@:")
        .inst("adjustSubviews", sv_adjust_subviews as *const (), "v@:")
        .inst("layout", sv_adjust_subviews as *const (), "v@:")
        .inst("resizeSubviewsWithOldSize:", sv_resize_subs as *const (), "v@:{CGSize=dd}")
        .inst("setPosition:ofDividerAtIndex:", sv_set_position as *const (), "v@:dq")
        .inst("isSubviewCollapsed:", sv_is_sub_collapsed as *const (), "B@:@")
        .inst("holdingPriorityForSubviewAtIndex:", sv_holding as *const (), "f@:q")
        .inst("setHoldingPriority:forSubviewAtIndex:", sv_set_holding as *const (), "v@:fq")
        .inst("arrangedSubviews", sv_arranged as *const (), "@@:")
        .inst("addArrangedSubview:", sv_add_arranged as *const (), "v@:@")
        .inst("insertArrangedSubview:atIndex:", sv_insert_arranged as *const (), "v@:@q")
        .inst("removeArrangedSubview:", sv_remove_arranged as *const (), "v@:@")
        .inst("arrangesAllSubviews", ret_yes as *const (), "B@:")
        .inst("setArrangesAllSubviews:", nop1 as *const (), "v@:B");

    let _ = root("NSSplitViewItem")
        .meta("splitViewItemWithViewController:", svi_with_vc as *const (), "@@:@")
        .meta("sidebarWithViewController:", svi_with_vc as *const (), "@@:@")
        .meta("contentListWithViewController:", svi_with_vc as *const (), "@@:@")
        .meta("inspectorWithViewController:", svi_with_vc as *const (), "@@:@")
        .inst("initWithCoder:", svi_init_coder as *const (), "@@:@")
        .inst("viewController", svi_vc as *const (), "@@:")
        .inst("setViewController:", svi_set_vc as *const (), "v@:@")
        .inst("behavior", svi_behavior as *const (), "q@:")
        .inst("isCollapsed", svi_collapsed as *const (), "B@:")
        .inst("setCollapsed:", svi_set_collapsed as *const (), "v@:B")
        .inst("canCollapse", svi_can_collapse as *const (), "B@:")
        .inst("setCanCollapse:", svi_set_can_collapse as *const (), "v@:B")
        .inst("holdingPriority", svi_holding as *const (), "f@:")
        .inst("setHoldingPriority:", svi_set_holding as *const (), "v@:f")
        .inst("minimumThickness", svi_min as *const (), "d@:")
        .inst("setMinimumThickness:", svi_set_min as *const (), "v@:d")
        .inst("maximumThickness", svi_max as *const (), "d@:")
        .inst("setMaximumThickness:", svi_set_max as *const (), "v@:d")
        .inst("titlebarSeparatorStyle", svi_sep as *const (), "q@:")
        .inst("setTitlebarSeparatorStyle:", svi_set_sep as *const (), "v@:q");

    let _ = sub("NSSplitViewController", "NSViewController")
        .inst("initWithCoder:", svc_init_coder as *const (), "@@:@")
        .inst("loadView", svc_load_view as *const (), "v@:")
        .inst("splitView", svc_split_view as *const (), "@@:")
        .inst("setSplitView:", svc_set_split_view as *const (), "v@:@")
        .inst("splitViewItems", svc_items as *const (), "@@:")
        .inst("setSplitViewItems:", svc_set_items as *const (), "v@:@")
        .inst("addSplitViewItem:", svc_add_item as *const (), "v@:@")
        .inst("insertSplitViewItem:atIndex:", svc_insert_item as *const (), "v@:@q")
        .inst("removeSplitViewItem:", svc_remove_item as *const (), "v@:@")
        .inst("splitViewItemForViewController:", svc_item_for_vc as *const (), "@@:@")
        .inst("minimumThicknessForInlineSidebars", fv_zero_f as *const (), "d@:")
        .inst("setMinimumThicknessForInlineSidebars:", nop1 as *const (), "v@:d");

    let _ = root("NSToolbar")
        .inst("initWithIdentifier:", tb_init_id as *const (), "@@:@")
        .inst("initWithCoder:", tb_init_coder as *const (), "@@:@")
        .inst("identifier", tb_ident as *const (), "@@:")
        .inst("delegate", tb_delegate as *const (), "@@:")
        .inst("setDelegate:", tb_set_delegate as *const (), "v@:@")
        .inst("items", tb_items as *const (), "@@:")
        .inst("visibleItems", tb_items as *const (), "@@:")
        .inst("isVisible", tb_visible as *const (), "B@:")
        .inst("setVisible:", tb_set_visible as *const (), "v@:B")
        .inst("displayMode", tb_display_mode as *const (), "Q@:")
        .inst("setDisplayMode:", tb_set_display_mode as *const (), "v@:Q")
        .inst("sizeMode", tb_size_mode as *const (), "Q@:")
        .inst("setSizeMode:", tb_set_size_mode as *const (), "v@:Q")
        .inst("allowsUserCustomization", ret_no as *const (), "B@:")
        .inst("setAllowsUserCustomization:", nop1 as *const (), "v@:B")
        .inst("autosavesConfiguration", ret_no as *const (), "B@:")
        .inst("setAutosavesConfiguration:", nop1 as *const (), "v@:B")
        .inst("showsBaselineSeparator", tb_shows_sep as *const (), "B@:")
        .inst("setShowsBaselineSeparator:", tb_set_shows_sep as *const (), "v@:B")
        .inst("centeredItemIdentifier", tb_centered_id as *const (), "@@:")
        .inst("setCenteredItemIdentifier:", tb_set_centered_id as *const (), "v@:@")
        .inst("selectedItemIdentifier", tb_selected_id as *const (), "@@:")
        .inst("setSelectedItemIdentifier:", tb_set_selected_id as *const (), "v@:@")
        .inst("validateVisibleItems", nop as *const (), "v@:")
        .inst("insertItemWithItemIdentifier:atIndex:", tb_insert_item as *const (), "v@:@q")
        .inst("removeItemAtIndex:", tb_remove_item as *const (), "v@:q");

    let _ = root("NSToolbarItem")
        .inst("initWithItemIdentifier:", tbi_init_id as *const (), "@@:@")
        .inst("initWithCoder:", tbi_init_coder as *const (), "@@:@")
        .inst("itemIdentifier", tbi_ident as *const (), "@@:")
        .inst("label", tbi_label as *const (), "@@:")
        .inst("setLabel:", tbi_set_label as *const (), "v@:@")
        .inst("paletteLabel", tbi_label as *const (), "@@:")
        .inst("setPaletteLabel:", nop1 as *const (), "v@:@")
        .inst("title", tbi_title as *const (), "@@:")
        .inst("setTitle:", tbi_set_title as *const (), "v@:@")
        .inst("toolTip", ret_zero as *const (), "@@:")
        .inst("setToolTip:", nop1 as *const (), "v@:@")
        .inst("view", tbi_view as *const (), "@@:")
        .inst("setView:", tbi_set_view as *const (), "v@:@")
        .inst("image", tbi_image as *const (), "@@:")
        .inst("setImage:", tbi_set_image as *const (), "v@:@")
        .inst("target", tbi_target as *const (), "@@:")
        .inst("setTarget:", tbi_set_target as *const (), "v@:@")
        .inst("action", tbi_action as *const (), ":@:")
        .inst("setAction:", tbi_set_action as *const (), "v@::")
        .inst("isEnabled", tbi_enabled as *const (), "B@:")
        .inst("setEnabled:", tbi_set_enabled as *const (), "v@:B")
        .inst("isBordered", tbi_bordered as *const (), "B@:")
        .inst("setBordered:", tbi_set_bordered as *const (), "v@:B")
        .inst("minSize", tbi_min_size as *const (), "{CGSize=dd}@:")
        .inst("setMinSize:", tbi_set_min_size as *const (), "v@:{CGSize=dd}")
        .inst("maxSize", tbi_max_size as *const (), "{CGSize=dd}@:")
        .inst("setMaxSize:", tbi_set_max_size as *const (), "v@:{CGSize=dd}")
        .inst("isNavigational", tbi_nav as *const (), "B@:")
        .inst("setNavigational:", tbi_set_nav as *const (), "v@:B")
        .inst("tag", tbi_tag as *const (), "q@:")
        .inst("setTag:", tbi_set_tag as *const (), "v@:q")
        .inst("visibilityPriority", ret_zero as *const (), "q@:")
        .inst("setVisibilityPriority:", nop1 as *const (), "v@:q")
        .inst("menuFormRepresentation", ret_zero as *const (), "@@:")
        .inst("setMenuFormRepresentation:", nop1 as *const (), "v@:@")
        .inst("toolbar", tbi_toolbar as *const (), "@@:")
        .inst("autovalidates", ret_yes as *const (), "B@:")
        .inst("setAutovalidates:", nop1 as *const (), "v@:B")
        .inst("validate", nop as *const (), "v@:");

    let _ = sub("NSToolbarFlexibleSpaceItem", "NSToolbarItem");
    let _ = sub("NSToolbarSpaceItem", "NSToolbarItem");
    let _ = sub("NSToolbarItemGroup", "NSToolbarItem")
        .inst("subitems", tbi_subitems as *const (), "@@:")
        .inst("setSubitems:", tbi_set_subitems as *const (), "v@:@")
        .inst("selectedIndex", tbi_sel_index as *const (), "q@:")
        .inst("setSelectedIndex:", tbi_set_sel_index as *const (), "v@:q")
        .inst("selectionMode", ret_zero as *const (), "q@:")
        .inst("setSelectionMode:", nop1 as *const (), "v@:q");
    let _ = sub("NSSearchToolbarItem", "NSToolbarItem")
        .inst("searchField", tbi_search_field as *const (), "@@:")
        .inst("setSearchField:", tbi_set_view as *const (), "v@:@")
        .inst("resignsFirstResponderWithCancel", ret_yes as *const (), "B@:")
        .inst("setResignsFirstResponderWithCancel:", nop1 as *const (), "v@:B")
        .inst("preferredWidthForSearchField", tbi_pref_search_w as *const (), "d@:")
        .inst("setPreferredWidthForSearchField:", nop1 as *const (), "v@:d");
    let _ = sub("NSTrackingSeparatorToolbarItem", "NSToolbarItem")
        .meta("trackingSeparatorToolbarItemWithIdentifier:splitView:dividerIndex:", tbi_tracking_sep as *const (), "@@:@@q")
        .inst("splitView", ret_zero as *const (), "@@:")
        .inst("setSplitView:", nop1 as *const (), "v@:@")
        .inst("dividerIndex", ret_zero as *const (), "q@:")
        .inst("setDividerIndex:", nop1 as *const (), "v@:q");

    let _ = sub("OBToolbarView", "NSView")
        .inst("isFlipped", ret_yes as *const (), "B@:")
        .inst("drawRect:", ob_tbv_draw as *const (), "v@:{CGRect=dddd}")
        .inst("mouseDown:", ob_tbv_mouse_down as *const (), "v@:@");
}

unsafe extern "C" fn ret_no1(_: u64, _: u64, _: u64) -> u64 { 0 }
unsafe extern "C" fn ret_no2(_: u64, _: u64, _: u64, _: u64) -> u64 { 0 }
unsafe extern "C" fn ret_zero2(_: u64, _: u64, _: u64, _: u64) -> u64 { 0 }
unsafe extern "C" fn empty_arr(_: u64, _: u64) -> u64 { empty_array() }
unsafe extern "C" fn fv_zero_f(_: u64, _: u64) -> f64 { 0.0 }
unsafe extern "C" fn fv_identity(_: u64, _: u64, r: NSRect, _: u64) -> NSRect { r }
unsafe extern "C" fn c_identity(_: u64, _: u64, r: NSRect, _: u64) -> NSRect { r }
unsafe extern "C" fn w_identity_r(_: u64, _: u64, r: NSRect) -> NSRect { r }
unsafe extern "C" fn c_min_width(_: u64, _: u64, _: u64, _: u64) -> f64 { 100.0 }
unsafe extern "C" fn c_numbers(_: u64, _: u64, _: u64) -> u64 {
    let nums: Vec<u64> = ordered()
        .into_iter()
        .filter(|w| ws(*w).map(|s| s.visible).unwrap_or(false))
        .map(|w| crate::frameworks::corefoundation::cf::bridge::num_i64(number_of(w)) as u64)
        .collect();
    array_of(&nums)
}
unsafe extern "C" fn c_number_at(_: u64, _: u64, p: NSPoint, _below: i64) -> i64 {
    for w in ordered() {
        if let Some(s) = ws(w) {
            if s.visible && contains(s.frame, p) {
                return s.number;
            }
        }
    }
    0
}
unsafe extern "C" fn c_depth(_: u64, _: u64) -> i32 { 0x208 }
unsafe extern "C" fn c_with_vc(cls: u64, _: u64, vc: u64) -> u64 {
    let v = unsafe { objc::msg_send(vc, "view", &[]) };
    let fr = view::frame(v);
    let r = rect(0.0, 0.0, fr.size.width.max(480.0), fr.size.height.max(270.0));
    let w = unsafe { objc::msg_send(cls, "alloc", &[]) };
    let w = unsafe { init_with(w, r, 15, 2, 0) };
    unsafe { objc::msg_send(w, "setContentViewController:", &[vc]) };
    objc::push_autorelease(w);
    w
}

fn frame_view_class(style: u64) -> u64 {
    if style & 1 != 0 { class("NSThemeFrame") } else { class("NSNextStepFrame") }
}

unsafe fn init_with(this: u64, r: NSRect, style: u64, _backing: u64, screen: u64) -> u64 {
    if this == 0 {
        return 0;
    }
    let r = rect(
        r.origin.x,
        r.origin.y,
        if r.size.width.is_finite() && r.size.width > 0.0 { r.size.width } else { 960.0 },
        if r.size.height.is_finite() && r.size.height > 0.0 { r.size.height } else { 720.0 },
    );
    let number = NEXT_NUM.fetch_add(1, Ordering::Relaxed);
    let scale = super::screen::scale_of(screen);
    let Some(w) = ws(this) else { return this };
    w.frame = r;
    w.style = style;
    w.number = number;
    w.scale = scale;
    w.released_when_closed = true;
    w.app_id = bundle_id();
    let fvc = frame_view_class(style);
    let fv = unsafe { objc::msg_send(fvc, "alloc", &[]) };
    let fv = unsafe { send_r(fv, "initWithFrame:", rect(0.0, 0.0, r.size.width, r.size.height)) };
    if let Some(w) = ws(this) {
        w.frame_view = fv;
    }
    view::set_window(fv, this);
    unsafe { objc::msg_send(fv, "setAutoresizesSubviews:", &[0]) };
    let content = unsafe { objc::msg_send(class("NSView"), "alloc", &[]) };
    let content = unsafe { send_r(content, "initWithFrame:", rect(0.0, 0.0, r.size.width, r.size.height)) };
    unsafe { objc::msg_send(this, "setContentView:", &[content]) };
    release_obj(content);
    if let Some(w) = ws(this) {
        w.first = this;
    }
    ALL.lock().unwrap_or_else(|e| e.into_inner()).push(this);
    this
}

unsafe extern "C" fn w_init(this: u64, _: u64) -> u64 {
    unsafe { init_with(this, rect(0.0, 0.0, 480.0, 270.0), 15, 2, 0) }
}
unsafe extern "C" fn w_init_rect(this: u64, _: u64, r: NSRect, style: u64, backing: u64, _defer: u8) -> u64 {
    unsafe { init_with(this, r, style, backing, 0) }
}
unsafe extern "C" fn w_init_screen(this: u64, _: u64, r: NSRect, style: u64, backing: u64, _defer: u8, screen: u64) -> u64 {
    unsafe { init_with(this, r, style, backing, screen) }
}
unsafe extern "C" fn w_init_coder(this: u64, _: u64, _coder: u64) -> u64 {
    unsafe { init_with(this, rect(0.0, 0.0, 480.0, 270.0), 15, 2, 0) }
}
unsafe extern "C" fn p_init_rect(this: u64, _: u64, r: NSRect, style: u64, backing: u64, _defer: u8) -> u64 {
    let t = unsafe { init_with(this, r, style, backing, 0) };
    if let Some(w) = ws(t) {
        w.panel = true;
        w.hides_on_deactivate = true;
        w.released_when_closed = false;
    }
    t
}
unsafe extern "C" fn p_set_floating(this: u64, _: u64, f: u8) {
    if let Some(w) = ws(this) {
        w.floating = f != 0;
        w.level = if f != 0 { 3 } else { 0 };
    }
}
unsafe extern "C" fn w_floating(this: u64, _: u64) -> u64 { yes(ws(this).map(|w| w.floating).unwrap_or(false)) }
unsafe extern "C" fn p_set_bkoin(this: u64, _: u64, f: u8) {
    if let Some(w) = ws(this) { w.becomes_key_only_if_needed = f != 0; }
}
unsafe extern "C" fn p_bkoin(this: u64, _: u64) -> u64 { yes(ws(this).map(|w| w.becomes_key_only_if_needed).unwrap_or(false)) }
unsafe extern "C" fn p_set_works(this: u64, _: u64, f: u8) {
    if let Some(w) = ws(this) { w.works_when_modal = f != 0; }
}
unsafe extern "C" fn w_works_modal(this: u64, _: u64) -> u64 { yes(ws(this).map(|w| w.works_when_modal).unwrap_or(false)) }

static CONTENT_VC: std::sync::LazyLock<Mutex<std::collections::HashMap<u64, u64>>> = std::sync::LazyLock::new(Default::default);
thread_local! {
    static IN_SET_CONTENT_VC: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}
unsafe extern "C" fn w_content(this: u64, _: u64) -> u64 { content_of(this) }
unsafe extern "C" fn w_set_content(this: u64, _: u64, v: u64) {
    let (old, fv, ctrl) = match ws(this) {
        Some(w) => (w.content, w.frame_view, w.controller),
        None => return,
    };
    if !IN_SET_CONTENT_VC.with(|f| f.get()) {
        // Explicit `setContentView:` takes precedence over any nib/storyboard placeholder
        // `contentViewController` so `showWindow:` / `orderWindow:` will not overwrite it.
        CONTENT_VC.lock().unwrap_or_else(|e| e.into_inner()).remove(&this);
        if ctrl != 0 {
            if let Some(c) = wcs(ctrl) {
                c.content_vc = 0;
            }
        }
    }
    if old == v {
        return;
    }
    retain_obj(v);
    if old != 0 {
        view::remove_from_superview(old, true);
    }
    if let Some(w) = ws(this) {
        w.content = v;
    }
    if v != 0 && fv != 0 {
        view::add_subview(fv, v, Some(0));
        unsafe { send_r(v, "setFrame:", content_rect_in_frame(this)) };
        unsafe { objc::msg_send(v, "setAutoresizingMask:", &[18]) };
    }
    release_obj(v);
    let fr = frame_of(this);
    add_dirty(this, rect(0.0, 0.0, fr.size.width, fr.size.height));
}
unsafe extern "C" fn w_content_vc(this: u64, _: u64) -> u64 {
    CONTENT_VC.lock().unwrap_or_else(|e| e.into_inner()).get(&this).copied().unwrap_or(0)
}
unsafe extern "C" fn w_set_content_vc(this: u64, _: u64, vc: u64) {
    retain_obj(vc);
    CONTENT_VC.lock().unwrap_or_else(|e| e.into_inner()).insert(this, vc);
    if vc != 0 {
        let v = unsafe { objc::msg_send(vc, "view", &[]) };
        let fr = view::frame(v);
        if fr.size.width > 0.0 && fr.size.height > 0.0 {
            let wf = frame_of(this);
            let add_th = if ws(this).map(|w| w.style & (1 << 15) != 0).unwrap_or(false) {
                0.0
            } else {
                toolbar_height(this)
            };
            let nh = fr.size.height + add_th;
            set_frame(this, rect(wf.origin.x, wf.origin.y + wf.size.height - nh, fr.size.width, nh), false, false);
        }
        IN_SET_CONTENT_VC.with(|f| f.set(true));
        unsafe { objc::msg_send(this, "setContentView:", &[v]) };
        IN_SET_CONTENT_VC.with(|f| f.set(false));
        unsafe { objc::msg_send(v, "setNextResponder:", &[vc]) };
        unsafe { objc::msg_send(vc, "setNextResponder:", &[this]) };
        sync_window_toolbar(this);
    }
}
unsafe extern "C" fn w_content_layout(this: u64, _: u64) -> NSRect {
    content_rect_in_frame(this)
}
unsafe extern "C" fn w_title(this: u64, _: u64) -> u64 { ns(&ws(this).map(|w| w.title.clone()).unwrap_or_default()) }
unsafe extern "C" fn w_set_title(this: u64, _: u64, t: u64) {
    let t = text(t);
    let changed = match ws(this) {
        Some(w) => {
            let c = w.title != t;
            w.title = t;
            c
        }
        None => false,
    };
    if changed {
        let sid = surface_of(this);
        if sid != 0 {
            backend::update(sid, &surface_info(this));
        }
    }
}
unsafe extern "C" fn w_subtitle(this: u64, _: u64) -> u64 { ns(&ws(this).map(|w| w.subtitle.clone()).unwrap_or_default()) }
unsafe extern "C" fn w_set_subtitle(this: u64, _: u64, t: u64) {
    if let Some(w) = ws(this) { w.subtitle = text(t); }
}
unsafe extern "C" fn w_set_title_file(this: u64, s: u64, path: u64) {
    let p = text(path);
    let name = p.rsplit('/').next().unwrap_or(&p).to_string();
    unsafe { w_set_title(this, s, ns(&name)) };
    unsafe { w_set_repr_file(this, s, path) };
}
unsafe extern "C" fn w_repr_url(this: u64, _: u64) -> u64 { ws(this).map(|w| w.represented_url).unwrap_or(0) }
unsafe extern "C" fn w_set_repr_url(this: u64, _: u64, u: u64) {
    retain_obj(u);
    if let Some(w) = ws(this) { w.represented_url = u; }
}
unsafe extern "C" fn w_repr_file(this: u64, _: u64) -> u64 {
    let f = ws(this).map(|w| w.represented_filename).unwrap_or(0);
    if f != 0 { f } else { ns("") }
}
unsafe extern "C" fn w_set_repr_file(this: u64, _: u64, f: u64) {
    let f = if f != 0 { unsafe { objc::msg_send(f, "copy", &[]) } } else { 0 };
    if let Some(w) = ws(this) { w.represented_filename = f; }
}
unsafe extern "C" fn w_make_key_front(this: u64, _: u64, _: u64) {
    super::app::activate_for_window();
    unsafe { objc::msg_send(this, "orderWindow:relativeTo:", &[1, 0]) };
    if unsafe { objc::msg_send(this, "canBecomeKeyWindow", &[]) } != 0 {
        unsafe { objc::msg_send(this, "makeKeyWindow", &[]) };
        if unsafe { objc::msg_send(this, "canBecomeMainWindow", &[]) } != 0 {
            unsafe { objc::msg_send(this, "makeMainWindow", &[]) };
        }
    }
}
unsafe extern "C" fn w_order_front(this: u64, _: u64, _: u64) {
    unsafe { objc::msg_send(this, "orderWindow:relativeTo:", &[1, 0]) };
}
unsafe extern "C" fn w_order_front_regardless(this: u64, _: u64) {
    unsafe { objc::msg_send(this, "orderWindow:relativeTo:", &[1, 0]) };
}
unsafe extern "C" fn w_order_out(this: u64, _: u64, _: u64) {
    unsafe { objc::msg_send(this, "orderWindow:relativeTo:", &[0, 0]) };
}
unsafe extern "C" fn w_order_window(this: u64, _: u64, place: i64, _rel: i64) {
    if place != 0 {
        let ctrl = ws(this).map(|w| w.controller).unwrap_or(0);
        if ctrl != 0 && unsafe { objc::msg_send(this, "contentViewController", &[]) } == 0 {
            let cvc = wcs(ctrl).map(|c| c.content_vc).unwrap_or(0);
            if cvc != 0 {
                unsafe { objc::msg_send(this, "setContentViewController:", &[cvc]) };
            }
        }
    }
    if place == 0 { order_out(this) } else { order_front(this, false) }
}
unsafe extern "C" fn w_close(this: u64, _: u64) { close_window(this); }
unsafe extern "C" fn w_perform_close(this: u64, _: u64, _sender: u64) {
    let d = ws(this).map(|w| w.delegate).unwrap_or(0);
    if d != 0 && responds(d, "windowShouldClose:") && unsafe { objc::msg_send(d, "windowShouldClose:", &[this]) } & 0xff == 0 {
        return;
    }
    if d == 0 || !responds(d, "windowShouldClose:") {
        if responds(this, "windowShouldClose:") && unsafe { objc::msg_send(this, "windowShouldClose:", &[this]) } & 0xff == 0 {
            return;
        }
    }
    unsafe { objc::msg_send(this, "close", &[]) };
}
unsafe extern "C" fn w_miniaturize(this: u64, _: u64, _: u64) {
    let d = ws(this).map(|w| w.delegate).unwrap_or(0);
    notify(d, "windowWillMiniaturize:", "NSWindowWillMiniaturizeNotification", this);
    if let Some(w) = ws(this) { w.mini = true; }
    backend::minimize(surface_of(this));
    notify(d, "windowDidMiniaturize:", "NSWindowDidMiniaturizeNotification", this);
}
unsafe extern "C" fn w_deminiaturize(this: u64, _: u64, _: u64) {
    if let Some(w) = ws(this) { w.mini = false; }
    let d = ws(this).map(|w| w.delegate).unwrap_or(0);
    notify(d, "windowDidDeminiaturize:", "NSWindowDidDeminiaturizeNotification", this);
}
unsafe extern "C" fn w_is_mini(this: u64, _: u64) -> u64 { yes(ws(this).map(|w| w.mini).unwrap_or(false)) }
unsafe extern "C" fn w_is_miniaturizable(this: u64, _: u64) -> u64 { yes(ws(this).map(|w| w.style & 4 != 0).unwrap_or(false)) }
unsafe extern "C" fn w_zoom(this: u64, _: u64, _: u64) {
    let z = !ws(this).map(|w| w.zoomed).unwrap_or(false);
    if let Some(w) = ws(this) { w.zoomed = z; }
    backend::set_maximized(surface_of(this), z);
}
unsafe extern "C" fn w_is_zoomed(this: u64, _: u64) -> u64 { yes(ws(this).map(|w| w.zoomed).unwrap_or(false)) }
unsafe extern "C" fn w_is_resizable(this: u64, _: u64) -> u64 { yes(ws(this).map(|w| w.style & 8 != 0).unwrap_or(false)) }
unsafe extern "C" fn w_is_closable(this: u64, _: u64) -> u64 { yes(ws(this).map(|w| w.style & 2 != 0).unwrap_or(false)) }
unsafe extern "C" fn w_toggle_full(this: u64, _: u64, _: u64) {
    let f = !ws(this).map(|w| w.fullscreen).unwrap_or(false);
    let sid = surface_of(this);
    if sid != 0 && backend::is_real() {
        backend::set_fullscreen(sid, f);
    } else {
        let scr = super::screen::frame_of(0);
        let target = if f { (scr.size.width as i32, scr.size.height as i32) } else { (frame_of(this).size.width as i32, frame_of(this).size.height as i32) };
        on_configure(this, target.0, target.1, f, false, false);
    }
}
unsafe extern "C" fn w_set_frame(this: u64, _: u64, r: NSRect, display: u8) { set_frame(this, r, display != 0, false); }
unsafe extern "C" fn w_set_frame_anim(this: u64, _: u64, r: NSRect, display: u8, _anim: u8) { set_frame(this, r, display != 0, false); }
unsafe extern "C" fn w_set_origin(this: u64, _: u64, p: NSPoint) {
    let f = frame_of(this);
    set_frame(this, rect(p.x, p.y, f.size.width, f.size.height), false, false);
}
unsafe extern "C" fn w_set_top_left(this: u64, _: u64, p: NSPoint) {
    let f = frame_of(this);
    set_frame(this, rect(p.x, p.y - f.size.height, f.size.width, f.size.height), false, false);
}
unsafe extern "C" fn w_cascade(this: u64, s: u64, p: NSPoint) -> NSPoint {
    if p.x != 0.0 || p.y != 0.0 {
        unsafe { w_set_top_left(this, s, p) };
    }
    let f = frame_of(this);
    point(f.origin.x + 20.0, f.origin.y + f.size.height - 20.0)
}
unsafe extern "C" fn w_frame(this: u64, _: u64) -> NSRect { frame_of(this) }
unsafe extern "C" fn w_set_content_size(this: u64, _: u64, s: NSSize) {
    let f = frame_of(this);
    set_frame(this, rect(f.origin.x, f.origin.y + f.size.height - s.height, s.width, s.height), true, false);
}
unsafe extern "C" fn w_constrain(_: u64, _: u64, r: NSRect, _: u64) -> NSRect { r }
unsafe extern "C" fn w_set_min(this: u64, _: u64, s: NSSize) {
    if let Some(w) = ws(this) { w.min = s; }
    let sid = surface_of(this);
    if sid != 0 { backend::update(sid, &surface_info(this)); }
}
unsafe extern "C" fn w_set_max(this: u64, _: u64, s: NSSize) {
    if let Some(w) = ws(this) { w.max = s; }
    let sid = surface_of(this);
    if sid != 0 { backend::update(sid, &surface_info(this)); }
}
unsafe extern "C" fn w_min(this: u64, _: u64) -> NSSize { ws(this).map(|w| w.min).unwrap_or(size(0.0, 0.0)) }
unsafe extern "C" fn w_max(this: u64, _: u64) -> NSSize { ws(this).map(|w| w.max).unwrap_or(size(f64::MAX, f64::MAX)) }
unsafe extern "C" fn w_set_cmin(this: u64, _: u64, s: NSSize) {
    if let Some(w) = ws(this) { w.content_min = s; }
    let sid = surface_of(this);
    if sid != 0 { backend::update(sid, &surface_info(this)); }
}
unsafe extern "C" fn w_set_cmax(this: u64, _: u64, s: NSSize) {
    if let Some(w) = ws(this) { w.content_max = s; }
    let sid = surface_of(this);
    if sid != 0 { backend::update(sid, &surface_info(this)); }
}
unsafe extern "C" fn w_cmin(this: u64, _: u64) -> NSSize { ws(this).map(|w| w.content_min).unwrap_or(size(0.0, 0.0)) }
unsafe extern "C" fn w_cmax(this: u64, _: u64) -> NSSize { ws(this).map(|w| w.content_max).unwrap_or(size(f64::MAX, f64::MAX)) }
unsafe extern "C" fn w_set_aspect(this: u64, _: u64, s: NSSize) {
    if let Some(w) = ws(this) { w.content_aspect = s; }
}
unsafe extern "C" fn w_aspect(this: u64, _: u64) -> NSSize { ws(this).map(|w| w.content_aspect).unwrap_or(size(0.0, 0.0)) }
unsafe extern "C" fn w_set_incr(this: u64, _: u64, s: NSSize) {
    if let Some(w) = ws(this) { w.resize_increments = s; }
}
unsafe extern "C" fn w_incr(this: u64, _: u64) -> NSSize { ws(this).map(|w| w.resize_increments).unwrap_or(size(1.0, 1.0)) }
unsafe extern "C" fn w_scale(this: u64, _: u64) -> f64 { scale_of(this) }
unsafe extern "C" fn w_screen(this: u64, _: u64) -> u64 { super::screen::screen_for_rect(frame_of(this)) }
unsafe extern "C" fn w_set_del(this: u64, _: u64, d: u64) {
    if let Some(w) = ws(this) { w.delegate = d; }
}
unsafe extern "C" fn w_del(this: u64, _: u64) -> u64 { ws(this).map(|w| w.delegate).unwrap_or(0) }
unsafe extern "C" fn w_set_released(this: u64, _: u64, f: u8) {
    if let Some(w) = ws(this) { w.released_when_closed = f != 0; }
}
unsafe extern "C" fn w_released(this: u64, _: u64) -> u64 { yes(ws(this).map(|w| w.released_when_closed).unwrap_or(true)) }
unsafe extern "C" fn w_vis(this: u64, _: u64) -> u64 { yes(ws(this).map(|w| w.visible).unwrap_or(false)) }
unsafe extern "C" fn w_occlusion(this: u64, _: u64) -> u64 {
    if ws(this).map(|w| w.visible && w.occlusion_visible && !w.mini).unwrap_or(false) { 1 << 1 } else { 0 }
}
unsafe extern "C" fn w_display_link(_this: u64, _: u64, target: u64, sel: u64) -> u64 {
    crate::frameworks::quartzcore::anim::create_display_link(target, sel)
}
unsafe extern "C" fn w_is_key(this: u64, _: u64) -> u64 { yes(ws(this).map(|w| w.key).unwrap_or(false)) }
unsafe extern "C" fn w_is_main(this: u64, _: u64) -> u64 { yes(ws(this).map(|w| w.main).unwrap_or(false)) }
unsafe extern "C" fn w_can_key(this: u64, _: u64) -> u64 {
    // Borderless windows cannot become key unless a subclass says so (AppKit rule).
    yes(ws(this).map(|w| w.style & 1 != 0 || w.panel).unwrap_or(false))
}
unsafe extern "C" fn w_can_main(this: u64, _: u64) -> u64 {
    yes(ws(this).map(|w| w.visible && w.style & 1 != 0 && !w.panel).unwrap_or(false))
}
unsafe extern "C" fn w_make_key(this: u64, _: u64) { become_key(this); }
unsafe extern "C" fn w_make_main(this: u64, _: u64) {
    let old = main_window();
    if old == this {
        return;
    }
    if old != 0 {
        unsafe { objc::msg_send(old, "resignMainWindow", &[]) };
    }
    if let Some(w) = ws(this) { w.main = true; }
    unsafe { objc::msg_send(this, "becomeMainWindow", &[]) };
    let d = ws(this).map(|w| w.delegate).unwrap_or(0);
    notify(d, "windowDidBecomeMain:", "NSWindowDidBecomeMainNotification", this);
}
unsafe extern "C" fn w_resign_key(this: u64, _: u64) {
    let was = ws(this).map(|w| w.key).unwrap_or(false);
    if let Some(w) = ws(this) { w.key = false; }
    if was {
        let d = ws(this).map(|w| w.delegate).unwrap_or(0);
        notify(d, "windowDidResignKey:", "NSWindowDidResignKeyNotification", this);
        add_dirty(this, rect(0.0, 0.0, frame_of(this).size.width, frame_of(this).size.height));
    }
}
unsafe extern "C" fn w_resign_main(this: u64, _: u64) {
    let was = ws(this).map(|w| w.main).unwrap_or(false);
    if let Some(w) = ws(this) { w.main = false; }
    if was {
        let d = ws(this).map(|w| w.delegate).unwrap_or(0);
        notify(d, "windowDidResignMain:", "NSWindowDidResignMainNotification", this);
    }
}
unsafe extern "C" fn w_set_level(this: u64, _: u64, l: i64) {
    let changed = ws(this).map(|w| {
        let prev = w.level;
        w.level = l;
        (prev >= 3) != (l >= 3) && w.surface != 0
    }).unwrap_or(false);
    if changed {
        if let Some(surf) = ws(this).map(|w| w.surface) {
            backend::update(surf, &surface_info(this));
        }
    }
}
unsafe extern "C" fn w_level(this: u64, _: u64) -> i64 { ws(this).map(|w| w.level).unwrap_or(0) }
unsafe extern "C" fn w_set_opaque(this: u64, _: u64, f: u8) {
    if let Some(w) = ws(this) { w.opaque = f != 0; }
}
unsafe extern "C" fn w_opaque(this: u64, _: u64) -> u64 { yes(ws(this).map(|w| w.opaque).unwrap_or(true)) }
unsafe extern "C" fn w_set_shadow(this: u64, _: u64, f: u8) {
    if let Some(w) = ws(this) { w.has_shadow = f != 0; }
}
unsafe extern "C" fn w_shadow(this: u64, _: u64) -> u64 { yes(ws(this).map(|w| w.has_shadow).unwrap_or(true)) }
unsafe extern "C" fn w_set_bg(this: u64, _: u64, c: u64) {
    retain_obj(c);
    if let Some(w) = ws(this) {
        let old = w.background;
        w.background = c;
        release_obj(old);
    }
    let f = frame_of(this);
    add_dirty(this, rect(0.0, 0.0, f.size.width, f.size.height));
}
unsafe extern "C" fn w_bg(this: u64, _: u64) -> u64 {
    let c = ws(this).map(|w| w.background).unwrap_or(0);
    if c != 0 { c } else { graphics::window_background_color() }
}
unsafe extern "C" fn w_set_alpha(this: u64, _: u64, a: f64) {
    if let Some(w) = ws(this) { w.alpha = a; }
}
unsafe extern "C" fn w_alpha(this: u64, _: u64) -> f64 { ws(this).map(|w| w.alpha).unwrap_or(1.0) }
unsafe extern "C" fn w_set_movable(this: u64, _: u64, f: u8) {
    if let Some(w) = ws(this) { w.movable = f != 0; }
}
unsafe extern "C" fn w_movable(this: u64, _: u64) -> u64 { yes(ws(this).map(|w| w.movable).unwrap_or(true)) }
unsafe extern "C" fn w_in_live_resize(this: u64, _: u64) -> u64 { yes(is_in_live_resize(this)) }
unsafe extern "C" fn w_set_movable_bg(this: u64, _: u64, f: u8) {
    if let Some(w) = ws(this) { w.movable_by_bg = f != 0; }
}
unsafe extern "C" fn w_movable_bg(this: u64, _: u64) -> u64 { yes(ws(this).map(|w| w.movable_by_bg).unwrap_or(false)) }
unsafe extern "C" fn w_drag(this: u64, _: u64, _ev: u64) { backend::begin_move(surface_of(this)); }
unsafe extern "C" fn w_set_tb(this: u64, _: u64, f: u8) {
    if let Some(w) = ws(this) { w.titlebar_transparent = f != 0; }
}
unsafe extern "C" fn w_tb(this: u64, _: u64) -> u64 { yes(ws(this).map(|w| w.titlebar_transparent).unwrap_or(false)) }
unsafe extern "C" fn w_set_title_vis(this: u64, _: u64, v: i64) {
    if let Some(w) = ws(this) { w.title_visibility = v; }
}
unsafe extern "C" fn w_title_vis(this: u64, _: u64) -> i64 { ws(this).map(|w| w.title_visibility).unwrap_or(0) }
unsafe extern "C" fn w_std_button(this: u64, _: u64, kind: u64) -> u64 {
    // Window buttons are drawn by the compositor; hand out hidden placeholder buttons that
    // remember their frame so layout code works.
    static BUTTONS: std::sync::LazyLock<Mutex<std::collections::HashMap<(u64, u64), u64>>> = std::sync::LazyLock::new(Default::default);
    let mut g = BUTTONS.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(b) = g.get(&(this, kind)) {
        return *b;
    }
    let cls = match kind {
        0 => class("_NSThemeCloseWidget"),
        2 => class("_NSThemeZoomWidget"),
        _ => class("_NSThemeWidget"),
    };
    let b = unsafe { objc::msg_send(cls, "alloc", &[]) };
    let b = unsafe { send_r(b, "initWithFrame:", rect(7.0 + 20.0 * kind as f64, 0.0, 14.0, 16.0)) };
    unsafe { objc::msg_send(b, "setHidden:", &[1]) };
    g.insert((this, kind), b);
    b
}
unsafe extern "C" fn w_set_style(this: u64, _: u64, s: u64) {
    let old = ws(this).map(|w| w.style).unwrap_or(0);
    if let Some(w) = ws(this) { w.style = s; }
    if (old ^ s) & (1 << 14) != 0 {
        let f = s & (1 << 14) != 0;
        if let Some(w) = ws(this) { w.fullscreen = f; }
    }
    let sid = surface_of(this);
    if sid != 0 { backend::update(sid, &surface_info(this)); }
}
unsafe extern "C" fn w_style(this: u64, _: u64) -> u64 {
    ws(this).map(|w| if w.fullscreen { w.style | (1 << 14) } else { w.style }).unwrap_or(0)
}
unsafe extern "C" fn w_set_coll(this: u64, _: u64, c: u64) {
    if let Some(w) = ws(this) { w.collection = c; }
}
unsafe extern "C" fn w_coll(this: u64, _: u64) -> u64 { ws(this).map(|w| w.collection).unwrap_or(0) }
unsafe extern "C" fn w_number(this: u64, _: u64) -> i64 {
    // AppKit reports -1 until the window has a window-server window (first shown).
    ws(this).map(|w| w.number).unwrap_or(-1)
}
unsafe extern "C" fn w_set_moved(this: u64, _: u64, f: u8) {
    if let Some(w) = ws(this) { w.accepts_mouse_moved = f != 0; }
}
unsafe extern "C" fn w_moved(this: u64, _: u64) -> u64 { yes(ws(this).map(|w| w.accepts_mouse_moved).unwrap_or(false)) }
unsafe extern "C" fn w_set_ignore(this: u64, _: u64, f: u8) {
    if let Some(w) = ws(this) { w.ignores_mouse = f != 0; }
}
unsafe extern "C" fn w_ignore(this: u64, _: u64) -> u64 { yes(ws(this).map(|w| w.ignores_mouse).unwrap_or(false)) }
unsafe extern "C" fn w_display(this: u64, _: u64) {
    let f = frame_of(this);
    if let Some(w) = ws(this) {
        w.dirty = rect(0.0, 0.0, f.size.width, f.size.height);
    }
    display_now(this);
}
unsafe extern "C" fn w_display_if(this: u64, _: u64) {
    if ws(this).map(|w| w.needs_display || !w.drawn_once).unwrap_or(false) {
        display_now(this);
    }
}
unsafe extern "C" fn w_set_views_need(this: u64, _: u64, f: u8) {
    if f != 0 {
        let fr = frame_of(this);
        add_dirty(this, rect(0.0, 0.0, fr.size.width, fr.size.height));
    }
}
unsafe extern "C" fn w_views_need(this: u64, _: u64) -> u64 { yes(ws(this).map(|w| w.needs_display).unwrap_or(false)) }
unsafe extern "C" fn w_autodisplay(this: u64, _: u64) -> u64 { yes(ws(this).map(|w| w.autodisplay).unwrap_or(true)) }
unsafe extern "C" fn w_set_autodisplay(this: u64, _: u64, f: u8) {
    if let Some(w) = ws(this) { w.autodisplay = f != 0; }
}
unsafe extern "C" fn w_gfx(this: u64, _: u64) -> u64 {
    let ctx = backing_context(this);
    graphics::context_object(ctx, false)
}
unsafe extern "C" fn w_set_toolbar(this: u64, _: u64, t: u64) {
    retain_obj(t);
    let old = ws(this).map(|w| std::mem::replace(&mut w.toolbar, t)).unwrap_or(0);
    if old != 0 && old != t {
        if let Some(os) = tbs(old) {
            if os.bar_view != 0 {
                view::remove_from_superview(os.bar_view, true);
            }
            if os.owner_win == this {
                os.owner_win = 0;
            }
        }
        release_obj(old);
    }
    if t != 0 {
        if let Some(s) = tbs(t) {
            s.owner_win = this;
        }
    }
    sync_window_toolbar(this);
    let f = frame_of(this);
    add_dirty(this, rect(0.0, 0.0, f.size.width, f.size.height));
}
unsafe extern "C" fn w_toolbar(this: u64, _: u64) -> u64 { ws(this).map(|w| w.toolbar).unwrap_or(0) }
unsafe extern "C" fn w_to_screen(this: u64, _: u64, r: NSRect) -> NSRect {
    let f = frame_of(this);
    rect(r.origin.x + f.origin.x, r.origin.y + f.origin.y, r.size.width, r.size.height)
}
unsafe extern "C" fn w_from_screen(this: u64, _: u64, r: NSRect) -> NSRect {
    let f = frame_of(this);
    rect(r.origin.x - f.origin.x, r.origin.y - f.origin.y, r.size.width, r.size.height)
}
unsafe extern "C" fn w_pt_to_screen(this: u64, _: u64, p: NSPoint) -> NSPoint {
    let f = frame_of(this);
    point(p.x + f.origin.x, p.y + f.origin.y)
}
unsafe extern "C" fn w_pt_from_screen(this: u64, _: u64, p: NSPoint) -> NSPoint {
    let f = frame_of(this);
    point(p.x - f.origin.x, p.y - f.origin.y)
}
unsafe extern "C" fn w_rect_to_backing(this: u64, _: u64, r: NSRect) -> NSRect {
    let s = scale_of(this);
    rect(r.origin.x * s, r.origin.y * s, r.size.width * s, r.size.height * s)
}
unsafe extern "C" fn w_rect_from_backing(this: u64, _: u64, r: NSRect) -> NSRect {
    let s = scale_of(this);
    rect(r.origin.x / s, r.origin.y / s, r.size.width / s, r.size.height / s)
}
unsafe extern "C" fn w_pt_to_backing(this: u64, _: u64, p: NSPoint) -> NSPoint {
    let s = scale_of(this);
    point(p.x * s, p.y * s)
}
unsafe extern "C" fn w_pt_from_backing(this: u64, _: u64, p: NSPoint) -> NSPoint {
    let s = scale_of(this);
    point(p.x / s, p.y / s)
}
unsafe extern "C" fn w_aligned(this: u64, _: u64, r: NSRect, _: u64) -> NSRect {
    let s = scale_of(this);
    let x0 = (r.origin.x * s).round() / s;
    let y0 = (r.origin.y * s).round() / s;
    let x1 = ((r.origin.x + r.size.width) * s).round() / s;
    let y1 = ((r.origin.y + r.size.height) * s).round() / s;
    rect(x0, y0, x1 - x0, y1 - y0)
}
unsafe extern "C" fn w_mouse_loc(this: u64, _: u64) -> NSPoint {
    let m = event::mouse_screen();
    let f = frame_of(this);
    point(m.x - f.origin.x, m.y - f.origin.y)
}
unsafe extern "C" fn w_set_appearance(this: u64, _: u64, a: u64) {
    retain_obj(a);
    if let Some(w) = ws(this) { w.appearance = a; }
    let f = frame_of(this);
    add_dirty(this, rect(0.0, 0.0, f.size.width, f.size.height));
}
unsafe extern "C" fn w_appearance(this: u64, _: u64) -> u64 { ws(this).map(|w| w.appearance).unwrap_or(0) }
unsafe extern "C" fn w_effective_appearance(this: u64, _: u64) -> u64 {
    let a = ws(this).map(|w| w.appearance).unwrap_or(0);
    if a != 0 {
        return a;
    }
    super::appearance::app_effective()
}
unsafe extern "C" fn w_center(this: u64, _: u64) {
    let scr = super::screen::visible_frame_of(0);
    let f = frame_of(this);
    let x = scr.origin.x + (scr.size.width - f.size.width) / 2.0;
    let y = scr.origin.y + (scr.size.height - f.size.height) * 2.0 / 3.0;
    set_frame(this, rect(x.round(), y.round(), f.size.width, f.size.height), false, false);
}
unsafe extern "C" fn w_make_first(this: u64, _: u64, r: u64) -> u64 {
    let cur = first_responder(this);
    if cur == r {
        return 1;
    }
    if cur != 0 && cur != this && unsafe { objc::msg_send(cur, "resignFirstResponder", &[]) } == 0 {
        return 0;
    }
    let target = if r == 0 { this } else { r };
    if r != 0 && r != this {
        if unsafe { objc::msg_send(r, "acceptsFirstResponder", &[]) } == 0 {
            if let Some(w) = ws(this) { w.first = this; }
            return 0;
        }
        if unsafe { objc::msg_send(r, "becomeFirstResponder", &[]) } == 0 {
            if let Some(w) = ws(this) { w.first = this; }
            return 0;
        }
    }
    if let Some(w) = ws(this) { w.first = target; }
    1
}
unsafe extern "C" fn w_first(this: u64, _: u64) -> u64 { first_responder(this) }
unsafe extern "C" fn w_initial_first(this: u64, _: u64) -> u64 { ws(this).map(|w| w.initial_first).unwrap_or(0) }
unsafe extern "C" fn w_set_initial_first(this: u64, _: u64, v: u64) {
    if let Some(w) = ws(this) { w.initial_first = v; }
}
unsafe extern "C" fn w_send(this: u64, _: u64, ev: u64) { send_event(this, ev); }
unsafe extern "C" fn w_post(_: u64, _: u64, ev: u64, at_start: u8) { event::post(ev, at_start != 0); }
unsafe extern "C" fn w_next_event(_: u64, _: u64, mask: u64) -> u64 {
    let app = super::app::shared();
    let df = class("NSDate");
    let date = unsafe { objc::msg_send(df, "distantFuture", &[]) };
    unsafe { objc::msg_send(app, "nextEventMatchingMask:untilDate:inMode:dequeue:", &[mask, date, ns("kCFRunLoopDefaultMode"), 1]) }
}
unsafe extern "C" fn w_next_event4(_: u64, _: u64, mask: u64, date: u64, mode: u64, deq: u8) -> u64 {
    let app = super::app::shared();
    unsafe { objc::msg_send(app, "nextEventMatchingMask:untilDate:inMode:dequeue:", &[mask, date, mode, deq as u64]) }
}
unsafe extern "C" fn w_current_event(_: u64, _: u64) -> u64 { super::app::current_event() }
unsafe extern "C" fn w_key_down(this: u64, _: u64, ev: u64) {
    // Escape → cancelOperation:, otherwise nobody handled it.
    if event::get(ev).map(|e| e.key == 0x35).unwrap_or(false) {
        let fr = first_responder(this);
        let s = objc::selector("cancelOperation:");
        if fr != 0 && fr != this && unsafe { objc::msg_send(fr, "tryToPerform:with:", &[s, this]) } != 0 {
            return;
        }
    }
}
unsafe extern "C" fn w_perform_key_equiv(this: u64, _: u64, ev: u64) -> u64 {
    let fv = frame_view_of(this);
    if fv == 0 {
        return 0;
    }
    fn walk(v: u64, ev: u64) -> bool {
        for s in view::subviews(v).into_iter().rev() {
            if view::get(s).map(|x| x.hidden).unwrap_or(true) {
                continue;
            }
            if unsafe { objc::msg_send(s, "performKeyEquivalent:", &[ev]) } != 0 {
                return true;
            }
            if walk(s, ev) {
                return true;
            }
        }
        false
    }
    yes(walk(fv, ev))
}
unsafe extern "C" fn w_add_child(this: u64, _: u64, child: u64, _ordered: i64) {
    if child == 0 {
        return;
    }
    retain_obj(child);
    if let Some(w) = ws(this) {
        if !w.children.contains(&child) {
            w.children.push(child);
        }
    }
    if let Some(c) = ws(child) { c.parent = this; }
    if ws(this).map(|w| w.visible).unwrap_or(false) {
        order_front(child, false);
    }
}
unsafe extern "C" fn w_remove_child(this: u64, _: u64, child: u64) {
    let had = ws(this).map(|w| w.children.contains(&child)).unwrap_or(false);
    if let Some(w) = ws(this) { w.children.retain(|c| *c != child); }
    if let Some(c) = ws(child) { c.parent = 0; }
    if had {
        release_obj(child);
    }
}
unsafe extern "C" fn w_children(this: u64, _: u64) -> u64 { array_of(&ws(this).map(|w| w.children.clone()).unwrap_or_default()) }
unsafe extern "C" fn w_parent(this: u64, _: u64) -> u64 { ws(this).map(|w| w.parent).unwrap_or(0) }
unsafe extern "C" fn w_set_parent(this: u64, _: u64, p: u64) {
    if let Some(w) = ws(this) { w.parent = p; }
}
static SHEET_HANDLERS: std::sync::LazyLock<Mutex<std::collections::HashMap<u64, u64>>> = std::sync::LazyLock::new(Default::default);
unsafe extern "C" fn w_begin_sheet(this: u64, _: u64, sheet: u64, handler: u64) {
    if sheet == 0 {
        return;
    }
    retain_obj(sheet);
    if let Some(w) = ws(this) { w.sheet = sheet; }
    if let Some(s) = ws(sheet) {
        s.sheet_parent = this;
        s.parent = this;
    }
    if handler != 0 {
        let h = super::support_block_copy(handler);
        SHEET_HANDLERS.lock().unwrap_or_else(|e| e.into_inner()).insert(sheet, h);
    }
    order_front(sheet, true);
}
unsafe extern "C" fn w_end_sheet(this: u64, s: u64, sheet: u64) { unsafe { w_end_sheet_code(this, s, sheet, 0) } }
unsafe extern "C" fn w_end_sheet_code(this: u64, _: u64, sheet: u64, code: i64) {
    if let Some(w) = ws(this) {
        if w.sheet == sheet {
            w.sheet = 0;
        }
    }
    order_out(sheet);
    if let Some(s) = ws(sheet) {
        s.sheet_parent = 0;
    }
    let h = SHEET_HANDLERS.lock().unwrap_or_else(|e| e.into_inner()).remove(&sheet);
    if let Some(h) = h {
        super::call_block1(h, code as u64);
    }
    release_obj(sheet);
}
unsafe extern "C" fn w_attached_sheet(this: u64, _: u64) -> u64 { ws(this).map(|w| w.sheet).unwrap_or(0) }
unsafe extern "C" fn w_sheets(this: u64, _: u64) -> u64 {
    let s = ws(this).map(|w| w.sheet).unwrap_or(0);
    if s != 0 { array_of(&[s]) } else { empty_array() }
}
unsafe extern "C" fn w_is_sheet(this: u64, _: u64) -> u64 { yes(ws(this).map(|w| w.sheet_parent != 0).unwrap_or(false)) }
unsafe extern "C" fn w_sheet_parent(this: u64, _: u64) -> u64 { ws(this).map(|w| w.sheet_parent).unwrap_or(0) }
unsafe extern "C" fn w_set_restorable(this: u64, _: u64, f: u8) {
    if let Some(w) = ws(this) { w.restorable = f != 0; }
}
unsafe extern "C" fn w_restorable(this: u64, _: u64) -> u64 { yes(ws(this).map(|w| w.restorable).unwrap_or(true)) }
unsafe extern "C" fn w_set_autosave(this: u64, _: u64, n: u64) -> u64 {
    let n = if n != 0 { unsafe { objc::msg_send(n, "copy", &[]) } } else { 0 };
    if let Some(w) = ws(this) { w.autosave = n; }
    1
}
unsafe extern "C" fn w_autosave(this: u64, _: u64) -> u64 {
    let n = ws(this).map(|w| w.autosave).unwrap_or(0);
    if n != 0 { n } else { ns("") }
}
unsafe extern "C" fn w_saved_frame(this: u64, _: u64) -> u64 {
    let f = frame_of(this);
    let s = super::screen::frame_of(0);
    ns(&format!("{} {} {} {} {} {} {} {} ", f.origin.x, f.origin.y, f.size.width, f.size.height, s.origin.x, s.origin.y, s.size.width, s.size.height))
}
unsafe extern "C" fn w_set_edited(this: u64, _: u64, f: u8) {
    if let Some(w) = ws(this) { w.edited = f != 0; }
}
unsafe extern "C" fn w_edited(this: u64, _: u64) -> u64 { yes(ws(this).map(|w| w.edited).unwrap_or(false)) }
unsafe extern "C" fn w_set_hides(this: u64, _: u64, f: u8) {
    if let Some(w) = ws(this) { w.hides_on_deactivate = f != 0; }
}
unsafe extern "C" fn w_hides(this: u64, _: u64) -> u64 { yes(ws(this).map(|w| w.hides_on_deactivate).unwrap_or(false)) }
unsafe extern "C" fn w_set_can_hide(this: u64, _: u64, f: u8) {
    if let Some(w) = ws(this) { w.can_hide = f != 0; }
}
unsafe extern "C" fn w_can_hide(this: u64, _: u64) -> u64 { yes(ws(this).map(|w| w.can_hide).unwrap_or(true)) }
unsafe extern "C" fn w_set_anim(this: u64, _: u64, v: i64) {
    if let Some(w) = ws(this) { w.animation_behavior = v; }
}
unsafe extern "C" fn w_anim(this: u64, _: u64) -> i64 { ws(this).map(|w| w.animation_behavior).unwrap_or(0) }
unsafe extern "C" fn w_anim_time(_: u64, _: u64, _: NSRect) -> f64 { 0.0 }
unsafe extern "C" fn w_set_sharing(this: u64, _: u64, v: i64) {
    if let Some(w) = ws(this) { w.sharing_type = v; }
}
unsafe extern "C" fn w_sharing(this: u64, _: u64) -> i64 { ws(this).map(|w| w.sharing_type).unwrap_or(1) }
unsafe extern "C" fn w_set_cs(this: u64, _: u64, c: u64) {
    retain_obj(c);
    if let Some(w) = ws(this) { w.color_space = c; }
}
unsafe extern "C" fn w_cs(this: u64, _: u64) -> u64 {
    let c = ws(this).map(|w| w.color_space).unwrap_or(0);
    if c != 0 { c } else { unsafe { objc::msg_send(class("NSColorSpace"), "sRGBColorSpace", &[]) } }
}
static ALLOWS_AUTO_TABBING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
unsafe extern "C" fn w_cls_allows_tabbing(_c: u64, _: u64) -> u8 {
    ALLOWS_AUTO_TABBING.load(std::sync::atomic::Ordering::Relaxed) as u8
}
unsafe extern "C" fn w_cls_set_allows_tabbing(_c: u64, _: u64, v: u8) {
    ALLOWS_AUTO_TABBING.store(v != 0, std::sync::atomic::Ordering::Relaxed);
}
unsafe extern "C" fn w_cls_tabbing_pref(_c: u64, _: u64) -> i64 { 0 }

unsafe extern "C" fn w_set_tabbing(this: u64, _: u64, v: i64) {
    if let Some(w) = ws(this) { w.tabbing_mode = v; }
}
unsafe extern "C" fn w_tabbing(this: u64, _: u64) -> i64 { ws(this).map(|w| w.tabbing_mode).unwrap_or(0) }
unsafe extern "C" fn w_set_tabbing_id(this: u64, _: u64, v: u64) {
    retain_obj(v);
    if let Some(w) = ws(this) { w.tabbing_id = v; }
}
unsafe extern "C" fn w_tabbing_id(this: u64, _: u64) -> u64 {
    let t = ws(this).map(|w| w.tabbing_id).unwrap_or(0);
    if t != 0 { t } else { ns(&bundle_id()) }
}
unsafe extern "C" fn w_controller(this: u64, _: u64) -> u64 { ws(this).map(|w| w.controller).unwrap_or(0) }
unsafe extern "C" fn w_set_controller(this: u64, _: u64, c: u64) {
    if let Some(w) = ws(this) { w.controller = c; }
    if c != 0 {
        unsafe { objc::msg_send(this, "setNextResponder:", &[c]) };
    }
}
unsafe extern "C" fn w_default_cell(this: u64, _: u64) -> u64 { ws(this).map(|w| w.default_button_cell).unwrap_or(0) }
unsafe extern "C" fn w_set_default_cell(this: u64, _: u64, c: u64) {
    if let Some(w) = ws(this) { w.default_button_cell = c; }
}
unsafe extern "C" fn w_set_is_visible(this: u64, _: u64, f: u8) {
    if f != 0 { order_front(this, false) } else { order_out(this) }
}
unsafe extern "C" fn w_ident(this: u64, _: u64) -> u64 { ws(this).map(|w| w.identifier).unwrap_or(0) }
unsafe extern "C" fn w_set_ident(this: u64, _: u64, v: u64) {
    let v = if v != 0 { unsafe { objc::msg_send(v, "copy", &[]) } } else { 0 };
    if let Some(w) = ws(this) { w.identifier = v; }
}
unsafe extern "C" fn w_dock_tile(_: u64, _: u64) -> u64 { super::app::dock_tile() }
unsafe extern "C" fn w_dealloc(this: u64, sel: u64) {
    let (fv, sid, cgc, bg) = ws(this).map(|w| (w.frame_view, w.surface, w.cg, w.background)).unwrap_or((0, 0, 0, 0));
    if sid != 0 {
        backend::destroy(sid);
    }
    ALL.lock().unwrap_or_else(|e| e.into_inner()).retain(|w| *w != this);
    remove_order(this);
    CONTENT_VC.lock().unwrap_or_else(|e| e.into_inner()).remove(&this);
    if fv != 0 {
        view::set_window(fv, 0);
        release_obj(fv);
    }
    if cgc != 0 {
        cf::release(cgc as cf::CFTypeRef);
    }
    release_obj(bg);
    view::forget_responder(this);
    unsafe { slot_dealloc(this, sel) };
}

// --- NSWindowController -------------------------------------------------------

#[derive(Default)]
pub struct WcState {
    window: u64,
    nib: u64,
    owner: u64,
    loaded: bool,
    content_vc: u64,
    storyboard: u64,
    autosave: u64,
    cascade: bool,
    document: u64,
}
fn wcs(obj: u64) -> Option<&'static mut WcState> {
    st_of::<WcState>(obj, "NSWindowController")
}
unsafe extern "C" fn wc_init(this: u64, _: u64) -> u64 {
    if let Some(c) = wcs(this) {
        c.cascade = true;
    }
    this
}
unsafe extern "C" fn wc_init_coder(this: u64, _: u64, coder: u64) -> u64 {
    if let Some(c) = wcs(this) {
        c.cascade = true;
        c.storyboard = super::nib::current_storyboard();
    }
    let wt = super::nib::coder_object(coder, "IBWindowTemplate");
    if wt != 0 {
        unsafe { objc::msg_send(this, "setWindow:", &[wt]) };
        if let Some(c) = wcs(this) {
            c.loaded = true;
        }
    }
    let cvc = super::nib::coder_object(coder, "IBWindowTemplateContentViewController");
    if cvc != 0 {
        retain_obj(cvc);
        if let Some(c) = wcs(this) {
            c.content_vc = cvc;
        }
    }
    this
}
unsafe extern "C" fn wc_storyboard(this: u64, _: u64) -> u64 { wcs(this).map(|c| c.storyboard).unwrap_or(0) }
unsafe extern "C" fn wc_set_storyboard(this: u64, _: u64, sb: u64) {
    retain_obj(sb);
    if let Some(c) = wcs(this) { c.storyboard = sb; }
}
unsafe extern "C" fn wc_autosave(this: u64, _: u64) -> u64 { wcs(this).map(|c| c.autosave).unwrap_or(0) }
unsafe extern "C" fn wc_set_autosave(this: u64, _: u64, s: u64) {
    retain_obj(s);
    if let Some(c) = wcs(this) { c.autosave = s; }
}
unsafe extern "C" fn wc_cascade(this: u64, _: u64) -> u64 { yes(wcs(this).map(|c| c.cascade).unwrap_or(true)) }
unsafe extern "C" fn wc_set_cascade(this: u64, _: u64, b: u8) {
    if let Some(c) = wcs(this) { c.cascade = b != 0; }
}
unsafe extern "C" fn wc_document(this: u64, _: u64) -> u64 { wcs(this).map(|c| c.document).unwrap_or(0) }
unsafe extern "C" fn wc_set_document(this: u64, _: u64, doc: u64) {
    if let Some(c) = wcs(this) { c.document = doc; }
}
unsafe extern "C" fn wc_init_window(this: u64, s: u64, w: u64) -> u64 {
    unsafe { wc_set_window(this, s, w) };
    if let Some(c) = wcs(this) { c.loaded = w != 0; }
    this
}
unsafe extern "C" fn wc_init_nib(this: u64, s: u64, name: u64) -> u64 { unsafe { wc_init_nib_owner(this, s, name, this) } }
unsafe extern "C" fn wc_init_nib_owner(this: u64, _: u64, name: u64, owner: u64) -> u64 {
    retain_obj(name);
    if let Some(c) = wcs(this) {
        c.nib = name;
        c.owner = owner;
    }
    this
}
fn wc_ensure_loaded(this: u64) {
    let loaded = wcs(this).map(|c| c.loaded || c.window != 0).unwrap_or(true);
    if loaded {
        return;
    }
    if let Some(c) = wcs(this) { c.loaded = true; }
    tell(this, "windowWillLoad", &[]);
    unsafe { objc::msg_send(this, "loadWindow", &[]) };
    let w = wcs(this).map(|c| c.window).unwrap_or(0);
    if w != 0 {
        tell(this, "windowDidLoad", &[]);
    }
}
unsafe extern "C" fn wc_window(this: u64, _: u64) -> u64 {
    wc_ensure_loaded(this);
    wcs(this).map(|c| c.window).unwrap_or(0)
}
unsafe extern "C" fn wc_window_if_loaded(this: u64, _: u64) -> u64 { wcs(this).map(|c| c.window).unwrap_or(0) }
unsafe extern "C" fn wc_set_window(this: u64, _: u64, w: u64) {
    retain_obj(w);
    let old = wcs(this).map(|c| std::mem::replace(&mut c.window, w)).unwrap_or(0);
    if old != w {
        release_obj(old);
    }
    if w != 0 {
        unsafe { objc::msg_send(w, "setWindowController:", &[this]) };
    }
}
unsafe extern "C" fn wc_loaded(this: u64, _: u64) -> u64 { yes(wcs(this).map(|c| c.window != 0).unwrap_or(false)) }
unsafe extern "C" fn wc_load(this: u64, _: u64) {
    let (nib, owner) = wcs(this).map(|c| (c.nib, c.owner)).unwrap_or((0, 0));
    if nib != 0 {
        super::nib::load_named(&text(nib), if owner != 0 { owner } else { this }, 0);
    }
}
unsafe extern "C" fn wc_show(this: u64, _: u64, _: u64) {
    let w = unsafe { objc::msg_send(this, "window", &[]) };
    if w != 0 {
        let cvc = wcs(this).map(|c| c.content_vc).unwrap_or(0);
        if cvc != 0 && unsafe { objc::msg_send(w, "contentViewController", &[]) } == 0 {
            unsafe { objc::msg_send(w, "setContentViewController:", &[cvc]) };
        }
        unsafe { objc::msg_send(w, "makeKeyAndOrderFront:", &[this]) };
    }
}
unsafe extern "C" fn wc_close(this: u64, _: u64) {
    let w = wcs(this).map(|c| c.window).unwrap_or(0);
    if w != 0 {
        unsafe { objc::msg_send(w, "close", &[]) };
    }
}
unsafe extern "C" fn wc_nib_name(this: u64, _: u64) -> u64 { wcs(this).map(|c| c.nib).unwrap_or(0) }
unsafe extern "C" fn wc_owner(this: u64, _: u64) -> u64 { wcs(this).map(|c| c.owner).unwrap_or(0) }
unsafe extern "C" fn wc_content_vc(this: u64, _: u64) -> u64 { wcs(this).map(|c| c.content_vc).unwrap_or(0) }
unsafe extern "C" fn wc_set_content_vc(this: u64, _: u64, vc: u64) {
    retain_obj(vc);
    if let Some(c) = wcs(this) { c.content_vc = vc; }
    let w = unsafe { objc::msg_send(this, "window", &[]) };
    if w != 0 {
        unsafe { objc::msg_send(w, "setContentViewController:", &[vc]) };
    }
}

// --- NSViewController ---------------------------------------------------------

pub struct VcState {
    view: u64,
    nib: u64,
    bundle: u64,
    storyboard: u64,
    storyboard_dir: String,
    ext_objs: u64,
    ident: u64,
    title: u64,
    repr: u64,
    parent: u64,
    children: Vec<u64>,
    loading: bool,
    pref: NSSize,
}
impl Default for VcState {
    fn default() -> Self {
        Self { view: 0, nib: 0, bundle: 0, storyboard: 0, storyboard_dir: String::new(), ext_objs: 0, ident: 0, title: 0, repr: 0, parent: 0, children: Vec::new(), loading: false, pref: size(0.0, 0.0) }
    }
}
fn vcs(obj: u64) -> Option<&'static mut VcState> {
    st_of::<VcState>(obj, "NSViewController")
}
unsafe extern "C" fn vc_init(this: u64, _: u64) -> u64 {
    let _ = vcs(this);
    this
}
unsafe extern "C" fn vc_init_nib(this: u64, _: u64, nib: u64, bundle: u64) -> u64 {
    retain_obj(nib);
    retain_obj(bundle);
    if let Some(v) = vcs(this) {
        v.nib = nib;
        v.bundle = bundle;
    }
    this
}
unsafe extern "C" fn vc_init_coder(this: u64, _: u64, c: u64) -> u64 {
    let sb = super::nib::current_storyboard();
    let sdir = super::nib::current_storyboard_dir();
    let nib_name = super::nib::coder_object(c, "NSNibName");
    let sb_id = super::nib::coder_object(c, "NSStoryboardIdentifier");
    let ext_objs = super::nib::coder_object(c, "NSExternalObjectsTableForViewLoading");
    if let Some(v) = vcs(this) {
        v.storyboard = sb;
        v.storyboard_dir = sdir;
        if nib_name != 0 {
            retain_obj(nib_name);
            v.nib = nib_name;
        }
        if sb_id != 0 {
            retain_obj(sb_id);
            v.ident = sb_id;
        }
        if ext_objs != 0 {
            retain_obj(ext_objs);
            v.ext_objs = ext_objs;
        }
    }
    this
}
unsafe extern "C" fn vc_storyboard(this: u64, _: u64) -> u64 { vcs(this).map(|s| s.storyboard).unwrap_or(0) }
unsafe extern "C" fn vc_set_storyboard(this: u64, _: u64, sb: u64) {
    retain_obj(sb);
    if let Some(s) = vcs(this) { s.storyboard = sb; }
}
unsafe extern "C" fn vc_ident(this: u64, _: u64) -> u64 { vcs(this).map(|s| s.ident).unwrap_or(0) }
unsafe extern "C" fn vc_set_ident(this: u64, _: u64, id: u64) {
    retain_obj(id);
    if let Some(s) = vcs(this) { s.ident = id; }
}
unsafe extern "C" fn vc_view(this: u64, _: u64) -> u64 {
    let (v, loading) = vcs(this).map(|s| (s.view, s.loading)).unwrap_or((0, false));
    if v != 0 || loading {
        return v;
    }
    if let Some(s) = vcs(this) { s.loading = true; }
    unsafe { objc::msg_send(this, "loadView", &[]) };
    if let Some(s) = vcs(this) { s.loading = false; }
    let v = vcs(this).map(|s| s.view).unwrap_or(0);
    if v != 0 {
        tell(this, "viewDidLoad", &[]);
    }
    v
}
unsafe extern "C" fn vc_view_if_loaded(this: u64, _: u64) -> u64 { vcs(this).map(|s| s.view).unwrap_or(0) }
unsafe extern "C" fn vc_loaded(this: u64, _: u64) -> u64 { yes(vcs(this).map(|s| s.view != 0).unwrap_or(false)) }
unsafe extern "C" fn vc_set_view(this: u64, _: u64, v: u64) {
    retain_obj(v);
    let old = vcs(this).map(|s| std::mem::replace(&mut s.view, v)).unwrap_or(0);
    if old != v {
        release_obj(old);
    }
    if v != 0 {
        unsafe { objc::msg_send(v, "setNextResponder:", &[this]) };
    }
}
unsafe extern "C" fn vc_load_view(this: u64, _: u64) {
    let (nib, sb, sdir, ext) = vcs(this).map(|s| (s.nib, s.storyboard, s.storyboard_dir.clone(), s.ext_objs)).unwrap_or((0, 0, String::new(), 0));
    if nib != 0 {
        let name = text(nib);
        let mut loaded = false;
        if !sdir.is_empty() {
            loaded = super::nib::load_from_dir(&sdir, &name, this, sb, ext, 0);
        }
        if !loaded {
            super::nib::load_named(&name, this, 0);
        }
    }
    if vcs(this).map(|s| s.view).unwrap_or(0) == 0 {
        // No nib: an empty view so callers always get one.
        let v = unsafe { objc::msg_send(class("NSView"), "alloc", &[]) };
        let v = unsafe { send_r(v, "initWithFrame:", rect(0.0, 0.0, 480.0, 270.0)) };
        unsafe { objc::msg_send(this, "setView:", &[v]) };
        release_obj(v);
    }
}
unsafe extern "C" fn vc_load_if_needed(this: u64, s: u64) {
    unsafe { vc_view(this, s) };
}
unsafe extern "C" fn vc_nib_name(this: u64, _: u64) -> u64 { vcs(this).map(|s| s.nib).unwrap_or(0) }
unsafe extern "C" fn vc_nib_bundle(this: u64, _: u64) -> u64 { vcs(this).map(|s| s.bundle).unwrap_or(0) }
unsafe extern "C" fn vc_title(this: u64, _: u64) -> u64 { vcs(this).map(|s| s.title).unwrap_or(0) }
unsafe extern "C" fn vc_set_title(this: u64, _: u64, t: u64) {
    let t = if t != 0 { unsafe { objc::msg_send(t, "copy", &[]) } } else { 0 };
    if let Some(s) = vcs(this) { s.title = t; }
}
unsafe extern "C" fn vc_repr(this: u64, _: u64) -> u64 { vcs(this).map(|s| s.repr).unwrap_or(0) }
unsafe extern "C" fn vc_set_repr(this: u64, _: u64, r: u64) {
    retain_obj(r);
    if let Some(s) = vcs(this) { s.repr = r; }
}
unsafe extern "C" fn vc_parent(this: u64, _: u64) -> u64 { vcs(this).map(|s| s.parent).unwrap_or(0) }
unsafe extern "C" fn vc_children(this: u64, _: u64) -> u64 { array_of(&vcs(this).map(|s| s.children.clone()).unwrap_or_default()) }
unsafe extern "C" fn vc_set_children(this: u64, s: u64, arr: u64) {
    let n = unsafe { objc::msg_send(arr, "count", &[]) };
    if let Some(v) = vcs(this) { v.children.clear(); }
    for i in 0..n {
        let c = unsafe { objc::msg_send(arr, "objectAtIndex:", &[i]) };
        unsafe { vc_add_child(this, s, c) };
    }
}
unsafe extern "C" fn vc_add_child(this: u64, _: u64, c: u64) {
    retain_obj(c);
    if let Some(v) = vcs(this) { v.children.push(c); }
    if let Some(v) = vcs(c) { v.parent = this; }
}
unsafe extern "C" fn vc_insert_child(this: u64, _: u64, c: u64, i: i64) {
    retain_obj(c);
    if let Some(v) = vcs(this) {
        let i = (i.max(0) as usize).min(v.children.len());
        v.children.insert(i, c);
    }
    if let Some(v) = vcs(c) { v.parent = this; }
}
unsafe extern "C" fn vc_remove_child_at(this: u64, _: u64, i: i64) {
    let c = vcs(this).and_then(|v| if (i as usize) < v.children.len() { Some(v.children.remove(i as usize)) } else { None });
    if let Some(c) = c {
        if let Some(v) = vcs(c) { v.parent = 0; }
        release_obj(c);
    }
}
unsafe extern "C" fn vc_remove_from_parent(this: u64, s: u64) {
    let p = vcs(this).map(|v| v.parent).unwrap_or(0);
    if p != 0 {
        let idx = vcs(p).and_then(|v| v.children.iter().position(|c| *c == this));
        if let Some(i) = idx {
            unsafe { vc_remove_child_at(p, s, i as i64) };
        }
    }
}
unsafe extern "C" fn vc_pref_size(this: u64, _: u64) -> NSSize { vcs(this).map(|v| v.pref).unwrap_or(size(0.0, 0.0)) }
unsafe extern "C" fn vc_set_pref_size(this: u64, _: u64, s: NSSize) {
    if let Some(v) = vcs(this) { v.pref = s; }
}

static SHARED_COLOR_PANEL: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static COLOR_PANEL_COLOR: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static COLOR_PANEL_ALPHA: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(1);

unsafe extern "C" fn cp_shared(cls: u64, _: u64) -> u64 {
    let cur = SHARED_COLOR_PANEL.load(std::sync::atomic::Ordering::Acquire);
    if cur != 0 {
        return cur;
    }
    let inst = unsafe { objc::msg_send(cls, "alloc", &[]) };
    let inst = unsafe { objc::msg_send(inst, "init", &[]) };
    let _ = SHARED_COLOR_PANEL.compare_exchange(
        0,
        inst,
        std::sync::atomic::Ordering::AcqRel,
        std::sync::atomic::Ordering::Acquire,
    );
    SHARED_COLOR_PANEL.load(std::sync::atomic::Ordering::Acquire)
}
unsafe extern "C" fn cp_exists(_cls: u64, _: u64) -> u8 {
    (SHARED_COLOR_PANEL.load(std::sync::atomic::Ordering::Acquire) != 0) as u8
}
unsafe extern "C" fn cp_color(_this: u64, _: u64) -> u64 {
    let cur = COLOR_PANEL_COLOR.load(std::sync::atomic::Ordering::Acquire);
    if cur != 0 {
        return cur;
    }
    let c = unsafe { objc::msg_send(objc::class_by_name("NSColor"), "blackColor", &[]) };
    c
}
unsafe extern "C" fn cp_set_color(_this: u64, _: u64, col: u64) {
    if col != 0 {
        retain_obj(col);
    }
    let old = COLOR_PANEL_COLOR.swap(col, std::sync::atomic::Ordering::AcqRel);
    if old != 0 {
        release_obj(old);
    }
}
unsafe extern "C" fn cp_shows_alpha(_this: u64, _: u64) -> u8 {
    COLOR_PANEL_ALPHA.load(std::sync::atomic::Ordering::Relaxed)
}
unsafe extern "C" fn cp_set_shows_alpha(_this: u64, _: u64, v: u8) {
    COLOR_PANEL_ALPHA.store((v != 0) as u8, std::sync::atomic::Ordering::Relaxed);
}
unsafe extern "C" fn cp_alpha(this: u64, cmd: u64) -> f64 {
    let col = unsafe { cp_color(this, cmd) };
    if col == 0 {
        return 1.0;
    }
    super::graphics::rgba_of(col)[3]
}

// --- NSSplitView, NSSplitViewItem, NSSplitViewController ----------------------

struct SplitViewState {
    delegate: u64,
    owner_svc: u64,
    vertical: bool,
    divider_style: i64,
    arranged: Vec<u64>,
    holding: std::collections::HashMap<usize, f32>,
    divider_pos: std::collections::HashMap<usize, f64>,
    collapsed_views: Vec<u64>,
}
impl Default for SplitViewState {
    fn default() -> Self {
        Self {
            delegate: 0,
            owner_svc: 0,
            vertical: false,
            divider_style: 1,
            arranged: Vec::new(),
            holding: std::collections::HashMap::new(),
            divider_pos: std::collections::HashMap::new(),
            collapsed_views: Vec::new(),
        }
    }
}
static SPLIT_VIEWS: std::sync::LazyLock<Mutex<std::collections::HashMap<u64, SplitViewState>>> = std::sync::LazyLock::new(Default::default);
fn with_sv<R>(obj: u64, f: impl FnOnce(&mut SplitViewState) -> R) -> R {
    let mut g = SPLIT_VIEWS.lock().unwrap_or_else(|e| e.into_inner());
    f(g.entry(obj).or_default())
}
unsafe extern "C" fn sv_init_coder(this: u64, _: u64, c: u64) -> u64 {
    let this = unsafe { super::view::init_coder_view(this, 0, c) };
    with_sv(this, |s| {
        s.vertical = super::nib::coder_bool(c, "NSIsVertical").unwrap_or(true);
        s.divider_style = super::nib::coder_int(c, "NSDividerStyle").unwrap_or(1);
    });
    this
}
unsafe extern "C" fn sv_delegate(this: u64, _: u64) -> u64 { with_sv(this, |s| s.delegate) }
unsafe extern "C" fn sv_set_delegate(this: u64, _: u64, d: u64) { with_sv(this, |s| s.delegate = d); }
unsafe extern "C" fn sv_vertical(this: u64, _: u64) -> u64 { yes(with_sv(this, |s| s.vertical)) }
unsafe extern "C" fn sv_set_vertical(this: u64, _: u64, b: u8) {
    with_sv(this, |s| s.vertical = b != 0);
    unsafe { sv_adjust_subviews(this, 0) };
}
unsafe extern "C" fn sv_divider_style(this: u64, _: u64) -> i64 { with_sv(this, |s| s.divider_style) }
unsafe extern "C" fn sv_set_divider_style(this: u64, _: u64, st: i64) {
    with_sv(this, |s| s.divider_style = st);
    view::set_needs_display(this, None);
}
unsafe extern "C" fn sv_divider_thickness(_: u64, _: u64) -> f64 { 1.0 }
unsafe extern "C" fn sv_holding(this: u64, _: u64, idx: i64) -> f32 {
    if idx < 0 {
        return 250.0;
    }
    let i = idx as usize;
    if let Some(h) = with_sv(this, |s| s.holding.get(&i).copied()) {
        return h;
    }
    let svc = with_sv(this, |s| s.owner_svc);
    if svc != 0 {
        if let Some(item) = with_svc(svc, |s| s.items.get(i).copied()) {
            return svis(item).map(|is| is.holding).unwrap_or(250.0);
        }
    }
    250.0
}
unsafe extern "C" fn sv_set_holding(this: u64, _: u64, p: f32, idx: i64) {
    if idx >= 0 {
        with_sv(this, |s| {
            s.holding.insert(idx as usize, p);
        });
    }
}
unsafe extern "C" fn sv_set_position(this: u64, _: u64, pos: f64, idx: i64) {
    if idx >= 0 {
        with_sv(this, |s| {
            s.divider_pos.insert(idx as usize, pos.max(0.0));
        });
        unsafe { sv_adjust_subviews(this, 0) };
        view::set_needs_display(this, None);
    }
}
unsafe extern "C" fn sv_is_sub_collapsed(this: u64, _: u64, sub: u64) -> u64 {
    if sub == 0 {
        return 0;
    }
    let collapsed = with_sv(this, |s| s.collapsed_views.contains(&sub))
        || view::get(sub).map(|v| v.hidden).unwrap_or(false);
    yes(collapsed)
}
unsafe extern "C" fn sv_resize_subs(this: u64, s: u64, _old: NSSize) {
    unsafe { sv_adjust_subviews(this, s) };
}

fn sv_views_list(this: u64) -> Vec<u64> {
    let arr = with_sv(this, |s| s.arranged.clone());
    if !arr.is_empty() {
        arr
    } else {
        let sub = unsafe { objc::msg_send(this, "subviews", &[]) };
        let n = unsafe { objc::msg_send(sub, "count", &[]) };
        (0..n).map(|i| unsafe { objc::msg_send(sub, "objectAtIndex:", &[i]) }).filter(|&v| v != 0).collect()
    }
}

unsafe extern "C" fn sv_adjust_subviews(this: u64, _: u64) {
    let b = view::bounds(this);
    if b.size.width <= 0.0 || b.size.height <= 0.0 {
        return;
    }
    let (vert, delegate, svc, explicit_holding, mut div_pos) = with_sv(this, |s| {
        (s.vertical, s.delegate, s.owner_svc, s.holding.clone(), s.divider_pos.clone())
    });
    let views = sv_views_list(this);
    if views.is_empty() {
        return;
    }
    let svc_items = if svc != 0 { with_svc(svc, |s| s.items.clone()) } else { Vec::new() };

    struct PaneMeta {
        view: u64,
        orig_idx: usize,
        holding: f32,
        min_t: f64,
        max_t: f64,
        behavior: i64,
        cur_t: f64,
    }
    let mut visible_panes: Vec<PaneMeta> = Vec::new();
    let mut collapsed_views: Vec<u64> = Vec::new();

    for (i, &v) in views.iter().enumerate() {
        let item = svc_items
            .iter()
            .copied()
            .find(|&it| svis(it).map(|is| is.vc != 0 && vcs(is.vc).map(|vs| vs.view == v).unwrap_or(false)).unwrap_or(false))
            .or_else(|| svc_items.get(i).copied())
            .unwrap_or(0);
        let (it_collapsed, it_hold, it_min, it_max, behavior) = if item != 0 {
            svis(item)
                .map(|is| (is.collapsed, is.holding, is.min_t, is.max_t, is.behavior))
                .unwrap_or((false, 250.0, 0.0, 10000.0, 0))
        } else {
            let def_hold = if i == 0 && views.len() >= 2 && vert { 260.0 } else { 250.0 };
            (false, def_hold, 0.0, 10000.0, 0)
        };
        let hidden = view::get(v).map(|st| st.hidden).unwrap_or(false);
        if it_collapsed || hidden {
            collapsed_views.push(v);
            continue;
        }
        let holding = explicit_holding.get(&i).copied().unwrap_or(it_hold);
        let vf = view::frame(v);
        let cur_t = if vert { vf.size.width } else { vf.size.height };
        visible_panes.push(PaneMeta {
            view: v,
            orig_idx: i,
            holding,
            min_t: it_min.max(0.0),
            max_t: it_max.max(it_min.max(1.0)),
            behavior,
            cur_t: cur_t.max(0.0),
        });
    }
    with_sv(this, |s| s.collapsed_views = collapsed_views);

    let m = visible_panes.len();
    if m == 0 {
        return;
    }
    let div = 1.0;
    let total_span = if vert { b.size.width } else { b.size.height };
    let avail = (total_span - div * (m as f64 - 1.0)).max(0.0);

    // Optional delegate min/max constraints for 2-pane split views.
    if m == 2 && delegate != 0 {
        if responds(delegate, "splitView:constrainMinCoordinate:ofSubviewAt:") {
            let f: extern "C" fn(u64, u64, u64, f64, i64) -> f64 =
                unsafe { std::mem::transmute(objc::resolve("_objc_msgSend").unwrap()) };
            let min_c = f(delegate, objc::selector("splitView:constrainMinCoordinate:ofSubviewAt:"), this, visible_panes[0].min_t, 0);
            if min_c.is_finite() && min_c >= 0.0 {
                visible_panes[0].min_t = visible_panes[0].min_t.max(min_c);
            }
        }
        if responds(delegate, "splitView:constrainMaxCoordinate:ofSubviewAt:") {
            let f: extern "C" fn(u64, u64, u64, f64, i64) -> f64 =
                unsafe { std::mem::transmute(objc::resolve("_objc_msgSend").unwrap()) };
            let max_c = f(delegate, objc::selector("splitView:constrainMaxCoordinate:ofSubviewAt:"), this, avail, 0);
            if max_c.is_finite() && max_c > 0.0 {
                visible_panes[0].max_t = visible_panes[0].max_t.min(max_c);
            }
        }
    }

    let mut sizes = vec![0.0_f64; m];
    if m == 1 {
        sizes[0] = avail;
    } else if m == 2 && div_pos.contains_key(&0) {
        let p0 = div_pos.remove(&0).unwrap_or(220.0);
        let s0 = p0.clamp(visible_panes[0].min_t, visible_panes[0].max_t.min(avail));
        sizes[0] = s0;
        sizes[1] = (avail - s0).max(0.0);
    } else {
        let all_initialized = visible_panes.iter().all(|p| p.cur_t > 1.0);
        if !all_initialized {
            if m == 2 && vert && (visible_panes[0].behavior == 1 || visible_panes[0].holding >= visible_panes[1].holding) {
                let s0 = if visible_panes[0].cur_t > 20.0 && visible_panes[0].cur_t < avail * 0.6 {
                    visible_panes[0].cur_t
                } else {
                    (total_span * 0.24).clamp(180.0, 260.0)
                };
                let s0 = s0.clamp(visible_panes[0].min_t.min(avail * 0.5), visible_panes[0].max_t.min(avail * 0.6));
                sizes[0] = s0.round();
                sizes[1] = (avail - sizes[0]).max(0.0);
            } else {
                let each = (avail / m as f64).floor();
                let mut used = 0.0;
                for i in 0..m {
                    sizes[i] = if i + 1 == m { (avail - used).max(0.0) } else { each };
                    used += sizes[i];
                }
            }
        } else {
            for (i, p) in visible_panes.iter().enumerate() {
                sizes[i] = p.cur_t.clamp(p.min_t.min(avail), p.max_t.max(p.min_t));
            }
            let cur_sum: f64 = sizes.iter().sum();
            let mut delta = avail - cur_sum;
            // Distribute `delta` starting from panes with the lowest holdingPriority!
            if delta.abs() > 0.01 {
                let mut order: Vec<usize> = (0..m).collect();
                order.sort_by(|&a, &b| {
                    visible_panes[a]
                        .holding
                        .partial_cmp(&visible_panes[b].holding)
                        .unwrap_or(std::cmp::Ordering::Equal)
                        .then_with(|| b.cmp(&a))
                });
                let mut i = 0usize;
                while i < order.len() && delta.abs() > 0.01 {
                    let h = visible_panes[order[i]].holding;
                    let mut j = i + 1;
                    while j < order.len() && (visible_panes[order[j]].holding - h).abs() < 0.01 {
                        j += 1;
                    }
                    let group = &order[i..j];
                    let share = delta / group.len() as f64;
                    let mut absorbed = 0.0;
                    for &idx in group {
                        let p = &visible_panes[idx];
                        let min_b = p.min_t.min(avail);
                        let max_b = p.max_t.max(min_b);
                        let next = (sizes[idx] + share).clamp(min_b, max_b);
                        absorbed += next - sizes[idx];
                        sizes[idx] = next;
                    }
                    delta -= absorbed;
                    i = j;
                }
                if delta.abs() > 0.01 {
                    let last = *order.first().unwrap_or(&(m - 1));
                    sizes[last] = (sizes[last] + delta).max(0.0);
                }
            }
            // Snap to integer pixel alignment so dividers never blur.
            let mut used = 0.0;
            for i in 0..m {
                if i + 1 == m {
                    sizes[i] = (avail - used).max(0.0);
                } else {
                    sizes[i] = sizes[i].round();
                    used += sizes[i];
                }
            }
        }
    }
    let _ = visible_panes[0].orig_idx;

    let mut pos = 0.0;
    for (i, p) in visible_panes.iter().enumerate() {
        let span = sizes[i];
        let target = if vert {
            rect(pos, 0.0, span, b.size.height)
        } else {
            rect(0.0, pos, b.size.width, span)
        };
        if !rect_eq(view::frame(p.view), target) {
            unsafe { send_r(p.view, "setFrame:", target) };
        }
        pos += span + div;
    }
}

unsafe extern "C" fn sv_draw_rect(this: u64, _: u64, _dirty: NSRect) {
    let ctx = graphics::current_cg();
    if ctx.is_null() {
        return;
    }
    let b = view::bounds(this);
    let (vert, style) = with_sv(this, |s| (s.vertical, s.divider_style));
    if style == 0 {
        return;
    }
    let views = sv_views_list(this);
    let vis: Vec<u64> = views
        .into_iter()
        .filter(|&v| unsafe { sv_is_sub_collapsed(this, 0, v) } == 0)
        .collect();
    if vis.len() < 2 {
        return;
    }
    let dark = super::appearance::is_dark();
    let (r, g, bl, a) = if dark {
        (1.0, 1.0, 1.0, 0.11)
    } else {
        (0.0, 0.0, 0.0, 0.13)
    };
    unsafe {
        cg::CGContextSaveGState(ctx);
        cg::CGContextSetRGBFillColor(ctx, r, g, bl, a);
        for i in 0..vis.len() - 1 {
            let f = view::frame(vis[i]);
            let dr = if vert {
                rect(f.origin.x + f.size.width, 0.0, 1.0, b.size.height)
            } else {
                rect(0.0, f.origin.y + f.size.height, b.size.width, 1.0)
            };
            cg::CGContextFillRect(ctx, dr);
        }
        cg::CGContextRestoreGState(ctx);
    }
}

unsafe extern "C" fn sv_arranged(this: u64, _: u64) -> u64 {
    let v = with_sv(this, |s| s.arranged.clone());
    if v.is_empty() {
        unsafe { objc::msg_send(this, "subviews", &[]) }
    } else {
        array_of(&v)
    }
}
unsafe extern "C" fn sv_add_arranged(this: u64, _: u64, v: u64) {
    if v == 0 { return; }
    with_sv(this, |s| {
        if !s.arranged.contains(&v) { s.arranged.push(v); }
    });
    unsafe { objc::msg_send(this, "addSubview:", &[v]) };
    unsafe { sv_adjust_subviews(this, 0) };
}
unsafe extern "C" fn sv_insert_arranged(this: u64, _: u64, v: u64, idx: i64) {
    if v == 0 { return; }
    with_sv(this, |s| {
        let i = (idx.max(0) as usize).min(s.arranged.len());
        if !s.arranged.contains(&v) { s.arranged.insert(i, v); }
    });
    unsafe { objc::msg_send(this, "addSubview:", &[v]) };
    unsafe { sv_adjust_subviews(this, 0) };
}
unsafe extern "C" fn sv_remove_arranged(this: u64, _: u64, v: u64) {
    with_sv(this, |s| s.arranged.retain(|x| *x != v));
    if v != 0 { unsafe { objc::msg_send(v, "removeFromSuperview", &[]) }; }
    unsafe { sv_adjust_subviews(this, 0) };
}

struct SplitViewItemState {
    vc: u64,
    owner_svc: u64,
    behavior: i64,
    collapsed: bool,
    can_collapse: bool,
    holding: f32,
    min_t: f64,
    max_t: f64,
    sep_style: i64,
}
impl Default for SplitViewItemState {
    fn default() -> Self {
        Self { vc: 0, owner_svc: 0, behavior: 0, collapsed: false, can_collapse: false, holding: 250.0, min_t: 0.0, max_t: 10000.0, sep_style: 0 }
    }
}
fn svis(obj: u64) -> Option<&'static mut SplitViewItemState> { st_of::<SplitViewItemState>(obj, "NSSplitViewItem") }
unsafe extern "C" fn svi_with_vc(cls: u64, sel: u64, vc: u64) -> u64 {
    let o = unsafe { objc::msg_send(cls, "alloc", &[]) };
    let o = unsafe { objc::msg_send(o, "init", &[]) };
    let sname = sel_name(sel);
    if sname.starts_with("sidebar") {
        if let Some(s) = svis(o) {
            s.behavior = 1;
            s.holding = 260.0;
            s.min_t = 180.0;
            s.max_t = 320.0;
            s.can_collapse = true;
        }
    } else if sname.starts_with("inspector") {
        if let Some(s) = svis(o) {
            s.behavior = 3;
            s.holding = 260.0;
            s.min_t = 200.0;
            s.max_t = 360.0;
            s.can_collapse = true;
        }
    }
    unsafe { objc::msg_send(o, "setViewController:", &[vc]) };
    objc::push_autorelease(o)
}
unsafe extern "C" fn svi_init_coder(this: u64, _: u64, c: u64) -> u64 {
    let vc = super::nib::coder_object(c, "NSSplitViewItemViewController");
    if let Some(s) = svis(this) {
        s.behavior = super::nib::coder_int(c, "NSSplitViewItemBehavior").unwrap_or(0);
        s.sep_style = super::nib::coder_int(c, "NSSplitViewItemTitlebarSeparatorStyle").unwrap_or(0);
        if s.behavior == 1 {
            s.holding = 260.0;
            s.min_t = 180.0;
            s.max_t = 320.0;
            s.can_collapse = true;
        }
        if let Some(h) = super::nib::coder_f64(c, "NSSplitViewItemHoldingPriority") {
            if h > 0.0 {
                s.holding = h as f32;
            }
        }
        if let Some(mn) = super::nib::coder_f64(c, "NSSplitViewItemMinimumThickness") {
            if mn >= 0.0 {
                s.min_t = mn;
            }
        }
        if let Some(mx) = super::nib::coder_f64(c, "NSSplitViewItemMaximumThickness") {
            if mx > 0.0 {
                s.max_t = mx;
            }
        }
        if let Some(col) = super::nib::coder_bool(c, "NSSplitViewItemCollapsed") {
            s.collapsed = col;
        }
        if let Some(cc) = super::nib::coder_bool(c, "NSSplitViewItemCanCollapse") {
            s.can_collapse = cc;
        }
        if vc != 0 {
            retain_obj(vc);
            s.vc = vc;
        }
    }
    this
}
unsafe extern "C" fn svi_vc(this: u64, _: u64) -> u64 { svis(this).map(|s| s.vc).unwrap_or(0) }
unsafe extern "C" fn svi_set_vc(this: u64, _: u64, vc: u64) {
    retain_obj(vc);
    let (old, owner) = svis(this).map(|s| (std::mem::replace(&mut s.vc, vc), s.owner_svc)).unwrap_or((0, 0));
    if old != vc { release_obj(old); }
    if owner != 0 && vc != 0 && vcs(owner).map(|v| v.view != 0).unwrap_or(false) {
        unsafe { svc_attach_item_view(owner, this) };
    }
}
unsafe extern "C" fn svi_behavior(this: u64, _: u64) -> i64 { svis(this).map(|s| s.behavior).unwrap_or(0) }
unsafe extern "C" fn svi_collapsed(this: u64, _: u64) -> u64 { yes(svis(this).map(|s| s.collapsed).unwrap_or(false)) }
unsafe extern "C" fn svi_set_collapsed(this: u64, _: u64, b: u8) {
    let owner = if let Some(s) = svis(this) {
        s.collapsed = b != 0;
        s.owner_svc
    } else {
        0
    };
    if owner != 0 {
        let sv = with_svc(owner, |s| s.split_view);
        if sv != 0 {
            unsafe { sv_adjust_subviews(sv, 0) };
            view::set_needs_display(sv, None);
        }
    }
}
unsafe extern "C" fn svi_can_collapse(this: u64, _: u64) -> u64 { yes(svis(this).map(|s| s.can_collapse).unwrap_or(false)) }
unsafe extern "C" fn svi_set_can_collapse(this: u64, _: u64, b: u8) { if let Some(s) = svis(this) { s.can_collapse = b != 0; } }
unsafe extern "C" fn svi_holding(this: u64, _: u64) -> f32 { svis(this).map(|s| s.holding).unwrap_or(250.0) }
unsafe extern "C" fn svi_set_holding(this: u64, _: u64, h: f32) { if let Some(s) = svis(this) { s.holding = h; } }
unsafe extern "C" fn svi_min(this: u64, _: u64) -> f64 { svis(this).map(|s| s.min_t).unwrap_or(0.0) }
unsafe extern "C" fn svi_set_min(this: u64, _: u64, v: f64) { if let Some(s) = svis(this) { s.min_t = v; } }
unsafe extern "C" fn svi_max(this: u64, _: u64) -> f64 { svis(this).map(|s| s.max_t).unwrap_or(10000.0) }
unsafe extern "C" fn svi_set_max(this: u64, _: u64, v: f64) { if let Some(s) = svis(this) { s.max_t = v; } }
unsafe extern "C" fn svi_sep(this: u64, _: u64) -> i64 { svis(this).map(|s| s.sep_style).unwrap_or(0) }
unsafe extern "C" fn svi_set_sep(this: u64, _: u64, v: i64) { if let Some(s) = svis(this) { s.sep_style = v; } }

#[derive(Default)]
struct SplitVcState {
    split_view: u64,
    items: Vec<u64>,
}
static SPLIT_VCS: std::sync::LazyLock<Mutex<std::collections::HashMap<u64, SplitVcState>>> = std::sync::LazyLock::new(Default::default);
fn with_svc<R>(obj: u64, f: impl FnOnce(&mut SplitVcState) -> R) -> R {
    let mut g = SPLIT_VCS.lock().unwrap_or_else(|e| e.into_inner());
    f(g.entry(obj).or_default())
}
unsafe extern "C" fn svc_init_coder(this: u64, _: u64, c: u64) -> u64 {
    let this = unsafe { vc_init_coder(this, 0, c) };
    let sv = super::nib::coder_object(c, "NSSplitView");
    if sv != 0 {
        retain_obj(sv);
        with_svc(this, |s| s.split_view = sv);
        with_sv(sv, |s| s.owner_svc = this);
    }
    let rels = super::nib::coder_object(c, "privateRelationshipSegueTrackingItems");
    if rels != 0 {
        let n = unsafe { objc::msg_send(rels, "count", &[]) };
        for i in 0..n {
            let item = unsafe { objc::msg_send(rels, "objectAtIndex:", &[i]) };
            if item != 0 && is_kind(item, "NSSplitViewItem") {
                unsafe { svc_add_item(this, 0, item) };
            }
        }
    }
    this
}
unsafe extern "C" fn svc_load_view(this: u64, _: u64) {
    let sv = unsafe { svc_split_view(this, 0) };
    if sv != 0 {
        with_sv(sv, |s| s.owner_svc = this);
        unsafe { objc::msg_send(this, "setView:", &[sv]) };
    }
    let items = with_svc(this, |s| s.items.clone());
    for item in items {
        unsafe { svc_attach_item_view(this, item) };
    }
    if sv != 0 {
        unsafe { objc::msg_send(sv, "adjustSubviews", &[]) };
    }
}
unsafe extern "C" fn svc_split_view(this: u64, _: u64) -> u64 {
    let sv = with_svc(this, |s| s.split_view);
    if sv != 0 {
        with_sv(sv, |s| s.owner_svc = this);
        return sv;
    }
    let v = unsafe { objc::msg_send(class("NSSplitView"), "alloc", &[]) };
    let v = unsafe { send_r(v, "initWithFrame:", rect(0.0, 0.0, 900.0, 570.0)) };
    retain_obj(v);
    with_svc(this, |s| s.split_view = v);
    with_sv(v, |s| s.owner_svc = this);
    release_obj(v);
    v
}
unsafe extern "C" fn svc_set_split_view(this: u64, _: u64, sv: u64) {
    retain_obj(sv);
    with_svc(this, |s| s.split_view = sv);
    if sv != 0 {
        with_sv(sv, |s| s.owner_svc = this);
    }
}
unsafe extern "C" fn svc_items(this: u64, _: u64) -> u64 { array_of(&with_svc(this, |s| s.items.clone())) }
unsafe extern "C" fn svc_set_items(this: u64, _: u64, arr: u64) {
    with_svc(this, |s| s.items.clear());
    if arr == 0 { return; }
    let n = unsafe { objc::msg_send(arr, "count", &[]) };
    for i in 0..n {
        let item = unsafe { objc::msg_send(arr, "objectAtIndex:", &[i]) };
        unsafe { svc_add_item(this, 0, item) };
    }
}
unsafe fn svc_attach_item_view(svc: u64, item: u64) {
    let vc = unsafe { objc::msg_send(item, "viewController", &[]) };
    if vc == 0 {
        return;
    }
    let already_child = vcs(svc).map(|s| s.children.contains(&vc)).unwrap_or(false);
    if !already_child {
        unsafe { objc::msg_send(svc, "addChildViewController:", &[vc]) };
    }
    let sv = unsafe { svc_split_view(svc, 0) };
    let v = unsafe { objc::msg_send(vc, "view", &[]) };
    if sv != 0 && v != 0 {
        unsafe { objc::msg_send(sv, "addArrangedSubview:", &[v]) };
    }
}
unsafe extern "C" fn svc_add_item(this: u64, _: u64, item: u64) {
    if item == 0 { return; }
    retain_obj(item);
    with_svc(this, |s| s.items.push(item));
    if let Some(is) = svis(item) { is.owner_svc = this; }
    if vcs(this).map(|v| v.view != 0).unwrap_or(false) {
        unsafe { svc_attach_item_view(this, item) };
    }
}
unsafe extern "C" fn svc_insert_item(this: u64, _: u64, item: u64, idx: i64) {
    if item == 0 { return; }
    retain_obj(item);
    with_svc(this, |s| {
        let i = (idx.max(0) as usize).min(s.items.len());
        s.items.insert(i, item);
    });
    if let Some(is) = svis(item) { is.owner_svc = this; }
    if vcs(this).map(|v| v.view != 0).unwrap_or(false) {
        unsafe { svc_attach_item_view(this, item) };
    }
}
unsafe extern "C" fn svc_remove_item(this: u64, _: u64, item: u64) {
    with_svc(this, |s| s.items.retain(|x| *x != item));
}
unsafe extern "C" fn svc_item_for_vc(this: u64, _: u64, vc: u64) -> u64 {
    let items = with_svc(this, |s| s.items.clone());
    for item in items {
        if unsafe { objc::msg_send(item, "viewController", &[]) } == vc {
            return item;
        }
    }
    0
}

// --- NSToolbar / NSToolbarItem ------------------------------------------------

const TOOLBAR_H: f64 = 38.0;

struct ToolbarState {
    ident: u64,
    delegate: u64,
    items: Vec<u64>,
    identified_items: std::collections::HashMap<String, u64>,
    default_ids: Vec<String>,
    visible: bool,
    display_mode: u64,
    size_mode: u64,
    shows_sep: bool,
    centered_id: u64,
    selected_id: u64,
    owner_win: u64,
    bar_view: u64,
    materializing: bool,
    delegate_queried: bool,
    item_rects: Vec<(u64, NSRect)>,
    split_sep_x: Option<f64>,
}
impl Default for ToolbarState {
    fn default() -> Self {
        Self {
            ident: 0,
            delegate: 0,
            items: Vec::new(),
            identified_items: std::collections::HashMap::new(),
            default_ids: Vec::new(),
            visible: true,
            display_mode: 1,
            size_mode: 1,
            shows_sep: true,
            centered_id: 0,
            selected_id: 0,
            owner_win: 0,
            bar_view: 0,
            materializing: false,
            delegate_queried: false,
            item_rects: Vec::new(),
            split_sep_x: None,
        }
    }
}
fn tbs(obj: u64) -> Option<&'static mut ToolbarState> { st_of::<ToolbarState>(obj, "NSToolbar") }

static BAR_VIEW_TB: std::sync::LazyLock<Mutex<std::collections::HashMap<u64, u64>>> = std::sync::LazyLock::new(Default::default);

unsafe extern "C" fn tb_init_id(this: u64, _: u64, id: u64) -> u64 {
    retain_obj(id);
    if let Some(s) = tbs(this) {
        s.ident = id;
        s.visible = true;
        s.shows_sep = true;
    }
    this
}
unsafe extern "C" fn tb_init_coder(this: u64, _: u64, c: u64) -> u64 {
    let id = super::nib::coder_object(c, "NSToolbarIdentifier");
    let vis = super::nib::coder_bool(c, "NSToolbarPrefersToBeShown").unwrap_or(true);
    let dm = super::nib::coder_int(c, "NSToolbarDisplayMode").unwrap_or(1) as u64;
    let sm = super::nib::coder_int(c, "NSToolbarSizeMode").unwrap_or(1) as u64;
    let del = super::nib::coder_object(c, "NSToolbarDelegate");
    let centered = super::nib::coder_object(c, "NSToolbarCenteredItemIdentifier");
    let id_dict = super::nib::coder_object(c, "NSToolbarIBIdentifiedItems");
    let allowed_arr = super::nib::coder_object(c, "NSToolbarIBAllowedItems");
    let default_arr = super::nib::coder_object(c, "NSToolbarIBDefaultItems");

    let mut identified = std::collections::HashMap::new();
    if id_dict != 0 {
        let keys = unsafe { objc::msg_send(id_dict, "allKeys", &[]) };
        let n = unsafe { objc::msg_send(keys, "count", &[]) };
        for i in 0..n {
            let k = unsafe { objc::msg_send(keys, "objectAtIndex:", &[i]) };
            let v = unsafe { objc::msg_send(id_dict, "objectForKey:", &[k]) };
            let ks = text(k);
            if !ks.is_empty() && v != 0 {
                retain_obj(v);
                if let Some(is) = tbis(v) {
                    is.toolbar = this;
                }
                identified.insert(ks, v);
            }
        }
    }
    if allowed_arr != 0 {
        let n = unsafe { objc::msg_send(allowed_arr, "count", &[]) };
        for i in 0..n {
            let el = unsafe { objc::msg_send(allowed_arr, "objectAtIndex:", &[i]) };
            if el != 0 && is_kind(el, "NSToolbarItem") {
                let ks = text(unsafe { objc::msg_send(el, "itemIdentifier", &[]) });
                if !ks.is_empty() && !identified.contains_key(&ks) {
                    retain_obj(el);
                    if let Some(is) = tbis(el) {
                        is.toolbar = this;
                    }
                    identified.insert(ks, el);
                }
            }
        }
    }
    let mut default_ids = Vec::new();
    if default_arr != 0 {
        let n = unsafe { objc::msg_send(default_arr, "count", &[]) };
        for i in 0..n {
            let el = unsafe { objc::msg_send(default_arr, "objectAtIndex:", &[i]) };
            if el == 0 {
                continue;
            }
            if is_kind(el, "NSToolbarItem") {
                let ks = text(unsafe { objc::msg_send(el, "itemIdentifier", &[]) });
                if !ks.is_empty() {
                    if !identified.contains_key(&ks) {
                        retain_obj(el);
                        if let Some(is) = tbis(el) {
                            is.toolbar = this;
                        }
                        identified.insert(ks.clone(), el);
                    }
                    default_ids.push(ks);
                }
            } else {
                let ks = text(el);
                if !ks.is_empty() {
                    default_ids.push(ks);
                }
            }
        }
    }
    if let Some(s) = tbs(this) {
        if id != 0 {
            retain_obj(id);
            s.ident = id;
        }
        if centered != 0 {
            retain_obj(centered);
            s.centered_id = centered;
        }
        s.visible = vis;
        s.display_mode = dm;
        s.size_mode = sm;
        s.shows_sep = true;
        s.delegate = del;
        s.identified_items = identified;
        s.default_ids = default_ids;
    }
    this
}

fn tb_resolve_single_item(tb: u64, id: &str, delegate: u64) -> u64 {
    if id.is_empty() {
        return 0;
    }
    if let Some(found) = tbs(tb).and_then(|s| s.identified_items.get(id).copied()) {
        return found;
    }
    let sys_cls = match id {
        "NSToolbarFlexibleSpaceItem" => class("NSToolbarFlexibleSpaceItem"),
        "NSToolbarSpaceItem" => class("NSToolbarSpaceItem"),
        "NSToolbarSidebarTrackingSeparatorItem"
        | "NSToolbarPrimarySidebarTrackingSeparatorItem"
        | "NSToolbarSeparatorItem" => class("NSTrackingSeparatorToolbarItem"),
        _ => 0,
    };
    if sys_cls != 0 {
        let it = unsafe { objc::msg_send(sys_cls, "alloc", &[]) };
        let it = unsafe { objc::msg_send(it, "initWithItemIdentifier:", &[ns(id)]) };
        if let Some(is) = tbis(it) {
            is.toolbar = tb;
        }
        if let Some(s) = tbs(tb) {
            s.identified_items.insert(id.to_string(), it);
        }
        return it;
    }
    if delegate != 0 && responds(delegate, "toolbar:itemForItemIdentifier:willBeInsertedIntoToolbar:") {
        let f: extern "C" fn(u64, u64, u64, u64, u8) -> u64 =
            unsafe { std::mem::transmute(objc::resolve("_objc_msgSend").unwrap()) };
        let it = f(delegate, objc::selector("toolbar:itemForItemIdentifier:willBeInsertedIntoToolbar:"), tb, ns(id), 1);
        if it != 0 {
            retain_obj(it);
            if let Some(is) = tbis(it) {
                is.toolbar = tb;
            }
            return it;
        }
    }
    0
}

fn tb_materialize_items(tb: u64) {
    if tb == 0 {
        return;
    }
    let (already, materializing, delegate, default_ids, queried) = match tbs(tb) {
        Some(s) => (!s.items.is_empty(), s.materializing, s.delegate, s.default_ids.clone(), s.delegate_queried),
        None => return,
    };
    if materializing || (already && (delegate == 0 || queried)) {
        return;
    }
    if already && delegate == 0 {
        return;
    }
    if let Some(s) = tbs(tb) {
        s.materializing = true;
    }
    let mut ids: Vec<String> = Vec::new();
    if delegate != 0 && responds(delegate, "toolbarDefaultItemIdentifiers:") {
        let arr = unsafe { objc::msg_send(delegate, "toolbarDefaultItemIdentifiers:", &[tb]) };
        if arr != 0 {
            let n = unsafe { objc::msg_send(arr, "count", &[]) };
            for i in 0..n {
                let s = text(unsafe { objc::msg_send(arr, "objectAtIndex:", &[i]) });
                if !s.is_empty() {
                    ids.push(s);
                }
            }
        }
        if let Some(s) = tbs(tb) {
            s.delegate_queried = true;
        }
    }
    if ids.is_empty() && !already {
        ids = default_ids;
    }
    if !ids.is_empty() {
        let mut built = Vec::new();
        for id in ids {
            let it = tb_resolve_single_item(tb, &id, delegate);
            if it != 0 {
                retain_obj(it);
                if let Some(is) = tbis(it) {
                    is.toolbar = tb;
                }
                if delegate != 0 && responds(delegate, "toolbarWillAddItem:") {
                    let info = unsafe {
                        objc::msg_send(class("NSDictionary"), "dictionaryWithObject:forKey:", &[it, ns("item")])
                    };
                    let note = unsafe {
                        objc::msg_send(
                            class("NSNotification"),
                            "notificationWithName:object:userInfo:",
                            &[ns("NSToolbarWillAddItemNotification"), tb, info],
                        )
                    };
                    unsafe { objc::msg_send(delegate, "toolbarWillAddItem:", &[note]) };
                }
                built.push(it);
            }
        }
        if !built.is_empty() {
            if let Some(s) = tbs(tb) {
                s.items = built;
            }
        }
    }
    if let Some(s) = tbs(tb) {
        s.materializing = false;
    }
}

fn toolbar_height(win: u64) -> f64 {
    let tb = ws(win).map(|w| w.toolbar).unwrap_or(0);
    if tb == 0 {
        return 0.0;
    }
    tb_materialize_items(tb);
    let active = tbs(tb).map(|s| s.visible && !s.items.is_empty()).unwrap_or(false);
    if active { TOOLBAR_H } else { 0.0 }
}

fn find_first_split_divider_x(v: u64) -> Option<f64> {
    if v == 0 {
        return None;
    }
    if is_kind(v, "NSSplitView") && with_sv(v, |s| s.vertical) {
        let panes = sv_views_list(v);
        for p in panes {
            if unsafe { sv_is_sub_collapsed(v, 0, p) } == 0 {
                let pf = view::frame(p);
                if pf.size.width > 20.0 {
                    return Some(pf.origin.x + pf.size.width);
                }
                break;
            }
        }
    }
    for sub in view::subviews(v) {
        if let Some(x) = find_first_split_divider_x(sub) {
            return Some(x);
        }
    }
    None
}

fn sync_window_toolbar(win: u64) {
    let (fv, content, tb, fr) = match ws(win) {
        Some(w) => (w.frame_view, w.content, w.toolbar, w.frame),
        None => return,
    };
    if fv == 0 {
        return;
    }
    let th = toolbar_height(win);
    let want_cr = rect(0.0, 0.0, fr.size.width, (fr.size.height - th).max(1.0));
    if content != 0 && view::superview(content) == fv && !rect_eq(view::frame(content), want_cr) {
        unsafe { send_r(content, "setFrame:", want_cr) };
    }
    if th <= 0.0 || tb == 0 {
        if tb != 0 {
            let bv = tbs(tb).map(|s| s.bar_view).unwrap_or(0);
            if bv != 0 && view::superview(bv) == fv {
                unsafe { objc::msg_send(bv, "setHidden:", &[1]) };
            }
        }
        return;
    }
    let mut bv = tbs(tb).map(|s| s.bar_view).unwrap_or(0);
    let bar_r = rect(0.0, (fr.size.height - th).max(0.0), fr.size.width, th);
    if bv == 0 {
        bv = unsafe { objc::msg_send(class("OBToolbarView"), "alloc", &[]) };
        bv = unsafe { send_r(bv, "initWithFrame:", bar_r) };
        BAR_VIEW_TB.lock().unwrap_or_else(|e| e.into_inner()).insert(bv, tb);
        if let Some(s) = tbs(tb) {
            s.bar_view = bv;
        }
    }
    if view::superview(bv) != fv {
        view::add_subview(fv, bv, None);
    }
    unsafe { objc::msg_send(bv, "setHidden:", &[0]) };
    if !rect_eq(view::frame(bv), bar_r) {
        unsafe { send_r(bv, "setFrame:", bar_r) };
    }

    // Lay out toolbar items left-to-right inside `OBToolbarView`.
    let items = tbs(tb).map(|s| s.items.clone()).unwrap_or_default();
    let split_x = find_first_split_divider_x(content);
    let pad_x = 12.0_f64;
    let gap = 8.0_f64;

    enum Kind {
        Flex,
        Space(f64),
        TrackSep,
        View(u64, f64, f64),
        Draw(f64),
    }
    let mut specs: Vec<(u64, Kind)> = Vec::with_capacity(items.len());
    let mut active_views: Vec<u64> = Vec::new();
    for &it in &items {
        let id = text(unsafe { objc::msg_send(it, "itemIdentifier", &[]) });
        if is_kind(it, "NSToolbarFlexibleSpaceItem") || id == "NSToolbarFlexibleSpaceItem" {
            specs.push((it, Kind::Flex));
            continue;
        }
        if is_kind(it, "NSToolbarSpaceItem") || id == "NSToolbarSpaceItem" {
            let sw = tbis(it).map(|s| s.min_size.width).unwrap_or(0.0);
            specs.push((it, Kind::Space(if sw > 0.0 { sw } else { 20.0 })));
            continue;
        }
        if is_kind(it, "NSTrackingSeparatorToolbarItem") || id.contains("TrackingSeparator") {
            specs.push((it, Kind::TrackSep));
            continue;
        }
        let v = unsafe { objc::msg_send(it, "view", &[]) };
        if v != 0 {
            active_views.push(v);
            let vf = view::frame(v);
            let intr = unsafe { get_s(v, "intrinsicContentSize") };
            let (min_s, max_s) = tbis(it).map(|s| (s.min_size, s.max_size)).unwrap_or((size(0.0, 0.0), size(0.0, 0.0)));
            let mut w = if vf.size.width > 4.0 {
                vf.size.width
            } else if intr.width > 4.0 {
                intr.width
            } else if is_kind(v, "NSSearchField") || is_kind(it, "NSSearchToolbarItem") {
                180.0
            } else {
                36.0
            };
            if is_kind(v, "NSSearchField") || is_kind(it, "NSSearchToolbarItem") {
                w = w.clamp(130.0, 220.0);
            }
            if min_s.width > 0.0 {
                w = w.max(min_s.width);
            }
            if max_s.width > 0.0 && max_s.width < 5000.0 {
                w = w.min(max_s.width.max(min_s.width));
            }
            let mut h = if vf.size.height > 4.0 {
                vf.size.height
            } else if intr.height > 4.0 {
                intr.height
            } else {
                24.0
            };
            h = h.clamp(18.0, th - 8.0);
            specs.push((it, Kind::View(v, w, h)));
        } else {
            let lbl = text(unsafe { objc::msg_send(it, "label", &[]) });
            let img = unsafe { objc::msg_send(it, "image", &[]) };
            let dm = tbs(tb).map(|s| s.display_mode).unwrap_or(1);
            let w = if img != 0 && (dm == 2 || lbl.is_empty()) {
                30.0
            } else if !lbl.is_empty() {
                (super::text::measure_text(&lbl, 0, None).width + 16.0).clamp(32.0, 96.0)
            } else {
                30.0
            };
            specs.push((it, Kind::Draw(w)));
        }
    }

    // Detach stale toolbar subviews no longer in `items`.
    for sub in view::subviews(bv) {
        if !active_views.contains(&sub) {
            view::remove_from_superview(sub, true);
        }
    }

    // Two-segment layout if a tracking separator is present and we know the split divider X;
    // otherwise single-row flex layout across the full toolbar width.
    let track_pos = split_x.and_then(|sx| {
        specs
            .iter()
            .position(|(_, k)| matches!(k, Kind::TrackSep))
            .map(|idx| (idx, sx))
    });

    let mut rects: Vec<(u64, NSRect)> = Vec::new();
    let layout_slice = |slice: &[(u64, Kind)], x_start: f64, x_end: f64, rects: &mut Vec<(u64, NSRect)>| {
        let mut fixed = 0.0;
        let mut flex_n = 0usize;
        let mut vis_count = 0usize;
        for (_, k) in slice {
            match *k {
                Kind::Flex => flex_n += 1,
                Kind::Space(w) => {
                    fixed += w;
                    vis_count += 1;
                }
                Kind::TrackSep => {}
                Kind::View(_, w, _) | Kind::Draw(w) => {
                    fixed += w;
                    vis_count += 1;
                }
            }
        }
        let gaps = if vis_count > 1 { (vis_count - 1) as f64 * gap } else { 0.0 };
        let avail = (x_end - x_start - fixed - gaps).max(0.0);
        let flex_w = if flex_n > 0 { avail / flex_n as f64 } else { 0.0 };
        let mut x = x_start;
        for (it, k) in slice {
            match *k {
                Kind::Flex => {
                    x += flex_w;
                }
                Kind::Space(w) => {
                    x += w + gap;
                }
                Kind::TrackSep => {}
                Kind::View(v, w, h) => {
                    if view::superview(v) != bv {
                        view::add_subview(bv, v, None);
                    }
                    let vr = rect(x.round(), ((th - h) * 0.5).round(), w.round(), h.round());
                    if !rect_eq(view::frame(v), vr) {
                        unsafe { send_r(v, "setFrame:", vr) };
                    }
                    rects.push((*it, vr));
                    x += w + gap;
                }
                Kind::Draw(w) => {
                    let dr = rect(x.round(), ((th - 26.0) * 0.5).round(), w.round(), 26.0);
                    rects.push((*it, dr));
                    x += w + gap;
                }
            }
        }
    };

    if let Some((t_idx, sx)) = track_pos {
        layout_slice(&specs[..t_idx], pad_x, (sx - pad_x).max(pad_x), &mut rects);
        layout_slice(&specs[t_idx + 1..], sx + pad_x, (fr.size.width - pad_x).max(sx + pad_x), &mut rects);
    } else {
        layout_slice(&specs, pad_x, (fr.size.width - pad_x).max(pad_x), &mut rects);
    }

    if let Some(s) = tbs(tb) {
        s.item_rects = rects;
        s.split_sep_x = split_x;
    }
}

unsafe extern "C" fn ob_tbv_draw(this: u64, _: u64, _dirty: NSRect) {
    let ctx = graphics::current_cg();
    if ctx.is_null() {
        return;
    }
    let tb = BAR_VIEW_TB.lock().unwrap_or_else(|e| e.into_inner()).get(&this).copied().unwrap_or(0);
    if tb == 0 {
        return;
    }
    let b = view::bounds(this);
    let dark = super::appearance::is_dark();
    let (shows_sep, dm, item_rects, split_x) = tbs(tb)
        .map(|s| (s.shows_sep, s.display_mode, s.item_rects.clone(), s.split_sep_x))
        .unwrap_or((true, 1, Vec::new(), None));

    unsafe {
        cg::CGContextSaveGState(ctx);
        let (br, bg, bb) = if dark { (0.16, 0.16, 0.18) } else { (0.95, 0.95, 0.96) };
        cg::CGContextSetRGBFillColor(ctx, br, bg, bb, 1.0);
        cg::CGContextFillRect(ctx, b);

        let sep_rgba = if dark { (1.0, 1.0, 1.0, 0.10) } else { (0.0, 0.0, 0.0, 0.12) };
        if shows_sep {
            cg::CGContextSetRGBFillColor(ctx, sep_rgba.0, sep_rgba.1, sep_rgba.2, sep_rgba.3);
            cg::CGContextFillRect(ctx, rect(0.0, (b.size.height - 1.0).max(0.0), b.size.width, 1.0));
        }
        if let Some(sx) = split_x {
            cg::CGContextSetRGBFillColor(ctx, sep_rgba.0, sep_rgba.1, sep_rgba.2, sep_rgba.3);
            cg::CGContextFillRect(ctx, rect(sx, 0.0, 1.0, b.size.height));
        }
        cg::CGContextRestoreGState(ctx);
    }

    let font: u64 = unsafe {
        let f: extern "C" fn(u64, u64, f64) -> u64 = std::mem::transmute(objc::resolve("_objc_msgSend").unwrap());
        f(class("NSFont"), objc::selector("systemFontOfSize:"), 11.0)
    };
    let mk_rgba = |cr: f64, cg_v: f64, cb: f64, ca: f64| -> u64 {
        unsafe {
            let f: extern "C" fn(u64, u64, f64, f64, f64, f64) -> u64 =
                std::mem::transmute(objc::resolve("_objc_msgSend").unwrap());
            f(class("NSColor"), objc::selector("colorWithSRGBRed:green:blue:alpha:"), cr, cg_v, cb, ca)
        }
    };
    for (it, r) in item_rects {
        if unsafe { objc::msg_send(it, "view", &[]) } != 0 {
            continue;
        }
        let enabled = unsafe { objc::msg_send(it, "isEnabled", &[]) } != 0;
        let bordered = unsafe { objc::msg_send(it, "isBordered", &[]) } != 0;
        let img = unsafe { objc::msg_send(it, "image", &[]) };
        let mut lbl = text(unsafe { objc::msg_send(it, "title", &[]) });
        if lbl.is_empty() {
            lbl = text(unsafe { objc::msg_send(it, "label", &[]) });
        }
        let alpha = if enabled { 0.88 } else { 0.38 };
        if bordered {
            let fill = if dark { [1.0, 1.0, 1.0, 0.07] } else { [0.0, 0.0, 0.0, 0.05] };
            unsafe {
                let p = cgpath::CGPathCreateMutable();
                cgpath::CGPathAddRoundedRect(p, std::ptr::null(), r, 5.0, 5.0);
                cg::CGContextSaveGState(ctx);
                cg::CGContextSetRGBFillColor(ctx, fill[0], fill[1], fill[2], fill[3]);
                cg::CGContextBeginPath(ctx);
                cg::CGContextAddPath(ctx, p);
                cg::CGContextFillPath(ctx);
                cg::CGContextRestoreGState(ctx);
                cf::release(p);
            }
        }
        if img != 0 && dm != 3 {
            let isz = unsafe { get_s(img, "size") };
            let iw = if isz.width > 1.0 { isz.width.min(18.0) } else { 16.0 };
            let ih = if isz.height > 1.0 { isz.height.min(18.0) } else { 16.0 };
            let ir = rect(r.origin.x + (r.size.width - iw) * 0.5, r.origin.y + (r.size.height - ih) * 0.5, iw, ih);
            unsafe { send_r(img, "drawInRect:", ir) };
        } else if !lbl.is_empty() {
            let fg = if dark { mk_rgba(1.0, 1.0, 1.0, alpha) } else { mk_rgba(0.08, 0.08, 0.10, alpha) };
            super::text::draw_text_aligned(&lbl, r, font, fg, 2, true, true);
        }
    }
}

unsafe extern "C" fn ob_tbv_mouse_down(this: u64, _: u64, ev: u64) {
    let tb = BAR_VIEW_TB.lock().unwrap_or_else(|e| e.into_inner()).get(&this).copied().unwrap_or(0);
    if tb == 0 {
        return;
    }
    let Some(e) = event::get(ev) else { return };
    let local = view::convert_point(point(e.x, e.y), 0, this);
    let rects = tbs(tb).map(|s| s.item_rects.clone()).unwrap_or_default();
    for (it, r) in rects {
        if unsafe { objc::msg_send(it, "view", &[]) } == 0 && contains(r, local) {
            if unsafe { objc::msg_send(it, "isEnabled", &[]) } == 0 {
                return;
            }
            let act = unsafe { objc::msg_send(it, "action", &[]) };
            let tgt = unsafe { objc::msg_send(it, "target", &[]) };
            if act != 0 {
                let app = super::app::shared();
                unsafe { objc::msg_send(app, "sendAction:to:from:", &[act, tgt, it]) };
            }
            return;
        }
    }
}

unsafe extern "C" fn tb_ident(this: u64, _: u64) -> u64 { tbs(this).map(|s| s.ident).unwrap_or(0) }
unsafe extern "C" fn tb_delegate(this: u64, _: u64) -> u64 { tbs(this).map(|s| s.delegate).unwrap_or(0) }
unsafe extern "C" fn tb_set_delegate(this: u64, _: u64, d: u64) {
    let win = if let Some(s) = tbs(this) {
        s.delegate = d;
        s.delegate_queried = false;
        s.owner_win
    } else {
        0
    };
    tb_materialize_items(this);
    if win != 0 {
        sync_window_toolbar(win);
        let f = frame_of(win);
        add_dirty(win, rect(0.0, 0.0, f.size.width, f.size.height));
    }
}
unsafe extern "C" fn tb_items(this: u64, _: u64) -> u64 {
    tb_materialize_items(this);
    array_of(&tbs(this).map(|s| s.items.clone()).unwrap_or_default())
}
unsafe extern "C" fn tb_visible(this: u64, _: u64) -> u64 { yes(tbs(this).map(|s| s.visible).unwrap_or(true)) }
unsafe extern "C" fn tb_set_visible(this: u64, _: u64, b: u8) {
    let win = if let Some(s) = tbs(this) {
        s.visible = b != 0;
        s.owner_win
    } else {
        0
    };
    if win != 0 {
        sync_window_toolbar(win);
        let f = frame_of(win);
        add_dirty(win, rect(0.0, 0.0, f.size.width, f.size.height));
    }
}
unsafe extern "C" fn tb_display_mode(this: u64, _: u64) -> u64 { tbs(this).map(|s| s.display_mode).unwrap_or(1) }
unsafe extern "C" fn tb_set_display_mode(this: u64, _: u64, m: u64) {
    let win = if let Some(s) = tbs(this) { s.display_mode = m; s.owner_win } else { 0 };
    if win != 0 { sync_window_toolbar(win); }
}
unsafe extern "C" fn tb_size_mode(this: u64, _: u64) -> u64 { tbs(this).map(|s| s.size_mode).unwrap_or(1) }
unsafe extern "C" fn tb_set_size_mode(this: u64, _: u64, m: u64) {
    if let Some(s) = tbs(this) { s.size_mode = m; }
}
unsafe extern "C" fn tb_shows_sep(this: u64, _: u64) -> u64 { yes(tbs(this).map(|s| s.shows_sep).unwrap_or(true)) }
unsafe extern "C" fn tb_set_shows_sep(this: u64, _: u64, b: u8) {
    let bv = if let Some(s) = tbs(this) { s.shows_sep = b != 0; s.bar_view } else { 0 };
    if bv != 0 { view::set_needs_display(bv, None); }
}
unsafe extern "C" fn tb_centered_id(this: u64, _: u64) -> u64 { tbs(this).map(|s| s.centered_id).unwrap_or(0) }
unsafe extern "C" fn tb_set_centered_id(this: u64, _: u64, id: u64) {
    let c = if id != 0 { unsafe { objc::msg_send(id, "copy", &[]) } } else { 0 };
    if let Some(s) = tbs(this) { s.centered_id = c; }
}
unsafe extern "C" fn tb_selected_id(this: u64, _: u64) -> u64 { tbs(this).map(|s| s.selected_id).unwrap_or(0) }
unsafe extern "C" fn tb_set_selected_id(this: u64, _: u64, id: u64) {
    let c = if id != 0 { unsafe { objc::msg_send(id, "copy", &[]) } } else { 0 };
    if let Some(s) = tbs(this) { s.selected_id = c; }
}
unsafe extern "C" fn tb_insert_item(this: u64, _: u64, ident: u64, idx: i64) {
    tb_materialize_items(this);
    let id = text(ident);
    let del = tbs(this).map(|s| s.delegate).unwrap_or(0);
    let it = tb_resolve_single_item(this, &id, del);
    if it == 0 {
        return;
    }
    retain_obj(it);
    let win = if let Some(s) = tbs(this) {
        let pos = (idx.max(0) as usize).min(s.items.len());
        s.items.insert(pos, it);
        s.owner_win
    } else {
        0
    };
    if win != 0 {
        sync_window_toolbar(win);
        let f = frame_of(win);
        add_dirty(win, rect(0.0, 0.0, f.size.width, f.size.height));
    }
}
unsafe extern "C" fn tb_remove_item(this: u64, _: u64, idx: i64) {
    let (removed, win) = if let Some(s) = tbs(this) {
        let r = if idx >= 0 && (idx as usize) < s.items.len() {
            Some(s.items.remove(idx as usize))
        } else {
            None
        };
        (r, s.owner_win)
    } else {
        (None, 0)
    };
    if let Some(it) = removed {
        release_obj(it);
        if win != 0 {
            sync_window_toolbar(win);
            let f = frame_of(win);
            add_dirty(win, rect(0.0, 0.0, f.size.width, f.size.height));
        }
    }
}

struct ToolbarItemState {
    ident: u64,
    label: u64,
    title: u64,
    view: u64,
    image: u64,
    target: u64,
    action: u64,
    enabled: bool,
    bordered: bool,
    navigational: bool,
    min_size: NSSize,
    max_size: NSSize,
    tag: i64,
    toolbar: u64,
    subitems: Vec<u64>,
    sel_index: i64,
}
impl Default for ToolbarItemState {
    fn default() -> Self {
        Self {
            ident: 0,
            label: 0,
            title: 0,
            view: 0,
            image: 0,
            target: 0,
            action: 0,
            enabled: true,
            bordered: false,
            navigational: false,
            min_size: size(0.0, 0.0),
            max_size: size(0.0, 0.0),
            tag: 0,
            toolbar: 0,
            subitems: Vec::new(),
            sel_index: -1,
        }
    }
}
fn tbis(obj: u64) -> Option<&'static mut ToolbarItemState> { st_of::<ToolbarItemState>(obj, "NSToolbarItem") }
unsafe extern "C" fn tbi_init_id(this: u64, _: u64, id: u64) -> u64 {
    retain_obj(id);
    if let Some(s) = tbis(this) { s.ident = id; }
    if is_kind(this, "NSSearchToolbarItem") && tbis(this).map(|s| s.view == 0).unwrap_or(false) {
        let sf = unsafe { objc::msg_send(class("NSSearchField"), "alloc", &[]) };
        let sf = unsafe { send_r(sf, "initWithFrame:", rect(0.0, 0.0, 180.0, 24.0)) };
        if let Some(s) = tbis(this) { s.view = sf; }
    }
    this
}
unsafe extern "C" fn tbi_init_coder(this: u64, _: u64, c: u64) -> u64 {
    let id = super::nib::coder_object(c, "NSToolbarItemIdentifier");
    let lbl = super::nib::coder_object(c, "NSToolbarItemLabel");
    let ttl = super::nib::coder_object(c, "NSToolbarItemTitle");
    let v = super::nib::coder_object(c, "NSToolbarItemView");
    let img = super::nib::coder_object(c, "NSToolbarItemImage");
    let min_s = super::nib::coder_size(c, "NSToolbarItemMinSize").unwrap_or(size(0.0, 0.0));
    let max_s = super::nib::coder_size(c, "NSToolbarItemMaxSize").unwrap_or(size(0.0, 0.0));
    if let Some(s) = tbis(this) {
        if id != 0 { retain_obj(id); s.ident = id; }
        if lbl != 0 { retain_obj(lbl); s.label = lbl; }
        if ttl != 0 { retain_obj(ttl); s.title = ttl; }
        if v != 0 { retain_obj(v); s.view = v; }
        if img != 0 { retain_obj(img); s.image = img; }
        s.enabled = super::nib::coder_bool(c, "NSToolbarItemEnabled").unwrap_or(true);
        s.bordered = super::nib::coder_bool(c, "NSToolbarItemBordered").unwrap_or(false);
        s.navigational = super::nib::coder_bool(c, "NSToolbarItemNavigational").unwrap_or(false);
        s.min_size = min_s;
        s.max_size = max_s;
        s.tag = super::nib::coder_int(c, "NSToolbarItemTag").unwrap_or(0);
    }
    if is_kind(this, "NSSearchToolbarItem") && tbis(this).map(|s| s.view == 0).unwrap_or(false) {
        let sf = super::nib::coder_object(c, "NSSearchToolbarItemSearchField");
        if sf != 0 {
            retain_obj(sf);
            if let Some(s) = tbis(this) { s.view = sf; }
        } else {
            let sf = unsafe { objc::msg_send(class("NSSearchField"), "alloc", &[]) };
            let sf = unsafe { send_r(sf, "initWithFrame:", rect(0.0, 0.0, 180.0, 24.0)) };
            if let Some(s) = tbis(this) { s.view = sf; }
        }
    }
    this
}
unsafe extern "C" fn tbi_ident(this: u64, _: u64) -> u64 { tbis(this).map(|s| s.ident).unwrap_or(0) }
unsafe extern "C" fn tbi_label(this: u64, _: u64) -> u64 { tbis(this).map(|s| s.label).unwrap_or(0) }
unsafe extern "C" fn tbi_set_label(this: u64, _: u64, l: u64) { retain_obj(l); if let Some(s) = tbis(this) { s.label = l; } }
unsafe extern "C" fn tbi_title(this: u64, _: u64) -> u64 {
    tbis(this).map(|s| if s.title != 0 { s.title } else { s.label }).unwrap_or(0)
}
unsafe extern "C" fn tbi_set_title(this: u64, _: u64, t: u64) { retain_obj(t); if let Some(s) = tbis(this) { s.title = t; } }
unsafe extern "C" fn tbi_view(this: u64, _: u64) -> u64 { tbis(this).map(|s| s.view).unwrap_or(0) }
unsafe extern "C" fn tbi_set_view(this: u64, _: u64, v: u64) { retain_obj(v); if let Some(s) = tbis(this) { s.view = v; } }
unsafe extern "C" fn tbi_image(this: u64, _: u64) -> u64 { tbis(this).map(|s| s.image).unwrap_or(0) }
unsafe extern "C" fn tbi_set_image(this: u64, _: u64, img: u64) { retain_obj(img); if let Some(s) = tbis(this) { s.image = img; } }
unsafe extern "C" fn tbi_target(this: u64, _: u64) -> u64 { tbis(this).map(|s| s.target).unwrap_or(0) }
unsafe extern "C" fn tbi_set_target(this: u64, _: u64, t: u64) { if let Some(s) = tbis(this) { s.target = t; } }
unsafe extern "C" fn tbi_action(this: u64, _: u64) -> u64 { tbis(this).map(|s| s.action).unwrap_or(0) }
unsafe extern "C" fn tbi_set_action(this: u64, _: u64, a: u64) { if let Some(s) = tbis(this) { s.action = a; } }
unsafe extern "C" fn tbi_enabled(this: u64, _: u64) -> u64 { yes(tbis(this).map(|s| s.enabled).unwrap_or(true)) }
unsafe extern "C" fn tbi_set_enabled(this: u64, _: u64, b: u8) { if let Some(s) = tbis(this) { s.enabled = b != 0; } }
unsafe extern "C" fn tbi_bordered(this: u64, _: u64) -> u64 { yes(tbis(this).map(|s| s.bordered).unwrap_or(false)) }
unsafe extern "C" fn tbi_set_bordered(this: u64, _: u64, b: u8) { if let Some(s) = tbis(this) { s.bordered = b != 0; } }
unsafe extern "C" fn tbi_nav(this: u64, _: u64) -> u64 { yes(tbis(this).map(|s| s.navigational).unwrap_or(false)) }
unsafe extern "C" fn tbi_set_nav(this: u64, _: u64, b: u8) { if let Some(s) = tbis(this) { s.navigational = b != 0; } }
unsafe extern "C" fn tbi_min_size(this: u64, _: u64) -> NSSize { tbis(this).map(|s| s.min_size).unwrap_or(size(0.0, 0.0)) }
unsafe extern "C" fn tbi_set_min_size(this: u64, _: u64, sz: NSSize) { if let Some(s) = tbis(this) { s.min_size = sz; } }
unsafe extern "C" fn tbi_max_size(this: u64, _: u64) -> NSSize { tbis(this).map(|s| s.max_size).unwrap_or(size(0.0, 0.0)) }
unsafe extern "C" fn tbi_set_max_size(this: u64, _: u64, sz: NSSize) { if let Some(s) = tbis(this) { s.max_size = sz; } }
unsafe extern "C" fn tbi_tag(this: u64, _: u64) -> i64 { tbis(this).map(|s| s.tag).unwrap_or(0) }
unsafe extern "C" fn tbi_set_tag(this: u64, _: u64, t: i64) { if let Some(s) = tbis(this) { s.tag = t; } }
unsafe extern "C" fn tbi_toolbar(this: u64, _: u64) -> u64 { tbis(this).map(|s| s.toolbar).unwrap_or(0) }
unsafe extern "C" fn tbi_subitems(this: u64, _: u64) -> u64 { array_of(&tbis(this).map(|s| s.subitems.clone()).unwrap_or_default()) }
unsafe extern "C" fn tbi_set_subitems(this: u64, _: u64, arr: u64) {
    let mut v = Vec::new();
    if arr != 0 {
        let n = unsafe { objc::msg_send(arr, "count", &[]) };
        for i in 0..n {
            let it = unsafe { objc::msg_send(arr, "objectAtIndex:", &[i]) };
            if it != 0 { retain_obj(it); v.push(it); }
        }
    }
    if let Some(s) = tbis(this) { s.subitems = v; }
}
unsafe extern "C" fn tbi_sel_index(this: u64, _: u64) -> i64 { tbis(this).map(|s| s.sel_index).unwrap_or(-1) }
unsafe extern "C" fn tbi_set_sel_index(this: u64, _: u64, i: i64) { if let Some(s) = tbis(this) { s.sel_index = i; } }
unsafe extern "C" fn tbi_search_field(this: u64, _: u64) -> u64 {
    let cur = tbis(this).map(|s| s.view).unwrap_or(0);
    if cur != 0 {
        return cur;
    }
    let sf = unsafe { objc::msg_send(class("NSSearchField"), "alloc", &[]) };
    let sf = unsafe { send_r(sf, "initWithFrame:", rect(0.0, 0.0, 180.0, 24.0)) };
    if let Some(s) = tbis(this) { s.view = sf; }
    sf
}
unsafe extern "C" fn tbi_pref_search_w(_: u64, _: u64) -> f64 { 180.0 }
unsafe extern "C" fn tbi_tracking_sep(cls: u64, _: u64, id: u64, _sv: u64, _idx: i64) -> u64 {
    let o = unsafe { objc::msg_send(cls, "alloc", &[]) };
    let o = unsafe { objc::msg_send(o, "initWithItemIdentifier:", &[id]) };
    objc::push_autorelease(o)
}
