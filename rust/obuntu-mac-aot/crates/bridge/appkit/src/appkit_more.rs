//! High-frequency AppKit, Accessibility, Kill-Ring, and TextKit 2 classes & C functions
//! imported across macOS apps (`NSAccessibilityElement`, `NSAccessibilityCustomAction`,
//! `AXCustomContent`, `NSHapticFeedbackManager`, `NSMenuItemBadge`, `NSDataAsset`,
//! `NSHelpManager`, `NSPathControl`, `NSTokenField`, `NSSliderAccessory`,
//! `NSFilePromiseProvider`, `NSTextContentStorage`, `NSTextLayoutManager`,
//! `NSTextLineFragment`, `NSTextRange`, `NSTextList`, `NSTextInsertionIndicator`,
//! and Cocoa Kill-Ring / Services / FocusRing C functions).

use obuntu_abi_foundation::collections::{nsarray_from_vec, nsdata_from_bytes};
use obuntu_abi_foundation::payload::{add_class_method, add_method, alloc_with_payload, define_class, get_class, payload_init_if_null, payload_ref};
use obuntu_abi_foundation::strings::{nsstring_from_str, nsstring_to_string, NSRange};
use obuntu_abi_foundation::support::{send, Held};
use obuntu_abi_objc::dispatch::objc_autorelease;
use obuntu_abi_objc::runtime::{objc_alloc_init, object_getClass};
use obuntu_bridge_cg::CGRect;
use std::collections::HashMap;
use std::ffi::{c_char, c_void};
use std::sync::{Mutex, OnceLock};

// --- Cocoa / Emacs Kill Ring ---

#[derive(Default)]
struct KillRing {
    ring: Vec<String>,
    cap: usize,
    yank_idx: usize,
    yanked: bool,
    new_seq: bool,
}

fn kill_ring() -> &'static Mutex<KillRing> {
    static KR: OnceLock<Mutex<KillRing>> = OnceLock::new();
    KR.get_or_init(|| Mutex::new(KillRing { ring: Vec::new(), cap: 16, yank_idx: 0, yanked: false, new_seq: true }))
}

pub extern "C" fn ns_initialize_kill_ring() {
    let mut kr = kill_ring().lock().unwrap();
    if kr.cap == 0 {
        kr.cap = 16;
    }
}

pub extern "C" fn ns_new_kill_ring_sequence() {
    let mut kr = kill_ring().lock().unwrap();
    kr.new_seq = true;
    kr.yanked = false;
}

pub extern "C" fn ns_append_to_kill_ring(s: *const c_void) {
    let Some(text) = nsstring_to_string(s) else { return };
    let mut kr = kill_ring().lock().unwrap();
    if kr.new_seq || kr.ring.is_empty() {
        kr.ring.insert(0, text);
        let cap = kr.cap.max(1);
        kr.ring.truncate(cap);
        kr.new_seq = false;
    } else {
        kr.ring[0].push_str(&text);
    }
    kr.yank_idx = 0;
    kr.yanked = false;
}

pub extern "C" fn ns_set_kill_ring_to_yanked_state() {
    let mut kr = kill_ring().lock().unwrap();
    kr.yanked = true;
}

pub extern "C" fn ns_yank_from_kill_ring() -> *mut c_void {
    let mut kr = kill_ring().lock().unwrap();
    if kr.ring.is_empty() {
        return objc_autorelease(nsstring_from_str(""));
    }
    let s = kr.ring[kr.yank_idx % kr.ring.len()].clone();
    if kr.yanked && kr.ring.len() > 1 {
        kr.yank_idx = (kr.yank_idx + 1) % kr.ring.len();
    }
    objc_autorelease(nsstring_from_str(&s))
}

// --- AppKit / AX C helpers ---

pub extern "C" fn ns_set_focus_ring_style(_placement: isize) {}
pub extern "C" fn ns_perform_service(_item_name: *const c_void, _pboard: *const c_void) -> bool { false }
pub extern "C" fn ns_update_dynamic_services() {}
pub extern "C" fn ns_show_animation_effect(
    _effect: usize,
    _x: f64,
    _y: f64,
    _w: f64,
    _h: f64,
    delegate: *mut c_void,
    did_end_sel: *const c_char,
    ctx: *mut c_void,
) {
    if !delegate.is_null() && !did_end_sel.is_null() {
        obuntu_abi_objc::dispatch::objc_msgSend(delegate, did_end_sel, ctx as usize, 0, 0, 0);
    }
}
pub extern "C" fn ax_animated_images_enabled() -> bool { true }
pub extern "C" fn ax_ui_element_get_window(_elem: *const c_void, wid_out: *mut u32) -> i32 {
    if wid_out.is_null() {
        return -25200; // kAXErrorFailure
    }
    unsafe { *wid_out = 1 };
    0
}

// --- NSAccessibilityElement / NSAccessibilityCustomAction / AXCustomContent ---

