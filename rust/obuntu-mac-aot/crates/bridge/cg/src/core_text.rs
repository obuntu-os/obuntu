//! Core Text's lines, runs, typesetters and frames, laid out by `typeset`; paragraph styles,
//! run delegates, and `CFAttributedString`, which is Foundation's class.

use crate::context::CGContext;
use crate::ct_font::{ct_font_draw_glyphs, ct_font_get_ascent, ct_font_get_descent, ct_font_get_leading};
use crate::cg_path::CGPath;
use crate::text::CTFont;
use crate::typeset::{layout, Layout, Line, Paragraph, Rich, Style};
use crate::types::{CGPoint, CGRect, CGSize};
use obuntu_abi_darwin::cf_extra::{cf_dictionary_get_keys_and_values, CfRange};
use obuntu_abi_foundation::attributed::NSRange;
use obuntu_abi_foundation::props::{self, Kind};
use obuntu_abi_foundation::strings::nsstring_to_string;
use obuntu_abi_foundation::support::*;
use obuntu_abi_objc::runtime::is_objc_object;
use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::{Arc, Mutex, OnceLock};

type Ref = *const c_void;

// ---------------------------------------------------------------- Text and its attributes

/// An attributed string as it was when something was made of it.
struct Source {
    text: Held,
    rich: Rich,
    /// The attributes of each of its runs.
    attributes: Vec<Held>,
    /// Where it begins in the string the app gave.
    base: usize,
}
fn number(o: Id, m: &str) -> usize {
    send(o, m, &[]) as usize
}
fn get(attributes: Id, k: &str) -> Id {
    if attributes.is_null() { NIL } else { send(attributes, "objectForKey:", &[text(k) as usize]) }
}
/// The font an attribute holds: one of Core Text's, or an object for one.
fn font_of(o: Id) -> CTFont {
    const USUAL: f64 = 12.0;
    if (o as usize) < 0x1000 {
        return CTFont::new("Helvetica", USUAL);
    }
    if !is_objc_object(o) {
        return unsafe { &*(o as *const CTFont) }.clone();
    }
    crate::ca_show::FONT.get().map_or_else(|| CTFont::new("Helvetica", USUAL), |f| f(o))
}
fn source(whole: Id, base: usize, part: Option<NSRange>) -> Arc<Source> {
    let s = match part {
        Some(r) => part_of(whole, r),
        None => objc_autorelease(send(whole, "copy", &[])),
    };
    let mut attributes = Vec::new();
    let (mut i, n) = (0, if s.is_null() { 0 } else { number(s, "length") });
    let mut ends = Vec::new();
    while i < n {
        let mut r = NSRange::default();
        let a = send(s, "attributesAtIndex:effectiveRange:", &[i, &mut r as *mut NSRange as usize]);
        i = (r.location + r.length).clamp(i + 1, n);
        attributes.push(Held::new(a));
        ends.push(i);
    }
    let mut rich = match crate::ca_show::RICH.get() {
        Some(f) if !s.is_null() => f(s),
        // A process without AppKit still has fonts and colours.
        _ => {
            let mut r = Rich { text: string(send(s, "string", &[])).unwrap_or_default(), ..Rich::default() };
            for (a, &e) in attributes.iter().zip(&ends) {
                let style = Style::new(font_of(get(a.get(), "NSFont")), crate::ca_show::color_of(get(a.get(), "NSColor") as usize));
                r.runs.push((r.byte(e), style));
            }
            r.paragraphs.push((r.text.len(), Paragraph::default()));
            r
        }
    };
    if rich.runs.is_empty() {
        rich.runs.push((0, Style::new(font_of(NIL), None)));
    }
    const BLACK: [f32; 4] = [0.0, 0.0, 0.0, 1.0];
    for (a, (_, style)) in attributes.iter().zip(&mut rich.runs) {
        // Without a colour text is black, unless it is to be that of the context.
        if style.color.is_none() && !asks(get(a.get(), "CTForegroundColorFromContext"), "boolValue", &[]) {
            style.color = Some(BLACK);
        }
        let d = get(a.get(), "CTRunDelegate");
        if !d.is_null() {
            let [up, down, wide] = with::<Delegate, _>(d, |d| d.ask());
            style.object = Some((wide, up + down, -down));
        }
    }
    Arc::new(Source { text: Held::new(s), rich, attributes, base })
}
fn part_of(s: Id, r: NSRange) -> Id {
    let f = obuntu_abi_objc::runtime::class_getMethodImplementation(obuntu_abi_objc::runtime::object_getClass(s), obuntu_abi_objc::selector::intern_sel("attributedSubstringFromRange:"));
    if f.is_null() { NIL } else { obuntu_abi_darwin::guest_call::call_c(f as usize, &[s as u64, obuntu_abi_objc::selector::intern_sel("attributedSubstringFromRange:") as u64, r.location as u64, r.length as u64]) as Id }
}
impl Source {
    fn utf16(&self, byte: usize) -> usize {
        self.base + self.rich.utf16(byte)
    }
    fn range(&self, l: &Line) -> CfRange {
        let (a, b) = (self.utf16(l.range.start), self.utf16(l.range.end));
        CfRange { location: a as isize, length: (b - a) as isize }
    }
}
/// The part of a string a range asks for; no length is all that is left.
fn asked(s: Id, r: CfRange) -> NSRange {
    let n = if s.is_null() { 0 } else { number(s, "length") };
    let location = (r.location.max(0) as usize).min(n);
    let length = if r.length <= 0 { n - location } else { (r.length as usize).min(n - location) };
    NSRange { location, length }
}

/// A new object that belongs to whoever asked for it.
fn owned<T: 'static>(name: &str, state: T) -> *mut c_void {
    objc_retain(make(kind(name), state))
}
fn kind(name: &str) -> Id {
    static ONCE: OnceLock<()> = OnceLock::new();
    ONCE.get_or_init(|| {
        obuntu_abi_foundation::init_foundation_classes();
        define::<Option<LineState>>("_ObuntuCTLine", "NSObject");
        define::<Option<RunState>>("_ObuntuCTRun", "NSObject");
        define::<Option<Setter>>("_ObuntuCTTypesetter", "NSObject");
        define::<Option<FrameState>>("_ObuntuCTFrame", "NSObject");
        define::<Delegate>("_ObuntuCTRunDelegate", "NSObject");
    });
    class(name)
}
/// What an object of ours holds; nothing if it is not one.
fn held<T: Clone + 'static>(o: Ref, name: &str) -> Option<T> {
    if (o as usize) < 0x1000 || !is_a(o as Id, name) { None } else { with::<Option<T>, _>(o as Id, |s| s.clone()) }
}

// ---------------------------------------------------------------- Lines

