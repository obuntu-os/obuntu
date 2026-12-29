//! The rest of what layers and animations are asked: what they hold is kept, they draw and
//! lay out what is in them, say where points are, and take any value by its name.

use crate::ca_animation::AnimValue;
use crate::ca_layers::{layer_state_snapshot, ObjCLayerState};
use crate::ca_show as show;
use crate::ca_transform::CATransform3D;
use crate::context::CGContext;
use crate::types::{CGColor, CGImage, CGPoint, CGRect, CGSize};
use obuntu_abi_foundation::props::{self, Kind};
use obuntu_abi_foundation::support::*;
use obuntu_abi_objc::runtime::{class_getMethodImplementation, is_objc_object, object_getClass, objc_getClass, ObjcClass};
use obuntu_abi_objc::selector::intern_sel;
use std::ffi::c_void;

// ---------------------------------------------------------------- Keeping things

/// Keeps what a layer was given: an object, a colour or a picture.
pub(crate) fn keep(o: usize) {
    if o >= 0x1000 {
        if is_objc_object(o as *const c_void) {
            objc_retain(o as Id);
        } else if crate::ca_layers::is_surface(o) {
            // Surfaces are kept by whoever draws into them.
        } else {
            crate::cg_drawing::cg_color_retain(o as *mut c_void);
        }
    }
}
/// What kind of thing is let go of, which only its place in the layer tells.
#[derive(Clone, Copy)]
pub(crate) enum Held {
    Color,
    Image,
    Path,
}
pub(crate) fn let_go(o: usize, kind: Held) {
    if o < 0x1000 {
        return;
    }
    let mut drawn = drawn();
    if drawn.0 > 0 {
        return drawn.1.push((o, kind));
    }
    drop(drawn);
    release(o, kind);
}
/// How many are drawing layers, and what layers let go of since.
type Drawn = (usize, Vec<(usize, Held)>);
fn drawn() -> std::sync::MutexGuard<'static, Drawn> {
    static DRAWN: std::sync::Mutex<Drawn> = std::sync::Mutex::new((0, Vec::new()));
    DRAWN.lock().unwrap_or_else(|e| e.into_inner())
}
/// While there is one of these, all that layers hold stays: drawing works on copies of their
/// states, and other threads change the layers meanwhile. Made before the first copy.
pub(crate) struct Drawing(());
impl Drawing {
    pub(crate) fn begin() -> Drawing {
        drawn().0 += 1;
        Drawing(())
    }
}
impl Drop for Drawing {
    fn drop(&mut self) {
        let mut d = drawn();
        d.0 -= 1;
        let gone = if d.0 == 0 { std::mem::take(&mut d.1) } else { Vec::new() };
        drop(d);
        for (o, kind) in gone {
            release(o, kind);
        }
    }
}
fn release(o: usize, kind: Held) {
    if is_objc_object(o as *const c_void) {
        return obuntu_abi_objc::dispatch::objc_release(o as Id);
    }
    match kind {
        Held::Path => crate::cg_path::cg_path_release(o as *mut c_void),
        Held::Color => crate::cg_color_release(o as *mut c_void),
        Held::Image if !crate::ca_layers::is_surface(o) => crate::cg_image_release(o as *mut c_void),
        Held::Image => {}
    }
}
/// Lets go of all a layer held, when it is no more.
pub(crate) fn empty(st: &ObjCLayerState) {
    for c in [st.background_color, st.border_color, st.shadow_color, st.fill_color, st.stroke_color, st.foreground_color] {
        let_go(c, Held::Color);
    }
    let_go(st.contents, Held::Image);
    let_go(st.shape_path, Held::Path);
    for o in [st.gradient_colors, st.gradient_locations, st.text_string_obj, st.text_font] {
        let_go(o, Held::Color);
    }
}
/// A copy of a layer's state holds the same things.
pub(crate) fn share(st: &ObjCLayerState) {
    for o in [st.background_color, st.border_color, st.shadow_color, st.fill_color, st.stroke_color, st.foreground_color, st.contents, st.gradient_colors, st.gradient_locations, st.text_string_obj, st.text_font] {
        keep(o);
    }
    if st.shape_path >= 0x1000 {
        crate::cg_path::cg_path_retain(st.shape_path as *mut c_void);
    }
}
pub(crate) fn black() -> usize {
    static BLACK: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    let b = *BLACK.get_or_init(|| obuntu_abi_darwin::counted::own(CGColor { r: 0.0, g: 0.0, b: 0.0, a: 1.0 }) as usize);
    keep(b);
    b
}

// ---------------------------------------------------------------- Drawing and laying out

