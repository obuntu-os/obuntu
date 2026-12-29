//! Styled text: what the attributes of an attributed string look like, paragraph styles and
//! attachments, and the messages that draw and measure strings.

use crate::drawing::{colour, context};
use crate::state::store;
use obuntu_abi_foundation::attributed::NSRange;
use obuntu_abi_foundation::props::{self, Kind};
use obuntu_abi_foundation::support::*;
use obuntu_bridge_cg::typeset::{layout, Align, Breaks, Layout, Paragraph, Rich, Style};
use obuntu_bridge_cg::{CGPoint, CGRect, CGSize, CTFont};

fn real(o: Id, key: &'static str) -> f64 {
    f64::from_bits(props::load(o, key))
}
fn number(o: Id, message: &str) -> usize {
    send(o, message, &[]) as usize
}

// ---------------------------------------------------------------- Paragraph styles

const NATURAL: u64 = 4;
const REALS: [&str; 11] = ["lineSpacing", "paragraphSpacing", "paragraphSpacingBefore", "firstLineHeadIndent", "headIndent", "tailIndent", "minimumLineHeight", "maximumLineHeight", "lineHeightMultiple", "defaultTabInterval", "tighteningFactorForTruncation"];
const WHOLES: [(&str, u64); 6] = [("alignment", NATURAL), ("lineBreakMode", 0), ("baseWritingDirection", u64::MAX), ("lineBreakStrategy", 0), ("allowsDefaultTighteningForTruncation", 0), ("usesDefaultHyphenation", 0)];
fn copy_style(from: Id, class_name: &str) -> Id {
    let new = send(send(class(class_name), "alloc", &[]), "init", &[]);
    for k in REALS {
        props::store(new, k, Kind::Real, props::load(from, k));
    }
    for (k, usual) in WHOLES {
        props::store(new, k, Kind::Int, props::load_or(from, k, usual));
    }
    props::store(new, "tabStops", Kind::Copy, props::load(from, "tabStops"));
    new
}
extern "C-unwind" fn ps_copy(this: Id, _: Sel, _: Id) -> Id {
    copy_style(this, "NSParagraphStyle")
}
extern "C-unwind" fn ps_mutable_copy(this: Id, _: Sel, _: Id) -> Id {
    copy_style(this, "NSMutableParagraphStyle")
}
extern "C-unwind" fn ps_become(this: Id, _: Sel, other: Id) {
    let c = objc_autorelease(copy_style(other, "NSParagraphStyle"));
    REALS.iter().for_each(|k| props::store(this, k, Kind::Real, props::load(c, k)));
    WHOLES.iter().for_each(|(k, _)| props::store(this, k, Kind::Int, props::load(c, k)));
    props::store(this, "tabStops", Kind::Copy, props::load(c, "tabStops"));
}
extern "C-unwind" fn ps_default(_: Id, _: Sel) -> Id {
    static SHARED: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    *SHARED.get_or_init(|| send(send(class("NSParagraphStyle"), "alloc", &[]), "init", &[]) as usize) as Id
}
extern "C-unwind" fn ps_equal(this: Id, _: Sel, other: Id) -> bool {
    this == other
        || is_a(other, "NSParagraphStyle")
            && REALS.iter().all(|k| real(this, k) == real(other, k))
            && WHOLES.iter().all(|&(k, usual)| props::load_or(this, k, usual) == props::load_or(other, k, usual))
}
extern "C-unwind" fn ps_hash(this: Id, _: Sel) -> usize {
    REALS.iter().fold(0usize, |h, k| h.rotate_left(5) ^ props::load(this, k) as usize)
}
extern "C-unwind" fn ps_add_tab(this: Id, _: Sel, tab: Id) {
    let old = props::load(this, "tabStops") as Id;
    let mut all = list(old);
    all.push(tab);
    all.sort_by(|a, b| real(*a, "location").total_cmp(&real(*b, "location")));
    props::store(this, "tabStops", Kind::Copy, array(all) as u64);
}
extern "C-unwind" fn tab_init(this: Id, _: Sel, align: usize, at: f64, options: Id) -> Id {
    props::store(this, "alignment", Kind::Int, align as u64);
    props::store(this, "location", Kind::Real, at.to_bits());
    props::store(this, "options", Kind::Copy, options as u64);
    this
}
pub(crate) fn align(raw: usize) -> Align {
    // Right and centre change places between processors, as in Apple's headers.
    let arm = obuntu_abi_darwin::os_identity::guest_is_arm64();
    match raw {
        0 => Align::Left,
        1 if arm => Align::Center,
        2 if arm => Align::Right,
        1 => Align::Right,
        2 => Align::Center,
        3 => Align::Justified,
        _ => Align::Natural,
    }
}
pub(crate) fn breaks(raw: usize) -> Breaks {
    [Breaks::Words, Breaks::Characters, Breaks::Clip, Breaks::Head, Breaks::Tail, Breaks::Middle].get(raw).copied().unwrap_or_default()
}
fn paragraph(o: Id) -> Paragraph {
    if o.is_null() {
        return Paragraph::default();
    }
    let whole = |k: &'static str, usual: u64| props::load_or(o, k, usual) as usize;
    Paragraph {
        align: align(whole("alignment", NATURAL)),
        breaks: breaks(whole("lineBreakMode", 0)),
        line_spacing: real(o, "lineSpacing"),
        before: real(o, "paragraphSpacingBefore"),
        after: real(o, "paragraphSpacing"),
        first_indent: real(o, "firstLineHeadIndent"),
        indent: real(o, "headIndent"),
        tail_indent: real(o, "tailIndent"),
        least_height: real(o, "minimumLineHeight"),
        most_height: real(o, "maximumLineHeight"),
        height_multiple: real(o, "lineHeightMultiple"),
        tabs: list(props::load(o, "tabStops") as Id).into_iter().map(|t| real(t, "location")).collect(),
        tab_interval: real(o, "defaultTabInterval"),
    }
}

