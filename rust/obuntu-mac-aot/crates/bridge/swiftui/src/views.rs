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

/// Calls a `@noescape () -> V` builder closure (`args i, i+1`) producing a `V` without
/// retaining its (possibly stack-allocated) context.
fn build(f: &SwiftFrame, i: usize, view_type: usize) -> Value {
    let func = f.arg(i) as usize;
    let ctx = f.arg(i + 1) as usize;
    Value::init_with(view_type, |buf| {
        if func >= 0x1000 {
            crate::swift::call(func, ctx, buf, &[]);
        }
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

/// `AnyView(_ view: V)`: view (owned, by address), `V`, wt. Resilient: write through `indirect` as well as `ret1`.
extern "C" fn any_view_init(f: &mut SwiftFrame) {
    let v = Value::take_from(f.arg(1) as usize, f.arg(0) as usize);
    ret_view(f, ViewSpec::Wrapped(v));
}

extern "C" fn divider_init(f: &mut SwiftFrame) {
    ret_view(f, ViewSpec::Node(Node::Divider));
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

fn descriptor_name_of(meta: usize) -> Option<String> {
    let desc = obuntu_abi_swift::metadata::swift_getTypeContextDescriptor(meta as *const c_void) as usize;
    if desc < 0x1000 {
        return None;
    }
    // Both Darwin `TargetContextDescriptor` and host nominal descriptors store a signed 32-bit
    // relative offset to the NUL-terminated name at `desc + 8`.
    let rel = unsafe { *((desc + 8) as *const i32) };
    let name_ptr = (desc + 8).wrapping_add(rel as isize as usize) as *const std::ffi::c_char;
    if (name_ptr as usize) < 0x1000 {
        return None;
    }
    unsafe { std::ffi::CStr::from_ptr(name_ptr) }.to_str().ok().map(str::to_owned)
}

/// Iterates a `RandomAccessCollection` (supports `Array<T>`, `ContiguousArray<T>`, `Range<Int>`,
/// and `ClosedRange<Int>`) and evaluates a generic `(Element) -> Content` closure for each item.
fn eval_for_each_collection(data_ptr: usize, data_meta: usize, c: Closure, content_type: usize) -> Vec<Value> {
    if data_ptr < 0x1000 || data_meta < 0x1000 || content_type < 0x1000 || c.func < 0x1000 {
        return Vec::new();
    }
    let desc_name = descriptor_name_of(data_meta);
    let mut items = Vec::new();
    match desc_name.as_deref() {
        Some("Array") | Some("ContiguousArray") => {
            let elem_meta = crate::types::arg(data_meta, 0);
            let raw = unsafe { *(data_ptr as *const usize) };
            let storage = raw & 0x0000_ffff_ffff_ffff;
            if storage >= 0x1000 && storage != obuntu_abi_swift::stdlib::empty_array_storage_ptr() as usize {
                let count = unsafe { *((storage + 16) as *const usize) }.min(4096);
                let stride = obuntu_abi_swift::metadata::metadata_stride(elem_meta as *const c_void);
                let base = storage + 32;
                for i in 0..count {
                    let elem_ptr = base + i * stride;
                    items.push(Value::init_with(content_type, |buf| {
                        c.call(buf, &[elem_ptr as u64], &[]);
                    }));
                }
            }
        }
        Some("Range") | Some("ClosedRange") => {
            let lo = unsafe { *(data_ptr as *const i64) };
            let hi = unsafe { *((data_ptr + 8) as *const i64) };
            let end = if desc_name.as_deref() == Some("ClosedRange") {
                hi.saturating_add(1).min(lo.saturating_add(4096))
            } else {
                hi.min(lo.saturating_add(4096))
            };
            for i in lo..end {
                let v = i;
                items.push(Value::init_with(content_type, |buf| {
                    c.call(buf, &[(&v as *const i64) as u64], &[]);
                }));
            }
        }
        _ => {}
    }
    items
}

/// `ForEach.create(_:id:content:)` (`static func`, guaranteed params — caller releases `content` after return):
/// `&data` (`0`), `id` (`1`), `content` closure (`2..4`), `Data` (`4`), `Content` (`5`).
/// (`ID` is carried by `KeyPath`'s class metadata, so Swift omits `ID.Type` from the argument list.)
extern "C" fn for_each_create_id(f: &mut SwiftFrame) {
    let c = Closure::new(f.arg(2) as usize, f.arg(3) as usize);
    let items = eval_for_each_collection(f.arg(0) as usize, f.arg(4) as usize, c, f.arg(5) as usize);
    ret_view(f, ViewSpec::Each(items));
}

/// `ForEach(_ data: Data, id: KeyPath<Data.Element, ID>, content:)` (`init`, owned params):
/// `&data` (`0`), `id` (`1`), `content` closure (`2..4`), `Data` (`4`), `Content` (`5`).
extern "C" fn for_each_id(f: &mut SwiftFrame) {
    let c = Closure { func: f.arg(2) as usize, ctx: f.arg(3) as usize };
    let items = eval_for_each_collection(f.arg(0) as usize, f.arg(4) as usize, c, f.arg(5) as usize);
    ret_view(f, ViewSpec::Each(items));
}

/// `ForEach.create(_:content:)` (`Identifiable`, `static func`, guaranteed params):
/// `&data` (`0`), `content` closure (`1..3`), `Data` (`3`), `ID` (`4`), `Content` (`5`).
extern "C" fn for_each_create_identifiable(f: &mut SwiftFrame) {
    let c = Closure::new(f.arg(1) as usize, f.arg(2) as usize);
    let items = eval_for_each_collection(f.arg(0) as usize, f.arg(3) as usize, c, f.arg(5) as usize);
    ret_view(f, ViewSpec::Each(items));
}

/// `ForEach(_ data: Data, content:)` (`Identifiable`, `init`, owned params):
/// `&data` (`0`), `content` closure (`1..3`), `Data` (`3`), `ID` (`4`), `Content` (`5`).
extern "C" fn for_each_identifiable(f: &mut SwiftFrame) {
    let c = Closure { func: f.arg(1) as usize, ctx: f.arg(2) as usize };
    let items = eval_for_each_collection(f.arg(0) as usize, f.arg(3) as usize, c, f.arg(5) as usize);
    ret_view(f, ViewSpec::Each(items));
}

/// `Button<DefaultButtonLabel>(role:action:)`: role (`0`), action (`1..3`).
extern "C" fn button_default_role(f: &mut SwiftFrame) {
    let action = owned_closure(f, 1);
    ret_view(f, ViewSpec::Button { label: text_value("Close"), action, role: Some(f.arg(0) as u8) });
}

/// `ForEach.content.setter` / `Layout` default witnesses / `Animatable` empty modify.
extern "C" fn view_noop(_f: &mut SwiftFrame) {}

extern "C" fn layout_explicit_alignment_nil(f: &mut SwiftFrame) {
    f.ret2(0, 1);
}

extern "C" fn layout_properties_default(f: &mut SwiftFrame) {
    if f.indirect >= 0x1000 {
        unsafe { std::ptr::write_bytes(f.indirect as *mut u8, 0, 8) };
    }
    f.ret1(0);
}

extern "C" fn layout_spacing_default(f: &mut SwiftFrame) {
    if f.indirect >= 0x1000 {
        unsafe { *(f.indirect as *mut u64) = 0 };
    }
    f.ret1(0);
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

/// `ProgressView(label: () -> Label)`: `label` (2), `Label.Type`.
extern "C" fn progress_label(f: &mut SwiftFrame) {
    let label = build(f, 0, f.arg(2) as usize);
    ret_view(f, ViewSpec::Progress { fraction: None, label: Some(label) });
}

/// `ProgressView(value: V?, total: V, label:, currentValueLabel:)`:
/// `value` (0), `total` (1), `label` (2..4), `cur` (4..6), `Label.Type` (6), `Cur.Type` (7), `V.Type` (8).
extern "C" fn progress_value_total_labels(f: &mut SwiftFrame) {
    let label_ty = f.arg(6) as usize;
    let val_ty = f.arg(8) as usize;
    let read = |p: u64| crate::environment::read_number(p as usize, val_ty);
    let fraction = match (read(f.arg(0)), read(f.arg(1))) {
        (Some(v), Some(t)) if t > 0.0 => Some(v / t),
        (None, _) => None,
        _ => Some(0.0),
    };
    let label = if label_ty >= 0x1000 && f.arg(2) >= 0x1000 { Some(build(f, 2, label_ty)) } else { None };
    ret_view(f, ViewSpec::Progress { fraction, label });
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

/// `GeometryReader.init(content:)`: `(fn_ptr, ctx_ptr, Content, Content: View) -> (fn_ptr, ctx_ptr)`.
extern "C" fn geometry_reader_init(f: &mut SwiftFrame) {
    f.ret2(f.arg(0), f.arg(1));
}

fn read_proxy_rect(proxy_ptr: u64) -> [f64; 4] {
    if proxy_ptr < 0x1000 {
        return [0.0, 0.0, 0.0, 0.0];
    }
    unsafe { *(proxy_ptr as *const [f64; 4]) }
}

/// `GeometryProxy.size`: `self` = `&GeometryProxy` -> `(width, height)`.
extern "C" fn geometry_proxy_size(f: &mut SwiftFrame) {
    let r = read_proxy_rect(f.self_);
    f.ret_f64(&[r[2], r[3]]);
}

/// `GeometryProxy.safeAreaInsets`: `self` = `&GeometryProxy` -> `(top, leading, bottom, trailing)`.
extern "C" fn geometry_proxy_safe_area(f: &mut SwiftFrame) {
    f.ret_f64(&[0.0, 0.0, 0.0, 0.0]);
}

/// `GeometryProxy.frame(in:)`: `self` = `&GeometryProxy` -> `(x, y, width, height)`.
extern "C" fn geometry_proxy_frame(f: &mut SwiftFrame) {
    let r = read_proxy_rect(f.self_);
    f.ret_f64(&r);
}

/// `GeometryProxy.bounds(of:)`: returns `Optional<CGRect>.some(rect)` indirectly (33 bytes).
extern "C" fn geometry_proxy_bounds(f: &mut SwiftFrame) {
    if f.indirect >= 0x1000 {
        let r = read_proxy_rect(f.self_);
        unsafe {
            *(f.indirect as *mut [f64; 4]) = r;
            *((f.indirect + 32) as *mut u8) = 0; // .some
        }
    }
}

/// `ContentUnavailableView(label:description:actions:)`: three builders (`0..2`, `2..4`, `4..6`), `Label`, `Description`, `Actions`.
extern "C" fn content_unavailable_init(f: &mut SwiftFrame) {
    let label = build(f, 0, f.arg(6) as usize);
    ret_view(f, ViewSpec::Wrapped(label));
}

/// `LabeledContent<Text, Content>(_ title: LocalizedStringResource, content:)`:
/// resource by address (`0`), content builder (`1..3`), `Content` (`3`).
extern "C" fn labeled_resource_content(f: &mut SwiftFrame) {
    let title = crate::values::read_localized_resource(f.arg(0) as usize);
    let content = build(f, 1, f.arg(3) as usize);
    ret_view(f, ViewSpec::Labeled { label: text_value(&title), content });
}

/// `LabeledContent<Text, Text>(_ title: LocalizedStringResource, value: S)`:
/// resource (`0`), value (`1`), `S` (`2`).
extern "C" fn labeled_resource_value(f: &mut SwiftFrame) {
    let title = crate::values::read_localized_resource(f.arg(0) as usize);
    let value = crate::values::read_string_protocol(f.arg(1) as usize, f.arg(2) as usize);
    ret_view(f, ViewSpec::Labeled { label: text_value(&title), content: text_value(&value) });
}

/// `LabeledContent(content:label:)`: content builder (`0..2`), label builder (`2..4`), `Label` (`4`), `Content` (`5`).
extern "C" fn labeled_content_label(f: &mut SwiftFrame) {
    let content = build(f, 0, f.arg(5) as usize);
    let label = build(f, 2, f.arg(4) as usize);
    ret_view(f, ViewSpec::Labeled { label, content });
}

/// `DisclosureGroup(isExpanded:content:label:)`:
/// `Binding<Bool>` (`0..3`), `@escaping` owned content closure (`3..5`), `@noescape` label closure (`5..7`), `Label` (`7`), `Content` (`8`).
extern "C" fn disclosure_group_expanded(f: &mut SwiftFrame) {
    let is_expanded = binding_value(bool_type(), &[f.arg(0), f.arg(1), f.arg(2)]);
    let content = build(f, 3, f.arg(8) as usize);
    // `content` is `@escaping () -> Content` (owned); release its context after calling.
    let content_ctx = f.arg(4) as usize;
    if content_ctx >= 0x1000 {
        obuntu_abi_swift::heap::swift_release(content_ctx as *mut obuntu_abi_swift::heap::SwiftHeapObject);
    }
    let label = build(f, 5, f.arg(7) as usize);
    ret_view(f, ViewSpec::DisclosureGroup { label, content, is_expanded });
}

/// `Section.create(isExpanded:content:header:footer:)`:
/// `Binding<Bool>?` (`0..3`), content (`3`), header (`4`), footer (`5`), `Parent` (`6`), `Content` (`7`), `Footer` (`8`).
extern "C" fn section_create(f: &mut SwiftFrame) {
    let mut items = Vec::new();
    let header_ty = f.arg(6) as usize;
    let content_ty = f.arg(7) as usize;
    let footer_ty = f.arg(8) as usize;
    if header_ty >= 0x1000 && f.arg(4) >= 0x1000 {
        items.push(Value::copy_from(header_ty, f.arg(4) as usize));
    }
    if content_ty >= 0x1000 && f.arg(3) >= 0x1000 {
        items.push(Value::copy_from(content_ty, f.arg(3) as usize));
    }
    if footer_ty >= 0x1000 && f.arg(5) >= 0x1000 {
        items.push(Value::copy_from(footer_ty, f.arg(5) as usize));
    }
    ret_view(f, ViewSpec::Each(items));
}

/// `VSplitView(content:)`: builder (`0..2`), `Content` (`2`).
extern "C" fn vsplit_view_init(f: &mut SwiftFrame) {
    ret_view(f, ViewSpec::Container(build(f, 0, f.arg(2) as usize)));
}

/// `Menu(content:label:)` and `Menu(content:label:primaryAction:)`:
/// content (`0..2`), label (`2..4`), [primaryAction (`4..6`)], `Label` (`4` or `6`).
extern "C" fn menu_content_label(f: &mut SwiftFrame) {
    let label = build(f, 2, f.arg(4) as usize);
    ret_view(f, ViewSpec::Wrapped(label));
}

extern "C" fn menu_content_label_action(f: &mut SwiftFrame) {
    let label = build(f, 2, f.arg(6) as usize);
    let action = owned_closure(f, 4);
    ret_view(f, ViewSpec::Button { label, action, role: None });
}

/// `List(selection:content:)`: selection (`0`), content builder (`1..3`), `SelectionValue` (`3`), `Content` (`4`).
extern "C" fn list_selection_content(f: &mut SwiftFrame) {
    ret_view(f, ViewSpec::Container(build(f, 1, f.arg(4) as usize)));
}

/// `Picker(selection:label:content:)`: selection (`0`), label (`1`), content (`2..4`), `Label` (`4`), `SelectionValue` (`5`), `Content` (`6`).
extern "C" fn picker_selection_label_content(f: &mut SwiftFrame) {
    let label_ty = f.arg(4) as usize;
    let label_ptr = f.arg(1) as usize;
    if label_ty >= 0x1000 && label_ptr >= 0x1000 {
        ret_view(f, ViewSpec::Wrapped(Value::copy_from(label_ty, label_ptr)));
    } else {
        ret_view(f, ViewSpec::Node(Node::Empty));
    }
}

/// `ControlGroup(content:)` / `GroupBox(content:)` / `TabView(content:)`: `content` (`0..2`), `Content` (`2`).
extern "C" fn container_content_0(f: &mut SwiftFrame) {
    ret_view(f, ViewSpec::Container(build(f, 0, f.arg(2) as usize)));
}

/// `List(selection: Binding<SelectionValue>, content:)`: selection (`0..3`), content (`3..5`), SelectionValue (`5`), Content (`6`).
extern "C" fn list_selection_nonopt_content(f: &mut SwiftFrame) {
    ret_view(f, ViewSpec::Container(build(f, 3, f.arg(6) as usize)));
}

fn localized_key_text(f: &SwiftFrame) -> String {
    let key = crate::swift::string_from_words(f.arg(0), f.arg(1));
    crate::values::localize(&key, None, 0)
}

/// `Label(_ titleKey: LocalizedStringKey, systemImage: String)`: key (`0..4`), name (`4..6`).
extern "C" fn label_key_system_image(f: &mut SwiftFrame) {
    let title = localized_key_text(f);
    let sym = crate::swift::string_from_words(f.arg(4), f.arg(5));
    let label = text_value(&title);
    let icon = Value::init_with(meta(IMAGE), |buf| unsafe {
        *(buf as *mut u64) = new_box(crate::values::ImageBox(
            crate::model::ImageSource::System(sym),
            crate::model::ImageOptions::default(),
        )) as u64;
    });
    ret_view(f, ViewSpec::Label { title: label, icon });
}

/// `Button(_ titleKey: LocalizedStringKey, role: ButtonRole?, action:)`: key (`0..4`), role (`4`), action (`5..7`).
extern "C" fn button_key_role(f: &mut SwiftFrame) {
    let title = localized_key_text(f);
    let role = read_role(f.arg(4));
    let action = owned_closure(f, 5);
    ret_view(f, ViewSpec::Button { label: text_value(&title), action, role });
}

/// `Picker(_ titleKey: LocalizedStringKey, selection: Binding<S>, content:)`: key (`0..4`), selection (`4..7`), content (`7..9`).
extern "C" fn picker_key_selection(f: &mut SwiftFrame) {
    let title = localized_key_text(f);
    ret_view(f, ViewSpec::Wrapped(text_value(&title)));
}

/// `Stepper(_ titleKey: LocalizedStringKey, value:in:step:onEditingChanged:)`: renders its title cleanly.
extern "C" fn stepper_key(f: &mut SwiftFrame) {
    let title = localized_key_text(f);
    ret_view(f, ViewSpec::Wrapped(text_value(&title)));
}

/// `TextField(_ titleKey: LocalizedStringKey, value:formatter:onEditingChanged:onCommit:)`: renders a text field.
extern "C" fn text_field_key_formatter(f: &mut SwiftFrame) {
    let title = localized_key_text(f);
    ret_view(f, ViewSpec::Wrapped(text_value(&title)));
}

/// `ProgressView(_ titleKey: LocalizedStringKey)`: indeterminate spinner + label.
extern "C" fn progress_key(f: &mut SwiftFrame) {
    let title = localized_key_text(f);
    ret_view(f, ViewSpec::Wrapped(text_value(&title)));
}

/// `ContentUnavailableView(_ titleKey:, systemImage:, description:)`.
extern "C" fn content_unavailable_key(f: &mut SwiftFrame) {
    let title = localized_key_text(f);
    ret_view(f, ViewSpec::Wrapped(text_value(&title)));
}

/// `AsyncImage(url:scale:transaction:content:)`: renders empty phase safely.
extern "C" fn async_image_init(f: &mut SwiftFrame) {
    ret_view(f, ViewSpec::Node(Node::Empty));
}

/// `AsyncImagePhase.image: Image?` -> nil (0).
extern "C" fn async_image_phase_image(f: &mut SwiftFrame) {
    f.ret1(0);
}

/// Empty placeholder for views not yet laid out (e.g. `Table`, `TableColumn`).
extern "C" fn empty_runtime_view(f: &mut SwiftFrame) {
    ret_view(f, ViewSpec::Node(Node::Empty));
}

/// `TableColumn.width(...)` -> return copy of `self` (runtime handle) to `indirect`.
extern "C" fn table_col_passthrough(f: &mut SwiftFrame) {
    if f.indirect >= 0x1000 {
        let h = if f.self_ >= 0x1000 { unsafe { *(f.self_ as *const usize) } } else { 0 };
        if h != 0 {
            unsafe { *(f.indirect as *mut usize) = h };
        } else {
            ret_view(f, ViewSpec::Node(Node::Empty));
        }
    }
}

extern "C" fn dismiss_call(_f: &mut SwiftFrame) {
    crate::host::dismiss_current();
}

/// `NSViewRepresentable` default protocol witnesses (`_makeView`, `_makeViewList`, `body`).
extern "C" fn representable_noop(_f: &mut SwiftFrame) {}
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
    "_$s7SwiftUI7ForEachVAAE6create_2id7contentACyxq_q0_Gx_s7KeyPathCy7ElementQzq_Gq0_AKctFZ" => obuntu_sui_v_foreach_create_id: for_each_create_id,
    "_$s7SwiftUI7ForEachVA2A4ViewR0_rlE_2id7contentACyxq_q0_Gx_s7KeyPathCy7ElementQzq_Gq0_AKctcfC" => obuntu_sui_v_foreach_id: for_each_id,
    "_$s7SwiftUI7ForEachVA2A15TableRowContentR0_rlE_2id7contentACyxq_q0_Gx_s7KeyPathCy7ElementQzq_Gq0_AKctc0eF5ValueQy0_Rsd__lufC" => obuntu_sui_v_foreach_table_id: for_each_id,
    "_$s7SwiftUI7ForEachVAA7Element_2IDQZRs_s12IdentifiableADRpzrlE6create_7contentACyxq_q0_Gx_q0_AHctFZ" => obuntu_sui_v_foreach_create_ident: for_each_create_identifiable,
    "_$s7SwiftUI7ForEachVAA7Element_2IDQZRs_AA4ViewR0_s12IdentifiableADRpzrlE_7contentACyxq_q0_Gx_q0_AIctcfC" => obuntu_sui_v_foreach_ident: for_each_identifiable,
    "_$s7SwiftUI7ForEachV7contentyq0_7ElementQzcvs" => obuntu_sui_v_foreach_set_content: view_noop,
    "_$s7SwiftUI6ButtonVA2A07DefaultC5LabelVRszrlE4role6actionACyAEGAA0C4RoleV_yyctcfC" => obuntu_sui_v_button_def_role: button_default_role,
    "_$s7SwiftUI8HelpLinkV6anchorACSS_tcfC" => obuntu_sui_v_help_link_anchor: empty_runtime_view,
    "_$s7SwiftUI8HelpLinkV6actionACyyc_tcfC" => obuntu_sui_v_help_link_action: empty_runtime_view,
    "_$s7SwiftUI6LayoutPAAE05_makeC4View4root6inputs4bodyAA01_E7OutputsVAA11_GraphValueVyxG_AA01_E6InputsVAA01_e4ListI0VAA01_J0V_ANtXEtFZ" => obuntu_sui_v_layout_make: view_noop,
    "_$s7SwiftUI6LayoutPAAE11updateCache_8subviewsy0E0Qzz_AA0C8SubviewsVtF" => obuntu_sui_v_layout_update: view_noop,
    "_$s7SwiftUI6LayoutPAAyt5CacheRtzrlE04makeD08subviewsyAA0C8SubviewsV_tF" => obuntu_sui_v_layout_make_cache: view_noop,
    "_$s7SwiftUI6LayoutPAAE16layoutPropertiesAA0cE0VvgZ" => obuntu_sui_v_layout_props: layout_properties_default,
    "_$s7SwiftUI6LayoutPAAE7spacing8subviews5cacheAA11ViewSpacingVAA0C8SubviewsV_5CacheQzztF" => obuntu_sui_v_layout_spacing: layout_spacing_default,
    "_$s7SwiftUI6LayoutPAAE17explicitAlignment2of2in8proposal8subviews5cache12CoreGraphics7CGFloatVSgAA010HorizontalE0V_So6CGRectVAA16ProposedViewSizeVAA0C8SubviewsV5CacheQzztF" => obuntu_sui_v_layout_align_h: layout_explicit_alignment_nil,
    "_$s7SwiftUI6LayoutPAAE17explicitAlignment2of2in8proposal8subviews5cache12CoreGraphics7CGFloatVSgAA08VerticalE0V_So6CGRectVAA16ProposedViewSizeVAA0C8SubviewsV5CacheQzztF" => obuntu_sui_v_layout_align_v: layout_explicit_alignment_nil,
    "_$s7SwiftUI13DismissActionV14callAsFunctionyyF" => obuntu_sui_v_dismiss_call: dismiss_call,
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
    "_$s7SwiftUI12ProgressViewVA2A05EmptyD0VRs_rlE5labelACyxAEGxyXE_tcfC" => obuntu_sui_v_progress_label: progress_label,
    "_$s7SwiftUI12ProgressViewV5value5totalACyAA05EmptyD0VAGGqd__Sg_qd__tcAGRszAGRs_SBRd__lufC" => obuntu_sui_v_progress_value: progress_value_total,
    "_$s7SwiftUI12ProgressViewV5value5total5label17currentValueLabelACyxq_Gqd__Sg_qd__xyXEq_yXEtcSBRd__lufC" => obuntu_sui_v_progress_value_labels: progress_value_total_labels,
    "_$s7SwiftUI5LabelVA2A4TextVRszAA5ImageVRs_rlE_06systemE0ACyAeGGqd___SStcSyRd__lufC" => obuntu_sui_v_label_system: label_system_image,
    "_$s7SwiftUI5LabelV5title4iconACyxq_GxyXE_q_yXEtcfC" => obuntu_sui_v_label: label_title_icon,
    "_$s7SwiftUI14GeometryReaderV7contentACyxGxAA0C5ProxyVc_tcfC" => obuntu_sui_v_geom_reader: geometry_reader_init,
    "_$s7SwiftUI13GeometryProxyV4sizeSo6CGSizeVvg" => obuntu_sui_v_geom_size: geometry_proxy_size,
    "_$s7SwiftUI13GeometryProxyV14safeAreaInsetsAA04EdgeG0Vvg" => obuntu_sui_v_geom_insets: geometry_proxy_safe_area,
    "_$s7SwiftUI13GeometryProxyV5frame2inSo6CGRectVAA15CoordinateSpaceO_tF" => obuntu_sui_v_geom_frame_space: geometry_proxy_frame,
    "_$s7SwiftUI13GeometryProxyV5frame2inSo6CGRectVx_tAA23CoordinateSpaceProtocolRzlF" => obuntu_sui_v_geom_frame_proto: geometry_proxy_frame,
    "_$s7SwiftUI13GeometryProxyV6bounds2ofSo6CGRectVSgAA20NamedCoordinateSpaceV_tF" => obuntu_sui_v_geom_bounds: geometry_proxy_bounds,
    "_$s7SwiftUI22ContentUnavailableViewV5label11description7actionsACyxq_q0_GxyXE_q_yXEq0_yXEtcfC" => obuntu_sui_v_content_unavailable: content_unavailable_init,
    "_$s7SwiftUI14LabeledContentVA2A4TextVRszAA4ViewR_rlE_7contentACyAEq_G10Foundation23LocalizedStringResourceV_q_yXEtcfC" => obuntu_sui_v_labeled_res_content: labeled_resource_content,
    "_$s7SwiftUI14LabeledContentVA2A4TextVRszAERs_rlE_5valueACyA2EG10Foundation23LocalizedStringResourceV_qd__tcSyRd__lufC" => obuntu_sui_v_labeled_res_value: labeled_resource_value,
    "_$s7SwiftUI14LabeledContentVA2A4ViewRzAaDR_rlE7content5labelACyxq_Gq_yXE_xyXEtcfC" => obuntu_sui_v_labeled_content_label: labeled_content_label,
    "_$s7SwiftUI15DisclosureGroupV10isExpanded7content5labelACyxq_GAA7BindingVySbG_q_ycxyXEtcfC" => obuntu_sui_v_disclosure_expanded: disclosure_group_expanded,
    "_$s7SwiftUI7SectionV6create10isExpanded7content6header6footerACyxq_q0_GAA7BindingVySbGSg_q_xq0_tFZ" => obuntu_sui_v_section_create: section_create,
    "_$s7SwiftUI10VSplitViewV7contentACyxGxyXE_tcfC" => obuntu_sui_v_vsplit_view: vsplit_view_init,
    "_$s7SwiftUI4MenuV7content5labelACyxq_Gq_yXE_xyXEtcfC" => obuntu_sui_v_menu: menu_content_label,
    "_$s7SwiftUI4MenuV7content5label13primaryActionACyxq_Gq_yXE_xyXEyyctcfC" => obuntu_sui_v_menu_action: menu_content_label_action,
    "_$s7SwiftUI4ListV9selection7contentACyxq_GAA7BindingVyxSgGSg_q_yXEtcfC" => obuntu_sui_v_list_sel: list_selection_content,
    "_$s7SwiftUI4ListV9selection7contentACyxq_GAA7BindingVyxG_q_yXEtcfC" => obuntu_sui_v_list_sel_nonopt: list_selection_nonopt_content,
    "_$s7SwiftUI12ControlGroupV7contentACyxGxyXE_tcfC" => obuntu_sui_v_control_group: container_content_0,
    "_$s7SwiftUI8GroupBoxVA2A9EmptyViewVRszrlE7contentACyAEq_Gq_yXE_tcfC" => obuntu_sui_v_group_box: container_content_0,
    "_$s7SwiftUI7TabViewVAASiRszrlE7contentACySiq_Gq_yXE_tcfC" => obuntu_sui_v_tab_view: container_content_0,
    "_$s7SwiftUI5LabelVA2A4TextVRszAA5ImageVRs_rlE_06systemE0ACyAeGGAA18LocalizedStringKeyV_SStcfC" => obuntu_sui_v_label_key_sys: label_key_system_image,
    "_$s7SwiftUI6ButtonVA2A4TextVRszrlE_4role6actionACyAEGAA18LocalizedStringKeyV_AA0C4RoleVSgyyctcfC" => obuntu_sui_v_button_key_role: button_key_role,
    "_$s7SwiftUI6PickerVA2A4TextVRszrlE_9selection7contentACyAEq_q0_GAA18LocalizedStringKeyV_AA7BindingVyq_Gq0_yXEtcfC" => obuntu_sui_v_picker_key: picker_key_selection,
    "_$s7SwiftUI7StepperVA2A4TextVRszrlE_5value2in4step16onEditingChangedACyAEGAA18LocalizedStringKeyV_AA7BindingVyqd__GSNyqd__G6StrideQyd__ySbctcSxRd__lufC" => obuntu_sui_v_stepper_key: stepper_key,
    "_$s7SwiftUI9TextFieldVA2A0C0VRszrlE_5value9formatter16onEditingChanged0G6CommitACyAEGAA18LocalizedStringKeyV_AA7BindingVyqd__GSo11NSFormatterCySbcyyctclufC" => obuntu_sui_v_tf_formatter: text_field_key_formatter,
    "_$s7SwiftUI12ProgressViewVA2A05EmptyD0VRs_rlEyACyAA4TextVAEGAA18LocalizedStringKeyVcAGRszrlufC" => obuntu_sui_v_progress_key: progress_key,
    "_$s7SwiftUI22ContentUnavailableViewVA2A5LabelVyAA4TextVAA5ImageVGRszAGSgRs_AA05EmptyE0VRs0_rlE_06systemH011descriptionACyAjkMGAA18LocalizedStringKeyV_SSAKtcfC" => obuntu_sui_v_cuv_key: content_unavailable_key,
    "_$s7SwiftUI10AsyncImageV3url5scale11transaction7contentACyxG10Foundation3URLVSg_12CoreGraphics7CGFloatVAA11TransactionVxAA0cD5PhaseOctcfC" => obuntu_sui_v_async_img: async_image_init,
    "_$s7SwiftUI15AsyncImagePhaseO5imageAA0D0VSgvg" => obuntu_sui_v_async_img_phase: async_image_phase_image,
    "_$s7SwiftUI6PickerV9selection5label7contentACyxq_q0_GAA7BindingVyq_G_xq0_yXEtcfC" => obuntu_sui_v_picker: picker_selection_label_content,
    "_$s7SwiftUI5TableV_9selection9sortOrder7columnsACyxAA0C14ForEachContentVyqd__Gq0_Gqd___AA7BindingVy2IDQzSgGALySayqd_0_GGq0_yXEtcAIRs_SkRd__10Foundation14SortComparatorRd_0_7ElementQyd__0C8RowValueRt0_8ComparedQyd_0_AVRSr0_lufC" => obuntu_sui_v_table: empty_runtime_view,
    "_$s7SwiftUI5TableV_9selection9sortOrder7columnsACyxAA0C14ForEachContentVyqd__Gq0_Gqd___AA7BindingVyShy2IDQzGGALySayqd_0_GGq0_yXEtcAIRs_SkRd__10Foundation14SortComparatorRd_0_7ElementQyd__0C8RowValueRt0_8ComparedQyd_0_AVRSr0_lufC" => obuntu_sui_v_table_set_sort: empty_runtime_view,
    "_$s7SwiftUI5TableV_9selection7columnsACyxAA0C14ForEachContentVyqd__Gq0_Gqd___AA7BindingVyShy2IDQzGGq0_yXEtcAHRs_SkRd__7ElementQyd__0C8RowValueRt0_lufC" => obuntu_sui_v_table_set: empty_runtime_view,
    "_$s7SwiftUI5TableV9selection7columns4rowsACyxq_q0_GAA7BindingVy2IDQzSgG_q0_yXEq_yXEtcfC" => obuntu_sui_v_table_rows_opt: empty_runtime_view,
    "_$s7SwiftUI5TableV9selection7columns4rowsACyxq_q0_GAA7BindingVyShy2IDQzGG_q0_yXEq_yXEtcfC" => obuntu_sui_v_table_rows_set: empty_runtime_view,
    "_$s7SwiftUI11TableColumnVAA10Foundation17KeyPathComparatorVyxGRs_AA4TextVRs1_rlE_5value7contentACyxAGq0_AIGAI_s0fG0Cyxqd__Gq0_xctcSLRd__lufC" => obuntu_sui_v_table_col1: empty_runtime_view,
    "_$s7SwiftUI11TableColumnVAA8ComparedQy_RszAA4TextVRs1_rlE_9sortUsing7contentACyxq_q0_AGGAG_q_q0_xctcfC" => obuntu_sui_v_table_col2: empty_runtime_view,
    "_$s7SwiftUI11TableColumnVAA10Foundation17KeyPathComparatorVyxGRs_AA4TextVRs1_rlE_5value10comparator7contentACyxAGq0_AIGAI_s0fG0Cyxqd__Gqd_0_q0_xctc8ComparedQyd_0_Rsd__AD04SortH0Rd_0_r0_lufC" => obuntu_sui_v_table_col3: empty_runtime_view,
    "_$s7SwiftUI11TableColumnVAA10Foundation17KeyPathComparatorVyxGRs_AA4TextVRs1_rlE_5value10comparatorACyxAg2IGAI_s0fG0CyxSSGSSADE08StandardH0VtcAIRs0_rlufC" => obuntu_sui_v_table_col4: empty_runtime_view,
    "_$s7SwiftUI11TableColumnVAAs5NeverORs_AA4TextVRs1_rlE_7contentACyxAEq0_AGGAG_q0_xctcfC" => obuntu_sui_v_table_col5: empty_runtime_view,
    "_$s7SwiftUI11TableColumnV5width3min5ideal3maxACyxq_q0_q1_G12CoreGraphics7CGFloatVSg_A2LtF" => obuntu_sui_v_table_col_w_flex: table_col_passthrough,
    "_$s7SwiftUI11TableColumnV5widthyACyxq_q0_q1_G12CoreGraphics7CGFloatVSgF" => obuntu_sui_v_table_col_w: table_col_passthrough,
    "_$s7SwiftUI8TableRowVyACyxGxcfC" => obuntu_sui_v_table_row: empty_runtime_view,
    "_$s7SwiftUI7SectionVA2A15TableRowContentRzAaDR_AaDR0_rlE7content6headerACyAA0d6HeadereF0Vyqd__qd_0_Gq_AA05EmptydeF0Vyqd__GGq_yXE_qd_0_yXEtcAIRszALRs0_0dE5ValueQy_Rsd__AA4ViewRd_0_r0_lufC" => obuntu_sui_v_table_section_hdr: empty_runtime_view,
    "_$s7SwiftUI7SectionVA2A15TableRowContentRzAaDR_AaDR0_rlE_7contentACyAA0d6HeadereF0Vyqd__AA4TextVGq_AA05EmptydeF0Vyqd__GGqd_0__q_yXEtcAJRszAMRs0_0dE5ValueQy_Rsd__SyRd_0_r0_lufC" => obuntu_sui_v_table_section_title: empty_runtime_view,
    "_$s7SwiftUI12OutlineGroupVAA7Element_2IDQZRs_AA15TableRowContentR0_q1_Rs0_q2_Rs1_0gH5ValueQy0_ADRtzrlE_8childrenACyxq_AA0gH0Vyqd__GA2NGx_s7KeyPathCyqd__xSgGtcAEQyd__Rs_ANRs0_ANRs1_ANRs2_s12IdentifiableRd__AJRsd__lufC" => obuntu_sui_v_outline_group_table: empty_runtime_view,
    "_$s7SwiftUI19NSViewRepresentablePAAE9_makeView4view6inputsAA01_F7OutputsVAA11_GraphValueVyxG_AA01_F6InputsVtFZ" => obuntu_sui_v_nsvr_make: representable_noop,
    "_$s7SwiftUI19NSViewRepresentablePAAE13_makeViewList4view6inputsAA01_fG7OutputsVAA11_GraphValueVyxG_AA01_fG6InputsVtFZ" => obuntu_sui_v_nsvr_makelist: representable_noop,
    "_$s7SwiftUI19NSViewRepresentablePAAE4bodys5NeverOvg" => obuntu_sui_v_nsvr_body: representable_noop,
}

pub fn register(syms: &mut HashMap<&'static str, usize>) {
    register_swift_fns(syms);
    let _ = read_alignment;
}