fn method(o: Id, m: &str) -> usize {
    if o.is_null() { 0 } else { class_getMethodImplementation(object_getClass(o), intern_sel(m)) as usize }
}
fn is_own(o: Id, m: &str, ours: *const c_void) -> bool {
    let f = method(o, m);
    f != 0 && f != ours as usize
}
/// Has a layer that is about to be painted lay out and draw what it has to.
pub(crate) fn ready(id: usize, st: &ObjCLayerState) {
    let l = id as Id;
    if st.needs_layout && (is_own(l, "layoutSublayers", la_layout as *const c_void) || responds(st.delegate as Id, "layoutSublayersOfLayer:") || props::load(l, "layoutManager") != 0) {
        send(l, "layoutIfNeeded", &[]);
    }
    if st.needs_display {
        send(l, "displayIfNeeded", &[]);
    }
}
extern "C-unwind" fn la_layout_if_needed(l: Id, _: Sel) {
    if crate::ca_layers::change(l as usize, |s| std::mem::replace(&mut s.needs_layout, false)) {
        send(l, "layoutSublayers", &[]);
    }
}
extern "C-unwind" fn la_layout(l: Id, _: Sel) {
    let d = send(l, "delegate", &[]);
    if responds(d, "layoutSublayersOfLayer:") {
        send(d, "layoutSublayersOfLayer:", &[l as usize]);
        return;
    }
    let m = props::load(l, "layoutManager") as Id;
    if responds(m, "layoutSublayersOfLayer:") {
        send(m, "layoutSublayersOfLayer:", &[l as usize]);
    }
}
extern "C-unwind" fn la_needs_layout(l: Id, _: Sel) -> bool {
    layer_state_snapshot(l).is_some_and(|s| s.needs_layout)
}
extern "C-unwind" fn la_needs_display(l: Id, _: Sel) -> bool {
    layer_state_snapshot(l).is_some_and(|s| s.needs_display)
}
extern "C-unwind" fn la_set_needs_display_in(l: Id, _: Sel, _: CGRect) {
    send(l, "setNeedsDisplay", &[]);
}
extern "C-unwind" fn la_display_if_needed(l: Id, _: Sel) {
    if crate::ca_layers::change(l as usize, |s| std::mem::replace(&mut s.needs_display, false)) {
        send(l, "display", &[]);
    }
}
/// Fills the layer with what the app draws for it.
extern "C-unwind" fn la_display(l: Id, _: Sel) {
    let d = send(l, "delegate", &[]);
    if responds(d, "displayLayer:") {
        send(d, "displayLayer:", &[l as usize]);
        return;
    }
    if !is_own(l, "drawInContext:", la_draw as *const c_void) && !responds(d, "drawLayer:inContext:") {
        return;
    }
    let Some(st) = layer_state_snapshot(l) else { return };
    let scale = st.contents_scale.max(1.0);
    let (w, h) = ((st.bounds.size.width * scale).ceil(), (st.bounds.size.height * scale).ceil());
    const MOST: f64 = 16384.0;
    if !(1.0..=MOST).contains(&w) || !(1.0..=MOST).contains(&h) {
        return;
    }
    let mut c = CGContext::new(w as u32, h as u32);
    c.scale_ctm(scale, scale);
    // What is drawn counts y as what is in the layer does.
    if !flipped(l) {
        c.translate_ctm(0.0, st.bounds.size.height);
        c.scale_ctm(1.0, -1.0);
    }
    c.translate_ctm(-st.bounds.origin.x, -st.bounds.origin.y);
    send(l, "drawInContext:", &[&mut c as *mut CGContext as usize]);
    let img = obuntu_abi_darwin::counted::own(c.to_image()) as usize;
    crate::ca_layers::replace_held(l as usize, |s| &mut s.contents, img, Held::Image);
    crate::cg_image_release(img as *mut c_void);
}
extern "C-unwind" fn la_draw(l: Id, _: Sel, c: usize) {
    let d = send(l, "delegate", &[]);
    if responds(d, "drawLayer:inContext:") {
        send(d, "drawLayer:inContext:", &[l as usize, c]);
    }
}
/// Whether what is in a layer counts y down.
fn flipped(l: Id) -> bool {
    let (mut id, mut down) = (l as usize, false);
    while let Some(s) = layer_state_snapshot(id as *const c_void) {
        down ^= s.geometry_flipped;
        id = s.superlayer;
    }
    down
}
extern "C-unwind" fn la_flipped(l: Id, _: Sel) -> bool {
    flipped(l)
}
extern "C-unwind" fn la_render(l: Id, _: Sel, c: usize) {
    if c >= 0x1000 {
        let c = unsafe { &mut *(c as *mut CGContext) };
        let Some(st) = layer_state_snapshot(l) else { return };
        // The context counts y up; layers are painted from the top.
        let m = c.device_matrix();
        c.save_gstate();
        if m.a * m.d - m.b * m.c < 0.0 {
            c.translate_ctm(0.0, st.bounds.size.height);
            c.scale_ctm(1.0, -1.0);
        }
        show::paint_view_layer(l, c, st.bounds.size, false, &mut |_, _| ());
        c.restore_gstate();
    }
}

// ---------------------------------------------------------------- Tree and places

