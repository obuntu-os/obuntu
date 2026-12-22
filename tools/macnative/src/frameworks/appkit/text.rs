//! Text: NSString / NSAttributedString drawing (NSStringDrawing on CoreText),
//! NSParagraphStyle, NSTextInputContext (IME through Wayland text-input-v3).

use super::graphics;
use super::support::*;
use crate::frameworks::corefoundation::cf::{self, bridge};
use crate::frameworks::coregraphics::cg::context as cg;
use crate::frameworks::coregraphics::cg::geom::CGPoint;
use crate::frameworks::coretext::ct;
use crate::frameworks::objc;
use std::sync::Mutex;

// ---------------------------------------------------------------------------
// Attribute translation (AppKit keys → CoreText)

struct Run {
    text: String,
    font: cf::CFTypeRef,
    color: u64,
    bg: u64,
    underline: i64,
    strike: i64,
    para: u64,
}

fn default_font() -> cf::CFTypeRef {
    unsafe { send_f(class("NSFont"), "systemFontOfSize:", 12.0) as cf::CFTypeRef }
}

fn run_from_attrs(text_: String, attrs: u64) -> Run {
    let get = |k: &str| if attrs == 0 { 0 } else { bridge::dict_get(attrs as _, bridge::str_new(k, false)) as u64 };
    let font = get("NSFont");
    Run {
        text: text_,
        font: if font != 0 { font as cf::CFTypeRef } else { default_font() },
        color: get("NSColor"),
        bg: get("NSBackgroundColor"),
        underline: bridge::num_as_i64(get("NSUnderline") as _).unwrap_or(0),
        strike: bridge::num_as_i64(get("NSStrikethrough") as _).unwrap_or(0),
        para: get("NSParagraphStyle"),
    }
}

fn ct_line(run: &Run) -> cf::CFTypeRef {
    let s = bridge::str_new(&run.text, false);
    let color = if run.color != 0 { unsafe { objc::msg_send(run.color, "CGColor", &[]) } } else { super::graphics::label_cgcolor() };
    let fk = bridge::str_new("NSFont", false);
    let ck = bridge::str_new("NSColor", false);
    let d = bridge::dict_from(&[fk, ck], &[run.font, color as cf::CFTypeRef], false);
    let a = unsafe { ct::CFAttributedStringCreate(std::ptr::null(), s, d) };
    let line = unsafe { ct::CTLineCreateWithAttributedString(a) };
    for o in [s, fk, ck, d, a] {
        cf::release(o);
    }
    line
}

struct Metrics {
    width: f64,
    ascent: f64,
    descent: f64,
    leading: f64,
}
fn measure(run: &Run) -> Metrics {
    let line = ct_line(run);
    let (mut a, mut d, mut l) = (0.0, 0.0, 0.0);
    let w = unsafe { ct::CTLineGetTypographicBounds(line, &mut a, &mut d, &mut l) };
    cf::release(line);
    Metrics { width: w, ascent: a, descent: d, leading: l }
}

/// Runs of a string drawn with one attribute dictionary.
fn runs_for_string(s: u64, attrs: u64) -> Vec<Run> {
    vec![run_from_attrs(text(s), attrs)]
}

/// Runs of an NSAttributedString (effective ranges from attributesAtIndex:effectiveRange:).
fn runs_for_attributed(a: u64) -> Vec<Run> {
    let s = unsafe { objc::msg_send(a, "string", &[]) };
    let full = text(s);
    let units: Vec<u16> = full.encode_utf16().collect();
    let len = units.len() as u64;
    let mut out = Vec::new();
    let mut i = 0u64;
    while i < len {
        let mut range = [0u64; 2];
        let attrs = unsafe { objc::msg_send(a, "attributesAtIndex:effectiveRange:", &[i, range.as_mut_ptr() as u64]) };
        let end = if range[1] == 0 || range[0] + range[1] <= i { len } else { (range[0] + range[1]).min(len) };
        let piece = String::from_utf16_lossy(&units[i as usize..end as usize]);
        out.push(run_from_attrs(piece, attrs));
        i = end;
    }
    if out.is_empty() {
        out.push(run_from_attrs(String::new(), 0));
    }
    out
}

/// Line layout: split runs at newlines and wrap at `max_width` (word boundaries).
struct Line {
    pieces: Vec<(Run, Metrics)>,
    width: f64,
    ascent: f64,
    descent: f64,
    leading: f64,
}

