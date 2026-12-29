//! App-defined control styles (`ButtonStyle`, `TextFieldStyle`, `ToggleStyle`, ...).
//!
//! `.buttonStyle(MyStyle())` applies to every button inside the view it modifies. While
//! that content is evaluated the style is on the evaluator's stack; a control then asks
//! the innermost style of its kind for its look: `makeBody(configuration:)` is called with
//! a configuration describing the control, and the view it returns stands in for it.
//!
//! Configurations and their parts (`configuration.label`) are resilient: each is one
//! reference to a runtime object.

use crate::boxes::{get, new_box};
use crate::eval::{Evaluator, ViewSpec};
use crate::model::Node;
use crate::protocols::protocols;
use crate::swift::{call, Closure, Value};
use crate::types::{define, generic, meta, type_of, Layout};
use obuntu_abi_swift::metadata::{metadata_vwt, swift_getAssociatedTypeWitness};
use obuntu_abi_swift::swiftcc::SwiftFrame;
use std::collections::HashMap;
use std::ffi::c_void;
use std::rc::Rc;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Button,
    PrimitiveButton,
    Toggle,
    Label,
    Progress,
    Labeled,
    TextField,
    DisclosureGroup,
}

struct Spec {
    proto: &'static str,
    /// The associated type of the returned view, and the requirement returning it.
    body: &'static str,
    make: &'static str,
}

fn spec(kind: Kind) -> Spec {
    let s = |proto, body, make| Spec { proto, body, make };
    match kind {
        Kind::Button => s(
            "7SwiftUI11ButtonStyleP",
            "_$s4Body7SwiftUI11ButtonStylePTl",
            "_$s7SwiftUI11ButtonStyleP8makeBody13configuration0F0QzAA0cD13ConfigurationV_tFTq",
        ),
        Kind::PrimitiveButton => s(
            "7SwiftUI20PrimitiveButtonStyleP",
            "_$s4Body7SwiftUI20PrimitiveButtonStylePTl",
            "_$s7SwiftUI20PrimitiveButtonStyleP8makeBody13configuration0G0QzAA0cdE13ConfigurationV_tFTq",
        ),
        Kind::Toggle => s(
            "7SwiftUI11ToggleStyleP",
            "_$s4Body7SwiftUI11ToggleStylePTl",
            "_$s7SwiftUI11ToggleStyleP8makeBody13configuration0F0QzAA0cD13ConfigurationV_tFTq",
        ),
        Kind::Label => s(
            "7SwiftUI10LabelStyleP",
            "_$s4Body7SwiftUI10LabelStylePTl",
            "_$s7SwiftUI10LabelStyleP8makeBody13configuration0F0QzAA0cD13ConfigurationV_tFTq",
        ),
        Kind::Progress => s(
            "7SwiftUI17ProgressViewStyleP",
            "_$s4Body7SwiftUI17ProgressViewStylePTl",
            "_$s7SwiftUI17ProgressViewStyleP8makeBody13configuration0G0QzAA0cdE13ConfigurationV_tFTq",
        ),
        Kind::Labeled => s(
            "7SwiftUI19LabeledContentStyleP",
            "_$s4Body7SwiftUI19LabeledContentStylePTl",
            "_$s7SwiftUI19LabeledContentStyleP8makeBody13configuration0G0QzAA0cdE13ConfigurationV_tFTq",
        ),
        Kind::TextField => s(
            "7SwiftUI14TextFieldStyleP",
            "_$s5_Body7SwiftUI14TextFieldStylePTl",
            "_$s7SwiftUI14TextFieldStyleP5_body13configuration5_BodyQzAA0cD0VyAA01_cdE5LabelVG_tFTq",
        ),
        Kind::DisclosureGroup => s(
            "7SwiftUI20DisclosureGroupStyleP",
            "_$s4Body7SwiftUI20DisclosureGroupStylePTl",
            "_$s7SwiftUI20DisclosureGroupStyleP8makeBody13configuration0G0QzAA0cdE13ConfigurationV_tFTq",
        ),
    }
}

/// An app's style value with its conformance.
pub struct Style {
    pub kind: Kind,
    value: Value,
    witnesses: usize,
}