extern "C-unwind" fn la_replace(l: Id, _: Sel, old: Id, new: Id) {
    let at = layer_state_snapshot(l).and_then(|s| s.sublayers.iter().position(|&x| x == old as usize));
    if let Some(i) = at {
        send(old, "removeFromSuperlayer", &[]);
        if !new.is_null() {
            send(l, "insertSublayer:atIndex:", &[new as usize, i]);
        }
    }
}
extern "C-unwind" fn la_name(l: Id, _: Sel) -> Id {
    let n = layer_state_snapshot(l).map(|s| s.name).unwrap_or_default();
    if n.is_empty() { NIL } else { text(&n) }
}
extern "C-unwind" fn la_hit(l: Id, _: Sel, p: CGPoint) -> Id {
    show::hit(l as usize, p) as Id
}
extern "C-unwind" fn la_contains(l: Id, _: Sel, p: CGPoint) -> bool {
    layer_state_snapshot(l).is_some_and(|s| {
        let b = s.bounds;
        p.x >= b.origin.x && p.y >= b.origin.y && p.x < b.origin.x + b.size.width && p.y < b.origin.y + b.size.height
    })
}
extern "C-unwind" fn la_point_from(l: Id, _: Sel, p: CGPoint, other: Id) -> CGPoint {
    show::convert(p, other as usize, l as usize)
}
extern "C-unwind" fn la_point_to(l: Id, _: Sel, p: CGPoint, other: Id) -> CGPoint {
    show::convert(p, l as usize, other as usize)
}
fn convert_rect(r: CGRect, from: usize, to: usize) -> CGRect {
    let (x, y, w, h) = (r.origin.x, r.origin.y, r.size.width, r.size.height);
    let all = [(x, y), (x + w, y), (x, y + h), (x + w, y + h)].map(|(x, y)| show::convert(CGPoint { x, y }, from, to));
    let low = all.iter().fold((f64::INFINITY, f64::INFINITY), |a, p| (a.0.min(p.x), a.1.min(p.y)));
    let high = all.iter().fold((f64::NEG_INFINITY, f64::NEG_INFINITY), |a, p| (a.0.max(p.x), a.1.max(p.y)));
    CGRect::new(low.0, low.1, high.0 - low.0, high.1 - low.1)
}
extern "C-unwind" fn la_rect_from(l: Id, _: Sel, r: CGRect, other: Id) -> CGRect {
    convert_rect(r, other as usize, l as usize)
}
extern "C-unwind" fn la_rect_to(l: Id, _: Sel, r: CGRect, other: Id) -> CGRect {
    convert_rect(r, l as usize, other as usize)
}
extern "C-unwind" fn la_time_from(l: Id, _: Sel, t: f64, other: Id) -> f64 {
    show::convert_time(t, other as usize, l as usize)
}
extern "C-unwind" fn la_time_to(l: Id, _: Sel, t: f64, other: Id) -> f64 {
    show::convert_time(t, l as usize, other as usize)
}
extern "C-unwind" fn la_preferred(l: Id, _: Sel) -> CGSize {
    let _still = Drawing::begin();
    let Some(s) = layer_state_snapshot(l) else { return CGSize::default() };
    match crate::ca_layers::contents_size(s.contents) {
        Some((w, h)) => CGSize { width: w as f64 / s.contents_scale.max(1.0), height: h as f64 / s.contents_scale.max(1.0) },
        None => s.bounds.size,
    }
}
extern "C-unwind" fn la_seen(l: Id, _: Sel) -> CGRect {
    layer_state_snapshot(l).map_or(CGRect::default(), |s| s.bounds)
}
extern "C-unwind" fn la_scroll_point(l: Id, _: Sel, p: CGPoint) {
    // The scroll layer around it moves its bounds.
    let mut id = l as usize;
    while id != 0 {
        if is_a(id as Id, "CAScrollLayer") {
            let q = show::convert(p, l as usize, id);
            crate::ca_layers::change(id, |s| s.bounds.origin = q);
            return;
        }
        id = layer_state_snapshot(id as *const c_void).map_or(0, |s| s.superlayer);
    }
}
extern "C-unwind" fn sc_to_point(l: Id, _: Sel, p: CGPoint) {
    let mode = string(props::load(l, "scrollMode") as Id).unwrap_or_default();
    crate::ca_layers::change(l as usize, |s| {
        if mode != "vertically" && mode != "none" {
            s.bounds.origin.x = p.x;
        }
        if mode != "horizontally" && mode != "none" {
            s.bounds.origin.y = p.y;
        }
    });
}

// ---------------------------------------------------------------- Animations

extern "C-unwind" fn la_keys(l: Id, _: Sel) -> Id {
    let k = show::keys(l as usize);
    if k.is_empty() { NIL } else { array(k.iter().map(|k| text(k)).collect()) }
}
/// The layer as it is on the screen now: a copy with the values its animations have reached.
extern "C-unwind" fn la_presentation(l: Id, _: Sel) -> Id {
    if !show::is_animated(l as usize) {
        return l;
    }
    let Some(look) = show::look_now(l as usize) else { return l };
    let c = send(send(object_getClass(l) as Id, "alloc", &[]), "initWithLayer:", &[l as usize]);
    let mut st = look.st;
    st.frame = framed(&st);
    let color = |c: Option<[f32; 4]>| c.map_or(0, |[r, g, b, a]| obuntu_abi_darwin::counted::own(CGColor { r, g, b, a }) as usize);
    crate::ca_layers::change(c as usize, |s| {
        (s.frame, s.bounds, s.position, s.anchor_point, s.z_position) = (st.frame, st.bounds, st.position, st.anchor_point, st.z_position);
        (s.transform, s.sublayer_transform, s.opacity, s.hidden) = (st.transform, st.sublayer_transform, st.opacity, st.hidden);
        (s.corner_radius, s.border_width, s.shadow_opacity, s.shadow_radius) = (st.corner_radius, st.border_width, st.shadow_opacity, st.shadow_radius);
        (s.line_width, s.stroke_start, s.stroke_end, s.contents_rect) = (st.line_width, st.stroke_start, st.stroke_end, st.contents_rect);
        s.sublayers.clear();
        s.superlayer = 0;
    });
    crate::ca_layers::replace_held(c as usize, |s| &mut s.background_color, color(look.background), Held::Color);
    objc_autorelease(c)
}
pub(crate) fn framed(s: &ObjCLayerState) -> CGRect {
    let (w, h) = (s.bounds.size.width, s.bounds.size.height);
    CGRect::new(s.position.x - w * s.anchor_point.x, s.position.y - h * s.anchor_point.y, w, h)
}
/// What is done when a value changes: what the delegate, the layer or its class says, or
/// going there in a moment.
extern "C-unwind" fn la_action(l: Id, _: Sel, key: Id) -> Id {
    let d = send(l, "delegate", &[]);
    if responds(d, "actionForLayer:forKey:") {
        let a = send(d, "actionForLayer:forKey:", &[l as usize, key as usize]);
        if !a.is_null() {
            return a;
        }
    }
    let own = props::load(l, "actions") as Id;
    if !own.is_null() {
        let a = send(own, "objectForKey:", &[key as usize]);
        if !a.is_null() {
            return a;
        }
    }
    let a = send(object_getClass(l) as Id, "defaultActionForKey:", &[key as usize]);
    if a.is_null() { usual() } else { a }
}
fn usual() -> Id {
    static USUAL: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    *USUAL.get_or_init(|| send(send(class("_ObuntuUsualAction"), "alloc", &[]), "init", &[]) as usize) as Id
}
extern "C-unwind" fn no_action(_: Id, _: Sel, _: Id) -> Id {
    NIL
}
extern "C-unwind" fn no_run(_: Id, _: Sel, _: Id, _: Id, _: Id) {}
extern "C-unwind" fn no_default(_: Id, _: Sel, _: Id) -> Id {
    NIL
}
extern "C-unwind" fn no(_: Id, _: Sel, _: Id) -> bool {
    false
}

