//! Menus that open: `popUpMenuPositioningItem:atLocation:inView:`, context menus, and the
//! menus of pop-up buttons. Each open menu is a surface of its own over the window, so it may
//! reach outside of it. While one is open it takes the pointer and the keys.

use crate::controls::view;
use crate::drawing::{colour, draw_image, draw_template, image_size};
use crate::views::{convert_point, view_bounds_rect};
use crate::window::windows;
use obuntu_abi_foundation::support::*;
use obuntu_bridge_cg::{CGContext, CGPoint, CGRect, CGSize, CTFont, CTLine};
use obuntu_bridge_wayland::{window_scale, KeyInput, Place, WaylandEvent};
use std::collections::VecDeque;
use std::sync::Mutex;
use std::time::{Duration, Instant};

const FONT: f64 = 13.0;
const ROW: f64 = 22.0;
const LINE: f64 = 11.0;
/// Around the rows, above and below, and at each side of them.
const PAD: f64 = 5.0;
const SIDE: f64 = 5.0;
const EDGE: f64 = 9.0;
const TICK: f64 = 16.0;
const CHEVRON: f64 = 14.0;

fn semantic(name: &str) -> [f32; 4] {
    colour(send(class("NSColor"), name, &[]))
}
fn number(o: Id, message: &str) -> usize {
    send(o, message, &[]) as usize
}
fn yes(o: Id, message: &str) -> bool {
    asks(o, message, &[])
}
fn font() -> CTFont {
    CTFont::styled("", FONT, false)
}
fn width(t: &str) -> f64 {
    CTLine::new(t, font(), None).measure_width()
}

struct Row {
    item: Id,
    y: f64,
    h: f64,
}
/// One open menu.
struct Level {
    menu: Id,
    rows: Vec<Row>,
    /// Where it is, from the top left of the window.
    at: (f64, f64),
    size: (f64, f64),
    /// How much of what is above is out of sight, in one that is too tall.
    scrolled: f64,
    tall: f64,
    lit: Option<usize>,
    popup: Option<u32>,
    ticks: bool,
    stale: bool,
}
// Menus and events are the main thread's.
thread_local!(static EVENTS: std::cell::RefCell<Option<VecDeque<WaylandEvent>>> = const { std::cell::RefCell::new(None) });
fn events<R>(f: impl FnOnce(&mut Option<VecDeque<WaylandEvent>>) -> R) -> R {
    EVENTS.with_borrow_mut(f)
}
pub(crate) fn is_open() -> bool {
    events(|e| e.is_some())
}
/// Gives an event to the open menu; false if none is open, or it is of no use to it.
pub(crate) fn take(ev: &WaylandEvent) -> bool {
    use WaylandEvent::*;
    if !matches!(ev, PointerEnter { .. } | PointerMotion { .. } | PointerButton { .. } | Scroll { .. } | Key(_) | PopupDone { .. } | Close | KeyboardLeave) {
        return false;
    }
    events(|e| e.as_mut().map(|q| q.push_back(ev.clone())).is_some()) && !matches!(ev, Close | KeyboardLeave)
}

/// The symbols of a key equivalent, as menus show it.
fn shortcut(item: Id) -> String {
    let key = string(send(item, "keyEquivalent", &[])).unwrap_or_default();
    let Some(c) = key.chars().next() else { return String::new() };
    let mask = number(item, "keyEquivalentModifierMask");
    let mut s = String::new();
    for (bit, symbol) in [(18, '⌃'), (19, '⌥'), (17, '⇧'), (20, '⌘')] {
        if mask >> bit & 1 != 0 || bit == 17 && c.is_uppercase() {
            s.push(symbol);
        }
    }
    match c {
        '\r' | '\n' => s.push('↩'),
        '\u{3}' => s.push('⌅'),
        '\u{1b}' => s.push('⎋'),
        '\t' => s.push('⇥'),
        ' ' => s.push_str("Space"),
        '\u{8}' | '\u{7f}' => s.push('⌫'),
        '\u{f728}' => s.push('⌦'),
        '\u{f700}' => s.push('↑'),
        '\u{f701}' => s.push('↓'),
        '\u{f702}' => s.push('←'),
        '\u{f703}' => s.push('→'),
        '\u{f704}'..='\u{f726}' => s.push_str(&format!("F{}", c as u32 - 0xf703)),
        c => s.extend(c.to_uppercase()),
    }
    s
}
fn own_view(item: Id) -> Id {
    if responds(item, "view") { send(item, "view", &[]) } else { NIL }
}
fn is_enabled(item: Id) -> bool {
    yes(item, "isEnabled") && !yes(item, "isSeparatorItem")
}
fn title(item: Id) -> String {
    string(send(item, "title", &[])).unwrap_or_default()
}

