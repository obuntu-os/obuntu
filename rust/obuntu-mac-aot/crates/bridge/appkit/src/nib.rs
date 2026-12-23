//! Compiled macOS `NIBArchive` (`.nib`) parser and AppKit `NSMenu` / `NSMenuItem` / `NSNib` loader.
//!
//! Decodes macOS Interface Builder binary `NIBArchive` files (such as `MainMenu.nib` in
//! `Base.lproj/`, `en.lproj/`, or `English.lproj/`) into live `NSMenu` / `NSMenuItem`
//! hierarchies, wiring submenus, key equivalents, modifier masks, tags, control actions,
//! outlets, and `NSApplication` special menus (`mainMenu`, `windowsMenu`, `helpMenu`, `servicesMenu`).

use crate::state::{extract_string, store, MenuItemState, MenuState};
pub use crate::storyboard::load_scene_nib_from_path;
use obuntu_abi_foundation::collections::nsarray_from_vec;
use obuntu_abi_foundation::init_foundation_classes;
use obuntu_abi_foundation::strings::nsstring_from_str;
use obuntu_abi_foundation::values::nsdata_to_vec;
use obuntu_abi_objc::runtime::{
    class_addMethod, class_createInstance, class_getName, class_replaceMethod,
    class_respondsToSelector, objc_allocateClassPair, objc_getClass, objc_msgSend,
    objc_registerClassPair, object_getClass, pin_objc_immortal, ObjcClass,
};
use obuntu_abi_objc::selector::intern_sel;
use std::collections::{HashMap, HashSet};
use std::ffi::{c_char, c_void, CStr, CString};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};

#[derive(Debug, Clone)]
pub enum NibVal<'a> {
    Int(i64),
    Bool(bool),
    Float(f64),
    Data(&'a [u8]),
    Nil,
    Obj(usize),
}

#[derive(Debug, Clone)]
pub struct NibObject<'a> {
    pub class_name: &'a str,
    pub fields: Vec<(&'a str, NibVal<'a>)>,
}

#[derive(Debug)]
pub struct NibArchive<'a> {
    pub objects: Vec<NibObject<'a>>,
}

#[derive(Debug, Default)]
pub struct NibLoadResult {
    pub main_menu: *mut c_void,
    pub windows_menu: *mut c_void,
    pub help_menu: *mut c_void,
    pub services_menu: *mut c_void,
    pub delegate: *mut c_void,
    pub top_level_objects: Vec<*mut c_void>,
}

