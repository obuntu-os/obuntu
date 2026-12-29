//! Lays out text: runs with fonts and colours of their own, broken into lines that fit a
//! width, lined up, cut off with an ellipsis, and asked where a character or a point is.
//! Core Text, string drawing, labels and text views are all made of this.
//!
//! Places in the text are byte offsets; [`Rich::utf16`] and [`Rich::byte`] translate those
//! of `NSString`. Lines are measured from the top left, y down.

use crate::context::CGContext;
use crate::text::CTFont;
use crate::types::CGRect;
use obuntu_bridge_wayland::TextEngine;
use std::ops::Range;
use std::sync::Arc;

#[derive(Clone, Debug)]
pub struct Style {
    pub font: CTFont,
    pub color: Option<[f32; 4]>,
    pub background: Option<[f32; 4]>,
    /// How many lines are under the text, and through it.
    pub underline: u32,
    pub strike: u32,
    pub line_color: Option<[f32; 4]>,
    /// Space added after each character.
    pub kern: f64,
    /// How far it is above the line.
    pub rise: f64,
    /// Something that takes the place of the character: width, height, and how far its foot
    /// is above the line.
    pub object: Option<(f64, f64, f64)>,
}
impl Style {
    pub fn new(font: CTFont, color: Option<[f32; 4]>) -> Style {
        Style { font, color, background: None, underline: 0, strike: 0, line_color: None, kern: 0.0, rise: 0.0, object: None }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Align {
    #[default]
    Natural,
    Left,
    Center,
    Right,
    Justified,
}
/// What becomes of text too long for its line.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Breaks {
    #[default]
    Words,
    Characters,
    Clip,
    Head,
    Tail,
    Middle,
}
#[derive(Clone, Debug, Default)]
pub struct Paragraph {
    pub align: Align,
    pub breaks: Breaks,
    pub line_spacing: f64,
    pub before: f64,
    pub after: f64,
    pub first_indent: f64,
    pub indent: f64,
    /// From the left if positive, or from the right if not.
    pub tail_indent: f64,
    pub least_height: f64,
    pub most_height: f64,
    pub height_multiple: f64,
    pub tabs: Vec<f64>,
    pub tab_interval: f64,
}

/// Text and what it looks like.
#[derive(Clone, Debug, Default)]
pub struct Rich {
    pub text: String,
    /// Where each run ends, and its style.
    pub runs: Vec<(usize, Style)>,
    /// Where each stretch with the same paragraph style ends.
    pub paragraphs: Vec<(usize, Paragraph)>,
}
impl Rich {
    pub fn plain(text: impl Into<String>, style: Style, paragraph: Paragraph) -> Rich {
        let text = text.into();
        let n = text.len();
        Rich { text, runs: vec![(n, style)], paragraphs: vec![(n, paragraph)] }
    }
    fn paragraph(&self, at: usize) -> Paragraph {
        self.paragraphs.iter().find(|p| at < p.0).or(self.paragraphs.last()).map(|p| p.1.clone()).unwrap_or_default()
    }
    fn style(&self, at: usize) -> Option<usize> {
        if self.runs.is_empty() { None } else { Some(self.runs.partition_point(|r| r.0 <= at).min(self.runs.len() - 1)) }
    }
    pub fn utf16(&self, byte: usize) -> usize {
        self.text[..byte.min(self.text.len())].encode_utf16().count()
    }
    /// The byte a UTF-16 place is at; the middle of a pair counts as its beginning.
    pub fn byte(&self, utf16: usize) -> usize {
        let mut n = 0;
        for (i, c) in self.text.char_indices() {
            if n + c.len_utf16() > utf16 {
                return i;
            }
            n += c.len_utf16();
        }
        self.text.len()
    }
}

#[derive(Clone, Debug)]
pub struct Glyph {
    pub font: Arc<str>,
    pub id: u32,
    pub size: f64,
    pub dx: f64,
    pub dy: f64,
}
/// Characters that are drawn as one, with what draws them.
#[derive(Clone, Debug)]
pub struct Cluster {
    pub range: Range<usize>,
    /// From the left of the line.
    pub x: f64,
    pub advance: f64,
    pub glyphs: Vec<Glyph>,
    pub style: usize,
    pub rtl: bool,
    pub space: bool,
    /// A line may end after it.
    ends: bool,
}
#[derive(Clone, Debug)]
pub struct Line {
    /// What is on it, with the character that ended it.
    pub range: Range<usize>,
    pub clusters: Vec<Cluster>,
    pub left: f64,
    pub top: f64,
    /// Its height with the space after it.
    pub height: f64,
    pub ascent: f64,
    pub descent: f64,
    /// From the first character to the last that is not a space.
    pub width: f64,
    /// The next line begins a paragraph.
    pub last: bool,
}
impl Line {
    pub fn baseline(&self) -> f64 {
        self.top + self.ascent
    }
}
#[derive(Clone, Debug, Default)]
pub struct Layout {
    pub lines: Vec<Line>,
    pub width: f64,
    pub height: f64,
    /// Not all of the text is shown.
    pub cut: bool,
}

/// How tall a line of the system font is. Apple's has these proportions, and is a little
/// taller at ten points, where its letters are drawn wider.
pub fn system_line_height(size: f64) -> f64 {
    if size == 10.0 { 13.0 } else { (size * 1.193 - 0.1).ceil() }
}
/// How far a font's letters go above the line, and below it.
pub fn metrics(font: &CTFont) -> (f64, f64) {
    let system = matches!(font.family.as_str(), "" | "sans-serif" | "SF Pro" | "SF Pro Text" | "SF Pro Display" | ".AppleSystemUIFont" | "System Font");
    if system {
        let below = (font.size_pt * 0.241).round().max(1.0);
        return (system_line_height(font.size_pt) - below, below);
    }
    let f = crate::ct_font::load_sfnt_for_family(&font.family);
    let scale = font.size_pt / f.units_per_em.max(1) as f64;
    ((f.ascent as f64 * scale).ceil(), (-(f.descent as f64) * scale).ceil().max(0.0))
}

fn is_rtl(c: char) -> bool {
    matches!(c, '\u{590}'..='\u{8ff}' | '\u{fb1d}'..='\u{fdff}' | '\u{fe70}'..='\u{feff}' | '\u{10800}'..='\u{10fff}' | '\u{1e800}'..='\u{1efff}')
}
fn is_ltr(c: char) -> bool {
    c.is_alphabetic() && !is_rtl(c)
}
/// Scripts written without spaces, whose lines may end after any character.
fn is_spaceless(c: char) -> bool {
    matches!(c, '\u{2e80}'..='\u{a4cf}' | '\u{ac00}'..='\u{d7ff}' | '\u{f900}'..='\u{faff}' | '\u{ff00}'..='\u{ffef}' | '\u{20000}'..='\u{3ffff}' | '\u{1f300}'..='\u{1faff}')
}
/// What may not begin a line, and what may not end one.
fn clings_back(c: char) -> bool {
    matches!(c, ')' | ']' | '}' | '.' | ',' | ':' | ';' | '!' | '?' | '%' | '\'' | '"' | '\u{2019}' | '\u{201d}' | '\u{2026}' | '\u{3001}' | '\u{3002}' | '\u{300d}' | '\u{300f}' | '\u{3011}' | '\u{ff09}' | '\u{ff0c}' | '\u{ff01}' | '\u{ff1f}' | '\u{ff1a}' | '\u{ff1b}' | '\u{30fc}' | '\u{200d}')
}
fn clings_on(c: char) -> bool {
    matches!(c, '(' | '[' | '{' | '\u{2018}' | '\u{201c}' | '\u{300c}' | '\u{300e}' | '\u{3010}' | '\u{ff08}' | '$' | '\u{a3}' | '\u{20ac}')
}
fn may_end(last: char, next: char) -> bool {
    match last {
        '\u{a0}' | '\u{202f}' | '\u{2060}' => false,
        c if c.is_whitespace() => !next.is_whitespace(),
        '\u{200b}' | '\u{ad}' | '\u{2014}' | '\u{2013}' => true,
        '-' | '/' => next.is_alphabetic(),
        c if clings_on(c) => false,
        _ if clings_back(next) || next.is_whitespace() => false,
        c => is_spaceless(c) || is_spaceless(next),
    }
}

/// The clusters of a piece of text, in the order they are read.
fn shape(rich: &Rich, piece: Range<usize>) -> Vec<Cluster> {
    let engine = TextEngine::global();
    let mut out: Vec<Cluster> = Vec::new();
    let mut from = piece.start;
    while from < piece.end {
        let Some(style) = rich.style(from) else { break };
        let (end, s) = (&rich.runs[style].0, &rich.runs[style].1);
        let end = if style + 1 == rich.runs.len() { piece.end } else { (*end).min(piece.end) };
        // Text that goes the other way is shaped apart, as are tabs and objects.
        let mut parts: Vec<Range<usize>> = Vec::new();
        let mut kind = None;
        for (i, c) in rich.text[from..end].char_indices() {
            let new = if c == '\t' { Some(2) } else if c == '\u{fffc}' { Some(3) } else if is_rtl(c) { Some(1) } else if is_ltr(c) || c.is_numeric() { Some(0) } else { kind.filter(|k| *k < 2).or(Some(0)) };
            let at = from + i;
            if new == kind && kind != Some(2) && kind != Some(3) {
                parts.last_mut().unwrap().end = at + c.len_utf8();
            } else {
                parts.push(at..at + c.len_utf8());
                kind = new;
            }
        }
        for part in parts {
            let text = &rich.text[part.clone()];
            let blank = |advance: f64| Cluster { range: part.clone(), x: 0.0, advance, glyphs: Vec::new(), style, rtl: false, space: false, ends: false };
            if text == "\t" {
                out.push(Cluster { space: true, ends: true, ..blank(0.0) });
                continue;
            }
            if let (Some((w, ..)), "\u{fffc}") = (s.object, text) {
                out.push(Cluster { ends: true, ..blank(w + s.kern) });
                continue;
            }
            let rtl = text.chars().any(is_rtl);
            let mut found: Vec<Cluster> = Vec::new();
            for (font, g) in engine.shape_with_fallback(&s.font.font_path, text, s.font.size_pt).iter() {
                let font = font.clone();
                let at = part.start + g.cluster as usize;
                let f = |v: i32| v as f64 / 64.0;
                let glyph = Glyph { font, id: g.codepoint, size: s.font.size_pt, dx: f(g.x_offset), dy: f(g.y_offset) };
                match found.last_mut().filter(|c| c.range.start == at) {
                    Some(c) => {
                        c.glyphs.push(Glyph { dx: glyph.dx + c.advance, ..glyph });
                        c.advance += f(g.x_advance);
                    }
                    None => found.push(Cluster { range: at..at, x: 0.0, advance: f(g.x_advance), glyphs: vec![glyph], style, rtl, space: false, ends: false }),
                }
            }
            found.sort_by_key(|c| c.range.start);
            for i in 0..found.len() {
                found[i].range.end = found.get(i + 1).map_or(part.end, |n| n.range.start);
                found[i].advance += s.kern;
                found[i].space = rich.text[found[i].range.clone()].chars().all(char::is_whitespace);
                // Characters that only say something about the text are not to be seen.
                if rich.text[found[i].range.clone()].chars().all(|c| matches!(c, '\u{200b}' | '\u{ad}' | '\u{2060}' | '\u{200e}' | '\u{200f}') || c.is_control()) {
                    found[i].advance = 0.0;
                    found[i].glyphs.clear();
                }
            }
            out.extend(found);
        }
        from = end;
    }
    for i in 0..out.len().saturating_sub(1) {
        let last = rich.text[out[i].range.clone()].chars().next_back();
        let next = rich.text[out[i + 1].range.clone()].chars().next();
        if let (Some(a), Some(b)) = (last, next) {
            out[i].ends |= may_end(a, b);
        }
    }
    out
}

struct Maker<'a> {
    rich: &'a Rich,
    width: f64,
    out: Layout,
}
impl Maker<'_> {
    fn next_tab(&self, p: &Paragraph, x: f64) -> f64 {
        let every = if p.tab_interval > 0.0 { p.tab_interval } else { 28.0 };
        p.tabs.iter().copied().find(|&t| t > x + 0.5).unwrap_or(((x / every).floor() + 1.0) * every)
    }
    /// Puts clusters on a line, at the foot of what there is.
    fn add(&mut self, mut clusters: Vec<Cluster>, range: Range<usize>, p: &Paragraph, first: bool, last: bool, rtl: bool) {
        let (mut ascent, mut descent) = (0f64, 0f64);
        let mut measure = |s: &Style| {
            let (a, d) = metrics(&s.font);
            ascent = ascent.max(a + s.rise);
            descent = descent.max(d - s.rise);
            if let Some((_, h, foot)) = s.object {
                ascent = ascent.max(foot + h + s.rise);
                descent = descent.max(-foot - s.rise);
            }
        };
        if clusters.is_empty() {
            if let Some(s) = self.rich.style(range.start.min(self.rich.text.len())) {
                measure(&self.rich.runs[s].1);
            }
        }
        let mut seen = None;
        for c in &clusters {
            if seen != Some(c.style) {
                seen = Some(c.style);
                measure(&self.rich.runs[c.style].1);
            }
        }
        turn(&mut clusters, rtl);
        let start = if first { p.first_indent } else { p.indent };
        let edge = if p.tail_indent > 0.0 { p.tail_indent } else { self.width + p.tail_indent };
        let mut x = 0.0;
        for c in &mut clusters {
            if c.glyphs.is_empty() && c.space && self.rich.text[c.range.clone()].starts_with('\t') {
                c.advance = self.next_tab(p, start + x) - start - x;
            }
            c.x = x;
            x += c.advance;
        }
        // Spaces at the end hang over the edge.
        let inked: f64 = if rtl { x } else { clusters.iter().rev().find(|c| !c.space).map_or(0.0, |c| c.x + c.advance) };
        let spare = edge - start - inked;
        let align = match p.align {
            Align::Natural => if rtl { Align::Right } else { Align::Left },
            a => a,
        };
        if align == Align::Justified && !last && spare > 0.0 && spare.is_finite() {
            let gaps = clusters.iter().filter(|c| c.space && c.x < inked).count();
            if gaps > 0 {
                let mut added = 0.0;
                for c in &mut clusters {
                    c.x += added;
                    if c.space && c.x - added < inked {
                        c.advance += spare / gaps as f64;
                        added += spare / gaps as f64;
                    }
                }
            }
        }
        let shift = if spare.is_finite() { match align { Align::Center => spare * 0.5, Align::Right => spare, _ => 0.0 } } else { 0.0 };
        let mut tall = ascent + descent;
        let natural = tall;
        if p.height_multiple > 0.0 {
            tall *= p.height_multiple;
        }
        tall = tall.max(p.least_height);
        if p.most_height > 0.0 {
            tall = tall.min(p.most_height);
        }
        // What is added to a line goes above its letters.
        ascent += tall - natural;
        let top = self.out.height + if first && !self.out.lines.is_empty() { p.before } else { 0.0 };
        self.out.lines.push(Line { range, clusters, left: start + shift, top, height: tall + p.line_spacing, ascent, descent, width: inked, last });
        self.out.height = top + tall + if last { 0.0 } else { p.line_spacing };
        self.out.width = self.out.width.max(start + inked);
    }
    /// Cuts a line to its room, with an ellipsis where text is gone.
    fn cut(&self, clusters: Vec<Cluster>, room: f64, how: Breaks) -> (Vec<Cluster>, bool) {
        let whole: f64 = clusters.iter().map(|c| c.advance).sum();
        let inked = whole - clusters.iter().rev().take_while(|c| c.space).map(|c| c.advance).sum::<f64>();
        if inked <= room + 0.01 || how == Breaks::Clip || clusters.is_empty() {
            return (clusters, inked > room + 0.01);
        }
        let near = if how == Breaks::Head { &clusters[0] } else { &clusters[clusters.len() - 1] };
        let dots = Rich::plain("\u{2026}", Style { object: None, background: None, ..self.rich.runs[near.style].1.clone() }, Paragraph::default());
        let mut dots = shape(&dots, 0..3);
        let dots_wide: f64 = dots.iter().map(|c| c.advance).sum();
        let left = (room - dots_wide).max(0.0);
        let fits = |of: &mut dyn Iterator<Item = &Cluster>, room: f64| {
            let mut taken = 0.0;
            of.take_while(|c| {
                taken += c.advance;
                taken <= room
            }).count()
        };
        let n = clusters.len();
        let (head, tail) = match how {
            Breaks::Head => (0, fits(&mut clusters.iter().rev(), left)),
            Breaks::Middle => {
                let tail = fits(&mut clusters.iter().rev(), left * 0.5);
                let used: f64 = clusters[n - tail..].iter().map(|c| c.advance).sum();
                (fits(&mut clusters.iter(), left - used), tail)
            }
            _ => (fits(&mut clusters.iter(), left), 0),
        };
        let mut head: Vec<Cluster> = clusters[..head].to_vec();
        while how != Breaks::Head && head.last().is_some_and(|c| c.space) {
            head.pop();
        }
        let gone = head.last().map_or(clusters[0].range.start, |c| c.range.end)..if tail > 0 { clusters[n - tail].range.start } else { clusters[n - 1].range.end };
        for d in &mut dots {
            (d.range, d.style) = (gone.clone(), near.style);
        }
        let mut out = head;
        out.extend(dots);
        out.extend(clusters[n - tail..].iter().cloned());
        (out, true)
    }
}
/// Puts what is read from right to left in the order it is seen.
fn turn(clusters: &mut [Cluster], rtl: bool) {
    let n_of = |c: &[Cluster], want: bool| -> Vec<Range<usize>> {
        let mut out: Vec<Range<usize>> = Vec::new();
        for (i, x) in c.iter().enumerate() {
            if x.rtl == want && !(x.space && out.last().is_none_or(|r| r.end != i)) {
                match out.last_mut().filter(|r| r.end == i) {
                    Some(r) => r.end = i + 1,
                    None => out.push(i..i + 1),
                }
            }
        }
        // A space after it belongs to the line.
        for r in &mut out {
            while r.len() > 1 && c[r.end - 1].space {
                r.end -= 1;
            }
        }
        out
    };
    if !clusters.iter().any(|c| c.rtl) {
        return;
    }
    if rtl {
        // The line goes leftwards; what is not of that script keeps its own order in it.
        let keep = n_of(clusters, false);
        keep.into_iter().for_each(|r| clusters[r].reverse());
        clusters.reverse();
    } else {
        let mut turned = n_of(clusters, true);
        // Spaces between two of them go with them.
        turned.dedup_by(|b, a| {
            let joined = clusters[a.end..b.start].iter().all(|c| c.space);
            if joined {
                a.end = b.end;
            }
            joined
        });
        turned.into_iter().for_each(|r| clusters[r].reverse());
    }
}