/// What a style's configuration describes. `parts` are the views it hands out.
#[derive(Default)]
pub struct Configuration {
    /// Label (or title), then icon or content.
    pub parts: [Option<Value>; 2],
    pub pressed: bool,
    pub role: Option<u8>,
    pub fraction: Option<f64>,
    pub is_on: Option<Value>,
    pub action: Option<Rc<Closure>>,
}

const TEXT_FIELD_LABEL: &str = "7SwiftUI20_TextFieldStyleLabelV";

const TYPES: &[(&str, &str)] = &[
    ("7SwiftUI24ButtonStyleConfigurationV", "ButtonStyleConfiguration"),
    ("7SwiftUI24ButtonStyleConfigurationV5LabelV", "Label"),
    ("7SwiftUI33PrimitiveButtonStyleConfigurationV", "PrimitiveButtonStyleConfiguration"),
    ("7SwiftUI33PrimitiveButtonStyleConfigurationV5LabelV", "Label"),
    ("7SwiftUI24ToggleStyleConfigurationV", "ToggleStyleConfiguration"),
    ("7SwiftUI24ToggleStyleConfigurationV5LabelV", "Label"),
    ("7SwiftUI23LabelStyleConfigurationV", "LabelStyleConfiguration"),
    ("7SwiftUI23LabelStyleConfigurationV5TitleV", "Title"),
    ("7SwiftUI23LabelStyleConfigurationV4IconV", "Icon"),
    ("7SwiftUI30ProgressViewStyleConfigurationV", "ProgressViewStyleConfiguration"),
    ("7SwiftUI30ProgressViewStyleConfigurationV5LabelV", "Label"),
    ("7SwiftUI30ProgressViewStyleConfigurationV012CurrentValueH0V", "CurrentValueLabel"),
    ("7SwiftUI32LabeledContentStyleConfigurationV", "LabeledContentStyleConfiguration"),
    ("7SwiftUI32LabeledContentStyleConfigurationV5LabelV", "Label"),
    ("7SwiftUI32LabeledContentStyleConfigurationV0D0V", "Content"),
    ("7SwiftUI33DisclosureGroupStyleConfigurationV", "DisclosureGroupStyleConfiguration"),
    ("7SwiftUI33DisclosureGroupStyleConfigurationV5LabelV", "Label"),
    ("7SwiftUI33DisclosureGroupStyleConfigurationV7ContentV", "Content"),
    (TEXT_FIELD_LABEL, "_TextFieldStyleLabel"),
];

pub fn define_types() {
    for &(mangled, name) in TYPES {
        define(mangled, name, Layout::Object);
    }
}

impl Style {
    /// The style of type `style_type` at `ptr` (copied) with its `Style` witness table, or
    /// `None` for SwiftUI's own styles, which the controls draw themselves.
    pub fn read(kind: Kind, ptr: usize, style_type: usize, witnesses: usize) -> Option<Style> {
        (type_of(style_type).is_none() && witnesses >= 0x1000)
            .then(|| Style { kind, value: Value::copy_from(style_type, ptr), witnesses })
    }

    /// Calls `makeBody(configuration:)` on a copy of the style whose `@Environment` and
    /// state properties are linked for position `path`.
    fn make_body(&self, host: u64, path: &[u32], configuration: usize) -> Option<Value> {
        let s = spec(self.kind);
        let p = protocols();
        let ty = self.value.meta;
        let body_type = swift_getAssociatedTypeWitness(
            0,
            self.witnesses as *const c_void,
            ty as *const c_void,
            p.base(p.get(s.proto)) as *const c_void,
            p.requirement(s.body) as *const c_void,
        )
        .value as usize;
        let make = unsafe { *((self.witnesses as *const usize).add(p.slot(s.make)?)) };
        if body_type < 0x1000 || make < 0x1000 {
            return None;
        }
        let mut style = self.value.clone();
        crate::state::link_state(host, path, style.ptr(), ty);
        Some(Value::init_with(body_type, |out| {
            call(make, style.ptr(), out, &[configuration as u64, ty as u64, self.witnesses as u64]);
        }))
    }
}

