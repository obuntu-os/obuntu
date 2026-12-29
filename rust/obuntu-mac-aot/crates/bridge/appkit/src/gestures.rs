//! `NSGestureRecognizer`: clicks, presses and drags that views have others look out for.
//!
//! A recognizer sees the mouse before the view that is under it, as do those of the views that is
//! in. While one may still recognize something the view waits for the button that is held, and is
//! told of it only when all have given up. Not provided: magnifying and turning, for which there are
//! no events yet, and recognizers of interface files.

use obuntu_abi_foundation::props::{self, Kind};
use obuntu_abi_foundation::support::*;
use obuntu_abi_objc::runtime::objc_msgSend;
use obuntu_bridge_cg::CGPoint;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::SeqCst};
use std::sync::Mutex;
use std::time::Instant;

const POSSIBLE: isize = 0;
const BEGAN: isize = 1;
const CHANGED: isize = 2;
const ENDED: isize = 3;
const CANCELLED: isize = 4;
const FAILED: isize = 5;
/// How far the mouse may go for a click, and has to for a drag, in points.
const SLOP: f64 = 4.0;

struct Recognizer {
    target: Weak,
    action: usize,
    view: Weak,
    delegate: Weak,
    state: isize,
    /// Where the button went down and the mouse is now, in the window.
    from: CGPoint,
    at: CGPoint,
    /// What `translationInView:` counts from.
    zero: CGPoint,
    velocity: CGPoint,
    seen: Option<Instant>,
    /// One press of the button; what waits for a time looks whether it is still that one.
    turn: u64,
}
impl Default for Recognizer {
    fn default() -> Self {
        let o = CGPoint { x: 0.0, y: 0.0 };
        Recognizer { target: Weak::default(), action: 0, view: Weak::default(), delegate: Weak::default(), state: POSSIBLE, from: o, at: o, zero: o, velocity: o, seen: None, turn: 0 }
    }
}
fn rec<R>(o: Id, f: impl FnOnce(&mut Recognizer) -> R) -> R {
    with::<Recognizer, _>(o, f)
}
fn number(o: Id, k: &'static str, usual: u64) -> u64 {
    props::load_or(o, k, usual)
}
fn real(o: Id, k: &'static str, usual: f64) -> f64 {
    f64::from_bits(props::load_or(o, k, usual.to_bits()))
}
fn far(a: CGPoint, b: CGPoint) -> f64 {
    (a.x - b.x).hypot(a.y - b.y)
}
fn place(event: Id) -> CGPoint {
    let (x, y) = crate::input::location_in_window(event);
    CGPoint { x, y }
}

// ---------------------------------------------------------------- What all have