#[derive(Clone)]
struct LineState {
    source: Arc<Source>,
    line: Line,
    /// What of the string it stands for, when that is not what is on it.
    range: Option<CfRange>,
}
fn line_of(o: Ref) -> Option<LineState> {
    held(o, "_ObuntuCTLine")
}
fn new_line(s: LineState) -> *mut c_void {
    owned("_ObuntuCTLine", Some(s))
}
/// All of a text on one line, whatever is in it.
fn one_line(source: Arc<Source>) -> LineState {
    let l = layout(&source.rich, f64::INFINITY, 0);
    let mut lines = l.lines.into_iter();
    let mut line = lines.next().unwrap_or(Line { range: 0..0, clusters: Vec::new(), left: 0.0, top: 0.0, height: 0.0, ascent: 0.0, descent: 0.0, width: 0.0, last: true });
    for next in lines {
        let from = advance(&line);
        line.clusters.extend(next.clusters.into_iter().map(|mut c| {
            c.x += from;
            c
        }));
        line.range.end = next.range.end;
        (line.ascent, line.descent) = (line.ascent.max(next.ascent), line.descent.max(next.descent));
    }
    line.left = 0.0;
    LineState { source, line, range: None }
}
fn advance(l: &Line) -> f64 {
    l.clusters.iter().map(|c| c.x + c.advance).fold(0.0, f64::max)
}
/// How far a line's fonts go above and below it, and the room they want between lines.
fn bounds_of(s: &LineState) -> (f64, f64, f64) {
    let mut out = (0.0f64, 0.0f64, 0.0f64);
    let mut seen: Vec<usize> = s.line.clusters.iter().map(|c| c.style).collect();
    seen.dedup();
    if seen.is_empty() {
        seen.push(0);
    }
    for i in seen {
        let style = &s.source.rich.runs[i].1;
        let f = &style.font as *const CTFont as Ref;
        out.0 = out.0.max(ct_font_get_ascent(f) + style.rise);
        out.1 = out.1.max(ct_font_get_descent(f) - style.rise);
        out.2 = out.2.max(ct_font_get_leading(f));
        if let Some((_, h, foot)) = style.object {
            (out.0, out.1) = (out.0.max(foot + h), out.1.max(-foot));
        }
    }
    out
}
fn trailing(l: &Line) -> f64 {
    l.clusters.iter().rev().take_while(|c| c.space).map(|c| c.advance).sum()
}
extern "C" fn line_create(attr: Ref) -> *mut c_void {
    if attr.is_null() {
        return std::ptr::null_mut();
    }
    pooled(|| new_line(one_line(source(attr as Id, 0, None))))
}
/// Whether y counts down where text is drawn. What is drawn is upright either way.
fn counts_down(c: &CGContext) -> bool {
    let m = c.device_matrix();
    m.a * m.d - m.b * m.c > 0.0
}
fn draw_line(s: &LineState, c: &mut CGContext, x: f64, y: f64) {
    let m = c.device_matrix();
    let turned = m.b.abs() > 1e-6 || m.c.abs() > 1e-6;
    if turned {
        // Letters that do not stand upright are drawn from their outlines.
        for r in runs(s) {
            draw_glyphs(&r, c, x, y, 0, r.glyphs.len());
        }
        return;
    }
    let down = counts_down(c);
    let mut line = s.line.clone();
    (line.left, line.top) = (0.0, 0.0);
    let base = line.baseline();
    let l = Layout { lines: vec![line], ..Layout::default() };
    l.draw(&s.source.rich, c, x, if down { y - base } else { y + base }, down);
}
extern "C" fn line_draw(line: Ref, ctx: *mut c_void) {
    if let (Some(s), false) = (line_of(line), ctx.is_null()) {
        let c = unsafe { &mut *(ctx as *mut CGContext) };
        let (x, y) = (c.text_x, c.text_y);
        draw_line(&s, c, x, y);
    }
}
fn put(at: *mut f64, v: f64) {
    if !at.is_null() {
        unsafe { *at = v };
    }
}
extern "C" fn line_bounds(line: Ref, ascent: *mut f64, descent: *mut f64, leading: *mut f64) -> f64 {
    let Some(s) = line_of(line) else { return 0.0 };
    let (a, d, l) = bounds_of(&s);
    put(ascent, a);
    put(descent, d);
    put(leading, l);
    advance(&s.line)
}
extern "C" fn line_bounds_with(line: Ref, options: usize) -> CGRect {
    const NO_LEADING: usize = 1;
    const GLYPHS: usize = 1 << 3;
    const NO_TRAILING: usize = 1 << 2;
    let Some(s) = line_of(line) else { return CGRect::default() };
    if options & GLYPHS != 0 {
        return image_bounds(&runs(&s));
    }
    let (a, d, l) = bounds_of(&s);
    let l = if options & NO_LEADING != 0 { 0.0 } else { l };
    let w = advance(&s.line) - if options & NO_TRAILING != 0 { trailing(&s.line) } else { 0.0 };
    CGRect::new(0.0, -d - l, w, a + d + l)
}
/// The box around what the letters cover.
fn image_bounds(all: &[RunState]) -> CGRect {
    let mut out: Option<CGRect> = None;
    for r in all {
        let mut boxes = vec![CGRect::default(); r.glyphs.len()];
        const HORIZONTAL: u32 = 1;
        crate::ct_font::ct_font_get_bounding_rects_for_glyphs(&r.font as *const CTFont as Ref, HORIZONTAL, r.glyphs.as_ptr(), boxes.as_mut_ptr(), r.glyphs.len() as isize);
        for (b, p) in boxes.iter().zip(r.positions.iter()).filter(|(b, _)| b.size.width > 0.0 && b.size.height > 0.0) {
            let b = CGRect::new(b.origin.x + p.x, b.origin.y + p.y, b.size.width, b.size.height);
            out = Some(out.map_or(b, |o| crate::cg_extra::cg_rect_union(o, b)));
        }
    }
    out.unwrap_or_default()
}
extern "C" fn line_image_bounds(line: Ref, ctx: *const c_void) -> CGRect {
    let Some(s) = line_of(line) else { return CGRect::default() };
    let mut r = image_bounds(&runs(&s));
    if !ctx.is_null() {
        let c = unsafe { &*(ctx as *const CGContext) };
        r.origin = CGPoint { x: r.origin.x + c.text_x, y: r.origin.y + c.text_y };
    }
    r
}
extern "C" fn line_range(line: Ref) -> CfRange {
    line_of(line).map_or(CfRange { location: 0, length: 0 }, |s| s.range.unwrap_or_else(|| s.source.range(&s.line)))
}
extern "C" fn line_glyphs(line: Ref) -> isize {
    line_of(line).map_or(0, |s| s.line.clusters.iter().map(|c| c.glyphs.len()).sum::<usize>() as isize)
}
extern "C" fn line_trailing(line: Ref) -> f64 {
    line_of(line).map_or(0.0, |s| trailing(&s.line))
}
extern "C" fn line_flush(line: Ref, flush: f64, width: f64) -> f64 {
    line_of(line).map_or(0.0, |s| ((width - advance(&s.line) + trailing(&s.line)) * flush.clamp(0.0, 1.0)).max(0.0))
}
extern "C" fn line_offset(line: Ref, index: isize, second: *mut f64) -> f64 {
    let Some(s) = line_of(line) else {
        put(second, 0.0);
        return 0.0;
    };
    let at = s.source.rich.byte((index.max(0) as usize).saturating_sub(s.source.base)).clamp(s.line.range.start, s.line.range.end);
    let l = Layout { lines: vec![Line { left: 0.0, ..s.line.clone() }], ..Layout::default() };
    let x = l.x_of(0, at);
    put(second, x);
    x
}
extern "C" fn line_index(line: Ref, p: CGPoint) -> isize {
    const NONE: isize = -1;
    let Some(s) = line_of(line) else { return NONE };
    let l = Layout { lines: vec![Line { left: 0.0, ..s.line.clone() }], ..Layout::default() };
    s.source.utf16(l.at(&s.source.rich, p.x, 0.0)) as isize
}
/// Calls back with each place a caret can be: how far along, which character, whether it is
/// before it, and somewhere to say stop.
extern "C" fn line_carets(line: Ref, block: Id) {
    let Some(s) = line_of(line) else { return };
    let mut stop = 0u8;
    for c in &s.line.clusters {
        let i = s.source.utf16(c.range.start);
        for (x, leading) in [(if c.rtl { c.x + c.advance } else { c.x }, 1u64), (if c.rtl { c.x } else { c.x + c.advance }, 0)] {
            let code = unsafe { *(block as *const usize).add(2) };
            obuntu_abi_darwin::guest_call::call_c_fp(code, &[block as u64, i as u64, leading, &mut stop as *mut u8 as u64], &[x]);
            if stop != 0 {
                return;
            }
        }
    }
}
/// Adds the part of a line's text that some of its letters are.
fn add(to: Id, s: &LineState, clusters: &[crate::typeset::Cluster]) {
    if let (Some(a), Some(b)) = (clusters.iter().map(|c| c.range.start).min(), clusters.iter().map(|c| c.range.end).max()) {
        let (a, b) = (s.source.rich.utf16(a), s.source.rich.utf16(b));
        send(to, "appendAttributedString:", &[part_of(s.source.text.get(), NSRange { location: a, length: b - a }) as usize]);
    }
}
/// Cuts a line to a width, with a token where text is gone.
extern "C" fn line_truncate(line: Ref, width: f64, how: u32, token: Ref) -> *mut c_void {
    const START: u32 = 0;
    const MIDDLE: u32 = 2;
    let Some(s) = line_of(line) else { return std::ptr::null_mut() };
    if advance(&s.line) - trailing(&s.line) <= width + 0.01 {
        return objc_retain(line as Id);
    }
    let t = line_of(token);
    let room = width - t.as_ref().map_or(0.0, |t| advance(&t.line));
    if room < 0.0 {
        return std::ptr::null_mut();
    }
    let c = &s.line.clusters;
    let fits = |of: &mut dyn Iterator<Item = &crate::typeset::Cluster>, room: f64| {
        let mut used = 0.0;
        of.take_while(|c| {
            used += c.advance;
            used <= room
        }).count()
    };
    let (head, tail) = match how {
        START => (0, fits(&mut c.iter().rev(), room)),
        MIDDLE => {
            let tail = fits(&mut c.iter().rev(), room * 0.5);
            let used: f64 = c[c.len() - tail..].iter().map(|c| c.advance).sum();
            (fits(&mut c.iter(), room - used), tail)
        }
        _ => (fits(&mut c.iter(), room), 0),
    };
    pooled(|| {
        let new = objc_autorelease(send(send(class("NSMutableAttributedString"), "alloc", &[]), "init", &[]));
        add(new, &s, &c[..head]);
        if let Some(t) = &t {
            send(new, "appendAttributedString:", &[t.source.text.get() as usize]);
        }
        add(new, &s, &c[c.len() - tail..]);
        let mut out = one_line(source(new, s.source.base, None));
        out.range = Some(s.range.unwrap_or_else(|| s.source.range(&s.line)));
        new_line(out)
    })
}
/// Spreads a line's words so that it is as wide as asked, or part of the way there.
extern "C" fn line_justify(line: Ref, factor: f64, width: f64) -> *mut c_void {
    let Some(mut s) = line_of(line) else { return std::ptr::null_mut() };
    let end = advance(&s.line) - trailing(&s.line);
    let spare = (width - end) * factor.clamp(0.0, 1.0);
    let gaps = s.line.clusters.iter().filter(|c| c.space && c.x < end).count();
    if gaps == 0 || spare < 0.0 {
        return std::ptr::null_mut();
    }
    let (each, mut by) = (spare / gaps as f64, 0.0);
    for c in &mut s.line.clusters {
        let inside = c.space && c.x < end;
        c.x += by;
        if inside {
            c.advance += each;
            by += each;
        }
    }
    new_line(s)
}

