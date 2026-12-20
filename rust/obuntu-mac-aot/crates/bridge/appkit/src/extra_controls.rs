//! Additional AppKit view & control ObjC classes (`NSTableView`, `NSOutlineView`,
//! `NSCollectionView`, `NSVisualEffectView`, `NSSplitView`, `NSTabView`, `NSProgressIndicator`,
//! `NSSlider`, `NSPopUpButton`, `NSComboBox`, `NSSegmentedControl`, `NSTextView`).

use crate::extra_classes::{add_class_method, add_method, reg_class};
use crate::state::extract_string;
use obuntu_abi_foundation::strings::nsstring_from_str;
use obuntu_abi_objc::runtime::{class_createInstance, ObjcClass};
use std::collections::HashMap;
use std::ffi::{c_char, c_void};
use std::sync::{Mutex, OnceLock};

#[derive(Default)]
struct ControlExtraState {
    delegate: HashMap<usize, usize>,
    data_source: HashMap<usize, usize>,
    selected_index: HashMap<usize, isize>,
    double_val: HashMap<usize, f64>,
    min_max: HashMap<usize, (f64, f64)>,
    items: HashMap<usize, Vec<String>>,
    text_view_str: HashMap<usize, String>,
    segment_count: HashMap<usize, isize>,
    bool_flag: HashMap<usize, bool>,
    int_prop: HashMap<usize, isize>,
    image_view_image: HashMap<usize, usize>,
    image_view_scaling: HashMap<usize, isize>,
    image_view_alignment: HashMap<usize, isize>,
}

static CTRL_STATE: OnceLock<Mutex<ControlExtraState>> = OnceLock::new();
fn ctrl_state() -> &'static Mutex<ControlExtraState> {
    CTRL_STATE.get_or_init(|| Mutex::new(ControlExtraState::default()))
}

