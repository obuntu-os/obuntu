//! SwiftUI layout: a parent proposes a size, the child chooses its size, the parent places
//! it. The result is a flat display list of positioned items for drawing and hit testing.

use crate::model::*;
use std::rc::Rc;

pub const DEFAULT_PADDING: f64 = 16.0;
pub const DEFAULT_SPACING: f64 = 8.0;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

impl Rect {
    pub fn contains(&self, px: f64, py: f64) -> bool {
        px >= self.x && py >= self.y && px < self.x + self.w && py < self.y + self.h
    }
    fn inset(&self, i: &Insets) -> Rect {
        Rect { x: self.x + i.leading, y: self.y + i.top, w: (self.w - i.leading - i.trailing).max(0.0), h: (self.h - i.top - i.bottom).max(0.0) }
    }
}

/// A proposed size: `None` asks for the ideal size, infinity for the largest.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Proposal {
    pub w: Option<f64>,
    pub h: Option<f64>,
}

impl Proposal {
    pub const IDEAL: Proposal = Proposal { w: None, h: None };
    pub fn new(w: f64, h: f64) -> Proposal {
        Proposal { w: Some(w), h: Some(h) }
    }
}

/// Values inherited down the tree.
#[derive(Clone)]
pub struct Env {
    pub font: Font,
    pub foreground: Option<Paint>,
    pub tint: Paint,
    pub disabled: bool,
    pub line_limit: Option<usize>,
    pub text_alignment: f64,
    pub button_style: ButtonStyle,
}

impl Default for Env {
    fn default() -> Env {
        Env {
            font: Font::default(),
            foreground: None,
            tint: Paint::Semantic(Semantic::Accent),
            disabled: false,
            line_limit: None,
            text_alignment: 0.0,
            button_style: ButtonStyle::Automatic,
        }
    }
}

/// One positioned thing to draw or interact with.
#[derive(Clone)]
pub enum Item {
    Text { rect: Rect, lines: Vec<Vec<StyledRun>>, alignment: f64 },
    Fill { rect: Rect, shape: ShapeKind, paint: Paint },
    Stroke { rect: Rect, shape: ShapeKind, paint: Paint, width: f64 },
    Image { rect: Rect, src: ImageSource, opts: ImageOptions, tint: Paint },
    /// A button-like control's bezel.
    Bezel { rect: Rect, style: ButtonStyle, pressed: bool, tint: Paint, disabled: bool },
    Checkbox { rect: Rect, on: bool, tint: Paint },
    ProgressBar { rect: Rect, fraction: Option<f64>, tint: Paint },
    Platform { rect: Rect, view: usize },
    TextInput {
        rect: Rect,
        binding: Binding,
        prompt: String,
        secure: bool,
        on_commit: Option<Rc<crate::swift::Closure>>,
        focus: Option<Rc<crate::model::FocusSpec>>,
    },
    Shadow { rect: Rect, shape: ShapeKind, paint: Paint, radius: f64, dx: f64, dy: f64 },
    PushClip { rect: Rect, shape: ShapeKind },
    PushOpacity(f64),
    /// `content` drawn through the alpha of `mask`.
    Masked { content: Vec<Item>, mask: Vec<Item> },
    /// `content` with its colours changed.
    Filtered { content: Vec<Item>, filter: crate::model::ColorFilter },
    /// `content` composited onto the backdrop with a blend mode.
    Blended { content: Vec<Item>, mode: u8 },
    Pop,
    /// An area that runs an action when clicked.
    Hit { rect: Rect, target: HitTarget },
    Appear(Rc<crate::swift::Closure>),
    Disappear(Rc<crate::swift::Closure>),
    Tooltip { rect: Rect, text: String },
    /// A key equivalent (`KeyEquivalent` characters, `EventModifiers` raw value) that
    /// triggers `target`.
    Shortcut { key: String, modifiers: u64, target: HitTarget },
    /// An area reporting the pointer entering and leaving it.
    Hover { rect: Rect, action: Rc<crate::swift::Closure> },
    Geometry { rect: Rect, spec: Rc<crate::lifetimes::GeometrySpec> },
}

#[derive(Clone)]
pub enum HitTarget {
    /// A button's action and position.
    Button(Rc<crate::swift::Closure>, Rc<[u32]>),
    Toggle(Binding),
    Link(String),
    Tap(Rc<crate::swift::Closure>, usize),
}

