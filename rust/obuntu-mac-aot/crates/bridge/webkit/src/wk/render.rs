//! What a web view shows and the input it takes.
//!
//! The browser has no window. While a view is on screen, its page is captured as an image that
//! `drawRect:` paints: often while something is happening, and seldom once the page has said that
//! it tells of changes and nothing does. The view is only redrawn when the image changed. Mouse, scroll and key events are replayed
//! in the page. The browser does not draw a text cursor into captures, so the view draws one.

use super::bidi::context_target;
use super::driver::json::Json;
use super::view::{view_of, View};
use crate::objc::*;
use obuntu_abi_foundation::foundation_ext::base64_decode;
use obuntu_abi_foundation::payload::get_class;
use obuntu_abi_foundation::props::load;
use obuntu_abi_objc::runtime::{class_getMethodImplementation, ObjcClass};
use obuntu_abi_objc::selector::intern_sel;
use obuntu_bridge_appkit::state::store;
use obuntu_bridge_cg::context::CGContext;
use obuntu_bridge_cg::image_decode::decode_image;
use obuntu_bridge_cg::{CGImage, CGPoint, CGRect};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::Arc;
use std::time::{Duration, Instant};

const BUSY: Duration = Duration::from_millis(65);
const QUIET: Duration = Duration::from_millis(250);
/// For a page that says when it changes.
const STILL: Duration = Duration::from_millis(2000);
const BLINK: Duration = Duration::from_millis(530);

#[derive(Clone, Copy, PartialEq)]
struct Caret {
    x: f64,
    y: f64,
    height: f64,
    color: [f64; 3],
}

#[derive(Default)]
pub struct Picture {
    /// Size of the view, and of the page in the browser.
    size: (u32, u32),
    pub viewport: (u32, u32),
    image: Option<Arc<CGImage>>,
    hash: u64,
    on_screen: bool,
    busy_until: Option<Instant>,
    /// The page tells of its changes.
    pub tells: bool,
    looked: Option<Instant>,
    caret: Option<Caret>,
    /// When the caret last moved: it is solid then, and blinks from there on.
    caret_since: Option<Instant>,
    caret_lit: bool,
    /// The latest pointer position that still has to be sent.
    hover: Option<(i64, i64)>,
}

impl Picture {
    pub fn set_size(&mut self, w: f64, h: f64) {
        let side = |d: f64| if d.is_finite() { d.round().clamp(0.0, 8192.0) as u32 } else { 0 };
        self.size = (side(w), side(h));
    }
    fn busy(&self) -> bool {
        self.busy_until.is_some_and(|t| Instant::now() < t)
    }
    fn caret_visible(&self) -> bool {
        self.caret_since.is_some_and(|t| (t.elapsed().as_millis() / BLINK.as_millis()) % 2 == 0)
    }
}

/// Something is going on in the page: capture it often for a while.
pub fn bump(v: &View) {
    v.state().picture.busy_until = Some(Instant::now() + Duration::from_secs(3));
}

/// The page says that it may look different now.
pub fn changed(v: &View) {
    const A_MOMENT: Duration = Duration::from_millis(300);
    {
        let mut s = v.state();
        s.picture.tells = true;
        let until = Instant::now() + A_MOMENT;
        s.picture.busy_until = s.picture.busy_until.max(Some(until));
    }
    // Its thread may have settled down to wait.
    v.run(|_| {});
}

/// How long the view's thread may wait for work before the next capture; `None` if the
/// view is not on screen.
pub fn pause(v: &View) -> Option<Duration> {
    let s = v.state();
    (s.picture.on_screen && s.page.is_some()).then(|| match () {
        _ if s.picture.busy() => BUSY,
        // The text cursor blinks.
        _ if s.picture.caret.is_some() || !s.picture.tells => QUIET,
        _ => STILL,
    })
}