fn layout(runs: Vec<Run>, max_width: Option<f64>) -> Vec<Line> {
    let mut lines: Vec<Line> = Vec::new();
    let mut cur = Line { pieces: Vec::new(), width: 0.0, ascent: 0.0, descent: 0.0, leading: 0.0 };
    let push_piece = |cur: &mut Line, r: Run| {
        let m = measure(&r);
        cur.width += m.width;
        cur.ascent = cur.ascent.max(m.ascent);
        cur.descent = cur.descent.max(m.descent);
        cur.leading = cur.leading.max(m.leading);
        cur.pieces.push((r, m));
    };
    for run in runs {
        let segments: Vec<&str> = run.text.split('\n').collect();
        for (si, seg) in segments.iter().enumerate() {
            if si > 0 {
                if cur.pieces.is_empty() {
                    let m = measure(&Run { text: " ".into(), font: run.font, color: 0, bg: 0, underline: 0, strike: 0, para: 0 });
                    cur.ascent = m.ascent;
                    cur.descent = m.descent;
                }
                lines.push(std::mem::replace(&mut cur, Line { pieces: Vec::new(), width: 0.0, ascent: 0.0, descent: 0.0, leading: 0.0 }));
            }
            let mk = |t: String| Run { text: t, font: run.font, color: run.color, bg: run.bg, underline: run.underline, strike: run.strike, para: run.para };
            match max_width {
                Some(maxw) if maxw > 0.0 => {
                    let mut word_buf = String::new();
                    for word in seg.split_inclusive(' ') {
                        let candidate = format!("{word_buf}{word}");
                        let w = measure(&mk(candidate.clone())).width;
                        if cur.width + w > maxw && (!cur.pieces.is_empty() || !word_buf.is_empty()) {
                            if !word_buf.is_empty() {
                                push_piece(&mut cur, mk(std::mem::take(&mut word_buf)));
                            }
                            lines.push(std::mem::replace(&mut cur, Line { pieces: Vec::new(), width: 0.0, ascent: 0.0, descent: 0.0, leading: 0.0 }));
                            word_buf = word.to_string();
                        } else {
                            word_buf = candidate;
                        }
                    }
                    if !word_buf.is_empty() {
                        push_piece(&mut cur, mk(word_buf));
                    }
                }
                _ => {
                    if !seg.is_empty() {
                        push_piece(&mut cur, mk(seg.to_string()));
                    }
                }
            }
        }
    }
    if !cur.pieces.is_empty() || lines.is_empty() {
        if cur.pieces.is_empty() {
            let m = measure(&Run { text: " ".into(), font: default_font(), color: 0, bg: 0, underline: 0, strike: 0, para: 0 });
            cur.ascent = m.ascent;
            cur.descent = m.descent;
        }
        lines.push(cur);
    }
    lines
}

fn total_size(lines: &[Line]) -> NSSize {
    let w = lines.iter().map(|l| l.width).fold(0.0, f64::max);
    let h: f64 = lines.iter().map(|l| l.ascent + l.descent + l.leading).sum();
    size(w.ceil(), h.ceil())
}

fn alignment_of(lines: &[Line]) -> i64 {
    let para = lines.iter().flat_map(|l| l.pieces.iter()).map(|(r, _)| r.para).find(|p| *p != 0).unwrap_or(0);
    if para == 0 {
        return 4; // natural
    }
    unsafe { objc::msg_send(para, "alignment", &[]) as i64 }
}

/// Draw laid-out lines into the current context inside `r` (top of `r` = first line).
fn draw_lines(lines: &[Line], r: NSRect, clip: bool) {
    let ctx = graphics::current_cg();
    if ctx.is_null() {
        return;
    }
    let flipped = graphics::current_flipped();
    let align = alignment_of(lines);
    unsafe { cg::CGContextSaveGState(ctx) };
    if clip {
        unsafe { cg::CGContextClipToRect(ctx, r) };
    }
    let mut offset = 0.0;
    for line in lines {
        offset += line.ascent;
        let baseline_y = if flipped { r.origin.y + offset } else { r.origin.y + r.size.height - offset };
        let free = (r.size.width - line.width).max(0.0);
        let mut x = r.origin.x
            + match align {
                1 => free,       // right
                2 => free / 2.0, // center
                _ => 0.0,
            };
        for (run, m) in &line.pieces {
            if run.bg != 0 {
                let [br, bg, bb, ba] = super::graphics::rgba_of(run.bg);
                let top = if flipped { baseline_y - m.ascent } else { baseline_y - m.descent };
                unsafe {
                    cg::CGContextSetRGBFillColor(ctx, br, bg, bb, ba);
                    cg::CGContextFillRect(ctx, rect(x, top, m.width, m.ascent + m.descent));
                }
            }
            let l = ct_line(run);
            unsafe {
                cg::CGContextSetTextPosition(ctx, x, baseline_y);
                ct::CTLineDraw(l, ctx);
            }
            cf::release(l);
            if run.underline != 0 || run.strike != 0 {
                let [cr, cg_, cb, ca] = if run.color != 0 { super::graphics::rgba_of(run.color) } else { super::graphics::rgba_of(super::graphics::label_color()) };
                unsafe { cg::CGContextSetRGBFillColor(ctx, cr, cg_, cb, ca) };
                let dir = if flipped { 1.0 } else { -1.0 };
                if run.underline != 0 {
                    unsafe { cg::CGContextFillRect(ctx, rect(x, baseline_y + dir * (m.descent * 0.5).max(1.0) - 0.5, m.width, 1.0)) };
                }
                if run.strike != 0 {
                    unsafe { cg::CGContextFillRect(ctx, rect(x, baseline_y - dir * m.ascent * 0.35 - 0.5, m.width, 1.0)) };
                }
            }
            x += m.width;
        }
        offset += line.descent + line.leading;
    }
    unsafe { cg::CGContextRestoreGState(ctx) };
}

fn draw_at(lines: Vec<Line>, p: NSPoint) {
    let sz = total_size(&lines);
    draw_lines(&lines, rect(p.x, p.y, sz.width.max(1.0), sz.height), false);
}

/// Measure a plain Rust string with optional NSFont and optional wrap width.
pub(super) fn measure_text(s: &str, font: u64, max_width: Option<f64>) -> NSSize {
    if s.is_empty() {
        let m = measure(&Run { text: " ".into(), font: if font != 0 { font as cf::CFTypeRef } else { default_font() }, color: 0, bg: 0, underline: 0, strike: 0, para: 0 });
        return size(0.0, (m.ascent + m.descent + m.leading).ceil());
    }
    let run = Run {
        text: s.to_string(),
        font: if font != 0 { font as cf::CFTypeRef } else { default_font() },
        color: 0,
        bg: 0,
        underline: 0,
        strike: 0,
        para: 0,
    };
    total_size(&layout(vec![run], max_width))
}

