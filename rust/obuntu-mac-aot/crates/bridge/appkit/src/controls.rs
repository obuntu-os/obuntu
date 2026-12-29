//! What `NSButton` and `NSTextField` look like and do: push buttons, checkboxes and radio
//! buttons; labels and fields of one or more lines; their sizes; and keys that press buttons.

use crate::drawing::{colour, context, draw_image, draw_template, image_size};
use crate::state::{store, ViewState};
use crate::views::{mark_window_of_view_dirty, set_view_frame, view_bounds_rect};
use obuntu_abi_foundation::props::{self, Kind};
use obuntu_abi_foundation::support::*;
#[cfg(test)]
use obuntu_abi_objc::selector::intern_sel;
use obuntu_bridge_cg::typeset::{layout, Breaks, Layout, Paragraph, Rich, Style};
use obuntu_bridge_cg::{CGContext, CGPoint, CGRect, CGSize, CTFont, CTLine};

pub(crate) fn view(o: Id) -> Option<ViewState> {
    store().lock().unwrap().views.get(&(o as usize)).cloned()
}
fn change<R>(o: Id, f: impl FnOnce(&mut ViewState) -> R) -> Option<R> {
    let r = store().lock().unwrap().views.get_mut(&(o as usize)).map(f);
    mark_window_of_view_dirty(o as usize);
    r
}
fn number(o: Id, message: &str) -> usize {
    send(o, message, &[]) as usize
}
fn semantic(name: &str) -> [f32; 4] {
    colour(send(class("NSColor"), name, &[]))
}

// ---------------------------------------------------------------- Text

fn font(v: &ViewState) -> CTFont {
    CTFont::styled(&v.font_family, v.font_size, v.font_bold)
}
fn width(text: &str, font: &CTFont) -> f64 {
    CTLine::new(text, font.clone(), None).measure_width()
}
pub(crate) use obuntu_bridge_cg::typeset::system_line_height as line_height;
/// The lines `text` takes when none may be wider than `most`: broken at spaces, or inside a
/// word that is too long by itself.
pub(crate) fn wrap(text: &str, font: &CTFont, most: f64) -> Vec<String> {
    let mut lines = Vec::new();
    for paragraph in text.split(['\n', '\u{2028}', '\u{2029}']) {
        let mut line = String::new();
        for word in paragraph.split_inclusive(' ') {
            if !line.is_empty() && width(&format!("{line}{}", word.trim_end()), font) > most {
                lines.push(std::mem::take(&mut line).trim_end().to_owned());
            }
            line.push_str(word);
            while line.chars().count() > 1 && width(line.trim_end(), font) > most {
                let mut fits = line.char_indices().map(|c| c.0).skip(1).take_while(|&i| width(&line[..i], font) <= most).last().unwrap_or(0);
                if fits == 0 {
                    fits = line.chars().next().map_or(1, char::len_utf8);
                }
                let rest = line.split_off(fits);
                lines.push(std::mem::replace(&mut line, rest));
            }
        }
        lines.push(line.trim_end().to_owned());
    }
    lines
}
/// `text` cut to `most`, with an ellipsis where it was cut.
pub(crate) fn truncate(text: &str, font: &CTFont, most: f64) -> String {
    if width(text, font) <= most {
        return text.to_owned();
    }
    let ends: Vec<usize> = text.char_indices().map(|c| c.0).collect();
    let n = ends.partition_point(|&i| width(&format!("{}…", &text[..i]), font) <= most);
    format!("{}…", text[..ends[n.saturating_sub(1)]].trim_end())
}

// ---------------------------------------------------------------- NSTextField

