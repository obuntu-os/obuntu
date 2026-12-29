//! The resolved view tree: what a SwiftUI view value evaluates to once its `body`s have
//! run. Layout and rendering work on this tree.

use crate::swift::Closure;
use std::rc::Rc;

/// A colour or other fill.
#[derive(Clone, Debug, PartialEq)]
pub enum Paint {
    Rgba([f32; 4]),
    Semantic(Semantic),
    /// An `NSColor` object (resolved when drawing, so it follows the appearance).
    NSColor(usize),
    Opacity(Box<Paint>, f32),
    Linear { stops: Vec<(Paint, f64)>, start: (f64, f64), end: (f64, f64) },
    /// Circles around `center` (a unit point) from `start_radius` to `end_radius` points.
    Radial { stops: Vec<(Paint, f64)>, center: (f64, f64), start_radius: f64, end_radius: f64 },
    /// A sweep around `center` from `start` to `end` (radians, clockwise from trailing).
    Angular { stops: Vec<(Paint, f64)>, center: (f64, f64), start: f64, end: f64 },
    /// The current foreground style.
    Foreground,
}

/// Colours whose value comes from the desktop appearance.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Semantic {
    Primary,
    Secondary,
    Tertiary,
    Quaternary,
    Accent,
    Background,
    Separator,
    Placeholder,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum TextStyle {
    LargeTitle,
    Title,
    Title2,
    Title3,
    Headline,
    Subheadline,
    Body,
    Callout,
    Footnote,
    Caption,
    Caption2,
}