/// Render a plain Rust string inside `r` using the current AppKit CGContext, optional NSFont, and optional NSColor.
pub(super) fn draw_text_in(s: &str, r: NSRect, font: u64, color: u64) {
    draw_text_aligned(s, r, font, color, 4, false, false);
}

/// Render a plain Rust string inside `r` with explicit alignment (`0`/`4` left, `1` right, `2` center),
/// optional single-line mode, and optional vertical centering.
pub(super) fn draw_text_aligned(s: &str, r: NSRect, font: u64, color: u64, align: i64, single_line: bool, v_center: bool) {
    if s.is_empty() || r.size.width <= 0.0 || r.size.height <= 0.0 {
        return;
    }
    let para = if align == 1 || align == 2 {
        let p = unsafe { objc::msg_send(class("NSMutableParagraphStyle"), "new", &[]) };
        if p != 0 {
            unsafe { objc::msg_send(p, "setAlignment:", &[align as u64]) };
            objc::push_autorelease(p);
        }
        p
    } else {
        0
    };
    let clean = if single_line { s.lines().next().unwrap_or(s) } else { s };
    let run = Run {
        text: clean.to_string(),
        font: if font != 0 { font as cf::CFTypeRef } else { default_font() },
        color,
        bg: 0,
        underline: 0,
        strike: 0,
        para,
    };
    let lines = layout(vec![run], if single_line { None } else { Some(r.size.width) });
    let mut dst = r;
    if v_center {
        let sz = total_size(&lines);
        if sz.height < r.size.height {
            let pad = (r.size.height - sz.height) * 0.5;
            if graphics::current_flipped() {
                dst.origin.y += pad;
                dst.size.height = sz.height;
            } else {
                dst.origin.y += pad;
                dst.size.height = sz.height;
            }
        }
    }
    draw_lines(&lines, dst, true);
}

// NSString (NSStringDrawing)
unsafe extern "C" fn s_size(this: u64, _: u64, attrs: u64) -> NSSize { total_size(&layout(runs_for_string(this, attrs), None)) }
unsafe extern "C" fn s_draw_at(this: u64, _: u64, p: NSPoint, attrs: u64) { draw_at(layout(runs_for_string(this, attrs), None), p) }
unsafe extern "C" fn s_draw_in(this: u64, _: u64, r: NSRect, attrs: u64) { draw_lines(&layout(runs_for_string(this, attrs), Some(r.size.width)), r, true) }
unsafe extern "C" fn s_bounding(this: u64, _: u64, sz: NSSize, opts: u64, attrs: u64, _ctx: u64) -> NSRect {
    let wrap = opts & 1 != 0 && sz.width > 0.0;
    let s = total_size(&layout(runs_for_string(this, attrs), if wrap { Some(sz.width) } else { None }));
    rect(0.0, 0.0, s.width, s.height)
}
unsafe extern "C" fn s_draw_with(this: u64, _: u64, r: NSRect, opts: u64, attrs: u64, _ctx: u64) {
    let wrap = opts & 1 != 0;
    draw_lines(&layout(runs_for_string(this, attrs), if wrap { Some(r.size.width) } else { None }), r, opts & 1 != 0)
}
// NSAttributedString
unsafe extern "C" fn a_size(this: u64, _: u64) -> NSSize { total_size(&layout(runs_for_attributed(this), None)) }
unsafe extern "C" fn a_draw_at(this: u64, _: u64, p: NSPoint) { draw_at(layout(runs_for_attributed(this), None), p) }
unsafe extern "C" fn a_draw_in(this: u64, _: u64, r: NSRect) { draw_lines(&layout(runs_for_attributed(this), Some(r.size.width)), r, true) }
unsafe extern "C" fn a_bounding(this: u64, _: u64, sz: NSSize, opts: u64, _ctx: u64) -> NSRect {
    let wrap = opts & 1 != 0 && sz.width > 0.0;
    let s = total_size(&layout(runs_for_attributed(this), if wrap { Some(sz.width) } else { None }));
    rect(0.0, 0.0, s.width, s.height)
}
unsafe extern "C" fn a_draw_with(this: u64, _: u64, r: NSRect, opts: u64, _ctx: u64) {
    let wrap = opts & 1 != 0;
    draw_lines(&layout(runs_for_attributed(this), if wrap { Some(r.size.width) } else { None }), r, wrap)
}

// ---------------------------------------------------------------------------
// NSParagraphStyle