/// How far text is from the edges of a field: a label's are outside what it is lined up by.
const PLAIN_INSET: f64 = 2.0;
const BEZEL_INSET: f64 = 6.0;
fn is_boxed(field: Id) -> bool {
    number(field, "isBezeled") & 0xff != 0 || number(field, "isBordered") & 0xff != 0
}
fn inset(field: Id) -> f64 {
    if is_boxed(field) { BEZEL_INSET } else { PLAIN_INSET }
}
/// `NSControlSize`: regular, small, mini, large, extra large.
fn by_size(control: Id, sizes: [f64; 5]) -> f64 {
    sizes[number(control, "controlSize").min(4)]
}
const HEIGHTS: [f64; 5] = [24.0, 20.0, 16.0, 28.0, 36.0];
/// Whether text goes on over more lines: it does unless a field is made to keep to one.
fn wraps(field: Id) -> bool {
    const BY_WORD: usize = 0;
    const BY_CHARACTER: usize = 1;
    number(field, "usesSingleLineMode") & 0xff == 0 && number(field, "maximumNumberOfLines") != 1 && matches!(number(field, "lineBreakMode"), BY_WORD | BY_CHARACTER)
}
/// A field's text as it is shown. Text with attributes has its own looks, and what they do
/// not say is the field's.
fn field_text(field: Id, v: &ViewState, ink: [f32; 4]) -> Rich {
    let one = !wraps(field);
    let breaks = match number(field, "lineBreakMode") {
        // One line that does not say how it is cut ends with an ellipsis.
        0 | 1 if one => Breaks::Tail,
        // A label's own room is as wide as its text, so clipping it shows only in a smaller one.
        n => crate::rich::breaks(n),
    };
    let usual = Paragraph { align: crate::rich::align(number(field, "alignment")), breaks, ..Paragraph::default() };
    let own = props::load(field, "attributed") as Id;
    if own.is_null() || v.text.is_empty() {
        let t = if one { v.text.replace('\n', " ") } else { v.text.clone() };
        return Rich::plain(t, Style::new(font(v), Some(ink)), usual);
    }
    let mut r = crate::rich::rich(own, &usual);
    for (_, s) in &mut r.runs {
        s.color = s.color.or(Some(ink));
    }
    r
}
fn field_layout(field: Id, r: &Rich, room: f64) -> Layout {
    layout(r, room, if wraps(field) { number(field, "maximumNumberOfLines") } else { 1 })
}
extern "C-unwind" fn tf_draw(this: Id, _: Sel, _dirty: CGRect) {
    let (Some(v), Some(c)) = (view(this), context()) else { return };
    let b = view_bounds_rect(this as usize);
    let (w, h) = (b.size.width, b.size.height);
    let (boxed, edge) = (is_boxed(this), inset(this));
    let round = is_a(this, "NSSearchField");
    if boxed {
        let radius = if round { h * 0.5 } else { 5.0 };
        let focused = is_focused(this);
        c.gstate.fill_color = if v.draws_background { v.bg_color } else { semantic("textBackgroundColor") };
        c.fill_rounded_rect(b, radius);
        outline(c, b, radius, if focused { semantic("controlAccentColor") } else { semantic("separatorColor") }, if focused { 2.0 } else { 1.0 });
    }
    let secure = is_a(this, "NSSecureTextField");
    let mut shown = v.clone();
    // A label on a chosen row is in the colour that goes with it.
    let mut color = if props::load(this, "onSelection") != 0 { semantic("alternateSelectedControlTextColor") } else if v.enabled { v.text_color } else { semantic("disabledControlTextColor") };
    if secure {
        shown.text = "•".repeat(v.text.chars().count());
    }
    if v.text.is_empty() {
        shown.text = string(send(this, "placeholderString", &[])).unwrap_or_default();
        color = semantic("placeholderTextColor");
    }
    let before = if round { draw_lens(c, h) } else { edge };
    if !crate::field_editor::of(this).is_null() {
        // What is being written is drawn by what it is written in.
        return;
    }
    let room = (w - before - edge).max(1.0);
    let r = field_text(this, &shown, color);
    let l = field_layout(this, &r, room);
    // One line sits in the middle; more begin at the top.
    let top = if l.lines.len() == 1 { (h - l.height) * 0.5 } else if boxed { 4.0 } else { 0.0 };
    l.draw(&r, c, before, top, true);
    let own = props::load(this, "attributed") as Id;
    if !own.is_null() {
        crate::rich::draw_attachments(own, &r, &l, before, top, true);
    }
}
fn is_focused(o: Id) -> bool {
    let w = send(o, "window", &[]);
    let r = if w.is_null() { NIL } else { send(w, "firstResponder", &[]) };
    !r.is_null() && (r == o || r == crate::field_editor::of(o)) && asks(w, "isKeyWindow", &[])
}
/// A line around the inside of a rounded box.
fn outline(c: &mut CGContext, r: CGRect, radius: f64, color: [f32; 4], w: f64) {
    let p = send(class("NSBezierPath"), "bezierPath", &[]);
    let inner = CGRect::new(r.origin.x + w * 0.5, r.origin.y + w * 0.5, r.size.width - w, r.size.height - w);
    crate::drawing::add_rounded(p, inner, radius - w * 0.5);
    c.gstate.stroke_color = color;
    crate::drawing::stroke(p, w);
}
/// A magnifying glass; the text begins after it.
fn draw_lens(c: &mut CGContext, h: f64) -> f64 {
    let (r, x) = (h * 0.18, h * 0.48);
    let ring = CGRect::new(x - r, h * 0.46 - r, 2.0 * r, 2.0 * r);
    let color = semantic("secondaryLabelColor");
    outline(c, ring, r, color, 1.2);
    let p = send(class("NSBezierPath"), "bezierPath", &[]);
    let at = |d: f64| CGPoint { x: x + d, y: h * 0.46 + d };
    crate::drawing::add_line(p, &[at(r * 0.7), at(r * 1.7)]);
    c.gstate.stroke_color = color;
    crate::drawing::stroke(p, 1.4);
    lens_room(h)
}
/// Whether what is written in a field stays on one line: it does in one that has no room
/// for a second.
pub(crate) fn is_one_line(field: Id) -> bool {
    !wraps(field) || view(field).is_some_and(|v| v.frame.size.height < 2.0 * line_height(v.font_size) + if is_boxed(field) { 8.0 } else { 0.0 })
}
/// Where in a field its text goes.
pub(crate) fn text_room(field: Id) -> CGRect {
    let b = view_bounds_rect(field as usize).size;
    let edge = inset(field);
    let before = if is_a(field, "NSSearchField") { lens_room(b.height) } else { edge };
    let w = (b.width - before - edge).max(1.0);
    let tall = line_height(view(field).map_or(13.0, |v| v.font_size));
    if is_one_line(field) { CGRect::new(before, (b.height - tall) * 0.5, w, tall) } else { CGRect::new(before, if is_boxed(field) { 4.0 } else { 0.0 }, w, (b.height - if is_boxed(field) { 8.0 } else { 0.0 }).max(tall)) }
}
fn lens_room(h: f64) -> f64 {
    h * 0.48 + h * 0.18 * 1.7 + 4.0
}
/// The size of a field's frame, with no line of text wider than `most`.
fn field_size(this: Id, most: f64) -> CGSize {
    let Some(v) = view(this) else { return CGSize::default() };
    let r = field_text(this, &v, [0.0; 4]);
    let l = field_layout(this, &r, most);
    let step = line_height(v.font_size);
    let around = if !is_boxed(this) { 0.0 } else if is_a(this, "NSSearchField") { by_size(this, HEIGHTS) - line_height(v.font_size) } else { 8.0 };
    CGSize { width: l.width.ceil() + 2.0 * inset(this), height: l.height.max(step) + around }
}
fn label(class: Id, s: Id, one_line: bool) -> Id {
    let f = send(send(class, "alloc", &[]), "init", &[]);
    for (key, on) in [("editable", 0), ("selectable", 0), ("bezeled", 0), ("bordered", 0)] {
        props::store(f, key, Kind::Int, on);
    }
    const BY_CLIPPING: u64 = 2;
    if one_line {
        props::store(f, "lineBreakMode", Kind::Int, BY_CLIPPING);
    } else {
        // It wraps rather than hold its window open.
        const LOW: f32 = 250.0;
        crate::autolayout::set_resisting(f, 0, LOW);
    }
    send(f, "setStringValue:", &[s as usize]);
    change(f, |v| v.draws_background = false);
    send(f, "sizeToFit", &[]);
    objc_autorelease(f)
}
extern "C-unwind" fn tf_label(class: Id, _: Sel, s: Id) -> Id {
    label(class, s, true)
}
extern "C-unwind" fn tf_wrapping_label(class: Id, _: Sel, s: Id) -> Id {
    label(class, s, false)
}
extern "C-unwind" fn tf_field(class: Id, _: Sel, s: Id) -> Id {
    let f = label(class, s, true);
    for key in ["editable", "selectable", "bezeled"] {
        props::store(f, key, Kind::Int, 1);
    }
    send(f, "sizeToFit", &[]);
    f
}
/// The text with its looks, or as an attributed string with the control's own.
extern "C-unwind" fn c_attributed(this: Id, _: Sel) -> Id {
    let own = props::load(this, "attributed") as Id;
    if !own.is_null() {
        return own;
    }
    let Some(v) = view(this) else { return NIL };
    let d = send(class("NSMutableDictionary"), "dictionary", &[]);
    let f = crate::views::font_object(this, &v);
    send(d, "setObject:forKey:", &[f as usize, text("NSFont") as usize]);
    let ink = if is_a(this, "NSButton") { semantic("controlTextColor") } else { v.text_color };
    send(d, "setObject:forKey:", &[objc_autorelease(crate::color::make_color(ink[0], ink[1], ink[2], ink[3])) as usize, text("NSColor") as usize]);
    objc_autorelease(send(send(class("NSAttributedString"), "alloc", &[]), "initWithString:attributes:", &[text(&v.text) as usize, d as usize]))
}
extern "C-unwind" fn c_font(this: Id, _: Sel) -> Id {
    view(this).map_or(NIL, |v| crate::views::font_object(this, &v))
}
extern "C-unwind" fn c_set_attributed(this: Id, _: Sel, s: Id) {
    let plain = if s.is_null() { text("") } else { send(s, "string", &[]) };
    // This forgets the attributes there were.
    send(this, if is_a(this, "NSButton") { "setTitle:" } else { "setStringValue:" }, &[plain as usize]);
    if !s.is_null() {
        props::store(this, "attributed", Kind::Copy, s as u64);
    }
    crate::autolayout::may_have_changed();
    mark_window_of_view_dirty(this as usize);
}
extern "C-unwind" fn tf_draws_background(this: Id, _: Sel) -> bool {
    view(this).is_some_and(|v| v.draws_background)
}
extern "C-unwind" fn tf_set_draws_background(this: Id, _: Sel, on: bool) {
    change(this, |v| v.draws_background = on);
}

