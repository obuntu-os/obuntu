//! `AVPlayerLayer`, and `AVMakeRectWithAspectRatioInsideRect`.

use super::display::{gravity, init_layer, set_gravity, show as show_in_layer, Picture};
use super::player;
use super::playeritem::picture_size;
use super::util::*;
use crate::cv;
use obuntu_abi_objc::runtime::{class_getMethodImplementation, object_getClass};
use obuntu_abi_objc::selector::intern_sel;
use obuntu_bridge_audio::args::swift_entry_addr;
use std::collections::HashMap;
use std::ffi::{c_char, c_void};
use std::sync::{Arc, Mutex};

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

/// The largest rectangle of the shape `w`:`h` centred in `r`.
fn fit(w: f64, h: f64, r: Rect) -> Rect {
    if w <= 0.0 || h <= 0.0 {
        return r;
    }
    let scale = (r.w / w).min(r.h / h);
    let (w, h) = (w * scale, h * scale);
    Rect { x: r.x + (r.w - w) / 2.0, y: r.y + (r.h - h) / 2.0, w, h }
}

obuntu_bridge_audio::by_value! {
    obuntu_av_make_rect: big |a| {
        let (w, h) = (a.f64(), a.f64());
        // Four doubles travel in registers on arm64, in memory on x86_64.
        if a.arm64() {
            let r = Rect { x: a.f64(), y: a.f64(), w: a.f64(), h: a.f64() };
            let r = fit(w, h, r);
            a.ret_f64(&[r.x, r.y, r.w, r.h]);
        } else {
            let r = a.val::<Rect>();
            a.ret_val(fit(w, h, r));
        }
    }
}

#[derive(Default)]
struct Layer {
    /// Known to be alive while the layer's own state exists.
    me: Weak,
    player: Strong,
    shown: Option<Arc<Picture>>,
}
static LAYERS: States<Mutex<Layer>> = States::new();

/// Shows a player's picture in one of its layers.
pub fn show(layer: u64, picture: Option<Arc<Picture>>) {
    let Some(state) = LAYERS.get(layer) else { return };
    let layer = lock(&state).me.load();
    if layer.id() == 0 {
        return;
    }
    show_in_layer(layer.id(), picture.as_deref());
    let old = std::mem::replace(&mut lock(&state).shown, picture);
    if old.is_none() != lock(&state).shown.is_none() {
        on_main(move || change(layer.id(), "readyForDisplay", || {}));
    }
}
extern "C" fn make(cls: u64, s: u64, player: u64) -> u64 {
    let layer = send(alloc(cls), "init", &[]);
    set_player(layer, s, player);
    autorelease(layer)
}
extern "C" fn get_player(this: u64, _s: u64) -> u64 {
    lock(&LAYERS.of(this)).player.id()
}
extern "C" fn set_player(this: u64, _s: u64, player: u64) {
    let state = LAYERS.of(this);
    let old = {
        let mut l = lock(&state);
        if l.me.load().id() == 0 {
            l.me = Weak::new(this);
        }
        std::mem::replace(&mut l.player, Strong::retain(player))
    };
    if old.id() == player {
        return;
    }
    player::detach(old.id(), this);
    if player == 0 {
        show(this, None);
    } else {
        player::attach(player, this);
    }
}
extern "C" fn is_ready(this: u64, _s: u64) -> u64 {
    lock(&LAYERS.of(this)).shown.is_some() as u64
}
/// The picture on screen; the caller releases it.
extern "C" fn displayed(this: u64, _s: u64) -> u64 {
    lock(&LAYERS.of(this)).shown.as_ref().map_or(0, |p| cv::retain(p.buffer()) as u64)
}
/// Where the picture is drawn, in the layer's coordinates.
extern "C" fn video_rect(this: u64, _s: u64) -> Rect {
    let sel = intern_sel("bounds");
    let imp = class_getMethodImplementation(object_getClass(this as *const c_void), sel);
    let bounds: extern "C" fn(u64, *const c_char) -> Rect = unsafe { std::mem::transmute(imp) };
    let bounds = bounds(this, sel);
    let item = player::current(get_player(this, 0));
    let size = if item == 0 { return Rect::default() } else { picture_size(item) };
    match text(gravity(this, 0)).as_str() {
        "AVLayerVideoGravityResizeAspect" => fit(size.0, size.1, bounds),
        "AVLayerVideoGravityResizeAspectFill" if size.0 > 0.0 && size.1 > 0.0 => {
            let scale = (bounds.w / size.0).max(bounds.h / size.1);
            let (w, h) = (size.0 * scale, size.1 * scale);
            Rect { x: bounds.x + (bounds.w - w) / 2.0, y: bounds.y + (bounds.h - h) / 2.0, w, h }
        }
        _ => bounds,
    }
}

pub fn register() {
    on_dealloc(|this| {
        if let Some(l) = LAYERS.get(this) {
            let player = lock(&l).player.id();
            player::detach(player, this);
        }
    });
    crate::forget_on_dealloc!(LAYERS);
    define(
        "AVPlayerLayer",
        "CALayer",
        &[("playerLayerWithPlayer:", make as Imp)],
        &[
            ("init", init_layer as Imp),
            ("player", get_player as Imp),
            ("setPlayer:", set_player as Imp),
            ("isReadyForDisplay", is_ready as Imp),
            ("copyDisplayedPixelBuffer", displayed as Imp),
            ("videoRect", video_rect as Imp),
            ("videoGravity", gravity as Imp),
            ("setVideoGravity:", set_gravity as Imp),
        ],
    );
}
pub fn register_symbols(syms: &mut HashMap<&'static str, usize>) {
    syms.insert("_AVMakeRectWithAspectRatioInsideRect", swift_entry_addr!(obuntu_av_make_rect));
}

#[cfg(test)]
mod tests {
    use super::*;
    use obuntu_bridge_audio::args::SwiftFrame;

    #[test]
    fn rectangles_keep_their_shape_in_both_conventions() {
        let addr = swift_entry_addr!(obuntu_av_make_rect);
        let f: extern "C" fn(f64, f64, Rect) -> Rect = unsafe { std::mem::transmute(addr) };
        let inside = Rect { x: 10.0, y: 20.0, w: 200.0, h: 200.0 };
        let want = Rect { x: 10.0, y: 70.0, w: 200.0, h: 100.0 };
        assert_eq!(f(16.0, 8.0, inside), want);
        let body = obuntu_abi_swift::swiftcc::swift_entry_body(addr).unwrap();
        let mut frame = SwiftFrame { arch: 1, ..Default::default() };
        for (slot, v) in frame.xmm.iter_mut().zip([16.0f64, 8.0, 10.0, 20.0, 200.0, 200.0]) {
            *slot = v.to_bits();
        }
        body(&mut frame);
        assert_eq!(frame.fret.map(f64::from_bits), [want.x, want.y, want.w, want.h]);
    }
}
