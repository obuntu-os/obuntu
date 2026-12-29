//! Evaluation: a view value and its type become a resolved [`Node`].
//!
//! SwiftUI's own types are read directly from their values; any other type is an app view
//! whose `body` witness is called (after its `@State` properties are linked to their
//! storage) and whose body is evaluated in turn.

use crate::control_styles::{Configuration, Kind, Style};
use crate::core_types::*;
use crate::model::{Alignment, Axis, ColorFilter, ImageOptions, Insets, Modifier, Node, Paint, ShapeKind};
use crate::protocols::{protocols, view_protocol};
use crate::lifetimes::TaskSpec;
use crate::swift::{Closure, Value};
use crate::types::{arg, type_of};
use obuntu_abi_swift::metadata::{
    metadata_kind, swift_conformsToProtocol, swift_getAssociatedTypeWitness, value_enum_tag_single_payload, KIND_OPTIONAL,
    KIND_TUPLE,
};
use std::ffi::c_void;
use std::rc::Rc;

/// What a runtime-implemented view holds (the payload of its runtime object).
pub enum ViewSpec {
    Node(Node),
    /// Another view value, evaluated in place (`AnyView`).
    Wrapped(Value),
    Button { label: Value, action: Option<Rc<Closure>>, role: Option<u8> },
    Toggle { label: Value, is_on: Value },
    TextField { text: Value, prompt: String, secure: bool, on_commit: Option<Rc<Closure>> },
    Link { label: Value, url: String },
    Progress { fraction: Option<f64>, label: Option<Value> },
    Scroll { axes: (bool, bool), content: Value },
    Stack { axis: Axis, alignment: Alignment, spacing: Option<f64>, content: Value },
    Label { title: Value, icon: Value },
    Labeled { label: Value, content: Value },
    DisclosureGroup { label: Value, content: Value, is_expanded: Value },
    /// Views from a builder closure evaluated with an argument each (`ForEach`).
    Each(Vec<Value>),
    /// A container whose content is laid out like a vertical stack (`List`, `Form`).
    Container(Value),
}

/// What a runtime-implemented modifier holds.
pub enum ModSpec {
    Plain(Modifier),
    Background(Value, Alignment),
    Overlay(Value, Alignment),
    Mask(Value, Alignment),
    /// An app-defined control style for the content.
    Style(Rc<Style>),
    /// `onChange(of:)`: what to compare with the last evaluation, and what to call.
    Change { value: Value, equatable: usize, initial: bool, action: Rc<Closure>, takes: Takes },
    /// An `@Observable` object injected into the environment by `.environment(obj)`.
    EnvObservable(usize, usize),
    /// `onModifierKeysChanged`: which keys, whether to call at once, and what.
    Keys { mask: u64, initial: bool, action: Rc<Closure> },
    Task(Rc<TaskSpec>),
    /// One of SwiftUI's own label styles.
    LabelParts(LabelParts),
    /// A sheet, popover, or alert presentation driven by a binding.
    Present(Rc<crate::present::PresentationSpec>),
    /// Modifiers that change nothing visible here (accessibility, focus, drag & drop
    /// registration without a running drop session, ...).
    Inert,
}

const TASK: &str = "7SwiftUI13_TaskModifierV";
const TASK2: &str = "7SwiftUI14_TaskModifier2V";
const TASK_VALUE: &str = "7SwiftUI18_TaskValueModifierV";
const TASK_VALUE2: &str = "7SwiftUI19_TaskValueModifier2V";

/// What of a `Label` there is to see.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum LabelParts {
    Both,
    Icon,
    Title,
}

/// What an `onChange` action is given.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Takes {
    Nothing,
    New,
    OldAndNew,
    /// The same, one word each, where the type is known and so not passed by address.
    OldAndNewWords,
}

/// A value an `onChange` watches, as of this evaluation.
pub struct Watched {
    /// Position in the view tree, which tells it from others.
    pub path: Vec<u32>,
    pub value: Value,
    equatable: usize,
    initial: bool,
    action: Rc<Closure>,
    takes: Takes,
}
impl Watched {
    /// The call to make now that the value was `before` in the last evaluation, if any.
    pub fn call(&self, before: Option<Value>) -> Option<Box<dyn FnOnce()>> {
        let before = before.filter(|b| b.meta == self.value.meta);
        let changed = match &before {
            Some(b) => !crate::swift::values_equal(b.addr(), self.value.addr(), self.value.meta, self.equatable),
            None => self.initial,
        };
        if !changed {
            return None;
        }
        let (action, takes, new) = (self.action.clone(), self.takes, self.value.clone());
        let old = before.unwrap_or_else(|| new.clone());
        Some(Box::new(move || {
            let (o, n) = (old.addr() as u64, new.addr() as u64);
            match takes {
                Takes::Nothing => action.call(0, &[], &[]),
                Takes::New => action.call(0, &[n], &[]),
                Takes::OldAndNew => action.call(0, &[o, n], &[]),
                // SAFETY: values of one word.
                Takes::OldAndNewWords => action.call(0, &[old.addr(), new.addr()].map(|a| unsafe { *(a as *const u64) }), &[]),
            };
        }))
    }
}

pub struct Evaluator {
    /// What the evaluated views' `onChange` modifiers watch.
    pub watched: Vec<Watched>,
    /// Whether one of them watches the modifier keys.
    pub watches_keys: bool,
    /// The `.task`s of the evaluated views.
    pub tasks: Vec<(Vec<u32>, Rc<TaskSpec>)>,
    /// The `.sheet` / `.popover` / `.alert` presentations of the evaluated views.
    pub presentations: Vec<(Vec<u32>, Rc<crate::present::PresentationSpec>)>,
    pub host: u64,
    pub size: (f64, f64),
    path: Vec<u32>,
    depth: usize,
    /// Content of the `ViewModifier` whose body is being evaluated.
    modifier_content: Vec<Node>,
    /// Control styles in effect, innermost last; `None` puts a kind back to its own look.
    pub styles: Vec<(Kind, Option<Rc<Style>>)>,
    /// What labels show here, innermost last.
    labels: Vec<LabelParts>,
}