#[derive(Clone, Debug)]
pub struct StyledRun {
    pub text: String,
    pub font: Font,
    pub paint: Paint,
    pub underline: bool,
    pub strikethrough: bool,
    pub width: f64,
}

// --- Text measurement ---

pub fn font_family(font: &Font) -> &'static str {
    match font.design {
        FontDesign::Monospaced => "Monospace",
        FontDesign::Serif => "Serif",
        _ => ".AppleSystemUIFont",
    }
}

fn ct_font(font: &Font) -> obuntu_bridge_cg::text::CTFont {
    let family = match (font.weight >= 600, font.italic) {
        (true, true) => format!("{} Bold Italic", font_family(font)),
        (true, false) => format!("{} Bold", font_family(font)),
        (false, true) => format!("{} Italic", font_family(font)),
        _ => font_family(font).to_owned(),
    };
    obuntu_bridge_cg::text::CTFont::new(&family, font.size)
}

pub fn text_width(text: &str, font: &Font) -> f64 {
    obuntu_bridge_cg::text::CTLine::new(text, ct_font(font), None).measure_width()
}

pub fn draw_run(ctx: &mut obuntu_bridge_cg::CGContext, run: &StyledRun, color: [f32; 4], x: f64, baseline: f64) {
    obuntu_bridge_cg::text::CTLine::new(run.text.as_str(), ct_font(&run.font), Some(color)).draw_at(ctx, x, baseline);
}

pub fn line_height(font: &Font) -> f64 {
    (font.size * 1.25).ceil()
}

fn styled_runs(runs: &[TextRun], env: &Env) -> Vec<StyledRun> {
    runs.iter()
        .map(|r| {
            let mut font = env.font;
            let mut paint = env.foreground.clone().unwrap_or(Paint::Semantic(Semantic::Primary));
            let (mut underline, mut strike) = (false, false);
            for a in &r.attrs {
                match a {
                    TextAttr::Font(f) => font = *f,
                    TextAttr::Weight(w) => font.weight = *w,
                    TextAttr::Italic => font.italic = true,
                    TextAttr::Monospaced => font.design = FontDesign::Monospaced,
                    TextAttr::Color(p) => paint = p.clone(),
                    TextAttr::Underline => underline = true,
                    TextAttr::Strikethrough => strike = true,
                    TextAttr::Kerning(_) => {}
                }
            }
            StyledRun { width: text_width(&r.text, &font), text: r.text.clone(), font, paint, underline, strikethrough: strike }
        })
        .collect()
}

/// Breaks runs into lines no wider than `max` (at spaces where possible, and at `\n`).
fn wrap(runs: Vec<StyledRun>, max: Option<f64>, limit: Option<usize>) -> Vec<Vec<StyledRun>> {
    let mut lines: Vec<Vec<StyledRun>> = vec![Vec::new()];
    let mut x = 0.0;
    for run in runs {
        for (pi, para) in run.text.split('\n').enumerate() {
            if pi > 0 {
                lines.push(Vec::new());
                x = 0.0;
            }
            let font = ct_font(&run.font);
            let width = |t: &str| obuntu_bridge_cg::text::CTLine::new(t, font.clone(), None).measure_width();
            let mut rest = para;
            while !rest.is_empty() {
                let w = width(rest);
                let fits = |w: f64| max.is_none_or(|m| x + w <= m + 0.5);
                let (piece, w) = if fits(w) {
                    (rest, w)
                } else {
                    // As many words as there is room for: a longer piece is never narrower.
                    let ends: Vec<usize> = rest.split_inclusive(' ').scan(0, |at, word| {
                        *at += word.len();
                        Some(*at)
                    }).collect();
                    let mut n = ends[..ends.len() - 1].partition_point(|&e| fits(width(&rest[..e])));
                    if n == 0 && x > 0.0 {
                        lines.push(Vec::new());
                        x = 0.0;
                        continue;
                    }
                    // A word that is wider than the line has one to itself.
                    n = n.max(1);
                    (&rest[..ends[n - 1]], width(&rest[..ends[n - 1]]))
                };
                lines.last_mut().unwrap().push(StyledRun { text: piece.to_owned(), width: w, ..run.clone() });
                rest = &rest[piece.len()..];
                x += w;
                if !rest.is_empty() {
                    lines.push(Vec::new());
                    x = 0.0;
                }
            }
        }
    }
    if let Some(l) = limit {
        lines.truncate(l.max(1));
    }
    lines
}