/// Lays text out in a width (which may be infinite), in at most so many lines (0 is any
/// number). What does not fit on the last of them is cut off with an ellipsis.
pub fn layout(rich: &Rich, width: f64, most_lines: usize) -> Layout {
    let mut m = Maker { rich, width: width.max(1.0), out: Layout::default() };
    let text = &rich.text;
    let mut from = 0;
    let mut begins = true;
    loop {
        let rest = &text[from..];
        let (len, ender) = match rest.find(['\n', '\r', '\u{2028}', '\u{2029}', '\u{c}', '\u{b}']) {
            Some(i) if rest[i..].starts_with("\r\n") => (i, 2),
            Some(i) => (i, rest[i..].chars().next().unwrap().len_utf8()),
            None => (rest.len(), 0),
        };
        let p = rich.paragraph(from);
        let soft = rest[len..].starts_with(['\u{2028}', '\u{b}']);
        let end = from + len;
        let clusters = shape(rich, from..end);
        let rtl = rest[..len].chars().find(|c| is_rtl(*c) || is_ltr(*c)).is_some_and(is_rtl);
        let wraps = matches!(p.breaks, Breaks::Words | Breaks::Characters);
        let edge = if p.tail_indent > 0.0 { p.tail_indent } else { m.width + p.tail_indent };
        let mut at = 0;
        let mut first = begins;
        loop {
            let full = most_lines > 0 && m.out.lines.len() + 1 == most_lines;
            let room = edge - if first { p.first_indent } else { p.indent };
            let mut stop = clusters.len();
            if wraps {
                let (mut x, mut good) = (0.0, None);
                for (i, c) in clusters.iter().enumerate().skip(at) {
                    let tab = c.space && text[c.range.clone()].starts_with('\t');
                    x = if tab { m.next_tab(&p, x) } else { x + c.advance };
                    if x > room + 0.01 && !c.space {
                        // At the last place it may end; inside a word only if there is none.
                        stop = match good {
                            Some(g) if p.breaks == Breaks::Words => g,
                            _ => i.max(at + 1),
                        };
                        break;
                    }
                    if c.ends {
                        good = Some(i + 1);
                    }
                }
            }
            let done = stop == clusters.len();
            let more = !done || end + ender < text.len() && !text[end + ender..].is_empty();
            let mut row = clusters[at..stop].to_vec();
            if full && more {
                // All that is left of the paragraph is cut to this line.
                row = clusters[at..].to_vec();
                let how = if wraps { Breaks::Tail } else { p.breaks };
                let mut short = m.cut(row.clone(), room, how).0;
                if done && how != Breaks::Clip {
                    // It fits, but there are lines after it.
                    if let Some(l) = row.last().cloned() {
                        row.push(Cluster { advance: room.max(1.0), glyphs: Vec::new(), space: false, ..l });
                        short = m.cut(row, room, Breaks::Tail).0;
                    }
                }
                m.add(short, clusters.get(at).map_or(end, |c| c.range.start)..text.len(), &p, first, true, rtl);
                m.out.cut = true;
                return m.out;
            }
            if !wraps {
                let (short, was_cut) = m.cut(row, room, p.breaks);
                m.out.cut |= was_cut;
                row = short;
            }
            let start = clusters.get(at).map_or(end, |c| c.range.start);
            let stops = if done { end + ender } else { clusters[stop].range.start };
            m.add(row, start..stops, &p, first, done, rtl);
            first = false;
            at = stop;
            if done {
                break;
            }
        }
        if ender == 0 {
            return m.out;
        }
        begins = !soft;
        if begins {
            m.out.height += p.after + p.line_spacing;
        }
        from = end + ender;
        if from == text.len() {
            // Text that ends with a line break has an empty line after it.
            if most_lines == 0 || m.out.lines.len() < most_lines {
                let p = rich.paragraph(from.saturating_sub(1));
                m.add(Vec::new(), from..from, &p, begins, true, false);
            }
            return m.out;
        }
    }
}

