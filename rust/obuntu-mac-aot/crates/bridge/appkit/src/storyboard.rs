//! AppKit `NSStoryboard`, `.storyboardc` bundle loading, general-purpose scene `NIBArchive`
//! instantiation (`NSWindowTemplate`, `NSWindowController`, `NSViewController`, views, outlets,
//! runtime attributes, `NSCoder` / `creator` blocks), and supporting controller/toolbar classes.

use crate::extra_classes::{
    add_class_method, add_method, reg_class, vc_configure_from_nib, wc_configure_from_nib,
    wc_mark_window_loaded,
};
use crate::nib::{
    parse_nib_archive, resolve_nib_file_path, NibArchive, NibVal,
};
use crate::state::{extract_string, store, MenuItemState, MenuState, ViewKind, ViewState};
use obuntu_abi_foundation::collections::nsarray_from_vec;
use obuntu_abi_foundation::init_foundation_classes;
use obuntu_abi_foundation::strings::nsstring_from_str;
use obuntu_abi_objc::runtime::{
    class_createInstance, class_getMethodImplementation, class_getName, class_getSuperclass,
    class_respondsToSelector, objc_getClass, objc_msgSend, object_getClass, pin_objc_immortal,
    ObjcClass,
};
use obuntu_abi_objc::selector::intern_sel;
use obuntu_bridge_cg::CGRect;
use std::collections::{HashMap, HashSet};
use std::ffi::{c_char, c_void, CStr, CString};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

// --- NSCoder / _ObuntuNibCoder ---

#[derive(Clone)]
enum CoderValue {
    Obj(usize),
    Str(String),
    Int(i64),
    Bool(bool),
    Float(f64),
}

static CODERS: OnceLock<Mutex<HashMap<usize, HashMap<String, CoderValue>>>> = OnceLock::new();
fn coders() -> &'static Mutex<HashMap<usize, HashMap<String, CoderValue>>> {
    CODERS.get_or_init(|| Mutex::new(HashMap::new()))
}

fn create_nib_coder(
    archive: &NibArchive<'_>,
    obj_idx: usize,
    obj_map: &HashMap<usize, *mut c_void>,
) -> *mut c_void {
    let cls = objc_getClass(b"_ObuntuNibCoder\0".as_ptr() as *const c_char);
    if cls.is_null() {
        return std::ptr::null_mut();
    }
    let inst = class_createInstance(cls, 0);
    let mut kv: HashMap<String, CoderValue> = HashMap::new();
    if let Some(obj) = archive.objects.get(obj_idx) {
        for (k, v) in &obj.fields {
            let cv = match v {
                NibVal::Int(n) => CoderValue::Int(*n),
                NibVal::Bool(b) => CoderValue::Bool(*b),
                NibVal::Float(f) => CoderValue::Float(*f),
                NibVal::Data(b) => CoderValue::Str(String::from_utf8_lossy(b).into_owned()),
                NibVal::Nil => continue,
                NibVal::Obj(target_idx) => {
                    if let Some(&ptr) = obj_map.get(target_idx) {
                        CoderValue::Obj(ptr as usize)
                    } else if let Some(s) = archive.resolve_string(*target_idx) {
                        CoderValue::Str(s)
                    } else {
                        continue;
                    }
                }
            };
            kv.insert((*k).to_owned(), cv);
        }
    }
    coders().lock().unwrap().insert(inst as usize, kv);
    inst
}

extern "C" fn coder_allows_keyed_coding(_: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    1usize as *mut c_void
}

extern "C" fn coder_contains_key(obj: *mut c_void, _: *const c_char, key: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let k = extract_string(key as *const c_void);
    let found = coders().lock().unwrap().get(&(obj as usize)).is_some_and(|m| m.contains_key(&k));
    usize::from(found) as *mut c_void
}

fn coder_lookup_obj(obj: *mut c_void, key: usize) -> *mut c_void {
    let k = extract_string(key as *const c_void);
    let val = coders().lock().unwrap().get(&(obj as usize)).and_then(|m| m.get(&k).cloned());
    match val {
        Some(CoderValue::Obj(ptr)) => ptr as *mut c_void,
        Some(CoderValue::Str(s)) => {
            init_foundation_classes();
            nsstring_from_str(&s)
        }
        _ => std::ptr::null_mut(),
    }
}

extern "C" fn coder_decode_obj(obj: *mut c_void, _: *const c_char, key: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    coder_lookup_obj(obj, key)
}

extern "C" fn coder_decode_obj_of_class(obj: *mut c_void, _: *const c_char, _cls: usize, key: usize, _: usize, _: usize) -> *mut c_void {
    coder_lookup_obj(obj, key)
}

extern "C" fn coder_decode_bool(obj: *mut c_void, _: *const c_char, key: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let k = extract_string(key as *const c_void);
    let b = match coders().lock().unwrap().get(&(obj as usize)).and_then(|m| m.get(&k)) {
        Some(CoderValue::Bool(v)) => *v,
        Some(CoderValue::Int(n)) => *n != 0,
        _ => false,
    };
    usize::from(b) as *mut c_void
}

extern "C" fn coder_decode_int(obj: *mut c_void, _: *const c_char, key: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let k = extract_string(key as *const c_void);
    let n = match coders().lock().unwrap().get(&(obj as usize)).and_then(|m| m.get(&k)) {
        Some(CoderValue::Int(v)) => *v as isize,
        Some(CoderValue::Bool(b)) => isize::from(*b),
        Some(CoderValue::Float(f)) => *f as isize,
        _ => 0,
    };
    n as usize as *mut c_void
}

extern "C" fn coder_decode_double(obj: *mut c_void, _: *const c_char, key: usize) -> f64 {
    let k = extract_string(key as *const c_void);
    match coders().lock().unwrap().get(&(obj as usize)).and_then(|m| m.get(&k)) {
        Some(CoderValue::Float(f)) => *f,
        Some(CoderValue::Int(v)) => *v as f64,
        _ => 0.0,
    }
}

extern "C" fn coder_decode_float(obj: *mut c_void, _: *const c_char, key: usize) -> f32 {
    let k = extract_string(key as *const c_void);
    match coders().lock().unwrap().get(&(obj as usize)).and_then(|m| m.get(&k)) {
        Some(CoderValue::Float(f)) => *f as f32,
        Some(CoderValue::Int(v)) => *v as f32,
        _ => 0.0,
    }
}

// --- Geometry & Class Helpers ---

fn parse_ns_rect(s: &str) -> Option<CGRect> {
    let cleaned = s.replace(['{', '}'], " ");
    let nums: Vec<f64> = cleaned
        .split(',')
        .filter_map(|part| part.trim().parse::<f64>().ok())
        .collect();
    if nums.len() >= 4 {
        Some(CGRect::new(nums[0], nums[1], nums[2], nums[3]))
    } else if nums.len() == 2 {
        Some(CGRect::new(0.0, 0.0, nums[0], nums[1]))
    } else {
        None
    }
}

fn class_inherits_from(cls: *const ObjcClass, ancestor_name: &str) -> bool {
    let mut cur = cls;
    for _ in 0..32 {
        if cur.is_null() {
            return false;
        }
        let n = class_getName(cur);
        if !n.is_null() {
            let s = unsafe { CStr::from_ptr(n).to_string_lossy() };
            if s == ancestor_name {
                return true;
            }
        }
        cur = class_getSuperclass(cur);
    }
    false
}