#[derive(Default)]
struct AxElemState {
    role: Held,
    title: Held,
    label: Held,
    value: Held,
    identifier: Held,
    parent: Held,
    children: Held,
    frame: CGRect,
}
struct AxElemPayload(Mutex<AxElemState>);
impl Default for AxElemPayload {
    fn default() -> Self { Self(Mutex::new(AxElemState::default())) }
}
fn ax_data(this: *mut c_void) -> Option<&'static AxElemPayload> {
    unsafe { payload_init_if_null::<AxElemPayload>(this) }
}
extern "C-unwind" fn ax_elem_with_role(_: *mut c_void, _: *const c_char, role: *mut c_void, frame: CGRect, label: *mut c_void, parent: *mut c_void) -> *mut c_void {
    let obj = objc_alloc_init(get_class("NSAccessibilityElement"));
    if let Some(p) = ax_data(obj) {
        let mut g = p.0.lock().unwrap();
        g.role = Held::new(role);
        g.frame = frame;
        g.label = Held::new(label);
        g.parent = Held::new(parent);
    }
    objc_autorelease(obj)
}
extern "C-unwind" fn ax_get_role(this: *mut c_void, _: *const c_char) -> *mut c_void { ax_data(this).map_or(std::ptr::null_mut(), |p| p.0.lock().unwrap().role.get()) }
extern "C-unwind" fn ax_set_role(this: *mut c_void, _: *const c_char, v: *mut c_void) { if let Some(p) = ax_data(this) { p.0.lock().unwrap().role = Held::new(v); } }
extern "C-unwind" fn ax_get_title(this: *mut c_void, _: *const c_char) -> *mut c_void { ax_data(this).map_or(std::ptr::null_mut(), |p| p.0.lock().unwrap().title.get()) }
extern "C-unwind" fn ax_set_title(this: *mut c_void, _: *const c_char, v: *mut c_void) { if let Some(p) = ax_data(this) { p.0.lock().unwrap().title = Held::new(v); } }
extern "C-unwind" fn ax_get_label(this: *mut c_void, _: *const c_char) -> *mut c_void { ax_data(this).map_or(std::ptr::null_mut(), |p| p.0.lock().unwrap().label.get()) }
extern "C-unwind" fn ax_set_label(this: *mut c_void, _: *const c_char, v: *mut c_void) { if let Some(p) = ax_data(this) { p.0.lock().unwrap().label = Held::new(v); } }
extern "C-unwind" fn ax_get_value(this: *mut c_void, _: *const c_char) -> *mut c_void { ax_data(this).map_or(std::ptr::null_mut(), |p| p.0.lock().unwrap().value.get()) }
extern "C-unwind" fn ax_set_value(this: *mut c_void, _: *const c_char, v: *mut c_void) { if let Some(p) = ax_data(this) { p.0.lock().unwrap().value = Held::new(v); } }
extern "C-unwind" fn ax_get_id(this: *mut c_void, _: *const c_char) -> *mut c_void { ax_data(this).map_or(std::ptr::null_mut(), |p| p.0.lock().unwrap().identifier.get()) }
extern "C-unwind" fn ax_set_id(this: *mut c_void, _: *const c_char, v: *mut c_void) { if let Some(p) = ax_data(this) { p.0.lock().unwrap().identifier = Held::new(v); } }
extern "C-unwind" fn ax_get_parent(this: *mut c_void, _: *const c_char) -> *mut c_void { ax_data(this).map_or(std::ptr::null_mut(), |p| p.0.lock().unwrap().parent.get()) }
extern "C-unwind" fn ax_set_parent(this: *mut c_void, _: *const c_char, v: *mut c_void) { if let Some(p) = ax_data(this) { p.0.lock().unwrap().parent = Held::new(v); } }
extern "C-unwind" fn ax_get_children(this: *mut c_void, _: *const c_char) -> *mut c_void {
    let cur = ax_data(this).map_or(std::ptr::null_mut(), |p| p.0.lock().unwrap().children.get());
    if cur.is_null() { objc_autorelease(nsarray_from_vec(Vec::new())) } else { cur }
}
extern "C-unwind" fn ax_set_children(this: *mut c_void, _: *const c_char, v: *mut c_void) { if let Some(p) = ax_data(this) { p.0.lock().unwrap().children = Held::new(v); } }
extern "C-unwind" fn ax_set_frame(this: *mut c_void, _: *const c_char, frame: CGRect) {
    if let Some(p) = ax_data(this) {
        p.0.lock().unwrap().frame = frame;
    }
}
extern "C-unwind" fn ax_get_frame(this: *mut c_void, _: *const c_char) -> CGRect {
    ax_data(this).map_or(CGRect::default(), |p| p.0.lock().unwrap().frame)
}

#[derive(Default)]
struct AxActionState {
    name: Held,
    handler: Held,
    target: Held,
    sel: usize,
}
struct AxActionPayload(Mutex<AxActionState>);
impl Default for AxActionPayload { fn default() -> Self { Self(Mutex::new(AxActionState::default())) } }
fn ax_act(this: *mut c_void) -> Option<&'static AxActionPayload> { unsafe { payload_init_if_null::<AxActionPayload>(this) } }
extern "C-unwind" fn ax_act_init_handler(this: *mut c_void, _: *const c_char, name: *mut c_void, handler: *mut c_void) -> *mut c_void {
    if let Some(p) = ax_act(this) {
        let mut g = p.0.lock().unwrap();
        g.name = Held::new(name);
        g.handler = Held::new(handler);
    }
    this
}
extern "C-unwind" fn ax_act_init_target(this: *mut c_void, _: *const c_char, name: *mut c_void, target: *mut c_void, sel: usize) -> *mut c_void {
    if let Some(p) = ax_act(this) {
        let mut g = p.0.lock().unwrap();
        g.name = Held::new(name);
        g.target = Held::new(target);
        g.sel = sel;
    }
    this
}
extern "C-unwind" fn ax_act_name(this: *mut c_void, _: *const c_char) -> *mut c_void {
    ax_act(this).map_or(std::ptr::null_mut(), |p| p.0.lock().unwrap().name.get())
}

