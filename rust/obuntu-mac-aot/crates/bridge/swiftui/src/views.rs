//! SwiftUI's views: initializers of the containers and controls implemented here.

use crate::boxes::new_box;
use crate::core_types::*;
use crate::eval::{read_alignment, ViewSpec};
use crate::model::{Alignment, Axis, Node};
use crate::state::BINDING;
use crate::swift::{Closure, Value};
use crate::types::{generic, meta};
use obuntu_abi_swift::swiftcc::SwiftFrame;
use std::collections::HashMap;
use std::ffi::c_void;
use std::rc::Rc;

/// Writes a runtime view object holding `spec` as the (one-word) result.
fn ret_view(f: &mut SwiftFrame, spec: ViewSpec) {
    let obj = new_box(spec) as u64;
    if f.indirect >= 0x1000 {
        unsafe { *(f.indirect as *mut u64) = obj };
    }
    f.ret1(obj);
}

/// Calls a `() -> V` builder closure (`args i, i+1`) producing a `V`.
fn build(f: &SwiftFrame, i: usize, view_type: usize) -> Value {
    let c = Closure::new(f.arg(i) as usize, f.arg(i + 1) as usize);
    Value::init_with(view_type, |buf| {
        c.call(buf, &[], &[]);
    })
}

fn owned_closure(f: &SwiftFrame, i: usize) -> Option<Rc<Closure>> {
    let func = f.arg(i) as usize;
    (func != 0).then(|| Rc::new(Closure { func, ctx: f.arg(i + 1) as usize }))
}

/// A `Text` value made from a string (for convenience initializers' titles).
fn text_value(s: &str) -> Value {
    let w = crate::swift::make_string(s);
    Value::init_with(meta(TEXT), |buf| unsafe {
        *(buf as *mut [u64; 4]) = [w[0], w[1], 0, obuntu_abi_swift::stdlib::empty_array_storage_ptr() as u64];
    })
}

/// A `Binding<V>` value made from exploded words.
fn binding_value(value_type: usize, words: &[u64]) -> Value {
    Value::copy_from(generic(BINDING, &[value_type]), words.as_ptr() as usize)
}

// --- Stacks and containers ---

fn write_stack(f: &mut SwiftFrame, kind: &str, layout_words: &[u64], content_type: usize, closure_at: usize) {
    let content = build(f, closure_at, content_type);
    let result = generic(kind, &[content_type]);
    let offs = field_offsets(result);
    let dst = f.indirect as usize;
    unsafe {
        for (i, w) in layout_words.iter().enumerate() {
            *((dst + i * 8) as *mut u64) = *w;
        }
    }
    obuntu_abi_swift::metadata::value_take(content_type as *const c_void, (dst + offs[1]) as *mut u8, content.addr() as *mut u8);
    content.discard();
}

/// `VStack(alignment:spacing:content:)`: alignment, `CGFloat?` (2 words), builder, `Content`.
extern "C" fn vstack_init(f: &mut SwiftFrame) {
    let layout = [f.arg(0), f.arg(1), f.arg(2) & 0xff];
    write_stack(f, VSTACK, &layout, f.arg(5) as usize, 3);
}

extern "C" fn hstack_init(f: &mut SwiftFrame) {
    let layout = [f.arg(0), f.arg(1), f.arg(2) & 0xff];
    write_stack(f, HSTACK, &layout, f.arg(5) as usize, 3);
}

/// `ZStack(alignment:content:)`.
extern "C" fn zstack_init(f: &mut SwiftFrame) {
    let layout = [f.arg(0), f.arg(1)];
    write_stack(f, ZSTACK, &layout, f.arg(4) as usize, 2);
}

/// `LazyVStack(alignment:spacing:pinnedViews:content:)` / `LazyHStack`: laid out like the
/// eager stacks.
extern "C" fn lazy_vstack_init(f: &mut SwiftFrame) {
    let content = build(f, 4, f.arg(6) as usize);
    let spacing = (f.arg(2) & 1 == 0).then(|| f64::from_bits(f.arg(1)));
    let alignment = Alignment { x: crate::eval::h_align(f.arg(0)), y: 0.5 };
    ret_view(f, ViewSpec::Stack { axis: Axis::Vertical, alignment, spacing, content });
}