fn read_u32_le(data: &[u8], off: usize) -> Option<u32> {
    let slice = data.get(off..off + 4)?;
    Some(u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

/// Read an Apple `NIBArchive` varint (7 bits/byte LE; terminates when bit 7 `0x80` is SET).
fn read_varint(data: &[u8], pos: &mut usize) -> Option<usize> {
    let mut val: usize = 0;
    let mut shift: u32 = 0;
    for _ in 0..10 {
        let b = *data.get(*pos)?;
        *pos += 1;
        val |= ((b & 0x7f) as usize).checked_shl(shift)?;
        if (b & 0x80) != 0 {
            return Some(val);
        }
        shift += 7;
    }
    None
}

/// Parse a binary `NIBArchive` buffer into its object graph.
pub fn parse_nib_archive(data: &[u8]) -> Option<NibArchive<'_>> {
    if data.len() < 50 || &data[0..10] != b"NIBArchive" {
        return None;
    }
    let obj_count = read_u32_le(data, 10 + 2 * 4)? as usize;
    let obj_off = read_u32_le(data, 10 + 3 * 4)? as usize;
    let key_count = read_u32_le(data, 10 + 4 * 4)? as usize;
    let key_off = read_u32_le(data, 10 + 5 * 4)? as usize;
    let val_count = read_u32_le(data, 10 + 6 * 4)? as usize;
    let val_off = read_u32_le(data, 10 + 7 * 4)? as usize;
    let cls_count = read_u32_le(data, 10 + 8 * 4)? as usize;
    let cls_off = read_u32_le(data, 10 + 9 * 4)? as usize;

    // Keys table
    let mut keys: Vec<&str> = Vec::with_capacity(key_count.min(65_536));
    let mut p = key_off;
    for _ in 0..key_count {
        let len = read_varint(data, &mut p)?;
        let bytes = data.get(p..p.checked_add(len)?)?;
        p += len;
        keys.push(std::str::from_utf8(bytes).unwrap_or(""));
    }

    // Classes table
    let mut classes: Vec<&str> = Vec::with_capacity(cls_count.min(65_536));
    p = cls_off;
    for _ in 0..cls_count {
        let len = read_varint(data, &mut p)?;
        let extra = read_varint(data, &mut p)?;
        p = p.checked_add(extra.checked_mul(4)?)?;
        let bytes = data.get(p..p.checked_add(len)?)?;
        p += len;
        let trimmed = match bytes.iter().rposition(|&b| b != 0) {
            Some(last) => &bytes[..=last],
            None => &[],
        };
        classes.push(std::str::from_utf8(trimmed).unwrap_or(""));
    }

    // Values table
    let mut values: Vec<(&str, NibVal<'_>)> = Vec::with_capacity(val_count.min(262_144));
    p = val_off;
    for _ in 0..val_count {
        let key_idx = read_varint(data, &mut p)?;
        let key = *keys.get(key_idx)?;
        let tag = *data.get(p)?;
        p += 1;
        let val = match tag {
            0 => {
                let b = *data.get(p)? as i8;
                p += 1;
                NibVal::Int(b as i64)
            }
            1 => {
                let s = data.get(p..p + 2)?;
                p += 2;
                NibVal::Int(i16::from_le_bytes([s[0], s[1]]) as i64)
            }
            2 => {
                let s = data.get(p..p + 4)?;
                p += 4;
                NibVal::Int(i32::from_le_bytes([s[0], s[1], s[2], s[3]]) as i64)
            }
            3 => {
                let s = data.get(p..p + 8)?;
                p += 8;
                NibVal::Int(i64::from_le_bytes([
                    s[0], s[1], s[2], s[3], s[4], s[5], s[6], s[7],
                ]))
            }
            4 => NibVal::Bool(false),
            5 => NibVal::Bool(true),
            6 => {
                let s = data.get(p..p + 4)?;
                p += 4;
                NibVal::Float(f32::from_le_bytes([s[0], s[1], s[2], s[3]]) as f64)
            }
            7 => {
                let s = data.get(p..p + 8)?;
                p += 8;
                NibVal::Float(f64::from_le_bytes([
                    s[0], s[1], s[2], s[3], s[4], s[5], s[6], s[7],
                ]))
            }
            8 => {
                let len = read_varint(data, &mut p)?;
                let slice = data.get(p..p.checked_add(len)?)?;
                p += len;
                NibVal::Data(slice)
            }
            9 => NibVal::Nil,
            10 => {
                let idx = read_u32_le(data, p)? as usize;
                p += 4;
                NibVal::Obj(idx)
            }
            _ => return None,
        };
        values.push((key, val));
    }

    // Objects table
    let mut objects: Vec<NibObject<'_>> = Vec::with_capacity(obj_count.min(65_536));
    p = obj_off;
    for _ in 0..obj_count {
        let cls_idx = read_varint(data, &mut p)?;
        let first_val = read_varint(data, &mut p)?;
        let n_vals = read_varint(data, &mut p)?;
        let class_name = *classes.get(cls_idx)?;
        let end_val = first_val.checked_add(n_vals)?;
        let fields = values.get(first_val..end_val)?.to_vec();
        objects.push(NibObject { class_name, fields });
    }

    Some(NibArchive { objects })
}

impl<'a> NibArchive<'a> {
    pub fn get_field(&self, obj_idx: usize, key: &str) -> Option<&NibVal<'a>> {
        let obj = self.objects.get(obj_idx)?;
        obj.fields.iter().find(|(k, _)| *k == key).map(|(_, v)| v)
    }

    /// What a data object holds.
    pub fn bytes(&self, obj_idx: usize) -> Option<&'a [u8]> {
        self.objects.get(obj_idx)?.fields.iter().find_map(|(k, v)| match v {
            NibVal::Data(d) if *k == "NS.bytes" => Some(*d),
            _ => None,
        })
    }

    pub fn resolve_string(&self, obj_idx: usize) -> Option<String> {
        self.resolve_string_depth(obj_idx, 0)
    }

    fn resolve_string_depth(&self, obj_idx: usize, depth: usize) -> Option<String> {
        if depth > 4 {
            return None;
        }
        let obj = self.objects.get(obj_idx)?;
        for (k, v) in &obj.fields {
            if *k == "NS.bytes" {
                if let NibVal::Data(bytes) = v {
                    return Some(String::from_utf8_lossy(bytes).into_owned());
                }
            }
        }
        for (k, v) in &obj.fields {
            if *k == "NSDev" {
                if let NibVal::Obj(inner) = v {
                    if let Some(s) = self.resolve_string_depth(*inner, depth + 1) {
                        return Some(s);
                    }
                }
            }
        }
        None
    }

    pub fn resolve_string_field(&self, obj_idx: usize, key: &str) -> Option<String> {
        match self.get_field(obj_idx, key)? {
            NibVal::Obj(idx) => self.resolve_string(*idx),
            NibVal::Data(bytes) => Some(String::from_utf8_lossy(bytes).into_owned()),
            _ => None,
        }
    }

    pub fn resolve_int_field(&self, obj_idx: usize, key: &str) -> Option<i64> {
        match self.get_field(obj_idx, key)? {
            NibVal::Int(n) => Some(*n),
            NibVal::Bool(b) => Some(if *b { 1 } else { 0 }),
            _ => None,
        }
    }

    pub fn resolve_bool_field(&self, obj_idx: usize, key: &str) -> Option<bool> {
        match self.get_field(obj_idx, key)? {
            NibVal::Bool(b) => Some(*b),
            NibVal::Int(n) => Some(*n != 0),
            _ => None,
        }
    }

    pub fn resolve_real_field(&self, obj_idx: usize, key: &str) -> Option<f64> {
        match self.get_field(obj_idx, key)? {
            NibVal::Float(v) => Some(*v),
            NibVal::Int(n) => Some(*n as f64),
            _ => None,
        }
    }

    pub fn resolve_obj_field(&self, obj_idx: usize, key: &str) -> Option<usize> {
        match self.get_field(obj_idx, key)? {
            NibVal::Obj(idx) => Some(*idx),
            _ => None,
        }
    }

    pub fn resolve_array_objs(&self, array_obj_idx: usize) -> Vec<usize> {
        let Some(obj) = self.objects.get(array_obj_idx) else {
            return Vec::new();
        };
        obj.fields
            .iter()
            .filter_map(|(k, v)| {
                if *k == "UINibEncoderEmptyKey" || *k == "NS.objects" {
                    if let NibVal::Obj(idx) = v {
                        return Some(*idx);
                    }
                }
                None
            })
            .collect()
    }
}