impl TextStyle {
    /// Point size and weight of each text style at the default content size (macOS metrics).
    pub fn metrics(self) -> (f64, u16) {
        match self {
            TextStyle::LargeTitle => (26.0, 400),
            TextStyle::Title => (22.0, 400),
            TextStyle::Title2 => (17.0, 400),
            TextStyle::Title3 => (15.0, 400),
            TextStyle::Headline => (13.0, 700),
            TextStyle::Subheadline => (11.0, 400),
            TextStyle::Body => (13.0, 400),
            TextStyle::Callout => (12.0, 400),
            TextStyle::Footnote => (10.0, 400),
            TextStyle::Caption => (10.0, 400),
            TextStyle::Caption2 => (10.0, 400),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FontDesign {
    Default,
    Monospaced,
    Serif,
    Rounded,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Font {
    pub size: f64,
    /// CSS-style weight (100 ultra light … 900 black).
    pub weight: u16,
    pub italic: bool,
    pub design: FontDesign,
}

impl Default for Font {
    fn default() -> Font {
        Font { size: 13.0, weight: 400, italic: false, design: FontDesign::Default }
    }
}

impl Font {
    pub fn style(s: TextStyle) -> Font {
        let (size, weight) = s.metrics();
        Font { size, weight, ..Font::default() }
    }
}

/// Per-run changes a `Text` carries.
#[derive(Clone, Debug, PartialEq)]
pub enum TextAttr {
    Color(Paint),
    Font(Font),
    Weight(u16),
    Italic,
    Kerning(f64),
    Strikethrough,
    Underline,
    Monospaced,
}

#[derive(Clone, Debug, PartialEq)]
pub struct TextRun {
    pub text: String,
    pub attrs: Vec<TextAttr>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum ImageSource {
    /// An image in an app bundle (`Image("name")`, `Image(_:bundle:)`).
    Named { name: String, bundle: usize },
    /// A symbol (`Image(systemName:)`), drawn from the desktop icon theme.
    System(String),
    /// An `NSImage` object.
    NSImage(usize),
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ImageOptions {
    pub resizable: bool,
    pub template: bool,
    pub aspect: Option<(Option<f64>, bool)>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ShapeKind {
    Rectangle,
    RoundedRectangle(f64),
    Circle,
    Ellipse,
    Capsule,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Axis {
    Horizontal,
    Vertical,
    Depth,
}

/// Alignment along x and y as fractions (0 = leading/top, 0.5 = center, 1 = trailing/bottom).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Alignment {
    pub x: f64,
    pub y: f64,
}

impl Alignment {
    pub const CENTER: Alignment = Alignment { x: 0.5, y: 0.5 };
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Insets {
    pub top: f64,
    pub leading: f64,
    pub bottom: f64,
    pub trailing: f64,
}

/// A two-way connection to a value (a `Binding`): reads and writes go through the app's
/// storage.
#[derive(Clone)]
pub struct Binding {
    /// Copy of the Swift `Binding<Value>` value.
    pub value: Rc<crate::swift::Value>,
    pub value_type: usize,
}

#[derive(Clone)]
pub enum Modifier {
    Padding(Insets),
    /// Explicit frame: width, height, alignment.
    Frame(Option<f64>, Option<f64>, Alignment),
    /// Flexible frame: min/ideal/max width and height, alignment.
    FlexFrame([Option<f64>; 6], Alignment),
    Background(Rc<Node>, Alignment),
    Overlay(Rc<Node>, Alignment),
    /// Shows the content only where the mask view is opaque.
    Mask(Rc<Node>, Alignment),
    /// Runs `(Bool) -> Void` when the pointer enters (`true`) or leaves the content.
    OnHover(Rc<Closure>),
    /// Tells the app when something it measures of the content changes.
    OnGeometry(Rc<crate::lifetimes::GeometrySpec>),
    /// Ties the text fields of the content to a `@FocusState`.
    Focus(Rc<FocusSpec>),
    /// Changes the colours of everything the content draws.
    ColorFilter(ColorFilter),
    /// Composites the content onto what is behind it with a blend mode
    /// (`BlendMode` case index).
    Blend(u8),
    Foreground(Paint),
    Font(Font),
    FontWeight(u16),
    Opacity(f64),
    Offset(f64, f64),
    CornerRadius(f64),
    Clip(ShapeKind),
    Border(Paint, f64),
    Shadow(Paint, f64, f64, f64),
    Disabled(bool),
    Hidden,
    FixedSize(bool, bool),
    LineLimit(Option<usize>),
    LayoutPriority(f64),
    TextAlignment(f64),
    OnAppear(Rc<Closure>),
    OnDisappear(Rc<Closure>),
    OnTap(Rc<Closure>, usize),
    Help(String),
    AspectRatio(Option<f64>, bool),
    Tint(Paint),
    Position(f64, f64),
    /// Applies no visual change (accessibility, identifiers, and other metadata).
    Metadata,
    ButtonStyle(ButtonStyle),
    KeyboardShortcut(String, u64),
}

#[derive(Clone, Debug, PartialEq)]
pub enum ColorFilter {
    Contrast(f64),
    Brightness(f64),
    /// 1 leaves colours alone, 0 is gray (`grayscale(x)` is a saturation of `1 - x`).
    Saturation(f64),
    /// Radians.
    HueRotation(f64),
    Invert,
    Multiply(Paint),
}

/// `focused(_:)` / `focused(_:equals:)`: the field has focus exactly when the focus
/// state holds `equals` (`true` for the `Bool` form).
pub struct FocusSpec {
    /// Copy of the `FocusState<V>.Binding` value.
    pub binding: crate::swift::Value,
    pub equals: crate::swift::Value,
    /// `V: Equatable` witness table.
    pub equatable: usize,
}

impl FocusSpec {
    pub fn is_focused(&self) -> bool {
        let v = self.current();
        crate::swift::values_equal(v.addr(), self.equals.addr(), self.equals.meta, self.equatable)
    }

    fn current(&self) -> crate::swift::Value {
        crate::swift::Value::init_with(self.equals.meta, |dst| crate::state::focus_binding_read(self.binding.addr(), self.binding.meta, dst))
    }

    /// Records that the field gained focus (stores `equals`) or lost it (stores the reset
    /// value: `false` / `nil`), when that changes what the state holds.
    pub fn set_focused(&self, focused: bool) {
        if focused == self.is_focused() {
            return;
        }
        if focused {
            crate::state::focus_binding_write(self.binding.addr(), self.binding.meta, self.equals.addr());
        } else {
            crate::state::focus_binding_reset(self.binding.addr(), self.binding.meta);
        }
    }
}

impl std::fmt::Debug for FocusSpec {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("FocusSpec")
    }
}

impl PartialEq for FocusSpec {
    fn eq(&self, other: &Self) -> bool {
        std::ptr::eq(self, other)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ButtonStyle {
    Automatic,
    Bordered,
    BorderedProminent,
    Borderless,
    Plain,
    Link,
}

#[derive(Clone)]
pub enum Node {
    Empty,
    Text(Vec<TextRun>),
    Paint(Paint),
    Image(ImageSource, ImageOptions),
    Shape { kind: ShapeKind, fill: Paint, stroke: Option<f64> },
    Stack { axis: Axis, alignment: Alignment, spacing: Option<f64>, children: Vec<Node> },
    /// Several views in a row (from `TupleView`, `ForEach`, `Group`), placed by the
    /// enclosing container.
    List(Vec<Node>),
    Spacer(Option<f64>),
    Divider,
    Modified(Rc<Node>, Modifier),
    /// `id` is the button's position, which identifies it across evaluations.
    Button { label: Rc<Node>, action: Option<Rc<Closure>>, id: Rc<[u32]>, pressed: bool },
    Toggle { label: Rc<Node>, is_on: Binding },
    TextField { text: Binding, prompt: String, secure: bool, on_commit: Option<Rc<Closure>> },
    Link { label: Rc<Node>, url: String },
    Progress { fraction: Option<f64>, label: Rc<Node> },
    Scroll { axes: (bool, bool), content: Rc<Node> },
    /// A real `NSView` (from `NSViewRepresentable` and native controls).
    Platform(usize),
}

impl Node {
    /// Children as the enclosing container sees them: lists are flattened and empty views
    /// dropped.
    pub fn flatten(nodes: Vec<Node>) -> Vec<Node> {
        let mut out = Vec::new();
        for n in nodes {
            match n {
                Node::List(children) => out.extend(Node::flatten(children)),
                Node::Empty => {}
                other => out.push(other),
            }
        }
        out
    }
}