/// What a menu needs before it opens: its delegate fills it in, and its items are asked
/// whether they can be used.
pub fn prepare(menu: Id) {
    let delegate = send(menu, "delegate", &[]);
    if responds(delegate, "menuNeedsUpdate:") {
        send(delegate, "menuNeedsUpdate:", &[menu as usize]);
    } else if responds(delegate, "numberOfItemsInMenu:") && responds(delegate, "menu:updateItem:atIndex:shouldCancel:") {
        let n = send(delegate, "numberOfItemsInMenu:", &[menu as usize]) as isize;
        if n >= 0 {
            while (number(menu, "numberOfItems") as isize) < n {
                send(menu, "addItemWithTitle:action:keyEquivalent:", &[text("") as usize, 0, text("") as usize]);
            }
            while number(menu, "numberOfItems") as isize > n {
                send(menu, "removeItemAtIndex:", &[n as usize]);
            }
            for (i, item) in list(send(menu, "itemArray", &[])).into_iter().enumerate() {
                if !asks(delegate, "menu:updateItem:atIndex:shouldCancel:", &[menu as usize, item as usize, i, 0]) {
                    break;
                }
            }
        }
    }
    send(menu, "update", &[]);
    notify("NSMenuDidBeginTrackingNotification", menu, NIL);
    if responds(delegate, "menuWillOpen:") {
        send(delegate, "menuWillOpen:", &[menu as usize]);
    }
}
pub fn finished(menu: Id) {
    let delegate = send(menu, "delegate", &[]);
    if responds(delegate, "menuDidClose:") {
        send(delegate, "menuDidClose:", &[menu as usize]);
    }
    notify("NSMenuDidEndTrackingNotification", menu, NIL);
}
fn measure(menu: Id, least: f64) -> Level {
    let all: Vec<Id> = list(send(menu, "itemArray", &[])).into_iter().filter(|&i| !yes(i, "isHidden")).collect();
    let ticks = all.iter().any(|&i| number(i, "state") != 0);
    let keys = all.iter().map(|&i| width(&shortcut(i))).fold(0.0, f64::max);
    let subs = all.iter().any(|&i| !send(i, "submenu", &[]).is_null());
    let (mut y, mut wide, mut rows) = (PAD, 0f64, Vec::new());
    for item in all {
        let v = own_view(item);
        let h = if !v.is_null() {
            let s = view(v).map_or(CGSize::default(), |v| v.frame.size);
            wide = wide.max(s.width - 2.0 * SIDE);
            s.height
        } else if yes(item, "isSeparatorItem") {
            LINE
        } else {
            let image = image_size(send(item, "image", &[]));
            let indent = number(item, "indentationLevel") as f64 * 12.0;
            wide = wide.max(width(&title(item)) + indent + if image.width > 0.0 { image.width.min(18.0) + 6.0 } else { 0.0 } + 2.0 * EDGE + if ticks { TICK } else { 0.0 } + if keys > 0.0 { keys + 24.0 } else { 0.0 } + if subs { CHEVRON } else { 0.0 });
            ROW
        };
        rows.push(Row { item, y, h });
        y += h;
    }
    let tall = y + PAD;
    let screen = obuntu_bridge_wayland::main_display().height as f64;
    let least = least.max(if responds(menu, "minimumWidth") { minimum_width(menu) } else { 0.0 });
    Level { menu, rows, at: (0.0, 0.0), size: ((wide + 2.0 * SIDE).ceil().max(least).max(60.0), tall.min(screen - 40.0).max(ROW)), scrolled: 0.0, tall, lit: None, popup: None, ticks, stale: true }
}
fn minimum_width(menu: Id) -> f64 {
    f64::from_bits(obuntu_abi_foundation::props::load(menu, "minimumWidth"))
}