impl Evaluator {
    /// The style that applies to controls of these kinds here, if an app one does.
    pub fn style_for(&self, kinds: &[Kind]) -> Option<Rc<Style>> {
        self.styles.iter().rev().find(|(k, _)| kinds.contains(k)).and_then(|(_, s)| s.clone())
    }

    /// The view `style` makes for a control. The style does not apply to its own body.
    pub fn styled(&mut self, style: &Style, configuration: Configuration) -> Option<Node> {
        let c = [new_box(configuration)];
        let body = style.make_body(self.host, self.path(), c.as_ptr() as usize);
        crate::swift::release_object(c[0]);
        let body = body?;
        self.styles.push((style.kind, None));
        let n = self.child(0, |e| e.eval(body.addr(), body.meta));
        self.styles.pop();
        Some(n)
    }

    /// The view a text field style makes around the field `field` (a runtime object).
    pub fn styled_text_field(&mut self, style: &Style, field: u64) -> Option<Node> {
        let field_type = generic("7SwiftUI9TextFieldV", &[meta(TEXT_FIELD_LABEL)]);
        debug_assert!(field_type != 0);
        let words = [field];
        let body = style.make_body(self.host, self.path(), words.as_ptr() as usize)?;
        self.styles.push((Kind::TextField, None));
        let n = self.child(0, |e| e.eval(body.addr(), body.meta));
        self.styles.pop();
        Some(n)
    }
}

fn configuration(f: &SwiftFrame) -> Option<&'static Configuration> {
    let p = f.self_ as usize;
    if p < 0x1000 {
        return None;
    }
    get::<Configuration>(unsafe { *(p as *const usize) })
}

/// A part view: a runtime view showing the control's own label, or nothing.
fn ret_part(f: &mut SwiftFrame, i: usize) {
    let spec = match configuration(f).and_then(|c| c.parts[i].as_ref()) {
        Some(v) => ViewSpec::Wrapped(v.clone()),
        None => ViewSpec::Node(Node::Empty),
    };
    unsafe { *(f.indirect as *mut usize) = new_box(spec) };
}

extern "C" fn first_part(f: &mut SwiftFrame) {
    ret_part(f, 0);
}
extern "C" fn second_part(f: &mut SwiftFrame) {
    ret_part(f, 1);
}

extern "C" fn is_pressed(f: &mut SwiftFrame) {
    f.ret1(configuration(f).is_some_and(|c| c.pressed) as u64);
}

/// `configuration.role`: `ButtonRole?` through the indirect result.
extern "C" fn role(f: &mut SwiftFrame) {
    let role = configuration(f).and_then(|c| c.role);
    let ty = meta("7SwiftUI10ButtonRoleV") as *const c_void;
    unsafe { *(f.indirect as *mut u8) = role.unwrap_or(0) };
    let vwt = metadata_vwt(ty);
    if !vwt.is_null() {
        // One empty case (`nil`): tag 0 keeps the payload, 1 stores `nil`.
        unsafe { ((*vwt).store_enum_tag_single_payload)(f.indirect as *mut c_void, role.is_none() as u32, 1, ty) };
    }
}

/// `configuration.trigger()`: runs the button's action.
extern "C" fn trigger(f: &mut SwiftFrame) {
    if let Some(a) = configuration(f).and_then(|c| c.action.clone()) {
        a.call0();
        crate::host::invalidate_all();
    }
}

/// `configuration.fractionCompleted`: `Double?` as (bits, nil flag).
extern "C" fn fraction(f: &mut SwiftFrame) {
    match configuration(f).and_then(|c| c.fraction) {
        Some(v) => f.ret2(v.to_bits(), 0),
        None => f.ret2(0, 1),
    }
}

/// `configuration.$isOn`: the toggle's `Binding<Bool>` (transaction, location, value).
extern "C" fn is_on_binding(f: &mut SwiftFrame) {
    let Some(b) = configuration(f).and_then(|c| c.is_on.as_ref()) else {
        f.ret4(0, 0, 0, 0);
        return;
    };
    // The copy returned to the app owns its references.
    let copy = b.clone();
    let w = unsafe { *(copy.addr() as *const [u64; 3]) };
    copy.discard();
    f.ret4(w[0], w[1], w[2] & 1, 0);
}