static ANY: AtomicBool = AtomicBool::new(false);
/// Those of each view, in the order they were added.
static OF_VIEWS: Mutex<Vec<(usize, Held)>> = Mutex::new(Vec::new());
fn of_view(v: usize) -> Vec<Held> {
    OF_VIEWS.lock().unwrap().iter().filter(|x| x.0 == v).map(|x| x.1.clone()).collect()
}
extern "C-unwind" fn v_add(v: Id, _: Sel, r: Id) {
    if r.is_null() {
        return;
    }
    ANY.store(true, SeqCst);
    let old = rec(r, |r| std::mem::replace(&mut r.view, Weak::new(v))).held();
    let mut all = OF_VIEWS.lock().unwrap();
    all.retain(|x| x.0 != old.get() as usize || x.1.get() != r);
    all.push((v as usize, Held::new(r)));
}
extern "C-unwind" fn v_remove(v: Id, _: Sel, r: Id) {
    let gone: Vec<_> = OF_VIEWS.lock().unwrap().extract_if(.., |x| x.0 == v as usize && x.1.get() == r).collect();
    if !gone.is_empty() {
        rec(r, |r| r.view = Weak::default());
    }
}
extern "C-unwind" fn v_all(v: Id, _: Sel) -> Id {
    array(of_view(v as usize).iter().map(Held::get).collect())
}
extern "C-unwind" fn v_set_all(v: Id, s: Sel, all: Id) {
    of_view(v as usize).iter().for_each(|r| v_remove(v, s, r.get()));
    list(all).into_iter().for_each(|r| v_add(v, s, r));
}
/// A view is no more, and its recognizers with it.
pub(crate) fn view_gone(v: usize) {
    if ANY.load(SeqCst) {
        let gone: Vec<_> = OF_VIEWS.lock().unwrap().extract_if(.., |x| x.0 == v).collect();
        drop(gone);
    }
}
extern "C-unwind" fn init(r: Id, _: Sel, target: Id, action: Sel) -> Id {
    rec(r, |r| (r.target, r.action) = (Weak::new(target), action as usize));
    r
}
extern "C-unwind" fn init_plain(r: Id, _: Sel) -> Id {
    rec(r, |_| ());
    r
}
extern "C-unwind" fn target(r: Id, _: Sel) -> Id {
    objc_autorelease(objc_retain(rec(r, |r| r.target.held()).get()))
}
extern "C-unwind" fn set_target(r: Id, _: Sel, t: Id) {
    let t = Weak::new(t);
    let old = rec(r, |r| std::mem::replace(&mut r.target, t));
    drop(old);
}
extern "C-unwind" fn action(r: Id, _: Sel) -> Sel {
    rec(r, |r| r.action) as Sel
}
extern "C-unwind" fn set_action(r: Id, _: Sel, a: Sel) {
    rec(r, |r| r.action = a as usize);
}
extern "C-unwind" fn view_of(r: Id, _: Sel) -> Id {
    objc_autorelease(objc_retain(rec(r, |r| r.view.held()).get()))
}
extern "C-unwind" fn delegate(r: Id, _: Sel) -> Id {
    objc_autorelease(objc_retain(rec(r, |r| r.delegate.held()).get()))
}
extern "C-unwind" fn set_delegate(r: Id, _: Sel, d: Id) {
    let d = Weak::new(d);
    let old = rec(r, |r| std::mem::replace(&mut r.delegate, d));
    drop(old);
}
extern "C-unwind" fn state(r: Id, _: Sel) -> isize {
    rec(r, |r| r.state)
}
/// Goes on to another state, and tells its target of all but the first and the last.
extern "C-unwind" fn set_state(r: Id, _: Sel, s: isize) {
    if s == BEGAN || s == ENDED && rec(r, |r| r.state) == POSSIBLE {
        let d = rec(r, |r| r.delegate.held());
        if responds(d.get(), "gestureRecognizerShouldBegin:") && !asks(d.get(), "gestureRecognizerShouldBegin:", &[r as usize]) {
            return rec(r, |r| r.state = FAILED);
        }
    }
    let (target, action) = rec(r, |r| {
        r.state = s;
        (r.target.held(), r.action)
    });
    if matches!(s, BEGAN | CHANGED | ENDED | CANCELLED) && action != 0 && !target.get().is_null() {
        objc_msgSend(target.get(), action as Sel, r as usize, 0, 0, 0);
    }
}
/// A point of the window as a view counts, or the window for none.
fn within(p: CGPoint, v: Id) -> CGPoint {
    if v.is_null() { p } else { crate::views::convert_point(p, 0, v as usize) }
}
extern "C-unwind" fn location(r: Id, _: Sel, v: Id) -> CGPoint {
    within(rec(r, |r| r.at), v)
}
extern "C-unwind" fn reset(_: Id, _: Sel) {}
extern "C-unwind" fn yes_to(_: Id, _: Sel, _other: Id) -> bool {
    true
}
extern "C-unwind" fn no_to(_: Id, _: Sel, _other: Id) -> bool {
    false
}
extern "C-unwind" fn unseen(_: Id, _: Sel, _event: Id) {}

// ---------------------------------------------------------------- The kinds there are