// ---------------------------------------------------------------- NSButton

/// `NSButtonType`.
const PUSH_ON_PUSH_OFF: usize = 1;
const TOGGLE: usize = 2;
const CHECKBOX: usize = 3;
const RADIO: usize = 4;
const ON_OFF: usize = 6;
/// How large the mark of a checkbox is; there is a point around it.
fn mark_size(this: Id) -> f64 {
    by_size(this, [14.0, 12.0, 10.0, 16.0, 18.0])
}
const GAP: f64 = 6.0;

struct Look {
    this: Id,
    v: ViewState,
    kind: usize,
    title: String,
    image: Id,
    bordered: bool,
}
fn look(this: Id) -> Option<Look> {
    let v = view(this)?;
    let (kind, position) = (v.button_type, number(this, "imagePosition"));
    const ONLY_IMAGE: usize = 1;
    let on = v.control_state != 0;
    let own = send(this, "image", &[]);
    let other = if on { send(this, "alternateImage", &[]) } else { NIL };
    let title = if position == ONLY_IMAGE { String::new() } else { v.text.clone() };
    let bordered = number(this, "isBordered") & 0xff != 0;
    Some(Look { this, kind, title, image: if other.is_null() { own } else { other }, bordered, v })
}
impl Look {
    fn text(&self, ink: [f32; 4]) -> Rich {
        let usual = Paragraph { breaks: Breaks::Tail, ..Paragraph::default() };
        let own = props::load(self.this, "attributed") as Id;
        if own.is_null() || self.title.is_empty() {
            return Rich::plain(self.title.clone(), Style::new(font(&self.v), Some(ink)), usual);
        }
        let mut r = crate::rich::rich(own, &usual);
        r.runs.iter_mut().for_each(|(_, s)| s.color = s.color.or(Some(ink)));
        r
    }
    fn wide(&self) -> f64 {
        if self.title.is_empty() { 0.0 } else { layout(&self.text([0.0; 4]), f64::INFINITY, 1).width }
    }
    /// Draws the title in the room there is, with its middle at `mid`.
    fn put(&self, c: &mut CGContext, ink: [f32; 4], x: f64, mid: f64, room: f64) {
        let r = self.text(ink);
        let l = layout(&r, room, 1);
        l.draw(&r, c, x, mid - l.height * 0.5, true);
    }
}
fn is_mark(kind: usize) -> bool {
    matches!(kind, CHECKBOX | RADIO)
}
fn is_default(this: Id) -> bool {
    string(send(this, "keyEquivalent", &[])).as_deref() == Some("\r")
}
/// `hit` presses the button; it is told apart from the button being drawn pressed.
extern "C-unwind" fn b_draw(this: Id, _: Sel, _dirty: CGRect) {
    let (Some(l), Some(c)) = (look(this), context()) else { return };
    let b = view_bounds_rect(this as usize);
    let (w, h) = (b.size.width, b.size.height);
    let pressed = number(this, "isHighlighted") & 0xff != 0;
    let on = l.v.control_state != 0;
    let accent = semantic("controlAccentColor");
    let dim = |c: [f32; 4]| if l.v.enabled { c } else { [c[0], c[1], c[2], c[3] * 0.4] };
    let mut text_color = dim(semantic("controlTextColor"));
    if is_mark(l.kind) {
        let size = mark_size(this);
        let mark = CGRect::new(b.origin.x + 1.0, b.origin.y + (h - size) * 0.5, size, size);
        draw_mark(c, mark, l.kind, l.v.control_state, dim(accent), pressed);
        let x = size + 1.0 + GAP;
        l.put(c, text_color, x, h * 0.5, (w - x).max(1.0));
        return;
    }
    if l.bordered {
        let tint = send(this, "bezelColor", &[]);
        let stays_on = matches!(l.kind, PUSH_ON_PUSH_OFF | TOGGLE | ON_OFF) && on;
        let filled = !tint.is_null() || is_default(this) || stays_on;
        let mut fill = if !tint.is_null() { colour(tint) } else if filled { accent } else { semantic("controlColor") };
        if pressed {
            // A pressed button goes towards the text's colour.
            fill = [0, 1, 2].iter().fold(fill, |mut f, &i| {
                f[i] = f[i] * 0.8 + text_color[i] * 0.2;
                f
            });
            fill[3] = fill[3].max(0.3);
        }
        c.gstate.fill_color = dim(fill);
        let radius = 6f64.min(h * 0.5);
        c.fill_rounded_rect(b, radius);
        if !filled {
            outline(c, b, radius, dim(semantic("separatorColor")), 1.0);
        } else {
            text_color = dim([1.0; 4]);
        }
        if number(this, "hasDestructiveAction") & 0xff != 0 && !filled {
            text_color = dim(semantic("systemRedColor"));
        }
    }
    let size = image_size(l.image);
    let has_image = size.width > 0.0;
    let taken = l.wide();
    let gap = if has_image && !l.title.is_empty() { GAP } else { 0.0 };
    let scale = if has_image { (w / size.width).min(h / size.height).min(1.0) } else { 1.0 };
    let (iw, ih) = if has_image { (size.width * scale, size.height * scale) } else { (0.0, 0.0) };
    // `NSCellImagePosition`: right 3, below 4, above 5, over 6, after 8.
    let position = number(this, "imagePosition");
    let mid = (w * 0.5, h * 0.5);
    let step = line_height(l.v.font_size);
    let (image_at, text_x, text_mid) = match position {
        3 | 8 => {
            let x = mid.0 - (iw + gap + taken) * 0.5;
            ((x + taken + gap, mid.1 - ih * 0.5), x, mid.1)
        }
        4 | 5 => {
            let top = mid.1 - (ih + step) * 0.5;
            let (image_y, text_y) = if position == 5 { (top, top + ih + step * 0.5) } else { (top + step, top + step * 0.5) };
            ((mid.0 - iw * 0.5, image_y), mid.0 - taken * 0.5, text_y)
        }
        6 => ((mid.0 - iw * 0.5, mid.1 - ih * 0.5), mid.0 - taken * 0.5, mid.1),
        _ => {
            let x = mid.0 - (iw + gap + taken) * 0.5;
            ((x, mid.1 - ih * 0.5), x + iw + gap, mid.1)
        }
    };
    if has_image {
        let to = CGRect::new(image_at.0, image_at.1, iw, ih);
        if crate::image::image_is_template(l.image as usize) {
            let tint = send(this, "contentTintColor", &[]);
            draw_template(l.image, to, if tint.is_null() { text_color } else { colour(tint) });
        } else {
            draw_image(l.image, to, CGRect::default(), 2, if l.v.enabled { 1.0 } else { 0.4 }, true);
        }
    }
    if !l.title.is_empty() {
        let room = (w - iw - gap - 4.0).max(1.0);
        let x = if taken <= room { text_x } else { text_x.max(iw + gap + 2.0) };
        l.put(c, text_color, x, text_mid, room);
    }
}
fn draw_mark(c: &mut CGContext, r: CGRect, kind: usize, state: isize, accent: [f32; 4], pressed: bool) {
    let size = r.size.width;
    let radius = if kind == RADIO { size * 0.5 } else { 3.5 };
    let mut fill = if state != 0 { accent } else { semantic("controlColor") };
    if pressed {
        fill[3] = (fill[3] + 0.3).min(1.0);
    }
    c.gstate.fill_color = fill;
    c.fill_rounded_rect(r, radius);
    if state == 0 {
        return outline(c, r, radius, semantic("tertiaryLabelColor"), 1.0);
    }
    let at = |x: f64, y: f64| CGPoint { x: r.origin.x + x * size, y: r.origin.y + y * size };
    c.gstate.fill_color = [1.0; 4];
    if kind == RADIO {
        let p = at(0.33, 0.33);
        return c.fill_rounded_rect(CGRect::new(p.x, p.y, size * 0.34, size * 0.34), size * 0.17);
    }
    let p = send(class("NSBezierPath"), "bezierPath", &[]);
    let points = if state < 0 { vec![at(0.25, 0.5), at(0.75, 0.5)] } else { vec![at(0.24, 0.53), at(0.43, 0.72), at(0.77, 0.29)] };
    crate::drawing::add_line(p, &points);
    c.gstate.stroke_color = [1.0; 4];
    crate::drawing::stroke(p, 1.8);
}
fn button_size(this: Id) -> CGSize {
    const DISCLOSURE: usize = 5;
    const SQUARE: usize = 6;
    const HELP: usize = 9;
    let Some(l) = look(this) else { return CGSize::default() };
    let (text, step) = (l.wide().ceil(), line_height(l.v.font_size));
    if is_mark(l.kind) {
        let mark = mark_size(this) + 2.0;
        return CGSize { width: if text > 0.0 { mark + GAP + text + 2.0 } else { mark }, height: if text > 0.0 { step.max(mark) } else { mark } };
    }
    let image = image_size(l.image);
    let gap = if image.width > 0.0 && text > 0.0 { GAP } else { 0.0 };
    let stacked = matches!(number(this, "imagePosition"), 4 | 5);
    let (w, h) = if stacked { (text.max(image.width), step + image.height) } else { (text + gap + image.width, step.max(image.height)) };
    let full = by_size(this, HEIGHTS);
    match l.v.bezel_style {
        _ if !l.bordered && text > 0.0 => CGSize { width: w + 4.0, height: h },
        _ if !l.bordered => image,
        DISCLOSURE => CGSize { width: 16.0, height: 16.0 },
        HELP => CGSize { width: full, height: full },
        SQUARE => CGSize { width: w + 8.0, height: (h + 4.0).max(full - 3.0) },
        _ if stacked => CGSize { width: w + 26.0, height: (h + 8.0).max(full) },
        _ => CGSize { width: w + if text > 0.0 { 26.0 } else { 13.0 }, height: full },
    }
}