impl Evaluator {
    pub fn new(host: u64) -> Self {
        Self::with_size(host, (0.0, 0.0))
    }

    pub fn with_size(host: u64, size: (f64, f64)) -> Self {
        Evaluator { watched: Vec::new(), watches_keys: false, tasks: Vec::new(), presentations: Vec::new(), host, size, path: Vec::new(), depth: 0, modifier_content: Vec::new(), styles: Vec::new(), labels: Vec::new() }
    }

    /// Position of the view being evaluated.
    pub fn path(&self) -> &[u32] {
        &self.path
    }

    pub fn child<R>(&mut self, i: u32, f: impl FnOnce(&mut Self) -> R) -> R {
        self.path.push(i);
        let r = f(self);
        self.path.pop();
        r
    }

    /// Evaluates the view value at `ptr` of type `meta`.
    pub fn eval(&mut self, ptr: usize, meta: usize) -> Node {
        if meta < 0x1000 || self.depth > 400 {
            return Node::Empty;
        }
        self.depth += 1;
        if crate::trace() && std::env::var_os("OBUNTU_MAC_TRACE_SWIFTUI_EVAL").is_some() {
            let size = obuntu_abi_swift::metadata::metadata_size(meta as *const c_void);
            let words: Vec<String> = (0..size.div_ceil(8).min(4)).map(|i| format!("{:#x}", unsafe { *((ptr + i * 8) as *const u64) })).collect();
            eprintln!("[swiftui] {:indent$}eval {} @{ptr:#x} size {size} [{}]", "", type_name(meta), words.join(" "), indent = self.depth);
        }
        let n = self.eval_inner(ptr, meta);
        self.depth -= 1;
        n
    }