fn draw(l: &Level, c: &mut CGContext) {
    let (w, h) = l.size;
    let whole = CGRect::new(0.0, 0.0, w, h);
    c.gstate.fill_color = semantic("windowBackgroundColor");
    c.gstate.fill_color[3] = 1.0;
    c.fill_rounded_rect(whole, 8.0);
    crate::drawing::while_current(c, true, |c| {
        let p = send(class("NSBezierPath"), "bezierPath", &[]);
        crate::drawing::add_rounded(p, CGRect::new(0.5, 0.5, w - 1.0, h - 1.0), 7.5);
        c.gstate.stroke_color = semantic("separatorColor");
        crate::drawing::stroke(p, 1.0);
        c.save_gstate();
        c.clip_to_rect(CGRect::new(0.0, 1.0, w, h - 2.0));
        c.translate_ctm(0.0, -l.scrolled);
        for (i, r) in l.rows.iter().enumerate() {
            draw_row(c, l, i, r);
        }
        c.restore_gstate();
        // More above or below what is seen.
        for (more, y, d) in [(l.scrolled > 0.5, 7.0, -3.0), (l.scrolled < l.tall - h - 0.5, h - 7.0, 3.0)] {
            if more {
                c.gstate.fill_color = semantic("windowBackgroundColor");
                c.fill_rect(CGRect::new(1.0, if d < 0.0 { 1.0 } else { h - 14.0 }, w - 2.0, 13.0));
                chevron(c, semantic("labelColor"), [(w * 0.5 - 4.0, y - d * 0.5), (w * 0.5, y + d * 0.5), (w * 0.5 + 4.0, y - d * 0.5)]);
            }
        }
    });
}
fn chevron(c: &mut CGContext, color: [f32; 4], points: [(f64, f64); 3]) {
    let p = send(class("NSBezierPath"), "bezierPath", &[]);
    crate::drawing::add_line(p, &points.map(|(x, y)| CGPoint { x, y }));
    c.gstate.stroke_color = color;
    crate::drawing::stroke(p, 1.5);
}
fn draw_row(c: &mut CGContext, l: &Level, i: usize, r: &Row) {
    let w = l.size.0;
    let v = own_view(r.item);
    if !v.is_null() {
        c.save_gstate();
        c.translate_ctm(0.0, r.y);
        crate::state::render_view_tree(v as usize, c);
        return c.restore_gstate();
    }
    if yes(r.item, "isSeparatorItem") {
        c.gstate.fill_color = semantic("separatorColor");
        return c.fill_rect(CGRect::new(SIDE + EDGE, r.y + (r.h * 0.5).floor(), w - 2.0 * (SIDE + EDGE), 1.0));
    }
    let live = is_enabled(r.item);
    let lit = l.lit == Some(i) && live;
    if lit {
        c.gstate.fill_color = semantic("controlAccentColor");
        c.fill_rounded_rect(CGRect::new(SIDE, r.y, w - 2.0 * SIDE, r.h), 5.0);
    }
    let ink = if lit { [1.0; 4] } else if live { semantic("labelColor") } else { semantic("tertiaryLabelColor") };
    let faint = if lit { ink } else if live { semantic("secondaryLabelColor") } else { ink };
    let baseline = r.y + r.h * 0.5 + FONT * 0.35;
    let put = |c: &mut CGContext, t: &str, x: f64, color: [f32; 4]| CTLine::new(t, font(), Some(color)).draw_at(c, x, baseline);
    let mut x = SIDE + EDGE;
    let mid = r.y + r.h * 0.5;
    match number(r.item, "state") as isize {
        0 => {}
        -1 => {
            c.gstate.fill_color = ink;
            c.fill_rect(CGRect::new(x - 2.0, mid - 0.75, 8.0, 1.5));
        }
        _ => chevron(c, ink, [(x - 2.0, mid), (x + 1.0, mid + 3.5), (x + 6.5, mid - 4.0)]),
    }
    x += if l.ticks { TICK } else { 0.0 } + number(r.item, "indentationLevel") as f64 * 12.0;
    let image = send(r.item, "image", &[]);
    let size = image_size(image);
    if size.width > 0.0 {
        let scale = (18.0 / size.width.max(size.height)).min(1.0);
        let (iw, ih) = (size.width * scale, size.height * scale);
        let to = CGRect::new(x, mid - ih * 0.5, iw, ih);
        if crate::image::image_is_template(image as usize) { draw_template(image, to, ink) } else { draw_image(image, to, CGRect::default(), 2, if live { 1.0 } else { 0.4 }, true) }
        x += iw + 6.0;
    }
    put(c, &title(r.item), x, ink);
    let right = w - SIDE - EDGE;
    if !send(r.item, "submenu", &[]).is_null() {
        return chevron(c, faint, [(right - 4.0, mid - 4.0), (right, mid), (right - 4.0, mid + 4.0)]);
    }
    let keys = shortcut(r.item);
    if !keys.is_empty() {
        put(c, &keys, right - width(&keys), faint);
    }
}