fn is_known_view_class_name(name: &str) -> bool {
    matches!(
        name,
        "NSView"
            | "NSControl"
            | "NSButton"
            | "NSTextField"
            | "NSBox"
            | "NSScrollView"
            | "NSSplitView"
            | "NSImageView"
            | "NSTableView"
            | "NSOutlineView"
            | "NSCollectionView"
            | "NSVisualEffectView"
            | "NSTabView"
            | "NSProgressIndicator"
            | "NSSlider"
            | "NSPopUpButton"
            | "NSComboBox"
            | "NSSegmentedControl"
            | "NSTextView"
            | "NSSearchField"
            | "NSStackView"
            | "NSClipView"
            | "NSOpenGLView"
            | "WKWebView"
    )
}

fn is_window_controller_orig_name(name: &str) -> bool {
    matches!(name, "IBNSWindowController" | "NSWindowController")
}

fn is_view_controller_orig_name(name: &str) -> bool {
    matches!(
        name,
        "NSViewController" | "NSSplitViewController" | "NSTabViewController"
    )
}

fn view_kind_from_name(name: &str) -> ViewKind {
    match name {
        "NSButton" | "NSPopUpButton" => ViewKind::Button,
        "NSTextField" | "NSSearchField" => ViewKind::TextField,
        "NSBox" => ViewKind::Box,
        "NSScrollView" => ViewKind::ScrollView,
        _ => ViewKind::Plain,
    }
}

#[repr(C)]
struct CreatorBlock {
    _isa: *const c_void,
    _flags: i32,
    _reserved: i32,
    invoke: *const c_void,
}

fn invoke_creator_block(creator_block: *mut c_void, coder: *mut c_void) -> *mut c_void {
    if (creator_block as usize) < 0x1000 {
        return std::ptr::null_mut();
    }
    let invoke = unsafe { (*(creator_block as *const CreatorBlock)).invoke };
    if (invoke as usize) < 0x1000 {
        return std::ptr::null_mut();
    }
    let f: extern "C" fn(*mut c_void, *mut c_void) -> *mut c_void = unsafe { std::mem::transmute(invoke) };
    f(creator_block, coder)
}

fn instantiate_objc_with_coder(cls: *const ObjcClass, coder: *mut c_void) -> *mut c_void {
    if cls.is_null() {
        return std::ptr::null_mut();
    }
    let alloc = objc_msgSend(cls as *mut c_void, intern_sel("alloc"), 0, 0, 0, 0);
    let raw = if alloc.is_null() {
        class_createInstance(cls, 0)
    } else {
        alloc
    };
    if raw.is_null() {
        return std::ptr::null_mut();
    }
    if !coder.is_null() && class_respondsToSelector(cls, intern_sel("initWithCoder:")) {
        let inited = objc_msgSend(raw, intern_sel("initWithCoder:"), coder as usize, 0, 0, 0);
        if !inited.is_null() {
            return inited;
        }
    }
    let alloc2 = objc_msgSend(cls as *mut c_void, intern_sel("alloc"), 0, 0, 0, 0);
    let raw2 = if alloc2.is_null() {
        class_createInstance(cls, 0)
    } else {
        alloc2
    };
    if !raw2.is_null() && class_respondsToSelector(cls, intern_sel("init")) {
        let inited = objc_msgSend(raw2, intern_sel("init"), 0, 0, 0, 0);
        if !inited.is_null() {
            return inited;
        }
    }
    class_createInstance(cls, 0)
}

fn call_outlet_setter(src_ptr: *mut c_void, label: &str, dst_ptr: *mut c_void) {
    if src_ptr.is_null() || label.is_empty() {
        return;
    }
    let mut chars = label.chars();
    let Some(first) = chars.next() else { return };
    let setter = format!("set{}{}:", first.to_uppercase(), chars.as_str());
    let sel = intern_sel(&setter);
    let cls = object_getClass(src_ptr as *const c_void);
    if !cls.is_null() && class_respondsToSelector(cls, sel) {
        objc_msgSend(src_ptr, sel, dst_ptr as usize, 0, 0, 0);
    }
}

// --- General-Purpose Scene NIB Instantiation ---

#[derive(Debug, Default)]
pub struct SceneNibLoadResult {
    pub scene_controller: *mut c_void,
    pub first_window: *mut c_void,
    pub first_view: *mut c_void,
    pub main_menu: *mut c_void,
    pub top_level_objects: Vec<*mut c_void>,
}

/// Returns true if the parsed archive represents a window/view/controller scene rather than a menu-only nib.
pub fn is_scene_nib_archive(archive: &NibArchive<'_>) -> bool {
    archive.objects.iter().any(|o| {
        matches!(
            o.class_name,
            "NSWindowTemplate"
                | "NSViewController"
                | "NSWindowController"
                | "NSSplitViewController"
                | "NSTabViewController"
                | "NSView"
                | "NSButton"
                | "NSTextField"
        ) || (o.class_name == "NSClassSwapper"
            && o.fields.iter().any(|(k, _)| {
                matches!(
                    *k,
                    "IBWindowTemplate" | "NSNibName" | "NSFrame" | "NSFrameSize" | "explicitStoryboardIdentifier"
                )
            }))
    })
}