extern "C" fn lazy_hstack_init(f: &mut SwiftFrame) {
    let content = build(f, 4, f.arg(6) as usize);
    let spacing = (f.arg(2) & 1 == 0).then(|| f64::from_bits(f.arg(1)));
    let alignment = Alignment { x: 0.5, y: crate::eval::v_align(f.arg(0)) };
    ret_view(f, ViewSpec::Stack { axis: Axis::Horizontal, alignment, spacing, content });
}

/// `TupleView(_ value: T)`: the tuple (owned, by address), `T`.
extern "C" fn tuple_view_init(f: &mut SwiftFrame) {
    obuntu_abi_swift::metadata::value_take(f.arg(1) as *const c_void, f.indirect as *mut u8, f.arg(0) as *mut u8);
}

/// `Group(content:)`.
extern "C" fn group_init(f: &mut SwiftFrame) {
    let content_type = f.arg(2) as usize;
    let content = build(f, 0, content_type);
    obuntu_abi_swift::metadata::value_take(content_type as *const c_void, f.indirect as *mut u8, content.addr() as *mut u8);
    content.discard();
}

/// `AnyView(_ view: V)`: view (owned, by address), `V`, wt. The value is one word.
extern "C" fn any_view_init(f: &mut SwiftFrame) {
    let v = Value::take_from(f.arg(1) as usize, f.arg(0) as usize);
    f.ret1(new_box(ViewSpec::Wrapped(v)) as u64);
}

extern "C" fn divider_init(f: &mut SwiftFrame) {
    f.ret1(new_box(ViewSpec::Node(Node::Divider)) as u64);
}

/// `ScrollView(_ axes:showsIndicators:content:)`: `Axis.Set` (1 word), Bool, builder,
/// `Content`.
extern "C" fn scroll_view_init(f: &mut SwiftFrame) {
    let axes = f.arg(0) as u8;
    let content = build(f, 2, f.arg(4) as usize);
    ret_view(f, ViewSpec::Scroll { axes: (axes & 1 != 0, axes & 2 != 0), content });
}

/// `Form(content:)` / `List(content:)`: content laid out as a column.
extern "C" fn form_init(f: &mut SwiftFrame) {
    let content = build(f, 0, f.arg(2) as usize);
    ret_view(f, ViewSpec::Container(content));
}

/// `List<Never, Content>(content:)`: builder, `Content`.
extern "C" fn list_init(f: &mut SwiftFrame) {
    let content = build(f, 0, f.arg(2) as usize);
    ret_view(f, ViewSpec::Container(content));
}

/// `ForEach(_ data: Range<Int>, content: (Int) -> Content)`: range (2 words), builder,
/// `Content`.
extern "C" fn for_each_range(f: &mut SwiftFrame) {
    let (lo, hi) = (f.arg(0) as i64, f.arg(1) as i64);
    let content_type = f.arg(4) as usize;
    let c = Closure { func: f.arg(2) as usize, ctx: f.arg(3) as usize };
    let mut items = Vec::new();
    for i in lo..hi.min(lo + 10_000) {
        items.push(Value::init_with(content_type, |buf| {
            c.call(buf, &[i as u64], &[]);
        }));
    }
    ret_view(f, ViewSpec::Each(items));
}

// --- Controls ---

/// `Button(action:label:)`: action (owned), label builder, `Label`.
extern "C" fn button_action_label(f: &mut SwiftFrame) {
    let action = owned_closure(f, 0);
    let label = build(f, 2, f.arg(4) as usize);
    ret_view(f, ViewSpec::Button { label, action, role: None });
}

/// The case of a `ButtonRole?` passed by address.
fn read_role(ptr: u64) -> Option<u8> {
    let ty = crate::types::meta("7SwiftUI10ButtonRoleV") as *const std::ffi::c_void;
    let p = ptr as usize as *const u8;
    (!p.is_null() && obuntu_abi_swift::metadata::value_enum_tag_single_payload(ty, p, 1) == 0).then(|| unsafe { *p })
}