fn create_menu_instance(swapped_class: Option<&str>) -> *mut c_void {
    let fallback = objc_getClass(b"NSMenu\0".as_ptr() as *const c_char);
    let cls = swapped_class
        .and_then(|name| CString::new(name).ok())
        .map(|cs| objc_getClass(cs.as_ptr()))
        .filter(|c| !c.is_null())
        .unwrap_or(fallback);
    if cls.is_null() {
        return std::ptr::null_mut();
    }
    pin_objc_immortal(class_createInstance(cls, 0))
}

fn create_menu_item_instance(swapped_class: Option<&str>) -> *mut c_void {
    let fallback = objc_getClass(b"NSMenuItem\0".as_ptr() as *const c_char);
    let cls = swapped_class
        .and_then(|name| CString::new(name).ok())
        .map(|cs| objc_getClass(cs.as_ptr()))
        .filter(|c| !c.is_null())
        .unwrap_or(fallback);
    if cls.is_null() {
        return std::ptr::null_mut();
    }
    pin_objc_immortal(class_createInstance(cls, 0))
}

fn objc_class_name(obj: *mut c_void) -> String {
    if obj.is_null() {
        return String::new();
    }
    let cls = object_getClass(obj as *const c_void);
    if cls.is_null() {
        return String::new();
    }
    let name = class_getName(cls);
    if name.is_null() {
        return String::new();
    }
    unsafe { CStr::from_ptr(name).to_string_lossy().into_owned() }
}