fn lines_size(lines: &[Vec<StyledRun>], fallback: &Font) -> (f64, f64) {
    let w = lines.iter().map(|l| l.iter().map(|r| r.width).sum::<f64>()).fold(0.0, f64::max);
    let h = lines
        .iter()
        .map(|l| l.iter().map(|r| line_height(&r.font)).fold(line_height(fallback), f64::max))
        .sum::<f64>();
    (w.ceil(), h)
}

// --- Sizing ---

fn is_spacer(n: &Node) -> bool {
    matches!(n, Node::Spacer(_))
}

/// A stack child's layout priority: `.layoutPriority(_:)` seen through the modifiers
/// around it (0 by default); spacers only take what everything else leaves.
fn layout_priority(n: &Node) -> f64 {
    match n {
        Node::Spacer(_) => f64::NEG_INFINITY,
        Node::Modified(_, Modifier::LayoutPriority(p)) => *p,
        Node::Modified(c, _) => layout_priority(c).max(-f64::MAX),
        _ => 0.0,
    }
}

/// The size a node chooses for a proposal.
pub fn size(node: &Node, p: Proposal, env: &Env) -> (f64, f64) {
    match node {
        Node::List(children) => {
            size(&Node::Stack { axis: Axis::Vertical, alignment: Alignment::CENTER, spacing: None, children: children.clone() }, p, env)
        }
        Node::Text(runs) => {
            let lines = wrap(styled_runs(runs, env), p.w, env.line_limit);
            let (w, h) = lines_size(&lines, &env.font);
            (p.w.map(|pw| w.min(pw)).unwrap_or(w), h)
        }
        Node::Paint(_) | Node::Shape { .. } => (p.w.unwrap_or(10.0).min(1e6), p.h.unwrap_or(10.0).min(1e6)),
        Node::Image(src, opts) => {
            let (iw, ih) = crate::render::image_size(src, env.font.size);
            if opts.resizable {
                (p.w.unwrap_or(iw).min(1e6), p.h.unwrap_or(ih).min(1e6))
            } else {
                (iw, ih)
            }
        }
        Node::Spacer(min) => (min.unwrap_or(0.0), min.unwrap_or(0.0)),
        Node::Divider => (p.w.unwrap_or(1.0).min(1e6), 1.0),
        Node::Stack { axis, spacing, children, .. } => stack_size(*axis, spacing.unwrap_or(DEFAULT_SPACING), children, p, env).0,
        Node::Modified(content, m) => modified_size(content, m, p, env),
        Node::Button { label, .. } => {
            let (w, h) = size(label, Proposal { w: p.w.map(|w| (w - 16.0).max(0.0)), h: None }, env);
            match env.button_style {
                ButtonStyle::Plain | ButtonStyle::Borderless | ButtonStyle::Link => (w, h),
                _ => (w + 16.0, (h + 6.0).max(22.0)),
            }
        }
        Node::Toggle { label, .. } => {
            let (w, h) = size(label, Proposal { w: p.w.map(|w| (w - 22.0).max(0.0)), h: None }, env);
            (w + 22.0, h.max(16.0))
        }
        Node::TextField { .. } => (p.w.unwrap_or(120.0).min(1e6), 22.0),
        Node::Link { label, .. } => size(label, p, env),
        Node::Progress { fraction, .. } => match fraction {
            Some(_) => (p.w.unwrap_or(160.0).min(1e6), 6.0),
            None => (16.0, 16.0),
        },
        Node::Scroll { axes, content } => {
            let inner = Proposal { w: if axes.0 { None } else { p.w }, h: if axes.1 { None } else { p.h } };
            let (cw, ch) = size(content, inner, env);
            (p.w.unwrap_or(cw).min(1e6), p.h.unwrap_or(ch).min(1e6))
        }
        Node::Platform(view) => {
            let (w, h) = crate::render::platform_size(*view);
            (p.w.unwrap_or(w).min(1e6), p.h.unwrap_or(h).min(1e6))
        }
        Node::Empty => (0.0, 0.0),
    }
}