extern "C" fn ctrl_noop(_: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    std::ptr::null_mut()
}
extern "C" fn set_delegate(obj: *mut c_void, _: *const c_char, d: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    ctrl_state().lock().unwrap().delegate.insert(obj as usize, d);
    std::ptr::null_mut()
}
extern "C" fn get_delegate(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    ctrl_state().lock().unwrap().delegate.get(&(obj as usize)).copied().unwrap_or(0) as *mut c_void
}
extern "C" fn set_data_source(obj: *mut c_void, _: *const c_char, d: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    ctrl_state().lock().unwrap().data_source.insert(obj as usize, d);
    std::ptr::null_mut()
}
extern "C" fn get_data_source(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    ctrl_state().lock().unwrap().data_source.get(&(obj as usize)).copied().unwrap_or(0) as *mut c_void
}
extern "C" fn set_selected(obj: *mut c_void, _: *const c_char, idx: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    ctrl_state().lock().unwrap().selected_index.insert(obj as usize, idx as isize);
    std::ptr::null_mut()
}
extern "C" fn get_selected(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    ctrl_state().lock().unwrap().selected_index.get(&(obj as usize)).copied().unwrap_or(-1) as usize as *mut c_void
}
extern "C" fn set_double_val(obj: *mut c_void, _: *const c_char, bits: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let fp0 = obuntu_abi_objc::dispatch::msg_fp_args()[0];
    let v = if fp0 != 0.0 { fp0 } else { f64::from_bits(bits as u64) };
    ctrl_state().lock().unwrap().double_val.insert(obj as usize, v);
    std::ptr::null_mut()
}
extern "C" fn get_double_val(obj: *mut c_void, _: *const c_char) -> f64 {
    ctrl_state().lock().unwrap().double_val.get(&(obj as usize)).copied().unwrap_or(0.0)
}
extern "C" fn set_min_val(obj: *mut c_void, _: *const c_char, bits: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let fp0 = obuntu_abi_objc::dispatch::msg_fp_args()[0];
    let v = if fp0 != 0.0 { fp0 } else { f64::from_bits(bits as u64) };
    ctrl_state().lock().unwrap().min_max.entry(obj as usize).or_insert((0.0, 100.0)).0 = v;
    std::ptr::null_mut()
}
extern "C" fn get_min_val(obj: *mut c_void, _: *const c_char) -> f64 {
    ctrl_state().lock().unwrap().min_max.get(&(obj as usize)).map(|v| v.0).unwrap_or(0.0)
}
extern "C" fn set_max_val(obj: *mut c_void, _: *const c_char, bits: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let fp0 = obuntu_abi_objc::dispatch::msg_fp_args()[0];
    let v = if fp0 != 0.0 { fp0 } else { f64::from_bits(bits as u64) };
    ctrl_state().lock().unwrap().min_max.entry(obj as usize).or_insert((0.0, 100.0)).1 = v;
    std::ptr::null_mut()
}
extern "C" fn get_max_val(obj: *mut c_void, _: *const c_char) -> f64 {
    ctrl_state().lock().unwrap().min_max.get(&(obj as usize)).map(|v| v.1).unwrap_or(100.0)
}
extern "C" fn add_item_title(obj: *mut c_void, _: *const c_char, t: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let mut st = ctrl_state().lock().unwrap();
    let list = st.items.entry(obj as usize).or_default();
    list.push(extract_string(t as *const c_void));
    if !st.selected_index.contains_key(&(obj as usize)) {
        st.selected_index.insert(obj as usize, 0);
    }
    std::ptr::null_mut()
}
extern "C" fn remove_all_items(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let mut st = ctrl_state().lock().unwrap();
    st.items.remove(&(obj as usize));
    st.selected_index.insert(obj as usize, -1);
    std::ptr::null_mut()
}
extern "C" fn num_items(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    ctrl_state().lock().unwrap().items.get(&(obj as usize)).map(|v| v.len()).unwrap_or(0) as *mut c_void
}
extern "C" fn title_of_selected(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let st = ctrl_state().lock().unwrap();
    let idx = st.selected_index.get(&(obj as usize)).copied().unwrap_or(-1);
    if idx >= 0 {
        if let Some(s) = st.items.get(&(obj as usize)).and_then(|v| v.get(idx as usize)) {
            return nsstring_from_str(s);
        }
    }
    std::ptr::null_mut()
}
extern "C" fn set_seg_count(obj: *mut c_void, _: *const c_char, c: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    ctrl_state().lock().unwrap().segment_count.insert(obj as usize, c as isize);
    std::ptr::null_mut()
}
extern "C" fn get_seg_count(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    ctrl_state().lock().unwrap().segment_count.get(&(obj as usize)).copied().unwrap_or(0) as usize as *mut c_void
}
extern "C" fn textview_set_str(obj: *mut c_void, _: *const c_char, s: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    ctrl_state().lock().unwrap().text_view_str.insert(obj as usize, extract_string(s as *const c_void));
    std::ptr::null_mut()
}
extern "C" fn textview_str(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let s = ctrl_state().lock().unwrap().text_view_str.get(&(obj as usize)).cloned().unwrap_or_default();
    nsstring_from_str(&s)
}
extern "C" fn set_bool_flag(obj: *mut c_void, _: *const c_char, f: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    ctrl_state().lock().unwrap().bool_flag.insert(obj as usize, f != 0);
    std::ptr::null_mut()
}
extern "C" fn get_bool_flag(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    ctrl_state().lock().unwrap().bool_flag.get(&(obj as usize)).copied().unwrap_or(false) as usize as *mut c_void
}
extern "C" fn set_int_prop(obj: *mut c_void, _: *const c_char, v: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    ctrl_state().lock().unwrap().int_prop.insert(obj as usize, v as isize);
    std::ptr::null_mut()
}
extern "C" fn get_int_prop(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    ctrl_state().lock().unwrap().int_prop.get(&(obj as usize)).copied().unwrap_or(0) as usize as *mut c_void
}
extern "C" fn imageview_with_image(cls: *mut c_void, _: *const c_char, img: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let inst = class_createInstance(cls as *const ObjcClass, 0);
    ctrl_state().lock().unwrap().image_view_image.insert(inst as usize, img);
    inst
}
extern "C" fn imageview_get_image(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    ctrl_state().lock().unwrap().image_view_image.get(&(obj as usize)).copied().unwrap_or(0) as *mut c_void
}
extern "C" fn imageview_set_image(obj: *mut c_void, _: *const c_char, img: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    ctrl_state().lock().unwrap().image_view_image.insert(obj as usize, img);
    std::ptr::null_mut()
}
extern "C" fn imageview_get_scaling(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    ctrl_state().lock().unwrap().image_view_scaling.get(&(obj as usize)).copied().unwrap_or(0) as usize as *mut c_void
}
extern "C" fn imageview_set_scaling(obj: *mut c_void, _: *const c_char, s: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    ctrl_state().lock().unwrap().image_view_scaling.insert(obj as usize, s as isize);
    std::ptr::null_mut()
}
extern "C" fn imageview_get_alignment(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    ctrl_state().lock().unwrap().image_view_alignment.get(&(obj as usize)).copied().unwrap_or(0) as usize as *mut c_void
}
extern "C" fn imageview_set_alignment(obj: *mut c_void, _: *const c_char, a: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    ctrl_state().lock().unwrap().image_view_alignment.insert(obj as usize, a as isize);
    std::ptr::null_mut()
}