// ---------------------------------------------------------------- Values by name

const MADE_OF: [&str; 24] = [
    "position", "anchorPoint", "bounds", "transform", "sublayerTransform", "opacity", "zPosition", "cornerRadius", "borderWidth", "shadowRadius", "shadowOpacity", "shadowOffset", "contentsRect", "lineWidth", "strokeStart", "strokeEnd", "fontSize", "startPoint", "endPoint", "miterLimit", "hidden", "frame", "contentsScale", "lineDashPhase",
];
fn is_ours(key: &str) -> bool {
    MADE_OF.contains(&key.split('.').next().unwrap_or(key))
}
fn boxed(v: &AnimValue) -> Id {
    let v4 = |kind: &std::ffi::CStr, n: &[f64]| send(class("NSValue"), "valueWithBytes:objCType:", &[n.as_ptr() as usize, kind.as_ptr() as usize]);
    match v {
        AnimValue::Scalar(n) => {
            let c = class("NSNumber");
            obuntu_abi_darwin::guest_call::call_c_fp(method(c, "numberWithDouble:"), &[c as u64, intern_sel("numberWithDouble:") as u64], &[*n]) as Id
        }
        AnimValue::Point(p) => v4(c"{CGPoint=dd}", &[p.x, p.y]),
        AnimValue::Size(s) => v4(c"{CGSize=dd}", &[s.width, s.height]),
        AnimValue::Rect(r) => v4(c"{CGRect={CGPoint=dd}{CGSize=dd}}", &[r.origin.x, r.origin.y, r.size.width, r.size.height]),
        AnimValue::Transform3D(t) => v4(c"{CATransform3D=dddddddddddddddd}", &t.to_rows().concat()),
        _ => NIL,
    }
}
fn from_root(o: Id, m: &str, a: &[usize]) -> Id {
    let f = class_getMethodImplementation(objc_getClass(c"NSObject".as_ptr()), intern_sel(m)) as usize;
    let mut all = vec![o as u64, intern_sel(m) as u64];
    all.extend(a.iter().map(|&a| a as u64));
    if f == 0 { NIL } else { obuntu_abi_darwin::guest_call::call_c(f, &all) as Id }
}
fn has_setter(o: Id, key: &str) -> bool {
    let mut c = key.chars();
    c.next().is_some_and(|f| responds(o, &format!("set{}{}:", f.to_uppercase(), c.as_str())))
}
fn extras(o: Id, make: bool) -> Id {
    let d = props::load(o, "otherValues") as Id;
    if d.is_null() && make {
        let d = send(class("NSMutableDictionary"), "dictionary", &[]);
        props::store(o, "otherValues", Kind::Strong, d as u64);
        return d;
    }
    d
}
extern "C-unwind" fn kv_set(o: Id, _: Sel, v: Id, key: Id) {
    let k = string(key).unwrap_or_default();
    if is_ours(&k) && layer_state_snapshot(o).is_some() {
        return put(o, &k, v);
    }
    if has_setter(o, &k) {
        // Colours and paths are not objects, so they are passed on as they are.
        let mut c = k.chars();
        let set = format!("set{}{}:", c.next().unwrap_or('_').to_uppercase(), c.as_str());
        if is_a(v, "NSNumber") {
            from_root(o, "setValue:forKey:", &[v as usize, key as usize]);
        } else {
            send(o, &set, &[v as usize]);
        }
        return;
    }
    let d = extras(o, true);
    if v.is_null() { send(d, "removeObjectForKey:", &[key as usize]) } else { send(d, "setObject:forKey:", &[v as usize, key as usize]) };
}
fn put(o: Id, k: &str, v: Id) {
    let Some(n) = show::value_of(k, v as usize) else { return };
    if k == "frame" {
        if let AnimValue::Rect(r) = n {
            let four = [r.origin.x, r.origin.y, r.size.width, r.size.height];
            if is_own(o, "setFrame:", crate::ca_layers::layer_set_frame as *const c_void) {
                obuntu_abi_darwin::guest_call::call_c_with_rect(method(o, "setFrame:"), &[o as u64, intern_sel("setFrame:") as u64], obuntu_abi_darwin::guest_call::GuestRect { x: four[0], y: four[1], w: four[2], h: four[3] });
            } else {
                // Ours reads what the runtime passed on.
                send(o, "setFrame:", &four.map(|v| v.to_bits() as usize));
            }
        }
        return;
    }
    if k == "contentsScale" {
        crate::ca_layers::change(o as usize, |s| s.contents_scale = n.as_scalar().unwrap_or(1.0));
        return;
    }
    if let ("shadowOffset", AnimValue::Size(s)) = (k, &n) {
        return la_set_shadow_offset(o, std::ptr::null(), *s);
    }
    show::implicitly(o as usize, k, || {
        if let Some(mut look) = show::look_model(o as usize) {
            look.put(k, &n);
            let new = look.st;
            crate::ca_layers::change(o as usize, |s| {
                (s.position, s.bounds, s.anchor_point, s.transform, s.sublayer_transform) = (new.position, new.bounds, new.anchor_point, new.transform, new.sublayer_transform);
                (s.opacity, s.hidden, s.z_position, s.corner_radius, s.border_width) = (new.opacity, new.hidden, new.z_position, new.corner_radius, new.border_width);
                (s.shadow_radius, s.shadow_opacity, s.contents_rect, s.line_width) = (new.shadow_radius, new.shadow_opacity, new.contents_rect, new.line_width);
                (s.stroke_start, s.stroke_end, s.font_size, s.start_point, s.end_point, s.miter_limit) = (new.stroke_start, new.stroke_end, new.font_size, new.start_point, new.end_point, new.miter_limit);
                s.frame = framed(s);
            });
        }
    });
}
extern "C-unwind" fn kv_get(o: Id, _: Sel, key: Id) -> Id {
    let k = string(key).unwrap_or_default();
    if is_ours(&k) {
        if let Some(mut look) = show::look_model(o as usize) {
            return match k.as_str() {
                "frame" => boxed(&AnimValue::Rect(look.st.frame)),
                "contentsScale" => boxed(&AnimValue::Scalar(look.st.contents_scale)),
                _ => look.get(&k).map_or(NIL, |v| boxed(&v)),
            };
        }
    }
    let d = extras(o, false);
    let own = if d.is_null() { NIL } else { send(d, "objectForKey:", &[key as usize]) };
    if !own.is_null() {
        return own;
    }
    // A name nobody knows is not a mistake here: it has no value.
    if responds(o, &k) || responds(o, &format!("is{}", capital(&k))) { from_root(o, "valueForKey:", &[key as usize]) } else { NIL }
}
fn capital(k: &str) -> String {
    let mut c = k.chars();
    c.next().map_or(String::new(), |f| format!("{}{}", f.to_uppercase(), c.as_str()))
}
extern "C-unwind" fn kv_set_path(o: Id, s: Sel, v: Id, path: Id) {
    let k = string(path).unwrap_or_default();
    if !k.contains('.') || is_ours(&k) {
        return kv_set(o, s, v, path);
    }
    from_root(o, "setValue:forKeyPath:", &[v as usize, path as usize]);
}
extern "C-unwind" fn kv_get_path(o: Id, s: Sel, path: Id) -> Id {
    let k = string(path).unwrap_or_default();
    if !k.contains('.') || is_ours(&k) {
        return kv_get(o, s, path);
    }
    from_root(o, "valueForKeyPath:", &[path as usize])
}
extern "C-unwind" fn nv_transform(_: Id, _: Sel, t: CATransform3D) -> Id {
    boxed(&AnimValue::Transform3D(t))
}
extern "C-unwind" fn nv_transform_of(v: Id, _: Sel) -> CATransform3D {
    let mut n = [0f64; 16];
    send(v, "getValue:", &[n.as_mut_ptr() as usize]);
    CATransform3D::from_rows(std::array::from_fn(|r| std::array::from_fn(|c| n[r * 4 + c])))
}