    fn eval_inner(&mut self, ptr: usize, meta: usize) -> Node {
        if metadata_kind(meta as *const c_void) == KIND_OPTIONAL {
            let wrapped = arg(meta, 0);
            return if value_enum_tag_single_payload(wrapped as *const c_void, ptr as *const u8, 1) == 0 {
                self.child(0, |e| e.eval(ptr, wrapped))
            } else {
                Node::Empty
            };
        }
        let offs = || field_offsets(meta);
        match type_of(meta) {
            Some(TEXT) => Node::Text(crate::values::read_text(ptr)),
            Some(EMPTY_VIEW) => Node::Empty,
            Some(SPACER) => Node::Spacer(read_opt_f64(ptr)),
            Some(DIVIDER) => Node::Divider,
            Some(COLOR) => Node::Paint(crate::values::read_color(word(ptr))),
            Some(IMAGE) => match crate::values::read_image(word(ptr)) {
                Some((src, opts)) => Node::Image(src, opts),
                None => Node::Empty,
            },
            Some(TUPLE_VIEW) => self.eval_tuple(ptr, arg(meta, 0)),
            Some(GROUP) => self.child(0, |e| e.eval(ptr, arg(meta, 0))),
            Some(GEOMETRY_READER) => {
                let Some(cl) = Closure::read(ptr) else {
                    return Node::Empty;
                };
                let content_ty = arg(meta, 0);
                if content_ty < 0x1000 {
                    return Node::Empty;
                }
                let (w, h) = if self.size.0 > 0.0 && self.size.1 > 0.0 {
                    self.size
                } else {
                    (800.0, 600.0)
                };
                let proxy = [0.0f64, 0.0, w, h];
                let out = Value::init_with(content_ty, |buf| {
                    cl.call(buf, &[proxy.as_ptr() as u64], &[]);
                });
                self.child(0, |e| e.eval(out.addr(), content_ty))
            }
            Some(VSTACK) | Some(HSTACK) | Some(ZSTACK) => {
                let o = offs();
                let kind = type_of(meta);
                let (axis, alignment, spacing) = match kind {
                    Some(VSTACK) => (Axis::Vertical, Alignment { x: h_align(word(ptr)), y: 0.5 }, read_opt_f64(ptr + 8)),
                    Some(HSTACK) => (Axis::Horizontal, Alignment { x: 0.5, y: v_align(word(ptr)) }, read_opt_f64(ptr + 8)),
                    _ => (Axis::Depth, read_alignment(ptr), None),
                };
                let content = self.child(0, |e| e.eval(ptr + o[1], arg(meta, 0)));
                Node::Stack { axis, alignment, spacing, children: Node::flatten(vec![content]) }
            }
            Some(GRID) => {
                let tree = crate::types::generic(VARIADIC_TREE, &[crate::types::meta(GRID_LAYOUT), arg(meta, 0)]);
                self.eval(ptr, tree)
            }
            Some(GRID_ROW) => {
                let o = offs();
                let y = if unsafe { *((ptr + 8) as *const u8) } & 1 == 0 {
                    v_align(word(ptr))
                } else {
                    0.5
                };
                let content = self.child(0, |e| e.eval(ptr + o[1], arg(meta, 0)));
                Node::Stack {
                    axis: Axis::Horizontal,
                    alignment: Alignment { x: 0.0, y },
                    spacing: Some(8.0),
                    children: Node::flatten(vec![content]),
                }
            }
            Some(VARIADIC_TREE) => {
                let o = offs();
                let root_ty = arg(meta, 0);
                let content = self.child(0, |e| e.eval(ptr + o[1], arg(meta, 1)));
                match type_of(root_ty) {
                    Some(GRID_LAYOUT) => Node::Stack {
                        axis: Axis::Vertical,
                        alignment: read_alignment(ptr + o[0]),
                        spacing: read_opt_f64(ptr + o[0] + 32),
                        children: Node::flatten(vec![content]),
                    },
                    Some(VSTACK_LAYOUT) => Node::Stack {
                        axis: Axis::Vertical,
                        alignment: Alignment { x: h_align(word(ptr + o[0])), y: 0.5 },
                        spacing: read_opt_f64(ptr + o[0] + 8),
                        children: Node::flatten(vec![content]),
                    },
                    Some(HSTACK_LAYOUT) => Node::Stack {
                        axis: Axis::Horizontal,
                        alignment: Alignment { x: 0.5, y: v_align(word(ptr + o[0])) },
                        spacing: read_opt_f64(ptr + o[0] + 8),
                        children: Node::flatten(vec![content]),
                    },
                    Some(ZSTACK_LAYOUT) => Node::Stack {
                        axis: Axis::Depth,
                        alignment: read_alignment(ptr + o[0]),
                        spacing: None,
                        children: Node::flatten(vec![content]),
                    },
                    _ => content,
                }
            }
            Some(MODIFIED) => {
                let o = offs();
                let (mptr, mmeta) = (ptr + o[1], arg(meta, 1));
                // Environment modifiers set values for the content they wrap.
                match type_of(mmeta) {
                    Some(ENV_WRITER) => {
                        let mo = field_offsets(mmeta);
                        let kp = word(mptr + mo[0]) as usize;
                        let val_ptr = mptr + mo[1];
                        let val_ty = arg(mmeta, 0);
                        let n = crate::env_values::with_keypath_value(kp, val_ty, val_ptr, || {
                            self.child(0, |e| e.eval(ptr + o[0], arg(meta, 0)))
                        });
                        if let Some(idx) = crate::env_values::key_of_keypath(kp) {
                            let visual = match crate::env_values::key_name(idx) {
                                "foregroundColor" => {
                                    let c = word(val_ptr);
                                    (c != 0).then(|| Modifier::Foreground(crate::values::read_color(c)))
                                }
                                "tintColor" => {
                                    let c = word(val_ptr);
                                    (c != 0).then(|| Modifier::Tint(crate::values::read_color(c)))
                                }
                                "tint" => {
                                    let s = word(val_ptr);
                                    (s != 0).then(|| {
                                        Modifier::Tint(crate::styles::read_shape_style(
                                            val_ptr,
                                            crate::types::meta("7SwiftUI13AnyShapeStyleV"),
                                        ))
                                    })
                                }
                                "font" => crate::values::read_font(word(val_ptr)).map(Modifier::Font),
                                "lineLimit" => {
                                    let l = (unsafe { *((val_ptr + 8) as *const u8) } & 1 == 0)
                                        .then(|| word(val_ptr) as usize);
                                    Some(Modifier::LineLimit(l))
                                }
                                "multilineTextAlignment" => {
                                    let tag = unsafe { *(val_ptr as *const u8) };
                                    Some(Modifier::TextAlignment(tag as f64 / 2.0))
                                }
                                _ => None,
                            };
                            if let Some(m) = visual {
                                return Node::Modified(Rc::new(n), m);
                            }
                        }
                        return n;
                    }
                    Some(ENV_TRANSFORM) => {
                        let mo = field_offsets(mmeta);
                        let kp = word(mptr + mo[0]) as usize;
                        if kp < 0x1000 {
                            return self.child(0, |e| e.eval(ptr + o[0], arg(meta, 0)));
                        }
                        let transform = Closure::read(mptr + mo[1]);
                        let is_en = crate::env_values::key_of_keypath(kp)
                            == Some(crate::env_values::is_enabled_key());
                        return crate::env_values::with_transformed_value(kp, arg(mmeta, 0), transform, || {
                            let n = self.child(0, |e| e.eval(ptr + o[0], arg(meta, 0)));
                            if is_en {
                                let mut enabled = 1u8;
                                crate::env_values::read_key(
                                    crate::env_values::is_enabled_key(),
                                    &mut enabled as *mut u8 as usize,
                                );
                                if enabled == 0 {
                                    return Node::Modified(Rc::new(n), Modifier::Disabled(true));
                                }
                            }
                            n
                        });
                    }
                    Some(OB_MODIFIER) => match crate::boxes::get::<ModSpec>(word(mptr) as usize) {
                        Some(ModSpec::Style(style)) => {
                            self.styles.push((style.kind, Some(style.clone())));
                            let n = self.child(0, |e| e.eval(ptr + o[0], arg(meta, 0)));
                            self.styles.pop();
                            return n;
                        }
                        Some(ModSpec::LabelParts(parts)) => {
                            self.styles.push((Kind::Label, None));
                            self.labels.push(*parts);
                            let n = self.child(0, |e| e.eval(ptr + o[0], arg(meta, 0)));
                            self.labels.pop();
                            self.styles.pop();
                            return n;
                        }
                        Some(ModSpec::EnvObservable(ty, obj)) => {
                            return crate::env_values::with_observable(*ty, *obj, || {
                                self.child(0, |e| e.eval(ptr + o[0], arg(meta, 0)))
                            });
                        }
                        // SwiftUI's own button styles replace an app one from further out.
                        Some(ModSpec::Plain(m @ Modifier::ButtonStyle(_))) => {
                            self.styles.push((Kind::Button, None));
                            let n = self.child(0, |e| e.eval(ptr + o[0], arg(meta, 0)));
                            self.styles.pop();
                            return Node::Modified(Rc::new(n), m.clone());
                        }
                        // `\.isEnabled` is false for everything inside `.disabled(true)`.
                        Some(ModSpec::Plain(m @ Modifier::Disabled(true))) => {
                            let n = crate::env_values::with_disabled(|| self.child(0, |e| e.eval(ptr + o[0], arg(meta, 0))));
                            return Node::Modified(Rc::new(n), m.clone());
                        }
                        _ => {}
                    },
                    _ => {}
                }
                let content = self.child(0, |e| e.eval(ptr + o[0], arg(meta, 0)));
                self.child(1, |e| e.apply_modifier(content, ptr + o[1], arg(meta, 1)))
            }
            Some(CONDITIONAL) => {
                let case = obuntu_abi_swift::tuple_meta::host_enum_case(ptr as *const c_void, crate::types::generic(CONDITIONAL_STORAGE, &[arg(meta, 0), arg(meta, 1)]) as *const c_void);
                let ty = arg(meta, case.min(1) as usize);
                self.child(case, |e| e.eval(ptr, ty))
            }
            Some(SUBSCRIPTION_VIEW) => {
                let o = offs();
                self.child(0, |e| e.eval(ptr + o[0], arg(meta, 1)))
            }
            Some(ID_VIEW) => {
                let o = offs();
                self.child(0, |e| e.eval(ptr + o[0], arg(meta, 0)))
            }
            Some(VIEW_MODIFIER_CONTENT) => self.modifier_content.last().cloned().unwrap_or(Node::Empty),
            Some(RECTANGLE) => shape(ShapeKind::Rectangle),
            Some(CIRCLE) => shape(ShapeKind::Circle),
            Some(ELLIPSE) => shape(ShapeKind::Ellipse),
            Some(CAPSULE) => shape(ShapeKind::Capsule),
            Some(ROUNDED_RECTANGLE) | Some("7SwiftUI22UnevenRoundedRectangleV") => {
                shape(ShapeKind::RoundedRectangle(unsafe { *(ptr as *const f64) }))
            }
            Some(
                t @ (RECTANGLE_INSET
                | CIRCLE_INSET
                | ELLIPSE_INSET
                | CAPSULE_INSET
                | ROUNDED_RECTANGLE_INSET
                | UNEVEN_ROUNDED_RECTANGLE_INSET),
            ) => {
                let o = offs();
                let amt = unsafe { *((ptr + o[1]) as *const f64) };
                let kind = match t {
                    CIRCLE_INSET => ShapeKind::Circle,
                    ELLIPSE_INSET => ShapeKind::Ellipse,
                    CAPSULE_INSET => ShapeKind::Capsule,
                    ROUNDED_RECTANGLE_INSET | UNEVEN_ROUNDED_RECTANGLE_INSET => {
                        ShapeKind::RoundedRectangle((unsafe { *(ptr as *const f64) } - amt).max(0.0))
                    }
                    _ => ShapeKind::Rectangle,
                };
                let n = shape(kind);
                if amt > 0.0 {
                    Node::Modified(Rc::new(n), Modifier::Padding(Insets { top: amt, leading: amt, bottom: amt, trailing: amt }))
                } else {
                    n
                }
            }
            Some(SHAPE_VIEW) => {
                let o = offs();
                let fill = crate::styles::read_shape_style(ptr + o[1], arg(meta, 1));
                let apply = |n: Node| match n {
                    Node::Shape { kind, stroke, .. } => Node::Shape { kind, fill: fill.clone(), stroke },
                    _ => Node::Shape { kind: ShapeKind::Rectangle, fill: fill.clone(), stroke: None },
                };
                match self.eval(ptr + o[0], arg(meta, 0)) {
                    Node::Modified(inner, m @ Modifier::Padding(_)) => Node::Modified(Rc::new(apply((*inner).clone())), m),
                    other => apply(other),
                }
            }
            Some(STROKED_SHAPE) => {
                let o = offs();
                let width = unsafe { *((ptr + o[1]) as *const f64) };
                let apply = |n: Node| match n {
                    Node::Shape { kind, fill, .. } => Node::Shape { kind, fill, stroke: Some(width) },
                    other => other,
                };
                match self.eval(ptr + o[0], arg(meta, 0)) {
                    Node::Modified(inner, m @ Modifier::Padding(_)) => Node::Modified(Rc::new(apply((*inner).clone())), m),
                    other => apply(other),
                }
            }
            Some(FILL_VIEW) => {
                let sv = crate::types::generic(SHAPE_VIEW, &[arg(meta, 0), arg(meta, 1)]);
                let bg = crate::types::generic(BACKGROUND, &[arg(meta, 2)]);
                self.eval(ptr, crate::types::generic(MODIFIED, &[sv, bg]))
            }
            Some(STROKE_VIEW) => {
                let stroked = crate::types::generic(STROKED_SHAPE, &[arg(meta, 0)]);
                let sv = crate::types::generic(SHAPE_VIEW, &[stroked, arg(meta, 1)]);
                let bg = crate::types::generic(BACKGROUND, &[arg(meta, 2)]);
                self.eval(ptr, crate::types::generic(MODIFIED, &[sv, bg]))
            }
            Some(STROKE_BORDER_VIEW) => {
                let o = offs();
                let inset = crate::core_types::inset_shape_type(arg(meta, 0));
                let stroked = crate::types::generic(STROKED_SHAPE, &[inset]);
                let sv = crate::types::generic(SHAPE_VIEW, &[stroked, arg(meta, 1)]);
                let bg = crate::types::generic(BACKGROUND, &[arg(meta, 2)]);
                self.eval(ptr + o[1], crate::types::generic(MODIFIED, &[sv, bg]))
            }
            Some(_) => self.eval_runtime_view(word(ptr)),
            None => self.eval_app_view(ptr, meta),
        }
    }