#[derive(Default)]
struct AxContentState { label: Held, value: Held, importance: usize }
struct AxContentPayload(Mutex<AxContentState>);
impl Default for AxContentPayload { fn default() -> Self { Self(Mutex::new(AxContentState::default())) } }
fn ax_content(this: *mut c_void) -> Option<&'static AxContentPayload> { unsafe { payload_init_if_null::<AxContentPayload>(this) } }
extern "C-unwind" fn ax_content_with(_: *mut c_void, _: *const c_char, label: *mut c_void, value: *mut c_void) -> *mut c_void {
    let obj = objc_alloc_init(get_class("AXCustomContent"));
    if let Some(p) = ax_content(obj) {
        let mut g = p.0.lock().unwrap();
        g.label = Held::new(label);
        g.value = Held::new(value);
    }
    objc_autorelease(obj)
}
extern "C-unwind" fn ax_content_label(this: *mut c_void, _: *const c_char) -> *mut c_void { ax_content(this).map_or(std::ptr::null_mut(), |p| p.0.lock().unwrap().label.get()) }
extern "C-unwind" fn ax_content_value(this: *mut c_void, _: *const c_char) -> *mut c_void { ax_content(this).map_or(std::ptr::null_mut(), |p| p.0.lock().unwrap().value.get()) }
extern "C-unwind" fn ax_content_imp(this: *mut c_void, _: *const c_char) -> usize { ax_content(this).map_or(0, |p| p.0.lock().unwrap().importance) }
extern "C-unwind" fn ax_content_set_imp(this: *mut c_void, _: *const c_char, v: usize) { if let Some(p) = ax_content(this) { p.0.lock().unwrap().importance = v; } }

// --- NSHapticFeedbackManager ---

extern "C-unwind" fn haptic_default_performer(_: *mut c_void, _: *const c_char) -> *mut c_void {
    static INST: OnceLock<usize> = OnceLock::new();
    *INST.get_or_init(|| objc_alloc_init(get_class("NSHapticFeedbackManager")) as usize) as *mut c_void
}
extern "C-unwind" fn haptic_perform(_: *mut c_void, _: *const c_char, _pattern: isize, _time: usize) {}

// --- NSMenuItemBadge ---

struct BadgeData { count: isize, kind: isize, text: Option<String> }
extern "C-unwind" fn badge_alerts(_: *mut c_void, _: *const c_char, count: isize) -> *mut c_void {
    objc_autorelease(alloc_with_payload(get_class("NSMenuItemBadge"), BadgeData { count, kind: 1, text: None }))
}
extern "C-unwind" fn badge_new_items(_: *mut c_void, _: *const c_char, count: isize) -> *mut c_void {
    objc_autorelease(alloc_with_payload(get_class("NSMenuItemBadge"), BadgeData { count, kind: 2, text: None }))
}
extern "C-unwind" fn badge_updates(_: *mut c_void, _: *const c_char, count: isize) -> *mut c_void {
    objc_autorelease(alloc_with_payload(get_class("NSMenuItemBadge"), BadgeData { count, kind: 0, text: None }))
}
extern "C-unwind" fn badge_init_count(_: *mut c_void, _: *const c_char, count: isize, kind: isize) -> *mut c_void {
    alloc_with_payload(get_class("NSMenuItemBadge"), BadgeData { count, kind, text: None })
}
extern "C-unwind" fn badge_init_str(_: *mut c_void, _: *const c_char, s: *const c_void) -> *mut c_void {
    alloc_with_payload(get_class("NSMenuItemBadge"), BadgeData { count: 0, kind: 0, text: nsstring_to_string(s) })
}
extern "C-unwind" fn badge_count(this: *mut c_void, _: *const c_char) -> isize { unsafe { payload_ref::<BadgeData>(this) }.map_or(0, |d| d.count) }
extern "C-unwind" fn badge_type(this: *mut c_void, _: *const c_char) -> isize { unsafe { payload_ref::<BadgeData>(this) }.map_or(0, |d| d.kind) }
extern "C-unwind" fn badge_str(this: *mut c_void, _: *const c_char) -> *mut c_void {
    unsafe { payload_ref::<BadgeData>(this) }
        .and_then(|d| d.text.as_deref())
        .map(|s| objc_autorelease(nsstring_from_str(s)))
        .unwrap_or(std::ptr::null_mut())
}

// --- NSDataAsset ---