// ---------------------------------------------------------------- More properties

extern "C-unwind" fn la_shadow_offset(l: Id, _: Sel) -> CGSize {
    show::shadow_offset(l as usize)
}
extern "C-unwind" fn la_set_shadow_offset(l: Id, _: Sel, s: CGSize) {
    show::implicitly(l as usize, "shadowOffset", || {
        props::store(l, "shadowOffsetX", Kind::Real, s.width.to_bits());
        props::store(l, "shadowOffsetY", Kind::Real, s.height.to_bits());
        crate::ca_layers::mark_layer_tree_dirty();
    });
}
extern "C-unwind" fn la_shadow_path(l: Id, _: Sel) -> usize {
    props::load(l, "shadowPath") as usize
}
extern "C-unwind" fn la_set_shadow_path(l: Id, _: Sel, p: usize) {
    if p >= 0x1000 {
        crate::cg_path::cg_path_retain(p as *mut c_void);
    }
    let old = props::load(l, "shadowPath") as usize;
    props::store(l, "shadowPath", Kind::Int, p as u64);
    if old >= 0x1000 {
        crate::cg_path::cg_path_release(old as *mut c_void);
    }
}
#[derive(Default)]
struct Rect(CGRect);
#[derive(Default)]
struct Step(Option<CATransform3D>);
extern "C-unwind" fn la_center(l: Id, _: Sel) -> CGRect {
    center(l as usize)
}
pub(crate) fn center(l: usize) -> CGRect {
    if props::load(l as Id, "contentsCenter") == 0 { CGRect::new(0.0, 0.0, 1.0, 1.0) } else { with::<Rect, _>(props::load(l as Id, "contentsCenter") as Id, |r| r.0) }
}
extern "C-unwind" fn la_set_center(l: Id, _: Sel, r: CGRect) {
    with::<Rect, _>(props::companion::<Rect>(l, "contentsCenter"), |x| x.0 = r);
    crate::ca_layers::mark_layer_tree_dirty();
}
pub(crate) fn step(l: usize) -> CATransform3D {
    if props::load(l as Id, "instanceTransform") == 0 { CATransform3D::IDENTITY } else { with::<Step, _>(props::load(l as Id, "instanceTransform") as Id, |s| s.0).unwrap_or(CATransform3D::IDENTITY) }
}
extern "C-unwind" fn re_step(l: Id, _: Sel) -> CATransform3D {
    step(l as usize)
}
extern "C-unwind" fn re_set_step(l: Id, _: Sel, t: CATransform3D) {
    with::<Step, _>(props::companion::<Step>(l, "instanceTransform"), |s| s.0 = Some(t));
    crate::ca_layers::mark_layer_tree_dirty();
}
fn mask_words(l: Id, _: &str, m: Id) {
    let old = props::load(l, "mask") as usize;
    if old != 0 {
        crate::ca_layers::change(old, |s| s.superlayer = 0);
    }
    props::store(l, "mask", Kind::Strong, m as u64);
    if !m.is_null() {
        crate::ca_layers::change(m as usize, |s| s.superlayer = l as usize);
    }
    crate::ca_layers::mark_layer_tree_dirty();
}
extern "C-unwind" fn la_set_mask(l: Id, _: Sel, m: Id) {
    mask_words(l, "mask", m);
}
extern "C-unwind" fn read_text<const K: usize>(l: Id, _: Sel) -> Id {
    let s = layer_state_snapshot(l).unwrap_or_default();
    text(&match K {
        0 => s.line_cap,
        1 => s.line_join,
        2 => s.fill_rule,
        3 => s.gradient_type,
        4 => s.alignment_mode,
        _ => s.truncation_mode,
    })
}
extern "C-unwind" fn read_point<const END: bool>(l: Id, _: Sel) -> CGPoint {
    let s = layer_state_snapshot(l).unwrap_or_default();
    if END { s.end_point } else { s.start_point }
}
extern "C-unwind" fn read_miter(l: Id, _: Sel) -> f64 {
    layer_state_snapshot(l).map_or(10.0, |s| s.miter_limit)
}
extern "C-unwind" fn set_miter(l: Id, _: Sel, v: f64) {
    crate::ca_layers::change(l as usize, |s| s.miter_limit = v);
}
extern "C-unwind" fn drawable_size(l: Id, _: Sel) -> CGSize {
    layer_state_snapshot(l).map_or(CGSize::default(), |s| s.drawable_size)
}
extern "C-unwind" fn an_copy(a: Id, _: Sel, _: usize) -> Id {
    crate::ca_layers::copy_animation(a)
}
extern "C-unwind" fn an_no_delegate_action(a: Id, _: Sel, key: Id, layer: Id, _: Id) {
    send(layer, "addAnimation:forKey:", &[a as usize, key as usize]);
}