    fn eval_tuple(&mut self, ptr: usize, tuple_meta: usize) -> Node {
        if metadata_kind(tuple_meta as *const c_void) != KIND_TUPLE {
            return self.child(0, |e| e.eval(ptr, tuple_meta));
        }
        let words = tuple_meta as *const usize;
        let n = unsafe { *words.add(1) }.min(64);
        let mut children = Vec::with_capacity(n);
        for i in 0..n {
            let (ty, off) = unsafe { (*words.add(3 + 2 * i), *words.add(4 + 2 * i)) };
            children.push(self.child(i as u32, |e| e.eval(ptr + off, ty)));
        }
        Node::List(children)
    }

    /// Views implemented here whose value is one runtime-object reference.
    fn eval_runtime_view(&mut self, obj: u64) -> Node {
        let Some(spec) = crate::boxes::get::<ViewSpec>(obj as usize) else { return Node::Empty };
        match spec {
            ViewSpec::Node(n) => n.clone(),
            ViewSpec::Wrapped(v) => self.child(0, |e| e.eval(v.addr(), v.meta)),
            ViewSpec::Button { label, action, role } => {
                let id: Rc<[u32]> = self.path.as_slice().into();
                let pressed = crate::host::is_pressed(self.host, &id);
                if let Some(style) = self.style_for(&[Kind::Button, Kind::PrimitiveButton]) {
                    let c = Configuration {
                        parts: [Some(label.clone()), None],
                        pressed,
                        role: *role,
                        action: action.clone(),
                        ..Default::default()
                    };
                    if let Some(look) = self.styled(&style, c) {
                        // A primitive style triggers the action itself.
                        let action = (style.kind == Kind::Button).then(|| action.clone()).flatten();
                        let button = Node::Button { label: Rc::new(look), action, id, pressed };
                        return Node::Modified(Rc::new(button), Modifier::ButtonStyle(crate::model::ButtonStyle::Plain));
                    }
                }
                Node::Button { label: Rc::new(self.child(0, |e| e.eval(label.addr(), label.meta))), action: action.clone(), id, pressed }
            }
            ViewSpec::Toggle { label, is_on } => {
                if let Some(style) = self.style_for(&[Kind::Toggle]) {
                    let c = Configuration { parts: [Some(label.clone()), None], is_on: Some(is_on.clone()), ..Default::default() };
                    if let Some(look) = self.styled(&style, c) {
                        return look;
                    }
                }
                Node::Toggle {
                    label: Rc::new(self.child(0, |e| e.eval(label.addr(), label.meta))),
                    is_on: crate::model::Binding { value: Rc::new(is_on.clone()), value_type: is_on.meta },
                }
            }
            ViewSpec::TextField { text, prompt, secure, on_commit } => {
                if let Some(style) = self.style_for(&[Kind::TextField]) {
                    if let Some(look) = self.styled_text_field(&style, obj) {
                        return look;
                    }
                }
                Node::TextField {
                    text: crate::model::Binding { value: Rc::new(text.clone()), value_type: text.meta },
                    prompt: prompt.clone(),
                    secure: *secure,
                    on_commit: on_commit.clone(),
                }
            }
            ViewSpec::Link { label, url } => Node::Link {
                label: Rc::new(self.child(0, |e| e.eval(label.addr(), label.meta))),
                url: url.clone(),
            },
            ViewSpec::Progress { fraction, label } => {
                if let Some(style) = self.style_for(&[Kind::Progress]) {
                    let c = Configuration { parts: [label.clone(), None], fraction: *fraction, ..Default::default() };
                    if let Some(look) = self.styled(&style, c) {
                        return look;
                    }
                }
                Node::Progress {
                    fraction: *fraction,
                    label: Rc::new(match label {
                        Some(l) => self.child(0, |e| e.eval(l.addr(), l.meta)),
                        None => Node::Empty,
                    }),
                }
            }
            ViewSpec::Scroll { axes, content } => Node::Scroll {
                axes: *axes,
                content: Rc::new(self.child(0, |e| e.eval(content.addr(), content.meta))),
            },
            ViewSpec::Stack { axis, alignment, spacing, content } => {
                let c = self.child(0, |e| e.eval(content.addr(), content.meta));
                Node::Stack { axis: *axis, alignment: *alignment, spacing: *spacing, children: Node::flatten(vec![c]) }
            }
            ViewSpec::Label { title, icon } => {
                if let Some(style) = self.style_for(&[Kind::Label]) {
                    let c = Configuration { parts: [Some(title.clone()), Some(icon.clone())], ..Default::default() };
                    if let Some(look) = self.styled(&style, c) {
                        return look;
                    }
                }
                let parts = self.labels.last().copied().unwrap_or(LabelParts::Both);
                if parts == LabelParts::Title {
                    return self.child(1, |e| e.eval(title.addr(), title.meta));
                }
                let icon = self.child(0, |e| e.eval(icon.addr(), icon.meta));
                if parts == LabelParts::Icon {
                    return icon;
                }
                let title = self.child(1, |e| e.eval(title.addr(), title.meta));
                Node::Stack {
                    axis: Axis::Horizontal,
                    alignment: Alignment::CENTER,
                    spacing: Some(6.0),
                    children: Node::flatten(vec![icon, title]),
                }
            }
            ViewSpec::Labeled { label, content } => {
                if let Some(style) = self.style_for(&[Kind::Labeled]) {
                    let c = Configuration { parts: [Some(label.clone()), Some(content.clone())], ..Default::default() };
                    if let Some(look) = self.styled(&style, c) {
                        return look;
                    }
                }
                let label = self.child(0, |e| e.eval(label.addr(), label.meta));
                let content = self.child(1, |e| e.eval(content.addr(), content.meta));
                Node::Stack {
                    axis: Axis::Horizontal,
                    alignment: Alignment::CENTER,
                    spacing: Some(8.0),
                    children: Node::flatten(vec![label, content]),
                }
            }
            ViewSpec::DisclosureGroup { label, content, is_expanded } => {
                if let Some(style) = self.style_for(&[Kind::DisclosureGroup]) {
                    let c = Configuration {
                        parts: [Some(label.clone()), Some(content.clone())],
                        is_on: Some(is_expanded.clone()),
                        ..Default::default()
                    };
                    if let Some(look) = self.styled(&style, c) {
                        return look;
                    }
                }
                let label = self.child(0, |e| e.eval(label.addr(), label.meta));
                let content = self.child(1, |e| e.eval(content.addr(), content.meta));
                Node::Stack {
                    axis: Axis::Vertical,
                    alignment: Alignment { x: 0.0, y: 0.5 },
                    spacing: Some(4.0),
                    children: Node::flatten(vec![label, content]),
                }
            }
            ViewSpec::Each(items) => {
                let children = items.iter().enumerate().map(|(i, v)| self.child(i as u32, |e| e.eval(v.addr(), v.meta))).collect();
                Node::List(children)
            }
            ViewSpec::Container(content) => {
                let c = self.child(0, |e| e.eval(content.addr(), content.meta));
                Node::Stack {
                    axis: Axis::Vertical,
                    alignment: Alignment { x: 0.0, y: 0.5 },
                    spacing: Some(8.0),
                    children: Node::flatten(vec![c]),
                }
            }
        }
    }