#[derive(Clone, Default)]
pub struct ParaState {
    alignment: i64,
    line_break: i64,
    line_spacing: f64,
    paragraph_spacing: f64,
    paragraph_spacing_before: f64,
    head_indent: f64,
    tail_indent: f64,
    first_line_head_indent: f64,
    min_line_height: f64,
    max_line_height: f64,
    line_height_multiple: f64,
    writing_direction: i64,
    default_tab_interval: f64,
    hyphenation: f32,
    tightening: bool,
    tab_stops: u64,
    strategy: u64,
}
fn ps(obj: u64) -> Option<&'static mut ParaState> {
    let s = st_of::<ParaState>(obj, "NSParagraphStyle")?;
    Some(s)
}
fn new_para(cls: &str, from: Option<ParaState>) -> u64 {
    let o = unsafe { objc::msg_send(class(cls), "alloc", &[]) };
    if let Some(s) = ps(o) {
        *s = from.unwrap_or(ParaState { alignment: 4, writing_direction: -1, ..Default::default() });
    }
    o
}
unsafe extern "C" fn p_default(_: u64, _: u64) -> u64 {
    static D: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    *D.get_or_init(|| new_para("NSParagraphStyle", None))
}
unsafe extern "C" fn p_init(this: u64, _: u64) -> u64 {
    if let Some(s) = ps(this) {
        *s = ParaState { alignment: 4, writing_direction: -1, ..Default::default() };
    }
    this
}
unsafe extern "C" fn p_copy(this: u64, _: u64, _: u64) -> u64 { new_para("NSParagraphStyle", ps(this).map(|s| s.clone())) }
unsafe extern "C" fn p_mcopy(this: u64, _: u64, _: u64) -> u64 { new_para("NSMutableParagraphStyle", ps(this).map(|s| s.clone())) }
unsafe extern "C" fn p_set_style(this: u64, _: u64, other: u64) {
    let o = ps(other).map(|s| s.clone());
    if let (Some(s), Some(o)) = (ps(this), o) {
        *s = o;
    }
}
macro_rules! para_f64 {
    ($get:ident, $set:ident, $field:ident) => {
        unsafe extern "C" fn $get(this: u64, _: u64) -> f64 { ps(this).map(|s| s.$field).unwrap_or(0.0) }
        unsafe extern "C" fn $set(this: u64, _: u64, v: f64) {
            if let Some(s) = ps(this) {
                s.$field = v;
            }
        }
    };
}
macro_rules! para_i64 {
    ($get:ident, $set:ident, $field:ident) => {
        unsafe extern "C" fn $get(this: u64, _: u64) -> i64 { ps(this).map(|s| s.$field).unwrap_or(0) }
        unsafe extern "C" fn $set(this: u64, _: u64, v: i64) {
            if let Some(s) = ps(this) {
                s.$field = v;
            }
        }
    };
}
para_i64!(p_align, p_set_align, alignment);
para_i64!(p_break, p_set_break, line_break);
para_i64!(p_dir, p_set_dir, writing_direction);
para_f64!(p_spacing, p_set_spacing, line_spacing);
para_f64!(p_pspacing, p_set_pspacing, paragraph_spacing);
para_f64!(p_pspacing_b, p_set_pspacing_b, paragraph_spacing_before);
para_f64!(p_head, p_set_head, head_indent);
para_f64!(p_tail, p_set_tail, tail_indent);
para_f64!(p_first, p_set_first, first_line_head_indent);
para_f64!(p_minh, p_set_minh, min_line_height);
para_f64!(p_maxh, p_set_maxh, max_line_height);
para_f64!(p_mult, p_set_mult, line_height_multiple);
para_f64!(p_tab_int, p_set_tab_int, default_tab_interval);
unsafe extern "C" fn p_hyph(this: u64, _: u64) -> f32 { ps(this).map(|s| s.hyphenation).unwrap_or(0.0) }
unsafe extern "C" fn p_set_hyph(this: u64, _: u64, v: f32) {
    if let Some(s) = ps(this) {
        s.hyphenation = v;
    }
}
unsafe extern "C" fn p_tight(this: u64, _: u64) -> u64 { yes(ps(this).map(|s| s.tightening).unwrap_or(false)) }
unsafe extern "C" fn p_set_tight(this: u64, _: u64, v: u64) {
    if let Some(s) = ps(this) {
        s.tightening = v & 0xff != 0;
    }
}
unsafe extern "C" fn p_tabs(this: u64, _: u64) -> u64 {
    let t = ps(this).map(|s| s.tab_stops).unwrap_or(0);
    if t != 0 { t } else { empty_array() }
}
unsafe extern "C" fn p_set_tabs(this: u64, _: u64, v: u64) {
    let v = if v != 0 { unsafe { objc::msg_send(v, "copy", &[]) } } else { 0 };
    if let Some(s) = ps(this) {
        s.tab_stops = v;
    }
}
unsafe extern "C" fn p_strategy(this: u64, _: u64) -> u64 { ps(this).map(|s| s.strategy).unwrap_or(0) }
unsafe extern "C" fn p_set_strategy(this: u64, _: u64, v: u64) {
    if let Some(s) = ps(this) {
        s.strategy = v;
    }
}
unsafe extern "C" fn p_default_dir(_: u64, _: u64, _lang: u64) -> i64 { 0 }

// ---------------------------------------------------------------------------
// NSTextInputContext

#[derive(Default)]
pub struct InputState {
    client: u64,
    active: bool,
    accepts_glyph_info: bool,
    allowed_sources: u64,
}
static CURRENT: Mutex<u64> = Mutex::new(0);
static CONTEXTS: Mutex<Vec<(u64, u64)>> = Mutex::new(Vec::new());