/// Instantiate a storyboard scene `.nib` (or standalone window/view `.nib`) with real guest ObjC
/// subclasses, windows, views, controllers, menus, outlets, runtime attributes, and lifecycle hooks.
pub fn instantiate_scene_nib_archive(
    archive: &NibArchive<'_>,
    owner: *mut c_void,
    storyboard: *mut c_void,
    nib_dir: Option<&Path>,
    creator_block: *mut c_void,
) -> SceneNibLoadResult {
    crate::init_appkit_classes();
    let mut res = SceneNibLoadResult::default();

    // Locate NSIBObjectData.NSRoot (File's Owner placeholder index)
    let ns_root_idx = archive
        .objects
        .iter()
        .enumerate()
        .find(|(_, o)| o.class_name == "NSIBObjectData")
        .and_then(|(idx, _)| archive.resolve_obj_field(idx, "NSRoot"));

    // Locate sceneController destination index from NSNibOutletConnector on NSRoot
    let scene_ctrl_idx = archive.objects.iter().enumerate().find_map(|(idx, o)| {
        if o.class_name != "NSNibOutletConnector" {
            return None;
        }
        let src = archive.resolve_obj_field(idx, "NSSource")?;
        if Some(src) != ns_root_idx {
            return None;
        }
        let label = archive.resolve_string_field(idx, "NSLabel")?;
        if label == "sceneController" {
            archive.resolve_obj_field(idx, "NSDestination")
        } else {
            None
        }
    });

    let mut obj_map: HashMap<usize, *mut c_void> = HashMap::new();
    let mut menu_indices: Vec<usize> = Vec::new();
    let mut menu_item_indices: Vec<usize> = Vec::new();
    let mut view_indices: Vec<usize> = Vec::new();
    let mut window_indices: Vec<usize> = Vec::new();
    let mut wc_indices: Vec<usize> = Vec::new();
    let mut vc_indices: Vec<usize> = Vec::new();
    let mut created_for_awake: Vec<*mut c_void> = Vec::new();

    // Pass 1: Placeholders (NSRoot, NSApplication, NSStoryboardPlaceholder) and NSMenu/NSMenuItem
    for (idx, obj) in archive.objects.iter().enumerate() {
        match obj.class_name {
            "NSCustomObject" => {
                if Some(idx) == ns_root_idx {
                    if !owner.is_null() {
                        obj_map.insert(idx, owner);
                    }
                    continue;
                }
                let cname = archive.resolve_string_field(idx, "NSClassName").unwrap_or_default();
                if cname == "NSApplication" {
                    let app = crate::app::shared_application();
                    if !app.is_null() {
                        obj_map.insert(idx, app);
                    }
                } else if cname == "NSFontManager" {
                    let fm_cls = objc_getClass(b"NSFontManager\0".as_ptr() as *const c_char);
                    if !fm_cls.is_null() {
                        let fm = objc_msgSend(fm_cls as *mut c_void, intern_sel("sharedFontManager"), 0, 0, 0, 0);
                        if !fm.is_null() {
                            obj_map.insert(idx, fm);
                        }
                    }
                }
            }
            "NSNibExternalObjectPlaceholder" => {
                let ident = archive
                    .resolve_string_field(idx, "NSExternalObjectPlaceholderIdentifier")
                    .unwrap_or_default();
                if ident == "NSStoryboardPlaceholder" && !storyboard.is_null() {
                    obj_map.insert(idx, storyboard);
                }
            }
            "NSMenu" => {
                let cls = objc_getClass(b"NSMenu\0".as_ptr() as *const c_char);
                if !cls.is_null() {
                    let ptr = pin_objc_immortal(class_createInstance(cls, 0));
                    let title = archive.resolve_string_field(idx, "NSTitle").unwrap_or_default();
                    let nib_name = archive.resolve_string_field(idx, "NSName").unwrap_or_default();
                    store().lock().unwrap().menus.insert(ptr as usize, MenuState {
                        title,
                        items: Vec::new(),
                        delegate: 0,
                        supermenu: 0,
                    });
                    obj_map.insert(idx, ptr);
                    menu_indices.push(idx);
                    if nib_name == "_NSMainMenu" {
                        res.main_menu = ptr;
                    }
                }
            }
            "NSMenuItem" => {
                let cls = objc_getClass(b"NSMenuItem\0".as_ptr() as *const c_char);
                if !cls.is_null() {
                    let ptr = pin_objc_immortal(class_createInstance(cls, 0));
                    let title = archive.resolve_string_field(idx, "NSTitle").unwrap_or_default();
                    let key_equivalent = archive.resolve_string_field(idx, "NSKeyEquiv").unwrap_or_default();
                    let key_equivalent_modifier_mask = archive
                        .resolve_int_field(idx, "NSKeyEquivModMask")
                        .map(|v| v as usize)
                        .unwrap_or(0);
                    let is_separator = archive.resolve_bool_field(idx, "NSIsSeparator").unwrap_or(false);
                    let disabled = archive.resolve_bool_field(idx, "NSIsDisabled").unwrap_or(false);
                    let hidden = archive.resolve_bool_field(idx, "NSIsHidden").unwrap_or(false);
                    let tag = archive.resolve_int_field(idx, "NSTag").unwrap_or(0) as isize;
                    let state = archive.resolve_int_field(idx, "NSState").unwrap_or(0) as isize;
                    store().lock().unwrap().menu_items.insert(ptr as usize, MenuItemState {
                        title,
                        action_sel: 0,
                        key_equivalent,
                        submenu: 0,
                        target: 0,
                        enabled: !disabled && !is_separator,
                        state,
                        tag,
                        represented_object: 0,
                        key_equivalent_modifier_mask,
                        is_separator,
                        hidden,
                        parent_menu: 0,
                    });
                    obj_map.insert(idx, ptr);
                    menu_item_indices.push(idx);
                }
            }
            _ => {}
        }
    }

    // Pass 2: Views, Controls, Toolbars, SplitViewItems, and custom NSObject NSClassSwappers
    for (idx, obj) in archive.objects.iter().enumerate() {
        if obj_map.contains_key(&idx) {
            continue;
        }
        let (target_cls_name, orig_cls_name, is_swapped) = if obj.class_name == "NSClassSwapper" {
            let orig = archive.resolve_string_field(idx, "NSOriginalClassName").unwrap_or_default();
            let swapped = archive.resolve_string_field(idx, "NSClassName").unwrap_or_else(|| orig.clone());
            // Skip controllers here — handled in Pass 4
            if is_window_controller_orig_name(&orig) || is_view_controller_orig_name(&orig) {
                continue;
            }
            (swapped, orig, true)
        } else if obj.class_name == "NSCustomView" {
            // A view of some class, made with a frame rather than from the file.
            let name = archive.resolve_string_field(idx, "NSClassName").filter(|n| !n.is_empty());
            (name.unwrap_or_else(|| "NSView".to_owned()), "NSView".to_owned(), false)
        } else {
            (obj.class_name.to_owned(), obj.class_name.to_owned(), false)
        };

        let target_cls = CString::new(target_cls_name.as_str())
            .ok()
            .map(|cs| objc_getClass(cs.as_ptr()))
            .filter(|c| !c.is_null());
        let is_view = is_known_view_class_name(&orig_cls_name)
            || target_cls.is_some_and(|c| class_inherits_from(c, "NSView"));

        if is_view {
            let fallback_cls = CString::new(orig_cls_name.as_str())
                .ok()
                .map(|cs| objc_getClass(cs.as_ptr()))
                .filter(|c| !c.is_null())
                .unwrap_or_else(|| objc_getClass(b"NSView\0".as_ptr() as *const c_char));
            let cls = target_cls.unwrap_or(fallback_cls);
            if cls.is_null() {
                continue;
            }
            let frame = archive
                .resolve_string_field(idx, "NSFrame")
                .and_then(|s| parse_ns_rect(&s))
                .or_else(|| archive.resolve_string_field(idx, "NSFrameSize").and_then(|s| parse_ns_rect(&s)))
                .unwrap_or_else(|| CGRect::new(0.0, 0.0, 200.0, 40.0));
            let ptr = if is_swapped && target_cls_name != orig_cls_name && target_cls.is_some() {
                let coder = create_nib_coder(archive, idx, &obj_map);
                crate::cells::decoding(archive, idx, &obj_map, nib_dir, || {
                    let made = instantiate_objc_with_coder(cls, coder);
                    // For one whose own `initWithCoder:` does not ask its superclass.
                    if !made.is_null() {
                        let kind = view_kind_from_name(&orig_cls_name);
                        store().lock().unwrap().views.entry(made as usize).or_insert_with(|| ViewState::new(kind, frame));
                        crate::cells::decode(made);
                    }
                    made
                })
            } else if obj.class_name == "NSCustomView" {
                let new = objc_msgSend(cls as *mut c_void, intern_sel("alloc"), 0, 0, 0, 0);
                let sel = intern_sel("initWithFrame:");
                let init = class_getMethodImplementation(cls, sel) as usize;
                let rect = obuntu_abi_darwin::guest_call::GuestRect { x: frame.origin.x, y: frame.origin.y, w: frame.size.width, h: frame.size.height };
                let made = obuntu_abi_darwin::guest_call::call_c_with_rect(init, &[new as u64, sel as u64], rect) as *mut c_void;
                if !made.is_null() {
                    crate::cells::decoding(archive, idx, &obj_map, nib_dir, || crate::cells::decode(made));
                }
                made
            } else {
                let made = class_createInstance(cls, 0);
                if !made.is_null() {
                    store().lock().unwrap().views.insert(made as usize, ViewState::new(view_kind_from_name(&orig_cls_name), frame));
                    crate::cells::decoding(archive, idx, &obj_map, nib_dir, || crate::cells::decode(made));
                }
                made
            };
            if ptr.is_null() {
                continue;
            }
            let title = archive
                .resolve_string_field(idx, "NSTitle")
                .or_else(|| archive.resolve_string_field(idx, "NSStringValue"))
                .or_else(|| archive.resolve_string_field(idx, "NSContents"))
                .unwrap_or_default();
            let kind = view_kind_from_name(&orig_cls_name);
            {
                let mut st = store().lock().unwrap();
                let vs = st.views.entry(ptr as usize).or_insert_with(|| ViewState::new(kind, frame));
                vs.frame = frame;
                if !title.is_empty() {
                    vs.text = title;
                }
            }
            obj_map.insert(idx, ptr);
            view_indices.push(idx);
            created_for_awake.push(ptr);
            if res.first_view.is_null() {
                res.first_view = ptr;
            }
        } else if matches!(orig_cls_name.as_str(), "NSToolbar" | "NSToolbarItem" | "NSSplitViewItem")
            || (is_swapped && archive.resolve_bool_field(idx, "NSInitializeWithInit") == Some(true))
        {
            if let Some(cls) = target_cls.or_else(|| {
                CString::new(orig_cls_name.as_str())
                    .ok()
                    .map(|cs| objc_getClass(cs.as_ptr()))
                    .filter(|c| !c.is_null())
            }) {
                let ptr = if archive.resolve_bool_field(idx, "NSInitializeWithInit") == Some(true) {
                    let raw = objc_msgSend(cls as *mut c_void, intern_sel("alloc"), 0, 0, 0, 0);
                    if raw.is_null() {
                        class_createInstance(cls, 0)
                    } else {
                        let inited = objc_msgSend(raw, intern_sel("init"), 0, 0, 0, 0);
                        if inited.is_null() { class_createInstance(cls, 0) } else { inited }
                    }
                } else {
                    class_createInstance(cls, 0)
                };
                if !ptr.is_null() {
                    obj_map.insert(idx, ptr);
                    created_for_awake.push(ptr);
                }
            }
        }
    }

    // Pass 3: NSWindowTemplate
    let ns_window_cls = objc_getClass(b"NSWindow\0".as_ptr() as *const c_char);
    for (idx, obj) in archive.objects.iter().enumerate() {
        if obj.class_name != "NSWindowTemplate" {
            continue;
        }
        let win_cls_name = archive
            .resolve_string_field(idx, "NSWindowClass")
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "NSWindow".to_owned());
        let cls = CString::new(win_cls_name.as_str())
            .ok()
            .map(|cs| objc_getClass(cs.as_ptr()))
            .filter(|c| !c.is_null())
            .unwrap_or(ns_window_cls);
        let title = archive.resolve_string_field(idx, "NSWindowTitle").unwrap_or_default();
        let rect = archive
            .resolve_string_field(idx, "NSWindowRect")
            .and_then(|s| parse_ns_rect(&s))
            .unwrap_or_else(|| CGRect::new(0.0, 0.0, 800.0, 600.0));
        let style_mask = archive
            .resolve_int_field(idx, "NSWindowStyleMask")
            .map(|v| v as usize)
            .unwrap_or(0x0f);
        let mut win = crate::window::create_window_for_class(cls, &title, rect, style_mask);
        if win.is_null() {
            continue;
        }
        // If this is a custom NSWindow subclass overriding initWithCoder:, invoke it so Swift ivars initialize
        if cls != ns_window_cls && !ns_window_cls.is_null() {
            let coder_sel = intern_sel("initWithCoder:");
            let sub_imp = class_getMethodImplementation(cls, coder_sel);
            let base_imp = class_getMethodImplementation(ns_window_cls, coder_sel);
            if !sub_imp.is_null() && sub_imp != base_imp {
                let coder = create_nib_coder(archive, idx, &obj_map);
                let inited = objc_msgSend(win, coder_sel, coder as usize, 0, 0, 0);
                if !inited.is_null() {
                    win = inited;
                }
            }
        }
        if let Some(restorable) = archive.resolve_bool_field(idx, "NSWindowIsRestorable") {
            objc_msgSend(win, intern_sel("setRestorable:"), usize::from(restorable), 0, 0, 0);
        }
        if let Some(tabbing) = archive.resolve_int_field(idx, "NSWindowTabbingMode") {
            objc_msgSend(win, intern_sel("setTabbingMode:"), tabbing as usize, 0, 0, 0);
        }
        if let Some(title_vis) = archive.resolve_int_field(idx, "NSWindowTitleVisibility") {
            objc_msgSend(win, intern_sel("setTitleVisibility:"), title_vis as usize, 0, 0, 0);
        }
        if let Some(transp) = archive.resolve_bool_field(idx, "NSTitlebarAppearsTransparent") {
            objc_msgSend(win, intern_sel("setTitlebarAppearsTransparent:"), usize::from(transp), 0, 0, 0);
        }
        if let Some(cb) = archive.resolve_int_field(idx, "NSWindowCollectionBehavior") {
            objc_msgSend(win, intern_sel("setCollectionBehavior:"), cb as usize, 0, 0, 0);
        }
        if let Some(tb_style) = archive.resolve_int_field(idx, "NSWindowToolbarStyle") {
            objc_msgSend(win, intern_sel("setToolbarStyle:"), tb_style as usize, 0, 0, 0);
        }
        if let Some(sep_style) = archive.resolve_int_field(idx, "NSTitlebarSeparatorStyle") {
            objc_msgSend(win, intern_sel("setTitlebarSeparatorStyle:"), sep_style as usize, 0, 0, 0);
        }
        if let Some(view_idx) = archive.resolve_obj_field(idx, "NSWindowView") {
            if let Some(&vptr) = obj_map.get(&view_idx) {
                objc_msgSend(win, intern_sel("setContentView:"), vptr as usize, 0, 0, 0);
            }
        }
        if let Some(tb_idx) = archive.resolve_obj_field(idx, "NSViewClass") {
            if let Some(&tb_ptr) = obj_map.get(&tb_idx) {
                let tb_cls = object_getClass(tb_ptr as *const c_void);
                if !tb_cls.is_null() && class_inherits_from(tb_cls, "NSToolbar") {
                    objc_msgSend(win, intern_sel("setToolbar:"), tb_ptr as usize, 0, 0, 0);
                }
            }
        }
        obj_map.insert(idx, win);
        window_indices.push(idx);
        created_for_awake.push(win);
        if res.first_window.is_null() {
            res.first_window = win;
        }
    }

    // Pass 4: Controllers (NSWindowController, NSViewController, NSSplitViewController, NSTabViewController, NSClassSwapper)
    for (idx, obj) in archive.objects.iter().enumerate() {
        if obj_map.contains_key(&idx) {
            continue;
        }
        let (target_name, orig_name) = if obj.class_name == "NSClassSwapper" {
            let orig = archive.resolve_string_field(idx, "NSOriginalClassName").unwrap_or_default();
            if !is_window_controller_orig_name(&orig) && !is_view_controller_orig_name(&orig) {
                continue;
            }
            let swapped = archive.resolve_string_field(idx, "NSClassName").unwrap_or_else(|| orig.clone());
            (swapped, orig)
        } else if is_window_controller_orig_name(obj.class_name) || is_view_controller_orig_name(obj.class_name) {
            (obj.class_name.to_owned(), obj.class_name.to_owned())
        } else {
            continue;
        };

        let is_wc = is_window_controller_orig_name(&orig_name);
        let fallback_name = if is_wc {
            "NSWindowController"
        } else if orig_name == "NSSplitViewController" {
            "NSSplitViewController"
        } else if orig_name == "NSTabViewController" {
            "NSTabViewController"
        } else {
            "NSViewController"
        };
        let cls = CString::new(target_name.as_str())
            .ok()
            .map(|cs| objc_getClass(cs.as_ptr()))
            .filter(|c| !c.is_null())
            .unwrap_or_else(|| {
                let fb = CString::new(fallback_name).unwrap();
                objc_getClass(fb.as_ptr())
            });
        if cls.is_null() {
            continue;
        }
        let coder = create_nib_coder(archive, idx, &obj_map);
        let ptr = if Some(idx) == scene_ctrl_idx && !creator_block.is_null() {
            let created = invoke_creator_block(creator_block, coder);
            if !created.is_null() {
                created
            } else {
                instantiate_objc_with_coder(cls, coder)
            }
        } else {
            instantiate_objc_with_coder(cls, coder)
        };
        if ptr.is_null() {
            continue;
        }
        obj_map.insert(idx, ptr);
        created_for_awake.push(ptr);
        if is_wc {
            wc_configure_from_nib(ptr as usize, storyboard as usize);
            wc_mark_window_loaded(ptr as usize, false);
            wc_indices.push(idx);
        } else {
            let vc_nib_name = archive.resolve_string_field(idx, "NSNibName");
            vc_configure_from_nib(
                ptr as usize,
                vc_nib_name,
                nib_dir.map(|p| p.to_path_buf()),
                storyboard as usize,
            );
            vc_indices.push(idx);
        }
    }

    // Pass 5: Wire view subviews, menu items/submenus, and NSNibControlConnectors
    for &v_idx in &view_indices {
        let Some(&parent_ptr) = obj_map.get(&v_idx) else { continue };
        if let Some(subs_arr) = archive.resolve_obj_field(v_idx, "NSSubviews") {
            for sub_idx in archive.resolve_array_objs(subs_arr) {
                if let Some(&child_ptr) = obj_map.get(&sub_idx) {
                    crate::views::view_add_subview(parent_ptr, child_ptr);
                }
            }
        }
    }
    crate::cells::join(archive, &obj_map);
    crate::text_view::from_nib(archive, &obj_map);
    let columns = crate::table::from_nib(archive, &obj_map);
    obj_map.extend(columns);
    crate::scrolling::from_nib(archive, &obj_map);
    let constraints = crate::autolayout::from_nib(archive, &obj_map);
    obj_map.extend(constraints);
    {
        let mut st = store().lock().unwrap();
        for &m_idx in &menu_indices {
            let Some(&m_ptr) = obj_map.get(&m_idx) else { continue };
            if let Some(arr_idx) = archive.resolve_obj_field(m_idx, "NSMenuItems") {
                let items: Vec<usize> = archive
                    .resolve_array_objs(arr_idx)
                    .into_iter()
                    .filter_map(|it| obj_map.get(&it).map(|&p| p as usize))
                    .collect();
                for &it in &items {
                    if let Some(mi) = st.menu_items.get_mut(&it) {
                        mi.parent_menu = m_ptr as usize;
                    }
                }
                if let Some(m) = st.menus.get_mut(&(m_ptr as usize)) {
                    m.items = items;
                }
            }
        }
        for &it_idx in &menu_item_indices {
            let Some(&it_ptr) = obj_map.get(&it_idx) else { continue };
            if let Some(sub_idx) = archive.resolve_obj_field(it_idx, "NSSubmenu") {
                if let Some(&sub_ptr) = obj_map.get(&sub_idx) {
                    let parent_menu = if let Some(mi) = st.menu_items.get_mut(&(it_ptr as usize)) {
                        mi.submenu = sub_ptr as usize;
                        mi.parent_menu
                    } else {
                        0
                    };
                    if parent_menu != 0 {
                        if let Some(sm) = st.menus.get_mut(&(sub_ptr as usize)) {
                            sm.supermenu = parent_menu;
                        }
                    }
                }
            }
        }
    }
    // Control connectors (both NSMenuItem and NSControl/NSButton)
    let mut control_conns: Vec<(*mut c_void, usize, usize)> = Vec::new();
    {
        let mut st = store().lock().unwrap();
        for (idx, obj) in archive.objects.iter().enumerate() {
            if obj.class_name != "NSNibControlConnector" {
                continue;
            }
            let Some(src_idx) = archive.resolve_obj_field(idx, "NSSource") else { continue };
            let Some(&src_ptr) = obj_map.get(&src_idx) else { continue };
            let Some(label) = archive.resolve_string_field(idx, "NSLabel") else { continue };
            if label.is_empty() {
                continue;
            }
            let sel = intern_sel(&label) as usize;
            let target_ptr = archive
                .resolve_obj_field(idx, "NSDestination")
                .and_then(|d| obj_map.get(&d).copied())
                .unwrap_or(std::ptr::null_mut()) as usize;
            if let Some(mi) = st.menu_items.get_mut(&(src_ptr as usize)) {
                mi.action_sel = sel;
                mi.target = target_ptr;
            } else {
                control_conns.push((src_ptr, target_ptr, sel));
            }
        }
    }
    for (src_ptr, target_ptr, sel) in control_conns {
        let cls = object_getClass(src_ptr as *const c_void);
        if !cls.is_null() {
            if class_respondsToSelector(cls, intern_sel("setTarget:")) {
                objc_msgSend(src_ptr, intern_sel("setTarget:"), target_ptr, 0, 0, 0);
            }
            if class_respondsToSelector(cls, intern_sel("setAction:")) {
                objc_msgSend(src_ptr, intern_sel("setAction:"), sel, 0, 0, 0);
            }
        }
    }

    // Pass 6: Wire NSNibOutletConnectors & NSIBUserDefinedRuntimeAttributesConnectors
    let mut outlet_calls: Vec<(*mut c_void, String, *mut c_void)> = Vec::new();
    for (idx, obj) in archive.objects.iter().enumerate() {
        if obj.class_name != "NSNibOutletConnector" {
            continue;
        }
        let Some(src_idx) = archive.resolve_obj_field(idx, "NSSource") else { continue };
        let Some(dst_idx) = archive.resolve_obj_field(idx, "NSDestination") else { continue };
        let Some(label) = archive.resolve_string_field(idx, "NSLabel") else { continue };
        let Some(&dst_ptr) = obj_map.get(&dst_idx) else { continue };
        if dst_ptr.is_null() || label.is_empty() {
            continue;
        }
        if Some(src_idx) == ns_root_idx && label == "sceneController" {
            res.scene_controller = dst_ptr;
            continue;
        }
        let Some(&src_ptr) = obj_map.get(&src_idx) else { continue };
        if src_ptr.is_null() {
            continue;
        }
        if label == "delegate" {
            let mut st = store().lock().unwrap();
            if let Some(menu) = st.menus.get_mut(&(src_ptr as usize)) {
                menu.delegate = dst_ptr as usize;
                continue;
            }
        }
        outlet_calls.push((src_ptr, label, dst_ptr));
    }
    for (src_ptr, label, dst_ptr) in outlet_calls {
        call_outlet_setter(src_ptr, &label, dst_ptr);
    }

    // Ensure IBWindowTemplate is wired to its NSWindowController even if no explicit outlet connector existed
    for &wc_idx in &wc_indices {
        let Some(&wc_ptr) = obj_map.get(&wc_idx) else { continue };
        if let Some(wt_idx) = archive.resolve_obj_field(wc_idx, "IBWindowTemplate") {
            if let Some(&win_ptr) = obj_map.get(&wt_idx) {
                let cur_win = objc_msgSend(wc_ptr, intern_sel("window"), 0, 0, 0, 0);
                if cur_win.is_null() {
                    objc_msgSend(wc_ptr, intern_sel("setWindow:"), win_ptr as usize, 0, 0, 0);
                }
            }
        }
    }

    // Wire NSIBUserDefinedRuntimeAttributesConnector (e.g. window.contentViewController = vc!)
    for (idx, obj) in archive.objects.iter().enumerate() {
        if obj.class_name != "NSIBUserDefinedRuntimeAttributesConnector" {
            continue;
        }
        let Some(target_idx) = archive.resolve_obj_field(idx, "NSObject") else { continue };
        let Some(&target_ptr) = obj_map.get(&target_idx) else { continue };
        let Some(kp_arr) = archive.resolve_obj_field(idx, "NSKeyPaths") else { continue };
        let Some(val_arr) = archive.resolve_obj_field(idx, "NSValues") else { continue };
        let kps = archive.resolve_array_objs(kp_arr);
        let vals = archive.resolve_array_objs(val_arr);
        for (kp_idx, val_idx) in kps.into_iter().zip(vals.into_iter()) {
            let Some(kp) = archive.resolve_string(kp_idx) else { continue };
            let val_ptr = if let Some(&p) = obj_map.get(&val_idx) {
                p
            } else if let Some(s) = archive.resolve_string(val_idx) {
                init_foundation_classes();
                nsstring_from_str(&s)
            } else {
                continue;
            };
            call_outlet_setter(target_ptr, &kp, val_ptr);
        }
    }

    // Ensure IBWindowTemplateContentViewController is wired if runtime attribute didn't set it
    for &wc_idx in &wc_indices {
        let Some(&wc_ptr) = obj_map.get(&wc_idx) else { continue };
        if let Some(cvc_idx) = archive.resolve_obj_field(wc_idx, "IBWindowTemplateContentViewController") {
            if let Some(&cvc_ptr) = obj_map.get(&cvc_idx) {
                let cur = objc_msgSend(wc_ptr, intern_sel("contentViewController"), 0, 0, 0, 0);
                if cur.is_null() {
                    objc_msgSend(wc_ptr, intern_sel("setContentViewController:"), cvc_ptr as usize, 0, 0, 0);
                }
            }
        }
    }

    // Pass 7: Lifecycle callbacks (awakeFromNib on objects, windowDidLoad on window controllers)
    let mut awoken: HashSet<usize> = HashSet::new();
    let awake_sel = intern_sel("awakeFromNib");
    for ptr in created_for_awake {
        if ptr.is_null() || ptr == owner || !awoken.insert(ptr as usize) {
            continue;
        }
        let cls = object_getClass(ptr as *const c_void);
        if !cls.is_null() && class_respondsToSelector(cls, awake_sel) {
            objc_msgSend(ptr, awake_sel, 0, 0, 0, 0);
        }
    }
    for &wc_idx in &wc_indices {
        if let Some(&wc_ptr) = obj_map.get(&wc_idx) {
            wc_mark_window_loaded(wc_ptr as usize, true);
            objc_msgSend(wc_ptr, intern_sel("windowDidLoad"), 0, 0, 0, 0);
        }
    }

    // Fallback scene_controller if NSRoot outlet wasn't present
    if res.scene_controller.is_null() {
        if let Some(&first_wc) = wc_indices.first().and_then(|i| obj_map.get(i)) {
            res.scene_controller = first_wc;
        } else if let Some(&first_vc) = vc_indices.first().and_then(|i| obj_map.get(i)) {
            res.scene_controller = first_vc;
        }
    }

    // Collect top-level objects
    if !res.scene_controller.is_null() {
        res.top_level_objects.push(res.scene_controller);
    }
    for &w_idx in &window_indices {
        if let Some(&w) = obj_map.get(&w_idx) {
            if !res.top_level_objects.contains(&w) {
                res.top_level_objects.push(w);
            }
        }
    }
    if !res.first_view.is_null() && !res.top_level_objects.contains(&res.first_view) {
        res.top_level_objects.push(res.first_view);
    }

    res
}