    /// An app view: its `body`, evaluated.
    fn eval_app_view(&mut self, ptr: usize, meta: usize) -> Node {
        // Representables are `View`s whose `body` is `Never`: their platform view stands in.
        if let Some(n) = crate::representable::eval_representable(self.host, &self.path, ptr, meta) {
            return n;
        }
        let wt = swift_conformsToProtocol(meta as *const c_void, view_protocol() as *const c_void) as usize;
        if wt == 0 {
            if crate::trace() {
                let d = obuntu_abi_swift::metadata::swift_getTypeContextDescriptor(meta as *const c_void) as usize;
                eprintln!(
                    "[swiftui] {} is not a View (metadata {meta:#x} kind {:#x}, descriptor {d:#x}, View {:#x})",
                    type_name(meta),
                    metadata_kind(meta as *const c_void),
                    view_protocol()
                );
            }
            return Node::Empty;
        }
        let p = protocols();
        let (Some(body_slot), Some(_)) = (p.slot("_$s7SwiftUI4ViewP4body4BodyQzvgTq"), p.slot("_$s4Body7SwiftUI4ViewPTl")) else {
            return Node::Empty;
        };
        let body_type = swift_getAssociatedTypeWitness(
            0,
            wt as *const c_void,
            meta as *const c_void,
            p.base(view_protocol()) as *const c_void,
            p.requirement("_$s4Body7SwiftUI4ViewPTl") as *const c_void,
        )
        .value as usize;
        let body_fn = unsafe { *((wt as *const usize).add(body_slot)) };
        if body_type < 0x1000 || body_fn < 0x1000 {
            if crate::trace() {
                eprintln!("[swiftui] {}: no body (type {body_type:#x}, witness {body_fn:#x})", type_name(meta));
            }
            return Node::Empty;
        }
        crate::state::link_state(self.host, &self.path, ptr, meta);
        if crate::trace() {
            let words: Vec<String> = (0..1).map(|i| format!("{:#x}", unsafe { *((wt as *const usize).add(i)) })).collect();
            eprintln!(
                "[swiftui] {:indent$}{} → body {} (witness {body_fn:#x} at slot {body_slot}, table {wt:#x} [{}])",
                "",
                type_name(meta),
                type_name(body_type),
                words.join(" "),
                indent = self.depth
            );
        }
        let body = Value::init_with(body_type, |buf| {
            crate::swift::call(body_fn, ptr, buf, &[meta as u64, wt as u64]);
        });
        self.child(0, |e| e.eval(body.addr(), body.meta))
    }