/// Which button an event is of, as a bit of `buttonMask`.
fn button(event: Id) -> u64 {
    1 << (send(event, "buttonNumber", &[]) as usize & 31)
}
fn wants(r: Id, event: Id) -> bool {
    number(r, "buttonMask", 1) & button(event) != 0
}
fn set(r: Id, s: isize) {
    send(r, "setState:", &[s as usize]);
}
extern "C-unwind" fn cl_down(r: Id, _: Sel, e: Id) {
    let clicks = send(e, "clickCount", &[]) as usize as u64;
    if !wants(r, e) || clicks < number(r, "numberOfClicksRequired", 1) {
        set(r, FAILED);
    }
}
extern "C-unwind" fn cl_moved(r: Id, _: Sel, _: Id) {
    if rec(r, |r| far(r.from, r.at)) > SLOP {
        set(r, FAILED);
    }
}
extern "C-unwind" fn cl_up(r: Id, _: Sel, e: Id) {
    let whole = (send(e, "clickCount", &[]) as usize as u64).is_multiple_of(number(r, "numberOfClicksRequired", 1).max(1));
    set(r, if whole { ENDED } else { FAILED });
}
extern "C-unwind" fn pr_down(r: Id, _: Sel, e: Id) {
    if !wants(r, e) {
        return set(r, FAILED);
    }
    let (turn, after) = (rec(r, |r| r.turn), real(r, "minimumPressDuration", 0.5));
    let r = Held::new(r);
    let _ = obuntu_abi_darwin::gs_tls::spawn_named("press", move || {
        std::thread::sleep(std::time::Duration::try_from_secs_f64(after).unwrap_or_default());
        obuntu_abi_darwin::queues::on_main_queue(move || {
            if rec(r.get(), |x| x.turn == turn && x.state == POSSIBLE) {
                pooled(|| set(r.get(), BEGAN));
                settle();
            }
        });
    });
}
extern "C-unwind" fn pr_moved(r: Id, _: Sel, _: Id) {
    let (state, moved) = rec(r, |r| (r.state, far(r.from, r.at)));
    match state {
        POSSIBLE if moved > real(r, "allowableMovement", SLOP) => set(r, FAILED),
        BEGAN | CHANGED => set(r, CHANGED),
        _ => {}
    }
}
extern "C-unwind" fn pr_up(r: Id, _: Sel, _: Id) {
    let began = matches!(rec(r, |r| r.state), BEGAN | CHANGED);
    set(r, if began { ENDED } else { FAILED });
}
extern "C-unwind" fn pa_down(r: Id, _: Sel, e: Id) {
    if !wants(r, e) {
        set(r, FAILED);
    }
}
extern "C-unwind" fn pa_moved(r: Id, _: Sel, _: Id) {
    let (state, moved) = rec(r, |r| (r.state, far(r.from, r.at)));
    if state == POSSIBLE && moved >= SLOP {
        set(r, BEGAN);
    } else if matches!(state, BEGAN | CHANGED) {
        set(r, CHANGED);
    }
}
/// How far it went, the way the view counts.
fn turned(p: CGPoint, v: Id) -> CGPoint {
    let (a, b) = (within(CGPoint { x: 0.0, y: 0.0 }, v), within(p, v));
    CGPoint { x: b.x - a.x, y: b.y - a.y }
}
extern "C-unwind" fn pa_translation(r: Id, _: Sel, v: Id) -> CGPoint {
    let (at, zero) = rec(r, |r| (r.at, r.zero));
    turned(CGPoint { x: at.x - zero.x, y: at.y - zero.y }, v)
}
extern "C-unwind" fn pa_set_translation(r: Id, _: Sel, to: CGPoint, v: Id) {
    let up = turned(CGPoint { x: 0.0, y: 1.0 }, v).y;
    rec(r, |r| r.zero = CGPoint { x: r.at.x - to.x, y: r.at.y - to.y * if up < 0.0 { -1.0 } else { 1.0 } });
}
extern "C-unwind" fn pa_velocity(r: Id, _: Sel, v: Id) -> CGPoint {
    turned(rec(r, |r| r.velocity), v)
}

// ---------------------------------------------------------------- What comes from the mouse