/// Load and instantiate a scene `.nib` file from disk.
pub fn load_scene_nib_from_path(
    path: &Path,
    owner: *mut c_void,
    storyboard: *mut c_void,
    nib_dir: Option<&Path>,
    creator_block: *mut c_void,
) -> Option<SceneNibLoadResult> {
    let file = resolve_nib_file_path(path)?;
    let bytes = std::fs::read(&file).ok()?;
    let archive = parse_nib_archive(&bytes)?;
    Some(instantiate_scene_nib_archive(
        &archive,
        owner,
        storyboard,
        nib_dir.or_else(|| file.parent()),
        creator_block,
    ))
}

// --- NSStoryboard ---

#[derive(Clone)]
struct StoryboardState {
    dir: PathBuf,
    initial_identifier: Option<String>,
    id_to_nib: HashMap<String, String>,
}

static STORYBOARDS: OnceLock<Mutex<HashMap<usize, StoryboardState>>> = OnceLock::new();
fn storyboards() -> &'static Mutex<HashMap<usize, StoryboardState>> {
    STORYBOARDS.get_or_init(|| Mutex::new(HashMap::new()))
}

fn find_storyboardc_dir(bundle: *mut c_void, name: &str) -> Option<PathBuf> {
    if name.is_empty() {
        return None;
    }
    let clean = name
        .strip_suffix(".storyboardc")
        .or_else(|| name.strip_suffix(".storyboard"))
        .unwrap_or(name);

    let effective_bundle = if !bundle.is_null() {
        bundle
    } else {
        init_foundation_classes();
        let bcls = objc_getClass(b"NSBundle\0".as_ptr() as *const c_char);
        if bcls.is_null() {
            return None;
        }
        objc_msgSend(bcls as *mut c_void, intern_sel("mainBundle"), 0, 0, 0, 0)
    };
    if effective_bundle.is_null() {
        return None;
    }

    // 1. Try [bundle pathForResource:clean ofType:@"storyboardc"]
    let ns_name = nsstring_from_str(clean);
    let ns_ext = nsstring_from_str("storyboardc");
    let found = objc_msgSend(
        effective_bundle,
        intern_sel("pathForResource:ofType:"),
        ns_name as usize,
        ns_ext as usize,
        0,
        0,
    );
    if !found.is_null() {
        let p = PathBuf::from(extract_string(found));
        if p.is_dir() {
            return Some(p);
        }
    }

    // 2. Search <resourcePath> / <bundlePath>/Contents/Resources in Base.lproj, en.lproj, English.lproj, root
    let mut res_dirs: Vec<PathBuf> = Vec::new();
    let rp_obj = objc_msgSend(effective_bundle, intern_sel("resourcePath"), 0, 0, 0, 0);
    if !rp_obj.is_null() {
        let rp = extract_string(rp_obj);
        if !rp.is_empty() {
            res_dirs.push(PathBuf::from(rp));
        }
    }
    let bp_obj = objc_msgSend(effective_bundle, intern_sel("bundlePath"), 0, 0, 0, 0);
    if !bp_obj.is_null() {
        let bp = extract_string(bp_obj);
        if !bp.is_empty() {
            let p = PathBuf::from(&bp).join("Contents").join("Resources");
            if !res_dirs.contains(&p) {
                res_dirs.push(p);
            }
        }
    }
    let dir_name = format!("{clean}.storyboardc");
    for res_dir in res_dirs {
        for sub in ["Base.lproj", "en.lproj", "English.lproj", ""] {
            let cand = if sub.is_empty() {
                res_dir.join(&dir_name)
            } else {
                res_dir.join(sub).join(&dir_name)
            };
            if cand.is_dir() {
                return Some(cand);
            }
        }
    }
    None
}