    fn apply_modifier(&mut self, content: Node, ptr: usize, meta: usize) -> Node {
        if crate::trace() && std::env::var_os("OBUNTU_MAC_TRACE_SWIFTUI_EVAL").is_some() {
            eprintln!("[swiftui] {:indent$}apply_modifier {} @{ptr:#x}", "", type_name(meta), indent = self.depth);
        }
        let m = |m: Modifier| Node::Modified(Rc::new(content.clone()), m);
        let offs = || field_offsets(meta);
        match type_of(meta) {
            Some(OB_MODIFIER) => match crate::boxes::get::<ModSpec>(word(ptr) as usize) {
                Some(ModSpec::Plain(modifier)) => m(modifier.clone()),
                Some(ModSpec::Background(v, a)) => {
                    let bg = self.child(1, |e| e.eval(v.addr(), v.meta));
                    m(Modifier::Background(Rc::new(bg), *a))
                }
                Some(ModSpec::Overlay(v, a)) => {
                    let ov = self.child(1, |e| e.eval(v.addr(), v.meta));
                    m(Modifier::Overlay(Rc::new(ov), *a))
                }
                Some(ModSpec::Mask(v, a)) => {
                    let mask = self.child(1, |e| e.eval(v.addr(), v.meta));
                    m(Modifier::Mask(Rc::new(mask), *a))
                }
                Some(ModSpec::Change { value, equatable, initial, action, takes }) => {
                    let path = self.path.clone();
                    self.watched.push(Watched { path, value: value.clone(), equatable: *equatable, initial: *initial, action: action.clone(), takes: *takes });
                    content
                }
                Some(ModSpec::Task(spec)) => {
                    self.tasks.push((self.path.clone(), spec.clone()));
                    content
                }
                Some(ModSpec::Present(spec)) => {
                    self.presentations.push((self.path.clone(), spec.clone()));
                    content
                }
                Some(ModSpec::Keys { mask, initial, action }) => {
                    let held = crate::host::event_modifiers(obuntu_bridge_appkit::input::current_flags() as u64) & mask;
                    let value = Value::copy_from(crate::types::int_t(), &raw const held as usize);
                    self.watches_keys = true;
                    self.watched.push(Watched { path: self.path.clone(), value, equatable: 0, initial: *initial, action: action.clone(), takes: Takes::OldAndNewWords });
                    content
                }
                Some(ModSpec::LabelParts(_)) | Some(ModSpec::Style(_)) | Some(ModSpec::EnvObservable(_, _)) | Some(ModSpec::Inert) | None => content,
            },
            Some(PADDING) => {
                let edges = unsafe { *(ptr as *const u8) };
                let has = unsafe { *((ptr + 40) as *const u8) } == 0;
                let i = if has {
                    unsafe { *((ptr + 8) as *const [f64; 4]) }
                } else {
                    [crate::layout::DEFAULT_PADDING; 4]
                };
                let pick = |bit: u8, v: f64| if edges & bit != 0 { v } else { 0.0 };
                m(Modifier::Padding(Insets { top: pick(1, i[0]), leading: pick(2, i[1]), bottom: pick(4, i[2]), trailing: pick(8, i[3]) }))
            }
            Some(FRAME) => m(Modifier::Frame(read_opt_f64(ptr), read_opt_f64(ptr + 16), read_alignment(ptr + 32))),
            Some(FLEX_FRAME) => {
                let v = [0, 16, 32, 48, 64, 80].map(|o| read_opt_f64(ptr + o));
                m(Modifier::FlexFrame(v, read_alignment(ptr + 96)))
            }
            Some(OPACITY) => m(Modifier::Opacity(unsafe { *(ptr as *const f64) })),
            Some(OFFSET) => {
                let o = unsafe { *(ptr as *const [f64; 2]) };
                m(Modifier::Offset(o[0], o[1]))
            }
            Some(POSITION) => {
                let o = unsafe { *(ptr as *const [f64; 2]) };
                m(Modifier::Position(o[0], o[1]))
            }
            Some(HIDDEN) => m(Modifier::Hidden),
            Some(FIXED_SIZE) => {
                let b = unsafe { *(ptr as *const [u8; 2]) };
                m(Modifier::FixedSize(b[0] != 0, b[1] != 0))
            }
            Some(ASPECT_RATIO) => {
                let o = offs();
                m(Modifier::AspectRatio(read_opt_f64(ptr), unsafe { *((ptr + o[1]) as *const u8) } != 0))
            }
            Some(SHADOW) => {
                let color = crate::values::read_color(word(ptr));
                let w = unsafe { *((ptr + 8) as *const [f64; 3]) };
                m(Modifier::Shadow(color, w[0], w[1], w[2]))
            }
            Some(APPEARANCE_ACTION) => {
                let mut out = content;
                if let Some(c) = Closure::read(ptr) {
                    out = Node::Modified(Rc::new(out), Modifier::OnAppear(Rc::new(c)));
                }
                if let Some(c) = Closure::read(ptr + 16) {
                    out = Node::Modified(Rc::new(out), Modifier::OnDisappear(Rc::new(c)));
                }
                out
            }
            Some(BACKGROUND) | Some(OVERLAY) => {
                let o = offs();
                let v = self.child(1, |e| e.eval(ptr + o[0], arg(meta, 0)));
                let a = read_alignment(ptr + o[1]);
                if type_of(meta) == Some(BACKGROUND) {
                    m(Modifier::Background(Rc::new(v), a))
                } else {
                    m(Modifier::Overlay(Rc::new(v), a))
                }
            }
            Some(effect @ (CONTRAST | BRIGHTNESS | SATURATION | GRAYSCALE | HUE_ROTATION)) => {
                let amount = unsafe { *(ptr as *const f64) };
                m(Modifier::ColorFilter(match effect {
                    CONTRAST => ColorFilter::Contrast(amount),
                    BRIGHTNESS => ColorFilter::Brightness(amount),
                    SATURATION => ColorFilter::Saturation(amount),
                    GRAYSCALE => ColorFilter::Saturation(1.0 - amount),
                    _ => ColorFilter::HueRotation(amount),
                }))
            }
            Some(COLOR_INVERT) => m(Modifier::ColorFilter(ColorFilter::Invert)),
            Some(COLOR_MULTIPLY) => m(Modifier::ColorFilter(ColorFilter::Multiply(crate::values::read_color(word(ptr))))),
            Some(TASK2 | TASK_VALUE2) => {
                if let Some(ModSpec::Task(spec)) = crate::boxes::get::<ModSpec>(word(ptr) as usize) {
                    self.tasks.push((self.path.clone(), spec.clone()));
                }
                content
            }
            Some(kind @ (TASK | TASK_VALUE)) => {
                let o = offs();
                if let Some(action) = Closure::read(ptr + o[0]) {
                    let id = (kind == TASK_VALUE).then(|| (Value::copy_from(arg(meta, 0), ptr + o[2]), arg(meta, 1)));
                    let priority = unsafe { *((ptr + o[1]) as *const u8) };
                    self.tasks.push((self.path.clone(), Rc::new(TaskSpec { action, priority, id })));
                }
                content
            }
            Some(GEOMETRY_ACTION) => match (Closure::read(ptr), Closure::read(ptr + 16)) {
                (Some(value), Some(action)) => {
                    let spec = crate::lifetimes::GeometrySpec { path: self.path.clone(), value, action, value_type: arg(meta, 0), equatable: arg(meta, 1) };
                    m(Modifier::OnGeometry(Rc::new(spec)))
                }
                _ => content,
            },
            Some(HOVER_REGION) => match Closure::read(ptr) {
                Some(c) => m(Modifier::OnHover(Rc::new(c))),
                None => content,
            },
            Some(BLEND_MODE) => match unsafe { *(ptr as *const u8) } {
                0 => content,
                mode => m(Modifier::Blend(mode)),
            },
            Some(MASK) => {
                let v = self.child(1, |e| e.eval(ptr, arg(meta, 0)));
                m(Modifier::Mask(Rc::new(v), Alignment::CENTER))
            }
            Some(MASK_ALIGNMENT) => {
                let o = offs();
                let v = self.child(1, |e| e.eval(ptr + o[0], arg(meta, 0)));
                m(Modifier::Mask(Rc::new(v), read_alignment(ptr + o[1])))
            }
            Some(CLIP) => match self.eval(ptr, arg(meta, 0)) {
                Node::Shape { kind, .. } => m(Modifier::Clip(kind)),
                _ => content,
            },
            Some(BACKGROUND_STYLE) => {
                let paint = crate::styles::read_shape_style(ptr, arg(meta, 0));
                m(Modifier::Background(Rc::new(Node::Paint(paint)), Alignment::CENTER))
            }
            Some(FOREGROUND_STYLE) => m(Modifier::Foreground(crate::styles::read_shape_style(ptr, arg(meta, 0)))),
            Some(TRAIT_WRITER) => {
                if type_of(arg(meta, 0)) == Some(LAYOUT_PRIORITY_KEY) {
                    m(Modifier::LayoutPriority(unsafe { *(ptr as *const f64) }))
                } else {
                    content
                }
            }
            Some(VALUE_ACTION) => {
                let o = offs();
                let v_ty = arg(meta, 0);
                if let Some(action) = Closure::read(ptr + o[1]) {
                    let value = Value::copy_from(v_ty, ptr + o[0]);
                    let equatable = obuntu_abi_swift::metadata::lookup_known_protocol("SQ")
                        .map(|p| {
                            obuntu_abi_swift::metadata::swift_conformsToProtocol(
                                v_ty as *const c_void,
                                p as *const c_void,
                            ) as usize
                        })
                        .unwrap_or(0);
                    self.watched.push(Watched {
                        path: self.path.clone(),
                        value,
                        equatable,
                        initial: false,
                        action: Rc::new(action),
                        takes: Takes::New,
                    });
                }
                content
            }
            Some(HIT_TESTING) | Some(SCALE) | Some(ROTATION) | Some(BLUR) | Some(ENV_WRITER) => content,
            Some(_) => content,
            None => self.apply_app_modifier(content, ptr, meta),
        }
    }