impl Layout {
    /// The line a place in the text is on.
    pub fn line_of(&self, at: usize) -> usize {
        self.lines.partition_point(|l| l.range.end <= at && !l.range.is_empty()).min(self.lines.len().saturating_sub(1))
    }
    /// How far from the left a place in the text is.
    pub fn x_of(&self, line: usize, at: usize) -> f64 {
        let Some(l) = self.lines.get(line) else { return 0.0 };
        for c in &l.clusters {
            if at >= c.range.start && at < c.range.end {
                // Inside letters that are drawn as one, in proportion.
                let part = (at - c.range.start) as f64 / c.range.len().max(1) as f64;
                return l.left + c.x + c.advance * if c.rtl { 1.0 - part } else { part };
            }
        }
        // At the end of what is read last.
        l.clusters.iter().max_by_key(|c| c.range.end).filter(|c| at >= c.range.end).map_or(l.left, |c| l.left + c.x + if c.rtl { 0.0 } else { c.advance })
    }
    /// The place in the text nearest to a point.
    pub fn at(&self, rich: &Rich, x: f64, y: f64) -> usize {
        let Some(l) = self.lines.iter().find(|l| y < l.top + l.height).or(self.lines.last()) else { return 0 };
        let x = x - l.left;
        let Some(c) = l.clusters.iter().find(|c| x < c.x + c.advance).or(l.clusters.last()) else { return l.range.start };
        // Letters drawn as one are still apart to the caret.
        let marks: Vec<usize> = rich.text[c.range.clone()].char_indices().map(|(i, _)| c.range.start + i).chain([c.range.end]).collect();
        let part = if c.advance > 0.0 { ((x - c.x) / c.advance).clamp(0.0, 1.0) } else { 0.0 };
        let part = if c.rtl { 1.0 - part } else { part };
        let simple = c.glyphs.len() == 1 && marks.len() > 2 && rich.text[c.range.clone()].is_ascii();
        let marks = if simple { marks } else { vec![c.range.start, c.range.end] };
        marks[(part * (marks.len() - 1) as f64).round() as usize].min(line_end(rich, l))
    }
    /// Boxes around a range of the text, one or more to a line.
    pub fn boxes(&self, range: Range<usize>) -> Vec<CGRect> {
        let mut out: Vec<CGRect> = Vec::new();
        for l in self.lines.iter().filter(|l| l.range.start < range.end && l.range.end > range.start) {
            let mut on_line: Option<CGRect> = None;
            for c in l.clusters.iter().filter(|c| c.range.start < range.end && c.range.end > range.start) {
                let r = CGRect::new(l.left + c.x, l.top, c.advance, l.height);
                match on_line.as_mut().filter(|o| (o.origin.x + o.size.width - r.origin.x).abs() < 0.5) {
                    Some(o) => o.size.width = r.origin.x + r.size.width - o.origin.x,
                    None => out.extend(on_line.replace(r)),
                }
            }
            // A line break that is chosen shows as a sliver.
            out.push(on_line.unwrap_or(CGRect::new(l.left, l.top, 4.0, l.height)));
        }
        out
    }
    /// Draws the lines with their top left corner at a point. `down` is whether y counts down
    /// in the context.
    pub fn draw(&self, rich: &Rich, ctx: &mut CGContext, x: f64, y: f64, down: bool) {
        self.draw_lines(rich, ctx, x, y, down, 0..self.lines.len());
    }
    pub fn draw_lines(&self, rich: &Rich, ctx: &mut CGContext, x: f64, y: f64, down: bool, lines: Range<usize>) {
        let to = |d: f64| if down { y + d } else { y - d };
        let bar = |ctx: &mut CGContext, left: f64, top: f64, w: f64, h: f64| ctx.fill_rect(CGRect::new(x + left, if down { y + top } else { y - top - h }, w, h));
        let engine = TextEngine::global();
        let saved = ctx.gstate.fill_color;
        let scale = ctx.scale();
        for l in &self.lines[lines] {
            for pass in 0..2 {
                for c in &l.clusters {
                    let s = &rich.runs[c.style].1;
                    if pass == 0 {
                        if let Some(b) = s.background {
                            ctx.gstate.fill_color = b;
                            bar(ctx, l.left + c.x, l.top, c.advance, l.ascent + l.descent);
                        }
                        continue;
                    }
                    ctx.gstate.fill_color = s.color.unwrap_or(saved);
                    let base = l.baseline() - s.rise;
                    for g in &c.glyphs {
                        let (gx, gy) = ctx.device_matrix().apply(x + l.left + c.x + g.dx, to(base - g.dy));
                        if let Some(r) = engine.glyph(&g.font, g.id, (g.size * scale).round().max(6.0) as u32) {
                            let (left, top) = (gx.round() as i32 + r.left, gy.round() as i32 - r.top);
                            match &r.color {
                                Some(color) => crate::text::draw_picture(ctx, left, top, r.width, color),
                                None if r.width > 0 && r.height > 0 => ctx.blend_alpha_mask(left, top, r.width, r.height, &r.bitmap),
                                None => {}
                            }
                        }
                    }
                    if s.underline + s.strike > 0 {
                        let thick = (s.font.size_pt / 14.0).max(1.0 / scale);
                        ctx.gstate.fill_color = s.line_color.or(s.color).unwrap_or(saved);
                        for i in 0..s.underline {
                            bar(ctx, l.left + c.x, base + s.font.size_pt * 0.12 + i as f64 * thick * 2.0, c.advance, thick);
                        }
                        for i in 0..s.strike {
                            bar(ctx, l.left + c.x, base - s.font.size_pt * 0.28 + i as f64 * thick * 2.0, c.advance, thick);
                        }
                    }
                }
            }
        }
        ctx.gstate.fill_color = saved;
    }
}
/// The last place on a line that is still on it: before the character that ended it.
pub fn line_end(rich: &Rich, l: &Line) -> usize {
    let text = &rich.text[l.range.clone()];
    if l.last {
        return l.range.start + text.trim_end_matches(['\n', '\r', '\u{2028}', '\u{2029}', '\u{c}', '\u{b}']).len();
    }
    // Before the space it was broken at, which would show on the next line.
    match text.chars().next_back() {
        Some(c) if c.is_whitespace() => l.range.end - c.len_utf8(),
        _ => l.range.end,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rich(text: &str, p: Paragraph) -> Rich {
        Rich::plain(text, Style::new(CTFont::new("sans-serif", 13.0), None), p)
    }
    fn rows<'a>(r: &'a Rich, l: &Layout) -> Vec<&'a str> {
        l.lines.iter().map(|x| &r.text[x.range.clone()]).collect()
    }

    #[test]
    fn lines_break_at_words_and_paragraphs() {
        let r = rich("Several words that need more than one line\nthen\n", Paragraph::default());
        let l = layout(&r, 120.0, 0);
        assert_eq!(rows(&r, &l).concat(), r.text, "nothing is lost");
        assert!(l.lines.len() > 4 && l.lines.iter().all(|x| x.width <= 120.0));
        assert!(rows(&r, &l)[..2].iter().all(|x| x.ends_with(' ')));
        assert_eq!(rows(&r, &l)[l.lines.len() - 2..], ["then\n", ""]);
        assert_eq!(l.height, 16.0 * l.lines.len() as f64);
        let long = rich("Pneumonoultramicroscopic", Paragraph::default());
        assert!(layout(&long, 40.0, 0).lines.len() > 3, "a word too long for a line is broken");
        let cjk = rich("\u{65e5}\u{672c}\u{8a9e}\u{306e}\u{6587}\u{3002}\u{7d9a}\u{304f}", Paragraph::default());
        let wide = layout(&cjk, f64::INFINITY, 0).width / 8.0;
        let l = layout(&cjk, wide * 5.5, 0);
        assert!(!rows(&cjk, &l)[1].starts_with('\u{3002}'), "a full stop does not begin a line");
    }

    #[test]
    fn lines_are_cut_and_lined_up() {
        let r = rich("A title much too long for its room", Paragraph { breaks: Breaks::Tail, ..Default::default() });
        let l = layout(&r, 100.0, 0);
        assert!(l.cut && l.lines.len() == 1 && l.lines[0].width <= 100.0 && l.lines[0].width > 80.0);
        let l = layout(&rich("many words on more lines than there may be", Paragraph::default()), 100.0, 2);
        assert!(l.cut && l.lines.len() == 2 && l.lines[1].width <= 100.0);
        let end = |a| {
            let l = layout(&rich("word", Paragraph { align: a, ..Default::default() }), 200.0, 0);
            (l.lines[0].left, l.lines[0].width)
        };
        let (left, w) = end(Align::Center);
        assert!((left - (200.0 - w) / 2.0).abs() < 0.01);
        assert!((end(Align::Right).0 - (200.0 - w)).abs() < 0.01);
        let j = layout(&rich("some words to spread over the whole of a line and on to the next", Paragraph { align: Align::Justified, ..Default::default() }), 150.0, 0);
        let edge = |l: &Line| l.clusters.iter().rev().find(|c| !c.space).map(|c| c.x + c.advance).unwrap();
        assert!((edge(&j.lines[0]) - 150.0).abs() < 0.1 && edge(j.lines.last().unwrap()) < 149.0);
    }

    #[test]
    fn points_and_places_find_each_other() {
        let r = rich("Hello wide world\nof text", Paragraph::default());
        let l = layout(&r, 70.0, 0);
        for at in [0, 3, 7, 12, 17, 20, r.text.len()] {
            let line = l.line_of(at);
            let x = l.x_of(line, at);
            assert_eq!(l.at(&r, x + 0.1, l.lines[line].top + 2.0), at, "{at} on {line} at {x}");
        }
        assert_eq!(l.at(&r, 500.0, 2.0), 10, "past the end of a line is before the space it broke at");
        assert_eq!(l.boxes(0..r.text.len()).len(), l.lines.len());
        assert_eq!((r.byte(4), rich("\u{1f600}a", Paragraph::default()).byte(2)), (4, 4));
    }

    #[test]
    fn text_from_the_right_is_seen_that_way() {
        let r = rich("abc \u{5d0}\u{5d1}\u{5d2} def", Paragraph::default());
        let l = layout(&r, 500.0, 0);
        let x = |at| l.x_of(0, at);
        assert!(x(4) > x(6) && x(6) > x(8) && x(11) > x(4), "the first letter is on the right: {} {} {} {}", x(4), x(6), x(8), x(11));
        let r = rich("\u{5d0}\u{5d1} abc", Paragraph::default());
        let l = layout(&r, 500.0, 0);
        assert!(l.lines[0].left > 400.0 && l.x_of(0, 5) < l.x_of(0, 0) && l.x_of(0, 5) < l.x_of(0, 7));
    }
}