/// The state after a click, for buttons that have one.
fn next_state(this: Id, v: &ViewState) -> isize {
    match v.button_type {
        RADIO => 1,
        CHECKBOX | TOGGLE | PUSH_ON_PUSH_OFF | ON_OFF => match (v.control_state, number(this, "allowsMixedState") & 0xff != 0) {
            // Off, on, mixed, and round again.
            (1, true) => -1,
            (0, _) => 1,
            (-1, _) => if v.control_state == -1 && number(this, "allowsMixedState") & 0xff != 0 { 0 } else { 1 },
            _ => 0,
        },
        _ => v.control_state,
    }
}
extern "C-unwind" fn b_click(this: Id, _: Sel, _sender: Id) {
    let Some(v) = view(this).filter(|v| v.enabled) else { return };
    let next = next_state(this, &v);
    if next != v.control_state {
        send(this, "setState:", &[next as usize]);
    }
    crate::bindings::act(this, v.action_sel, v.target);
}
extern "C-unwind" fn b_set_next_state(this: Id, _: Sel) {
    if let Some(v) = view(this) {
        send(this, "setState:", &[next_state(this, &v) as usize]);
    }
}
extern "C-unwind" fn b_set_state(this: Id, _: Sel, state: isize) {
    let state = if state == -1 && number(this, "allowsMixedState") & 0xff == 0 { 1 } else { state.clamp(-1, 1) };
    let Some((kind, action, superview)) = change(this, |v| {
        v.control_state = state;
        (v.button_type, v.action_sel, v.superview)
    }) else {
        return;
    };
    // Turning a radio button on turns off the others beside it that do the same.
    if kind == RADIO && state == 1 {
        let beside = view(superview as Id).map(|v| v.subviews).unwrap_or_default();
        for b in beside.into_iter().filter(|&b| b != this as usize) {
            if view(b as Id).is_some_and(|v| v.button_type == RADIO && v.action_sel == action && v.control_state != 0) {
                change(b as Id, |v| v.control_state = 0);
            }
        }
    }
}
extern "C-unwind" fn b_state(this: Id, _: Sel) -> isize {
    view(this).map_or(0, |v| v.control_state)
}
extern "C-unwind" fn b_key(this: Id, _: Sel, event: Id) -> bool {
    const SHIFT: usize = 1 << 17;
    const OTHERS: usize = 1 << 18 | 1 << 19 | 1 << 20;
    let key = string(send(this, "keyEquivalent", &[])).unwrap_or_default();
    let shown = !asks(this, "isHiddenOrHasHiddenAncestor", &[]) && view(this).is_some_and(|v| v.enabled);
    if key.is_empty() || !shown {
        return false;
    }
    let typed = string(send(event, "charactersIgnoringModifiers", &[])).unwrap_or_default();
    // The keypad's Enter is Return too.
    let typed = if typed == "\u{3}" { "\r".to_owned() } else { typed };
    let (held, wanted) = (number(event, "modifierFlags"), number(this, "keyEquivalentModifierMask"));
    if typed.to_lowercase() != key.to_lowercase() || held & OTHERS != wanted & OTHERS || wanted & SHIFT != 0 && held & SHIFT == 0 {
        return false;
    }
    send(this, "performClick:", &[0]);
    true
}
fn new_button(class: Id, title: Id, image: Id, target: Id, action: Sel, kind: usize) -> Id {
    let b = send(send(class, "alloc", &[]), "init", &[]);
    send(b, "setButtonType:", &[kind]);
    if !title.is_null() {
        send(b, "setTitle:", &[title as usize]);
    }
    if !image.is_null() {
        send(b, "setImage:", &[image as usize]);
        const ONLY: usize = 1;
        const BEFORE: usize = 7;
        send(b, "setImagePosition:", &[if title.is_null() { ONLY } else { BEFORE }]);
    }
    send(b, "setTarget:", &[target as usize]);
    send(b, "setAction:", &[action as usize]);
    send(b, "sizeToFit", &[]);
    objc_autorelease(b)
}
const PUSH_IN: usize = 7;
extern "C-unwind" fn b_make(class: Id, _: Sel, title: Id, target: Id, action: Sel) -> Id {
    new_button(class, title, NIL, target, action, PUSH_IN)
}
extern "C-unwind" fn b_make_image(class: Id, _: Sel, image: Id, target: Id, action: Sel) -> Id {
    new_button(class, NIL, image, target, action, PUSH_IN)
}
extern "C-unwind" fn b_make_both(class: Id, _: Sel, title: Id, image: Id, target: Id, action: Sel) -> Id {
    new_button(class, title, image, target, action, PUSH_IN)
}
extern "C-unwind" fn b_make_checkbox(class: Id, _: Sel, title: Id, target: Id, action: Sel) -> Id {
    new_button(class, title, NIL, target, action, CHECKBOX)
}
extern "C-unwind" fn b_make_radio(class: Id, _: Sel, title: Id, target: Id, action: Sel) -> Id {
    new_button(class, title, NIL, target, action, RADIO)
}