fn env_for(m: &Modifier, env: &Env) -> Env {
    let mut e = env.clone();
    match m {
        Modifier::Font(f) => e.font = *f,
        Modifier::FontWeight(w) => e.font.weight = *w,
        Modifier::Foreground(p) => e.foreground = Some(p.clone()),
        Modifier::Tint(p) => e.tint = p.clone(),
        Modifier::Disabled(d) => e.disabled |= *d,
        Modifier::LineLimit(l) => e.line_limit = *l,
        Modifier::TextAlignment(a) => e.text_alignment = *a,
        Modifier::ButtonStyle(s) => e.button_style = *s,
        _ => {}
    }
    e
}

fn modified_size(content: &Node, m: &Modifier, p: Proposal, env: &Env) -> (f64, f64) {
    let env2 = env_for(m, env);
    match m {
        Modifier::Padding(i) => {
            let inner = Proposal { w: p.w.map(|w| (w - i.leading - i.trailing).max(0.0)), h: p.h.map(|h| (h - i.top - i.bottom).max(0.0)) };
            let (w, h) = size(content, inner, &env2);
            (w + i.leading + i.trailing, h + i.top + i.bottom)
        }
        Modifier::Frame(fw, fh, _) => {
            let inner = Proposal { w: fw.or(p.w), h: fh.or(p.h) };
            let (w, h) = size(content, inner, &env2);
            (fw.unwrap_or(w), fh.unwrap_or(h))
        }
        Modifier::FlexFrame(v, _) => {
            let axis = |min: Option<f64>, ideal: Option<f64>, max: Option<f64>, prop: Option<f64>| -> Option<f64> {
                let p = prop.or(ideal)?;
                Some(p.clamp(min.unwrap_or(0.0), max.unwrap_or(f64::INFINITY).max(min.unwrap_or(0.0))))
            };
            let inner = Proposal { w: axis(v[0], v[1], v[2], p.w), h: axis(v[3], v[4], v[5], p.h) };
            let (cw, ch) = size(content, inner, &env2);
            let resolve = |min: Option<f64>, max: Option<f64>, prop: Option<f64>, child: f64| -> f64 {
                let mut r = child;
                if let (Some(mx), Some(pp)) = (max, prop) {
                    if mx.is_infinite() {
                        r = pp.max(child);
                    }
                }
                if let Some(mx) = max {
                    r = r.min(mx);
                }
                if let Some(mn) = min {
                    r = r.max(mn);
                }
                r.min(1e6)
            };
            (resolve(v[0], v[2], p.w, cw), resolve(v[3], v[5], p.h, ch))
        }
        Modifier::FixedSize(fx, fy) => {
            let inner = Proposal { w: if *fx { None } else { p.w }, h: if *fy { None } else { p.h } };
            size(content, inner, &env2)
        }
        Modifier::AspectRatio(ratio, fill) => {
            let (cw, ch) = size(content, Proposal::IDEAL, &env2);
            let r = ratio.unwrap_or(if ch > 0.0 { cw / ch } else { 1.0 });
            match (p.w, p.h) {
                (Some(w), Some(h)) => {
                    let by_w = (w, w / r);
                    let by_h = (h * r, h);
                    if (by_w.1 <= h) ^ *fill {
                        by_w
                    } else {
                        by_h
                    }
                }
                (Some(w), None) => (w, w / r),
                (None, Some(h)) => (h * r, h),
                _ => (cw, ch),
            }
        }
        _ => size(content, p, &env2),
    }
}