pub fn tick(v: &Arc<View>) {
    // The cursor blinks more often than a still page is looked at.
    let is_time = {
        let mut s = v.state();
        let p = &mut s.picture;
        let is_time = p.busy() || !p.tells || p.looked.is_none_or(|t| t.elapsed() >= STILL);
        if is_time {
            p.looked = Some(Instant::now());
        }
        is_time
    };
    if is_time && capture(v) {
        // More may follow (a page that is being filled in, an animation).
        bump(v);
        sync_caret(v);
    }
    let blinked = {
        let mut s = v.state();
        let lit = s.picture.caret.is_some() && s.picture.caret_visible();
        std::mem::replace(&mut s.picture.caret_lit, lit) != lit
    };
    if blinked {
        redraw(v);
    }
}

fn redraw(v: &Arc<View>) {
    v.on_main(|v| {
        send(v.obj.id(), "setNeedsDisplay:", &[1]);
    });
}

/// Makes the page as large as the view. A view without a size keeps the browser's default.
pub fn sync_viewport(v: &Arc<View>) -> Result<(), String> {
    let (page, size, viewport) = {
        let s = v.state();
        (s.page.clone(), s.picture.size, s.picture.viewport)
    };
    let Some(p) = page.filter(|_| size != viewport && size.0 > 0 && size.1 > 0) else { return Ok(()) };
    let params = context_target(&p.context)
        .with("viewport", Json::obj().with("width", size.0).with("height", size.1))
        .with("devicePixelRatio", 1);
    p.session.bidi.call("browsingContext.setViewport", params)?;
    v.state().picture.viewport = size;
    Ok(())
}

/// Takes a picture of the page. True if it differs from the last one.
fn capture(v: &Arc<View>) -> bool {
    if sync_viewport(v).is_err() {
        return false;
    }
    let page = v.state().page.clone();
    let Some(p) = page.filter(|p| p.session.alive()) else { return false };
    let shot = p.session.bidi.call_timeout("browsingContext.captureScreenshot", context_target(&p.context), Duration::from_secs(5));
    let Ok(shot) = shot else { return false };
    let data = shot.at("data").as_str().unwrap_or_default();
    let mut h = DefaultHasher::new();
    data.hash(&mut h);
    let hash = h.finish();
    if v.state().picture.hash == hash {
        return false;
    }
    let Some(image) = base64_decode(data.as_bytes(), false).and_then(|png| decode_image(&png)) else { return false };
    {
        let mut s = v.state();
        s.picture.hash = hash;
        s.picture.image = Some(Arc::new(CGImage { width: image.width, height: image.height, rgba: image.rgba }));
    }
    redraw(v);
    true
}

/// Where the text cursor of the focused field is, as `[x, y, height, r, g, b]`.
const CARET: &str = r#"(() => {
  const e = document.activeElement;
  const field = e && (e.localName === 'textarea' || (e.localName === 'input' && typeof e.selectionEnd === 'number'));
  if (!field && !(e && e.isContentEditable)) return '';
  const style = getComputedStyle(e), box = e.getBoundingClientRect(), color = style.color.match(/[\d.]+/g) || [0, 0, 0];
  const line = Math.min(box.height, parseFloat(style.fontSize) * 1.3);
  const answer = (x, y, h) => [x, y, h, color[0], color[1], color[2]].join();
  if (!field) {
    const s = getSelection();
    if (!s.rangeCount) return '';
    const r = s.getRangeAt(0).cloneRange();
    r.collapse(false);
    const c = r.getClientRects()[0];
    return c ? answer(c.left, c.top, c.height) : answer(box.left + parseFloat(style.paddingLeft), box.top + parseFloat(style.paddingTop), line);
  }
  // Lay the text before the cursor out in a copy of the field to find where it ends.
  const copy = document.createElement('div'), mark = document.createElement('span');
  for (const p of ['font', 'letterSpacing', 'wordSpacing', 'textTransform', 'textIndent', 'paddingTop', 'paddingLeft', 'paddingRight', 'borderTopWidth', 'borderLeftWidth', 'borderRightWidth', 'boxSizing', 'lineHeight', 'tabSize']) copy.style[p] = style[p];
  const wraps = e.localName === 'textarea';
  Object.assign(copy.style, { position: 'fixed', visibility: 'hidden', left: '0', top: '0', borderStyle: 'solid', whiteSpace: wraps ? 'pre-wrap' : 'pre', overflowWrap: 'break-word', width: wraps ? box.width + 'px' : 'auto' });
  const text = e.value.slice(0, e.selectionEnd);
  copy.textContent = e.type === 'password' ? '\u25CF'.repeat(text.length) : text;
  mark.textContent = '\u200B';
  copy.append(mark);
  document.documentElement.append(copy);
  const m = mark.getBoundingClientRect();
  copy.remove();
  const x = Math.min(box.left + m.left - e.scrollLeft, box.right - 2);
  return wraps ? answer(x, box.top + m.top - e.scrollTop, m.height) : answer(x, box.top + (box.height - line) / 2, line);
})()"#;

