//! `NSAnimationContext`, the `animator` of views, windows and constraints, and `NSAnimation`.
//! A context is a `CATransaction`, so that layers and views go together and its completion
//! handler waits for both.

use crate::controls::view;
use crate::views::change_view_frame;
use obuntu_abi_darwin::guest_call::{call_c_for_four, call_c_for_pair, call_c_fp};
use obuntu_abi_foundation::props::{self, Kind};
use obuntu_abi_foundation::support::*;
use obuntu_abi_objc::runtime::{class_getMethodImplementation, object_getClass};
use obuntu_abi_objc::selector::intern_sel;
use obuntu_bridge_cg::ca_show::Done;
use obuntu_bridge_cg::{CACurrentMediaTime, CAMediaTimingFunction, CATransaction, CGPoint, CGRect, CGSize};
use std::cell::RefCell;
use std::sync::{Arc, Mutex};

/// What an animator changes bit by bit.
#[derive(Clone, Copy, PartialEq, Debug)]
enum What {
    Frame,
    Origin,
    Size,
    BoundsOrigin,
    WindowFrame,
    /// A message with one number.
    Number(&'static str),
}
struct Move {
    target: Held,
    what: What,
    from: [f64; 4],
    to: [f64; 4],
    start: f64,
    long: f64,
    curve: CAMediaTimingFunction,
    _done: Option<Arc<Done>>,
}
static MOVES: Mutex<Vec<Move>> = Mutex::new(Vec::new());

fn number(o: Id, m: &str) -> usize {
    send(o, m, &[]) as usize
}
/// A message with a `float`, which is not passed as a `double` is.
fn set_float(o: Id, m: &str, v: f32) {
    let bits = f64::from_bits(u64::from(v.to_bits()));
    call_c_fp(method(o, m), &[o as u64, intern_sel(m) as u64], &[bits]);
}
fn method(o: Id, m: &str) -> usize {
    class_getMethodImplementation(object_getClass(o), intern_sel(m)) as usize
}
fn now(o: Id, what: What) -> [f64; 4] {
    let ask = |m: &str| call_c_for_four(method(o, m), &[o as u64, intern_sel(m) as u64]);
    match what {
        What::Frame | What::WindowFrame => ask("frame"),
        What::Origin => {
            let f = ask("frame");
            [f[0], f[1], 0.0, 0.0]
        }
        What::Size => {
            let f = ask("frame");
            [f[2], f[3], 0.0, 0.0]
        }
        What::BoundsOrigin => {
            let b = ask("bounds");
            [b[0], b[1], 0.0, 0.0]
        }
        What::Number(m) => {
            let get = m[3..4].to_lowercase() + &m[4..m.len() - 1];
            [call_c_for_pair(method(o, &get), &[o as u64, intern_sel(&get) as u64], &[]).0, 0.0, 0.0, 0.0]
        }
    }
}
fn put(o: Id, what: What, v: [f64; 4]) {
    let pair = |m: &str| call_c_fp(method(o, m), &[o as u64, intern_sel(m) as u64], &[v[0], v[1]]);
    match what {
        What::Frame => change_view_frame(o, CGRect::new(v[0], v[1], v[2], v[3])),
        What::Origin => drop(pair("setFrameOrigin:")),
        What::Size => drop(pair("setFrameSize:")),
        What::BoundsOrigin => drop(pair("setBoundsOrigin:")),
        What::WindowFrame => crate::window::set_frame(o as usize, CGRect::new(v[0], v[1], v[2], v[3])),
        What::Number(m) => drop(call_c_fp(method(o, m), &[o as u64, intern_sel(m) as u64], &[v[0]])),
    }
}
fn go(o: Id, what: What, to: [f64; 4]) {
    let long = CATransaction::animation_duration();
    MOVES.lock().unwrap().retain(|m| m.target.get() != o || m.what != what);
    if long <= 0.0 {
        return put(o, what, to);
    }
    // Things of a view go in and out gently unless told otherwise.
    let curve = CATransaction::animation_timing_function().unwrap_or_else(|| CAMediaTimingFunction::from_name("easeInEaseOut"));
    let m = Move { target: Held::new(o), what, from: now(o, what), to, start: CACurrentMediaTime(), long, curve, _done: CATransaction::done() };
    MOVES.lock().unwrap().push(m);
}
pub(crate) fn is_moving() -> bool {
    !MOVES.lock().unwrap().is_empty() || !OBJECTS.lock().unwrap().is_empty()
}
/// Takes everything a step further; called with each round of the event loop.
pub(crate) fn tick() {
    let t = CACurrentMediaTime();
    let (steps, ended) = {
        let mut all = MOVES.lock().unwrap();
        if all.is_empty() {
            drop(all);
            return tick_objects(t);
        }
        let steps: Vec<(Held, What, [f64; 4])> = all
            .iter()
            .map(|m| {
                let p = m.curve.evaluate(((t - m.start) / m.long).clamp(0.0, 1.0));
                let over = t - m.start >= m.long;
                (m.target.clone(), m.what, if over { m.to } else { std::array::from_fn(|i| m.from[i] + (m.to[i] - m.from[i]) * p) })
            })
            .collect();
        let (ended, going): (Vec<Move>, Vec<Move>) = std::mem::take(&mut *all).into_iter().partition(|m| t - m.start >= m.long);
        *all = going;
        (steps, ended)
    };
    for (o, what, v) in steps {
        put(o.get(), what, v);
    }
    // Their completion handlers follow once they are all where they were to go.
    drop(ended);
    tick_objects(t);
}

// ---------------------------------------------------------------- NSAnimationContext

thread_local! {
    /// How deep in transactions implicit animation was asked for.
    static IMPLICIT: RefCell<Vec<usize>> = const { RefCell::new(Vec::new()) };
}
fn shared() -> Id {
    static SHARED: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    *SHARED.get_or_init(|| send(send(class("NSAnimationContext"), "alloc", &[]), "init", &[]) as usize) as Id
}
extern "C-unwind" fn cx_current(_: Id, _: Sel) -> Id {
    shared()
}
extern "C-unwind" fn cx_begin(_: Id, _: Sel) {
    let (long, curve) = (CATransaction::animation_duration(), CATransaction::animation_timing_function());
    send(class("CATransaction"), "begin", &[]);
    // One within another begins as it is.
    CATransaction::set_animation_duration(long);
    CATransaction::set_animation_timing_function(curve);
}
extern "C-unwind" fn cx_end(_: Id, _: Sel) {
    let depth = CATransaction::depth();
    IMPLICIT.with(|i| i.borrow_mut().retain(|&d| d < depth));
    send(class("CATransaction"), "commit", &[]);
}
extern "C-unwind" fn cx_run(c: Id, s: Sel, changes: Id, done: Id) {
    cx_begin(c, s);
    if !done.is_null() {
        send(class("CATransaction"), "setCompletionBlock:", &[done as usize]);
    }
    call(changes, &[shared() as u64]);
    cx_end(c, s);
}
extern "C-unwind" fn cx_run_only(c: Id, s: Sel, changes: Id) {
    cx_run(c, s, changes, NIL);
}
extern "C-unwind" fn cx_duration(_: Id, _: Sel) -> f64 {
    CATransaction::animation_duration()
}
extern "C-unwind" fn cx_set_duration(_: Id, _: Sel, d: f64) {
    CATransaction::set_animation_duration(d);
}
extern "C-unwind" fn cx_curve(_: Id, _: Sel) -> Id {
    props::load(shared(), "timingFunction") as Id
}
extern "C-unwind" fn cx_set_curve(_: Id, _: Sel, f: Id) {
    props::store(shared(), "timingFunction", Kind::Strong, f as u64);
    send(class("CATransaction"), "setAnimationTimingFunction:", &[f as usize]);
}
extern "C-unwind" fn cx_done(_: Id, _: Sel) -> Id {
    send(class("CATransaction"), "completionBlock", &[])
}
extern "C-unwind" fn cx_set_done(_: Id, _: Sel, b: Id) {
    send(class("CATransaction"), "setCompletionBlock:", &[b as usize]);
}
extern "C-unwind" fn cx_implicit(_: Id, _: Sel) -> bool {
    IMPLICIT.with(|i| !i.borrow().is_empty())
}
extern "C-unwind" fn cx_set_implicit(_: Id, _: Sel, on: bool) {
    let depth = CATransaction::depth();
    IMPLICIT.with(|i| {
        let mut i = i.borrow_mut();
        i.retain(|&d| d < depth);
        if on {
            i.push(depth);
        }
    });
}
/// Whether what is changed now is to be seen on its way.
pub(crate) fn is_implicit() -> bool {
    cx_implicit(NIL, std::ptr::null()) && CATransaction::animation_duration() > 0.0
}
/// Frames that a layout pass changed go there bit by bit.
pub(crate) fn from_frames(before: Vec<(usize, CGRect)>) {
    for (v, was) in before {
        let Some(is) = view(v as Id).map(|v| v.frame) else { continue };
        if is != was {
            let four = |r: CGRect| [r.origin.x, r.origin.y, r.size.width, r.size.height];
            put(v as Id, What::Frame, four(was));
            go(v as Id, What::Frame, four(is));
        }
    }
}

// ---------------------------------------------------------------- animator

fn target(p: Id) -> Id {
    props::load(p, "target") as Id
}
/// Stands for an object, and has what is done to it be seen on its way.
extern "C-unwind" fn animator(o: Id, _: Sel) -> Id {
    let known = props::load(o, "animatorProxy") as Id;
    if !known.is_null() {
        return known;
    }
    let p = objc_autorelease(send(send(class("_ObuntuAnimator"), "alloc", &[]), "init", &[]));
    props::store(p, "target", Kind::Assign, o as u64);
    props::store(o, "animatorProxy", Kind::Strong, p as u64);
    p
}
extern "C-unwind" fn px_target(p: Id, _: Sel, _: Sel) -> Id {
    target(p)
}
extern "C-unwind" fn px_is<const M: usize>(p: Id, _: Sel, x: Id) -> bool {
    const ASKED: [&str; 4] = ["isKindOfClass:", "respondsToSelector:", "conformsToProtocol:", "isMemberOfClass:"];
    asks(target(p), ASKED[M], &[x as usize])
}
extern "C-unwind" fn px_equal(p: Id, _: Sel, x: Id) -> bool {
    p == x || target(p) == x
}
extern "C-unwind" fn px_class(p: Id, _: Sel) -> Id {
    send(target(p), "class", &[])
}
fn four(r: CGRect) -> [f64; 4] {
    [r.origin.x, r.origin.y, r.size.width, r.size.height]
}
extern "C-unwind" fn px_frame(p: Id, _: Sel, r: CGRect) {
    go(target(p), What::Frame, four(r));
}
extern "C-unwind" fn px_window_frame(p: Id, _: Sel, r: CGRect, _: bool) {
    go(target(p), What::WindowFrame, four(r));
}
extern "C-unwind" fn px_window_frame_too(p: Id, _: Sel, r: CGRect, _: bool, _: bool) {
    go(target(p), What::WindowFrame, four(r));
}
extern "C-unwind" fn px_origin(p: Id, _: Sel, o: CGPoint) {
    let t = target(p);
    if is_a(t, "NSWindow") {
        let f = now(t, What::WindowFrame);
        return go(t, What::WindowFrame, [o.x, o.y, f[2], f[3]]);
    }
    go(t, What::Origin, [o.x, o.y, 0.0, 0.0]);
}
extern "C-unwind" fn px_size(p: Id, _: Sel, s: CGSize) {
    go(target(p), What::Size, [s.width, s.height, 0.0, 0.0]);
}
extern "C-unwind" fn px_bounds_origin(p: Id, _: Sel, o: CGPoint) {
    go(target(p), What::BoundsOrigin, [o.x, o.y, 0.0, 0.0]);
}
const NUMBERS: [&str; 6] = ["setAlphaValue:", "setConstant:", "setDoubleValue:", "setFrameRotation:", "setBoundsRotation:", "setFrameCenterRotation:"];
extern "C-unwind" fn px_number<const M: usize>(p: Id, _: Sel, v: f64) {
    go(target(p), What::Number(NUMBERS[M]), [v, 0.0, 0.0, 0.0]);
}
extern "C-unwind" fn no_animation(o: Id, _: Sel, key: Id) -> Id {
    let own = props::load(o, "animations") as Id;
    let a = if own.is_null() { NIL } else { send(own, "objectForKey:", &[key as usize]) };
    if a.is_null() { send(object_getClass(o) as Id, "defaultAnimationForKey:", &[key as usize]) } else { a }
}
extern "C-unwind" fn no_default(_: Id, _: Sel, _: Id) -> Id {
    NIL
}

// ---------------------------------------------------------------- NSAnimation

static OBJECTS: Mutex<Vec<(usize, f64)>> = Mutex::new(Vec::new());
fn real(o: Id, k: &'static str, usual: f64) -> f64 {
    f64::from_bits(props::load_or(o, k, usual.to_bits()))
}
extern "C-unwind" fn na_init(a: Id, _: Sel, long: f64, curve: usize) -> Id {
    let a = send(a, "init", &[]);
    if !a.is_null() {
        props::store(a, "duration", Kind::Real, long.to_bits());
        props::store(a, "animationCurve", Kind::Int, curve as u64);
    }
    a
}
fn is_going(a: Id) -> bool {
    OBJECTS.lock().unwrap().iter().any(|o| o.0 == a as usize)
}
extern "C-unwind" fn na_start(a: Id, _: Sel) {
    let d = send(a, "delegate", &[]);
    if is_going(a) || responds(d, "animationShouldStart:") && !asks(d, "animationShouldStart:", &[a as usize]) {
        return;
    }
    objc_retain(a);
    let from = real(a, "currentProgress", 0.0);
    let from = if from >= 1.0 { 0.0 } else { from };
    OBJECTS.lock().unwrap().push((a as usize, CACurrentMediaTime() - from * real(a, "duration", 0.25)));
    const BLOCKING: usize = 0;
    if number(a, "animationBlockingMode") == BLOCKING {
        while is_going(a) {
            crate::window::pump_all_windows(8);
            std::thread::sleep(std::time::Duration::from_millis(4));
        }
    }
}
fn stop(a: Id, message: &str) {
    let had = {
        let mut all = OBJECTS.lock().unwrap();
        let n = all.len();
        all.retain(|o| o.0 != a as usize);
        all.len() < n
    };
    if had {
        let d = send(a, "delegate", &[]);
        if responds(d, message) {
            send(d, message, &[a as usize]);
        }
        objc_autorelease(a);
    }
}
extern "C-unwind" fn na_stop(a: Id, _: Sel) {
    stop(a, "animationDidStop:");
}
extern "C-unwind" fn na_going(a: Id, _: Sel) -> bool {
    is_going(a)
}
extern "C-unwind" fn na_progress(a: Id, _: Sel) -> f32 {
    real(a, "currentProgress", 0.0) as f32
}
fn progressed(a: Id, p: f64) {
    let was = real(a, "currentProgress", 0.0);
    props::store(a, "currentProgress", Kind::Real, p.to_bits());
    let d = send(a, "delegate", &[]);
    for m in list(send(a, "progressMarks", &[])) {
        let at = asks_real(m, "doubleValue");
        if at > was && at <= p && responds(d, "animation:didReachProgressMark:") {
            let s = intern_sel("animation:didReachProgressMark:");
            obuntu_abi_darwin::guest_call::call_c_fp(method(d, "animation:didReachProgressMark:"), &[d as u64, s as u64, a as u64], &[at]);
        }
    }
    if is_a(a, "NSViewAnimation") {
        views_at(a, curved(a, p));
    }
}
extern "C-unwind" fn na_set_progress(a: Id, _: Sel, p: f32) {
    progressed(a, p as f64);
}
fn curved(a: Id, p: f64) -> f64 {
    let name = match number(a, "animationCurve") {
        0 => "easeInEaseOut",
        1 => "easeIn",
        2 => "easeOut",
        _ => "linear",
    };
    CAMediaTimingFunction::from_name(name).evaluate(p)
}
extern "C-unwind" fn na_value(a: Id, _: Sel) -> f32 {
    curved(a, real(a, "currentProgress", 0.0)) as f32
}
fn tick_objects(t: f64) {
    let all: Vec<(usize, f64)> = OBJECTS.lock().unwrap().clone();
    for (o, start) in all {
        let a = o as Id;
        let p = ((t - start) / real(a, "duration", 0.25).max(1e-6)).clamp(0.0, 1.0);
        // An app's own animation draws itself when it is told how far it is.
        set_float(a, "setCurrentProgress:", p as f32);
        if p >= 1.0 {
            stop(a, "animationDidEnd:");
        }
    }
}
/// The views and windows of an `NSViewAnimation`, so far on their way.
fn views_at(a: Id, p: f64) {
    for d in list(send(a, "viewAnimations", &[])) {
        let of = |k: &str| send(d, "objectForKey:", &[text(k) as usize]);
        let o = of("NSViewAnimationTargetKey");
        if o.is_null() {
            continue;
        }
        let what = if is_a(o, "NSWindow") { What::WindowFrame } else { What::Frame };
        let rect = |v: Id| {
            let mut n = [0f64; 4];
            send(v, "getValue:", &[n.as_mut_ptr() as usize]);
            n
        };
        let (from, to) = (of("NSViewAnimationStartFrameKey"), of("NSViewAnimationEndFrameKey"));
        if !to.is_null() {
            let from = if from.is_null() {
                let known = props::load(d, "beganAt") as Id;
                if known.is_null() {
                    let f = now(o, what);
                    let v = send(class("NSValue"), "valueWithBytes:objCType:", &[f.as_ptr() as usize, c"{CGRect={CGPoint=dd}{CGSize=dd}}".as_ptr() as usize]);
                    props::store(d, "beganAt", Kind::Strong, v as u64);
                    f
                } else {
                    rect(known)
                }
            } else {
                rect(from)
            };
            let to = rect(to);
            put(o, what, std::array::from_fn(|i| from[i] + (to[i] - from[i]) * p));
        }
        let effect = string(of("NSViewAnimationEffectKey")).unwrap_or_default();
        let coming = effect == "NSViewAnimationFadeInEffect";
        if coming || effect == "NSViewAnimationFadeOutEffect" {
            put(o, What::Number("setAlphaValue:"), [if coming { p } else { 1.0 - p }, 0.0, 0.0, 0.0]);
            // What has faded away is hidden, and as solid as it was.
            if p >= 1.0 && !coming {
                if is_a(o, "NSWindow") { send(o, "orderOut:", &[0]) } else { send(o, "setHidden:", &[1]) };
                put(o, What::Number("setAlphaValue:"), [1.0, 0.0, 0.0, 0.0]);
            } else if coming && !is_a(o, "NSWindow") && asks(o, "isHidden", &[]) {
                send(o, "setHidden:", &[0]);
            }
        }
    }
}
extern "C-unwind" fn va_init(a: Id, _: Sel, views: Id) -> Id {
    let a = send(a, "init", &[]);
    props::store(a, "viewAnimations", Kind::Copy, views as u64);
    a
}

pub(crate) fn register() {
    use obuntu_abi_foundation::payload::{override_class_method, override_method, subclass};
    let replace = |c: Id, list: &[(&str, P)]| list.iter().for_each(|&(s, f)| override_method(c as *mut _, s, f));
    let c = subclass("NSAnimationContext", "NSObject");
    for (m, f) in [
        ("currentContext", cx_current as P),
        ("beginGrouping", cx_begin as P),
        ("endGrouping", cx_end as P),
        ("runAnimationGroup:completionHandler:", cx_run as P),
        ("runAnimationGroup:", cx_run_only as P),
    ] {
        override_class_method(c as *mut _, m, f);
    }
    replace(c, &[
        ("duration", cx_duration as P), ("setDuration:", cx_set_duration as P),
        ("timingFunction", cx_curve as P), ("setTimingFunction:", cx_set_curve as P),
        ("completionHandler", cx_done as P), ("setCompletionHandler:", cx_set_done as P),
        ("allowsImplicitAnimation", cx_implicit as P), ("setAllowsImplicitAnimation:", cx_set_implicit as P),
    ]);
    let p = subclass("_ObuntuAnimator", "NSObject");
    replace(p, &[
        ("forwardingTargetForSelector:", px_target as P),
        ("isKindOfClass:", px_is::<0> as P), ("respondsToSelector:", px_is::<1> as P), ("conformsToProtocol:", px_is::<2> as P), ("isMemberOfClass:", px_is::<3> as P),
        ("isEqual:", px_equal as P), ("class", px_class as P),
        ("setFrame:", px_frame as P), ("setFrame:display:", px_window_frame as P), ("setFrame:display:animate:", px_window_frame_too as P),
        ("setFrameOrigin:", px_origin as P), ("setFrameSize:", px_size as P), ("setBoundsOrigin:", px_bounds_origin as P),
        ("setAlphaValue:", px_number::<0> as P), ("setConstant:", px_number::<1> as P), ("setDoubleValue:", px_number::<2> as P),
        ("setFrameRotation:", px_number::<3> as P), ("setBoundsRotation:", px_number::<4> as P), ("setFrameCenterRotation:", px_number::<5> as P),
    ]);
    for name in ["NSView", "NSWindow", "NSLayoutConstraint"] {
        let c = class(name);
        replace(c, &[("animator", animator as P), ("animationForKey:", no_animation as P)]);
        props::property(c as *mut _, "animations", Kind::Copy, None, 0);
        override_class_method(c as *mut _, "defaultAnimationForKey:", no_default as P);
    }
    let a = subclass("NSAnimation", "NSObject");
    for (k, kind, usual) in [("duration", Kind::Real, 0.25f64.to_bits()), ("animationCurve", Kind::Int, 0), ("animationBlockingMode", Kind::Int, 0), ("delegate", Kind::Assign, 0), ("progressMarks", Kind::Copy, 0)] {
        props::property(a as *mut _, k, kind, None, usual);
    }
    replace(a, &[
        ("initWithDuration:animationCurve:", na_init as P), ("startAnimation", na_start as P), ("stopAnimation", na_stop as P), ("isAnimating", na_going as P),
        ("currentProgress", na_progress as P), ("setCurrentProgress:", na_set_progress as P), ("currentValue", na_value as P),
    ]);
    let v = subclass("NSViewAnimation", "NSAnimation");
    props::property(v as *mut _, "viewAnimations", Kind::Copy, None, 0);
    replace(v, &[("initWithViewAnimations:", va_init as P)]);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wait(until: impl Fn() -> bool) {
        for _ in 0..400 {
            tick();
            obuntu_bridge_cg::ca_show::run_animations();
            if until() {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        panic!("it never came to an end");
    }

    #[test]
    fn a_view_goes_where_its_animator_is_told() {
        crate::init_appkit_classes();
        let v = crate::views::make_view_with_frame(CGRect::new(0.0, 0.0, 10.0, 10.0));
        let c = send(class("NSAnimationContext"), "currentContext", &[]);
        send(class("NSAnimationContext"), "beginGrouping", &[]);
        cx_set_duration(c, std::ptr::null(), 0.25);
        let p = send(v, "animator", &[]);
        assert!(is_a(v, "NSView") && asks(p, "isKindOfClass:", &[class("NSView") as usize]));
        px_frame(p, std::ptr::null(), CGRect::new(100.0, 0.0, 50.0, 10.0));
        px_number::<0>(p, std::ptr::null(), 0.0);
        // What it does not know goes to the view at once.
        send(p, "setHidden:", &[1]);
        assert!(asks(v, "isHidden", &[]));
        send(class("NSAnimationContext"), "endGrouping", &[]);
        assert!(view(v).unwrap().frame.origin.x < 50.0);
        let mut seen = false;
        let halfway = std::cell::Cell::new(false);
        wait(|| {
            let f = view(v).unwrap().frame;
            halfway.set(halfway.get() || f.origin.x > 5.0 && f.origin.x < 95.0);
            // Another test's event loop may be the one that takes the last step.
            f.origin.x == 100.0 && view(v).unwrap().alpha == 0.0
        });
        seen |= halfway.get();
        assert!(seen, "it was seen on its way");
        assert_eq!((view(v).unwrap().frame.size.width, view(v).unwrap().alpha), (50.0, 0.0));
    }

    #[test]
    fn a_layer_of_an_app_moves_by_itself() {
        crate::init_appkit_classes();
        let layer = |s: Id| send(s, "layer", &[]);
        let (root, dot) = (layer(class("CALayer")), layer(class("CALayer")));
        send(root, "addSublayer:", &[dot as usize]);
        let rect = |l: Id, r: CGRect| {
            send(l, "setFrame:", &[r.origin.x, r.origin.y, r.size.width, r.size.height].map(|v| v.to_bits() as usize));
        };
        rect(root, CGRect::new(0.0, 0.0, 100.0, 20.0));
        rect(dot, CGRect::new(0.0, 0.0, 10.0, 20.0));
        let red = obuntu_bridge_cg::cg_color_create_generic_rgb(1.0, 0.0, 0.0, 1.0);
        send(dot, "setBackgroundColor:", &[red as usize]);
        let where_ = || {
            let mut c = obuntu_bridge_cg::CGContext::new(100, 20);
            obuntu_bridge_cg::composite_objc_layer(root, &mut c);
            c.pixels()[10 * 400..11 * 400].chunks_exact(4).position(|p| p[0] > 200 && p[3] > 200).unwrap_or(99)
        };
        assert_eq!(where_(), 0);
        send(class("CATransaction"), "begin", &[]);
        CATransaction::set_animation_duration(0.1);
        rect(dot, CGRect::new(80.0, 0.0, 10.0, 20.0));
        send(class("CATransaction"), "commit", &[]);
        assert!(where_() < 60, "it is still on its way");
        assert!(!send(dot, "animationKeys", &[]).is_null());
        wait(|| where_() == 80);
        // With actions turned off it is there at once.
        send(class("CATransaction"), "begin", &[]);
        CATransaction::set_disable_actions(true);
        rect(dot, CGRect::new(20.0, 0.0, 10.0, 20.0));
        send(class("CATransaction"), "commit", &[]);
        assert_eq!(where_(), 20);
    }
}