    /// An app `ViewModifier`: its `body(content:)`, with `content` standing for the view
    /// it modifies.
    fn apply_app_modifier(&mut self, content: Node, ptr: usize, meta: usize) -> Node {
        let p = protocols();
        let proto = p.get("7SwiftUI12ViewModifierP");
        let wt = swift_conformsToProtocol(meta as *const c_void, proto as *const c_void) as usize;
        let Some(slot) = p.slot("_$s7SwiftUI12ViewModifierP4body7content4BodyQzAA01_cD8_ContentVyxG_tFTq") else {
            return content;
        };
        if wt == 0 {
            return content;
        }
        let body_type = swift_getAssociatedTypeWitness(
            0,
            wt as *const c_void,
            meta as *const c_void,
            p.base(proto) as *const c_void,
            p.requirement("_$s4Body7SwiftUI12ViewModifierPTl") as *const c_void,
        )
        .value as usize;
        let body_fn = unsafe { *((wt as *const usize).add(slot)) };
        if body_type < 0x1000 || body_fn < 0x1000 {
            if crate::trace() {
                eprintln!("[swiftui] {} (ViewModifier): no body (type {body_type:#x}, witness {body_fn:#x})", type_name(meta));
            }
            return content;
        }
        if crate::trace() {
            eprintln!(
                "[swiftui] {:indent$}{} (ViewModifier) → body {} (witness {body_fn:#x} at slot {slot})",
                "",
                type_name(meta),
                type_name(body_type),
                indent = self.depth
            );
        }
        crate::state::link_state(self.host, &self.path, ptr, meta);
        let placeholder = [0u64; 2];
        let body = Value::init_with(body_type, |buf| {
            crate::swift::call(body_fn, ptr, buf, &[placeholder.as_ptr() as u64, meta as u64, wt as u64]);
        });
        self.modifier_content.push(content);
        let n = self.child(0, |e| e.eval(body.addr(), body.meta));
        self.modifier_content.pop();
        n
    }
}