fn sync_caret(v: &Arc<View>) {
    let page = v.state().page.clone();
    let Some(p) = page else { return };
    let params = Json::obj()
        .with("expression", CARET)
        .with("target", context_target(&p.context).with("sandbox", "obuntu-internal"))
        .with("awaitPromise", false);
    let r = p.session.bidi.call_timeout("script.evaluate", params, Duration::from_secs(1));
    let answer = r.ok().map(|r| r.at("result").at("value").as_str().unwrap_or_default().to_owned()).unwrap_or_default();
    let n: Vec<f64> = answer.split(',').filter_map(|n| n.parse().ok()).collect();
    let caret = (n.len() == 6).then(|| Caret { x: n[0], y: n[1], height: n[2], color: [n[3] / 255.0, n[4] / 255.0, n[5] / 255.0] });
    let mut s = v.state();
    if s.picture.caret != caret {
        s.picture.caret = caret;
        s.picture.caret_since = caret.map(|_| Instant::now());
        s.picture.caret_lit = caret.is_some();
        drop(s);
        redraw(v);
    }
}

// ----- drawing -----

fn bounds(this: Id) -> CGRect {
    let st = store().lock().unwrap_or_else(|e| e.into_inner());
    let size = st.views.get(&(this as usize)).map(|s| (s.frame.size.width, s.frame.size.height)).unwrap_or_default();
    CGRect::new(0.0, 0.0, size.0, size.1)
}

extern "C-unwind" fn draw_rect(this: Id, _: Sel) {
    let Some(v) = view_of(this) else { return };
    let ctx = send(send(cls("NSGraphicsContext"), "currentContext", &[]), "CGContext", &[]) as *mut CGContext;
    let Some(ctx) = (unsafe { ctx.as_mut() }) else { return };
    let r = bounds(this);
    let (image, caret) = {
        let mut s = v.state();
        s.picture.set_size(r.size.width, r.size.height);
        s.picture.on_screen = true;
        let caret = s.picture.caret.filter(|_| s.picture.caret_visible());
        (s.picture.image.clone(), caret)
    };
    match image {
        Some(i) => ctx.draw_image(r, &i),
        None => {
            // A page that has not painted yet is white.
            ctx.set_rgb_fill_color(1.0, 1.0, 1.0, 1.0);
            ctx.fill_rect(r);
        }
    }
    if let Some(c) = caret {
        let y = if send_bool(this, "isFlipped", &[]) { c.y } else { r.size.height - c.y - c.height };
        let [red, green, blue] = c.color.map(|c| c as f32);
        ctx.set_rgb_fill_color(red, green, blue, 1.0);
        ctx.fill_rect(CGRect::new(c.x, y, 1.0, c.height));
    }
    v.run(|_| {}); // the thread may be waiting without a time limit
}