/// Sizes of a stack's children and the stack's own size.
fn stack_size(axis: Axis, spacing: f64, children: &[Node], p: Proposal, env: &Env) -> ((f64, f64), Vec<(f64, f64)>) {
    let kids: Vec<&Node> = children.iter().collect();
    if kids.is_empty() {
        return ((0.0, 0.0), Vec::new());
    }
    if axis == Axis::Depth {
        let sizes: Vec<(f64, f64)> = kids.iter().map(|c| size(c, p, env)).collect();
        let w = sizes.iter().map(|s| s.0).fold(0.0, f64::max);
        let h = sizes.iter().map(|s| s.1).fold(0.0, f64::max);
        return ((w, h), sizes);
    }
    let horizontal = axis == Axis::Horizontal;
    let main = |s: (f64, f64)| if horizontal { s.0 } else { s.1 };
    let cross = |s: (f64, f64)| if horizontal { s.1 } else { s.0 };
    let prop = |m: Option<f64>, c: Option<f64>| if horizontal { Proposal { w: m, h: c } } else { Proposal { w: c, h: m } };
    let p_main = if horizontal { p.w } else { p.h };
    let p_cross = if horizontal { p.h } else { p.w };
    let gaps = spacing * (kids.len() as f64 - 1.0);
    let mut sizes = vec![(0.0, 0.0); kids.len()];
    match p_main {
        None => {
            for (i, c) in kids.iter().enumerate() {
                sizes[i] = size(c, prop(None, p_cross), env);
            }
        }
        Some(total) => {
            // Higher layout priorities first, holding back the minimum size of everything
            // below them; within a priority, least flexible first, each child gets an equal
            // share of what is left. Spacers come last of all.
            let mut order: Vec<(f64, f64, f64, usize)> = kids
                .iter()
                .enumerate()
                .map(|(i, c)| {
                    let lo = main(size(c, prop(Some(0.0), p_cross), env));
                    let hi = main(size(c, prop(Some(f64::INFINITY), p_cross), env)).min(1e6);
                    let flex = if is_spacer(c) { f64::INFINITY } else { hi - lo };
                    (layout_priority(c), flex, lo, i)
                })
                .collect();
            order.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.total_cmp(&b.1)));
            let mut remaining = (total - gaps).max(0.0);
            for (n, &(priority, _, _, i)) in order.iter().enumerate() {
                let same = order[n..].iter().take_while(|o| o.0 == priority).count();
                let reserved: f64 = order[n + same..].iter().map(|o| o.2).sum();
                let share = (remaining - reserved).max(0.0) / same as f64;
                let s = size(kids[i], prop(Some(share), p_cross), env);
                let s = if is_spacer(kids[i]) {
                    let m = share.max(main(s));
                    if horizontal {
                        (m, 0.0)
                    } else {
                        (0.0, m)
                    }
                } else {
                    s
                };
                remaining = (remaining - main(s)).max(0.0);
                sizes[i] = s;
            }
        }
    }
    let total_main = sizes.iter().map(|s| main(*s)).sum::<f64>() + gaps;
    let max_cross = sizes.iter().map(|s| cross(*s)).fold(0.0, f64::max);
    let own = if horizontal { (total_main, max_cross) } else { (max_cross, total_main) };
    (own, sizes)
}

// --- Placement ---