// ---------------------------------------------------------------- Runs

/// Glyphs next to each other in one font and style. The app may ask where they are kept, so
/// they stay in one place.
#[derive(Clone)]
struct RunState {
    glyphs: Arc<Vec<u16>>,
    positions: Arc<Vec<CGPoint>>,
    advances: Arc<Vec<CGSize>>,
    indexes: Arc<Vec<isize>>,
    range: CfRange,
    font: CTFont,
    color: Option<[f32; 4]>,
    attributes: Held,
    rtl: bool,
    /// The run as a line of its own, to be drawn with its underlines.
    line: Arc<LineState>,
}
/// Core Text's font for a file and size, kept for as long as the app runs, as fonts are few.
fn font_object(f: &CTFont) -> usize {
    static FONTS: Mutex<Option<HashMap<(String, u64), usize>>> = Mutex::new(None);
    *FONTS.lock().unwrap().get_or_insert_with(HashMap::new).entry((f.font_path.clone(), f.size_pt.to_bits())).or_insert_with(|| obuntu_abi_darwin::counted::own(f.clone()) as usize)
}
fn runs(s: &LineState) -> Vec<RunState> {
    let mut out = Vec::new();
    let c = &s.line.clusters;
    let mut from = 0;
    while from < c.len() {
        let path = |i: usize| c[i].glyphs.first().map(|g| g.font.clone());
        let end = (from + 1..c.len()).find(|&i| c[i].style != c[from].style || c[i].rtl != c[from].rtl || path(i) != path(from)).unwrap_or(c.len());
        let part = &c[from..end];
        let style = &s.source.rich.runs[c[from].style].1;
        let (mut glyphs, mut positions, mut advances, mut indexes) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
        for c in part {
            let i = s.source.utf16(c.range.start) as isize;
            // What is not drawn, such as a tab or a delegate's room, is a glyph of its own.
            if c.glyphs.is_empty() {
                glyphs.push(0xffff);
                positions.push(CGPoint { x: c.x, y: style.rise });
                advances.push(CGSize { width: c.advance, height: 0.0 });
                indexes.push(i);
            }
            for (n, g) in c.glyphs.iter().enumerate() {
                glyphs.push(g.id as u16);
                positions.push(CGPoint { x: c.x + g.dx, y: style.rise + g.dy });
                let next = c.glyphs.get(n + 1).map_or(c.advance, |g| g.dx);
                advances.push(CGSize { width: next - g.dx, height: 0.0 });
                indexes.push(i);
            }
        }
        let (a, b) = (part.iter().map(|c| c.range.start).min().unwrap_or(0), part.iter().map(|c| c.range.end).max().unwrap_or(0));
        let mut font = style.font.clone();
        let mut attributes = s.source.attributes.get(c[from].style).cloned().unwrap_or_default();
        // Characters the font lacks are in another, which the run says it is in.
        if let Some(p) = path(from).filter(|p| **p != *font.font_path) {
            font = CTFont { family: std::path::Path::new(&*p).file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(), font_path: p.to_string(), size_pt: font.size_pt };
            let own = send(class("NSMutableDictionary"), "dictionary", &[]);
            if !attributes.get().is_null() {
                send(own, "addEntriesFromDictionary:", &[attributes.get() as usize]);
            }
            send(own, "setObject:forKey:", &[font_object(&font), text("NSFont") as usize]);
            attributes = Held::new(own);
        }
        let (start, stop) = (s.source.utf16(a), s.source.utf16(b));
        out.push(RunState {
            glyphs: Arc::new(glyphs),
            positions: Arc::new(positions),
            advances: Arc::new(advances),
            indexes: Arc::new(indexes),
            range: CfRange { location: start as isize, length: (stop - start) as isize },
            font,
            color: style.color,
            attributes,
            rtl: c[from].rtl,
            line: Arc::new(LineState { line: Line { clusters: part.to_vec(), range: a..b, ..s.line.clone() }, ..s.clone() }),
        });
        from = end;
    }
    out
}
fn run_of(o: Ref) -> Option<RunState> {
    held(o, "_ObuntuCTRun")
}
extern "C" fn line_runs(line: Ref) -> *const c_void {
    // They belong to the line, which is asked for them again and again.
    let Some(s) = line_of(line) else { return array(Vec::new()) };
    let known = props::load(line as Id, "runs") as Id;
    if !known.is_null() {
        return known;
    }
    let all = pooled(|| Held::new(array(runs(&s).into_iter().map(|r| make(kind("_ObuntuCTRun"), Some(r))).collect())));
    props::store(line as Id, "runs", Kind::Strong, all.get() as u64);
    all.get()
}
extern "C" fn run_count(run: Ref) -> isize {
    run_of(run).map_or(0, |r| r.glyphs.len() as isize)
}
extern "C" fn run_attributes(run: Ref) -> *const c_void {
    run_of(run).map_or(NIL, |r| r.attributes.get())
}
extern "C" fn run_range(run: Ref) -> CfRange {
    run_of(run).map_or(CfRange { location: 0, length: 0 }, |r| r.range)
}
extern "C" fn run_status(run: Ref) -> u32 {
    run_of(run).map_or(0, |r| r.rtl as u32)
}
fn slice(n: usize, r: CfRange) -> std::ops::Range<usize> {
    let from = (r.location.max(0) as usize).min(n);
    from..if r.length <= 0 { n } else { (from + r.length as usize).min(n) }
}
fn copy<T: Copy>(from: &[T], r: CfRange, to: *mut T) {
    if !to.is_null() {
        let part = &from[slice(from.len(), r)];
        unsafe { std::ptr::copy_nonoverlapping(part.as_ptr(), to, part.len()) };
    }
}
macro_rules! run_values {
    ($($field:ident: $t:ty, $get:ident, $at:ident;)*) => {$(
        extern "C" fn $get(run: Ref, r: CfRange, to: *mut $t) {
            if let Some(s) = run_of(run) {
                copy(&s.$field, r, to);
            }
        }
        extern "C" fn $at(run: Ref) -> *const $t {
            run_of(run).map_or(std::ptr::null(), |s| s.$field.as_ptr())
        }
    )*};
}
run_values! {
    glyphs: u16, run_glyphs, run_glyphs_at;
    positions: CGPoint, run_positions, run_positions_at;
    advances: CGSize, run_advances, run_advances_at;
    indexes: isize, run_indexes, run_indexes_at;
}
extern "C" fn run_bounds(run: Ref, r: CfRange, ascent: *mut f64, descent: *mut f64, leading: *mut f64) -> f64 {
    let Some(s) = run_of(run) else { return 0.0 };
    let (a, d, l) = bounds_of(&s.line);
    put(ascent, a);
    put(descent, d);
    put(leading, l);
    s.advances[slice(s.advances.len(), r)].iter().map(|a| a.width).sum()
}
extern "C" fn run_image_bounds(run: Ref, ctx: *const c_void, r: CfRange) -> CGRect {
    let Some(mut s) = run_of(run) else { return CGRect::default() };
    let part = slice(s.glyphs.len(), r);
    (s.glyphs, s.positions) = (Arc::new(s.glyphs[part.clone()].to_vec()), Arc::new(s.positions[part].to_vec()));
    let mut b = image_bounds(&[s]);
    if !ctx.is_null() {
        let c = unsafe { &*(ctx as *const CGContext) };
        b.origin = CGPoint { x: b.origin.x + c.text_x, y: b.origin.y + c.text_y };
    }
    b
}
extern "C" fn run_matrix(_: Ref) -> crate::types::CGAffineTransform {
    crate::types::CGAffineTransform::IDENTITY
}
fn draw_glyphs(r: &RunState, c: &mut CGContext, x: f64, y: f64, from: usize, end: usize) {
    let up = if counts_down(c) { -1.0 } else { 1.0 };
    let (glyphs, at): (Vec<u16>, Vec<CGPoint>) = (from..end).filter(|&i| r.glyphs[i] != 0xffff).map(|i| (r.glyphs[i], CGPoint { x: x + r.positions[i].x, y: y + r.positions[i].y * up })).unzip();
    let saved = c.gstate.fill_color;
    c.gstate.fill_color = r.color.unwrap_or(saved);
    // `at` is from the start of the space already.
    let from = (std::mem::take(&mut c.text_x), std::mem::take(&mut c.text_y));
    ct_font_draw_glyphs(&r.font as *const CTFont as Ref, glyphs.as_ptr(), at.as_ptr(), glyphs.len(), c as *mut CGContext as *mut c_void);
    (c.text_x, c.text_y) = from;
    c.gstate.fill_color = saved;
}
extern "C" fn run_draw(run: Ref, ctx: *mut c_void, r: CfRange) {
    let (Some(s), false) = (run_of(run), ctx.is_null()) else { return };
    let c = unsafe { &mut *(ctx as *mut CGContext) };
    let (x, y) = (c.text_x, c.text_y);
    let part = slice(s.glyphs.len(), r);
    if part.len() == s.glyphs.len() { draw_line(&s.line, c, x, y) } else { draw_glyphs(&s, c, x, y, part.start, part.end) }
}