/// `Button(role:action:label:)`: role (`ButtonRole?`, by address), action, label, `Label`.
extern "C" fn button_role_action_label(f: &mut SwiftFrame) {
    let role = read_role(f.arg(0));
    let action = owned_closure(f, 1);
    let label = build(f, 3, f.arg(5) as usize);
    ret_view(f, ViewSpec::Button { label, action, role });
}

/// `Button<Text>(_ title: S, action:)`: title (by address), action, `S`, wt.
extern "C" fn button_title(f: &mut SwiftFrame) {
    let title = crate::values::read_string_protocol(f.arg(0) as usize, f.arg(3) as usize);
    let action = owned_closure(f, 1);
    ret_view(f, ViewSpec::Button { label: text_value(&title), action, role: None });
}

/// `Button<Text>(_ title: S, role:action:)`.
extern "C" fn button_title_role(f: &mut SwiftFrame) {
    let title = crate::values::read_string_protocol(f.arg(0) as usize, f.arg(4) as usize);
    let action = owned_closure(f, 2);
    ret_view(f, ViewSpec::Button { label: text_value(&title), action, role: None });
}

/// `Button<Text>(_ titleKey: LocalizedStringKey, action:)`.
extern "C" fn button_key(f: &mut SwiftFrame) {
    let key = crate::swift::string_from_words(f.arg(0), f.arg(1));
    let action = owned_closure(f, 4);
    ret_view(f, ViewSpec::Button { label: text_value(&crate::values::localize(&key, None, 0)), action, role: None });
}

fn bool_type() -> usize {
    crate::types::bool_t()
}

fn string_type() -> usize {
    crate::types::string_t()
}

/// `Toggle(isOn: Binding<Bool>, label:)`: binding (3 words), builder, `Label`.
extern "C" fn toggle_label(f: &mut SwiftFrame) {
    let is_on = binding_value(bool_type(), &[f.arg(0), f.arg(1), f.arg(2)]);
    let label = build(f, 3, f.arg(5) as usize);
    ret_view(f, ViewSpec::Toggle { label, is_on });
}

/// `Toggle<Text>(_ titleKey: LocalizedStringKey, isOn:)`.
extern "C" fn toggle_key(f: &mut SwiftFrame) {
    let key = crate::swift::string_from_words(f.arg(0), f.arg(1));
    let is_on = binding_value(bool_type(), &[f.arg(4), f.arg(5), f.arg(6)]);
    ret_view(f, ViewSpec::Toggle { label: text_value(&crate::values::localize(&key, None, 0)), is_on });
}

/// `Toggle<Text>(_ title: S, isOn:)`: title by address, binding (3 words), `S`, wt.
extern "C" fn toggle_title(f: &mut SwiftFrame) {
    let title = crate::values::read_string_protocol(f.arg(0) as usize, f.arg(4) as usize);
    let is_on = binding_value(bool_type(), &[f.arg(1), f.arg(2), f.arg(3)]);
    ret_view(f, ViewSpec::Toggle { label: text_value(&title), is_on });
}

/// Placeholder text of a `Text?` given as four words.
fn prompt_text(words: [u64; 4]) -> Option<String> {
    if words == [0; 4] {
        return None;
    }
    Some(crate::values::read_text(words.as_ptr() as usize).into_iter().map(|r| r.text).collect())
}

/// `TextField<Text>(_ titleKey:text:prompt:)`: key (4), `Binding<String>` (4), `Text?` (4).
fn text_field_key(f: &mut SwiftFrame, secure: bool) {
    let key = crate::swift::string_from_words(f.arg(0), f.arg(1));
    let text = binding_value(string_type(), &[f.arg(4), f.arg(5), f.arg(6), f.arg(7)]);
    let prompt = prompt_text([f.arg(8), f.arg(9), f.arg(10), f.arg(11)])
        .unwrap_or_else(|| crate::values::localize(&key, None, 0));
    ret_view(f, ViewSpec::TextField { text, prompt, secure, on_commit: None });
}