extern "C-unwind" fn did_move_to_window(this: Id, _: Sel) {
    if let Some(v) = view_of(this) {
        let shown = !send(this, "window", &[]).is_null();
        v.state().picture.on_screen = shown;
        v.run(|_| {});
    }
}

// ----- input -----

fn real(event: Id, key: &'static str) -> f64 {
    f64::from_bits(load(event, key))
}

/// An event's position in the page.
fn position(this: Id, event: Id) -> (i64, i64) {
    let sel = intern_sel("convertPoint:fromView:");
    let convert = class_getMethodImplementation(get_class("NSView"), sel);
    let convert: extern "C-unwind" fn(Id, Sel, CGPoint, Id) -> CGPoint = unsafe { std::mem::transmute(convert) };
    let p = convert(this, sel, CGPoint { x: real(event, "locationX"), y: real(event, "locationY") }, NIL);
    let size = bounds(this).size;
    let y = if send_bool(this, "isFlipped", &[]) { p.y } else { size.height - p.y };
    let inside = |d: f64, max: f64| d.clamp(0.0, (max - 1.0).max(0.0)) as i64;
    (inside(p.x, size.width), inside(y, size.height))
}

fn perform(v: &Arc<View>, source: Json) -> bool {
    let page = v.state().page.clone();
    let Some(p) = page else { return false };
    let params = context_target(&p.context).with("actions", vec![source]);
    let r = p.session.bidi.call_timeout("input.performActions", params, Duration::from_secs(5));
    if let (Err(e), true) = (&r, super::bidi::debug()) {
        eprintln!("[obuntu-mac-aot] web view input: {e}");
    }
    r.is_ok()
}

fn mouse_source(actions: Vec<Json>) -> Json {
    Json::obj().with("type", "pointer").with("id", "mouse").with("parameters", Json::obj().with("pointerType", "mouse")).with("actions", actions)
}
fn move_to((x, y): (i64, i64)) -> Json {
    Json::obj().with("type", "pointerMove").with("x", x).with("y", y)
}

fn button(this: Id, event: Id, down: bool) {
    let Some(v) = view_of(this) else { return };
    if down {
        send(send(this, "window", &[]), "makeFirstResponder:", &[this as usize]);
    }
    let at = position(this, event);
    // AppKit: left, right, middle; browsers: left, middle, right.
    let button = [0, 2, 1].get(load(event, "buttonNumber") as usize).copied().unwrap_or(load(event, "buttonNumber") as i64);
    bump(&v);
    v.run(move |v| {
        let press = Json::obj().with("type", if down { "pointerDown" } else { "pointerUp" }).with("button", button);
        perform(v, mouse_source(vec![move_to(at), press]));
        if !down {
            sync_caret(v);
        }
        tick(v);
    });
}
extern "C-unwind" fn mouse_down(this: Id, _: Sel, event: Id) {
    button(this, event, true);
}
extern "C-unwind" fn mouse_up(this: Id, _: Sel, event: Id) {
    button(this, event, false);
}

/// Pointer motion: only the latest position is sent, so a fast mouse cannot pile up work.
extern "C-unwind" fn mouse_moved(this: Id, _: Sel, event: Id) {
    let Some(v) = view_of(this) else { return };
    let at = position(this, event);
    if v.state().picture.hover.replace(at).is_some() {
        return;
    }
    v.run(|v| {
        let at = v.state().picture.hover.take();
        if let Some(at) = at {
            perform(v, mouse_source(vec![move_to(at)]));
            let soon = Instant::now() + Duration::from_millis(500);
            let mut s = v.state();
            s.picture.busy_until = s.picture.busy_until.max(Some(soon));
        }
    });
}