/// Instantiate the `NSMenu` / `NSMenuItem` hierarchy and connectors from a parsed `NibArchive`.
pub fn instantiate_nib_archive(
    archive: &NibArchive<'_>,
    owner: *mut c_void,
    existing_delegate: *mut c_void,
) -> NibLoadResult {
    crate::init_appkit_classes();
    let mut res = NibLoadResult {
        delegate: existing_delegate,
        ..NibLoadResult::default()
    };

    // Identify delegate NSCustomObject declared via NSApplication.delegate outlet (if any).
    let mut nib_delegate_idx: Option<usize> = None;
    for (idx, obj) in archive.objects.iter().enumerate() {
        if obj.class_name != "NSNibOutletConnector" {
            continue;
        }
        let Some(label) = archive.resolve_string_field(idx, "NSLabel") else { continue };
        if label != "delegate" {
            continue;
        }
        let Some(src_idx) = archive.resolve_obj_field(idx, "NSSource") else { continue };
        let Some(dst_idx) = archive.resolve_obj_field(idx, "NSDestination") else { continue };
        if archive.objects.get(src_idx).is_some_and(|o| o.class_name == "NSCustomObject")
            && archive.resolve_string_field(src_idx, "NSClassName").as_deref() == Some("NSApplication")
        {
            nib_delegate_idx = Some(dst_idx);
            break;
        }
    }

    // If no delegate exists yet and the nib specifies one whose class is registered, instantiate it.
    if res.delegate.is_null() {
        if let Some(d_idx) = nib_delegate_idx {
            if let Some(cls_name) = archive.resolve_string_field(d_idx, "NSClassName") {
                if let Ok(cs) = CString::new(cls_name.as_str()) {
                    let cls = objc_getClass(cs.as_ptr());
                    if !cls.is_null() {
                        let raw = objc_msgSend(cls as *mut c_void, intern_sel("alloc"), 0, 0, 0, 0);
                        let del = if raw.is_null() {
                            class_createInstance(cls, 0)
                        } else {
                            objc_msgSend(raw, intern_sel("init"), 0, 0, 0, 0)
                        };
                        if !del.is_null() {
                            res.delegate = del;
                            crate::app::set_app_delegate_raw(del as usize);
                            if !owner.is_null() {
                                objc_msgSend(owner, intern_sel("setDelegate:"), del as usize, 0, 0, 0);
                            }
                        }
                    }
                }
            }
        }
    }

    let delegate_class_name = objc_class_name(res.delegate);
    let mut obj_map: HashMap<usize, *mut c_void> = HashMap::new();
    let mut menu_indices: Vec<usize> = Vec::new();
    let mut item_indices: Vec<usize> = Vec::new();

    // Step 1: Map NSCustomObjects
    for (idx, obj) in archive.objects.iter().enumerate() {
        if obj.class_name != "NSCustomObject" {
            continue;
        }
        let cname = archive.resolve_string_field(idx, "NSClassName").unwrap_or_default();
        if cname == "NSApplication" {
            if !owner.is_null() {
                obj_map.insert(idx, owner);
            }
        } else if cname == "FirstResponder" {
            // Nil target for FirstResponder actions
        } else if cname == "NSFontManager" {
            let fm_cls = objc_getClass(b"NSFontManager\0".as_ptr() as *const c_char);
            if !fm_cls.is_null() {
                let fm = objc_msgSend(fm_cls as *mut c_void, intern_sel("sharedFontManager"), 0, 0, 0, 0);
                if !fm.is_null() {
                    obj_map.insert(idx, fm);
                }
            }
        } else if !res.delegate.is_null()
            && (nib_delegate_idx == Some(idx) || (!delegate_class_name.is_empty() && cname == delegate_class_name))
        {
            obj_map.insert(idx, res.delegate);
        }
    }

    // Step 2: Instantiate all NSMenu and NSMenuItem objects (including NSClassSwapper subclasses)
    for (idx, obj) in archive.objects.iter().enumerate() {
        let (kind, swapped_name) = if obj.class_name == "NSMenu" {
            ("NSMenu", None)
        } else if obj.class_name == "NSMenuItem" {
            ("NSMenuItem", None)
        } else if obj.class_name == "NSClassSwapper" {
            let orig = archive.resolve_string_field(idx, "NSOriginalClassName").unwrap_or_default();
            let swapped = archive.resolve_string_field(idx, "NSClassName");
            if orig == "NSMenu" {
                ("NSMenu", swapped)
            } else if orig == "NSMenuItem" {
                ("NSMenuItem", swapped)
            } else {
                continue;
            }
        } else {
            continue;
        };

        if kind == "NSMenu" {
            let ptr = create_menu_instance(swapped_name.as_deref());
            if ptr.is_null() {
                continue;
            }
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
            match nib_name.as_str() {
                "_NSMainMenu" => res.main_menu = ptr,
                "_NSWindowsMenu" => res.windows_menu = ptr,
                "_NSHelpMenu" => res.help_menu = ptr,
                "_NSServicesMenu" => res.services_menu = ptr,
                _ => {}
            }
        } else {
            let ptr = create_menu_item_instance(swapped_name.as_deref());
            if ptr.is_null() {
                continue;
            }
            let title = archive.resolve_string_field(idx, "NSTitle").unwrap_or_default();
            let key_equivalent = archive.resolve_string_field(idx, "NSKeyEquiv").unwrap_or_default();
            // Interface Builder omits NSKeyEquivModMask when the modifier mask is 0 (bare key).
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
            item_indices.push(idx);
        }
    }

    // Step 3: Wire menu -> items and item -> submenu links
    let mut referenced_submenus: HashSet<usize> = HashSet::new();
    {
        let mut st = store().lock().unwrap();
        for &m_idx in &menu_indices {
            let Some(&menu_ptr) = obj_map.get(&m_idx) else { continue };
            let Some(arr_idx) = archive.resolve_obj_field(m_idx, "NSMenuItems") else { continue };
            let item_objs = archive.resolve_array_objs(arr_idx);
            let mut item_ptrs = Vec::with_capacity(item_objs.len());
            for it_idx in item_objs {
                if let Some(&it_ptr) = obj_map.get(&it_idx) {
                    item_ptrs.push(it_ptr as usize);
                    if let Some(mi) = st.menu_items.get_mut(&(it_ptr as usize)) {
                        mi.parent_menu = menu_ptr as usize;
                    }
                }
            }
            if let Some(m) = st.menus.get_mut(&(menu_ptr as usize)) {
                m.items = item_ptrs;
            }
        }

        for &it_idx in &item_indices {
            let Some(&it_ptr) = obj_map.get(&it_idx) else { continue };
            let Some(sub_idx) = archive.resolve_obj_field(it_idx, "NSSubmenu") else { continue };
            let Some(&sub_ptr) = obj_map.get(&sub_idx) else { continue };
            referenced_submenus.insert(sub_idx);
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

        // Step 4: Wire NSNibControlConnector action selectors and targets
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
            let target_ptr = archive
                .resolve_obj_field(idx, "NSDestination")
                .and_then(|d| obj_map.get(&d).copied())
                .unwrap_or(std::ptr::null_mut());
            if let Some(mi) = st.menu_items.get_mut(&(src_ptr as usize)) {
                mi.action_sel = intern_sel(&label) as usize;
                mi.target = target_ptr as usize;
            }
        }
    }

    // Step 5: Wire NSNibOutletConnector (menu delegates in store + ObjC @IBOutlet setters)
    let mut pending_outlets: Vec<(*mut c_void, String, *mut c_void)> = Vec::new();
    {
        let mut st = store().lock().unwrap();
        for (idx, obj) in archive.objects.iter().enumerate() {
            if obj.class_name != "NSNibOutletConnector" {
                continue;
            }
            let Some(src_idx) = archive.resolve_obj_field(idx, "NSSource") else { continue };
            let Some(dst_idx) = archive.resolve_obj_field(idx, "NSDestination") else { continue };
            let Some(label) = archive.resolve_string_field(idx, "NSLabel") else { continue };
            let Some(&src_ptr) = obj_map.get(&src_idx) else { continue };
            let Some(&dst_ptr) = obj_map.get(&dst_idx) else { continue };
            if src_ptr.is_null() || dst_ptr.is_null() || label.is_empty() {
                continue;
            }
            if label == "delegate" {
                if let Some(menu) = st.menus.get_mut(&(src_ptr as usize)) {
                    menu.delegate = dst_ptr as usize;
                    continue;
                }
                if src_ptr == owner {
                    continue;
                }
            }
            pending_outlets.push((src_ptr, label, dst_ptr));
        }
    }
    for (src_ptr, label, dst_ptr) in pending_outlets {
        let mut chars = label.chars();
        if let Some(first) = chars.next() {
            let setter = format!("set{}{}:", first.to_uppercase(), chars.as_str());
            let sel = intern_sel(&setter);
            let cls = object_getClass(src_ptr as *const c_void);
            if !cls.is_null() && class_respondsToSelector(cls, sel) {
                objc_msgSend(src_ptr, sel, dst_ptr as usize, 0, 0, 0);
            }
        }
    }

    // Step 6: Fallback root main_menu selection if no menu had NSName == "_NSMainMenu"
    if res.main_menu.is_null() {
        let st = store().lock().unwrap();
        let mut best: (*mut c_void, usize) = (std::ptr::null_mut(), 0);
        for &m_idx in &menu_indices {
            if referenced_submenus.contains(&m_idx) {
                continue;
            }
            if let Some(&ptr) = obj_map.get(&m_idx) {
                let count = st.menus.get(&(ptr as usize)).map(|m| m.items.len()).unwrap_or(0);
                if best.0.is_null() || count > best.1 {
                    best = (ptr, count);
                }
            }
        }
        res.main_menu = best.0;
    }

    // Collect top-level menus + delegate
    for &m_idx in &menu_indices {
        if !referenced_submenus.contains(&m_idx) {
            if let Some(&ptr) = obj_map.get(&m_idx) {
                res.top_level_objects.push(ptr);
            }
        }
    }
    if !res.delegate.is_null() {
        res.top_level_objects.push(res.delegate);
    }

    // Step 7: Wire special menus onto NSApplication owner when present
    if !owner.is_null() {
        let owner_cls = object_getClass(owner as *const c_void);
        if !res.main_menu.is_null() {
            let sel = intern_sel("setMainMenu:");
            if !owner_cls.is_null() && class_respondsToSelector(owner_cls, sel) {
                objc_msgSend(owner, sel, res.main_menu as usize, 0, 0, 0);
            }
        }
        if !res.windows_menu.is_null() {
            let sel = intern_sel("setWindowsMenu:");
            if !owner_cls.is_null() && class_respondsToSelector(owner_cls, sel) {
                objc_msgSend(owner, sel, res.windows_menu as usize, 0, 0, 0);
            }
        }
        if !res.help_menu.is_null() {
            let sel = intern_sel("setHelpMenu:");
            if !owner_cls.is_null() && class_respondsToSelector(owner_cls, sel) {
                objc_msgSend(owner, sel, res.help_menu as usize, 0, 0, 0);
            }
        }
        if !res.services_menu.is_null() {
            let sel = intern_sel("setServicesMenu:");
            if !owner_cls.is_null() && class_respondsToSelector(owner_cls, sel) {
                objc_msgSend(owner, sel, res.services_menu as usize, 0, 0, 0);
            }
        }
    }

    res
}