// ---------------------------------------------------------------- Attributes

pub(crate) fn font(o: Id) -> CTFont {
    // Core Text's own are not objects.
    if o as usize >= 0x1000 && !obuntu_abi_objc::runtime::is_objc_object(o) {
        return unsafe { &*(o as *const CTFont) }.clone();
    }
    let known = store().lock().unwrap().fonts.get(&(o as usize)).map(|f| (f.family.clone(), f.size, f.weight));
    const SEMIBOLD: f64 = 0.3;
    // Text without a font is in Helvetica at twelve points.
    known.map_or_else(|| CTFont::styled("Helvetica", 12.0, false), |(family, size, weight)| CTFont::styled(&family, size, weight >= SEMIBOLD))
}
fn ink(o: Id) -> Option<[f32; 4]> {
    if o.is_null() {
        return None;
    }
    if is_a(o, "NSColor") {
        return Some(colour(o));
    }
    // Core Text's are colours of Core Graphics.
    let made = send(class("NSColor"), "colorWithCGColor:", &[o as usize]);
    if made.is_null() { None } else { Some(colour(made)) }
}
fn style(attributes: Id) -> Style {
    let get = |k: &str| if attributes.is_null() { NIL } else { send(attributes, "objectForKey:", &[text(k) as usize]) };
    let amount = |k: &str| {
        asks_real(get(k), "doubleValue")
    };
    let link = !get("NSLink").is_null();
    let color = ink(get("NSColor")).or(link.then(|| colour(send(class("NSColor"), "linkColor", &[]))));
    // One line, a thick one, or two.
    let lines = |v: f64| match v as usize & 0xff {
        0 => 0,
        9 => 2,
        _ => 1,
    };
    let f = font(get("NSFont"));
    let raised = amount("NSSuperScript") * f.size_pt * 0.35;
    let mut s = Style::new(f, color);
    s.background = ink(get("NSBackgroundColor"));
    s.underline = lines(amount("NSUnderline")).max(link as u32);
    s.strike = lines(amount("NSStrikethrough"));
    s.line_color = ink(get("NSUnderlineColor")).or_else(|| ink(get("NSStrikethroughColor")));
    s.kern = amount("NSKern") + amount("CTTracking");
    s.rise = amount("NSBaselineOffset") + raised;
    let a = get("NSAttachment");
    if !a.is_null() {
        let r = place_of(a);
        s.object = Some((r.size.width, r.size.height, r.origin.y));
    }
    s
}
/// An attributed string as the layout engine takes it. `usual` is for paragraphs that say
/// nothing of their own.
pub(crate) fn rich(o: Id, usual: &Paragraph) -> Rich {
    let t = string(send(o, "string", &[])).unwrap_or_default();
    let mut out = Rich { text: t, ..Rich::default() };
    let total = number(o, "length");
    let (mut i, mut byte) = (0, 0);
    while i < total {
        let mut r = NSRange::default();
        let a = send(o, "attributesAtIndex:effectiveRange:", &[i, &mut r as *mut NSRange as usize]);
        let end = (r.location + r.length).clamp(i + 1, total);
        // The bytes of this many units more.
        let mut units = end - i;
        for c in out.text[byte..].chars() {
            if units == 0 {
                break;
            }
            units = units.saturating_sub(c.len_utf16());
            byte += c.len_utf8();
        }
        out.runs.push((byte, style(a)));
        let p = send(a, "objectForKey:", &[text("NSParagraphStyle") as usize]);
        out.paragraphs.push((byte, if p.is_null() { usual.clone() } else { paragraph(p) }));
        i = end;
    }
    if out.runs.is_empty() {
        out.runs.push((0, style(NIL)));
        out.paragraphs.push((0, usual.clone()));
    }
    if let Some(l) = out.runs.last_mut() {
        l.0 = out.text.len();
    }
    out
}
fn attributed(s: Id, attributes: Id) -> Id {
    objc_autorelease(send(send(class("NSAttributedString"), "alloc", &[]), "initWithString:attributes:", &[s as usize, attributes as usize]))
}