fn parse_storyboard_info_plist(dir: &Path) -> (Option<String>, HashMap<String, String>) {
    let info_path = dir.join("Info.plist");
    if !info_path.is_file() {
        return (None, HashMap::new());
    }
    init_foundation_classes();
    let dict_cls = objc_getClass(b"NSDictionary\0".as_ptr() as *const c_char);
    if dict_cls.is_null() {
        return (None, HashMap::new());
    }
    let ns_path = nsstring_from_str(&info_path.to_string_lossy());
    let dict = objc_msgSend(
        dict_cls as *mut c_void,
        intern_sel("dictionaryWithContentsOfFile:"),
        ns_path as usize,
        0,
        0,
        0,
    );
    if dict.is_null() {
        return (None, HashMap::new());
    }
    let obj_for_key = intern_sel("objectForKey:");
    let init_key = nsstring_from_str("NSStoryboardDesignatedEntryPointIdentifier");
    let init_val = objc_msgSend(dict, obj_for_key, init_key as usize, 0, 0, 0);
    let initial_id = if !init_val.is_null() {
        let s = extract_string(init_val);
        if s.is_empty() { None } else { Some(s) }
    } else {
        None
    };

    let mut id_to_nib = HashMap::new();
    let map_key = nsstring_from_str("NSViewControllerIdentifiersToNibNames");
    let map_dict = objc_msgSend(dict, obj_for_key, map_key as usize, 0, 0, 0);
    if !map_dict.is_null() {
        let all_keys = objc_msgSend(map_dict, intern_sel("allKeys"), 0, 0, 0, 0);
        if !all_keys.is_null() {
            let count = objc_msgSend(all_keys, intern_sel("count"), 0, 0, 0, 0) as usize;
            let obj_at = intern_sel("objectAtIndex:");
            for i in 0..count {
                let k_obj = objc_msgSend(all_keys, obj_at, i, 0, 0, 0);
                let v_obj = objc_msgSend(map_dict, obj_for_key, k_obj as usize, 0, 0, 0);
                let ks = extract_string(k_obj);
                let vs = extract_string(v_obj);
                if !ks.is_empty() && !vs.is_empty() {
                    id_to_nib.insert(ks, vs);
                }
            }
        }
    }
    (initial_id, id_to_nib)
}