// ---------------------------------------------------------------- Typesetters and frames

#[derive(Clone)]
struct Setter {
    text: Held,
}
/// A framesetter is the typesetter it would give.
fn setter(o: Ref) -> Option<Id> {
    held::<Setter>(o, "_ObuntuCTTypesetter").map(|s| s.text.get())
}
extern "C" fn setter_create(attr: Ref) -> *mut c_void {
    if attr.is_null() {
        return std::ptr::null_mut();
    }
    pooled(|| owned("_ObuntuCTTypesetter", Some(Setter { text: Held::new(objc_autorelease(send(attr as Id, "copy", &[]))) })))
}
extern "C" fn setter_create_with(attr: Ref, _options: Ref) -> *mut c_void {
    setter_create(attr)
}
extern "C" fn setter_itself(s: Ref) -> Ref {
    s
}
extern "C" fn setter_line(s: Ref, r: CfRange) -> *mut c_void {
    setter_line_at(s, r, 0.0)
}
extern "C" fn setter_line_at(s: Ref, r: CfRange, _offset: f64) -> *mut c_void {
    let Some(t) = setter(s) else { return std::ptr::null_mut() };
    pooled(|| {
        let part = asked(t, r);
        new_line(one_line(source(t, part.location, Some(part))))
    })
}
/// How many characters from a place on fit in a width.
fn suggest(s: Ref, start: isize, width: f64, anywhere: bool) -> isize {
    let Some(t) = setter(s) else { return 0 };
    pooled(|| {
        let rest = asked(t, CfRange { location: start, length: 0 });
        // No further than the end of the paragraph.
        let words = string(send(part_of(t, rest), "string", &[])).unwrap_or_default();
        let end = words.find(['\n', '\r', '\u{2029}', '\u{2028}']).map_or(words.len(), |i| i + if words[i..].starts_with("\r\n") { 2 } else { words[i..].chars().next().map_or(1, char::len_utf8) });
        let length = words[..end].encode_utf16().count();
        if length == 0 {
            return 0;
        }
        let part = source(t, rest.location, Some(NSRange { location: rest.location, length }));
        let mut rich = part.rich.clone();
        for (_, p) in &mut rich.paragraphs {
            p.breaks = if anywhere { crate::typeset::Breaks::Characters } else { crate::typeset::Breaks::Words };
        }
        layout(&rich, width, 0).lines.first().map_or(length as isize, |l| rich.utf16(l.range.end) as isize)
    })
}
extern "C" fn setter_break(s: Ref, start: isize, width: f64) -> isize {
    suggest(s, start, width, false)
}
extern "C" fn setter_break_at(s: Ref, start: isize, width: f64, offset: f64) -> isize {
    suggest(s, start, width - offset, false)
}
extern "C" fn setter_cluster(s: Ref, start: isize, width: f64) -> isize {
    suggest(s, start, width, true)
}
extern "C" fn setter_cluster_at(s: Ref, start: isize, width: f64, offset: f64) -> isize {
    suggest(s, start, width - offset, true)
}