/// Resolve a `.nib` path (handling both flat `NIBArchive` files and directory `.nib` bundles).
pub fn resolve_nib_file_path(path: &Path) -> Option<PathBuf> {
    if path.is_file() {
        return Some(path.to_path_buf());
    }
    if path.is_dir() {
        for cand in ["keyedobjects.nib", "keyedobjects-110000.nib"] {
            let p = path.join(cand);
            if p.is_file() {
                return Some(p);
            }
        }
    }
    None
}

/// Load and instantiate a `NIBArchive` from raw bytes.
pub fn load_nib_from_bytes(
    bytes: &[u8],
    owner: *mut c_void,
    delegate: *mut c_void,
) -> Option<NibLoadResult> {
    let archive = parse_nib_archive(bytes)?;
    Some(instantiate_nib_archive(&archive, owner, delegate))
}

/// Load and instantiate a `.nib` file (or `.nib` bundle directory) from disk.
pub fn load_nib_from_path(
    path: &Path,
    owner: *mut c_void,
    delegate: *mut c_void,
) -> Option<NibLoadResult> {
    let file = resolve_nib_file_path(path)?;
    let bytes = std::fs::read(&file).ok()?;
    load_nib_from_bytes(&bytes, owner, delegate)
}

/// Search an `NSBundle` for `<nib_name>.nib` across localized resource directories.
pub fn find_nib_in_bundle(bundle: *mut c_void, nib_name: &str) -> Option<PathBuf> {
    if bundle.is_null() || nib_name.is_empty() {
        return None;
    }
    let clean_name = nib_name.strip_suffix(".nib").unwrap_or(nib_name);
    init_foundation_classes();
    let ns_name = nsstring_from_str(clean_name);
    let ns_ext = nsstring_from_str("nib");
    let found = objc_msgSend(
        bundle,
        intern_sel("pathForResource:ofType:"),
        ns_name as usize,
        ns_ext as usize,
        0,
        0,
    );
    if !found.is_null() {
        let p = extract_string(found);
        if !p.is_empty() {
            if let Some(resolved) = resolve_nib_file_path(Path::new(&p)) {
                return Some(resolved);
            }
        }
    }

    let mut res_dirs: Vec<PathBuf> = Vec::new();
    let res_path_obj = objc_msgSend(bundle, intern_sel("resourcePath"), 0, 0, 0, 0);
    if !res_path_obj.is_null() {
        let rp = extract_string(res_path_obj);
        if !rp.is_empty() {
            res_dirs.push(PathBuf::from(rp));
        }
    }
    let b_path_obj = objc_msgSend(bundle, intern_sel("bundlePath"), 0, 0, 0, 0);
    if !b_path_obj.is_null() {
        let bp = extract_string(b_path_obj);
        if !bp.is_empty() {
            let p = PathBuf::from(&bp).join("Contents").join("Resources");
            if !res_dirs.contains(&p) {
                res_dirs.push(p);
            }
        }
    }

    let file_name = format!("{clean_name}.nib");
    for dir in res_dirs {
        for sub in ["Base.lproj", "en.lproj", "English.lproj", ""] {
            let cand = if sub.is_empty() {
                dir.join(&file_name)
            } else {
                dir.join(sub).join(&file_name)
            };
            if let Some(resolved) = resolve_nib_file_path(&cand) {
                return Some(resolved);
            }
        }
    }
    None
}