/// Menus that are open, for windows that are not on a screen, whose pictures show them.
static SHOWN: Mutex<Vec<(usize, (f64, f64), u32, u32, Vec<u8>)>> = Mutex::new(Vec::new());
/// Whether a menu is drawn in a window.
pub(crate) fn is_over(win: usize) -> bool {
    SHOWN.lock().unwrap().iter().any(|s| s.0 == win)
}
pub(crate) fn draw_over(win: usize, c: &mut CGContext, scale: f64) {
    for (_, at, w, h, pixels) in SHOWN.lock().unwrap().iter().filter(|s| s.0 == win) {
        let (left, top) = ((at.0 * scale) as i32, (at.1 * scale) as i32);
        for y in 0..*h as i32 {
            for x in 0..*w as i32 {
                let i = (y as usize * *w as usize + x as usize) * 4;
                let p = &pixels[i..i + 4];
                if p[3] > 0 {
                    c.blend_pixel(left + x, top + y, [p[0] as f32 / 255.0, p[1] as f32 / 255.0, p[2] as f32 / 255.0, 1.0], p[3] as f32 / 255.0);
                }
            }
        }
    }
}

struct Tracker {
    /// The window with the connection; the surface it opens from, if that is over it, and
    /// where it is.
    window: usize,
    above: Option<u32>,
    base: (f64, f64),
    levels: Vec<Level>,
    pointer: (f64, f64),
    opened: Instant,
    /// The pointer went somewhere, so that letting go of the button chooses.
    moved: bool,
    /// The button was pressed again since it opened.
    pressed: bool,
    on_screen: bool,
    /// When the row under the pointer opens its submenu.
    waits: Option<(usize, usize, Instant)>,
}
enum Outcome {
    Goes,
    Ends,
    Picks(Id),
}
impl Tracker {
    fn open(&mut self, mut l: Level, from: Option<usize>, beside: (f64, f64, f64, f64), offset: f64) {
        let parent = from.map_or(self.above, |p| self.levels[p].popup);
        let base = from.map_or(self.base, |p| self.levels[p].at);
        l.at = (base.0 + beside.0 + if from.is_some() { beside.2 } else { 0.0 }, base.1 + beside.1 + offset);
        if self.on_screen {
            let r = |v: f64| v.round() as i32;
            let place = Place { beside: (r(beside.0), r(beside.1), r(beside.2), r(beside.3)), offset: (0, r(offset)), to_the_side: from.is_some(), size: (l.size.0 as u32, l.size.1.ceil() as u32), grab: true };
            let opened = windows().lock().unwrap().get_mut(&self.window).and_then(|w| w.wayland.as_mut()).map(|w| w.open_popup(parent, place));
            match opened {
                Some(Ok((popup, at))) => (l.popup, l.at) = (Some(popup), (at.0 as f64, at.1 as f64)),
                Some(Err(e)) => return eprintln!("[AppKit] a menu could not be shown: {e}"),
                None => return,
            }
        }
        self.levels.push(l);
        self.show();
    }
    /// Draws what changed.
    fn show(&mut self) {
        let scale = window_scale().max(1);
        for l in self.levels.iter_mut().filter(|l| l.stale) {
            l.stale = false;
            let (w, h) = (l.size.0.ceil() as u32 * scale, l.size.1.ceil() as u32 * scale);
            let mut c = CGContext::new(w, h);
            c.clear_rect(CGRect::new(0.0, 0.0, w as f64, h as f64));
            c.scale_ctm(scale as f64, scale as f64);
            draw(l, &mut c);
            if let Some(p) = l.popup {
                if let Some(Err(e)) = windows().lock().unwrap().get_mut(&self.window).and_then(|win| win.wayland.as_mut()).map(|win| win.present_popup(p, c.pixels(), w, h, scale)) {
                    eprintln!("[AppKit] a menu could not be drawn: {e}");
                }
            } else {
                let mut shown = SHOWN.lock().unwrap();
                shown.retain(|s| s.1 != l.at);
                shown.push((self.window, l.at, w, h, c.pixels().to_vec()));
            }
        }
    }
    fn close_from(&mut self, n: usize) {
        while self.levels.len() > n {
            let l = self.levels.pop().unwrap();
            if let Some(p) = l.popup {
                if let Some(w) = windows().lock().unwrap().get_mut(&self.window).and_then(|w| w.wayland.as_mut()) {
                    w.close_popup(p);
                }
            } else {
                SHOWN.lock().unwrap().retain(|s| s.1 != l.at);
            }
            finished(l.menu);
        }
    }
    /// The deepest menu under a point, and its row there.
    fn under(&self, (x, y): (f64, f64)) -> Option<(usize, Option<usize>)> {
        self.levels.iter().enumerate().rev().find(|(_, l)| x >= l.at.0 && y >= l.at.1 && x < l.at.0 + l.size.0 && y < l.at.1 + l.size.1).map(|(i, l)| {
            let y = y - l.at.1 + l.scrolled;
            (i, l.rows.iter().position(|r| y >= r.y && y < r.y + r.h))
        })
    }
    fn light(&mut self, level: usize, row: Option<usize>) {
        let l = &mut self.levels[level];
        let row = row.filter(|&r| is_enabled(l.rows[r].item));
        if l.lit == row {
            return;
        }
        l.lit = row;
        l.stale = true;
        if let Some(r) = row {
            let (top, foot) = (l.rows[r].y, l.rows[r].y + l.rows[r].h);
            l.scrolled = l.scrolled.min((top - ROW).max(0.0)).max((foot + ROW - l.size.1).min(l.tall - l.size.1)).max(0.0);
        }
        let (menu, item) = (l.menu, row.map_or(NIL, |r| l.rows[r].item));
        let delegate = send(menu, "delegate", &[]);
        if responds(delegate, "menu:willHighlightItem:") {
            send(delegate, "menu:willHighlightItem:", &[menu as usize, item as usize]);
        }
    }
    fn submenu(&self, level: usize, row: usize) -> Id {
        let item = self.levels[level].rows[row].item;
        if is_enabled(item) { send(item, "submenu", &[]) } else { NIL }
    }
    fn open_submenu(&mut self, level: usize, row: usize) {
        let sub = self.submenu(level, row);
        if sub.is_null() || self.levels.get(level + 1).is_some_and(|l| l.menu == sub) {
            return;
        }
        self.close_from(level + 1);
        prepare(sub);
        let l = &self.levels[level];
        let r = &l.rows[row];
        let beside = (2.0, r.y - l.scrolled, l.size.0 - 4.0, r.h);
        self.open(measure(sub, 0.0), Some(level), beside, -PAD);
    }
    fn step(&mut self, by: isize) {
        let level = self.levels.len() - 1;
        let l = &self.levels[level];
        let n = l.rows.len() as isize;
        let mut at = l.lit.map_or(if by > 0 { -1 } else { n }, |r| r as isize);
        for _ in 0..n {
            at = (at + by).rem_euclid(n);
            if is_enabled(l.rows[at as usize].item) {
                return self.light(level, Some(at as usize));
            }
        }
    }
    fn choose(&mut self, level: usize, row: usize) -> Outcome {
        let item = self.levels[level].rows[row].item;
        if !self.submenu(level, row).is_null() {
            self.open_submenu(level, row);
            return Outcome::Goes;
        }
        if is_enabled(item) && own_view(item).is_null() { Outcome::Picks(item) } else { Outcome::Goes }
    }
    fn key(&mut self, k: &KeyInput) -> Outcome {
        const ESCAPE: u32 = 1;
        const RETURN: u32 = 28;
        const KEYPAD_ENTER: u32 = 96;
        const SPACE: u32 = 57;
        const UP: u32 = 103;
        const LEFT: u32 = 105;
        const RIGHT: u32 = 106;
        const DOWN: u32 = 108;
        if !k.pressed {
            return Outcome::Goes;
        }
        let level = self.levels.len() - 1;
        match k.keycode {
            ESCAPE => return Outcome::Ends,
            UP => self.step(-1),
            DOWN => self.step(1),
            LEFT if level > 0 => self.close_from(level),
            RIGHT => {
                if let Some(r) = self.levels[level].lit.filter(|&r| !self.submenu(level, r).is_null()) {
                    self.open_submenu(level, r);
                    self.step(1);
                }
            }
            RETURN | KEYPAD_ENTER | SPACE => {
                if let Some(r) = self.levels[level].lit {
                    return self.choose(level, r);
                }
            }
            _ => {
                // A letter goes to the next item that begins with it.
                let typed = k.text_unmodified.to_lowercase();
                let l = &self.levels[level];
                let n = l.rows.len();
                let from = l.lit.map_or(0, |r| r + 1);
                let found = (0..n).map(|i| (from + i) % n).find(|&i| !typed.trim().is_empty() && is_enabled(l.rows[i].item) && title(l.rows[i].item).to_lowercase().starts_with(&typed));
                if found.is_some() {
                    self.light(level, found);
                }
            }
        }
        Outcome::Goes
    }
    fn handle(&mut self, ev: WaylandEvent) -> Outcome {
        const DELAY: Duration = Duration::from_millis(180);
        match ev {
            WaylandEvent::PointerEnter { x, y } | WaylandEvent::PointerMotion { x, y } => {
                let far = (x - self.pointer.0).abs() + (y - self.pointer.1).abs() > 3.0;
                self.moved |= far && !self.pointer.0.is_nan();
                self.pointer = (x, y);
                let Some((level, row)) = self.under((x, y)) else {
                    let last = self.levels.len() - 1;
                    self.light(last, None);
                    return Outcome::Goes;
                };
                self.light(level, row);
                // Its submenu opens, and another one closes, once the pointer stays.
                let open = self.levels.get(level + 1).map(|l| l.menu);
                let wanted = row.map(|r| self.submenu(level, r)).filter(|m| !m.is_null());
                if open != wanted {
                    if self.waits.is_none_or(|w| (w.0, w.1) != (level, row.unwrap_or(usize::MAX))) {
                        self.waits = Some((level, row.unwrap_or(usize::MAX), Instant::now() + DELAY));
                    }
                } else {
                    self.waits = None;
                }
            }
            WaylandEvent::PointerButton { pressed, .. } => {
                // A press of its own ends the one that opened it.
                self.moved |= pressed;
                let quick = !self.moved || !self.pressed && self.opened.elapsed() < Duration::from_millis(250);
                self.pressed |= pressed;
                return match self.under(self.pointer) {
                    // The press that opened it is let go of; the menu stays.
                    _ if !pressed && quick => {
                        self.moved = true;
                        self.opened -= Duration::from_secs(1);
                        Outcome::Goes
                    }
                    None if pressed => Outcome::Ends,
                    None => Outcome::Goes,
                    Some((level, Some(row))) if !pressed => self.choose(level, row),
                    Some(_) => Outcome::Goes,
                };
            }
            WaylandEvent::Scroll { dy, .. } => {
                if let Some((level, _)) = self.under(self.pointer) {
                    let l = &mut self.levels[level];
                    l.scrolled = (l.scrolled + dy).clamp(0.0, (l.tall - l.size.1).max(0.0));
                    l.stale = true;
                }
            }
            WaylandEvent::Key(k) => return self.key(&k),
            WaylandEvent::PopupDone { .. } | WaylandEvent::Close | WaylandEvent::KeyboardLeave => return Outcome::Ends,
            _ => {}
        }
        Outcome::Goes
    }
    fn after_waiting(&mut self) {
        let Some((level, row, _)) = self.waits.filter(|w| Instant::now() >= w.2) else { return };
        self.waits = None;
        if level >= self.levels.len() {
            return;
        }
        if row != usize::MAX && !self.submenu(level, row).is_null() { self.open_submenu(level, row) } else { self.close_from(level + 1) }
    }
}