/// `+[CATransaction setValue:forKey:]`: its settings by name, which is how browsers turn
/// animation off.
extern "C-unwind" fn tx_set(c: Id, _: Sel, v: Id, key: Id) {
    use crate::ca_animation::CATransaction;
    match string(key).unwrap_or_default().as_str() {
        "animationDuration" => CATransaction::set_animation_duration(asks_real(v, "doubleValue")),
        "disableActions" => CATransaction::set_disable_actions(asks(v, "boolValue", &[])),
        "animationTimingFunction" => drop(send(c, "setAnimationTimingFunction:", &[v as usize])),
        "completionBlock" => drop(send(c, "setCompletionBlock:", &[v as usize])),
        k => CATransaction::set_other(k, v as usize),
    }
}
extern "C-unwind" fn tx_get(c: Id, _: Sel, key: Id) -> Id {
    use crate::ca_animation::CATransaction;
    match string(key).unwrap_or_default().as_str() {
        "animationDuration" => boxed(&AnimValue::Scalar(CATransaction::animation_duration())),
        "disableActions" => send(class("NSNumber"), "numberWithBool:", &[CATransaction::disable_actions() as usize]),
        "animationTimingFunction" => send(c, "animationTimingFunction", &[]),
        "completionBlock" => send(c, "completionBlock", &[]),
        k => CATransaction::other(k) as Id,
    }
}