/// A button that is held over views with recognizers.
struct Press {
    target: Held,
    all: Vec<Held>,
    /// What the view has not been told of yet.
    waits: Vec<(&'static str, Held)>,
    /// A recognizer has it, so the view never is.
    taken: bool,
}
static PRESS: Mutex<Option<Press>> = Mutex::new(None);
static TURN: AtomicU64 = AtomicU64::new(1);

fn is_over(r: Id) -> bool {
    matches!(rec(r, |r| r.state), ENDED | CANCELLED | FAILED)
}
/// Those that take part: the view's own and those of the views it is in. A control inside of
/// such a view keeps its clicks to itself.
fn concerned(target: Id, event: Id) -> Vec<Held> {
    let own_only = is_a(target, "NSControl") && asks(target, "isEnabled", &[]);
    let mut all = Vec::new();
    let mut v = target as usize;
    while v != 0 {
        all.extend(of_view(v));
        if own_only {
            break;
        }
        v = crate::controls::view(v as Id).map_or(0, |v| v.superview);
    }
    // Of those for one click and for two, the ones for more are asked first.
    all.sort_by_key(|r| std::cmp::Reverse(number(r.get(), "numberOfClicksRequired", 1)));
    all.retain(|r| {
        let d = rec(r.get(), |r| r.delegate.held());
        let may = |m: &str| !responds(d.get(), m) || asks(d.get(), m, &[r.get() as usize, event as usize]);
        number(r.get(), "enabled", 1) != 0 && may("gestureRecognizer:shouldAttemptToRecognizeWithEvent:")
    });
    all
}
/// The button goes down over a view. True if recognizers look at it first.
pub(crate) fn down(target: Id, event: Id, message: &'static str) -> bool {
    *PRESS.lock().unwrap() = None;
    if !ANY.load(SeqCst) || !is_a(target, "NSView") {
        return false;
    }
    let all = concerned(target, event);
    if all.is_empty() {
        return false;
    }
    let (at, turn) = (place(event), TURN.fetch_add(1, SeqCst));
    for r in &all {
        send(r.get(), "reset", &[]);
        rec(r.get(), |r| (r.state, r.from, r.at, r.zero, r.velocity, r.seen, r.turn) = (POSSIBLE, at, at, at, CGPoint { x: 0.0, y: 0.0 }, Some(Instant::now()), turn));
    }
    *PRESS.lock().unwrap() = Some(Press { target: Held::new(target), all, waits: Vec::new(), taken: false });
    pass(event, message)
}
/// The mouse moves or lets go. True if a recognizer has it or may still have it.
pub(crate) fn goes_on(event: Id, message: &'static str) -> bool {
    if PRESS.lock().unwrap().is_none() {
        return false;
    }
    let at = place(event);
    for r in PRESS.lock().unwrap().as_ref().map(|p| p.all.clone()).unwrap_or_default() {
        rec(r.get(), |r| {
            let now = Instant::now();
            let long = r.seen.replace(now).map_or(0.0, |s| (now - s).as_secs_f64()).max(0.001);
            r.velocity = CGPoint { x: (at.x - r.at.x) / long, y: (at.y - r.at.y) / long };
            r.at = at;
        });
    }
    let has = pass(event, message);
    if message.ends_with("Up:") {
        settle();
        PRESS.lock().unwrap().take();
    }
    has
}
fn pass(event: Id, message: &'static str) -> bool {
    let all = PRESS.lock().unwrap().as_ref().map(|p| p.all.clone()).unwrap_or_default();
    let delays = all.iter().any(|r| number(r.get(), "delaysPrimaryMouseButtonEvents", 1) != 0);
    for r in &all {
        if !is_over(r.get()) {
            send(r.get(), message, &[event as usize]);
            settle_after(r.get(), &all);
        }
    }
    let mut press = PRESS.lock().unwrap();
    let Some(p) = press.as_mut() else { return false };
    let undecided = p.all.iter().any(|r| !is_over(r.get()));
    if p.taken {
        return true;
    }
    if undecided && delays {
        p.waits.push((message, Held::new(event)));
        return true;
    }
    drop(press);
    settle();
    PRESS.lock().unwrap().as_ref().is_some_and(|p| p.taken)
}
/// Once one has recognized something the others give up, unless they are to go together.
fn settle_after(r: Id, all: &[Held]) {
    if !matches!(rec(r, |r| r.state), BEGAN | CHANGED | ENDED) {
        return;
    }
    if let Some(p) = PRESS.lock().unwrap().as_mut() {
        p.taken = true;
        p.waits.clear();
    }
    const TOGETHER: &str = "gestureRecognizer:shouldRecognizeSimultaneouslyWithGestureRecognizer:";
    let with = |a: Id, b: Id| {
        let d = rec(a, |r| r.delegate.held());
        responds(d.get(), TOGETHER) && asks(d.get(), TOGETHER, &[a as usize, b as usize])
    };
    for o in all.iter().map(Held::get).filter(|o| *o != r && !is_over(*o)) {
        if !with(r, o) && !with(o, r) {
            rec(o, |o| o.state = if o.state == POSSIBLE { FAILED } else { CANCELLED });
        }
    }
}
/// Tells the view what waited for recognizers that have all given up.
fn settle() {
    let (target, waits) = {
        let mut press = PRESS.lock().unwrap();
        let Some(p) = press.as_mut() else { return };
        if p.taken || p.all.iter().any(|r| !is_over(r.get())) {
            return;
        }
        (p.target.clone(), std::mem::take(&mut p.waits))
    };
    for (message, event) in waits {
        send(target.get(), message, &[event.get() as usize]);
    }
}

pub(crate) fn register() {
    use obuntu_abi_foundation::payload::{override_method, subclass};
    let g = define::<Recognizer>("NSGestureRecognizer", "NSObject");
    methods(g, &[
        ("init", init_plain as P),
        ("initWithTarget:action:", init as P),
        ("target", target as P),
        ("setTarget:", set_target as P),
        ("action", action as P),
        ("setAction:", set_action as P),
        ("view", view_of as P),
        ("delegate", delegate as P),
        ("setDelegate:", set_delegate as P),
        ("state", state as P),
        ("setState:", set_state as P),
        ("locationInView:", location as P),
        ("reset", reset as P),
        ("canPreventGestureRecognizer:", yes_to as P),
        ("canBePreventedByGestureRecognizer:", yes_to as P),
        ("shouldRequireFailureOfGestureRecognizer:", no_to as P),
        ("shouldBeRequiredToFailByGestureRecognizer:", no_to as P),
    ]);
    for m in ["mouseDown:", "mouseDragged:", "mouseUp:", "rightMouseDown:", "rightMouseDragged:", "rightMouseUp:", "otherMouseDown:", "otherMouseDragged:", "otherMouseUp:"] {
        methods(g, &[(m, unseen as P)]);
    }
    let flag = |c: Id, name: &'static str, get: &'static str, usual: u64| props::property(c as _, name, Kind::Int, Some(get), usual);
    flag(g, "enabled", "isEnabled", 1);
    for (name, usual) in [("delaysPrimaryMouseButtonEvents", 1), ("delaysSecondaryMouseButtonEvents", 0), ("delaysOtherMouseButtonEvents", 0), ("delaysKeyEvents", 0), ("delaysMagnificationEvents", 0), ("delaysRotationEvents", 0)] {
        flag(g, name, name, usual);
    }
    let kinds: [(&str, [P; 3]); 3] = [
        ("NSClickGestureRecognizer", [cl_down as P, cl_moved as P, cl_up as P]),
        ("NSPressGestureRecognizer", [pr_down as P, pr_moved as P, pr_up as P]),
        ("NSPanGestureRecognizer", [pa_down as P, pa_moved as P, pr_up as P]),
    ];
    for (name, [down, moved, up]) in kinds {
        let c = subclass(name, "NSGestureRecognizer");
        for b in ["mouse", "rightMouse", "otherMouse"] {
            override_method(c as _, &format!("{b}Down:"), down);
            override_method(c as _, &format!("{b}Dragged:"), moved);
            override_method(c as _, &format!("{b}Up:"), up);
        }
        flag(c as Id, "buttonMask", "buttonMask", 1);
        flag(c as Id, "numberOfTouchesRequired", "numberOfTouchesRequired", 1);
    }
    flag(class("NSClickGestureRecognizer"), "numberOfClicksRequired", "numberOfClicksRequired", 1);
    let press = class("NSPressGestureRecognizer");
    props::property(press as _, "minimumPressDuration", Kind::Real, None, 0.5f64.to_bits());
    props::property(press as _, "allowableMovement", Kind::Real, None, SLOP.to_bits());
    methods(class("NSPanGestureRecognizer"), &[("translationInView:", pa_translation as P), ("setTranslation:inView:", pa_set_translation as P), ("velocityInView:", pa_velocity as P)]);
    methods(class("NSView"), &[("addGestureRecognizer:", v_add as P), ("removeGestureRecognizer:", v_remove as P), ("gestureRecognizers", v_all as P), ("setGestureRecognizers:", v_set_all as P)]);
}

#[cfg(test)]
mod tests {
    use super::*;
    use obuntu_bridge_cg::CGRect;

