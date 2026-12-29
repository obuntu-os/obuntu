//! Puts a picture a program's own renderer (Metal, OpenGL) made where its view is in the window.
//! With nothing over it, it goes straight there; otherwise the window is drawn again with it.

use crate::state::{store, view_is_flipped};
use crate::window::windows;
use obuntu_bridge_cg::{frames, CGImage, CGRect};
use std::sync::Arc;

/// Where in its window something is.
#[derive(Debug, PartialEq, Clone, Copy)]
struct Place {
    /// In points from the window's top left corner; `seen` is as much of it as shows.
    at: CGRect,
    seen: CGRect,
    /// Something is drawn over it, or it is turned, faded or scrolled in a way of its own.
    covered: bool,
}
fn meet(a: CGRect, b: CGRect) -> CGRect {
    let (x, y) = (a.origin.x.max(b.origin.x), a.origin.y.max(b.origin.y));
    let (r, d) = ((a.origin.x + a.size.width).min(b.origin.x + b.size.width), (a.origin.y + a.size.height).min(b.origin.y + b.size.height));
    CGRect::new(x, y, (r - x).max(0.0), (d - y).max(0.0))
}
fn is_empty(r: CGRect) -> bool {
    r.size.width <= 0.0 || r.size.height <= 0.0
}
/// Looks for a view, or the one with a layer, below `view`, whose own place is given.
fn find(view: usize, owner: usize, at: CGRect, clip: CGRect, covered: bool) -> Option<Place> {
    let (subs, layer, bounds, clips) = {
        let st = store().lock().ok()?;
        let v = st.views.get(&view)?;
        if v.hidden {
            return None;
        }
        (v.subviews.clone(), v.objc_layer, v.bounds, v.clips_to_bounds)
    };
    let shown = |s: &usize| store().lock().is_ok_and(|st| st.views.get(s).is_some_and(|v| !v.hidden && v.alpha > 0.0));
    if view == owner || layer != 0 && layer == owner {
        return Some(Place { at, seen: meet(at, clip), covered: covered || subs.iter().any(shown) });
    }
    let clip = if clips { meet(clip, at) } else { clip };
    let down = view_is_flipped(view);
    let b = bounds.filter(|b| !is_empty(*b));
    let scaled = b.is_some_and(|b| b.size.width != at.size.width || b.size.height != at.size.height);
    let (dx, dy) = b.map_or((0.0, 0.0), |b| (b.origin.x, if down { b.origin.y } else { -b.origin.y }));
    let place = |s: usize| {
        let st = store().lock().ok()?;
        let f = st.views.get(&s)?.frame;
        let top = if down { f.origin.y } else { at.size.height - f.origin.y - f.size.height };
        Some(CGRect::new(at.origin.x + f.origin.x - dx, at.origin.y + top - dy, f.size.width, f.size.height))
    };
    for (i, &s) in subs.iter().enumerate() {
        let Some(p) = place(s) else { continue };
        if let Some(mut found) = find(s, owner, p, clip, covered || scaled) {
            found.covered |= subs[i + 1..].iter().any(|o| shown(o) && place(*o).is_some_and(|o| !is_empty(meet(o, found.seen))));
            return Some(found);
        }
    }
    None
}

thread_local!(static DRAWING: std::cell::Cell<u32> = const { std::cell::Cell::new(0) });
/// While a window is drawn: a frame made for that is in it, and is no reason to draw it again.
pub(crate) struct Drawing;
impl Drawing {
    pub(crate) fn begin() -> Self {
        DRAWING.set(DRAWING.get() + 1);
        Drawing
    }
}
impl Drop for Drawing {
    fn drop(&mut self) {
        DRAWING.set(DRAWING.get() - 1);
    }
}