static CANCELLED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Opens a menu with `item` (or its top, if nil) at a point of a view, and waits until
/// something is chosen or it is closed. What was chosen comes back, and its action is sent.
pub(crate) fn open_at(menu: Id, item: Id, at: CGPoint, over: Id, least: f64) -> Option<Id> {
    use std::sync::atomic::Ordering::SeqCst;
    if menu.is_null() || events(|e| e.is_some()) {
        return None;
    }
    let window = if over.is_null() { send(crate::app::shared_application(), "keyWindow", &[]) } else { send(over, "window", &[]) } as usize;
    let (host, above, base) = crate::panels::host_of(window);
    let Some(height) = windows().lock().unwrap().get(&window).map(|w| w.frame.size.height) else { return None };
    let on_screen = windows().lock().unwrap().get(&host).is_some_and(|w| w.wayland.is_some());
    let p = convert_point(at, over as usize, 0);
    prepare(menu);
    let l = measure(menu, least);
    if l.rows.is_empty() {
        finished(menu);
        return None;
    }
    let row = l.rows.iter().position(|r| r.item == item);
    // The item is where asked: its middle on a control's, and its title over the control's.
    let up = row.map_or(0.0, |r| {
        let own = if over.is_null() { ROW } else { view_bounds_rect(over as usize).size.height };
        l.rows[r].y + (l.rows[r].h - own.min(40.0)) * 0.5
    });
    CANCELLED.store(false, SeqCst);
    events(|e| *e = Some(script()));
    let mut t = Tracker { window: host, above, base, levels: Vec::new(), pointer: (f64::NAN, f64::NAN), opened: Instant::now(), moved: false, pressed: false, on_screen, waits: None };
    t.open(l, None, (p.x, height - p.y, 1.0, 1.0), -up);
    if t.levels.is_empty() {
        events(|e| *e = None);
        finished(menu);
        return None;
    }
    t.light(0, row);
    let picked = loop {
        let mut outcome = Outcome::Goes;
        while let Some(ev) = events(|e| e.as_mut().and_then(|q| q.pop_front())) {
            outcome = t.handle(ev);
            if !matches!(outcome, Outcome::Goes) {
                break;
            }
        }
        match outcome {
            Outcome::Picks(i) => break Some(i),
            Outcome::Ends => break None,
            Outcome::Goes => {}
        }
        if CANCELLED.swap(false, SeqCst) || !asks(window as Id, "isVisible", &[]) && on_screen {
            break None;
        }
        t.after_waiting();
        t.show();
        pooled(|| crate::appkit_ext::turn_app(0.01, crate::appkit_ext::TRACKING_MODE));
    };
    let from = picked.and_then(|p| t.levels.iter().find(|l| l.rows.iter().any(|r| r.item == p)).map(|l| l.menu));
    let kept = picked.map(Held::new);
    t.close_from(0);
    events(|e| *e = None);
    if let (Some(i), Some(m)) = (picked, from) {
        let place = send(m, "indexOfItem:", &[i as usize]) as isize;
        if place >= 0 {
            send(m, "performActionForItemAtIndex:", &[place as usize]);
        }
    }
    kept.map(|k| objc_autorelease(objc_retain(k.get())))
}
#[cfg(not(test))]
fn script() -> VecDeque<WaylandEvent> {
    VecDeque::new()
}
#[cfg(test)]
thread_local!(static SCRIPT: std::cell::RefCell<VecDeque<WaylandEvent>> = const { std::cell::RefCell::new(VecDeque::new()) });
#[cfg(test)]
fn script() -> VecDeque<WaylandEvent> {
    SCRIPT.take()
}