    static SAID: Mutex<Vec<String>> = Mutex::new(Vec::new());
    extern "C-unwind" fn act(_: Id, _: Sel, r: Id) {
        let name = if is_a(r, "NSClickGestureRecognizer") { "NSClick" } else { "NSPan" };
        SAID.lock().unwrap().push(format!("{name} {}", state(r, std::ptr::null())));
    }
    extern "C-unwind" fn v_down(_: Id, _: Sel, _: Id) {
        SAID.lock().unwrap().push("view down".into());
    }
    extern "C-unwind" fn v_up(_: Id, _: Sel, _: Id) {
        SAID.lock().unwrap().push("view up".into());
    }

    #[test]
    fn recognizers_come_before_the_view() {
        let _key = crate::KEY_WINDOW.lock().unwrap_or_else(|e| e.into_inner());
        crate::init_appkit_classes();
        let c = obuntu_abi_foundation::payload::subclass("GestureTestView", "NSView") as Id;
        methods(c, &[("act:", act as P), ("mouseDown:", v_down as P), ("mouseUp:", v_up as P)]);
        let v = send(send(c, "alloc", &[]), "init", &[]);
        crate::views::set_view_frame(v, CGRect::new(0.0, 0.0, 100.0, 100.0));
        let add = |name: &str| {
            let r = send(send(class(name), "alloc", &[]), "initWithTarget:action:", &[v as usize, obuntu_abi_objc::selector::intern_sel("act:") as usize]);
            send(v, "addGestureRecognizer:", &[r as usize]);
            r
        };
        let event = |x: f64, clicks: isize| objc_autorelease(crate::events::make_event(&crate::events::EventSpec { ty: crate::input::LEFT_MOUSE_DOWN, location: (x, 5.0), click_count: clicks, ..Default::default() }));
        let said = || std::mem::take(&mut *SAID.lock().unwrap());
        assert!(!down(v, event(5.0, 1), "mouseDown:"), "nobody looks out for anything");
        let click = add("NSClickGestureRecognizer");
        assert!(down(v, event(5.0, 1), "mouseDown:") && goes_on(event(6.0, 1), "mouseUp:"));
        assert_eq!(said(), ["NSClick 3"]);
        // One that is dragged is no click: the view has it, from the beginning.
        assert!(down(v, event(5.0, 1), "mouseDown:"));
        assert!(!goes_on(event(50.0, 1), "mouseDragged:") && !goes_on(event(50.0, 1), "mouseUp:"));
        assert_eq!(said(), ["view down"]);
        let pan = add("NSPanGestureRecognizer");
        assert!(down(v, event(5.0, 1), "mouseDown:") && goes_on(event(25.0, 1), "mouseDragged:"));
        let moved = pa_translation(pan, std::ptr::null(), v);
        assert_eq!((moved.x, moved.y), (20.0, 0.0));
        assert!(goes_on(event(30.0, 1), "mouseDragged:") && goes_on(event(30.0, 1), "mouseUp:"));
        assert_eq!(said(), ["NSPan 1", "NSPan 2", "NSPan 3"]);
        // Two clicks are asked for before one is.
        send(click, "setNumberOfClicksRequired:", &[2]);
        assert!(down(v, event(5.0, 1), "mouseDown:"));
        assert!(!goes_on(event(5.0, 1), "mouseUp:"));
        assert_eq!(said(), ["view down"], "what waited; the button going up is passed on by the caller");
        assert!(down(v, event(5.0, 2), "mouseDown:") && goes_on(event(5.0, 2), "mouseUp:"));
        assert_eq!(said(), ["NSClick 3"]);
        send(v, "removeGestureRecognizer:", &[click as usize]);
        assert_eq!(list(v_all(v, std::ptr::null())), [pan]);
        view_gone(v as usize);
    }
}