// ---------------------------------------------------------------- Attachments

/// Where an attachment's picture is, from the line it stands on.
fn place_of(a: Id) -> CGRect {
    let own = with::<Bounds, _>(props::companion::<Bounds>(a, "place"), |b| b.0);
    if own.size.width > 0.0 && own.size.height > 0.0 {
        return own;
    }
    let size = crate::drawing::image_size(picture(a));
    CGRect { origin: CGPoint { x: 0.0, y: 0.0 }, size }
}
#[derive(Default)]
struct Bounds(CGRect);
fn picture(a: Id) -> Id {
    let own = props::load(a, "image") as Id;
    let cell = props::load(a, "attachmentCell") as Id;
    if own.is_null() && !cell.is_null() && responds(cell, "image") { send(cell, "image", &[]) } else { own }
}
extern "C-unwind" fn at_bounds(this: Id, _: Sel) -> CGRect {
    with::<Bounds, _>(props::companion::<Bounds>(this, "place"), |b| b.0)
}
extern "C-unwind" fn at_set_bounds(this: Id, _: Sel, r: CGRect) {
    with::<Bounds, _>(props::companion::<Bounds>(this, "place"), |b| b.0 = r);
}
extern "C-unwind" fn at_init(this: Id, _: Sel, data: Id, kind: Id) -> Id {
    props::store(this, "contents", Kind::Copy, data as u64);
    props::store(this, "fileType", Kind::Copy, kind as u64);
    if !data.is_null() {
        let image = objc_autorelease(send(send(class("NSImage"), "alloc", &[]), "initWithData:", &[data as usize]));
        props::store(this, "image", Kind::Strong, image as u64);
    }
    this
}
extern "C-unwind" fn as_with_attachment(_: Id, _: Sel, a: Id) -> Id {
    let d = send(class("NSDictionary"), "dictionaryWithObject:forKey:", &[a as usize, text("NSAttachment") as usize]);
    attributed(text("\u{fffc}"), d)
}
/// Draws the pictures in laid out text, which stand where their characters are.
pub(crate) fn draw_attachments(o: Id, r: &Rich, l: &Layout, x: f64, y: f64, down: bool) {
    if !r.text.contains('\u{fffc}') {
        return;
    }
    for line in &l.lines {
        for c in line.clusters.iter().filter(|c| &r.text[c.range.clone()] == "\u{fffc}") {
            let a = send(o, "attribute:atIndex:effectiveRange:", &[text("NSAttachment") as usize, r.utf16(c.range.start), 0]);
            let image = if a.is_null() { NIL } else { picture(a) };
            if image.is_null() {
                continue;
            }
            let p = place_of(a);
            let foot = line.baseline() - r.runs[c.style].1.rise - p.origin.y;
            let top = if down { y + foot - p.size.height } else { y - foot };
            crate::drawing::draw_image(image, CGRect::new(x + line.left + c.x + p.origin.x, top, p.size.width, p.size.height), CGRect::default(), 2, 1.0, true);
        }
    }
}