/// Create an `NSStoryboard` directly from a `.storyboardc` directory on disk.
pub fn storyboard_from_dir(dir: &Path) -> *mut c_void {
    crate::init_appkit_classes();
    if !dir.is_dir() {
        return std::ptr::null_mut();
    }
    let cls = objc_getClass(b"NSStoryboard\0".as_ptr() as *const c_char);
    if cls.is_null() {
        return std::ptr::null_mut();
    }
    let (initial_identifier, id_to_nib) = parse_storyboard_info_plist(dir);
    let inst = pin_objc_immortal(class_createInstance(cls, 0));
    storyboards().lock().unwrap().insert(inst as usize, StoryboardState {
        dir: dir.to_path_buf(),
        initial_identifier,
        id_to_nib,
    });
    inst
}

fn instantiate_storyboard_scene(sb: *mut c_void, ident: &str, creator_block: *mut c_void) -> *mut c_void {
    let state = storyboards().lock().unwrap().get(&(sb as usize)).cloned();
    let Some(st) = state else {
        return std::ptr::null_mut();
    };
    let nib_name = st
        .id_to_nib
        .get(ident)
        .map(String::as_str)
        .unwrap_or(ident);
    let clean = nib_name.strip_suffix(".nib").unwrap_or(nib_name);
    let nib_path = st.dir.join(format!("{clean}.nib"));
    let Some(loaded) = load_scene_nib_from_path(
        &nib_path,
        std::ptr::null_mut(),
        sb,
        Some(&st.dir),
        creator_block,
    ) else {
        return std::ptr::null_mut();
    };
    loaded.scene_controller
}