#[derive(Clone)]
struct FrameState {
    source: Arc<Source>,
    lines: Vec<Line>,
    asked: CfRange,
    seen: CfRange,
    /// Where it is, and the path the app gave.
    place: CGRect,
    path: Arc<CGPath>,
}
fn endless(v: f64) -> f64 {
    const MOST: f64 = 1e7;
    if v <= 0.0 || v > MOST { f64::INFINITY } else { v }
}
/// The lines of a text that there is room for.
fn fitting(s: &Source, width: f64, height: f64) -> Vec<Line> {
    let l = layout(&s.rich, width, 0);
    l.lines.into_iter().take_while(|l| l.top + l.ascent + l.descent <= height + 0.5).collect()
}
fn seen(s: &Source, lines: &[Line]) -> CfRange {
    let n = lines.last().map_or(0, |l| s.rich.utf16(l.range.end));
    CfRange { location: s.base as isize, length: n as isize }
}
extern "C" fn frame_create(s: Ref, r: CfRange, path: Ref, _attributes: Ref) -> *mut c_void {
    let (Some(t), false) = (setter(s), path.is_null()) else { return std::ptr::null_mut() };
    pooled(|| {
        let part = asked(t, r);
        let source = source(t, part.location, Some(part));
        let path = unsafe { &*(path as *const CGPath) }.clone();
        let place = path.bounding_box();
        let lines = fitting(&source, endless(place.size.width), endless(place.size.height));
        let seen = seen(&source, &lines);
        owned("_ObuntuCTFrame", Some(FrameState { source, lines, asked: CfRange { location: part.location as isize, length: part.length as isize }, seen, place, path: Arc::new(path) }))
    })
}
extern "C" fn frame_suggest(s: Ref, r: CfRange, _attributes: Ref, room: CGSize, fit: *mut CfRange) -> CGSize {
    let Some(t) = setter(s) else { return CGSize::default() };
    pooled(|| {
        let part = asked(t, r);
        let source = source(t, part.location, Some(part));
        let lines = fitting(&source, endless(room.width), endless(room.height));
        if !fit.is_null() {
            unsafe { *fit = seen(&source, &lines) };
        }
        let width = lines.iter().map(|l| l.left + l.width).fold(0.0, f64::max);
        let height = lines.last().map_or(0.0, |l| l.top + l.ascent + l.descent);
        CGSize { width: width.ceil(), height: height.ceil() }
    })
}
fn frame_of(o: Ref) -> Option<FrameState> {
    held(o, "_ObuntuCTFrame")
}
extern "C" fn frame_lines(f: Ref) -> *const c_void {
    let Some(s) = frame_of(f) else { return array(Vec::new()) };
    let known = props::load(f as Id, "lines") as Id;
    if !known.is_null() {
        return known;
    }
    let all = pooled(|| {
        let each = |l: &Line| {
            let mut line = l.clone();
            line.left = 0.0;
            make(kind("_ObuntuCTLine"), Some(LineState { source: s.source.clone(), line, range: None }))
        };
        Held::new(array(s.lines.iter().map(each).collect()))
    });
    props::store(f as Id, "lines", Kind::Strong, all.get() as u64);
    all.get()
}
/// Where each line begins, from the foot of the frame.
fn origins(s: &FrameState) -> Vec<CGPoint> {
    let tall = if s.place.size.height.is_finite() { s.place.size.height } else { 0.0 };
    s.lines.iter().map(|l| CGPoint { x: l.left, y: tall - l.baseline() }).collect()
}
extern "C" fn frame_origins(f: Ref, r: CfRange, to: *mut CGPoint) {
    if let Some(s) = frame_of(f) {
        copy(&origins(&s), r, to);
    }
}
extern "C" fn frame_draw(f: Ref, ctx: *mut c_void) {
    let (Some(s), false) = (frame_of(f), ctx.is_null()) else { return };
    let c = unsafe { &mut *(ctx as *mut CGContext) };
    for (l, o) in s.lines.iter().zip(origins(&s)) {
        draw_line(&LineState { source: s.source.clone(), line: l.clone(), range: None }, c, s.place.origin.x + o.x, s.place.origin.y + o.y);
    }
}
extern "C" fn frame_range(f: Ref) -> CfRange {
    frame_of(f).map_or(CfRange { location: 0, length: 0 }, |s| s.asked)
}
extern "C" fn frame_seen(f: Ref) -> CfRange {
    frame_of(f).map_or(CfRange { location: 0, length: 0 }, |s| s.seen)
}
extern "C" fn frame_path(f: Ref) -> *const c_void {
    // It is the frame's as long as the frame is there.
    frame_of(f).map_or(std::ptr::null(), |s| Arc::as_ptr(&s.path) as Ref)
}

// ---------------------------------------------------------------- Run delegates and paragraphs