extern "C" fn text_field_key_prompt(f: &mut SwiftFrame) {
    text_field_key(f, false);
}

extern "C" fn secure_field_key_prompt(f: &mut SwiftFrame) {
    text_field_key(f, true);
}

/// `TextField<Text>(_ title: S, text:prompt:)`: title by address, binding (4), prompt (4), `S`.
fn text_field_title(f: &mut SwiftFrame, secure: bool) {
    let text = binding_value(string_type(), &[f.arg(1), f.arg(2), f.arg(3), f.arg(4)]);
    let title = crate::values::read_string_protocol(f.arg(0) as usize, f.arg(9) as usize);
    let prompt = prompt_text([f.arg(5), f.arg(6), f.arg(7), f.arg(8)]).unwrap_or(title);
    ret_view(f, ViewSpec::TextField { text, prompt, secure, on_commit: None });
}

extern "C" fn text_field_title_prompt(f: &mut SwiftFrame) {
    text_field_title(f, false);
}

extern "C" fn secure_field_title_prompt(f: &mut SwiftFrame) {
    text_field_title(f, true);
}

/// `TextField<Text>(_ titleKey:text:onEditingChanged:onCommit:)`: key (4), binding (4),
/// two closures.
extern "C" fn text_field_key_commit(f: &mut SwiftFrame) {
    let key = crate::swift::string_from_words(f.arg(0), f.arg(1));
    let text = binding_value(string_type(), &[f.arg(4), f.arg(5), f.arg(6), f.arg(7)]);
    let on_commit = owned_closure(f, 10);
    ret_view(f, ViewSpec::TextField { text, prompt: crate::values::localize(&key, None, 0), secure: false, on_commit });
}

/// `SecureField<Text>(_ titleKey:text:onCommit:)`: key (4), binding (4), closure.
extern "C" fn secure_field_key_commit(f: &mut SwiftFrame) {
    let key = crate::swift::string_from_words(f.arg(0), f.arg(1));
    let text = binding_value(string_type(), &[f.arg(4), f.arg(5), f.arg(6), f.arg(7)]);
    let on_commit = owned_closure(f, 8);
    ret_view(f, ViewSpec::TextField { text, prompt: crate::values::localize(&key, None, 0), secure: true, on_commit });
}

/// `Link(destination: URL, label:)`: URL (by address), builder, `Label`.
extern "C" fn link_label(f: &mut SwiftFrame) {
    let url = crate::environment::read_url(f.arg(0) as usize);
    let label = build(f, 1, f.arg(3) as usize);
    ret_view(f, ViewSpec::Link { label, url });
}

/// `Link<Text>(_ title: S, destination: URL)`: title, URL (both by address), `S`.
extern "C" fn link_title(f: &mut SwiftFrame) {
    let title = crate::values::read_string_protocol(f.arg(0) as usize, f.arg(2) as usize);
    let url = crate::environment::read_url(f.arg(1) as usize);
    ret_view(f, ViewSpec::Link { label: text_value(&title), url });
}

/// `ProgressView()`: indeterminate.
extern "C" fn progress_indeterminate(f: &mut SwiftFrame) {
    ret_view(f, ViewSpec::Progress { fraction: None, label: None });
}

/// `ProgressView(value: V?, total: V)`: value (`V?`, by address), total (by address), `V`.
extern "C" fn progress_value_total(f: &mut SwiftFrame) {
    let ty = f.arg(2) as usize;
    let read = |p: u64| crate::environment::read_number(p as usize, ty);
    let fraction = match (read(f.arg(0)), read(f.arg(1))) {
        (Some(v), Some(t)) if t > 0.0 => Some(v / t),
        (None, _) => None,
        _ => Some(0.0),
    };
    ret_view(f, ViewSpec::Progress { fraction, label: None });
}