/// The input context a view gets from -[NSView inputContext].
pub fn input_context_for(view: u64) -> u64 {
    let mut g = CONTEXTS.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((_, c)) = g.iter().find(|(v, _)| *v == view) {
        return *c;
    }
    let c = unsafe { objc::msg_send(class("NSTextInputContext"), "alloc", &[]) };
    let c = unsafe { objc::msg_send(c, "initWithClient:", &[view]) };
    g.push((view, c));
    c
}
pub fn forget_view(view: u64) {
    let c = {
        let mut g = CONTEXTS.lock().unwrap_or_else(|e| e.into_inner());
        let i = g.iter().position(|(v, _)| *v == view);
        i.map(|i| g.remove(i).1)
    };
    if let Some(c) = c {
        if *CURRENT.lock().unwrap_or_else(|e| e.into_inner()) == c {
            *CURRENT.lock().unwrap_or_else(|e| e.into_inner()) = 0;
        }
        release_obj(c);
    }
}
pub fn current_client() -> u64 {
    let c = *CURRENT.lock().unwrap_or_else(|e| e.into_inner());
    st_get::<InputState>(c).map(|s| s.client).unwrap_or(0)
}
fn is_(obj: u64) -> Option<&'static mut InputState> {
    st_of::<InputState>(obj, "NSTextInputContext")
}
unsafe extern "C" fn t_current(_: u64, _: u64) -> u64 { *CURRENT.lock().unwrap_or_else(|e| e.into_inner()) }
unsafe extern "C" fn t_init(this: u64, _: u64, client: u64) -> u64 {
    if let Some(s) = is_(this) {
        s.client = client;
    }
    this
}
unsafe extern "C" fn t_client(this: u64, _: u64) -> u64 { is_(this).map(|s| s.client).unwrap_or(0) }
unsafe extern "C" fn t_activate(this: u64, _: u64) {
    let old = std::mem::replace(&mut *CURRENT.lock().unwrap_or_else(|e| e.into_inner()), this);
    if old != 0 && old != this {
        if let Some(s) = is_(old) {
            s.active = false;
        }
    }
    if let Some(s) = is_(this) {
        s.active = true;
    }
    super::wayland::text_input_enable(true);
    unsafe { t_invalidate(this, 0) };
}
unsafe extern "C" fn t_deactivate(this: u64, _: u64) {
    if let Some(s) = is_(this) {
        s.active = false;
    }
    let mut g = CURRENT.lock().unwrap_or_else(|e| e.into_inner());
    if *g == this {
        *g = 0;
        drop(g);
        super::wayland::text_input_enable(false);
    }
}
unsafe extern "C" fn t_handle(this: u64, _: u64, ev: u64) -> u64 {
    let client = is_(this).map(|s| s.client).unwrap_or(0);
    let Some(e) = super::event::get(ev) else { return 0 };
    if e.ty != super::event::KEY_DOWN || client == 0 {
        return 0;
    }
    // While the compositor's input method composes, it owns the key (preedit/commit
    // arrive through text-input-v3).
    if super::wayland::text_input_composing() {
        return 1;
    }
    super::view::interpret_key(client, ev);
    1
}
unsafe extern "C" fn t_discard(_: u64, _: u64) { super::wayland::text_input_reset() }
unsafe extern "C" fn t_invalidate(this: u64, _: u64) {
    let client = is_(this).map(|s| s.client).unwrap_or(0);
    if client == 0 || !responds(client, "firstRectForCharacterRange:actualRange:") {
        return;
    }
    let sel_range: [u64; 2] = if responds(client, "selectedRange") {
        let f: extern "C" fn(u64, u64) -> [u64; 2] = unsafe { std::mem::transmute(objc::resolve("_objc_msgSend").unwrap_or(0)) };
        f(client, objc::selector("selectedRange"))
    } else {
        [0, 0]
    };
    // firstRectForCharacterRange:actualRange: returns screen coordinates.
    let f: extern "C" fn(u64, u64, u64, u64, u64) -> NSRect = unsafe { std::mem::transmute(objc::resolve("_objc_msgSend_stret").unwrap_or(0)) };
    let r = f(client, objc::selector("firstRectForCharacterRange:actualRange:"), sel_range[0], sel_range[1], 0);
    let win = unsafe { objc::msg_send(client, "window", &[]) };
    if win == 0 {
        return;
    }
    let wf = super::window::frame_of(win);
    let local_x = r.origin.x - wf.origin.x;
    let local_y_top = wf.size.height - (r.origin.y - wf.origin.y) - r.size.height;
    super::wayland::text_input_cursor(super::window::surface_of(win), local_x, local_y_top, r.size.width, r.size.height);
}
unsafe extern "C" fn t_accepts(this: u64, _: u64) -> u64 { yes(is_(this).map(|s| s.accepts_glyph_info).unwrap_or(false)) }
unsafe extern "C" fn t_set_accepts(this: u64, _: u64, f: u64) {
    if let Some(s) = is_(this) {
        s.accepts_glyph_info = f & 0xff != 0;
    }
}
unsafe extern "C" fn t_allowed(this: u64, _: u64) -> u64 { is_(this).map(|s| s.allowed_sources).unwrap_or(0) }
unsafe extern "C" fn t_set_allowed(this: u64, _: u64, v: u64) {
    retain_obj(v);
    if let Some(s) = is_(this) {
        s.allowed_sources = v;
    }
}