/// Room in a line whose size the app says when it is asked.
#[derive(Default)]
struct Delegate {
    done: usize,
    asks: [usize; 3],
    context: u64,
}
impl Delegate {
    fn ask(&self) -> [f64; 3] {
        self.asks.map(|f| if f == 0 { 0.0 } else { obuntu_abi_darwin::guest_call::call_c_for_pair(f, &[self.context], &[]).0 })
    }
}
impl Drop for Delegate {
    fn drop(&mut self) {
        if self.done != 0 {
            obuntu_abi_darwin::guest_call::call_c(self.done, &[self.context]);
        }
    }
}
extern "C" fn delegate_create(callbacks: *const usize, context: u64) -> *mut c_void {
    if callbacks.is_null() {
        return std::ptr::null_mut();
    }
    let at = |i: usize| unsafe { *callbacks.add(i) };
    owned("_ObuntuCTRunDelegate", Delegate { done: at(1), asks: [at(2), at(3), at(4)], context })
}
extern "C" fn delegate_context(d: Ref) -> u64 {
    if d.is_null() { 0 } else { with::<Delegate, _>(d as Id, |d| d.context) }
}

/// `CTParagraphStyleSetting`.
#[repr(C)]
#[derive(Clone, Copy)]
struct Setting {
    which: u32,
    size: usize,
    value: *const c_void,
}
const LENGTHS: [(u32, &str); 12] = [
    (1, "firstLineHeadIndent"), (2, "headIndent"), (3, "tailIndent"), (5, "defaultTabInterval"), (7, "lineHeightMultiple"), (8, "maximumLineHeight"),
    (9, "minimumLineHeight"), (10, "lineSpacing"), (11, "paragraphSpacing"), (12, "paragraphSpacingBefore"), (15, "lineSpacing"), (16, "lineSpacing"),
];
const ALIGNMENT: u32 = 0;
const TABS: u32 = 4;
const BREAKS: u32 = 6;
const DIRECTION: u32 = 13;
/// How AppKit counts right and centre depends on the processor; Core Text has one order.
fn swapped(raw: u8) -> u8 {
    if obuntu_abi_darwin::os_identity::guest_is_arm64() { [0, 2, 1, 3, 4][raw.min(4) as usize] } else { raw }
}
extern "C" fn style_create(settings: *const Setting, count: usize) -> *mut c_void {
    let s = send(send(class("NSMutableParagraphStyle"), "alloc", &[]), "init", &[]);
    if s.is_null() || settings.is_null() {
        return s;
    }
    for x in unsafe { std::slice::from_raw_parts(settings, count) }.iter().filter(|x| !x.value.is_null()) {
        let byte = || unsafe { *(x.value as *const u8) };
        match x.which {
            ALIGNMENT => props::store(s, "alignment", Kind::Int, swapped(byte()) as u64),
            BREAKS => props::store(s, "lineBreakMode", Kind::Int, byte() as u64),
            DIRECTION => props::store(s, "baseWritingDirection", Kind::Int, byte() as i8 as i64 as u64),
            TABS => drop(send(s, "setTabStops:", &[unsafe { *(x.value as *const usize) }])),
            w => {
                if let Some((_, k)) = LENGTHS.iter().find(|l| l.0 == w).filter(|_| x.size == 8) {
                    props::store(s, k, Kind::Real, unsafe { *(x.value as *const u64) });
                }
            }
        }
    }
    s
}
extern "C" fn style_copy(s: Ref) -> *mut c_void {
    if s.is_null() { std::ptr::null_mut() } else { send(s as Id, "copy", &[]) }
}
extern "C" fn style_get(s: Ref, which: u32, size: usize, to: *mut c_void) -> bool {
    if s.is_null() || to.is_null() {
        return false;
    }
    let s = s as Id;
    let bytes: Vec<u8> = match which {
        ALIGNMENT => vec![swapped(number(s, "alignment") as u8)],
        BREAKS => vec![number(s, "lineBreakMode") as u8],
        DIRECTION => vec![number(s, "baseWritingDirection") as u8],
        TABS => (send(s, "tabStops", &[]) as usize).to_ne_bytes().to_vec(),
        w => match LENGTHS.iter().find(|l| l.0 == w) {
            Some((_, k)) => asks_real(s, k).to_ne_bytes().to_vec(),
            None => return false,
        },
    };
    if size < bytes.len() {
        return false;
    }
    unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), to as *mut u8, bytes.len()) };
    true
}

// ---------------------------------------------------------------- CFAttributedString

/// Foundation's object for a string or dictionary that may be Core Foundation's own.
fn as_string(s: Ref) -> Id {
    if s.is_null() || is_objc_object(s) { s as Id } else { text(&nsstring_to_string(s).unwrap_or_default()) }
}
fn as_attributes(d: Ref) -> Id {
    if d.is_null() || is_objc_object(d) {
        return d as Id;
    }
    let n = obuntu_abi_darwin::cf::cf_dict_get_count(d).max(0) as usize;
    let (mut keys, mut values): (Vec<Ref>, Vec<Ref>) = (vec![std::ptr::null(); n], vec![std::ptr::null(); n]);
    cf_dictionary_get_keys_and_values(d, keys.as_mut_ptr(), values.as_mut_ptr());
    let out = send(class("NSMutableDictionary"), "dictionary", &[]);
    for (k, v) in keys.into_iter().zip(values) {
        send(out, "setObject:forKey:", &[v as usize, as_string(k) as usize]);
    }
    out
}
fn over(s: Id, r: CfRange, m: &str, args: &[usize]) {
    let (location, length) = (r.location.max(0) as usize, r.length.max(0) as usize);
    let sel = obuntu_abi_objc::selector::intern_sel(m);
    let f = obuntu_abi_objc::runtime::class_getMethodImplementation(obuntu_abi_objc::runtime::object_getClass(s), sel) as usize;
    let mut all = vec![s as u64, sel as u64];
    // The range goes first where text is replaced, and last where attributes are.
    let range = [location as u64, length as u64];
    if m.starts_with("replace") {
        all.extend(range);
        all.extend(args.iter().map(|&a| a as u64));
    } else {
        all.extend(args.iter().map(|&a| a as u64));
        all.extend(range);
    }
    if f != 0 {
        obuntu_abi_darwin::guest_call::call_c(f, &all);
    }
}
extern "C" fn as_create(_: Ref, s: Ref, attributes: Ref) -> *mut c_void {
    pooled(|| send(send(class("NSAttributedString"), "alloc", &[]), "initWithString:attributes:", &[as_string(s) as usize, as_attributes(attributes) as usize]))
}
extern "C" fn as_create_mutable(_: Ref, _most: isize) -> *mut c_void {
    send(send(class("NSMutableAttributedString"), "alloc", &[]), "init", &[])
}
extern "C" fn as_copy(_: Ref, s: Ref) -> *mut c_void {
    if s.is_null() { std::ptr::null_mut() } else { send(s as Id, "copy", &[]) }
}
extern "C" fn as_mutable_copy(_: Ref, _most: isize, s: Ref) -> *mut c_void {
    if s.is_null() { std::ptr::null_mut() } else { send(s as Id, "mutableCopy", &[]) }
}
extern "C" fn as_part(_: Ref, s: Ref, r: CfRange) -> *mut c_void {
    pooled(|| objc_retain(part_of(s as Id, NSRange { location: r.location.max(0) as usize, length: r.length.max(0) as usize })))
}
extern "C" fn as_get_string(s: Ref) -> *const c_void {
    if s.is_null() { NIL } else { send(s as Id, "string", &[]) }
}
extern "C" fn as_length(s: Ref) -> isize {
    if s.is_null() { 0 } else { number(s as Id, "length") as isize }
}
extern "C" fn as_get_attributes(s: Ref, at: isize, r: *mut CfRange) -> *const c_void {
    if s.is_null() { NIL } else { send(s as Id, "attributesAtIndex:effectiveRange:", &[at as usize, r as usize]) }
}
extern "C" fn as_get_attribute(s: Ref, at: isize, name: Ref, r: *mut CfRange) -> *const c_void {
    if s.is_null() { NIL } else { send(s as Id, "attribute:atIndex:effectiveRange:", &[as_string(name) as usize, at as usize, r as usize]) }
}
extern "C" fn as_replace(s: *mut c_void, r: CfRange, with: Ref) {
    pooled(|| over(s, r, "replaceCharactersInRange:withString:", &[as_string(with) as usize]));
}
extern "C" fn as_replace_with(s: *mut c_void, r: CfRange, with: Ref) {
    over(s, r, "replaceCharactersInRange:withAttributedString:", &[with as usize]);
}
extern "C" fn as_set(s: *mut c_void, r: CfRange, attributes: Ref, clear: bool) {
    pooled(|| over(s, r, if clear { "setAttributes:range:" } else { "addAttributes:range:" }, &[as_attributes(attributes) as usize]));
}
extern "C" fn as_set_one(s: *mut c_void, r: CfRange, name: Ref, value: Ref) {
    pooled(|| {
        if value.is_null() { over(s, r, "removeAttribute:range:", &[as_string(name) as usize]) } else { over(s, r, "addAttribute:value:range:", &[as_string(name) as usize, value as usize]) }
    });
}
extern "C" fn as_remove(s: *mut c_void, r: CfRange, name: Ref) {
    pooled(|| over(s, r, "removeAttribute:range:", &[as_string(name) as usize]));
}
extern "C" fn as_mutable_string(s: Ref) -> *mut c_void {
    if s.is_null() { NIL } else { send(s as Id, "mutableString", &[]) }
}
extern "C" fn as_begin(s: *mut c_void) {
    send(s, "beginEditing", &[]);
}
extern "C" fn as_end(s: *mut c_void) {
    send(s, "endEditing", &[]);
}