fn shape(kind: ShapeKind) -> Node {
    Node::Shape { kind, fill: Paint::Foreground, stroke: None }
}

fn word(ptr: usize) -> u64 {
    unsafe { *(ptr as *const u64) }
}

/// `CGFloat?` stored at `ptr`: value then a tag byte (0 = some).
pub fn read_opt_f64(ptr: usize) -> Option<f64> {
    let tag = unsafe { *((ptr + 8) as *const u8) };
    (tag == 0).then(|| unsafe { *(ptr as *const f64) })
}

/// Horizontal alignment keys: 1 leading, 2 center, 3 trailing.
pub fn h_align(key: u64) -> f64 {
    match key {
        1 => 0.0,
        3 => 1.0,
        _ => 0.5,
    }
}

/// Vertical alignment keys: 1 top, 2 center, 3 bottom, 4/5 first/last text baseline.
pub fn v_align(key: u64) -> f64 {
    match key {
        1 | 4 => 0.0,
        3 | 5 => 1.0,
        _ => 0.5,
    }
}

pub fn read_alignment(ptr: usize) -> Alignment {
    let w = unsafe { *(ptr as *const [u64; 2]) };
    Alignment { x: h_align(w[0]), y: v_align(w[1]) }
}

pub fn type_name(meta: usize) -> String {
    let d = obuntu_abi_swift::metadata::swift_getTypeContextDescriptor(meta as *const c_void) as usize;
    obuntu_abi_swift::type_names::descriptor_name(d).unwrap_or_else(|| format!("{meta:#x}"))
}

/// Image options default for runtime views that show images.
pub fn default_image_options() -> ImageOptions {
    ImageOptions::default()
}

#[cfg(test)]
mod watched_tests {
    use super::*;
    use obuntu_abi_swift::swiftcc::SwiftFrame;
    use std::sync::atomic::{AtomicU64, Ordering};

    static SEEN: AtomicU64 = AtomicU64::new(0);
    extern "C" fn action(f: &mut SwiftFrame) {
        let at = |i: usize| unsafe { *(f.arg(i) as *const u64) };
        SEEN.store(at(0) * 100 + at(1), Ordering::SeqCst);
    }
    obuntu_abi_swift::swift_entry!(obuntu_sui_test_change_action, action);

    /// What `if shown { Text("…").padding() }` makes: a view, or nothing.
    #[test]
    fn an_if_without_an_else_shows_its_view_only_when_true() {
        use obuntu_abi_swift::rt::{optional_of, store_nil};
        crate::init();
        let text = crate::types::meta(crate::core_types::TEXT);
        let padded = crate::types::generic(MODIFIED, &[text, crate::types::meta(PADDING)]) as u64;
        let words = Box::leak(Box::new([0x55u64; 32]));
        let p = words.as_mut_ptr() as u64;
        store_nil(padded, p, true);
        let shown = |p: u64| !matches!(Evaluator::new(0).eval(p as usize, optional_of(padded) as usize), Node::Empty);
        assert!(!shown(p));
        // "a", with no further parts, and no padding at any edge.
        words.fill(0);
        words[0] = 0x61;
        words[1] = 0xe100_0000_0000_0000;
        words[3] = obuntu_abi_swift::stdlib::empty_array_storage_ptr() as u64;
        assert!(shown(p));
    }

    #[test]
    fn an_action_runs_when_the_value_changed() {
        let int = obuntu_abi_swift::metadata::swift_int_metadata() as usize;
        let value = |v: u64| Value::copy_from(int, &v as *const u64 as usize);
        let run = |before: Option<u64>, now: u64, initial: bool| {
            let action = Rc::new(Closure::new(obuntu_abi_swift::swift_entry_addr!(obuntu_sui_test_change_action), 0));
            let w = Watched { path: vec![0], value: value(now), equatable: 0, initial, action, takes: Takes::OldAndNew };
            SEEN.store(0, Ordering::SeqCst);
            w.call(before.map(value)).into_iter().for_each(|call| call());
            SEEN.load(Ordering::SeqCst)
        };
        assert_eq!(run(Some(3), 4, false), 304);
        assert_eq!(run(Some(4), 4, true), 0);
        assert_eq!(run(None, 5, false), 0);
        assert_eq!(run(None, 5, true), 505);
    }
}