extern "C" fn sb_with_name_bundle(
    _cls: *mut c_void,
    _: *const c_char,
    name: usize,
    bundle: usize,
    _: usize,
    _: usize,
) -> *mut c_void {
    let name_str = extract_string(name as *const c_void);
    let Some(dir) = find_storyboardc_dir(bundle as *mut c_void, &name_str) else {
        return std::ptr::null_mut();
    };
    storyboard_from_dir(&dir)
}

extern "C" fn sb_main_storyboard(
    cls: *mut c_void,
    sel: *const c_char,
    _: usize,
    _: usize,
    _: usize,
    _: usize,
) -> *mut c_void {
    init_foundation_classes();
    let bcls = objc_getClass(b"NSBundle\0".as_ptr() as *const c_char);
    if bcls.is_null() {
        return std::ptr::null_mut();
    }
    let main_b = objc_msgSend(bcls as *mut c_void, intern_sel("mainBundle"), 0, 0, 0, 0);
    if main_b.is_null() {
        return std::ptr::null_mut();
    }
    let key = nsstring_from_str("NSMainStoryboardFile");
    let val = objc_msgSend(main_b, intern_sel("objectForInfoDictionaryKey:"), key as usize, 0, 0, 0);
    if val.is_null() {
        return std::ptr::null_mut();
    }
    sb_with_name_bundle(cls, sel, val as usize, main_b as usize, 0, 0)
}

extern "C" fn sb_instantiate_initial(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let ident = storyboards()
        .lock()
        .unwrap()
        .get(&(obj as usize))
        .and_then(|s| s.initial_identifier.clone());
    match ident {
        Some(id) => instantiate_storyboard_scene(obj, &id, std::ptr::null_mut()),
        None => std::ptr::null_mut(),
    }
}

extern "C" fn sb_instantiate_initial_creator(
    obj: *mut c_void,
    _: *const c_char,
    creator: usize,
    _: usize,
    _: usize,
    _: usize,
) -> *mut c_void {
    let ident = storyboards()
        .lock()
        .unwrap()
        .get(&(obj as usize))
        .and_then(|s| s.initial_identifier.clone());
    match ident {
        Some(id) => instantiate_storyboard_scene(obj, &id, creator as *mut c_void),
        None => std::ptr::null_mut(),
    }
}

extern "C" fn sb_instantiate_with_id(
    obj: *mut c_void,
    _: *const c_char,
    ident: usize,
    _: usize,
    _: usize,
    _: usize,
) -> *mut c_void {
    let id = extract_string(ident as *const c_void);
    if id.is_empty() {
        return std::ptr::null_mut();
    }
    instantiate_storyboard_scene(obj, &id, std::ptr::null_mut())
}

extern "C" fn sb_instantiate_with_id_creator(
    obj: *mut c_void,
    _: *const c_char,
    ident: usize,
    creator: usize,
    _: usize,
    _: usize,
) -> *mut c_void {
    let id = extract_string(ident as *const c_void);
    if id.is_empty() {
        return std::ptr::null_mut();
    }
    instantiate_storyboard_scene(obj, &id, creator as *mut c_void)
}

// --- Supporting Storyboard Classes (NSStoryboardSegue, NSSplitViewController, NSSplitViewItem, NSTabViewController, NSToolbar) ---

#[derive(Default)]
struct SupportState {
    split_views: HashMap<usize, usize>,
    split_items: HashMap<usize, Vec<usize>>,
    split_item_vc: HashMap<usize, usize>,
    toolbar_delegate: HashMap<usize, usize>,
    toolbar_visible: HashMap<usize, bool>,
    segue_info: HashMap<usize, (String, usize, usize)>,
}

static SUPPORT: OnceLock<Mutex<SupportState>> = OnceLock::new();
fn support() -> &'static Mutex<SupportState> {
    SUPPORT.get_or_init(|| Mutex::new(SupportState::default()))
}

extern "C" fn svc_split_view(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    support().lock().unwrap().split_views.get(&(obj as usize)).copied().unwrap_or(0) as *mut c_void
}
extern "C" fn svc_set_split_view(obj: *mut c_void, _: *const c_char, sv: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    support().lock().unwrap().split_views.insert(obj as usize, sv);
    std::ptr::null_mut()
}
extern "C" fn svc_split_items(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let items: Vec<*mut c_void> = support()
        .lock()
        .unwrap()
        .split_items
        .get(&(obj as usize))
        .map(|v| v.iter().map(|&x| x as *mut c_void).collect())
        .unwrap_or_default();
    init_foundation_classes();
    nsarray_from_vec(items)
}
extern "C" fn svc_add_split_item(obj: *mut c_void, _: *const c_char, item: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    if item != 0 {
        support().lock().unwrap().split_items.entry(obj as usize).or_default().push(item);
    }
    std::ptr::null_mut()
}