pub fn place(node: &Node, r: Rect, env: &Env, out: &mut Vec<Item>) {
    match node {
        Node::Empty | Node::Spacer(_) => {}
        Node::List(children) => place(
            &Node::Stack { axis: Axis::Vertical, alignment: Alignment::CENTER, spacing: None, children: children.clone() },
            r,
            env,
            out,
        ),
        Node::Text(runs) => {
            let lines = wrap(styled_runs(runs, env), Some(r.w), env.line_limit);
            out.push(Item::Text { rect: r, lines, alignment: env.text_alignment });
        }
        Node::Paint(p) => out.push(Item::Fill { rect: r, shape: ShapeKind::Rectangle, paint: resolve_fg(p, env) }),
        Node::Shape { kind, fill, stroke } => {
            let paint = resolve_fg(fill, env);
            match stroke {
                Some(w) => out.push(Item::Stroke { rect: r, shape: *kind, paint, width: *w }),
                None => out.push(Item::Fill { rect: r, shape: *kind, paint }),
            }
        }
        Node::Image(src, opts) => {
            let tint = env.foreground.clone().unwrap_or(Paint::Semantic(Semantic::Primary));
            out.push(Item::Image { rect: r, src: src.clone(), opts: *opts, tint })
        }
        Node::Divider => out.push(Item::Fill {
            rect: Rect { x: r.x, y: r.y + (r.h - 1.0) / 2.0, w: r.w, h: 1.0 },
            shape: ShapeKind::Rectangle,
            paint: Paint::Semantic(Semantic::Separator),
        }),
        Node::Stack { axis, alignment, spacing, children } => {
            let spacing = spacing.unwrap_or(DEFAULT_SPACING);
            let (_, sizes) = stack_size(*axis, spacing, children, Proposal::new(r.w, r.h), env);
            let mut pos = 0.0;
            for (c, s) in children.iter().zip(sizes) {
                let cr = match axis {
                    Axis::Horizontal => {
                        let cr = Rect { x: r.x + pos, y: r.y + (r.h - s.1) * alignment.y, w: s.0, h: s.1 };
                        pos += s.0 + spacing;
                        cr
                    }
                    Axis::Vertical => {
                        let cr = Rect { x: r.x + (r.w - s.0) * alignment.x, y: r.y + pos, w: s.0, h: s.1 };
                        pos += s.1 + spacing;
                        cr
                    }
                    Axis::Depth => Rect { x: r.x + (r.w - s.0) * alignment.x, y: r.y + (r.h - s.1) * alignment.y, w: s.0, h: s.1 },
                };
                place(c, cr, env, out);
            }
        }
        Node::Modified(content, m) => place_modified(content, m, r, env, out),
        Node::Button { label, action, id, pressed } => {
            let plain = matches!(env.button_style, ButtonStyle::Plain | ButtonStyle::Borderless | ButtonStyle::Link);
            if !plain {
                out.push(Item::Bezel { rect: r, style: env.button_style, pressed: *pressed, tint: env.tint.clone(), disabled: env.disabled });
            }
            let inner = if plain { r } else { r.inset(&Insets { top: 3.0, leading: 8.0, bottom: 3.0, trailing: 8.0 }) };
            let (lw, lh) = size(label, Proposal::new(inner.w, inner.h), env);
            let lr = Rect { x: inner.x + (inner.w - lw) / 2.0, y: inner.y + (inner.h - lh) / 2.0, w: lw, h: lh };
            let mut e = env.clone();
            if env.button_style == ButtonStyle::BorderedProminent {
                e.foreground = Some(Paint::Rgba([1.0, 1.0, 1.0, 1.0]));
            } else if plain && env.button_style == ButtonStyle::Link {
                e.foreground = Some(env.tint.clone());
            }
            place(label, lr, &e, out);
            if let (Some(a), false) = (action, env.disabled) {
                out.push(Item::Hit { rect: r, target: HitTarget::Button(a.clone(), id.clone()) });
            }
        }
        Node::Toggle { label, is_on } => {
            let on = crate::render::read_bool_binding(is_on);
            let box_r = Rect { x: r.x, y: r.y + (r.h - 16.0) / 2.0, w: 16.0, h: 16.0 };
            out.push(Item::Checkbox { rect: box_r, on, tint: env.tint.clone() });
            place(label, Rect { x: r.x + 22.0, y: r.y, w: (r.w - 22.0).max(0.0), h: r.h }, env, out);
            if !env.disabled {
                out.push(Item::Hit { rect: r, target: HitTarget::Toggle(is_on.clone()) });
            }
        }
        Node::TextField { text, prompt, secure, on_commit } => out.push(Item::TextInput {
            rect: r,
            binding: text.clone(),
            prompt: prompt.clone(),
            secure: *secure,
            on_commit: on_commit.clone(),
            focus: None,
        }),
        Node::Link { label, url } => {
            let mut e = env.clone();
            e.foreground = Some(env.tint.clone());
            place(label, r, &e, out);
            out.push(Item::Hit { rect: r, target: HitTarget::Link(url.clone()) });
        }
        Node::Progress { fraction, .. } => out.push(Item::ProgressBar { rect: r, fraction: *fraction, tint: env.tint.clone() }),
        Node::Scroll { axes, content } => {
            let (cw, ch) = size(content, Proposal { w: if axes.0 { None } else { Some(r.w) }, h: if axes.1 { None } else { Some(r.h) } }, env);
            out.push(Item::PushClip { rect: r, shape: ShapeKind::Rectangle });
            place(content, Rect { x: r.x, y: r.y, w: cw.max(if axes.0 { 0.0 } else { r.w }), h: ch.max(if axes.1 { 0.0 } else { r.h }) }, env, out);
            out.push(Item::Pop);
        }
        Node::Platform(view) => out.push(Item::Platform { rect: r, view: *view }),
    }
}