struct DataAssetPayload { name: String, data: Held }
extern "C-unwind" fn data_asset_init_bundle(_: *mut c_void, _: *const c_char, name: *const c_void, bundle: *mut c_void) -> *mut c_void {
    let Some(n) = nsstring_to_string(name) else { return std::ptr::null_mut() };
    let b = if bundle.is_null() { send(get_class("NSBundle") as *mut c_void, "mainBundle", &[]) } else { bundle };
    let res_path = send(b, "resourcePath", &[]);
    let Some(dir) = nsstring_to_string(res_path) else { return std::ptr::null_mut() };
    // Try direct file in Resources first, then Assets.car raw lookup.
    let direct = std::path::Path::new(&dir).join(&n);
    if let Ok(bytes) = std::fs::read(&direct) {
        let d = nsdata_from_bytes(&bytes);
        return alloc_with_payload(get_class("NSDataAsset"), DataAssetPayload { name: n, data: Held::owned(d) });
    }
    std::ptr::null_mut()
}
extern "C-unwind" fn data_asset_init(this: *mut c_void, sel: *const c_char, name: *const c_void) -> *mut c_void {
    data_asset_init_bundle(this, sel, name, std::ptr::null_mut())
}
extern "C-unwind" fn data_asset_name(this: *mut c_void, _: *const c_char) -> *mut c_void {
    unsafe { payload_ref::<DataAssetPayload>(this) }.map_or(std::ptr::null_mut(), |d| objc_autorelease(nsstring_from_str(&d.name)))
}
extern "C-unwind" fn data_asset_data(this: *mut c_void, _: *const c_char) -> *mut c_void {
    unsafe { payload_ref::<DataAssetPayload>(this) }.map_or(std::ptr::null_mut(), |d| d.data.get())
}

// --- NSHelpManager / NSPathControl / NSSliderAccessory / NSFilePromiseProvider ---

extern "C-unwind" fn help_shared(_: *mut c_void, _: *const c_char) -> *mut c_void {
    static INST: OnceLock<usize> = OnceLock::new();
    *INST.get_or_init(|| objc_alloc_init(get_class("NSHelpManager")) as usize) as *mut c_void
}
extern "C-unwind" fn help_noop(_: *mut c_void, _: *const c_char, _: usize, _: usize) {}
extern "C-unwind" fn help_register_books(_: *mut c_void, _: *const c_char, _: *mut c_void) -> bool { true }

#[derive(Default)]
struct PathCtrlState { url: Held, style: isize }
struct PathCtrlPayload(Mutex<PathCtrlState>);
impl Default for PathCtrlPayload { fn default() -> Self { Self(Mutex::new(PathCtrlState::default())) } }
fn path_data(this: *mut c_void) -> Option<&'static PathCtrlPayload> { unsafe { payload_init_if_null::<PathCtrlPayload>(this) } }
extern "C-unwind" fn path_get_url(this: *mut c_void, _: *const c_char) -> *mut c_void { path_data(this).map_or(std::ptr::null_mut(), |p| p.0.lock().unwrap().url.get()) }
extern "C-unwind" fn path_set_url(this: *mut c_void, _: *const c_char, u: *mut c_void) { if let Some(p) = path_data(this) { p.0.lock().unwrap().url = Held::new(u); } }
extern "C-unwind" fn path_get_style(this: *mut c_void, _: *const c_char) -> isize { path_data(this).map_or(0, |p| p.0.lock().unwrap().style) }
extern "C-unwind" fn path_set_style(this: *mut c_void, _: *const c_char, s: isize) { if let Some(p) = path_data(this) { p.0.lock().unwrap().style = s; } }
extern "C-unwind" fn path_items(_: *mut c_void, _: *const c_char) -> *mut c_void { objc_autorelease(nsarray_from_vec(Vec::new())) }

#[derive(Default)]
struct SliderAccState { image: Held, enabled: bool }
struct SliderAccPayload(Mutex<SliderAccState>);
impl Default for SliderAccPayload { fn default() -> Self { Self(Mutex::new(SliderAccState { image: Held::default(), enabled: true })) } }
fn acc_data(this: *mut c_void) -> Option<&'static SliderAccPayload> { unsafe { payload_init_if_null::<SliderAccPayload>(this) } }
extern "C-unwind" fn slider_acc_with_img(_: *mut c_void, _: *const c_char, img: *mut c_void) -> *mut c_void {
    let obj = objc_alloc_init(get_class("NSSliderAccessory"));
    if let Some(p) = acc_data(obj) { p.0.lock().unwrap().image = Held::new(img); }
    objc_autorelease(obj)
}
extern "C-unwind" fn slider_acc_img(this: *mut c_void, _: *const c_char) -> *mut c_void { acc_data(this).map_or(std::ptr::null_mut(), |p| p.0.lock().unwrap().image.get()) }
extern "C-unwind" fn slider_acc_enabled(this: *mut c_void, _: *const c_char) -> bool { acc_data(this).is_some_and(|p| p.0.lock().unwrap().enabled) }
extern "C-unwind" fn slider_acc_set_enabled(this: *mut c_void, _: *const c_char, e: bool) { if let Some(p) = acc_data(this) { p.0.lock().unwrap().enabled = e; } }