// ---------------------------------------------------------------- Drawing and measuring

const USES_LINES: usize = 1;
const TRUNCATES: usize = 1 << 5;
fn is_down() -> bool {
    let g = send(class("NSGraphicsContext"), "currentContext", &[]);
    !g.is_null() && asks(g, "isFlipped", &[])
}
fn put(o: Id, at: CGPoint, width: f64, tall: f64, lines: usize) {
    let Some(c) = context() else { return };
    let r = rich(o, &Paragraph::default());
    let l = layout(&r, width, lines);
    let down = is_down();
    // In a box text begins at its top, wherever that is.
    let y = if down { at.y } else { at.y + if tall.is_finite() { tall } else { l.height } };
    c.save_gstate();
    c.gstate.fill_color = [0.0, 0.0, 0.0, 1.0];
    let shown = l.lines.iter().take_while(|x| x.top + x.ascent + x.descent <= tall + 0.5).count().max(1);
    l.draw_lines(&r, c, at.x, y, down, 0..shown.min(l.lines.len()));
    c.restore_gstate();
    draw_attachments(o, &r, &l, at.x, y, down);
}
fn size(o: Id, width: f64, lines: usize) -> CGSize {
    let l = layout(&rich(o, &Paragraph::default()), if width > 0.0 { width } else { f64::INFINITY }, lines);
    CGSize { width: l.width, height: l.height }
}
/// A box that text would take, given the room there is. One line unless asked for more.
fn bounds(o: Id, room: CGSize, options: usize) -> CGRect {
    let l = layout(&rich(o, &Paragraph::default()), if options & USES_LINES != 0 && room.width > 0.0 { room.width } else { f64::INFINITY }, if options & USES_LINES != 0 { 0 } else { 1 });
    let below = if options & USES_LINES != 0 { 0.0 } else { -l.lines.first().map_or(0.0, |x| x.descent) };
    let height = if room.height > 0.0 && options & USES_LINES != 0 { l.height.min(l.lines.iter().map(|x| x.top + x.ascent + x.descent).take_while(|&h| h <= room.height + 0.5).last().unwrap_or(l.height)) } else { l.height };
    CGRect::new(0.0, below, l.width, height)
}
fn put_in(o: Id, r: CGRect, options: usize) {
    if options & USES_LINES == 0 {
        // The rectangle's origin is where the line stands.
        let l = layout(&rich(o, &Paragraph::default()), f64::INFINITY, 1);
        let down = l.lines.first().map_or(0.0, |x| if is_down() { x.ascent } else { -x.ascent });
        return put(o, CGPoint { x: r.origin.x, y: r.origin.y - down - if is_down() { 0.0 } else { l.height } }, f64::INFINITY, f64::INFINITY, 1);
    }
    let lines = if options & TRUNCATES != 0 {
        let l = layout(&rich(o, &Paragraph::default()), r.size.width, 0);
        l.lines.iter().take_while(|x| x.top + x.ascent + x.descent <= r.size.height + 0.5).count().max(1)
    } else {
        0
    };
    put(o, r.origin, r.size.width, r.size.height, lines);
}