pub fn register() {
    let nsstring = class("NSString");
    for (sel, f, t) in [
        ("sizeWithAttributes:", s_size as *const (), "{CGSize=dd}@:@"),
        ("drawAtPoint:withAttributes:", s_draw_at as *const (), "v@:{CGPoint=dd}@"),
        ("drawInRect:withAttributes:", s_draw_in as *const (), "v@:{CGRect=dddd}@"),
        ("boundingRectWithSize:options:attributes:context:", s_bounding as *const (), "{CGRect=dddd}@:{CGSize=dd}q@@"),
        ("drawWithRect:options:attributes:context:", s_draw_with as *const (), "v@:{CGRect=dddd}q@@"),
    ] {
        objc::add_method(nsstring, sel, f as u64, t, false);
    }
    let attributed = class("NSAttributedString");
    for (sel, f, t) in [
        ("size", a_size as *const (), "{CGSize=dd}@:"),
        ("drawAtPoint:", a_draw_at as *const (), "v@:{CGPoint=dd}"),
        ("drawInRect:", a_draw_in as *const (), "v@:{CGRect=dddd}"),
        ("boundingRectWithSize:options:context:", a_bounding as *const (), "{CGRect=dddd}@:{CGSize=dd}q@"),
        ("drawWithRect:options:context:", a_draw_with as *const (), "v@:{CGRect=dddd}q@"),
    ] {
        objc::add_method(attributed, sel, f as u64, t, false);
    }

    let _ = root("NSParagraphStyle")
        .meta("defaultParagraphStyle", p_default as *const (), "@@:")
        .meta("defaultWritingDirectionForLanguage:", p_default_dir as *const (), "q@:@")
        .inst("init", p_init as *const (), "@@:")
        .inst("copyWithZone:", p_copy as *const (), "@@:^v")
        .inst("mutableCopyWithZone:", p_mcopy as *const (), "@@:^v")
        .inst("alignment", p_align as *const (), "q@:")
        .inst("lineBreakMode", p_break as *const (), "Q@:")
        .inst("baseWritingDirection", p_dir as *const (), "q@:")
        .inst("lineSpacing", p_spacing as *const (), "d@:")
        .inst("paragraphSpacing", p_pspacing as *const (), "d@:")
        .inst("paragraphSpacingBefore", p_pspacing_b as *const (), "d@:")
        .inst("headIndent", p_head as *const (), "d@:")
        .inst("tailIndent", p_tail as *const (), "d@:")
        .inst("firstLineHeadIndent", p_first as *const (), "d@:")
        .inst("minimumLineHeight", p_minh as *const (), "d@:")
        .inst("maximumLineHeight", p_maxh as *const (), "d@:")
        .inst("lineHeightMultiple", p_mult as *const (), "d@:")
        .inst("defaultTabInterval", p_tab_int as *const (), "d@:")
        .inst("hyphenationFactor", p_hyph as *const (), "f@:")
        .inst("allowsDefaultTighteningForTruncation", p_tight as *const (), "B@:")
        .inst("tabStops", p_tabs as *const (), "@@:")
        .inst("lineBreakStrategy", p_strategy as *const (), "Q@:");
    let _ = sub("NSMutableParagraphStyle", "NSParagraphStyle")
        .inst("setParagraphStyle:", p_set_style as *const (), "v@:@")
        .inst("setAlignment:", p_set_align as *const (), "v@:q")
        .inst("setLineBreakMode:", p_set_break as *const (), "v@:Q")
        .inst("setBaseWritingDirection:", p_set_dir as *const (), "v@:q")
        .inst("setLineSpacing:", p_set_spacing as *const (), "v@:d")
        .inst("setParagraphSpacing:", p_set_pspacing as *const (), "v@:d")
        .inst("setParagraphSpacingBefore:", p_set_pspacing_b as *const (), "v@:d")
        .inst("setHeadIndent:", p_set_head as *const (), "v@:d")
        .inst("setTailIndent:", p_set_tail as *const (), "v@:d")
        .inst("setFirstLineHeadIndent:", p_set_first as *const (), "v@:d")
        .inst("setMinimumLineHeight:", p_set_minh as *const (), "v@:d")
        .inst("setMaximumLineHeight:", p_set_maxh as *const (), "v@:d")
        .inst("setLineHeightMultiple:", p_set_mult as *const (), "v@:d")
        .inst("setDefaultTabInterval:", p_set_tab_int as *const (), "v@:d")
        .inst("setHyphenationFactor:", p_set_hyph as *const (), "v@:f")
        .inst("setAllowsDefaultTighteningForTruncation:", p_set_tight as *const (), "v@:B")
        .inst("setTabStops:", p_set_tabs as *const (), "v@:@")
        .inst("setLineBreakStrategy:", p_set_strategy as *const (), "v@:Q");

    let _ = root("NSTextInputContext")
        .meta("currentInputContext", t_current as *const (), "@@:")
        .inst("initWithClient:", t_init as *const (), "@@:@")
        .inst("client", t_client as *const (), "@@:")
        .inst("activate", t_activate as *const (), "v@:")
        .inst("deactivate", t_deactivate as *const (), "v@:")
        .inst("handleEvent:", t_handle as *const (), "B@:@")
        .inst("discardMarkedText", t_discard as *const (), "v@:")
        .inst("invalidateCharacterCoordinates", t_invalidate as *const (), "v@:")
        .inst("acceptsGlyphInfo", t_accepts as *const (), "B@:")
        .inst("setAcceptsGlyphInfo:", t_set_accepts as *const (), "v@:B")
        .inst("allowedInputSourceLocales", t_allowed as *const (), "@@:")
        .inst("setAllowedInputSourceLocales:", t_set_allowed as *const (), "v@:@");

    let _ = root("NSSpellChecker")
        .meta("sharedSpellChecker", sp_shared as *const (), "@@:")
        .meta("sharedSpellCheckerExists", sp_exists as *const (), "B@:")
        .meta("uniqueSpellDocumentTag", sp_unique_tag as *const (), "q@:")
        .meta("isAutomaticTextReplacementEnabled", ret_no as *const (), "B@:")
        .meta("isAutomaticSpellingCorrectionEnabled", ret_no as *const (), "B@:")
        .meta("isAutomaticQuoteSubstitutionEnabled", ret_no as *const (), "B@:")
        .meta("isAutomaticDashSubstitutionEnabled", ret_no as *const (), "B@:")
        .meta("isAutomaticPeriodSubstitutionEnabled", ret_no as *const (), "B@:")
        .meta("isAutomaticTextCompletionEnabled", ret_no as *const (), "B@:")
        .meta("isAutomaticInlinePredictionEnabled", ret_no as *const (), "B@:")
        .inst("availableLanguages", sp_avail_langs as *const (), "@@:")
        .inst("userPreferredLanguages", sp_avail_langs as *const (), "@@:")
        .inst("language", sp_lang as *const (), "@@:")
        .inst("setLanguage:", sp_set_lang as *const (), "B@:@")
        .inst("automaticallyIdentifiesLanguages", sp_auto_lang as *const (), "B@:")
        .inst("setAutomaticallyIdentifiesLanguages:", sp_set_auto_lang as *const (), "v@:B")
        .inst("checkSpellingOfString:startingAt:", sp_check2 as *const (), "{_NSRange=QQ}@:@q")
        .inst("checkSpellingOfString:startingAt:language:wrap:inSpellDocumentWithTag:wordCount:", sp_check6 as *const (), "{_NSRange=QQ}@:@q@Bq^q")
        .inst("guessesForWordRange:inString:language:inSpellDocumentWithTag:", sp_guesses as *const (), "@@:{_NSRange=QQ}@@q")
        .inst("learnWord:", sp_learn as *const (), "v@:@")
        .inst("unlearnWord:", sp_unlearn as *const (), "v@:@")
        .inst("hasLearnedWord:", sp_has_learned as *const (), "B@:@")
        .inst("ignoreWord:inSpellDocumentWithTag:", sp_ignore as *const (), "v@:@q")
        .inst("ignoredWordsInSpellDocumentWithTag:", sp_ignored as *const (), "@@:q")
        .inst("setIgnoredWords:inSpellDocumentWithTag:", sp_set_ignored as *const (), "v@:@q")
        .inst("closeSpellDocumentWithTag:", sp_close_doc as *const (), "v@:q")
        .inst("dismissCorrectionIndicatorForView:", sp_nop1 as *const (), "v@:@")
        .inst("recordResponse:toCorrection:forWord:language:inSpellDocumentWithTag:", sp_nop5 as *const (), "v@:q@@@q")
        .inst("updateSpellingPanelWithMisspelledWord:", sp_nop1 as *const (), "v@:@")
        .inst("setWordFieldStringValue:", sp_nop1 as *const (), "v@:@")
        .inst("spellingPanel", ret_zero as *const (), "@@:")
        .inst("showCorrectionIndicatorOfType:primaryString:alternativeStrings:forStringInRect:view:completionHandler:", sp_show_corr as *const (), "v@:q@@{CGRect=dddd}@@?");
}