// ---------------------------------------------------------------- Messages

extern "C-unwind" fn me_pop_up(this: Id, _: Sel, item: Id, at: CGPoint, over: Id) -> bool {
    open_at(this, item, at, over, 0.0).is_some()
}
extern "C-unwind" fn me_context(_: Id, _: Sel, menu: Id, event: Id, over: Id) {
    let at = crate::indicators::pointer(over, event);
    open_at(menu, NIL, at, over, 0.0);
}
extern "C-unwind" fn me_context_font(this: Id, s: Sel, menu: Id, event: Id, over: Id, _font: Id) {
    me_context(this, s, menu, event, over);
}
extern "C-unwind" fn me_cancel(_: Id, _: Sel) {
    CANCELLED.store(true, std::sync::atomic::Ordering::SeqCst);
}
extern "C-unwind" fn me_perform(this: Id, _: Sel, i: isize) {
    let item = send(this, "itemAtIndex:", &[i as usize]);
    let action = if item.is_null() { NIL } else { send(item, "action", &[]) };
    let done = !item.is_null() && crate::bindings::chosen(item);
    if !action.is_null() || done {
        notify("NSMenuWillSendActionNotification", this, NIL);
        send(crate::app::shared_application(), "sendAction:to:from:", &[action as usize, send(item, "target", &[]) as usize, item as usize]);
        notify("NSMenuDidSendActionNotification", this, NIL);
    }
}
extern "C-unwind" fn v_menu_for(this: Id, _: Sel, _event: Id) -> Id {
    send(this, "menu", &[])
}
/// A click with the right button opens the view's menu, or goes on to what it is in.
extern "C-unwind" fn v_right_down(this: Id, _: Sel, event: Id) {
    let menu = send(this, "menuForEvent:", &[event as usize]);
    if !menu.is_null() {
        if responds(this, "willOpenMenu:withEvent:") {
            send(this, "willOpenMenu:withEvent:", &[menu as usize, event as usize]);
        }
        me_context(NIL, std::ptr::null(), menu, event, this);
        if responds(this, "didCloseMenu:withEvent:") {
            send(this, "didCloseMenu:withEvent:", &[menu as usize, event as usize]);
        }
        return;
    }
    let next = send(this, "nextResponder", &[]);
    if !next.is_null() {
        send(next, "rightMouseDown:", &[event as usize]);
    }
}
/// Whether a view has a menu for a click with Control held, which then opens it.
pub(crate) fn opens_for(target: Id, event: Id) -> bool {
    responds(target, "menuForEvent:") && !send(target, "menuForEvent:", &[event as usize]).is_null()
}