#[derive(Default)]
struct PromiseState { file_type: Held, delegate: Held, user_info: Held }
struct PromisePayload(Mutex<PromiseState>);
impl Default for PromisePayload { fn default() -> Self { Self(Mutex::new(PromiseState::default())) } }
fn promise_data(this: *mut c_void) -> Option<&'static PromisePayload> { unsafe { payload_init_if_null::<PromisePayload>(this) } }
extern "C-unwind" fn promise_init(this: *mut c_void, _: *const c_char, ft: *mut c_void, del: *mut c_void) -> *mut c_void {
    if let Some(p) = promise_data(this) {
        let mut g = p.0.lock().unwrap();
        g.file_type = Held::new(ft);
        g.delegate = Held::new(del);
    }
    this
}
extern "C-unwind" fn promise_ft(this: *mut c_void, _: *const c_char) -> *mut c_void { promise_data(this).map_or(std::ptr::null_mut(), |p| p.0.lock().unwrap().file_type.get()) }
extern "C-unwind" fn promise_del(this: *mut c_void, _: *const c_char) -> *mut c_void { promise_data(this).map_or(std::ptr::null_mut(), |p| p.0.lock().unwrap().delegate.get()) }
extern "C-unwind" fn promise_ui(this: *mut c_void, _: *const c_char) -> *mut c_void { promise_data(this).map_or(std::ptr::null_mut(), |p| p.0.lock().unwrap().user_info.get()) }
extern "C-unwind" fn promise_set_ui(this: *mut c_void, _: *const c_char, u: *mut c_void) { if let Some(p) = promise_data(this) { p.0.lock().unwrap().user_info = Held::new(u); } }

// --- TextKit 2: NSTextRange, NSTextContentStorage, NSTextLayoutManager, NSTextLineFragment, NSTextList, NSTextInsertionIndicator ---

#[derive(Clone, Copy, Default)]
struct TextRangeData { loc: usize, end: usize }
extern "C-unwind" fn tr_init_loc_end(_: *mut c_void, _: *const c_char, loc: usize, end: usize) -> *mut c_void {
    alloc_with_payload(get_class("NSTextRange"), TextRangeData { loc, end: end.max(loc) })
}
extern "C-unwind" fn tr_loc(this: *mut c_void, _: *const c_char) -> usize { unsafe { payload_ref::<TextRangeData>(this) }.map_or(0, |d| d.loc) }
extern "C-unwind" fn tr_end(this: *mut c_void, _: *const c_char) -> usize { unsafe { payload_ref::<TextRangeData>(this) }.map_or(0, |d| d.end) }
extern "C-unwind" fn tr_empty(this: *mut c_void, _: *const c_char) -> bool { unsafe { payload_ref::<TextRangeData>(this) }.is_none_or(|d| d.loc >= d.end) }

#[derive(Default)]
struct TextContentState { attributed: Held, text_storage: Held, managers: Vec<Held> }
struct TextContentPayload(Mutex<TextContentState>);
impl Default for TextContentPayload { fn default() -> Self { Self(Mutex::new(TextContentState::default())) } }
fn tc_data(this: *mut c_void) -> Option<&'static TextContentPayload> { unsafe { payload_init_if_null::<TextContentPayload>(this) } }
extern "C-unwind" fn tc_get_attr(this: *mut c_void, _: *const c_char) -> *mut c_void { tc_data(this).map_or(std::ptr::null_mut(), |p| p.0.lock().unwrap().attributed.get()) }
extern "C-unwind" fn tc_set_attr(this: *mut c_void, _: *const c_char, a: *mut c_void) { if let Some(p) = tc_data(this) { p.0.lock().unwrap().attributed = Held::new(a); } }
extern "C-unwind" fn tc_get_storage(this: *mut c_void, _: *const c_char) -> *mut c_void { tc_data(this).map_or(std::ptr::null_mut(), |p| p.0.lock().unwrap().text_storage.get()) }
extern "C-unwind" fn tc_set_storage(this: *mut c_void, _: *const c_char, s: *mut c_void) { if let Some(p) = tc_data(this) { p.0.lock().unwrap().text_storage = Held::new(s); } }
extern "C-unwind" fn tc_add_lm(this: *mut c_void, _: *const c_char, lm: *mut c_void) { if let Some(p) = tc_data(this) { p.0.lock().unwrap().managers.push(Held::new(lm)); } }
extern "C-unwind" fn tc_doc_range(_: *mut c_void, _: *const c_char) -> *mut c_void {
    objc_autorelease(alloc_with_payload(get_class("NSTextRange"), TextRangeData { loc: 0, end: 0 }))
}

#[derive(Default)]
struct TextLmState { content: Held, container: Held, delegate: Held }
struct TextLmPayload(Mutex<TextLmState>);
impl Default for TextLmPayload { fn default() -> Self { Self(Mutex::new(TextLmState::default())) } }
fn tlm_data(this: *mut c_void) -> Option<&'static TextLmPayload> { unsafe { payload_init_if_null::<TextLmPayload>(this) } }
extern "C-unwind" fn tlm_get_content(this: *mut c_void, _: *const c_char) -> *mut c_void { tlm_data(this).map_or(std::ptr::null_mut(), |p| p.0.lock().unwrap().content.get()) }
extern "C-unwind" fn tlm_set_content(this: *mut c_void, _: *const c_char, c: *mut c_void) { if let Some(p) = tlm_data(this) { p.0.lock().unwrap().content = Held::new(c); } }
extern "C-unwind" fn tlm_get_cont(this: *mut c_void, _: *const c_char) -> *mut c_void { tlm_data(this).map_or(std::ptr::null_mut(), |p| p.0.lock().unwrap().container.get()) }
extern "C-unwind" fn tlm_set_cont(this: *mut c_void, _: *const c_char, c: *mut c_void) { if let Some(p) = tlm_data(this) { p.0.lock().unwrap().container = Held::new(c); } }
extern "C-unwind" fn tlm_get_del(this: *mut c_void, _: *const c_char) -> *mut c_void { tlm_data(this).map_or(std::ptr::null_mut(), |p| p.0.lock().unwrap().delegate.get()) }
extern "C-unwind" fn tlm_set_del(this: *mut c_void, _: *const c_char, d: *mut c_void) { if let Some(p) = tlm_data(this) { p.0.lock().unwrap().delegate = Held::new(d); } }
extern "C-unwind" fn tlm_ensure(_: *mut c_void, _: *const c_char, _: *mut c_void) {}