/// A short name of an item's kind (for traces).
pub fn item_kind(i: &Item) -> &'static str {
    match i {
        Item::Text { .. } => "text",
        Item::Fill { .. } => "fill",
        Item::Stroke { .. } => "stroke",
        Item::Image { .. } => "image",
        Item::Bezel { .. } => "bezel",
        Item::Checkbox { .. } => "checkbox",
        Item::ProgressBar { .. } => "progress",
        Item::Platform { .. } => "platform",
        Item::TextInput { .. } => "field",
        Item::Shadow { .. } => "shadow",
        Item::PushClip { .. } => "clip",
        Item::PushOpacity(_) => "opacity",
        Item::Masked { .. } => "masked",
        Item::Blended { .. } => "blended",
        Item::Filtered { .. } => "filtered",
        Item::Pop => "pop",
        Item::Hit { .. } => "hit",
        Item::Appear(_) => "appear",
        Item::Disappear(_) => "disappear",
        Item::Tooltip { .. } => "tooltip",
        Item::Shortcut { .. } => "shortcut",
        Item::Hover { .. } => "hover",
        Item::Geometry { .. } => "geometry",
    }
}

/// Items that act on input or lifecycle rather than drawing.
fn is_interactive(i: &Item) -> bool {
    matches!(
        i,
        Item::Platform { .. } | Item::TextInput { .. } | Item::Hit { .. } | Item::Appear(_) | Item::Disappear(_) | Item::Tooltip { .. } | Item::Shortcut { .. } | Item::Hover { .. } | Item::Geometry { .. }
    )
}

fn resolve_fg(p: &Paint, env: &Env) -> Paint {
    match p {
        Paint::Foreground => env.foreground.clone().unwrap_or(Paint::Semantic(Semantic::Primary)),
        other => other.clone(),
    }
}

fn aligned(outer: Rect, w: f64, h: f64, a: Alignment) -> Rect {
    Rect { x: outer.x + (outer.w - w) * a.x, y: outer.y + (outer.h - h) * a.y, w, h }
}