static MAIN_NIB_ATTEMPTED: AtomicBool = AtomicBool::new(false);

/// Load the bundle's `NSMainNibFile` (defaulting to `"MainMenu"`) once per process to populate
/// `NSApp.mainMenu` (and `windowsMenu` / `helpMenu` / `servicesMenu` / delegate outlets).
pub fn load_main_nib_for_app(app: *mut c_void, delegate: *mut c_void) -> Option<NibLoadResult> {
    if app.is_null() {
        return None;
    }
    if MAIN_NIB_ATTEMPTED.swap(true, Ordering::AcqRel) {
        return None;
    }
    init_foundation_classes();
    let bundle_cls = objc_getClass(b"NSBundle\0".as_ptr() as *const c_char);
    if bundle_cls.is_null() {
        return None;
    }
    let main_bundle = objc_msgSend(bundle_cls as *mut c_void, intern_sel("mainBundle"), 0, 0, 0, 0);
    if main_bundle.is_null() {
        return None;
    }
    let key = nsstring_from_str("NSMainNibFile");
    let val = objc_msgSend(
        main_bundle,
        intern_sel("objectForInfoDictionaryKey:"),
        key as usize,
        0,
        0,
        0,
    );
    let nib_name = if !val.is_null() {
        let s = extract_string(val);
        if s.is_empty() { "MainMenu".to_owned() } else { s }
    } else {
        "MainMenu".to_owned()
    };
    let path = find_nib_in_bundle(main_bundle, &nib_name)?;
    let trace = std::env::var_os("OBUNTU_MAC_TRACE_APP").is_some();
    let res = load_nib_from_path(&path, app, delegate)?;
    if trace {
        let count = if !res.main_menu.is_null() {
            store().lock().unwrap().menus.get(&(res.main_menu as usize)).map(|m| m.items.len()).unwrap_or(0)
        } else {
            0
        };
        eprintln!(
            "[appkit] loaded main nib {:?}: mainMenu={:p} ({} top-level items) delegate={:p}",
            path, res.main_menu, count, res.delegate
        );
    }
    Some(res)
}