#[rustfmt::skip]
const NAMES: &[(&str, &str)] = &[
    ("_kCTFontAttributeName", "NSFont"), ("_kCTForegroundColorAttributeName", "NSColor"), ("_kCTForegroundColorFromContextAttributeName", "CTForegroundColorFromContext"),
    ("_kCTBackgroundColorAttributeName", "NSBackgroundColor"), ("_kCTParagraphStyleAttributeName", "NSParagraphStyle"), ("_kCTKernAttributeName", "NSKern"),
    ("_kCTTrackingAttributeName", "CTTracking"), ("_kCTLigatureAttributeName", "NSLigature"), ("_kCTUnderlineStyleAttributeName", "NSUnderline"),
    ("_kCTUnderlineColorAttributeName", "NSUnderlineColor"), ("_kCTStrokeWidthAttributeName", "NSStrokeWidth"), ("_kCTStrokeColorAttributeName", "NSStrokeColor"),
    ("_kCTSuperscriptAttributeName", "NSSuperScript"), ("_kCTBaselineOffsetAttributeName", "NSBaselineOffset"), ("_kCTRunDelegateAttributeName", "CTRunDelegate"),
    ("_kCTLanguageAttributeName", "NSLanguage"), ("_kCTWritingDirectionAttributeName", "NSWritingDirection"),
];