unsafe extern "C" fn sp_nop1(_: u64, _: u64, _: u64) {}
unsafe extern "C" fn sp_nop5(_: u64, _: u64, _: i64, _: u64, _: u64, _: u64, _: i64) {}
unsafe extern "C" fn sp_show_corr(_: u64, _: u64, _: i64, _: u64, _: u64, _: NSRect, _: u64, comp: u64) {
    if comp != 0 {
        crate::frameworks::blocks::invoke_args(comp as *mut u8, &[0]);
    }
}

#[repr(C)]
#[derive(Clone, Copy)]
struct SpRange { loc: u64, len: u64 }

struct SpellState {
    lang: String,
    auto_lang: bool,
    learned: std::collections::HashSet<String>,
    ignored: std::collections::HashMap<i64, std::collections::HashSet<String>>,
    dict: Option<std::collections::HashSet<String>>,
}

static SPELL_OBJ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static SPELL_TAG: std::sync::atomic::AtomicI64 = std::sync::atomic::AtomicI64::new(1);
static SPELL_STATE: std::sync::LazyLock<std::sync::Mutex<SpellState>> = std::sync::LazyLock::new(|| {
    std::sync::Mutex::new(SpellState {
        lang: std::env::var("LANG").ok().and_then(|l| l.split('.').next().map(|s| s.to_string())).filter(|s| !s.is_empty() && s != "C" && s != "POSIX").unwrap_or_else(|| "en_US".to_string()),
        auto_lang: true,
        learned: std::collections::HashSet::new(),
        ignored: std::collections::HashMap::new(),
        dict: None,
    })
});

fn ensure_dict(st: &mut SpellState) {
    if st.dict.is_some() {
        return;
    }
    let mut words = std::collections::HashSet::new();
    for p in ["/usr/share/dict/words", "/usr/share/dict/american-english", "/usr/share/dict/british-english"] {
        if let Ok(s) = std::fs::read_to_string(p) {
            for w in s.lines() {
                words.insert(w.to_ascii_lowercase());
            }
            break;
        }
    }
    st.dict = Some(words);
}

unsafe extern "C" fn sp_shared(cls: u64, _: u64) -> u64 {
    let cur = SPELL_OBJ.load(std::sync::atomic::Ordering::Acquire);
    if cur != 0 {
        return cur;
    }
    let o = objc::msg_send(cls, "alloc", &[]);
    let o = objc::msg_send(o, "init", &[]);
    SPELL_OBJ.store(o, std::sync::atomic::Ordering::Release);
    o
}
unsafe extern "C" fn sp_exists(_: u64, _: u64) -> u8 {
    u8::from(SPELL_OBJ.load(std::sync::atomic::Ordering::Acquire) != 0)
}
unsafe extern "C" fn sp_unique_tag(_: u64, _: u64) -> i64 {
    SPELL_TAG.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}