// ---------------------------------------------------------------- NSControl

/// How far the first line's foot is from the top, and the last's from the bottom.
pub(crate) fn baselines(o: Id) -> (f64, f64) {
    let Some(v) = view(o).filter(|_| is_a(o, "NSControl")) else { return (0.0, 0.0) };
    let (step, h) = (line_height(v.font_size), v.frame.size.height);
    let drop = v.font_size * 0.35;
    if h > step * 1.9 && is_a(o, "NSTextField") {
        let around = if is_boxed(o) { 4.0 } else { 0.0 };
        return (around + step * 0.5 + drop, around + step * 0.5 - drop);
    }
    // Before it is laid out a control has its own height, not the one it was made with.
    let h = own_size(o, f64::MAX).height;
    (h * 0.5 + drop, h * 0.5 - drop)
}
/// What a view's frame has outside of the edges that it is lined up by: top, left, bottom
/// and right.
pub(crate) fn outside(o: Id) -> [f64; 4] {
    if is_a(o, "NSTextField") && !is_boxed(o) {
        return [0.0, PLAIN_INSET, 0.0, PLAIN_INSET];
    }
    if is_a(o, "NSBox") { crate::indicators::box_outside(o) } else { [0.0; 4] }
}
/// How tall a text that wraps is at a width, unless it was told how wide to think it is.
pub(crate) fn height_for_width(o: Id, w: f64) -> Option<f64> {
    if w < 2.0 * PLAIN_INSET || !is_a(o, "NSTextField") || f64::from_bits(props::load(o, "preferredMaxLayoutWidth")) > 0.0 || !wraps(o) {
        return None;
    }
    let [_, l, _, r] = outside(o);
    Some(field_size(o, w + l + r - 2.0 * inset(o)).height)
}