fn place_modified(content: &Node, m: &Modifier, r: Rect, env: &Env, out: &mut Vec<Item>) {
    let env2 = env_for(m, env);
    match m {
        Modifier::Padding(i) => place(content, r.inset(i), &env2, out),
        Modifier::Frame(_, _, a) | Modifier::FlexFrame(_, a) => {
            let (w, h) = size(content, Proposal::new(r.w, r.h), &env2);
            place(content, aligned(r, w.min(r.w), h.min(r.h), *a), &env2, out);
        }
        Modifier::Background(bg, a) => {
            let (w, h) = size(bg, Proposal::new(r.w, r.h), &env2);
            place(bg, aligned(r, w, h, *a), &env2, out);
            place(content, r, &env2, out);
        }
        Modifier::Overlay(ov, a) => {
            place(content, r, &env2, out);
            let (w, h) = size(ov, Proposal::new(r.w, r.h), &env2);
            place(ov, aligned(r, w, h, *a), &env2, out);
        }
        Modifier::Focus(spec) => {
            let start = out.len();
            place(content, r, &env2, out);
            for item in &mut out[start..] {
                if let Item::TextInput { focus, .. } = item {
                    if focus.is_none() {
                        *focus = Some(spec.clone());
                    }
                }
            }
        }
        Modifier::ColorFilter(filter) => {
            let mut body = Vec::new();
            place(content, r, &env2, &mut body);
            let interactive: Vec<Item> = body.iter().filter(|i| is_interactive(i)).cloned().collect();
            out.push(Item::Filtered { content: body, filter: filter.clone() });
            out.extend(interactive);
        }
        Modifier::Blend(mode) => {
            let mut body = Vec::new();
            place(content, r, &env2, &mut body);
            let interactive: Vec<Item> = body.iter().filter(|i| is_interactive(i)).cloned().collect();
            out.push(Item::Blended { content: body, mode: *mode });
            out.extend(interactive);
        }
        Modifier::Mask(mask, a) => {
            let mut body = Vec::new();
            place(content, r, &env2, &mut body);
            let (w, h) = size(mask, Proposal::new(r.w, r.h), &env2);
            let mut shape = Vec::new();
            place(mask, aligned(r, w, h, *a), &env2, &mut shape);
            // Interaction (clicks, fields, platform views, appear actions) still applies
            // to the masked content; only its drawing goes through the mask.
            let interactive: Vec<Item> = body.iter().filter(|i| is_interactive(i)).cloned().collect();
            out.push(Item::Masked { content: body, mask: shape });
            out.extend(interactive);
        }
        Modifier::Opacity(o) => {
            out.push(Item::PushOpacity(*o));
            place(content, r, &env2, out);
            out.push(Item::Pop);
        }
        Modifier::Offset(dx, dy) => place(content, Rect { x: r.x + dx, y: r.y + dy, ..r }, &env2, out),
        Modifier::Position(px, py) => {
            let (w, h) = size(content, Proposal::new(r.w, r.h), &env2);
            place(content, Rect { x: r.x + px - w / 2.0, y: r.y + py - h / 2.0, w, h }, &env2, out);
        }
        Modifier::CornerRadius(radius) => {
            out.push(Item::PushClip { rect: r, shape: ShapeKind::RoundedRectangle(*radius) });
            place(content, r, &env2, out);
            out.push(Item::Pop);
        }
        Modifier::Clip(shape) => {
            out.push(Item::PushClip { rect: r, shape: *shape });
            place(content, r, &env2, out);
            out.push(Item::Pop);
        }
        Modifier::Border(p, w) => {
            place(content, r, &env2, out);
            out.push(Item::Stroke { rect: r, shape: ShapeKind::Rectangle, paint: p.clone(), width: *w });
        }
        Modifier::Shadow(p, radius, dx, dy) => {
            out.push(Item::Shadow { rect: r, shape: ShapeKind::Rectangle, paint: p.clone(), radius: *radius, dx: *dx, dy: *dy });
            place(content, r, &env2, out);
        }
        Modifier::Hidden => {}
        Modifier::OnAppear(c) => {
            out.push(Item::Appear(c.clone()));
            place(content, r, &env2, out);
        }
        Modifier::OnDisappear(c) => {
            out.push(Item::Disappear(c.clone()));
            place(content, r, &env2, out);
        }
        Modifier::OnTap(c, count) => {
            place(content, r, &env2, out);
            if !env2.disabled {
                out.push(Item::Hit { rect: r, target: HitTarget::Tap(c.clone(), *count) });
            }
        }
        Modifier::OnHover(action) => {
            place(content, r, &env2, out);
            out.push(Item::Hover { rect: r, action: action.clone() });
        }
        Modifier::OnGeometry(spec) => {
            place(content, r, &env2, out);
            out.push(Item::Geometry { rect: r, spec: spec.clone() });
        }
        Modifier::KeyboardShortcut(key, modifiers) => {
            let start = out.len();
            place(content, r, &env2, out);
            if !env2.disabled {
                let targets: Vec<HitTarget> = out[start..]
                    .iter()
                    .filter_map(|i| match i {
                        Item::Hit { target, .. } => Some(target.clone()),
                        _ => None,
                    })
                    .collect();
                for target in targets {
                    out.push(Item::Shortcut { key: key.clone(), modifiers: *modifiers, target });
                }
            }
        }
        Modifier::Help(text) => {
            place(content, r, &env2, out);
            out.push(Item::Tooltip { rect: r, text: text.clone() });
        }
        _ => place(content, r, &env2, out),
    }
}

/// Lays out `root` in a `w`×`h` space.
pub fn layout(root: &Node, w: f64, h: f64) -> Vec<Item> {
    let env = Env::default();
    let (cw, ch) = size(root, Proposal::new(w, h), &env);
    let mut out = Vec::new();
    place(root, aligned(Rect { x: 0.0, y: 0.0, w, h }, cw.min(w), ch.min(h), Alignment::CENTER), &env, &mut out);
    out
}

/// The size `root` wants when nothing is proposed (a hosting view's fitting size).
pub fn ideal_size(root: &Node) -> (f64, f64) {
    size(root, Proposal::IDEAL, &Env::default())
}

/// The smallest size `root` accepts when proposed `0×0` (a hosting view's minimum size).
pub fn min_size(root: &Node) -> (f64, f64) {
    size(root, Proposal::new(0.0, 0.0), &Env::default())
}