extern "C" fn is_on(f: &mut SwiftFrame) {
    f.ret1(configuration(f).and_then(|c| c.is_on.as_ref()).is_some_and(read_bool) as u64);
}

extern "C" fn set_is_on(f: &mut SwiftFrame) {
    let on = [(f.arg(0) & 1) as u8];
    if let Some(b) = configuration(f).and_then(|c| c.is_on.as_ref()) {
        crate::state::binding_write(b.addr(), b.meta, on.as_ptr() as usize);
    }
}

fn read_bool(binding: &Value) -> bool {
    let mut out = [0u8; 8];
    crate::state::binding_read(binding.addr(), binding.meta, out.as_mut_ptr() as usize);
    out[0] & 1 != 0
}

crate::swift_fns! {
    "_$s7SwiftUI24ButtonStyleConfigurationV5labelAC5LabelVvg" => obuntu_sui_cfg_button_label: first_part,
    "_$s7SwiftUI24ButtonStyleConfigurationV9isPressedSbvg" => obuntu_sui_cfg_button_pressed: is_pressed,
    "_$s7SwiftUI24ButtonStyleConfigurationV4roleAA0C4RoleVSgvg" => obuntu_sui_cfg_button_role: role,
    "_$s7SwiftUI33PrimitiveButtonStyleConfigurationV5labelAC5LabelVvg" => obuntu_sui_cfg_prim_label: first_part,
    "_$s7SwiftUI33PrimitiveButtonStyleConfigurationV4roleAA0D4RoleVSgvg" => obuntu_sui_cfg_prim_role: role,
    "_$s7SwiftUI33PrimitiveButtonStyleConfigurationV7triggeryyF" => obuntu_sui_cfg_prim_trigger: trigger,
    "_$s7SwiftUI24ToggleStyleConfigurationV5labelAC5LabelVvg" => obuntu_sui_cfg_toggle_label: first_part,
    "_$s7SwiftUI24ToggleStyleConfigurationV5$isOnAA7BindingVySbGvg" => obuntu_sui_cfg_toggle_binding: is_on_binding,
    "_$s7SwiftUI24ToggleStyleConfigurationV4isOnSbvg" => obuntu_sui_cfg_toggle_get: is_on,
    "_$s7SwiftUI24ToggleStyleConfigurationV4isOnSbvs" => obuntu_sui_cfg_toggle_set: set_is_on,
    "_$s7SwiftUI23LabelStyleConfigurationV5titleAC5TitleVvg" => obuntu_sui_cfg_label_title: first_part,
    "_$s7SwiftUI23LabelStyleConfigurationV4iconAC4IconVvg" => obuntu_sui_cfg_label_icon: second_part,
    "_$s7SwiftUI30ProgressViewStyleConfigurationV17fractionCompletedSdSgvg" => obuntu_sui_cfg_progress_fraction: fraction,
    "_$s7SwiftUI32LabeledContentStyleConfigurationV5labelAC5LabelVvg" => obuntu_sui_cfg_labeled_label: first_part,
    "_$s7SwiftUI32LabeledContentStyleConfigurationV7contentAC0D0Vvg" => obuntu_sui_cfg_labeled_content: second_part,
    "_$s7SwiftUI33DisclosureGroupStyleConfigurationV5labelAC5LabelVvg" => obuntu_sui_cfg_disclosure_label: first_part,
    "_$s7SwiftUI33DisclosureGroupStyleConfigurationV7contentAC7ContentVvg" => obuntu_sui_cfg_disclosure_content: second_part,
    "_$s7SwiftUI33DisclosureGroupStyleConfigurationV11$isExpandedAA7BindingVySbGvg" => obuntu_sui_cfg_disclosure_binding: is_on_binding,
    "_$s7SwiftUI33DisclosureGroupStyleConfigurationV10isExpandedSbvg" => obuntu_sui_cfg_disclosure_get: is_on,
    "_$s7SwiftUI33DisclosureGroupStyleConfigurationV10isExpandedSbvs" => obuntu_sui_cfg_disclosure_set: set_is_on,
}

pub fn register(syms: &mut HashMap<&'static str, usize>) {
    register_swift_fns(syms);
}