/// The size of the frame a control would like.
fn own_size(this: Id, most: f64) -> CGSize {
    if is_a(this, "NSButton") { button_size(this) } else { field_size(this, most) }
}
/// The size it is lined up by. A field to type in is as wide as there is room for.
extern "C-unwind" fn c_intrinsic(this: Id, _: Sel) -> CGSize {
    let most = f64::from_bits(props::load(this, "preferredMaxLayoutWidth"));
    let size = own_size(this, if most > 0.0 { most } else { f64::MAX });
    let [t, l, b, r] = outside(this);
    let typed = is_a(this, "NSTextField") && is_boxed(this) && number(this, "isEditable") & 0xff != 0;
    CGSize { width: if typed { -1.0 } else { size.width - l - r }, height: size.height - t - b }
}
extern "C-unwind" fn c_fits(this: Id, _: Sel, within: CGSize) -> CGSize {
    own_size(this, if within.width > 0.0 { (within.width - 2.0 * inset(this)).max(1.0) } else { f64::MAX })
}
/// The size `sizeToFit` gives: what the control's class says, which may be the app's.
extern "C-unwind" fn c_size_to_fit(this: Id, _: Sel) {
    let Some(v) = view(this) else { return };
    let (w, h) = crate::autolayout::size_of(this);
    let [t, l, b, r] = outside(this);
    let size = CGSize { width: if w < 0.0 { own_size(this, f64::MAX).width } else { w + l + r }, height: if h < 0.0 { v.frame.size.height } else { h + t + b } };
    set_view_frame(this, CGRect { origin: v.frame.origin, size });
}
extern "C-unwind" fn c_send_action(this: Id, _: Sel, action: Sel, to: Id) -> bool {
    let app = crate::app::shared_application();
    asks(app, "sendAction:to:from:", &[action as usize, to as usize, this as usize])
}
fn value(this: Id) -> f64 {
    let t = string(send(this, "stringValue", &[])).unwrap_or_default();
    let t = t.trim_start();
    let end = t.char_indices().take_while(|&(i, c)| c.is_ascii_digit() || matches!(c, '.' | 'e' | 'E') || matches!(c, '-' | '+') && (i == 0 || t[..i].ends_with(['e', 'E']))).last().map_or(0, |c| c.0 + 1);
    (0..=end).rev().find_map(|e| t[..e].parse().ok()).unwrap_or(0.0)
}
extern "C-unwind" fn c_double(this: Id, _: Sel) -> f64 {
    value(this)
}
extern "C-unwind" fn c_float(this: Id, _: Sel) -> f32 {
    value(this) as f32
}
extern "C-unwind" fn c_integer(this: Id, _: Sel) -> isize {
    value(this) as isize
}
extern "C-unwind" fn c_set_double(this: Id, _: Sel, v: f64) {
    send(this, "setStringValue:", &[text(&v.to_string()) as usize]);
}
extern "C-unwind" fn c_set_float(this: Id, _: Sel, v: f32) {
    send(this, "setStringValue:", &[text(&v.to_string()) as usize]);
}
extern "C-unwind" fn c_set_integer(this: Id, _: Sel, v: isize) {
    send(this, "setStringValue:", &[text(&v.to_string()) as usize]);
}
extern "C-unwind" fn c_set_int(this: Id, s: Sel, v: i32) {
    c_set_integer(this, s, v as isize);
}
extern "C-unwind" fn is_flipped(_: Id, _: Sel) -> bool {
    true
}
/// A button's value is its state.
extern "C-unwind" fn b_value(this: Id, s: Sel) -> isize {
    b_state(this, s)
}
extern "C-unwind" fn b_set_value(this: Id, _: Sel, v: isize) {
    send(this, "setState:", &[v as usize]);
}