extern "C-unwind" fn scroll_wheel(this: Id, _: Sel, event: Id) {
    let Some(v) = view_of(this) else { return };
    let (x, y) = position(this, event);
    // Without precise deltas the event counts lines.
    let scale = if load(event, "hasPreciseScrollingDeltas") != 0 { 1.0 } else { 20.0 };
    let delta = |k| (-real(event, k) * scale).round() as i64;
    let (dx, dy) = (delta("scrollingDeltaX"), delta("scrollingDeltaY"));
    if (dx, dy) == (0, 0) {
        return;
    }
    bump(&v);
    v.run(move |v| {
        let a = Json::obj().with("type", "scroll").with("x", x).with("y", y).with("deltaX", dx).with("deltaY", dy);
        perform(v, Json::obj().with("type", "wheel").with("id", "wheel").with("actions", vec![a]));
        tick(v);
    });
}

const SHIFT: u64 = 1 << 17;
const CONTROL: u64 = 1 << 18;
const OPTION: u64 = 1 << 19;
const COMMAND: u64 = 1 << 20;

/// The WebDriver value of a key: private-use characters for those without text.
fn key_value(code: u64, characters: &str) -> Option<String> {
    let named = match code {
        36 => '\u{e006}',
        76 => '\u{e007}',
        48 => '\u{e004}',
        51 => '\u{e003}',
        53 => '\u{e00c}',
        117 => '\u{e017}',
        123 => '\u{e012}',
        124 => '\u{e014}',
        125 => '\u{e015}',
        126 => '\u{e013}',
        115 => '\u{e011}',
        119 => '\u{e010}',
        116 => '\u{e00e}',
        121 => '\u{e00f}',
        _ => {
            let c = characters.chars().next()?;
            // AppKit's own function-key characters mean nothing to a page.
            return (!c.is_control() && !('\u{f700}'..='\u{f8ff}').contains(&c)).then(|| c.to_string());
        }
    };
    Some(named.to_string())
}

fn key_action(down: bool, value: &str) -> Json {
    Json::obj().with("type", if down { "keyDown" } else { "keyUp" }).with("value", value)
}

fn keys(v: &Arc<View>, actions: Vec<Json>) {
    bump(v);
    v.run(move |v| {
        perform(v, Json::obj().with("type", "key").with("id", "keyboard").with("actions", actions));
        sync_caret(v);
        tick(v);
    });
}

/// Modifiers a key is held with. Mac shortcuts (Command) are the browser's Control ones.
fn held(flags: u64) -> Vec<&'static str> {
    let mut m = Vec::new();
    if flags & (CONTROL | COMMAND) != 0 {
        m.push("\u{e009}");
    }
    if flags & OPTION != 0 && m.is_empty() {
        m.push("\u{e00a}");
    }
    if flags & SHIFT != 0 {
        m.push("\u{e008}");
    }
    m
}

/// Presses keys together with their modifiers, or lets go of the key.
fn key_event(this: Id, event: Id, down: bool) {
    let Some(v) = view_of(this) else { return };
    let flags = load(event, "modifierFlags");
    let shortcut = flags & (CONTROL | COMMAND) != 0;
    let characters = text(load(event, if shortcut { "charactersIgnoringModifiers" } else { "characters" }) as Id);
    let Some(value) = key_value(load(event, "keyCode"), &characters) else { return };
    if shortcut && value.eq_ignore_ascii_case("v") {
        // The browser has a clipboard of its own, so pasting types the text.
        if down {
            paste(this, std::ptr::null(), NIL);
        }
        return;
    }
    let mods = held(flags);
    let mut actions: Vec<Json> = Vec::new();
    if down {
        actions.extend(mods.iter().map(|m| key_action(true, m)));
        actions.push(key_action(true, &value));
        actions.extend(mods.iter().rev().map(|m| key_action(false, m)));
    } else {
        actions.push(key_action(false, &value));
    }
    keys(&v, actions);
}
extern "C-unwind" fn key_down(this: Id, _: Sel, event: Id) {
    key_event(this, event, true);
}
extern "C-unwind" fn key_up(this: Id, _: Sel, event: Id) {
    key_event(this, event, false);
}