struct TextLineFragState { attr: Held, range: NSRange, bounds: CGRect }
impl Default for TextLineFragState {
    fn default() -> Self {
        Self { attr: Held::default(), range: NSRange { location: 0, length: 0 }, bounds: CGRect::default() }
    }
}
struct TextLineFragPayload(Mutex<TextLineFragState>);
impl Default for TextLineFragPayload { fn default() -> Self { Self(Mutex::new(TextLineFragState::default())) } }
fn tlf_data(this: *mut c_void) -> Option<&'static TextLineFragPayload> { unsafe { payload_init_if_null::<TextLineFragPayload>(this) } }
extern "C-unwind" fn tlf_attr(this: *mut c_void, _: *const c_char) -> *mut c_void { tlf_data(this).map_or(std::ptr::null_mut(), |p| p.0.lock().unwrap().attr.get()) }
extern "C-unwind" fn tlf_range(this: *mut c_void, _: *const c_char) -> NSRange { tlf_data(this).map_or(NSRange { location: 0, length: 0 }, |p| p.0.lock().unwrap().range) }
extern "C-unwind" fn tlf_bounds(this: *mut c_void, _: *const c_char) -> CGRect { tlf_data(this).map_or(CGRect::default(), |p| p.0.lock().unwrap().bounds) }

#[derive(Default)]
struct TextListState { format: Held, options: usize, start: isize }
struct TextListPayload(Mutex<TextListState>);
impl Default for TextListPayload { fn default() -> Self { Self(Mutex::new(TextListState { format: Held::default(), options: 0, start: 1 })) } }
fn tl_data(this: *mut c_void) -> Option<&'static TextListPayload> { unsafe { payload_init_if_null::<TextListPayload>(this) } }
extern "C-unwind" fn tl_init(this: *mut c_void, _: *const c_char, fmt: *mut c_void, opts: usize) -> *mut c_void {
    if let Some(p) = tl_data(this) {
        let mut g = p.0.lock().unwrap();
        g.format = Held::new(fmt);
        g.options = opts;
    }
    this
}
extern "C-unwind" fn tl_fmt(this: *mut c_void, _: *const c_char) -> *mut c_void { tl_data(this).map_or(std::ptr::null_mut(), |p| p.0.lock().unwrap().format.get()) }
extern "C-unwind" fn tl_opts(this: *mut c_void, _: *const c_char) -> usize { tl_data(this).map_or(0, |p| p.0.lock().unwrap().options) }
extern "C-unwind" fn tl_start(this: *mut c_void, _: *const c_char) -> isize { tl_data(this).map_or(1, |p| p.0.lock().unwrap().start) }
extern "C-unwind" fn tl_set_start(this: *mut c_void, _: *const c_char, n: isize) { if let Some(p) = tl_data(this) { p.0.lock().unwrap().start = n; } }
extern "C-unwind" fn tl_marker_for_num(this: *mut c_void, _: *const c_char, n: isize) -> *mut c_void {
    let fmt = tl_data(this).and_then(|p| nsstring_to_string(p.0.lock().unwrap().format.get())).unwrap_or_else(|| "{disc}".to_owned());
    let rendered = match fmt.as_str() {
        "{disc}" => "•".to_owned(),
        "{hyphen}" => "-".to_owned(),
        "{decimal}" => format!("{n}."),
        other => other.replace("{decimal}", &n.to_string()),
    };
    objc_autorelease(nsstring_from_str(&rendered))
}