unsafe extern "C" fn sp_avail_langs(_: u64, _: u64) -> u64 {
    let lang = SPELL_STATE.lock().unwrap_or_else(|e| e.into_inner()).lang.clone();
    let arr = [ns(&lang), ns("en_US"), ns("en_GB")];
    objc::msg_send(class("NSArray"), "arrayWithObjects:count:", &[arr.as_ptr() as u64, arr.len() as u64])
}
unsafe extern "C" fn sp_lang(_: u64, _: u64) -> u64 {
    let l = SPELL_STATE.lock().unwrap_or_else(|e| e.into_inner()).lang.clone();
    ns(&l)
}
unsafe extern "C" fn sp_set_lang(_: u64, _: u64, l: u64) -> u8 {
    let s = text(l);
    if s.is_empty() { return 0; }
    SPELL_STATE.lock().unwrap_or_else(|e| e.into_inner()).lang = s;
    1
}
unsafe extern "C" fn sp_auto_lang(_: u64, _: u64) -> u8 {
    u8::from(SPELL_STATE.lock().unwrap_or_else(|e| e.into_inner()).auto_lang)
}
unsafe extern "C" fn sp_set_auto_lang(_: u64, _: u64, v: u8) {
    SPELL_STATE.lock().unwrap_or_else(|e| e.into_inner()).auto_lang = v != 0;
}
unsafe extern "C" fn sp_check2(this: u64, _: u64, s: u64, start: i64) -> SpRange {
    sp_check6(this, 0, s, start, 0, 0, 0, std::ptr::null_mut())
}
unsafe extern "C" fn sp_check6(_: u64, _: u64, s: u64, start: i64, _lang: u64, _wrap: u8, tag: i64, word_count: *mut i64) -> SpRange {
    let str_val = text(s);
    let mut st = SPELL_STATE.lock().unwrap_or_else(|e| e.into_inner());
    ensure_dict(&mut st);
    let dict = st.dict.as_ref().unwrap();
    let start_idx = start.max(0) as usize;
    let mut words_seen = 0i64;
    let chars: Vec<(usize, char)> = str_val.char_indices().collect();
    let mut i = 0usize;
    let mut bad = SpRange { loc: u64::MAX, len: 0 }; // NSNotFound
    while i < chars.len() {
        while i < chars.len() && !chars[i].1.is_alphabetic() { i += 1; }
        let ws = i;
        while i < chars.len() && (chars[i].1.is_alphabetic() || chars[i].1 == '\'') { i += 1; }
        if i > ws {
            words_seen += 1;
            if ws >= start_idx && bad.loc == u64::MAX && !dict.is_empty() {
                let b0 = chars[ws].0;
                let b1 = if i < chars.len() { chars[i].0 } else { str_val.len() };
                let word = str_val[b0..b1].to_ascii_lowercase();
                let ok = dict.contains(&word)
                    || st.learned.contains(&word)
                    || st.ignored.get(&tag).map(|m| m.contains(&word)).unwrap_or(false);
                if !ok {
                    bad = SpRange { loc: ws as u64, len: (i - ws) as u64 };
                }
            }
        }
    }
    if !word_count.is_null() {
        *word_count = words_seen;
    }
    bad
}
unsafe extern "C" fn sp_guesses(_: u64, _: u64, _r: SpRange, _s: u64, _lang: u64, _tag: i64) -> u64 {
    objc::msg_send(class("NSArray"), "array", &[])
}
unsafe extern "C" fn sp_learn(_: u64, _: u64, w: u64) {
    SPELL_STATE.lock().unwrap_or_else(|e| e.into_inner()).learned.insert(text(w).to_ascii_lowercase());
}
unsafe extern "C" fn sp_unlearn(_: u64, _: u64, w: u64) {
    SPELL_STATE.lock().unwrap_or_else(|e| e.into_inner()).learned.remove(&text(w).to_ascii_lowercase());
}
unsafe extern "C" fn sp_has_learned(_: u64, _: u64, w: u64) -> u8 {
    u8::from(SPELL_STATE.lock().unwrap_or_else(|e| e.into_inner()).learned.contains(&text(w).to_ascii_lowercase()))
}
unsafe extern "C" fn sp_ignore(_: u64, _: u64, w: u64, tag: i64) {
    SPELL_STATE.lock().unwrap_or_else(|e| e.into_inner()).ignored.entry(tag).or_default().insert(text(w).to_ascii_lowercase());
}
unsafe extern "C" fn sp_ignored(_: u64, _: u64, tag: i64) -> u64 {
    let words: Vec<u64> = SPELL_STATE
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .ignored
        .get(&tag)
        .map(|s| s.iter().map(|w| ns(w)).collect())
        .unwrap_or_default();
    objc::msg_send(class("NSArray"), "arrayWithObjects:count:", &[words.as_ptr() as u64, words.len() as u64])
}
unsafe extern "C" fn sp_set_ignored(_: u64, _: u64, arr: u64, tag: i64) {
    let mut set = std::collections::HashSet::new();
    if arr != 0 {
        let n = objc::msg_send(arr, "count", &[]);
        for i in 0..n {
            let w = objc::msg_send(arr, "objectAtIndex:", &[i]);
            set.insert(text(w).to_ascii_lowercase());
        }
    }
    SPELL_STATE.lock().unwrap_or_else(|e| e.into_inner()).ignored.insert(tag, set);
}
unsafe extern "C" fn sp_close_doc(_: u64, _: u64, tag: i64) {
    SPELL_STATE.lock().unwrap_or_else(|e| e.into_inner()).ignored.remove(&tag);
}

#[allow(dead_code)]
fn _unused(_: CGPoint) {}