extern "C-unwind" fn as_size(this: Id, _: Sel) -> CGSize {
    size(this, 0.0, 0)
}
extern "C-unwind" fn as_draw_at(this: Id, _: Sel, p: CGPoint) {
    put(this, p, f64::INFINITY, f64::INFINITY, 0);
}
extern "C-unwind" fn as_draw_in(this: Id, _: Sel, r: CGRect) {
    put(this, r.origin, r.size.width, r.size.height, 0);
}
extern "C-unwind" fn as_draw_with(this: Id, _: Sel, r: CGRect, options: usize, _: Id) {
    put_in(this, r, options);
}
extern "C-unwind" fn as_bounds(this: Id, _: Sel, room: CGSize, options: usize, _: Id) -> CGRect {
    bounds(this, room, options)
}
extern "C-unwind" fn st_size(this: Id, _: Sel, a: Id) -> CGSize {
    size(attributed(this, a), 0.0, 0)
}
extern "C-unwind" fn st_draw_at(this: Id, s: Sel, p: CGPoint, a: Id) {
    as_draw_at(attributed(this, a), s, p);
}
extern "C-unwind" fn st_draw_in(this: Id, s: Sel, r: CGRect, a: Id) {
    as_draw_in(attributed(this, a), s, r);
}
extern "C-unwind" fn st_draw_with(this: Id, _: Sel, r: CGRect, options: usize, a: Id, _: Id) {
    put_in(attributed(this, a), r, options);
}
extern "C-unwind" fn st_bounds(this: Id, _: Sel, room: CGSize, options: usize, a: Id, _: Id) -> CGRect {
    bounds(attributed(this, a), room, options)
}