pub fn register_classes() {
    let ns_obj = get_class("NSObject");
    let ns_view = get_class("NSView");
    let ns_ctrl = get_class("NSControl");
    let ns_tf = get_class("NSTextField");

    let axe = define_class::<AxElemPayload>("NSAccessibilityElement", ns_obj);
    add_class_method(axe, "accessibilityElementWithRole:frame:label:parent:", ax_elem_with_role as *const c_void);
    add_method(axe, "accessibilityRole", ax_get_role as *const c_void);
    add_method(axe, "setAccessibilityRole:", ax_set_role as *const c_void);
    add_method(axe, "accessibilityTitle", ax_get_title as *const c_void);
    add_method(axe, "setAccessibilityTitle:", ax_set_title as *const c_void);
    add_method(axe, "accessibilityLabel", ax_get_label as *const c_void);
    add_method(axe, "setAccessibilityLabel:", ax_set_label as *const c_void);
    add_method(axe, "accessibilityValue", ax_get_value as *const c_void);
    add_method(axe, "setAccessibilityValue:", ax_set_value as *const c_void);
    add_method(axe, "accessibilityIdentifier", ax_get_id as *const c_void);
    add_method(axe, "setAccessibilityIdentifier:", ax_set_id as *const c_void);
    add_method(axe, "accessibilityParent", ax_get_parent as *const c_void);
    add_method(axe, "setAccessibilityParent:", ax_set_parent as *const c_void);
    add_method(axe, "accessibilityChildren", ax_get_children as *const c_void);
    add_method(axe, "setAccessibilityChildren:", ax_set_children as *const c_void);
    add_method(axe, "accessibilityFrame", ax_get_frame as *const c_void);
    add_method(axe, "setAccessibilityFrame:", ax_set_frame as *const c_void);

    let axa = define_class::<AxActionPayload>("NSAccessibilityCustomAction", ns_obj);
    add_method(axa, "initWithName:handler:", ax_act_init_handler as *const c_void);
    add_method(axa, "initWithName:target:selector:", ax_act_init_target as *const c_void);
    add_method(axa, "name", ax_act_name as *const c_void);

    let axc = define_class::<AxContentPayload>("AXCustomContent", ns_obj);
    add_class_method(axc, "customContentWithLabel:value:", ax_content_with as *const c_void);
    add_class_method(axc, "customContentWithAttributedLabel:attributedValue:", ax_content_with as *const c_void);
    add_method(axc, "label", ax_content_label as *const c_void);
    add_method(axc, "value", ax_content_value as *const c_void);
    add_method(axc, "importance", ax_content_imp as *const c_void);
    add_method(axc, "setImportance:", ax_content_set_imp as *const c_void);

    let hap = define_class::<u8>("NSHapticFeedbackManager", ns_obj);
    add_class_method(hap, "defaultPerformer", haptic_default_performer as *const c_void);
    add_method(hap, "performFeedbackPattern:performanceTime:", haptic_perform as *const c_void);

    let badge = define_class::<BadgeData>("NSMenuItemBadge", ns_obj);
    add_class_method(badge, "alertsWithCount:", badge_alerts as *const c_void);
    add_class_method(badge, "newItemsWithCount:", badge_new_items as *const c_void);
    add_class_method(badge, "updatesWithCount:", badge_updates as *const c_void);
    add_method(badge, "initWithCount:type:", badge_init_count as *const c_void);
    add_method(badge, "initWithCount:", badge_init_count as *const c_void);
    add_method(badge, "initWithString:", badge_init_str as *const c_void);
    add_method(badge, "itemCount", badge_count as *const c_void);
    add_method(badge, "type", badge_type as *const c_void);
    add_method(badge, "stringValue", badge_str as *const c_void);

    let da = define_class::<DataAssetPayload>("NSDataAsset", ns_obj);
    add_method(da, "initWithName:", data_asset_init as *const c_void);
    add_method(da, "initWithName:bundle:", data_asset_init_bundle as *const c_void);
    add_method(da, "name", data_asset_name as *const c_void);
    add_method(da, "data", data_asset_data as *const c_void);

    let hm = define_class::<u8>("NSHelpManager", ns_obj);
    add_class_method(hm, "sharedHelpManager", help_shared as *const c_void);
    add_method(hm, "openHelpAnchor:inBook:", help_noop as *const c_void);
    add_method(hm, "findString:inBook:", help_noop as *const c_void);
    add_method(hm, "registerBooksInBundle:", help_register_books as *const c_void);

    let pc = define_class::<PathCtrlPayload>("NSPathControl", ns_ctrl);
    add_method(pc, "URL", path_get_url as *const c_void);
    add_method(pc, "setURL:", path_set_url as *const c_void);
    add_method(pc, "pathStyle", path_get_style as *const c_void);
    add_method(pc, "setPathStyle:", path_set_style as *const c_void);
    add_method(pc, "pathItems", path_items as *const c_void);

    let _tok = define_class::<u8>("NSTokenField", ns_tf);

    let sa = define_class::<SliderAccPayload>("NSSliderAccessory", ns_obj);
    add_class_method(sa, "accessoryWithImage:", slider_acc_with_img as *const c_void);
    add_method(sa, "image", slider_acc_img as *const c_void);
    add_method(sa, "isEnabled", slider_acc_enabled as *const c_void);
    add_method(sa, "setEnabled:", slider_acc_set_enabled as *const c_void);

    let fp = define_class::<PromisePayload>("NSFilePromiseProvider", ns_obj);
    add_method(fp, "initWithFileType:delegate:", promise_init as *const c_void);
    add_method(fp, "fileType", promise_ft as *const c_void);
    add_method(fp, "delegate", promise_del as *const c_void);
    add_method(fp, "userInfo", promise_ui as *const c_void);
    add_method(fp, "setUserInfo:", promise_set_ui as *const c_void);

    let tr = define_class::<TextRangeData>("NSTextRange", ns_obj);
    add_method(tr, "initWithLocation:endLocation:", tr_init_loc_end as *const c_void);
    add_method(tr, "initWithLocation:", tr_init_loc_end as *const c_void);
    add_method(tr, "location", tr_loc as *const c_void);
    add_method(tr, "endLocation", tr_end as *const c_void);
    add_method(tr, "isEmpty", tr_empty as *const c_void);

    let tc = define_class::<TextContentPayload>("NSTextContentStorage", ns_obj);
    add_method(tc, "attributedString", tc_get_attr as *const c_void);
    add_method(tc, "setAttributedString:", tc_set_attr as *const c_void);
    add_method(tc, "textStorage", tc_get_storage as *const c_void);
    add_method(tc, "setTextStorage:", tc_set_storage as *const c_void);
    add_method(tc, "addTextLayoutManager:", tc_add_lm as *const c_void);
    add_method(tc, "documentRange", tc_doc_range as *const c_void);

    let tlm = define_class::<TextLmPayload>("NSTextLayoutManager", ns_obj);
    add_method(tlm, "textContentManager", tlm_get_content as *const c_void);
    add_method(tlm, "setTextContentManager:", tlm_set_content as *const c_void);
    add_method(tlm, "textContainer", tlm_get_cont as *const c_void);
    add_method(tlm, "setTextContainer:", tlm_set_cont as *const c_void);
    add_method(tlm, "delegate", tlm_get_del as *const c_void);
    add_method(tlm, "setDelegate:", tlm_set_del as *const c_void);
    add_method(tlm, "ensureLayoutForRange:", tlm_ensure as *const c_void);
    add_method(tlm, "ensureLayoutForBounds:", tlm_ensure as *const c_void);

    let tlf = define_class::<TextLineFragPayload>("NSTextLineFragment", ns_obj);
    add_method(tlf, "attributedString", tlf_attr as *const c_void);
    add_method(tlf, "characterRange", tlf_range as *const c_void);
    add_method(tlf, "typographicBounds", tlf_bounds as *const c_void);

    let tl = define_class::<TextListPayload>("NSTextList", ns_obj);
    add_method(tl, "initWithMarkerFormat:options:", tl_init as *const c_void);
    add_method(tl, "markerFormat", tl_fmt as *const c_void);
    add_method(tl, "listOptions", tl_opts as *const c_void);
    add_method(tl, "startingItemNumber", tl_start as *const c_void);
    add_method(tl, "setStartingItemNumber:", tl_set_start as *const c_void);
    add_method(tl, "markerForItemNumber:", tl_marker_for_num as *const c_void);

    let _tii = define_class::<u8>("NSTextInsertionIndicator", ns_view);
}