// --- NSNib class & NSBundle AppKit category (`loadNibNamed:owner:topLevelObjects:`) ---

enum NibSource {
    Named { name: String, bundle: usize },
    Data(Vec<u8>),
}

static NIB_SOURCES: OnceLock<Mutex<HashMap<usize, NibSource>>> = OnceLock::new();
fn nib_sources() -> &'static Mutex<HashMap<usize, NibSource>> {
    NIB_SOURCES.get_or_init(|| Mutex::new(HashMap::new()))
}

extern "C" fn nib_init_with_named_bundle(
    obj: *mut c_void,
    _: *const c_char,
    name: usize,
    bundle: usize,
    _: usize,
    _: usize,
) -> *mut c_void {
    let n = extract_string(name as *const c_void);
    // There is no such object for a file that is not there.
    let main = || objc_msgSend(objc_getClass(c"NSBundle".as_ptr()) as *mut c_void, intern_sel("mainBundle"), 0, 0, 0, 0);
    if find_nib_in_bundle(if bundle == 0 { main() } else { bundle as *mut c_void }, &n).is_none() {
        return std::ptr::null_mut();
    }
    nib_sources().lock().unwrap().insert(obj as usize, NibSource::Named { name: n, bundle });
    obj
}

extern "C" fn nib_init_with_data_bundle(
    obj: *mut c_void,
    _: *const c_char,
    data: usize,
    _bundle: usize,
    _: usize,
    _: usize,
) -> *mut c_void {
    let bytes = nsdata_to_vec(data as *const c_void).unwrap_or_default();
    nib_sources().lock().unwrap().insert(obj as usize, NibSource::Data(bytes));
    obj
}

extern "C" fn nib_instantiate_with_owner_tlo(
    obj: *mut c_void,
    _: *const c_char,
    owner: usize,
    tlo_out: usize,
    _: usize,
    _: usize,
) -> *mut c_void {
    let src = {
        let map = nib_sources().lock().unwrap();
        match map.get(&(obj as usize)) {
            Some(NibSource::Named { name, bundle }) => Some((Some((name.clone(), *bundle)), None)),
            Some(NibSource::Data(b)) => Some((None, Some(b.clone()))),
            None => None,
        }
    };
    let owner_ptr = owner as *mut c_void;
    let del_ptr = crate::app::get_app_delegate_raw() as *mut c_void;
    let bytes_opt = match src {
        Some((Some((name, bundle_addr)), None)) => {
            let bundle = if bundle_addr != 0 {
                bundle_addr as *mut c_void
            } else {
                let bcls = objc_getClass(b"NSBundle\0".as_ptr() as *const c_char);
                if bcls.is_null() {
                    std::ptr::null_mut()
                } else {
                    objc_msgSend(bcls as *mut c_void, intern_sel("mainBundle"), 0, 0, 0, 0)
                }
            };
            find_nib_in_bundle(bundle, &name)
                .and_then(|p| std::fs::read(&p).ok().map(|b| (b, p.parent().map(|d| d.to_path_buf()))))
        }
        Some((None, Some(bytes))) => Some((bytes, None)),
        _ => None,
    };
    if let Some((bytes, nib_dir)) = bytes_opt {
        if let Some(archive) = parse_nib_archive(&bytes) {
            let tlo_vec = if crate::storyboard::is_scene_nib_archive(&archive) {
                let loaded = crate::storyboard::instantiate_scene_nib_archive(
                    &archive,
                    owner_ptr,
                    std::ptr::null_mut(),
                    nib_dir.as_deref(),
                    std::ptr::null_mut(),
                );
                loaded.top_level_objects
            } else {
                let loaded = instantiate_nib_archive(&archive, owner_ptr, del_ptr);
                loaded.top_level_objects
            };
            if tlo_out != 0 {
                init_foundation_classes();
                let arr = nsarray_from_vec(tlo_vec);
                unsafe {
                    *(tlo_out as *mut *mut c_void) = arr;
                }
            }
            return 1usize as *mut c_void;
        }
    }
    std::ptr::null_mut()
}