extern "C" fn svi_vc(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    support().lock().unwrap().split_item_vc.get(&(obj as usize)).copied().unwrap_or(0) as *mut c_void
}
extern "C" fn svi_set_vc(obj: *mut c_void, _: *const c_char, vc: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    support().lock().unwrap().split_item_vc.insert(obj as usize, vc);
    std::ptr::null_mut()
}

extern "C" fn tb_init_id(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    obj
}
extern "C" fn tb_delegate(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    support().lock().unwrap().toolbar_delegate.get(&(obj as usize)).copied().unwrap_or(0) as *mut c_void
}
extern "C" fn tb_set_delegate(obj: *mut c_void, _: *const c_char, d: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    support().lock().unwrap().toolbar_delegate.insert(obj as usize, d);
    std::ptr::null_mut()
}
extern "C" fn tb_is_visible(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let v = support().lock().unwrap().toolbar_visible.get(&(obj as usize)).copied().unwrap_or(true);
    usize::from(v) as *mut c_void
}
extern "C" fn tb_set_visible(obj: *mut c_void, _: *const c_char, v: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    support().lock().unwrap().toolbar_visible.insert(obj as usize, v != 0);
    std::ptr::null_mut()
}

extern "C" fn segue_init(
    obj: *mut c_void,
    _: *const c_char,
    ident: usize,
    src: usize,
    dst: usize,
    _: usize,
) -> *mut c_void {
    let id = extract_string(ident as *const c_void);
    support().lock().unwrap().segue_info.insert(obj as usize, (id, src, dst));
    obj
}
extern "C" fn segue_ident(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let id = support().lock().unwrap().segue_info.get(&(obj as usize)).map(|(s, _, _)| s.clone()).unwrap_or_default();
    init_foundation_classes();
    nsstring_from_str(&id)
}
extern "C" fn segue_src(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    support().lock().unwrap().segue_info.get(&(obj as usize)).map(|(_, s, _)| *s).unwrap_or(0) as *mut c_void
}
extern "C" fn segue_dst(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    support().lock().unwrap().segue_info.get(&(obj as usize)).map(|(_, _, d)| *d).unwrap_or(0) as *mut c_void
}
extern "C" fn segue_perform(_: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    std::ptr::null_mut()
}

/// Register `NSCoder` (if absent), `_ObuntuNibCoder`, `NSStoryboard`, `NSStoryboardSegue`,
/// `NSSplitViewController`, `NSSplitViewItem`, `NSTabViewController`, `NSToolbar`, `NSToolbarItem`.
pub fn register_storyboard_classes() {
    let ns_obj = objc_getClass(b"NSObject\0".as_ptr() as *const c_char);

    let ns_coder = {
        let existing = objc_getClass(b"NSCoder\0".as_ptr() as *const c_char);
        if !existing.is_null() {
            existing
        } else {
            let c = reg_class("NSCoder", ns_obj);
            add_method(c, "allowsKeyedCoding", coder_allows_keyed_coding as *const c_void);
            c as *const ObjcClass
        }
    };

    if objc_getClass(b"_ObuntuNibCoder\0".as_ptr() as *const c_char).is_null() {
        let coder = reg_class("_ObuntuNibCoder", ns_coder);
        add_method(coder, "allowsKeyedCoding", coder_allows_keyed_coding as *const c_void);
        add_method(coder, "containsValueForKey:", coder_contains_key as *const c_void);
        add_method(coder, "decodeObjectForKey:", coder_decode_obj as *const c_void);
        add_method(coder, "decodeObjectOfClass:forKey:", coder_decode_obj_of_class as *const c_void);
        add_method(coder, "decodeObjectOfClasses:forKey:", coder_decode_obj_of_class as *const c_void);
        add_method(coder, "decodeBoolForKey:", coder_decode_bool as *const c_void);
        add_method(coder, "decodeIntegerForKey:", coder_decode_int as *const c_void);
        add_method(coder, "decodeIntForKey:", coder_decode_int as *const c_void);
        add_method(coder, "decodeInt32ForKey:", coder_decode_int as *const c_void);
        add_method(coder, "decodeInt64ForKey:", coder_decode_int as *const c_void);
        add_method(coder, "decodeDoubleForKey:", coder_decode_double as *const c_void);
        add_method(coder, "decodeFloatForKey:", coder_decode_float as *const c_void);
    }

    if objc_getClass(b"NSStoryboard\0".as_ptr() as *const c_char).is_null() {
        let sb = reg_class("NSStoryboard", ns_obj);
        add_class_method(sb, "storyboardWithName:bundle:", sb_with_name_bundle as *const c_void);
        add_class_method(sb, "mainStoryboard", sb_main_storyboard as *const c_void);
        add_method(sb, "instantiateInitialController", sb_instantiate_initial as *const c_void);
        add_method(sb, "instantiateInitialControllerWithCreator:", sb_instantiate_initial_creator as *const c_void);
        add_method(sb, "instantiateControllerWithIdentifier:", sb_instantiate_with_id as *const c_void);
        add_method(sb, "instantiateControllerWithIdentifier:creator:", sb_instantiate_with_id_creator as *const c_void);
    }

    if objc_getClass(b"NSStoryboardSegue\0".as_ptr() as *const c_char).is_null() {
        let seg = reg_class("NSStoryboardSegue", ns_obj);
        add_method(seg, "initWithIdentifier:source:destination:", segue_init as *const c_void);
        add_method(seg, "identifier", segue_ident as *const c_void);
        add_method(seg, "sourceController", segue_src as *const c_void);
        add_method(seg, "destinationController", segue_dst as *const c_void);
        add_method(seg, "perform", segue_perform as *const c_void);
    }

    let vc_cls = objc_getClass(b"NSViewController\0".as_ptr() as *const c_char);
    if !vc_cls.is_null() {
        if objc_getClass(b"NSSplitViewController\0".as_ptr() as *const c_char).is_null() {
            let svc = reg_class("NSSplitViewController", vc_cls);
            add_method(svc, "splitView", svc_split_view as *const c_void);
            add_method(svc, "setSplitView:", svc_set_split_view as *const c_void);
            add_method(svc, "splitViewItems", svc_split_items as *const c_void);
            add_method(svc, "addSplitViewItem:", svc_add_split_item as *const c_void);
        }
        if objc_getClass(b"NSTabViewController\0".as_ptr() as *const c_char).is_null() {
            let _ = reg_class("NSTabViewController", vc_cls);
        }
    }

    if objc_getClass(b"NSSplitViewItem\0".as_ptr() as *const c_char).is_null() {
        let svi = reg_class("NSSplitViewItem", ns_obj);
        add_method(svi, "viewController", svi_vc as *const c_void);
        add_method(svi, "setViewController:", svi_set_vc as *const c_void);
    }

    if objc_getClass(b"NSToolbar\0".as_ptr() as *const c_char).is_null() {
        let tb = reg_class("NSToolbar", ns_obj);
        add_method(tb, "initWithIdentifier:", tb_init_id as *const c_void);
        add_method(tb, "delegate", tb_delegate as *const c_void);
        add_method(tb, "setDelegate:", tb_set_delegate as *const c_void);
        add_method(tb, "isVisible", tb_is_visible as *const c_void);
        add_method(tb, "setVisible:", tb_set_visible as *const c_void);
    }

    if objc_getClass(b"NSToolbarItem\0".as_ptr() as *const c_char).is_null() {
        let _ = reg_class("NSToolbarItem", ns_obj);
    }
}