/// The focused page gets editing shortcuts before the menus do.
extern "C-unwind" fn perform_key_equivalent(this: Id, _: Sel, event: Id) -> u64 {
    let focused = send(send(this, "window", &[]), "firstResponder", &[]) == this;
    let key = text(load(event, "charactersIgnoringModifiers") as Id).to_ascii_lowercase();
    let edit = load(event, "modifierFlags") & COMMAND != 0 && matches!(key.as_str(), "a" | "c" | "v" | "x" | "z");
    if !focused || !edit {
        return 0;
    }
    key_event(this, event, true);
    key_event(this, event, false);
    1
}

fn press(this: Id, sequence: &[&str]) {
    let Some(v) = view_of(this) else { return };
    let down = sequence.iter().map(|k| key_action(true, k));
    keys(&v, down.chain(sequence.iter().rev().map(|k| key_action(false, k))).collect());
}
extern "C-unwind" fn copy(this: Id, _: Sel, _sender: Id) {
    press(this, &["\u{e009}", "c"]);
}
extern "C-unwind" fn cut(this: Id, _: Sel, _sender: Id) {
    press(this, &["\u{e009}", "x"]);
}
extern "C-unwind" fn select_all(this: Id, _: Sel, _sender: Id) {
    press(this, &["\u{e009}", "a"]);
}
extern "C-unwind" fn paste(this: Id, _: Sel, _sender: Id) {
    let Some(v) = view_of(this) else { return };
    let pb = send(cls("NSPasteboard"), "generalPasteboard", &[]);
    let t = text(send(pb, "stringForType:", &[ns("public.utf8-plain-text") as usize])).replace("\r\n", "\n");
    let typed = t.chars().map(|c| if c == '\n' { "\u{e006}".into() } else { c.to_string() });
    let actions: Vec<Json> = typed.flat_map(|c| [key_action(true, &c), key_action(false, &c)]).collect();
    if !actions.is_empty() {
        keys(&v, actions);
    }
}
extern "C-unwind" fn yes(_: Id, _: Sel) -> u64 {
    1
}

pub fn register(c: *mut ObjcClass) {
    methods(c, &[
        ("drawRect:", draw_rect as _),
        ("viewDidMoveToWindow", did_move_to_window as _),
        ("acceptsFirstResponder", yes as _),
        ("mouseDown:", mouse_down as _),
        ("mouseUp:", mouse_up as _),
        ("mouseMoved:", mouse_moved as _),
        ("mouseDragged:", mouse_moved as _),
        ("rightMouseDown:", mouse_down as _),
        ("rightMouseUp:", mouse_up as _),
        ("rightMouseDragged:", mouse_moved as _),
        ("otherMouseDown:", mouse_down as _),
        ("otherMouseUp:", mouse_up as _),
        ("scrollWheel:", scroll_wheel as _),
        ("keyDown:", key_down as _),
        ("keyUp:", key_up as _),
        ("performKeyEquivalent:", perform_key_equivalent as _),
        ("copy:", copy as _),
        ("cut:", cut as _),
        ("paste:", paste as _),
        ("selectAll:", select_all as _),
    ]);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_map_to_what_a_browser_understands() {
        assert_eq!(key_value(0, "a").as_deref(), Some("a"));
        assert_eq!(key_value(36, "\r").as_deref(), Some("\u{e006}"));
        assert_eq!(key_value(123, "\u{f702}").as_deref(), Some("\u{e012}"));
        assert_eq!(key_value(122, "\u{f704}"), None, "F1");
        assert_eq!(held(COMMAND | SHIFT), ["\u{e009}", "\u{e008}"]);
    }

    #[test]
    fn the_caret_is_solid_after_moving_and_then_blinks() {
        let mut p = Picture { caret_since: Some(Instant::now()), ..Default::default() };
        assert!(p.caret_visible());
        p.caret_since = Instant::now().checked_sub(BLINK + BLINK / 2);
        assert!(!p.caret_visible());
    }
}