pub fn register() {
    // Text layers show what is attributed as labels do.
    let _ = obuntu_bridge_cg::ca_show::RICH.set(|o| rich(o, &Paragraph::default()));
    let _ = obuntu_bridge_cg::ca_show::FONT.set(font);
    use obuntu_abi_foundation::payload::{override_class_method, override_method, subclass};
    let replace = |c: Id, list: &[(&str, P)]| list.iter().for_each(|&(s, f)| override_method(c as *mut _, s, f));
    let p = subclass("NSParagraphStyle", "NSObject");
    for k in REALS {
        props::property(p as *mut _, k, Kind::Real, None, 0);
    }
    for (k, usual) in WHOLES {
        props::property(p as *mut _, k, Kind::Int, None, usual);
    }
    for k in ["tabStops", "textLists", "textBlocks"] {
        props::property(p as *mut _, k, Kind::Copy, None, 0);
    }
    props::property(p as *mut _, "hyphenationFactor", Kind::Int, None, 0);
    override_class_method(p as *mut _, "defaultParagraphStyle", ps_default as P);
    replace(p, &[("copyWithZone:", ps_copy as P), ("mutableCopyWithZone:", ps_mutable_copy as P), ("isEqual:", ps_equal as P), ("hash", ps_hash as P)]);
    let m = subclass("NSMutableParagraphStyle", "NSParagraphStyle");
    replace(m, &[("setParagraphStyle:", ps_become as P), ("addTabStop:", ps_add_tab as P)]);
    let t = subclass("NSTextTab", "NSObject");
    props::property(t as *mut _, "location", Kind::Real, None, 0);
    props::property(t as *mut _, "alignment", Kind::Int, None, 0);
    props::property(t as *mut _, "options", Kind::Copy, None, 0);
    replace(t, &[("initWithTextAlignment:location:options:", tab_init as P)]);

    let a = subclass("NSTextAttachment", "NSObject");
    for (k, kind) in [("image", Kind::Strong), ("attachmentCell", Kind::Strong), ("fileWrapper", Kind::Strong), ("contents", Kind::Copy), ("fileType", Kind::Copy)] {
        props::property(a as *mut _, k, kind, None, 0);
    }
    replace(a, &[("initWithData:ofType:", at_init as P), ("bounds", at_bounds as P), ("setBounds:", at_set_bounds as P)]);

    let s = class("NSAttributedString");
    override_class_method(s as *mut _, "attributedStringWithAttachment:", as_with_attachment as P);
    replace(s, &[
        ("size", as_size as P),
        ("drawAtPoint:", as_draw_at as P),
        ("drawInRect:", as_draw_in as P),
        ("drawWithRect:options:", as_draw_with as P),
        ("drawWithRect:options:context:", as_draw_with as P),
        ("boundingRectWithSize:options:", as_bounds as P),
        ("boundingRectWithSize:options:context:", as_bounds as P),
    ]);
    replace(class("NSString"), &[
        ("sizeWithAttributes:", st_size as P),
        ("drawAtPoint:withAttributes:", st_draw_at as P),
        ("drawInRect:withAttributes:", st_draw_in as P),
        ("drawWithRect:options:attributes:", st_draw_with as P),
        ("drawWithRect:options:attributes:context:", st_draw_with as P),
        ("boundingRectWithSize:options:attributes:", st_bounds as P),
        ("boundingRectWithSize:options:attributes:context:", st_bounds as P),
    ]);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strings_are_measured_and_drawn_with_their_attributes() {
        crate::init_appkit_classes();
        let f = class("NSFont");
        let sized = |n: f64| {
            let sel = obuntu_abi_objc::selector::intern_sel("systemFontOfSize:");
            let imp = obuntu_abi_objc::runtime::class_getMethodImplementation(obuntu_abi_objc::runtime::object_getClass(f), sel) as usize;
            obuntu_abi_darwin::guest_call::call_c_fp(imp, &[f as u64, sel as u64], &[n]) as Id
        };
        let with_font = |n: f64| send(class("NSDictionary"), "dictionaryWithObject:forKey:", &[sized(n) as usize, text("NSFont") as usize]);
        let small = size(attributed(text("Words"), with_font(13.0)), 0.0, 0);
        let large = size(attributed(text("Words"), with_font(26.0)), 0.0, 0);
        assert_eq!(small.height, 16.0);
        assert!((large.width / small.width - 2.0).abs() < 0.02);
        // Two sizes in one string: the line is as tall as the larger.
        let s = objc_autorelease(send(attributed(text("Words"), with_font(13.0)), "mutableCopy", &[]));
        send(s, "appendAttributedString:", &[attributed(text("Words"), with_font(26.0)) as usize]);
        let both = size(s, 0.0, 0);
        assert!((both.width - small.width - large.width).abs() < 1.0 && both.height == large.height);
        let wrapped = bounds(s, CGSize { width: large.width + 4.0, height: 0.0 }, USES_LINES);
        assert!(wrapped.size.height > both.height, "{wrapped:?}");
        let p = send(send(class("NSMutableParagraphStyle"), "alloc", &[]), "init", &[]);
        send(p, "setAlignment:", &[3]);
        props::store(p, "lineSpacing", Kind::Real, 5f64.to_bits());
        let copy = send(p, "copy", &[]);
        assert_eq!((paragraph(copy).align, paragraph(copy).line_spacing), (Align::Justified, 5.0));
    }

    #[test]
    fn a_picture_stands_in_the_text() {
        crate::init_appkit_classes();
        let a = send(send(class("NSTextAttachment"), "alloc", &[]), "init", &[]);
        at_set_bounds(a, std::ptr::null(), CGRect::new(0.0, -3.0, 40.0, 30.0));
        let s = send(class("NSAttributedString"), "attributedStringWithAttachment:", &[a as usize]);
        let z = size(s, 0.0, 0);
        assert_eq!((z.width, z.height), (40.0, 31.0), "its foot is 3 under the line, where letters go 4 down at most");
    }
}