pub fn register_symbols(syms: &mut HashMap<&'static str, usize>) {
    crate::ca_animation::string_symbols(syms, NAMES);
    let all: &[(&'static str, Ref)] = &[
        ("_CTLineCreateWithAttributedString", line_create as Ref),
        ("_CTLineCreateTruncatedLine", line_truncate as Ref),
        ("_CTLineCreateJustifiedLine", line_justify as Ref),
        ("_CTLineDraw", line_draw as Ref),
        ("_CTLineGetTypographicBounds", line_bounds as Ref),
        ("_CTLineGetBoundsWithOptions", line_bounds_with as Ref),
        ("_CTLineGetImageBounds", line_image_bounds as Ref),
        ("_CTLineGetGlyphRuns", line_runs as Ref),
        ("_CTLineGetGlyphCount", line_glyphs as Ref),
        ("_CTLineGetStringRange", line_range as Ref),
        ("_CTLineGetTrailingWhitespaceWidth", line_trailing as Ref),
        ("_CTLineGetPenOffsetForFlush", line_flush as Ref),
        ("_CTLineGetOffsetForStringIndex", line_offset as Ref),
        ("_CTLineGetStringIndexForPosition", line_index as Ref),
        ("_CTLineEnumerateCaretOffsets", line_carets as Ref),
        ("_CTRunGetGlyphCount", run_count as Ref),
        ("_CTRunGetAttributes", run_attributes as Ref),
        ("_CTRunGetStatus", run_status as Ref),
        ("_CTRunGetStringRange", run_range as Ref),
        ("_CTRunGetGlyphs", run_glyphs as Ref),
        ("_CTRunGetGlyphsPtr", run_glyphs_at as Ref),
        ("_CTRunGetPositions", run_positions as Ref),
        ("_CTRunGetPositionsPtr", run_positions_at as Ref),
        ("_CTRunGetAdvances", run_advances as Ref),
        ("_CTRunGetAdvancesPtr", run_advances_at as Ref),
        ("_CTRunGetStringIndices", run_indexes as Ref),
        ("_CTRunGetStringIndicesPtr", run_indexes_at as Ref),
        ("_CTRunGetTypographicBounds", run_bounds as Ref),
        ("_CTRunGetImageBounds", run_image_bounds as Ref),
        ("_CTRunGetTextMatrix", run_matrix as Ref),
        ("_CTRunDraw", run_draw as Ref),
        ("_CTTypesetterCreateWithAttributedString", setter_create as Ref),
        ("_CTTypesetterCreateWithAttributedStringAndOptions", setter_create_with as Ref),
        ("_CTTypesetterCreateLine", setter_line as Ref),
        ("_CTTypesetterCreateLineWithOffset", setter_line_at as Ref),
        ("_CTTypesetterSuggestLineBreak", setter_break as Ref),
        ("_CTTypesetterSuggestLineBreakWithOffset", setter_break_at as Ref),
        ("_CTTypesetterSuggestClusterBreak", setter_cluster as Ref),
        ("_CTTypesetterSuggestClusterBreakWithOffset", setter_cluster_at as Ref),
        ("_CTFramesetterCreateWithAttributedString", setter_create as Ref),
        ("_CTFramesetterGetTypesetter", setter_itself as Ref),
        ("_CTFramesetterCreateFrame", frame_create as Ref),
        ("_CTFramesetterSuggestFrameSizeWithConstraints", frame_suggest as Ref),
        ("_CTFrameGetLines", frame_lines as Ref),
        ("_CTFrameGetLineOrigins", frame_origins as Ref),
        ("_CTFrameGetStringRange", frame_range as Ref),
        ("_CTFrameGetVisibleStringRange", frame_seen as Ref),
        ("_CTFrameGetPath", frame_path as Ref),
        ("_CTFrameDraw", frame_draw as Ref),
        ("_CTRunDelegateCreate", delegate_create as Ref),
        ("_CTRunDelegateGetRefCon", delegate_context as Ref),
        ("_CTParagraphStyleCreate", style_create as Ref),
        ("_CTParagraphStyleCreateCopy", style_copy as Ref),
        ("_CTParagraphStyleGetValueForSpecifier", style_get as Ref),
        ("_CFAttributedStringCreate", as_create as Ref),
        ("_CFAttributedStringCreateCopy", as_copy as Ref),
        ("_CFAttributedStringCreateWithSubstring", as_part as Ref),
        ("_CFAttributedStringCreateMutable", as_create_mutable as Ref),
        ("_CFAttributedStringCreateMutableCopy", as_mutable_copy as Ref),
        ("_CFAttributedStringGetString", as_get_string as Ref),
        ("_CFAttributedStringGetLength", as_length as Ref),
        ("_CFAttributedStringGetAttributes", as_get_attributes as Ref),
        ("_CFAttributedStringGetAttribute", as_get_attribute as Ref),
        ("_CFAttributedStringReplaceString", as_replace as Ref),
        ("_CFAttributedStringReplaceAttributedString", as_replace_with as Ref),
        ("_CFAttributedStringSetAttributes", as_set as Ref),
        ("_CFAttributedStringSetAttribute", as_set_one as Ref),
        ("_CFAttributedStringRemoveAttribute", as_remove as Ref),
        ("_CFAttributedStringGetMutableString", as_mutable_string as Ref),
        ("_CFAttributedStringBeginEditing", as_begin as Ref),
        ("_CFAttributedStringEndEditing", as_end as Ref),
    ];
    for &(name, f) in all {
        syms.insert(name, f as usize);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: CfRange = CfRange { location: 0, length: 0 };
    fn styled(parts: &[(&str, f64)]) -> Id {
        kind("_ObuntuCTLine");
        let s = as_create_mutable(std::ptr::null(), 0);
        for (t, size) in parts {
            let d = send(class("NSMutableDictionary"), "dictionary", &[]);
            send(d, "setObject:forKey:", &[Box::into_raw(Box::new(CTFont::new("Helvetica", *size))) as usize, text("NSFont") as usize]);
            let p = as_create(std::ptr::null(), text(t), d);
            send(s, "appendAttributedString:", &[p as usize]);
        }
        s
    }
    fn lines(f: Ref) -> Vec<Id> {
        list(frame_lines(f) as Id)
    }

    #[test]
    fn a_line_has_a_run_for_each_style() {
        let l = line_create(styled(&[("Hello ", 12.0), ("wörld", 24.0)]));
        let runs = list(line_runs(l) as Id);
        assert_eq!(runs.len(), 2);
        assert_eq!((run_range(runs[1]).location, run_range(runs[1]).length, run_count(runs[1])), (6, 5, 5));
        let at = unsafe { std::slice::from_raw_parts(run_positions_at(runs[1]), 5) };
        let first = run_bounds(runs[0], ALL, std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut());
        assert!((at[0].x - first).abs() < 0.01, "it goes on where the first ends");
        let mut a = 0.0;
        let w = line_bounds(l, &mut a, std::ptr::null_mut(), std::ptr::null_mut());
        assert!(a > 15.0 && w > first * 2.0);
        assert_eq!(line_offset(l, 6, std::ptr::null_mut()), at[0].x);
        assert_eq!(line_index(l, CGPoint { x: at[2].x + 0.5, y: 0.0 }), 8);
        let cut = line_truncate(l, w * 0.6, 1, line_create(styled(&[("…", 12.0)])));
        assert!(line_bounds(cut, std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut()) <= w * 0.6 + 0.01);
        assert_eq!(line_range(cut).length, 11, "it stands for all of the text");
    }

    #[test]
    fn a_frame_breaks_text_into_lines_and_says_where_they_are() {
        let s = setter_create(styled(&[("Several words that need more than one line\nand a second paragraph", 14.0)]));
        let mut path = CGPath::new();
        path.add_rect(None, CGRect::new(10.0, 20.0, 120.0, 400.0));
        let f = frame_create(s, ALL, &path as *const CGPath as Ref, std::ptr::null());
        let all = lines(f);
        assert!(all.len() > 4, "{}", all.len());
        let total: isize = all.iter().map(|&l| line_range(l).length).sum();
        assert_eq!((total, frame_seen(f).length), (65, 65));
        let mut at = vec![CGPoint::default(); all.len()];
        frame_origins(f, ALL, at.as_mut_ptr());
        assert!(at[0].y > 380.0 && at[0].y < 400.0 && at.windows(2).all(|w| w[0].y > w[1].y));
        let mut fit = ALL;
        let size = frame_suggest(s, ALL, std::ptr::null(), CGSize { width: 120.0, height: f64::MAX }, &mut fit);
        assert!(size.width <= 120.0 && size.height > 60.0 && fit.length == 65);
        // The first line's end is where a typesetter would break it.
        assert_eq!(setter_break(s, 0, 120.0), line_range(all[0]).length);
        let short = frame_suggest(s, ALL, std::ptr::null(), CGSize { width: 120.0, height: 40.0 }, &mut fit);
        assert!(short.height <= 40.0 && fit.length < 65);
    }

    #[test]
    fn text_is_drawn_where_it_is_said_to_be() {
        let mut c = CGContext::new(200, 100);
        c.translate_ctm(0.0, 100.0);
        c.scale_ctm(1.0, -1.0);
        (c.text_x, c.text_y) = (10.0, 30.0);
        line_draw(line_create(styled(&[("HHH", 20.0)])), &mut c as *mut CGContext as *mut c_void);
        let inked: Vec<usize> = c.pixels().chunks_exact(800).enumerate().filter(|(_, r)| r.chunks_exact(4).any(|p| p[3] > 128)).map(|(y, _)| y).collect();
        // Its foot is 30 from the foot of the picture.
        assert!((69..=71).contains(inked.last().unwrap()) && (54..=58).contains(&inked[0]), "{inked:?}");
        assert!(c.pixels().chunks_exact(4).filter(|p| p[3] > 200).all(|p| p[0] < 20), "it is black");
    }

    #[test]
    fn a_paragraph_style_says_what_it_was_told() {
        kind("_ObuntuCTLine");
        if class("NSMutableParagraphStyle").is_null() {
            return; // It is AppKit's, whose own tests cover it.
        }
        let (a, h) = (2u8, 12.5f64);
        let s = style_create([Setting { which: ALIGNMENT, size: 1, value: &a as *const u8 as Ref }, Setting { which: 2, size: 8, value: &h as *const f64 as Ref }].as_ptr(), 2);
        let mut out = 0f64;
        assert!(style_get(s, 2, 8, &mut out as *mut f64 as *mut c_void) && out == 12.5);
    }
}