/// `Label<Text, Image>(_ title: S, systemImage: String)`: title by address, symbol (2), `S`.
extern "C" fn label_system_image(f: &mut SwiftFrame) {
    let title = crate::values::read_string_protocol(f.arg(0) as usize, f.arg(3) as usize);
    let symbol = crate::swift::string_from_words(f.arg(1), f.arg(2));
    let icon = Value::init_with(meta(IMAGE), |buf| unsafe {
        *(buf as *mut u64) = crate::values::image_value(
            crate::model::ImageSource::System(symbol),
            crate::model::ImageOptions { template: true, ..Default::default() },
        );
    });
    ret_view(f, ViewSpec::Label { title: text_value(&title), icon });
}

/// `Label(title:icon:)`: two builders, `Title`, `Icon`.
extern "C" fn label_title_icon(f: &mut SwiftFrame) {
    let title = build(f, 0, f.arg(4) as usize);
    let icon = build(f, 2, f.arg(5) as usize);
    ret_view(f, ViewSpec::Label { title, icon });
}

crate::swift_fns! {
    "_$s7SwiftUI6VStackV9alignment7spacing7contentACyxGAA19HorizontalAlignmentV_12CoreGraphics7CGFloatVSgxyXEtcfC" => obuntu_sui_v_vstack: vstack_init,
    "_$s7SwiftUI6HStackV9alignment7spacing7contentACyxGAA17VerticalAlignmentV_12CoreGraphics7CGFloatVSgxyXEtcfC" => obuntu_sui_v_hstack: hstack_init,
    "_$s7SwiftUI6ZStackV9alignment7contentACyxGAA9AlignmentV_xyXEtcfC" => obuntu_sui_v_zstack: zstack_init,
    "_$s7SwiftUI10LazyVStackV9alignment7spacing11pinnedViews7contentACyxGAA19HorizontalAlignmentV_12CoreGraphics7CGFloatVSgAA016PinnedScrollableH0VxyXEtcfC" => obuntu_sui_v_lazy_vstack: lazy_vstack_init,
    "_$s7SwiftUI10LazyHStackV9alignment7spacing11pinnedViews7contentACyxGAA17VerticalAlignmentV_12CoreGraphics7CGFloatVSgAA016PinnedScrollableH0VxyXEtcfC" => obuntu_sui_v_lazy_hstack: lazy_hstack_init,
    "_$s7SwiftUI9TupleViewVyACyxGxcfC" => obuntu_sui_v_tuple: tuple_view_init,
    "_$s7SwiftUI5GroupVA2A4ViewRzlE7contentACyxGxyXE_tcfC" => obuntu_sui_v_group: group_init,
    "_$s7SwiftUI7AnyViewVyACxcAA0D0RzlufC" => obuntu_sui_v_any_view: any_view_init,
    "_$s7SwiftUI7DividerVACycfC" => obuntu_sui_v_divider: divider_init,
    "_$s7SwiftUI10ScrollViewV_15showsIndicators7contentACyxGAA4AxisO3SetV_SbxyXEtcfC" => obuntu_sui_v_scroll: scroll_view_init,
    "_$s7SwiftUI4FormV7contentACyxGxyXE_tcfC" => obuntu_sui_v_form: form_init,
    "_$s7SwiftUI4ListVAAs5NeverORszrlE7contentACyAEq_Gq_yXE_tcfC" => obuntu_sui_v_list: list_init,
    "_$s7SwiftUI7ForEachVAASnySiGRszSiRs_AA4ViewR0_rlE_7contentACyADSiq0_GAD_q0_SictcfC" => obuntu_sui_v_foreach_range: for_each_range,
    "_$s7SwiftUI6ButtonV6action5labelACyxGyyc_xyXEtcfC" => obuntu_sui_v_button: button_action_label,
    "_$s7SwiftUI6ButtonV4role6action5labelACyxGAA0C4RoleVSg_yycxyXEtcfC" => obuntu_sui_v_button_role: button_role_action_label,
    "_$s7SwiftUI6ButtonVA2A4TextVRszrlE_6actionACyAEGqd___yyctcSyRd__lufC" => obuntu_sui_v_button_title: button_title,
    "_$s7SwiftUI6ButtonVA2A4TextVRszrlE_4role6actionACyAEGqd___AA0C4RoleVSgyyctcSyRd__lufC" => obuntu_sui_v_button_title_role: button_title_role,
    "_$s7SwiftUI6ButtonVA2A4TextVRszrlE_6actionACyAEGAA18LocalizedStringKeyV_yyctcfC" => obuntu_sui_v_button_key: button_key,
    "_$s7SwiftUI6ToggleV4isOn5labelACyxGAA7BindingVySbG_xyXEtcfC" => obuntu_sui_v_toggle: toggle_label,
    "_$s7SwiftUI6ToggleVA2A4TextVRszrlE_4isOnACyAEGAA18LocalizedStringKeyV_AA7BindingVySbGtcfC" => obuntu_sui_v_toggle_key: toggle_key,
    "_$s7SwiftUI6ToggleVA2A4TextVRszrlE_4isOnACyAEGqd___AA7BindingVySbGtcSyRd__lufC" => obuntu_sui_v_toggle_title: toggle_title,
    "_$s7SwiftUI9TextFieldVA2A0C0VRszrlE_4text6promptACyAEGAA18LocalizedStringKeyV_AA7BindingVySSGAESgtcfC" => obuntu_sui_v_tf_key: text_field_key_prompt,
    "_$s7SwiftUI9TextFieldVA2A0C0VRszrlE_4text6promptACyAEGqd___AA7BindingVySSGAESgtcSyRd__lufC" => obuntu_sui_v_tf_title: text_field_title_prompt,
    "_$s7SwiftUI9TextFieldVA2A0C0VRszrlE_4text16onEditingChanged0F6CommitACyAEGAA18LocalizedStringKeyV_AA7BindingVySSGySbcyyctcfC" => obuntu_sui_v_tf_commit: text_field_key_commit,
    "_$s7SwiftUI11SecureFieldVA2A4TextVRszrlE_4text6promptACyAEGAA18LocalizedStringKeyV_AA7BindingVySSGAESgtcfC" => obuntu_sui_v_sf_key: secure_field_key_prompt,
    "_$s7SwiftUI11SecureFieldVA2A4TextVRszrlE_4text6promptACyAEGqd___AA7BindingVySSGAESgtcSyRd__lufC" => obuntu_sui_v_sf_title: secure_field_title_prompt,
    "_$s7SwiftUI11SecureFieldVA2A4TextVRszrlE_4text8onCommitACyAEGAA18LocalizedStringKeyV_AA7BindingVySSGyyctcfC" => obuntu_sui_v_sf_commit: secure_field_key_commit,
    "_$s7SwiftUI4LinkV11destination5labelACyxG10Foundation3URLV_xyXEtcfC" => obuntu_sui_v_link: link_label,
    "_$s7SwiftUI4LinkVA2A4TextVRszrlE_11destinationACyAEGqd___10Foundation3URLVtcSyRd__lufC" => obuntu_sui_v_link_title: link_title,
    "_$s7SwiftUI12ProgressViewVA2A05EmptyD0VRs_rlEACyA2EGycAERszrlufC" => obuntu_sui_v_progress: progress_indeterminate,
    "_$s7SwiftUI12ProgressViewV5value5totalACyAA05EmptyD0VAGGqd__Sg_qd__tcAGRszAGRs_SBRd__lufC" => obuntu_sui_v_progress_value: progress_value_total,
    "_$s7SwiftUI5LabelVA2A4TextVRszAA5ImageVRs_rlE_06systemE0ACyAeGGqd___SStcSyRd__lufC" => obuntu_sui_v_label_system: label_system_image,
    "_$s7SwiftUI5LabelV5title4iconACyxq_GxyXE_q_yXEtcfC" => obuntu_sui_v_label: label_title_icon,
}

pub fn register(syms: &mut HashMap<&'static str, usize>) {
    register_swift_fns(syms);
    let _ = read_alignment;
}