pub fn register() {
    use obuntu_abi_foundation::payload::{override_class_method, override_method};
    use obuntu_abi_foundation::props::{property, Kind};
    let m = class("NSMenu") as *mut _;
    property(m, "minimumWidth", Kind::Real, None, 0);
    for (s, f) in [("popUpMenuPositioningItem:atLocation:inView:", me_pop_up as P), ("cancelTracking", me_cancel as P), ("cancelTrackingWithoutAnimation", me_cancel as P), ("performActionForItemAtIndex:", me_perform as P)] {
        override_method(m, s, f);
    }
    override_class_method(m, "popUpContextMenu:withEvent:forView:", me_context as P);
    override_class_method(m, "popUpContextMenu:withEvent:forView:withFont:", me_context_font as P);
    property(class("NSMenuItem") as *mut _, "indentationLevel", Kind::Int, None, 0);
    let v = class("NSView") as *mut _;
    property(v, "menu", Kind::Strong, None, 0);
    override_method(v, "menuForEvent:", v_menu_for as P);
    override_method(v, "rightMouseDown:", v_right_down as P);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::views::{make_view_with_frame, view_add_subview};

    fn key(keycode: u32) -> WaylandEvent {
        WaylandEvent::Key(KeyInput { keycode, pressed: true, ..Default::default() })
    }
    fn window() -> (Id, Id) {
        crate::init_appkit_classes();
        let win = crate::window::create_window("menus", 400, 300);
        let content = make_view_with_frame(CGRect::new(0.0, 0.0, 400.0, 300.0));
        send(win, "setContentView:", &[content as usize]);
        (win, content)
    }
    fn menu(titles: &[&str]) -> Id {
        let m = send(send(class("NSMenu"), "alloc", &[]), "initWithTitle:", &[text("") as usize]);
        for t in titles {
            let i = if *t == "-" { send(class("NSMenuItem"), "separatorItem", &[]) } else { send(send(class("NSMenuItem"), "alloc", &[]), "initWithTitle:action:keyEquivalent:", &[text(t) as usize, 0, text("") as usize]) };
            send(m, "addItem:", &[i as usize]);
        }
        send(m, "setAutoenablesItems:", &[0]);
        m
    }

    #[test]
    fn an_open_menu_is_chosen_from_with_keys_and_pointer() {
        let (_win, content) = window();
        let m = menu(&["Cut", "-", "Copy", "Paste"]);
        let choose = |events: Vec<WaylandEvent>| {
            SCRIPT.set(events.into());
            open_at(m, NIL, CGPoint { x: 10.0, y: 200.0 }, content, 0.0).map(title)
        };
        const DOWN: u32 = 108;
        const RETURN: u32 = 28;
        assert_eq!(choose(vec![key(DOWN), key(DOWN), key(RETURN)]).as_deref(), Some("Copy"), "lines are passed over");
        assert_eq!(choose(vec![key(1)]), None, "Escape closes it");
        // Its top is 100 from the window's; the third of its rows is after a line.
        let y = 100.0 + PAD + ROW + LINE + ROW * 0.5;
        let press = |pressed| WaylandEvent::PointerButton { button: 0x110, pressed };
        let to = |x, y| WaylandEvent::PointerMotion { x, y };
        assert_eq!(choose(vec![to(12.0, 100.0), press(false), to(30.0, y), press(true), press(false)]).as_deref(), Some("Copy"), "the click that opened it does not choose");
        assert_eq!(choose(vec![to(300.0, 20.0), press(false), press(true)]), None, "a click elsewhere closes it");
    }

    #[test]
    fn submenus_open_and_can_be_chosen_from() {
        let (_win, content) = window();
        let m = menu(&["First", "More"]);
        let sub = menu(&["One", "Two"]);
        send(send(m, "itemAtIndex:", &[1]), "setSubmenu:", &[sub as usize]);
        SCRIPT.set(vec![key(108), key(108), key(106), key(108), key(28)].into());
        assert_eq!(open_at(m, NIL, CGPoint { x: 10.0, y: 200.0 }, content, 0.0).map(title).as_deref(), Some("Two"));
    }

    #[test]
    fn a_pop_up_button_shows_what_was_chosen() {
        let (_win, content) = window();
        let b = send(send(class("NSPopUpButton"), "alloc", &[]), "init", &[]);
        view_add_subview(content, b);
        for t in ["PNG", "JPEG", "PDF"] {
            send(b, "addItemWithTitle:", &[text(t) as usize]);
        }
        assert_eq!(string(send(b, "titleOfSelectedItem", &[])).as_deref(), Some("PNG"));
        SCRIPT.set(vec![key(108), key(28)].into());
        send(b, "performClick:", &[0]);
        assert_eq!(string(send(b, "titleOfSelectedItem", &[])).as_deref(), Some("JPEG"), "it begins on the one that was chosen");
        assert_eq!(send(b, "indexOfSelectedItem", &[]) as isize, 1);
        send(b, "addItemWithTitle:", &[text("PNG") as usize]);
        assert_eq!(send(b, "numberOfItems", &[]) as usize, 3, "there is one of each title");
        send(b, "selectItemAtIndex:", &[usize::MAX]);
        assert!(send(b, "selectedItem", &[]).is_null());
    }
}