extern "C" fn bundle_load_nib_appkit(
    bundle: *mut c_void,
    _: *const c_char,
    nib_name: usize,
    owner: usize,
    tlo_out: usize,
    _: usize,
) -> *mut c_void {
    let name = extract_string(nib_name as *const c_void);
    let owner_ptr = owner as *mut c_void;
    let del_ptr = crate::app::get_app_delegate_raw() as *mut c_void;
    if let Some(path) = find_nib_in_bundle(bundle, &name) {
        if let Ok(bytes) = std::fs::read(&path) {
            if let Some(archive) = parse_nib_archive(&bytes) {
                let (tlo_vec, new_delegate) = if crate::storyboard::is_scene_nib_archive(&archive) {
                    let loaded = crate::storyboard::instantiate_scene_nib_archive(
                        &archive,
                        owner_ptr,
                        std::ptr::null_mut(),
                        path.parent(),
                        std::ptr::null_mut(),
                    );
                    (loaded.top_level_objects, std::ptr::null_mut())
                } else {
                    let loaded = instantiate_nib_archive(&archive, owner_ptr, del_ptr);
                    (loaded.top_level_objects, loaded.delegate)
                };
                if tlo_out != 0 {
                    init_foundation_classes();
                    let arr = nsarray_from_vec(tlo_vec);
                    unsafe {
                        *(tlo_out as *mut *mut c_void) = arr;
                    }
                }
                if !new_delegate.is_null() && del_ptr.is_null() {
                    objc_msgSend(new_delegate, intern_sel("awakeFromNib"), 0, 0, 0, 0);
                }
                return 1usize as *mut c_void;
            }
        }
    }
    // Fallback: instantiate known app delegate classes if owner is non-null and no delegate yet
    if !owner_ptr.is_null() && del_ptr.is_null() {
        for cand in ["AppDelegate", "NSAppDelegate", "AppController", "SPTAppDelegate"] {
            if let Ok(cs) = CString::new(cand) {
                let cls = objc_getClass(cs.as_ptr());
                if !cls.is_null() {
                    let raw = objc_msgSend(cls as *mut c_void, intern_sel("alloc"), 0, 0, 0, 0);
                    let del = if raw.is_null() {
                        class_createInstance(cls, 0)
                    } else {
                        objc_msgSend(raw, intern_sel("init"), 0, 0, 0, 0)
                    };
                    if !del.is_null() {
                        crate::app::set_app_delegate_raw(del as usize);
                        objc_msgSend(owner_ptr, intern_sel("setDelegate:"), del as usize, 0, 0, 0);
                        objc_msgSend(del, intern_sel("awakeFromNib"), 0, 0, 0, 0);
                        break;
                    }
                }
            }
        }
    }
    1usize as *mut c_void
}

/// Register `NSNib` and install AppKit's `-[NSBundle loadNibNamed:owner:topLevelObjects:]` override.
pub fn register_nib_classes() {
    let ns_obj = objc_getClass(b"NSObject\0".as_ptr() as *const c_char);
    let cname = CString::new("NSNib").unwrap();
    if objc_getClass(cname.as_ptr()).is_null() {
        let cls = objc_allocateClassPair(ns_obj, cname.as_ptr(), 0);
        class_addMethod(cls, intern_sel("initWithNibNamed:bundle:"), nib_init_with_named_bundle as *const c_void, std::ptr::null());
        class_addMethod(cls, intern_sel("initWithNibData:bundle:"), nib_init_with_data_bundle as *const c_void, std::ptr::null());
        class_addMethod(
            cls,
            intern_sel("instantiateWithOwner:topLevelObjects:"),
            nib_instantiate_with_owner_tlo as *const c_void,
            std::ptr::null(),
        );
        objc_registerClassPair(cls);
    }

    let bundle_cls = objc_getClass(b"NSBundle\0".as_ptr() as *const c_char) as *mut ObjcClass;
    if !bundle_cls.is_null() {
        class_replaceMethod(
            bundle_cls,
            intern_sel("loadNibNamed:owner:topLevelObjects:"),
            bundle_load_nib_appkit as *const c_void,
            std::ptr::null(),
        );
    }
}