/// Shows a picture of a layer or view, straight away if it can.
pub fn show(owner: usize, picture: CGImage) {
    let picture = Arc::new(picture);
    frames::keep(owner, picture.clone());
    if DRAWING.get() > 0 {
        return;
    }
    let roots: Vec<(usize, usize, CGRect)> = {
        let Ok(all) = windows().lock() else { return };
        all.iter().filter(|(_, w)| !w.closed).map(|(&w, s)| (w, s.frame_view, CGRect::new(0.0, 0.0, s.frame.size.width, s.frame.size.height))).collect()
    };
    let found = roots.iter().find_map(|&(w, root, all)| Some((w, find(root, owner, all, all, false)?)));
    let Some((win, place)) = found else {
        // A layer inside of other layers: whichever window it is in is drawn again.
        obuntu_bridge_cg::layer_tree_changed();
        return wake();
    };
    let over = crate::menus::is_over(win) || crate::panels::is_over(win) || crate::panels::is_seated(win) || crate::dragging::is_over(win);
    let Ok(mut all) = windows().lock() else { return };
    let Some(w) = all.get_mut(&win) else { return };
    let whole = |v: f64| (v - v.round()).abs() < 1e-6;
    let s = w.scale() as f64;
    let px = CGRect::new(place.at.origin.x * s, place.at.origin.y * s, place.at.size.width * s, place.at.size.height * s);
    let exact = (picture.width as f64 - px.size.width).abs() < 1.0 && (picture.height as f64 - px.size.height).abs() < 1.0 && whole(px.origin.x) && whole(px.origin.y);
    let solid = obuntu_abi_foundation::props::load_or(win as _, "alphaValue", 1.0f64.to_bits()) == 1.0f64.to_bits();
    let seen = CGRect::new(place.seen.origin.x * s, place.seen.origin.y * s, place.seen.size.width * s, place.seen.size.height * s);
    let (x, y) = (px.origin.x.round() as isize, px.origin.y.round() as isize);
    // Nothing else of a window it fills is to be seen, so nothing has to be drawn again.
    let fills = place.seen == place.at && place.at.size.width >= w.frame.size.width && place.at.size.height >= w.frame.size.height;
    if place.covered || !exact || !solid || w.dirty && !fills || w.wayland.is_none() || over {
        w.dirty = true;
        if wants_test_picture() {
            // The app is in the middle of showing its frame: nothing of it may be called here.
            put(&mut w.context, &picture, x, y, seen);
            let (width, height, rgba) = (w.context.width, w.context.height, w.context.pixels().to_vec());
            drop(all);
            save_test_picture(width, height, &rgba);
        }
        return wake();
    }
    put(&mut w.context, &picture, x, y, seen);
    w.dirty &= !fills;
    let _ = w.present();
    if wants_test_picture() {
        let (width, height, rgba) = (w.context.width, w.context.height, w.context.pixels().to_vec());
        drop(all);
        save_test_picture(width, height, &rgba);
    }
}
/// Copies a picture into a bitmap as it is, as much of it as is to be seen.
fn put(c: &mut obuntu_bridge_cg::CGContext, p: &CGImage, x: isize, y: isize, seen: CGRect) {
    let (cw, ch) = (c.width as isize, c.height as isize);
    let left = (seen.origin.x.round() as isize).max(x).max(0);
    let right = ((seen.origin.x + seen.size.width).round() as isize).min(x + p.width as isize).min(cw);
    let top = (seen.origin.y.round() as isize).max(y).max(0);
    let foot = ((seen.origin.y + seen.size.height).round() as isize).min(y + p.height as isize).min(ch);
    if left >= right {
        return;
    }
    let n = (right - left) as usize * 4;
    let to = c.pixels_mut();
    for row in top..foot {
        let from = ((row - y) * p.width as isize + left - x) as usize * 4;
        let at = (row * cw + left) as usize * 4;
        to[at..at + n].copy_from_slice(&p.rgba[from..from + n]);
    }
}
/// `OBUNTU_MAC_SCREENSHOT` is what the window looked like last, twice a second.
fn wants_test_picture() -> bool {
    use std::time::{Duration, Instant};
    static LAST: std::sync::Mutex<Option<Instant>> = std::sync::Mutex::new(None);
    if std::env::var_os("OBUNTU_MAC_SCREENSHOT").is_none() {
        return false;
    }
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    if last.is_some_and(|l| l.elapsed() < Duration::from_millis(500)) {
        return false;
    }
    *last = Some(Instant::now());
    true
}
fn save_test_picture(width: u32, height: u32, rgba: &[u8]) {
    if let Some(to) = std::env::var_os("OBUNTU_MAC_SCREENSHOT") {
        let _ = crate::window::write_picture(std::path::Path::new(&to), width, height, rgba);
    }
}
fn wake() {
    use obuntu_abi_darwin::runloop::{cf_runloop_get_main, cf_runloop_wake_up};
    cf_runloop_wake_up(cf_runloop_get_main());
}

/// A frame of a `CAMetalLayer`'s, as the Metal side tells of it.
pub fn metal(layer: usize, width: u32, height: u32, rgba: &[u8]) {
    let n = width as usize * height as usize * 4;
    if n == 0 || rgba.len() < n {
        return;
    }
    let mut rgba = rgba[..n].to_vec();
    if obuntu_bridge_cg::layer_is_opaque(layer) {
        rgba.chunks_exact_mut(4).for_each(|p| p[3] = 255);
    }
    show(layer, CGImage { width, height, rgba });
}

#[cfg(test)]
mod tests {
    use super::*;
    use obuntu_abi_foundation::support::*;

    #[test]
    fn a_picture_goes_where_its_view_is() {
        crate::init_appkit_classes();
        let _l = crate::KEY_WINDOW.lock().unwrap_or_else(|e| e.into_inner());
        let w = crate::window::create_window("Frames", 200, 100);
        let content = send(w, "contentView", &[]);
        let make = |x, y, w, h| crate::views::make_view_with_frame(CGRect::new(x, y, w, h));
        let (mine, over) = (make(20.0, 10.0, 50.0, 30.0), make(60.0, 10.0, 50.0, 30.0));
        send(content, "addSubview:", &[mine as usize]);
        let all = CGRect::new(0.0, 0.0, 200.0, 100.0);
        let root = windows().lock().unwrap()[&(w as usize)].frame_view;
        let p = find(root, mine as usize, all, all, false).unwrap();
        // Ten points from the foot is sixty from the top.
        assert_eq!((p.at, p.covered), (CGRect::new(20.0, 60.0, 50.0, 30.0), false));
        send(content, "addSubview:", &[over as usize]);
        assert!(find(root, mine as usize, all, all, false).unwrap().covered);
        send(over, "setHidden:", &[1]);
        assert!(!find(root, mine as usize, all, all, false).unwrap().covered);
        let red = CGImage { width: 50, height: 30, rgba: [255, 0, 0, 255].repeat(1500) };
        show(mine as usize, red);
        let (pw, ph, px) = crate::window::window_rgba_snapshot(w as usize).unwrap();
        let s = pw / 200;
        let at = |x: u32, y: u32| px[((y * s * pw + x * s) * 4) as usize..][..3].to_vec();
        assert_eq!(ph, 100 * s);
        assert_eq!((at(25, 65), at(68, 88)), (vec![255, 0, 0], vec![255, 0, 0]));
        assert_ne!(at(25, 55), vec![255, 0, 0]);
        crate::window::windows().lock().unwrap().remove(&(w as usize));
    }
}