/// Register the 12 additional AppKit view/control classes and return `(name, class_ptr)` pairs.
pub fn register_extra_control_classes(
    ns_view: *const ObjcClass,
    ns_control: *const ObjcClass,
    ns_button: *const ObjcClass,
    ns_text_field: *const ObjcClass,
) -> Vec<(&'static str, *const ObjcClass)> {
    let table_view = reg_class("NSTableView", ns_control);
    add_method(table_view, "setDelegate:", set_delegate as *const c_void);
    add_method(table_view, "delegate", get_delegate as *const c_void);
    add_method(table_view, "setDataSource:", set_data_source as *const c_void);
    add_method(table_view, "dataSource", get_data_source as *const c_void);
    add_method(table_view, "reloadData", ctrl_noop as *const c_void);
    add_method(table_view, "selectedRow", get_selected as *const c_void);
    add_method(table_view, "numberOfRows", num_items as *const c_void);

    let outline_view = reg_class("NSOutlineView", table_view);
    add_method(outline_view, "expandItem:", ctrl_noop as *const c_void);
    add_method(outline_view, "collapseItem:", ctrl_noop as *const c_void);
    add_method(outline_view, "reloadItem:", ctrl_noop as *const c_void);

    let collection_view = reg_class("NSCollectionView", ns_view);
    add_method(collection_view, "setDelegate:", set_delegate as *const c_void);
    add_method(collection_view, "delegate", get_delegate as *const c_void);
    add_method(collection_view, "setDataSource:", set_data_source as *const c_void);
    add_method(collection_view, "dataSource", get_data_source as *const c_void);
    add_method(collection_view, "reloadData", ctrl_noop as *const c_void);

    let visual_effect = reg_class("NSVisualEffectView", ns_view);
    add_method(visual_effect, "setMaterial:", set_int_prop as *const c_void);
    add_method(visual_effect, "material", get_int_prop as *const c_void);
    add_method(visual_effect, "setBlendingMode:", ctrl_noop as *const c_void);
    add_method(visual_effect, "setState:", ctrl_noop as *const c_void);

    let split_view = reg_class("NSSplitView", ns_view);
    add_method(split_view, "setVertical:", set_bool_flag as *const c_void);
    add_method(split_view, "isVertical", get_bool_flag as *const c_void);
    add_method(split_view, "setDelegate:", set_delegate as *const c_void);
    add_method(split_view, "delegate", get_delegate as *const c_void);
    add_method(split_view, "adjustSubviews", ctrl_noop as *const c_void);

    let tab_view = reg_class("NSTabView", ns_view);
    add_method(tab_view, "selectTabViewItemAtIndex:", set_selected as *const c_void);
    add_method(tab_view, "numberOfTabViewItems", num_items as *const c_void);
    add_method(tab_view, "setDelegate:", set_delegate as *const c_void);
    add_method(tab_view, "delegate", get_delegate as *const c_void);

    let progress = reg_class("NSProgressIndicator", ns_view);
    add_method(progress, "setMinValue:", set_min_val as *const c_void);
    add_method(progress, "minValue", get_min_val as *const c_void);
    add_method(progress, "setMaxValue:", set_max_val as *const c_void);
    add_method(progress, "maxValue", get_max_val as *const c_void);
    add_method(progress, "setDoubleValue:", set_double_val as *const c_void);
    add_method(progress, "doubleValue", get_double_val as *const c_void);
    add_method(progress, "setIndeterminate:", set_bool_flag as *const c_void);
    add_method(progress, "isIndeterminate", get_bool_flag as *const c_void);
    add_method(progress, "startAnimation:", ctrl_noop as *const c_void);
    add_method(progress, "stopAnimation:", ctrl_noop as *const c_void);

    let slider = reg_class("NSSlider", ns_control);
    add_method(slider, "setMinValue:", set_min_val as *const c_void);
    add_method(slider, "minValue", get_min_val as *const c_void);
    add_method(slider, "setMaxValue:", set_max_val as *const c_void);
    add_method(slider, "maxValue", get_max_val as *const c_void);
    add_method(slider, "setDoubleValue:", set_double_val as *const c_void);
    add_method(slider, "doubleValue", get_double_val as *const c_void);

    let popup = reg_class("NSPopUpButton", ns_button);
    add_method(popup, "addItemWithTitle:", add_item_title as *const c_void);
    add_method(popup, "removeAllItems", remove_all_items as *const c_void);
    add_method(popup, "selectItemAtIndex:", set_selected as *const c_void);
    add_method(popup, "indexOfSelectedItem", get_selected as *const c_void);
    add_method(popup, "titleOfSelectedItem", title_of_selected as *const c_void);
    add_method(popup, "numberOfItems", num_items as *const c_void);

    let combo = reg_class("NSComboBox", ns_text_field);
    add_method(combo, "addItemWithObjectValue:", add_item_title as *const c_void);
    add_method(combo, "removeAllItems", remove_all_items as *const c_void);
    add_method(combo, "selectItemAtIndex:", set_selected as *const c_void);
    add_method(combo, "indexOfSelectedItem", get_selected as *const c_void);
    add_method(combo, "numberOfItems", num_items as *const c_void);

    let segmented = reg_class("NSSegmentedControl", ns_control);
    add_method(segmented, "setSegmentCount:", set_seg_count as *const c_void);
    add_method(segmented, "segmentCount", get_seg_count as *const c_void);
    add_method(segmented, "setSelectedSegment:", set_selected as *const c_void);
    add_method(segmented, "selectedSegment", get_selected as *const c_void);
    add_method(segmented, "setLabel:forSegment:", ctrl_noop as *const c_void);

    let text_view = reg_class("NSTextView", ns_view);
    add_method(text_view, "setString:", textview_set_str as *const c_void);
    add_method(text_view, "string", textview_str as *const c_void);
    add_method(text_view, "setEditable:", set_bool_flag as *const c_void);
    add_method(text_view, "isEditable", get_bool_flag as *const c_void);

    let image_view = reg_class("NSImageView", ns_view);
    add_class_method(image_view, "imageViewWithImage:", imageview_with_image as *const c_void);
    add_method(image_view, "image", imageview_get_image as *const c_void);
    add_method(image_view, "setImage:", imageview_set_image as *const c_void);
    add_method(image_view, "imageScaling", imageview_get_scaling as *const c_void);
    add_method(image_view, "setImageScaling:", imageview_set_scaling as *const c_void);
    add_method(image_view, "imageAlignment", imageview_get_alignment as *const c_void);
    add_method(image_view, "setImageAlignment:", imageview_set_alignment as *const c_void);

    vec![
        ("NSTableView", table_view),
        ("NSOutlineView", outline_view),
        ("NSCollectionView", collection_view),
        ("NSVisualEffectView", visual_effect),
        ("NSSplitView", split_view),
        ("NSTabView", tab_view),
        ("NSProgressIndicator", progress),
        ("NSSlider", slider),
        ("NSPopUpButton", popup),
        ("NSComboBox", combo),
        ("NSSegmentedControl", segmented),
        ("NSTextView", text_view),
        ("NSImageView", image_view),
    ]
}