pub fn register() {
    use obuntu_abi_foundation::payload::override_method;
    let replace = |c: Id, list: &[(&str, P)]| list.iter().for_each(|&(s, f)| override_method(c as *mut _, s, f));
    let control = class("NSControl");
    for key in ["tag", "alignment", "lineBreakMode", "controlSize", "baseWritingDirection"] {
        props::property(control as *mut _, key, Kind::Int, None, 0);
    }
    props::bool_is_properties(control as *mut _, &[("continuous", false)]);
    for key in ["usesSingleLineMode", "ignoresMultiClick", "refusesFirstResponder"] {
        props::property(control as *mut _, key, Kind::Int, None, 0);
    }
    props::property(control as *mut _, "formatter", Kind::Strong, None, 0);
    replace(control, &[
        ("font", c_font as P),
        ("attributedStringValue", c_attributed as P),
        ("setAttributedStringValue:", c_set_attributed as P),
        ("intrinsicContentSize", c_intrinsic as P),
        ("sizeThatFits:", c_fits as P),
        ("sizeToFit", c_size_to_fit as P),
        ("sendAction:to:", c_send_action as P),
        ("isFlipped", is_flipped as P),
        ("doubleValue", c_double as P),
        ("floatValue", c_float as P),
        ("integerValue", c_integer as P),
        ("intValue", c_integer as P),
        ("setDoubleValue:", c_set_double as P),
        ("setFloatValue:", c_set_float as P),
        ("setIntegerValue:", c_set_integer as P),
        ("setIntValue:", c_set_int as P),
    ]);
    let field = class("NSTextField");
    obuntu_abi_foundation::payload::subclass("NSSecureTextField", "NSTextField");
    let search = obuntu_abi_foundation::payload::subclass("NSSearchField", "NSTextField");
    for (key, kind, usual) in [("sendsWholeSearchString", Kind::Int, 0), ("sendsSearchStringImmediately", Kind::Int, 0), ("maximumRecents", Kind::Int, 10), ("recentSearches", Kind::Copy, 0), ("recentsAutosaveName", Kind::Copy, 0), ("searchMenuTemplate", Kind::Strong, 0)] {
        props::property(search as *mut _, key, kind, None, usual);
    }
    props::bool_is_properties(search as *mut _, &[("bezeled", true)]);
    props::property(field as *mut _, "maximumNumberOfLines", Kind::Int, None, 0);
    props::property(field as *mut _, "preferredMaxLayoutWidth", Kind::Real, None, 0);
    props::property(field as *mut _, "bezelStyle", Kind::Int, None, 0);
    props::property(field as *mut _, "allowsDefaultTighteningForTruncation", Kind::Int, None, 0);
    props::property(field as *mut _, "placeholderString", Kind::Copy, None, 0);
    props::property(field as *mut _, "delegate", Kind::Assign, None, 0);
    props::bool_is_properties(field as *mut _, &[("bezeled", false), ("bordered", false)]);
    for (s, f) in [("labelWithString:", tf_label as P), ("wrappingLabelWithString:", tf_wrapping_label as P), ("textFieldWithString:", tf_field as P)] {
        obuntu_abi_foundation::payload::override_class_method(field as *mut _, s, f);
    }
    replace(field, &[("drawRect:", tf_draw as P), ("drawsBackground", tf_draws_background as P), ("setDrawsBackground:", tf_set_draws_background as P)]);

    let button = class("NSButton");
    props::property(button as *mut _, "keyEquivalent", Kind::Copy, None, 0);
    for key in ["keyEquivalentModifierMask", "allowsMixedState", "showsBorderOnlyWhileMouseInside", "hasDestructiveAction"] {
        props::property(button as *mut _, key, Kind::Int, None, 0);
    }
    for key in ["bezelColor", "contentTintColor", "sound"] {
        props::property(button as *mut _, key, Kind::Strong, None, 0);
    }
    props::property(button as *mut _, "alternateTitle", Kind::Copy, None, 0);
    props::bool_is_properties(button as *mut _, &[("bordered", true), ("transparent", false), ("springLoaded", false)]);
    for (s, f) in [
        ("buttonWithTitle:target:action:", b_make as P),
        ("buttonWithImage:target:action:", b_make_image as P),
        ("buttonWithTitle:image:target:action:", b_make_both as P),
        ("checkboxWithTitle:target:action:", b_make_checkbox as P),
        ("radioButtonWithTitle:target:action:", b_make_radio as P),
    ] {
        obuntu_abi_foundation::payload::override_class_method(button as *mut _, s, f);
    }
    replace(button, &[
        ("attributedTitle", c_attributed as P),
        ("setAttributedTitle:", c_set_attributed as P),
        ("drawRect:", b_draw as P),
        ("performClick:", b_click as P),
        ("setNextState", b_set_next_state as P),
        ("setState:", b_set_state as P),
        ("state", b_state as P),
        ("performKeyEquivalent:", b_key as P),
        ("integerValue", b_value as P),
        ("intValue", b_value as P),
        ("setIntegerValue:", b_set_value as P),
        ("setIntValue:", b_set_value as P),
    ]);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn button(kind: usize, action: &str) -> Id {
        let b = new_button(class("NSButton"), text("One"), NIL, NIL, intern_sel(action), kind);
        objc_retain(b)
    }

    #[test]
    fn checkboxes_and_radio_buttons_keep_a_state() {
        crate::init_appkit_classes();
        let c = button(CHECKBOX, "nothing:");
        let click = |b: Id| send(b, "performClick:", &[0]);
        let state = |b: Id| send(b, "state", &[]) as isize;
        click(c);
        assert_eq!(state(c), 1);
        click(c);
        assert_eq!(state(c), 0);
        send(c, "setAllowsMixedState:", &[1]);
        let seen: Vec<isize> = (0..4).map(|_| { click(c); state(c) }).collect();
        assert_eq!(seen, [1, -1, 0, 1]);

        let around = crate::views::make_view_with_frame(CGRect::new(0.0, 0.0, 100.0, 100.0));
        let (a, b, other) = (button(RADIO, "pick:"), button(RADIO, "pick:"), button(RADIO, "pickOther:"));
        [a, b, other].iter().for_each(|&r| crate::views::view_add_subview(around, r));
        for r in [other, a, b] {
            click(r);
        }
        assert_eq!((state(a), state(b), state(other)), (0, 1, 1));
    }

    #[test]
    fn text_wraps_and_is_cut_to_fit() {
        crate::init_appkit_classes();
        let f = CTFont::styled("SF Pro", 13.0, false);
        let lines = wrap("Several words that need more than one line\nand a second paragraph", &f, 120.0);
        assert!(lines.len() >= 4 && lines.iter().all(|l| width(l, &f) <= 120.0));
        assert_eq!(lines.join(" ").replace("  ", " "), "Several words that need more than one line and a second paragraph");
        assert!(wrap("Pneumonoultramicroscopic", &f, 40.0).len() > 2);
        let cut = truncate("A title much too long", &f, 60.0);
        assert!(cut.ends_with('…') && width(&cut, &f) <= 60.0);
        let l = send(class("NSTextField"), "wrappingLabelWithString:", &[text("Several words that need more than one line") as usize]);
        let tall = c_fits(l, std::ptr::null(), CGSize { width: 100.0, height: 0.0 });
        assert!(tall.height >= 3.0 * line_height(13.0) && tall.width <= 100.0, "{tall:?}");
    }
}