pub fn register_symbols(syms: &mut HashMap<&'static str, usize>) {
    for name in [
        "NSAccessibilityElement",
        "NSAccessibilityCustomAction",
        "AXCustomContent",
        "NSHapticFeedbackManager",
        "NSMenuItemBadge",
        "NSDataAsset",
        "NSHelpManager",
        "NSPathControl",
        "NSTokenField",
        "NSSliderAccessory",
        "NSFilePromiseProvider",
        "NSTextRange",
        "NSTextContentStorage",
        "NSTextLayoutManager",
        "NSTextLineFragment",
        "NSTextList",
        "NSTextInsertionIndicator",
    ] {
        let cls = get_class(name);
        if !cls.is_null() {
            let meta = object_getClass(cls as *const c_void);
            syms.insert(Box::leak(format!("_OBJC_CLASS_$_{name}").into_boxed_str()), cls as usize);
            syms.insert(Box::leak(format!("_OBJC_METACLASS_$_{name}").into_boxed_str()), meta as usize);
        }
    }
    for (name, addr) in [
        ("__NSInitializeKillRing", ns_initialize_kill_ring as *const () as usize),
        ("__NSAppendToKillRing", ns_append_to_kill_ring as *const () as usize),
        ("__NSNewKillRingSequence", ns_new_kill_ring_sequence as *const () as usize),
        ("__NSSetKillRingToYankedState", ns_set_kill_ring_to_yanked_state as *const () as usize),
        ("__NSYankFromKillRing", ns_yank_from_kill_ring as *const () as usize),
        ("_NSSetFocusRingStyle", ns_set_focus_ring_style as *const () as usize),
        ("_NSPerformService", ns_perform_service as *const () as usize),
        ("_NSUpdateDynamicServices", ns_update_dynamic_services as *const () as usize),
        ("_NSShowAnimationEffect", ns_show_animation_effect as *const () as usize),
        ("_AXAnimatedImagesEnabled", ax_animated_images_enabled as *const () as usize),
        ("__AXUIElementGetWindow", ax_ui_element_get_window as *const () as usize),
    ] {
        syms.insert(name, addr);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kill_ring_and_text_list_behave_accurately() {
        crate::init_appkit_classes();
        ns_initialize_kill_ring();
        ns_new_kill_ring_sequence();
        ns_append_to_kill_ring(nsstring_from_str("hello "));
        ns_append_to_kill_ring(nsstring_from_str("world"));
        assert_eq!(nsstring_to_string(ns_yank_from_kill_ring()).as_deref(), Some("hello world"));

        let tl = send(
            objc_alloc_init(get_class("NSTextList")),
            "initWithMarkerFormat:options:",
            &[nsstring_from_str("{decimal}") as usize, 0],
        );
        let m3 = send(tl, "markerForItemNumber:", &[3]);
        assert_eq!(nsstring_to_string(m3).as_deref(), Some("3."));
    }
}