pub(crate) fn register(c: &crate::ca_layers::QuartzCoreClasses) {
    use obuntu_abi_foundation::payload::{override_class_method, override_method, subclass};
    let add = |c: *const ObjcClass, list: &[(&str, P)]| list.iter().for_each(|&(s, f)| override_method(c as *mut _, s, f));
    let has = |c: *const ObjcClass, kind: Kind, keys: &[(&'static str, u64)]| keys.iter().for_each(|&(k, usual)| props::property(c as *mut _, k, kind, None, usual));
    let l = c.ca_layer;
    let one = 1f64.to_bits();
    has(l, Kind::Real, &[("beginTime", 0), ("timeOffset", 0), ("duration", f64::INFINITY.to_bits()), ("repeatDuration", 0)]);
    has(l, Kind::Int, &[("autoreverses", 0)]);
    has(l, Kind::Copy, &[("fillMode", 0)]);
    has(l, Kind::Strong, &[("layoutManager", 0), ("constraints", 0)]);
    props::property(l as *mut _, "minificationFilterBias", Kind::Int, None, 0);
    add(l, &[
        ("speed", speed as P), ("setSpeed:", set_speed as P),
        ("layoutIfNeeded", la_layout_if_needed as P), ("layoutSublayers", la_layout as P), ("needsLayout", la_needs_layout as P), ("needsDisplay", la_needs_display as P),
        ("setNeedsDisplayInRect:", la_set_needs_display_in as P), ("displayIfNeeded", la_display_if_needed as P), ("display", la_display as P), ("drawInContext:", la_draw as P), ("renderInContext:", la_render as P),
        ("contentsAreFlipped", la_flipped as P), ("replaceSublayer:with:", la_replace as P), ("name", la_name as P), ("hitTest:", la_hit as P), ("containsPoint:", la_contains as P),
        ("convertPoint:fromLayer:", la_point_from as P), ("convertPoint:toLayer:", la_point_to as P), ("convertRect:fromLayer:", la_rect_from as P), ("convertRect:toLayer:", la_rect_to as P),
        ("convertTime:fromLayer:", la_time_from as P), ("convertTime:toLayer:", la_time_to as P), ("preferredFrameSize", la_preferred as P), ("visibleRect", la_seen as P), ("scrollPoint:", la_scroll_point as P),
        ("animationKeys", la_keys as P), ("presentationLayer", la_presentation as P), ("actionForKey:", la_action as P),
        ("setValue:forKey:", kv_set as P), ("valueForKey:", kv_get as P), ("setValue:forKeyPath:", kv_set_path as P), ("valueForKeyPath:", kv_get_path as P),
        ("shadowOffset", la_shadow_offset as P), ("setShadowOffset:", la_set_shadow_offset as P), ("shadowPath", la_shadow_path as P), ("setShadowPath:", la_set_shadow_path as P),
        ("contentsCenter", la_center as P), ("setContentsCenter:", la_set_center as P), ("setMask:", la_set_mask as P),
    ]);
    for (m, f) in [("defaultActionForKey:", no_action as P), ("defaultValueForKey:", no_default as P), ("needsDisplayForKey:", no as P)] {
        override_class_method(l as *mut _, m, f);
    }
    for (m, f) in [("setValue:forKey:", tx_set as P), ("valueForKey:", tx_get as P)] {
        override_class_method(c.ca_transaction as *mut _, m, f);
    }
    has(c.ca_shape_layer, Kind::Copy, &[("lineDashPattern", 0)]);
    has(c.ca_shape_layer, Kind::Real, &[("lineDashPhase", 0)]);
    add(c.ca_shape_layer, &[("lineCap", read_text::<0> as P), ("lineJoin", read_text::<1> as P), ("fillRule", read_text::<2> as P), ("miterLimit", read_miter as P), ("setMiterLimit:", set_miter as P)]);
    add(c.ca_gradient_layer, &[("type", read_text::<3> as P), ("startPoint", read_point::<false> as P), ("endPoint", read_point::<true> as P)]);
    add(c.ca_text_layer, &[("alignmentMode", read_text::<4> as P), ("truncationMode", read_text::<5> as P)]);
    props::property(c.ca_text_layer as *mut _, "allowsFontSubpixelQuantization", Kind::Int, None, 0);
    add(c.ca_metal_layer, &[("drawableSize", drawable_size as P)]);

    let r = subclass("CAReplicatorLayer", "CALayer") as *const ObjcClass;
    has(r, Kind::Int, &[("instanceCount", 1), ("preservesDepth", 0)]);
    has(r, Kind::Real, &[("instanceDelay", 0)]);
    add(r, &[
        ("instanceAlphaOffset", offset::<0> as P), ("setInstanceAlphaOffset:", set_offset::<0> as P), ("instanceRedOffset", offset::<1> as P), ("setInstanceRedOffset:", set_offset::<1> as P),
        ("instanceGreenOffset", offset::<2> as P), ("setInstanceGreenOffset:", set_offset::<2> as P), ("instanceBlueOffset", offset::<3> as P), ("setInstanceBlueOffset:", set_offset::<3> as P),
    ]);
    add(r, &[("instanceTransform", re_step as P), ("setInstanceTransform:", re_set_step as P)]);
    let s = subclass("CAScrollLayer", "CALayer") as *const ObjcClass;
    has(s, Kind::Copy, &[("scrollMode", 0)]);
    add(s, &[("scrollToPoint:", sc_to_point as P)]);
    let t = subclass("CATiledLayer", "CALayer") as *const ObjcClass;
    has(t, Kind::Int, &[("levelsOfDetail", 1), ("levelsOfDetailBias", 0)]);

    let a = c.ca_animation;
    has(a, Kind::Real, &[("timeOffset", 0), ("repeatDuration", 0)]);
    has(a, Kind::Int, &[("shouldArchive", 1)]);
    add(a, &[("copyWithZone:", an_copy as P), ("runActionForKey:object:arguments:", an_no_delegate_action as P), ("setValue:forKey:", kv_set as P), ("valueForKey:", kv_get as P), ("setValue:forKeyPath:", kv_set_path as P), ("valueForKeyPath:", kv_get_path as P)]);
    props::bool_is_properties(c.ca_property_animation as *mut _, &[("additive", false), ("cumulative", false)]);

    let u = subclass("_ObuntuUsualAction", "NSObject");
    methods(u, &[("runActionForKey:object:arguments:", no_run as P)]);
    let v = class("NSValue");
    class_methods(v, &[("valueWithCATransform3D:", nv_transform as P)]);
    methods(v, &[("CATransform3DValue", nv_transform_of as P)]);
    let _ = (one, std::mem::size_of::<CGImage>());
}
const OFFSETS: [&str; 4] = ["instanceAlphaOffset", "instanceRedOffset", "instanceGreenOffset", "instanceBlueOffset"];
extern "C-unwind" fn offset<const K: usize>(l: Id, _: Sel) -> f32 {
    f64::from_bits(props::load(l, OFFSETS[K])) as f32
}
extern "C-unwind" fn set_offset<const K: usize>(l: Id, _: Sel, v: f32) {
    props::store(l, OFFSETS[K], Kind::Real, (v as f64).to_bits());
    crate::ca_layers::mark_layer_tree_dirty();
}
/// A layer's speed is a `float`.
extern "C-unwind" fn speed(l: Id, _: Sel) -> f32 {
    f64::from_bits(props::load_or(l, "speed", 1f64.to_bits())) as f32
}
extern "C-unwind" fn set_speed(l: Id, _: Sel, v: f32) {
    props::store(l, "speed", Kind::Real, (v as f64).to_bits());
    crate::ca_layers::mark_layer_tree_dirty();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_transaction_is_told_things_by_name() {
        crate::ca_layers::init_quartzcore_classes();
        let c = class("CATransaction");
        send(c, "begin", &[]);
        send(c, "setValue:forKey:", &[send(class("NSNumber"), "numberWithBool:", &[1]) as usize, text("disableActions") as usize]);
        assert!(crate::ca_animation::CATransaction::disable_actions());
        send(c, "setValue:forKey:", &[text("mine") as usize, text("own") as usize]);
        send(c, "begin", &[]);
        assert_eq!(string(send(c, "valueForKey:", &[text("own") as usize])).as_deref(), Some("mine"));
        assert!(asks(send(c, "valueForKey:", &[text("disableActions") as usize]), "boolValue", &[]));
        send(c, "commit", &[]);
        send(c, "commit", &[]);
        assert!(send(c, "valueForKey:", &[text("own") as usize]).is_null());
    }

    #[test]
    fn what_a_layer_shows_may_change_while_it_is_drawn() {
        use std::sync::atomic::{AtomicBool, Ordering};
        let qc = crate::ca_layers::init_quartzcore_classes();
        let layer = send(qc.ca_layer as Id, "new", &[]);
        put(layer, "bounds", boxed(&AnimValue::Rect(CGRect::new(0.0, 0.0, 256.0, 256.0))));
        let (done, l) = (AtomicBool::new(false), layer as usize);
        std::thread::scope(|t| {
            t.spawn(|| {
                for _ in 0..3000 {
                    let wanted = obuntu_bridge_surface::surface::Wanted { width: 256, height: 256, format: u32::from_be_bytes(*b"BGRA"), ..Default::default() };
                    let s = obuntu_bridge_surface::surface::new(wanted);
                    send(l as Id, "setContents:", &[s as usize]);
                    obuntu_abi_objc::dispatch::objc_release(s);
                }
                done.store(true, Ordering::Release);
            });
            t.spawn(|| {
                while !done.load(Ordering::Acquire) {
                    crate::composite_objc_layer(l as *const c_void, &mut crate::CGContext::new(256, 256));
                }
            });
        });
    }

    #[test]
    fn layers_take_values_by_name_and_say_where_points_are() {
        let qc = crate::ca_layers::init_quartzcore_classes();
        let new = || send(qc.ca_layer as Id, "layer", &[]);
        let (root, child) = (new(), new());
        send(root, "addSublayer:", &[child as usize]);
        put(root, "bounds", boxed(&AnimValue::Rect(CGRect::new(0.0, 0.0, 100.0, 100.0))));
        for (k, v) in [("bounds", AnimValue::Rect(CGRect::new(0.0, 0.0, 20.0, 10.0))), ("position", AnimValue::Point(CGPoint { x: 50.0, y: 40.0 })), ("transform.scale", AnimValue::Scalar(2.0))] {
            send(child, "setValue:forKeyPath:", &[boxed(&v) as usize, text(k) as usize]);
        }
        let scale = send(child, "valueForKeyPath:", &[text("transform.scale.x") as usize]);
        assert_eq!(asks_real(scale, "doubleValue"), 2.0);
        // Its corner is twice as far from its middle as it would be.
        let p = show::convert(CGPoint { x: 0.0, y: 0.0 }, child as usize, root as usize);
        assert_eq!((p.x, p.y), (30.0, 30.0));
        // The root lies about its position, which is where it is from; past its edge is nothing.
        assert_eq!(show::hit(root as usize, CGPoint { x: 0.0, y: -10.0 }), child as usize);
        assert_eq!(show::hit(root as usize, CGPoint { x: -40.0, y: -40.0 }), root as usize);
        assert_eq!(show::hit(root as usize, CGPoint { x: 60.0, y: 0.0 }), 0);
        send(child, "setValue:forKey:", &[text("a") as usize, text("anything") as usize]);
        assert_eq!(string(send(child, "valueForKey:", &[text("anything") as usize])).as_deref(), Some("a"));
    }
}
