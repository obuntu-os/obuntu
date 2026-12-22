//! AppKit views, controls, menus, colors, fonts, and images (`NSView`, `NSTextField`,
//! `NSButton`, `NSBox`, `NSScrollView`, `NSMenu`, `NSMenuItem`, `NSColor`, `NSFont`, `NSImage`).

use crate::color::{make_color as color_make_color, register_color_class};
use crate::font::{make_font as font_make_font, register_font_classes};
use crate::image::register_image_classes;
use crate::state::{
    extract_string, post_notification, release_objc, retain_objc, store, MenuItemState, MenuState,
    ViewKind, ViewState,
};
use obuntu_abi_foundation::collections::nsarray_from_vec;
use obuntu_abi_foundation::init_foundation_classes;
use obuntu_abi_foundation::strings::nsstring_from_str;
use obuntu_abi_objc::runtime::{
    class_addMethod, class_createInstance, class_getMethodImplementation, objc_allocateClassPair,
    objc_getClass, objc_msgSend, objc_registerClassPair, object_getClass, ObjcClass,
};
use obuntu_abi_objc::selector::intern_sel;
use obuntu_bridge_cg::{CALayer, CGPoint, CGRect, CGSize};
use std::cell::Cell;
use std::ffi::{c_char, c_void, CString};

fn add_method(cls: *mut ObjcClass, sel: &str, imp: *const c_void) {
    class_addMethod(cls, intern_sel(sel), imp, std::ptr::null());
}

fn add_class_method(cls: *mut ObjcClass, sel: &str, imp: *const c_void) {
    let meta = object_getClass(cls as *const c_void) as *mut ObjcClass;
    let target = if meta.is_null() { cls } else { meta };
    class_addMethod(target, intern_sel(sel), imp, std::ptr::null());
}

/// Key for `-[NSResponder setNextResponder:]` (an unretained property in AppKit).
static NEXT_RESPONDER_KEY: u8 = 0;

extern "C" fn responder_set_next(obj: *mut c_void, _sel: *const c_char, next: *mut c_void) {
    const OBJC_ASSOCIATION_ASSIGN: usize = 0;
    obuntu_abi_objc::assoc::objc_setAssociatedObject(obj, &NEXT_RESPONDER_KEY as *const u8 as *const c_void, next, OBJC_ASSOCIATION_ASSIGN);
}

/// `-nextResponder`: the one set explicitly, else a view's superview (AppKit's default).
extern "C" fn responder_next(obj: *mut c_void, _sel: *const c_char) -> *mut c_void {
    let set = obuntu_abi_objc::assoc::objc_getAssociatedObject(obj, &NEXT_RESPONDER_KEY as *const u8 as *const c_void);
    if !set.is_null() {
        return set;
    }
    let view_cls = objc_getClass(c"NSView".as_ptr());
    if !view_cls.is_null() && obuntu_abi_objc::dispatch::objc_opt_isKindOfClass(obj, view_cls) {
        return objc_msgSend(obj, intern_sel("superview"), 0, 0, 0, 0);
    }
    std::ptr::null_mut()
}

fn reg_class(name: &str, super_cls: *const ObjcClass) -> *mut ObjcClass {
    let cname = CString::new(name).unwrap();
    let cls = objc_allocateClassPair(super_cls, cname.as_ptr(), 0);
    objc_registerClassPair(cls);
    cls
}

// --- NSColor ---

pub fn make_color(r: f32, g: f32, b: f32, a: f32) -> *mut c_void {
    color_make_color(r, g, b, a)
}

// --- NSFont ---

pub fn make_font(family: &str, size: f64) -> *mut c_void {
    font_make_font(family, size)
}

// --- NSMenu & NSMenuItem ---

extern "C" fn menu_init_title(obj: *mut c_void, _: *const c_char, title: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let title_str = extract_string(title as *const c_void);
    store().lock().unwrap().menus.insert(obj as usize, MenuState {
        title: title_str,
        items: Vec::new(),
        delegate: 0,
        supermenu: 0,
    });
    obj
}

extern "C" fn menu_add_item(obj: *mut c_void, _: *const c_char, item: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    if item == 0 {
        return std::ptr::null_mut();
    }
    retain_objc(item);
    let mut st = store().lock().unwrap();
    st.menus.entry(obj as usize).or_default().items.push(item);
    st.menu_items.entry(item).or_default().parent_menu = obj as usize;
    std::ptr::null_mut()
}

extern "C" fn menu_insert_item_at_index(obj: *mut c_void, _: *const c_char, item: usize, idx: usize, _: usize, _: usize) -> *mut c_void {
    if item == 0 {
        return std::ptr::null_mut();
    }
    retain_objc(item);
    let mut st = store().lock().unwrap();
    let items = &mut st.menus.entry(obj as usize).or_default().items;
    let pos = idx.min(items.len());
    items.insert(pos, item);
    st.menu_items.entry(item).or_default().parent_menu = obj as usize;
    std::ptr::null_mut()
}

extern "C" fn menu_insert_item_with_title_at_index(
    obj: *mut c_void,
    _: *const c_char,
    title: usize,
    action: usize,
    key: usize,
    idx: usize,
) -> *mut c_void {
    let title_str = extract_string(title as *const c_void);
    let key_str = extract_string(key as *const c_void);
    let cls = objc_getClass(b"NSMenuItem\0".as_ptr() as *const c_char);
    let item = class_createInstance(cls, 0);
    let mut st = store().lock().unwrap();
    st.menu_items.insert(item as usize, MenuItemState {
        title: title_str,
        action_sel: action,
        key_equivalent: key_str,
        parent_menu: obj as usize,
        ..MenuItemState::default()
    });
    let items = &mut st.menus.entry(obj as usize).or_default().items;
    let pos = idx.min(items.len());
    items.insert(pos, item as usize);
    item
}

extern "C" fn menu_add_item_with_title(obj: *mut c_void, _: *const c_char, title: usize, action: usize, key: usize, _: usize) -> *mut c_void {
    let title_str = extract_string(title as *const c_void);
    let key_str = extract_string(key as *const c_void);
    let cls = objc_getClass(b"NSMenuItem\0".as_ptr() as *const c_char);
    let item = class_createInstance(cls, 0);
    let mut st = store().lock().unwrap();
    st.menu_items.insert(item as usize, MenuItemState {
        title: title_str,
        action_sel: action,
        key_equivalent: key_str,
        parent_menu: obj as usize,
        ..MenuItemState::default()
    });
    st.menus.entry(obj as usize).or_default().items.push(item as usize);
    item
}

extern "C" fn menu_remove_all_items(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let removed = {
        let mut st = store().lock().unwrap();
        let removed = st
            .menus
            .get_mut(&(obj as usize))
            .map(|m| std::mem::take(&mut m.items))
            .unwrap_or_default();
        for &it in &removed {
            if let Some(mi) = st.menu_items.get_mut(&it) {
                if mi.parent_menu == obj as usize {
                    mi.parent_menu = 0;
                }
            }
        }
        removed
    };
    for it in removed {
        release_objc(it);
    }
    std::ptr::null_mut()
}

extern "C" fn menu_remove_item(obj: *mut c_void, _: *const c_char, item: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let removed_count = {
        let mut st = store().lock().unwrap();
        let mut count = 0usize;
        if let Some(m) = st.menus.get_mut(&(obj as usize)) {
            let before = m.items.len();
            m.items.retain(|&it| it != item);
            count = before.saturating_sub(m.items.len());
        }
        if let Some(mi) = st.menu_items.get_mut(&item) {
            if mi.parent_menu == obj as usize {
                mi.parent_menu = 0;
            }
        }
        count
    };
    for _ in 0..removed_count {
        release_objc(item);
    }
    std::ptr::null_mut()
}

extern "C" fn menu_remove_item_at_index(obj: *mut c_void, _: *const c_char, idx: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let removed = {
        let mut st = store().lock().unwrap();
        let removed = st.menus.get_mut(&(obj as usize)).and_then(|m| {
            if idx < m.items.len() { Some(m.items.remove(idx)) } else { None }
        });
        if let Some(it) = removed {
            if let Some(mi) = st.menu_items.get_mut(&it) {
                if mi.parent_menu == obj as usize {
                    mi.parent_menu = 0;
                }
            }
        }
        removed
    };
    if let Some(it) = removed {
        release_objc(it);
    }
    std::ptr::null_mut()
}

extern "C" fn menu_index_of_item(obj: *mut c_void, _: *const c_char, item: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let st = store().lock().unwrap();
    if let Some(m) = st.menus.get(&(obj as usize)) {
        if let Some(pos) = m.items.iter().position(|&it| it == item) {
            return pos as *mut c_void;
        }
    }
    (-1isize) as usize as *mut c_void
}

extern "C" fn menu_index_of_item_with_tag(obj: *mut c_void, _: *const c_char, tag: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let st = store().lock().unwrap();
    if let Some(m) = st.menus.get(&(obj as usize)) {
        for (i, &it) in m.items.iter().enumerate() {
            if st.menu_items.get(&it).is_some_and(|mi| mi.tag == tag as isize) {
                return i as *mut c_void;
            }
        }
    }
    (-1isize) as usize as *mut c_void
}

extern "C" fn menu_index_of_item_with_title(obj: *mut c_void, _: *const c_char, title: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let want = extract_string(title as *const c_void);
    let st = store().lock().unwrap();
    if let Some(m) = st.menus.get(&(obj as usize)) {
        for (i, &it) in m.items.iter().enumerate() {
            if st.menu_items.get(&it).is_some_and(|mi| mi.title == want) {
                return i as *mut c_void;
            }
        }
    }
    (-1isize) as usize as *mut c_void
}

fn selectors_equal(a: usize, b: usize) -> bool {
    if a == b {
        return true;
    }
    if a == 0 || b == 0 {
        return false;
    }
    unsafe { std::ffi::CStr::from_ptr(a as *const c_char) == std::ffi::CStr::from_ptr(b as *const c_char) }
}

extern "C" fn menu_index_of_item_with_target_and_action(
    obj: *mut c_void,
    _: *const c_char,
    target: usize,
    action: usize,
    _: usize,
    _: usize,
) -> *mut c_void {
    let st = store().lock().unwrap();
    if let Some(m) = st.menus.get(&(obj as usize)) {
        for (i, &it) in m.items.iter().enumerate() {
            if let Some(mi) = st.menu_items.get(&it) {
                if mi.target == target && selectors_equal(mi.action_sel, action) {
                    return i as *mut c_void;
                }
            }
        }
    }
    (-1isize) as usize as *mut c_void
}

extern "C" fn menu_index_of_item_with_submenu(obj: *mut c_void, _: *const c_char, submenu: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let st = store().lock().unwrap();
    if let Some(m) = st.menus.get(&(obj as usize)) {
        for (i, &it) in m.items.iter().enumerate() {
            if st.menu_items.get(&it).is_some_and(|mi| mi.submenu == submenu) {
                return i as *mut c_void;
            }
        }
    }
    (-1isize) as usize as *mut c_void
}

extern "C" fn menu_supermenu(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    store().lock().unwrap().menus.get(&(obj as usize)).map(|m| m.supermenu).unwrap_or(0) as *mut c_void
}

extern "C" fn menu_set_supermenu(obj: *mut c_void, _: *const c_char, sup: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    store().lock().unwrap().menus.entry(obj as usize).or_default().supermenu = sup;
    std::ptr::null_mut()
}

extern "C" fn menu_set_delegate(obj: *mut c_void, _: *const c_char, del: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    store().lock().unwrap().menus.entry(obj as usize).or_default().delegate = del;
    std::ptr::null_mut()
}

extern "C" fn menu_delegate(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    store().lock().unwrap().menus.get(&(obj as usize)).map(|m| m.delegate).unwrap_or(0) as *mut c_void
}

extern "C" fn menu_item_array(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let items: Vec<*mut c_void> = store()
        .lock()
        .unwrap()
        .menus
        .get(&(obj as usize))
        .map(|m| m.items.iter().map(|&p| p as *mut c_void).collect())
        .unwrap_or_default();
    init_foundation_classes();
    nsarray_from_vec(items)
}

extern "C" fn menu_number_of_items(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    store().lock().unwrap().menus.get(&(obj as usize)).map(|m| m.items.len()).unwrap_or(0) as *mut c_void
}

extern "C" fn menu_item_at_index(obj: *mut c_void, _: *const c_char, idx: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    store()
        .lock()
        .unwrap()
        .menus
        .get(&(obj as usize))
        .and_then(|m| m.items.get(idx).copied())
        .unwrap_or(0) as *mut c_void
}

extern "C" fn menu_item_with_title(obj: *mut c_void, _: *const c_char, title: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let want = extract_string(title as *const c_void);
    let st = store().lock().unwrap();
    if let Some(m) = st.menus.get(&(obj as usize)) {
        for &it in &m.items {
            if st.menu_items.get(&it).is_some_and(|mi| mi.title == want) {
                return it as *mut c_void;
            }
        }
    }
    std::ptr::null_mut()
}

extern "C" fn menu_item_with_tag(obj: *mut c_void, _: *const c_char, tag: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let st = store().lock().unwrap();
    if let Some(m) = st.menus.get(&(obj as usize)) {
        for &it in &m.items {
            if st.menu_items.get(&it).is_some_and(|mi| mi.tag == tag as isize) {
                return it as *mut c_void;
            }
        }
    }
    std::ptr::null_mut()
}

extern "C" fn menu_title(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let s = store().lock().unwrap().menus.get(&(obj as usize)).map(|m| m.title.clone()).unwrap_or_default();
    init_foundation_classes();
    nsstring_from_str(&s)
}

extern "C" fn menu_set_title(obj: *mut c_void, _: *const c_char, title: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let s = extract_string(title as *const c_void);
    store().lock().unwrap().menus.entry(obj as usize).or_default().title = s;
    std::ptr::null_mut()
}

extern "C" fn menu_item_init_with_title(obj: *mut c_void, _: *const c_char, title: usize, action: usize, key: usize, _: usize) -> *mut c_void {
    let title_str = extract_string(title as *const c_void);
    let key_str = extract_string(key as *const c_void);
    store().lock().unwrap().menu_items.insert(obj as usize, MenuItemState {
        title: title_str,
        action_sel: action,
        key_equivalent: key_str,
        ..MenuItemState::default()
    });
    obj
}

extern "C" fn menu_item_separator(cls: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let inst = class_createInstance(cls as *const ObjcClass, 0);
    store().lock().unwrap().menu_items.insert(inst as usize, MenuItemState {
        enabled: false,
        is_separator: true,
        ..MenuItemState::default()
    });
    inst
}

extern "C" fn menu_item_section_header(cls: *mut c_void, _: *const c_char, title: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let title_str = extract_string(title as *const c_void);
    let inst = class_createInstance(cls as *const ObjcClass, 0);
    store().lock().unwrap().menu_items.insert(inst as usize, MenuItemState {
        title: title_str,
        enabled: false,
        ..MenuItemState::default()
    });
    inst
}

extern "C" fn menu_item_set_title(obj: *mut c_void, _: *const c_char, t: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let title_str = extract_string(t as *const c_void);
    store().lock().unwrap().menu_items.entry(obj as usize).or_default().title = title_str;
    std::ptr::null_mut()
}
extern "C" fn menu_item_title(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let s = store().lock().unwrap().menu_items.get(&(obj as usize)).map(|m| m.title.clone()).unwrap_or_default();
    init_foundation_classes();
    nsstring_from_str(&s)
}
extern "C" fn menu_item_set_action(obj: *mut c_void, _: *const c_char, a: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    store().lock().unwrap().menu_items.entry(obj as usize).or_default().action_sel = a;
    std::ptr::null_mut()
}
extern "C" fn menu_item_action(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    store().lock().unwrap().menu_items.get(&(obj as usize)).map(|m| m.action_sel).unwrap_or(0) as *mut c_void
}
extern "C" fn menu_item_set_key(obj: *mut c_void, _: *const c_char, k: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let key_str = extract_string(k as *const c_void);
    store().lock().unwrap().menu_items.entry(obj as usize).or_default().key_equivalent = key_str;
    std::ptr::null_mut()
}
extern "C" fn menu_item_key(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let s = store().lock().unwrap().menu_items.get(&(obj as usize)).map(|m| m.key_equivalent.clone()).unwrap_or_default();
    init_foundation_classes();
    nsstring_from_str(&s)
}
extern "C" fn menu_item_set_target(obj: *mut c_void, _: *const c_char, t: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    store().lock().unwrap().menu_items.entry(obj as usize).or_default().target = t;
    std::ptr::null_mut()
}
extern "C" fn menu_item_target(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    store().lock().unwrap().menu_items.get(&(obj as usize)).map(|m| m.target).unwrap_or(0) as *mut c_void
}
extern "C" fn menu_item_set_enabled(obj: *mut c_void, _: *const c_char, e: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    store().lock().unwrap().menu_items.entry(obj as usize).or_default().enabled = e != 0;
    std::ptr::null_mut()
}
extern "C" fn menu_item_is_enabled(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let e = store().lock().unwrap().menu_items.get(&(obj as usize)).map(|m| m.enabled).unwrap_or(true);
    usize::from(e) as *mut c_void
}
extern "C" fn menu_item_set_state(obj: *mut c_void, _: *const c_char, s: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    store().lock().unwrap().menu_items.entry(obj as usize).or_default().state = s as isize;
    std::ptr::null_mut()
}
extern "C" fn menu_item_state(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    store().lock().unwrap().menu_items.get(&(obj as usize)).map(|m| m.state).unwrap_or(0) as usize as *mut c_void
}
extern "C" fn menu_item_set_submenu(obj: *mut c_void, _: *const c_char, sub: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    retain_objc(sub);
    let old_sub = {
        let mut st = store().lock().unwrap();
        let (old, parent) = {
            let mi = st.menu_items.entry(obj as usize).or_default();
            let old = mi.submenu;
            mi.submenu = sub;
            (old, mi.parent_menu)
        };
        if sub != 0 && parent != 0 {
            st.menus.entry(sub).or_default().supermenu = parent;
        }
        old
    };
    release_objc(old_sub);
    std::ptr::null_mut()
}
extern "C" fn menu_item_submenu(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    store().lock().unwrap().menu_items.get(&(obj as usize)).map(|m| m.submenu).unwrap_or(0) as *mut c_void
}
extern "C" fn menu_item_has_submenu(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let has = store().lock().unwrap().menu_items.get(&(obj as usize)).is_some_and(|m| m.submenu != 0);
    usize::from(has) as *mut c_void
}
extern "C" fn menu_item_menu(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    store().lock().unwrap().menu_items.get(&(obj as usize)).map(|m| m.parent_menu).unwrap_or(0) as *mut c_void
}
extern "C" fn menu_item_set_menu(obj: *mut c_void, _: *const c_char, menu: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    store().lock().unwrap().menu_items.entry(obj as usize).or_default().parent_menu = menu;
    std::ptr::null_mut()
}
extern "C" fn menu_item_is_hidden(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let h = store().lock().unwrap().menu_items.get(&(obj as usize)).map(|m| m.hidden).unwrap_or(false);
    usize::from(h) as *mut c_void
}
extern "C" fn menu_item_set_hidden(obj: *mut c_void, _: *const c_char, h: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    store().lock().unwrap().menu_items.entry(obj as usize).or_default().hidden = h != 0;
    std::ptr::null_mut()
}
extern "C" fn menu_item_set_tag(obj: *mut c_void, _: *const c_char, tag: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    store().lock().unwrap().menu_items.entry(obj as usize).or_default().tag = tag as isize;
    std::ptr::null_mut()
}
extern "C" fn menu_item_tag(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    store().lock().unwrap().menu_items.get(&(obj as usize)).map(|m| m.tag).unwrap_or(0) as usize as *mut c_void
}
extern "C" fn menu_item_set_rep_obj(obj: *mut c_void, _: *const c_char, rep: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    store().lock().unwrap().menu_items.entry(obj as usize).or_default().represented_object = rep;
    std::ptr::null_mut()
}
extern "C" fn menu_item_rep_obj(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    store().lock().unwrap().menu_items.get(&(obj as usize)).map(|m| m.represented_object).unwrap_or(0) as *mut c_void
}
extern "C" fn menu_item_set_mod_mask(obj: *mut c_void, _: *const c_char, mask: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    store().lock().unwrap().menu_items.entry(obj as usize).or_default().key_equivalent_modifier_mask = mask;
    std::ptr::null_mut()
}
extern "C" fn menu_item_mod_mask(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    store().lock().unwrap().menu_items.get(&(obj as usize)).map(|m| m.key_equivalent_modifier_mask).unwrap_or(1 << 20) as *mut c_void
}
extern "C" fn menu_item_is_separator(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let sep = store().lock().unwrap().menu_items.get(&(obj as usize)).map(|m| m.is_separator).unwrap_or(false);
    usize::from(sep) as *mut c_void
}

// --- NSView, NSTextField, NSButton, NSBox, NSScrollView ---

thread_local! {
    static FRAME_NOTIFY_DEPTH: Cell<usize> = const { Cell::new(0) };
}

pub(crate) fn collect_view_subtree(root: usize) -> Vec<usize> {
    if root == 0 {
        return Vec::new();
    }
    let st = store().lock().unwrap();
    let mut out = Vec::new();
    let mut stack = vec![root];
    while let Some(vptr) = stack.pop() {
        if out.len() >= 512 || out.contains(&vptr) {
            continue;
        }
        out.push(vptr);
        if let Some(v) = st.views.get(&vptr) {
            for &sub in v.subviews.iter().rev() {
                stack.push(sub);
            }
        }
    }
    out
}

pub(crate) fn resolve_window_for_view(view: usize) -> *mut c_void {
    if view == 0 {
        return std::ptr::null_mut();
    }
    let mut cur = view;
    {
        let st = store().lock().unwrap();
        for _ in 0..64 {
            let Some(v) = st.views.get(&cur) else { break; };
            if v.window != 0 {
                return v.window as *mut c_void;
            }
            if v.superview == 0 {
                break;
            }
            cur = v.superview;
        }
    }
    let wins = crate::window::windows().lock().unwrap();
    for (&wptr, ws) in wins.iter() {
        if ws.content_view == cur || ws.content_view == view {
            return wptr as *mut c_void;
        }
    }
    std::ptr::null_mut()
}

/// Attach a `contentView` to an `NSWindow`, updating `window` on the entire view subtree and
/// firing `viewWillMoveToWindow:` -> `viewDidMoveToWindow` in Apple's exact order.
pub(crate) fn attach_content_view_to_window(
    win: *mut c_void,
    old_view: usize,
    new_view: *mut c_void,
    frame: CGRect,
) {
    let will_move_win = intern_sel("viewWillMoveToWindow:");
    let did_move_win = intern_sel("viewDidMoveToWindow");

    if old_view != 0 && old_view != new_view as usize {
        let old_sub = collect_view_subtree(old_view);
        for &v in &old_sub {
            objc_msgSend(v as *mut c_void, will_move_win, 0, 0, 0, 0);
        }
        {
            let mut st = store().lock().unwrap();
            for &v in &old_sub {
                if let Some(vs) = st.views.get_mut(&v) {
                    vs.window = 0;
                }
            }
        }
        for &v in &old_sub {
            objc_msgSend(v as *mut c_void, did_move_win, 0, 0, 0, 0);
        }
    }

    if !new_view.is_null() {
        let new_ptr = new_view as usize;
        {
            let mut st = store().lock().unwrap();
            let kind = kind_for_objc_view(new_view);
            st.views.entry(new_ptr).or_insert_with(|| ViewState::new(kind, frame));
        }
        let new_sub = collect_view_subtree(new_ptr);
        for &v in &new_sub {
            objc_msgSend(v as *mut c_void, will_move_win, win as usize, 0, 0, 0);
        }
        {
            let mut st = store().lock().unwrap();
            for &v in &new_sub {
                if let Some(vs) = st.views.get_mut(&v) {
                    vs.window = win as usize;
                }
            }
            if let Some(vs) = st.views.get_mut(&new_ptr) {
                vs.superview = 0;
                vs.frame = frame;
                if let Some(ref mut layer) = vs.layer {
                    layer.frame = CGRect::new(0.0, 0.0, frame.size.width, frame.size.height);
                }
            }
        }
        for &v in &new_sub {
            objc_msgSend(v as *mut c_void, did_move_win, 0, 0, 0, 0);
        }
    }
}

fn invoke_resize_subviews_with_old_size(view: *mut c_void, old_w: f64, old_h: f64) {
    let cls = object_getClass(view as *const c_void);
    if cls.is_null() {
        return;
    }
    let sel = intern_sel("resizeSubviewsWithOldSize:");
    let imp = class_getMethodImplementation(cls, sel);
    if !imp.is_null() {
        let f: extern "C" fn(*mut c_void, *const c_char, f64, f64) = unsafe { std::mem::transmute(imp) };
        f(view, sel, old_w, old_h);
    }
}

pub fn set_view_frame(view: *mut c_void, frame: CGRect) {
    if view.is_null() { return; }
    const NS_VIEW_WIDTH_SIZABLE: usize = 2;
    const NS_VIEW_HEIGHT_SIZABLE: usize = 16;

    let (old_size, size_changed, posts_frame, resizable_children) = {
        let mut st = store().lock().unwrap();
        let v = st.views.entry(view as usize).or_insert_with(|| ViewState::new(ViewKind::Plain, frame));
        let old = v.frame.size;
        let changed = (old.width - frame.size.width).abs() > 1e-6
            || (old.height - frame.size.height).abs() > 1e-6;
        v.frame = frame;
        if let Some(ref mut layer) = v.layer {
            layer.frame = CGRect::new(0.0, 0.0, frame.size.width, frame.size.height);
        }
        let posts = v.posts_frame_changed_notifications;
        let sub_ids = if changed { v.subviews.clone() } else { Vec::new() };
        let mut children = Vec::new();
        for sid in sub_ids {
            if let Some(sv) = st.views.get(&sid) {
                if (sv.autoresizing_mask & (NS_VIEW_WIDTH_SIZABLE | NS_VIEW_HEIGHT_SIZABLE)) != 0 {
                    children.push((sid, sv.frame, sv.autoresizing_mask));
                }
            }
        }
        (old, changed, posts, children)
    };
    if size_changed {
        let depth = FRAME_NOTIFY_DEPTH.with(|d| d.get());
        if depth < 8 {
            FRAME_NOTIFY_DEPTH.with(|d| d.set(depth + 1));
            let dw = frame.size.width - old_size.width;
            let dh = frame.size.height - old_size.height;
            for (sid, sframe, mask) in resizable_children {
                let nw = if (mask & NS_VIEW_WIDTH_SIZABLE) != 0 {
                    (sframe.size.width + dw).max(0.0)
                } else {
                    sframe.size.width
                };
                let nh = if (mask & NS_VIEW_HEIGHT_SIZABLE) != 0 {
                    (sframe.size.height + dh).max(0.0)
                } else {
                    sframe.size.height
                };
                set_view_frame(
                    sid as *mut c_void,
                    CGRect::new(sframe.origin.x, sframe.origin.y, nw, nh),
                );
            }
            if posts_frame {
                post_notification("NSViewFrameDidChangeNotification", view);
            }
            invoke_resize_subviews_with_old_size(view, old_size.width, old_size.height);
            objc_msgSend(view, intern_sel("layout"), 0, 0, 0, 0);
            FRAME_NOTIFY_DEPTH.with(|d| d.set(depth));
        }
    }
}

fn view_add_subview_positioned(
    parent: *mut c_void,
    child: *mut c_void,
    positioned: isize,
    relative_to: *mut c_void,
) {
    if parent.is_null() || child.is_null() || parent == child {
        return;
    }
    let p_ptr = parent as usize;
    let c_ptr = child as usize;
    {
        let mut st = store().lock().unwrap();
        let p_kind = kind_for_objc_view(parent);
        let c_kind = kind_for_objc_view(child);
        st.views.entry(p_ptr).or_insert_with(|| ViewState::new(p_kind, CGRect::new(0.0, 0.0, 800.0, 600.0)));
        st.views.entry(c_ptr).or_insert_with(|| ViewState::new(c_kind, CGRect::new(0.0, 0.0, 100.0, 32.0)));
    }

    let target_win = resolve_window_for_view(p_ptr);
    let subtree = collect_view_subtree(c_ptr);
    let will_move_sv = intern_sel("viewWillMoveToSuperview:");
    let will_move_win = intern_sel("viewWillMoveToWindow:");
    let did_move_sv = intern_sel("viewDidMoveToSuperview");
    let did_move_win = intern_sel("viewDidMoveToWindow");
    let did_add_sub = intern_sel("didAddSubview:");

    // 1. viewWillMoveToSuperview:
    objc_msgSend(child, will_move_sv, p_ptr, 0, 0, 0);
    // 2. viewWillMoveToWindow: on entire child subtree
    for &v in &subtree {
        objc_msgSend(v as *mut c_void, will_move_win, target_win as usize, 0, 0, 0);
    }
    // 3. Attach child + recursively set window (retain child while owned by superview)
    retain_objc(c_ptr);
    let had_old_superview = {
        let mut st = store().lock().unwrap();
        let old_sv = st.views.get(&c_ptr).map(|c| c.superview).unwrap_or(0);
        let mut removed_from_existing = false;
        if old_sv != 0 && old_sv != p_ptr {
            if let Some(old_p) = st.views.get_mut(&old_sv) {
                let before = old_p.subviews.len();
                old_p.subviews.retain(|&x| x != c_ptr);
                removed_from_existing = old_p.subviews.len() < before;
            }
        }
        if let Some(p) = st.views.get_mut(&p_ptr) {
            let before = p.subviews.len();
            p.subviews.retain(|&x| x != c_ptr);
            if p.subviews.len() < before {
                removed_from_existing = true;
            }
            if !relative_to.is_null() {
                if let Some(idx) = p.subviews.iter().position(|&x| x == relative_to as usize) {
                    let insert_at = if positioned < 0 { idx } else { (idx + 1).min(p.subviews.len()) };
                    p.subviews.insert(insert_at, c_ptr);
                } else {
                    p.subviews.push(c_ptr);
                }
            } else {
                p.subviews.push(c_ptr);
            }
        }
        if let Some(c) = st.views.get_mut(&c_ptr) {
            c.superview = p_ptr;
        }
        for &v in &subtree {
            if let Some(vs) = st.views.get_mut(&v) {
                vs.window = target_win as usize;
            }
        }
        removed_from_existing
    };
    if had_old_superview {
        release_objc(c_ptr);
    }
    // 4. viewDidMoveToSuperview
    objc_msgSend(child, did_move_sv, 0, 0, 0, 0);
    // 5. viewDidMoveToWindow on entire child subtree
    for &v in &subtree {
        objc_msgSend(v as *mut c_void, did_move_win, 0, 0, 0, 0);
    }
    // 6. didAddSubview: on parent
    objc_msgSend(parent, did_add_sub, c_ptr, 0, 0, 0);
}

pub fn view_add_subview(parent: *mut c_void, child: *mut c_void) {
    view_add_subview_positioned(parent, child, 1, std::ptr::null_mut());
}

fn view_remove_from_superview_impl(child: *mut c_void) {
    if child.is_null() {
        return;
    }
    let c_ptr = child as usize;
    let old_sv = store().lock().unwrap().views.get(&c_ptr).map(|c| c.superview).unwrap_or(0);
    if old_sv == 0 {
        return;
    }
    let old_win = resolve_window_for_view(c_ptr);
    let subtree = collect_view_subtree(c_ptr);

    objc_msgSend(old_sv as *mut c_void, intern_sel("willRemoveSubview:"), c_ptr, 0, 0, 0);
    objc_msgSend(child, intern_sel("viewWillMoveToSuperview:"), 0, 0, 0, 0);
    if !old_win.is_null() {
        let will_move_win = intern_sel("viewWillMoveToWindow:");
        for &v in &subtree {
            objc_msgSend(v as *mut c_void, will_move_win, 0, 0, 0, 0);
        }
    }
    let was_removed = {
        let mut st = store().lock().unwrap();
        let mut removed = false;
        if let Some(p) = st.views.get_mut(&old_sv) {
            let before = p.subviews.len();
            p.subviews.retain(|&x| x != c_ptr);
            removed = p.subviews.len() < before;
        }
        if let Some(c) = st.views.get_mut(&c_ptr) {
            c.superview = 0;
        }
        for &v in &subtree {
            if let Some(vs) = st.views.get_mut(&v) {
                vs.window = 0;
            }
        }
        removed
    };
    objc_msgSend(child, intern_sel("viewDidMoveToSuperview"), 0, 0, 0, 0);
    if !old_win.is_null() {
        let did_move_win = intern_sel("viewDidMoveToWindow");
        for &v in &subtree {
            objc_msgSend(v as *mut c_void, did_move_win, 0, 0, 0, 0);
        }
    }
    if was_removed {
        release_objc(c_ptr);
    }
}

fn kind_for_objc_view(obj: *mut c_void) -> ViewKind {
    let cls = object_getClass(obj as *const c_void);
    if cls.is_null() { return ViewKind::Plain; }
    let name = unsafe { (*cls).name.as_str() };
    match name {
        "NSTextField" => ViewKind::TextField,
        "NSButton" => ViewKind::Button,
        "NSBox" => ViewKind::Box,
        "NSScrollView" => ViewKind::ScrollView,
        _ => ViewKind::Plain,
    }
}

fn read_rect_arg_or_default(default: CGRect) -> CGRect {
    let r = obuntu_abi_objc::dispatch::msg_rect_arg();
    // An app's own frame is taken as it is: views often start empty.
    if obuntu_abi_objc::dispatch::msg_from_app() && r.iter().all(|v| v.is_finite()) {
        return CGRect::new(r[0], r[1], r[2].max(0.0), r[3].max(0.0));
    }
    if r[2].is_finite() && r[3].is_finite() && r[2] > 0.0 && r[3] > 0.0 && r[2] <= 8192.0 && r[3] <= 8192.0 {
        CGRect::new(
            if r[0].is_finite() { r[0] } else { 0.0 },
            if r[1].is_finite() { r[1] } else { 0.0 },
            r[2],
            r[3],
        )
    } else {
        default
    }
}

extern "C" fn responder_init_coder(obj: *mut c_void, _: *const c_char, _coder: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    obj
}

extern "C" fn view_init_coder(obj: *mut c_void, _: *const c_char, _coder: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let kind = kind_for_objc_view(obj);
    store()
        .lock()
        .unwrap()
        .views
        .entry(obj as usize)
        .or_insert_with(|| ViewState::new(kind, CGRect::new(0.0, 0.0, 200.0, 40.0)));
    obj
}

extern "C" fn view_init(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let kind = kind_for_objc_view(obj);
    let rect = read_rect_arg_or_default(CGRect::new(0.0, 0.0, 200.0, 40.0));
    store().lock().unwrap().views.entry(obj as usize).or_insert_with(|| ViewState::new(kind, rect));
    obj
}

extern "C" fn view_bounds_stret(sret: *mut c_void, obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize) -> *mut c_void {
    let r = store()
        .lock()
        .unwrap()
        .views
        .get(&(obj as usize))
        .map(|v| {
            if let Some(b) = v.bounds {
                [b.origin.x, b.origin.y, b.size.width.max(1.0), b.size.height.max(1.0)]
            } else {
                [0.0, 0.0, v.frame.size.width.max(1.0), v.frame.size.height.max(1.0)]
            }
        })
        .unwrap_or([0.0, 0.0, 1280.0, 720.0]);
    if !sret.is_null() {
        unsafe { std::ptr::copy_nonoverlapping(r.as_ptr(), sret as *mut f64, 4); }
    }
    sret
}

extern "C" fn view_frame_stret(sret: *mut c_void, obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize) -> *mut c_void {
    let r = store()
        .lock()
        .unwrap()
        .views
        .get(&(obj as usize))
        .map(|v| [v.frame.origin.x, v.frame.origin.y, v.frame.size.width.max(1.0), v.frame.size.height.max(1.0)])
        .unwrap_or([0.0, 0.0, 1280.0, 720.0]);
    if !sret.is_null() {
        unsafe { std::ptr::copy_nonoverlapping(r.as_ptr(), sret as *mut f64, 4); }
    }
    sret
}

fn view_window_origin(view: usize) -> (f64, f64) {
    if view == 0 {
        return (0.0, 0.0);
    }
    let st = store().lock().unwrap();
    let mut cur = view;
    let mut ox = 0.0;
    let mut oy = 0.0;
    for _ in 0..64 {
        let Some(v) = st.views.get(&cur) else { break; };
        if v.superview == 0 {
            break;
        }
        ox += v.frame.origin.x;
        oy += v.frame.origin.y;
        cur = v.superview;
    }
    (ox, oy)
}

fn view_bounds_rect(view: usize) -> CGRect {
    store()
        .lock()
        .unwrap()
        .views
        .get(&view)
        .map(|v| {
            if let Some(b) = v.bounds {
                CGRect::new(b.origin.x, b.origin.y, b.size.width.max(1.0), b.size.height.max(1.0))
            } else {
                CGRect::new(0.0, 0.0, v.frame.size.width.max(1.0), v.frame.size.height.max(1.0))
            }
        })
        .unwrap_or_else(|| CGRect::new(0.0, 0.0, 1280.0, 720.0))
}

fn sanitize_convert_rect(r: CGRect, fallback: CGRect) -> CGRect {
    if r.origin.x.is_finite()
        && r.origin.y.is_finite()
        && r.size.width.is_finite()
        && r.size.height.is_finite()
        && r.origin.x.abs() <= 32768.0
        && r.origin.y.abs() <= 32768.0
        && r.size.width > 0.0
        && r.size.height > 0.0
        && r.size.width <= 16384.0
        && r.size.height <= 16384.0
    {
        r
    } else {
        fallback
    }
}

fn backing_scale_for_view(obj: *mut c_void) -> f64 {
    let win = resolve_window_for_view(obj as usize);
    if !win.is_null() {
        let cls = object_getClass(win as *const c_void);
        if !cls.is_null() {
            let sel = intern_sel("backingScaleFactor");
            let imp = class_getMethodImplementation(cls, sel);
            if !imp.is_null() {
                let f: extern "C" fn(*mut c_void, *const c_char) -> f64 = unsafe { std::mem::transmute(imp) };
                let s = f(win, sel);
                if s.is_finite() && s > 0.0 {
                    return s;
                }
            }
        }
    }
    1.0
}

extern "C" fn view_convert_rect_to_view(
    obj: *mut c_void,
    _: *const c_char,
    rect: CGRect,
    to_view: *mut c_void,
) -> CGRect {
    let r = sanitize_convert_rect(rect, view_bounds_rect(obj as usize));
    let (wx, wy) = view_window_origin(obj as usize);
    let (tx, ty) = if to_view.is_null() {
        (0.0, 0.0)
    } else {
        view_window_origin(to_view as usize)
    };
    CGRect::new(r.origin.x + wx - tx, r.origin.y + wy - ty, r.size.width, r.size.height)
}

extern "C" fn view_convert_rect_from_view(
    obj: *mut c_void,
    _: *const c_char,
    rect: CGRect,
    from_view: *mut c_void,
) -> CGRect {
    let fallback = if !from_view.is_null() {
        view_bounds_rect(from_view as usize)
    } else {
        view_bounds_rect(obj as usize)
    };
    let r = sanitize_convert_rect(rect, fallback);
    let (wx, wy) = view_window_origin(obj as usize);
    let (fx, fy) = if from_view.is_null() {
        (0.0, 0.0)
    } else {
        view_window_origin(from_view as usize)
    };
    CGRect::new(r.origin.x + fx - wx, r.origin.y + fy - wy, r.size.width, r.size.height)
}

extern "C" fn view_convert_point_to_view(
    obj: *mut c_void,
    _: *const c_char,
    pt: CGPoint,
    to_view: *mut c_void,
) -> CGPoint {
    let x = if pt.x.is_finite() { pt.x } else { 0.0 };
    let y = if pt.y.is_finite() { pt.y } else { 0.0 };
    let (wx, wy) = view_window_origin(obj as usize);
    let (tx, ty) = if to_view.is_null() {
        (0.0, 0.0)
    } else {
        view_window_origin(to_view as usize)
    };
    CGPoint { x: x + wx - tx, y: y + wy - ty }
}

extern "C" fn view_convert_point_from_view(
    obj: *mut c_void,
    _: *const c_char,
    pt: CGPoint,
    from_view: *mut c_void,
) -> CGPoint {
    let x = if pt.x.is_finite() { pt.x } else { 0.0 };
    let y = if pt.y.is_finite() { pt.y } else { 0.0 };
    let (wx, wy) = view_window_origin(obj as usize);
    let (fx, fy) = if from_view.is_null() {
        (0.0, 0.0)
    } else {
        view_window_origin(from_view as usize)
    };
    CGPoint { x: x + fx - wx, y: y + fy - wy }
}

extern "C" fn view_convert_rect_to_backing(
    obj: *mut c_void,
    _: *const c_char,
    rect: CGRect,
) -> CGRect {
    let r = sanitize_convert_rect(rect, view_bounds_rect(obj as usize));
    let scale = backing_scale_for_view(obj);
    CGRect::new(r.origin.x * scale, r.origin.y * scale, r.size.width * scale, r.size.height * scale)
}

extern "C" fn view_convert_rect_from_backing(
    obj: *mut c_void,
    _: *const c_char,
    rect: CGRect,
) -> CGRect {
    let r = sanitize_convert_rect(rect, view_bounds_rect(obj as usize));
    let scale = backing_scale_for_view(obj);
    CGRect::new(r.origin.x / scale, r.origin.y / scale, r.size.width / scale, r.size.height / scale)
}

extern "C" fn view_convert_size_to_backing(
    obj: *mut c_void,
    _: *const c_char,
    w: f64,
    h: f64,
) -> CGSize {
    let scale = backing_scale_for_view(obj);
    let (fw, fh) = if w.is_finite() && h.is_finite() && w > 0.0 && h > 0.0 {
        (w, h)
    } else {
        let b = view_bounds_rect(obj as usize);
        (b.size.width, b.size.height)
    };
    CGSize { width: fw * scale, height: fh * scale }
}

extern "C" fn view_convert_size_from_backing(
    obj: *mut c_void,
    _: *const c_char,
    w: f64,
    h: f64,
) -> CGSize {
    let scale = backing_scale_for_view(obj);
    let (fw, fh) = if w.is_finite() && h.is_finite() && w > 0.0 && h > 0.0 {
        (w, h)
    } else {
        let b = view_bounds_rect(obj as usize);
        (b.size.width, b.size.height)
    };
    CGSize { width: fw / scale, height: fh / scale }
}

extern "C" fn view_sort_subviews(
    obj: *mut c_void,
    _: *const c_char,
    compare_fn: *const c_void,
    context: *mut c_void,
) {
    if obj.is_null() || compare_fn.is_null() {
        return;
    }
    let mut subs = {
        store()
            .lock()
            .unwrap()
            .views
            .get(&(obj as usize))
            .map(|v| v.subviews.clone())
            .unwrap_or_default()
    };
    if subs.len() > 1 {
        let cmp: extern "C" fn(*mut c_void, *mut c_void, *mut c_void) -> isize =
            unsafe { std::mem::transmute(compare_fn) };
        subs.sort_by(|&a, &b| {
            let ord = cmp(a as *mut c_void, b as *mut c_void, context);
            if ord < 0 {
                std::cmp::Ordering::Less
            } else if ord > 0 {
                std::cmp::Ordering::Greater
            } else {
                std::cmp::Ordering::Equal
            }
        });
        if let Some(v) = store().lock().unwrap().views.get_mut(&(obj as usize)) {
            v.subviews = subs;
        }
    }
}

extern "C" fn view_set_autoresizing_mask(obj: *mut c_void, _: *const c_char, mask: usize) {
    if let Some(v) = store().lock().unwrap().views.get_mut(&(obj as usize)) {
        v.autoresizing_mask = mask;
    }
}

extern "C" fn view_autoresizing_mask(obj: *mut c_void, _: *const c_char) -> usize {
    store().lock().unwrap().views.get(&(obj as usize)).map(|v| v.autoresizing_mask).unwrap_or(0)
}

extern "C" fn view_set_clips_to_bounds(obj: *mut c_void, _: *const c_char, flag: usize) {
    if let Some(v) = store().lock().unwrap().views.get_mut(&(obj as usize)) {
        v.clips_to_bounds = flag != 0;
    }
}

extern "C" fn view_clips_to_bounds(obj: *mut c_void, _: *const c_char) -> usize {
    usize::from(store().lock().unwrap().views.get(&(obj as usize)).map(|v| v.clips_to_bounds).unwrap_or(false))
}

extern "C" fn view_add_tracking_area(obj: *mut c_void, _: *const c_char, ta: usize) {
    if ta == 0 { return; }
    let mut st = store().lock().unwrap();
    let v = st.views.entry(obj as usize).or_insert_with(|| ViewState::new(ViewKind::Plain, CGRect::new(0.0, 0.0, 200.0, 40.0)));
    if !v.tracking_areas.contains(&ta) {
        v.tracking_areas.push(ta);
    }
}

extern "C" fn view_remove_tracking_area(obj: *mut c_void, _: *const c_char, ta: usize) {
    if let Some(v) = store().lock().unwrap().views.get_mut(&(obj as usize)) {
        v.tracking_areas.retain(|&x| x != ta);
    }
}

extern "C" fn view_tracking_areas(obj: *mut c_void, _: *const c_char) -> *mut c_void {
    let areas: Vec<*mut c_void> = store()
        .lock()
        .unwrap()
        .views
        .get(&(obj as usize))
        .map(|v| v.tracking_areas.iter().map(|&a| a as *mut c_void).collect())
        .unwrap_or_default();
    init_foundation_classes();
    nsarray_from_vec(areas)
}

/// The strings of an `NSArray` of strings.
pub fn string_array(arr: *mut c_void) -> Vec<String> {
    let mut types = Vec::new();
    if !arr.is_null() {
        let count = objc_msgSend(arr, intern_sel("count"), 0, 0, 0, 0) as usize;
        let obj_at = intern_sel("objectAtIndex:");
        for i in 0..count {
            let item = objc_msgSend(arr, obj_at, i, 0, 0, 0);
            let s = extract_string(item);
            if !s.is_empty() {
                types.push(s);
            }
        }
    }
    types
}

/// Sends `sel` to `root` and every view under it that implements it, parents first.
pub fn send_to_subtree(root: usize, sel: &str) {
    if root == 0 {
        return;
    }
    let (sel, responds) = (intern_sel(sel), intern_sel("respondsToSelector:"));
    let subviews = intern_sel("subviews");
    let mut stack = vec![root as *mut c_void];
    while let Some(v) = stack.pop() {
        if !objc_msgSend(v, responds, sel as usize, 0, 0, 0).is_null() {
            objc_msgSend(v, sel, 0, 0, 0, 0);
        }
        let subs = objc_msgSend(v, subviews, 0, 0, 0, 0);
        if !subs.is_null() {
            let n = objc_msgSend(subs, intern_sel("count"), 0, 0, 0, 0) as usize;
            for i in (0..n).rev() {
                stack.push(objc_msgSend(subs, intern_sel("objectAtIndex:"), i, 0, 0, 0));
            }
        }
    }
}

extern "C" fn view_in_live_resize(obj: *mut c_void, _: *const c_char) -> bool {
    let win = objc_msgSend(obj, intern_sel("window"), 0, 0, 0, 0);
    crate::window::window_in_live_resize(win as usize)
}

extern "C" fn view_register_dragged_types(obj: *mut c_void, _: *const c_char, arr: *mut c_void) {
    let types = string_array(arr);
    let mut st = store().lock().unwrap();
    let v = st.views.entry(obj as usize).or_insert_with(|| ViewState::new(ViewKind::Plain, CGRect::new(0.0, 0.0, 200.0, 40.0)));
    v.dragged_types = types;
}

extern "C" fn view_unregister_dragged_types(obj: *mut c_void, _: *const c_char) {
    if let Some(v) = store().lock().unwrap().views.get_mut(&(obj as usize)) {
        v.dragged_types.clear();
    }
}

extern "C" fn view_set_next_key_view(obj: *mut c_void, _: *const c_char, next: usize) {
    let mut st = store().lock().unwrap();
    let v = st.views.entry(obj as usize).or_insert_with(|| ViewState::new(ViewKind::Plain, CGRect::new(0.0, 0.0, 200.0, 40.0)));
    v.next_key_view = next;
}

extern "C" fn view_next_key_view(obj: *mut c_void, _: *const c_char) -> *mut c_void {
    store().lock().unwrap().views.get(&(obj as usize)).map(|v| v.next_key_view).unwrap_or(0) as *mut c_void
}

extern "C" fn view_set_allowed_touch_types(obj: *mut c_void, _: *const c_char, mask: usize) {
    let mut st = store().lock().unwrap();
    let v = st.views.entry(obj as usize).or_insert_with(|| ViewState::new(ViewKind::Plain, CGRect::new(0.0, 0.0, 200.0, 40.0)));
    v.allowed_touch_types = mask;
}

extern "C" fn view_allowed_touch_types(obj: *mut c_void, _: *const c_char) -> usize {
    store().lock().unwrap().views.get(&(obj as usize)).map(|v| v.allowed_touch_types).unwrap_or(0)
}

extern "C" fn view_set_frame_imp(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let cur = store()
        .lock()
        .unwrap()
        .views
        .get(&(obj as usize))
        .map(|v| v.frame)
        .unwrap_or_else(|| CGRect::new(0.0, 0.0, 200.0, 40.0));
    let rect = read_rect_arg_or_default(cur);
    set_view_frame(obj, rect);
    std::ptr::null_mut()
}

extern "C" fn view_set_frame_size_imp(obj: *mut c_void, _: *const c_char, w: f64, h: f64) {
    if obj.is_null() || !w.is_finite() || !h.is_finite() {
        return;
    }
    let origin = store()
        .lock()
        .unwrap()
        .views
        .get(&(obj as usize))
        .map(|v| v.frame.origin)
        .unwrap_or(obuntu_bridge_cg::CGPoint { x: 0.0, y: 0.0 });
    set_view_frame(obj, CGRect::new(origin.x, origin.y, w.max(0.0), h.max(0.0)));
}

extern "C" fn view_set_bounds_imp(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    if obj.is_null() {
        return std::ptr::null_mut();
    }
    let rect = read_rect_arg_or_default(CGRect::new(0.0, 0.0, 200.0, 40.0));
    let post = {
        let mut st = store().lock().unwrap();
        let v = st.views.entry(obj as usize).or_insert_with(|| ViewState::new(ViewKind::Plain, rect));
        v.bounds = Some(rect);
        v.posts_bounds_changed_notifications
    };
    if post {
        post_notification("NSViewBoundsDidChangeNotification", obj);
    }
    std::ptr::null_mut()
}

extern "C" fn view_add_subview_imp(obj: *mut c_void, _: *const c_char, sub: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    view_add_subview(obj, sub as *mut c_void);
    std::ptr::null_mut()
}

extern "C" fn view_add_subview_pos_imp(obj: *mut c_void, _: *const c_char, sub: usize, pos: usize, rel: usize, _: usize) -> *mut c_void {
    view_add_subview_positioned(obj, sub as *mut c_void, pos as isize, rel as *mut c_void);
    std::ptr::null_mut()
}

extern "C" fn view_remove_from_superview_imp(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    view_remove_from_superview_impl(obj);
    std::ptr::null_mut()
}

extern "C" fn view_subviews_imp(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let subs: Vec<*mut c_void> = store()
        .lock()
        .unwrap()
        .views
        .get(&(obj as usize))
        .map(|v| v.subviews.iter().map(|&s| s as *mut c_void).collect())
        .unwrap_or_default();
    init_foundation_classes();
    nsarray_from_vec(subs)
}

extern "C" fn view_is_hidden(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let h = store().lock().unwrap().views.get(&(obj as usize)).map(|v| v.hidden).unwrap_or(false);
    usize::from(h) as *mut c_void
}

extern "C" fn view_is_hidden_or_has_hidden_ancestor(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let st = store().lock().unwrap();
    let mut cur = obj as usize;
    for _ in 0..64 {
        let Some(v) = st.views.get(&cur) else { break; };
        if v.hidden {
            return 1usize as *mut c_void;
        }
        if v.superview == 0 {
            break;
        }
        cur = v.superview;
    }
    std::ptr::null_mut()
}

extern "C" fn view_posts_frame_changed(obj: *mut c_void, _: *const c_char) -> usize {
    usize::from(
        store()
            .lock()
            .unwrap()
            .views
            .get(&(obj as usize))
            .map(|v| v.posts_frame_changed_notifications)
            .unwrap_or(true),
    )
}

extern "C" fn view_set_posts_frame_changed(obj: *mut c_void, _: *const c_char, flag: usize) {
    if let Some(v) = store().lock().unwrap().views.get_mut(&(obj as usize)) {
        v.posts_frame_changed_notifications = flag != 0;
    }
}

extern "C" fn view_posts_bounds_changed(obj: *mut c_void, _: *const c_char) -> usize {
    usize::from(
        store()
            .lock()
            .unwrap()
            .views
            .get(&(obj as usize))
            .map(|v| v.posts_bounds_changed_notifications)
            .unwrap_or(false),
    )
}

extern "C" fn view_set_posts_bounds_changed(obj: *mut c_void, _: *const c_char, flag: usize) {
    if let Some(v) = store().lock().unwrap().views.get_mut(&(obj as usize)) {
        v.posts_bounds_changed_notifications = flag != 0;
    }
}

extern "C" fn view_noop(_: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    std::ptr::null_mut()
}

extern "C" fn view_resize_subviews_noop(_: *mut c_void, _: *const c_char, _: f64, _: f64) {}

extern "C" fn view_wants_update_layer(_: *mut c_void, _: *const c_char) -> usize { 0 }

extern "C" fn view_effective_appearance(_: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    crate::extra_classes::current_appearance()
}

extern "C" fn view_set_needs_display(obj: *mut c_void, _: *const c_char, flag: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    if let Some(v) = store().lock().unwrap().views.get_mut(&(obj as usize)) { v.needs_display = flag & 0xff != 0; }
    if flag & 0xff != 0 {
        mark_window_of_view_dirty(obj as usize);
    }
    std::ptr::null_mut()
}

/// Schedules a redraw of the window that shows `view` (the window whose content view is
/// the root of the view's superview chain).
pub fn mark_window_of_view_dirty(view: usize) {
    let mut root = view;
    {
        let st = store().lock().unwrap();
        for _ in 0..256 {
            match st.views.get(&root).map(|v| v.superview) {
                Some(sup) if sup != 0 => root = sup,
                _ => break,
            }
        }
    }
    if let Ok(mut wins) = crate::window::windows().lock() {
        for ws in wins.values_mut() {
            if ws.content_view == root {
                ws.dirty = true;
            }
        }
    }
}

extern "C" fn view_set_hidden(obj: *mut c_void, _: *const c_char, flag: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    if let Some(v) = store().lock().unwrap().views.get_mut(&(obj as usize)) { v.hidden = flag != 0; }
    std::ptr::null_mut()
}

extern "C" fn view_set_wants_layer(obj: *mut c_void, _: *const c_char, flag: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let want = flag != 0;
    let need_backing = {
        let mut st = store().lock().unwrap();
        let v = st.views.entry(obj as usize).or_insert_with(|| ViewState::new(ViewKind::Plain, CGRect::new(0.0, 0.0, 1280.0, 720.0)));
        v.wants_layer = want;
        if v.wants_layer && v.layer.is_none() {
            v.layer = Some(CALayer::new(CGRect::new(0.0, 0.0, v.frame.size.width, v.frame.size.height)));
        }
        want && v.objc_layer == 0
    };
    if need_backing && !obj.is_null() {
        let l = obuntu_abi_objc::runtime::objc_msgSend(obj, intern_sel("makeBackingLayer"), 0, 0, 0, 0);
        if !l.is_null() {
            retain_objc(l as usize);
            let old_layer = {
                let mut st = store().lock().unwrap();
                if let Some(v) = st.views.get_mut(&(obj as usize)) {
                    std::mem::replace(&mut v.objc_layer, l as usize)
                } else {
                    0
                }
            };
            release_objc(old_layer);
        }
    }
    std::ptr::null_mut()
}

extern "C" fn view_wants_layer(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let want = store().lock().unwrap().views.get(&(obj as usize)).map(|v| v.wants_layer).unwrap_or(false);
    usize::from(want) as *mut c_void
}

extern "C" fn view_set_layer(obj: *mut c_void, _: *const c_char, layer: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    retain_objc(layer);
    let old_layer = {
        let mut st = store().lock().unwrap();
        let v = st.views.entry(obj as usize).or_insert_with(|| ViewState::new(ViewKind::Plain, CGRect::new(0.0, 0.0, 1280.0, 720.0)));
        std::mem::replace(&mut v.objc_layer, layer)
    };
    release_objc(old_layer);
    std::ptr::null_mut()
}

extern "C" fn view_layer(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    store().lock().unwrap().views.get(&(obj as usize)).map(|v| v.objc_layer).unwrap_or(0) as *mut c_void
}

extern "C" fn view_make_backing_layer(_: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let cls = objc_getClass(b"CALayer\0".as_ptr() as *const c_char);
    if !cls.is_null() {
        obuntu_abi_objc::runtime::objc_alloc_init(cls)
    } else {
        std::ptr::null_mut()
    }
}

extern "C" fn view_superview(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    store().lock().unwrap().views.get(&(obj as usize)).map(|v| v.superview).unwrap_or(0) as *mut c_void
}

extern "C" fn view_window(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    resolve_window_for_view(obj as usize)
}

extern "C" fn view_set_string_or_title(obj: *mut c_void, _: *const c_char, s: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let text = extract_string(s as *const c_void);
    let mut st = store().lock().unwrap();
    st.views
        .entry(obj as usize)
        .or_insert_with(|| ViewState::new(ViewKind::Plain, CGRect::new(0.0, 0.0, 120.0, 32.0)))
        .text = text;
    std::ptr::null_mut()
}

extern "C" fn view_string_or_title(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let s = store().lock().unwrap().views.get(&(obj as usize)).map(|v| v.text.clone()).unwrap_or_default();
    init_foundation_classes();
    nsstring_from_str(&s)
}

extern "C" fn control_set_enabled(obj: *mut c_void, _: *const c_char, flag: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let mut st = store().lock().unwrap();
    st.views
        .entry(obj as usize)
        .or_insert_with(|| ViewState::new(ViewKind::Plain, CGRect::new(0.0, 0.0, 120.0, 32.0)))
        .enabled = flag != 0;
    std::ptr::null_mut()
}

extern "C" fn control_is_enabled(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let en = store().lock().unwrap().views.get(&(obj as usize)).map(|v| v.enabled).unwrap_or(true);
    usize::from(en) as *mut c_void
}

extern "C" fn control_set_target(obj: *mut c_void, _: *const c_char, target: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let mut st = store().lock().unwrap();
    st.views
        .entry(obj as usize)
        .or_insert_with(|| ViewState::new(ViewKind::Plain, CGRect::new(0.0, 0.0, 120.0, 32.0)))
        .target = target;
    std::ptr::null_mut()
}

extern "C" fn control_target(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    store().lock().unwrap().views.get(&(obj as usize)).map(|v| v.target).unwrap_or(0) as *mut c_void
}

extern "C" fn control_set_action(obj: *mut c_void, _: *const c_char, action: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let mut st = store().lock().unwrap();
    st.views
        .entry(obj as usize)
        .or_insert_with(|| ViewState::new(ViewKind::Plain, CGRect::new(0.0, 0.0, 120.0, 32.0)))
        .action_sel = action;
    std::ptr::null_mut()
}

extern "C" fn control_action(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    store().lock().unwrap().views.get(&(obj as usize)).map(|v| v.action_sel).unwrap_or(0) as *mut c_void
}

extern "C" fn button_set_state(obj: *mut c_void, _: *const c_char, state: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let mut st = store().lock().unwrap();
    st.views
        .entry(obj as usize)
        .or_insert_with(|| ViewState::new(ViewKind::Button, CGRect::new(0.0, 0.0, 120.0, 32.0)))
        .control_state = state as isize;
    std::ptr::null_mut()
}

extern "C" fn button_state(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    store().lock().unwrap().views.get(&(obj as usize)).map(|v| v.control_state).unwrap_or(0) as usize as *mut c_void
}

extern "C" fn button_set_type(obj: *mut c_void, _: *const c_char, btype: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let mut st = store().lock().unwrap();
    st.views
        .entry(obj as usize)
        .or_insert_with(|| ViewState::new(ViewKind::Button, CGRect::new(0.0, 0.0, 120.0, 32.0)))
        .button_type = btype;
    std::ptr::null_mut()
}

extern "C" fn button_set_bezel_style(obj: *mut c_void, _: *const c_char, style: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let mut st = store().lock().unwrap();
    st.views
        .entry(obj as usize)
        .or_insert_with(|| ViewState::new(ViewKind::Button, CGRect::new(0.0, 0.0, 120.0, 32.0)))
        .bezel_style = style;
    std::ptr::null_mut()
}

extern "C" fn button_bezel_style(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    store().lock().unwrap().views.get(&(obj as usize)).map(|v| v.bezel_style).unwrap_or(1) as *mut c_void
}

extern "C" fn view_set_font(obj: *mut c_void, _: *const c_char, font_ptr: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let mut st = store().lock().unwrap();
    if let Some(f) = st.fonts.get(&font_ptr).cloned() {
        if let Some(v) = st.views.get_mut(&(obj as usize)) {
            v.font_family = f.family;
            v.font_size = f.size;
        }
    }
    std::ptr::null_mut()
}

extern "C" fn view_set_text_color(obj: *mut c_void, _: *const c_char, col_ptr: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let mut st = store().lock().unwrap();
    if let Some(&c) = st.colors.get(&col_ptr) {
        if let Some(v) = st.views.get_mut(&(obj as usize)) { v.text_color = c; }
    }
    std::ptr::null_mut()
}

extern "C" fn view_set_bg_color(obj: *mut c_void, _: *const c_char, col_ptr: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let mut st = store().lock().unwrap();
    if let Some(&c) = st.colors.get(&col_ptr) {
        if let Some(v) = st.views.get_mut(&(obj as usize)) { v.bg_color = c; v.draws_background = true; }
    }
    std::ptr::null_mut()
}

extern "C" fn textfield_label_with_string(_cls: *mut c_void, _: *const c_char, s: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let text = extract_string(s as *const c_void);
    let field = make_text_field(&text, CGRect::new(0.0, 0.0, 260.0, 28.0));
    // Labels are neither editable nor selectable.
    obuntu_abi_foundation::props::store(field, "editable", obuntu_abi_foundation::props::Kind::Int, 0);
    obuntu_abi_foundation::props::store(field, "selectable", obuntu_abi_foundation::props::Kind::Int, 0);
    field
}

extern "C" fn button_with_title(_cls: *mut c_void, _: *const c_char, title: usize, target: usize, action: usize, _: usize) -> *mut c_void {
    let text = extract_string(title as *const c_void);
    let btn = make_button(&text, CGRect::new(0.0, 0.0, 120.0, 34.0));
    if let Some(v) = store().lock().unwrap().views.get_mut(&(btn as usize)) {
        v.target = target;
        v.action_sel = action;
    }
    btn
}

extern "C" fn button_perform_click(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let pair = store().lock().unwrap().views.get(&(obj as usize)).map(|v| (v.target, v.action_sel));
    if let Some((target, sel)) = pair {
        if target != 0 && sel != 0 {
            objc_msgSend(target as *mut c_void, sel as *const c_char, obj as usize, 0, 0, 0);
        }
    }
    std::ptr::null_mut()
}

extern "C" fn scroll_set_doc(obj: *mut c_void, _: *const c_char, doc: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let mut st = store().lock().unwrap();
    st.views.entry(obj as usize).or_insert_with(|| ViewState::new(ViewKind::ScrollView, CGRect::new(0.0, 0.0, 400.0, 300.0))).document_view = doc;
    std::ptr::null_mut()
}

/// Rust helpers for constructing AppKit controls directly.
pub fn make_text_field(text: &str, frame: CGRect) -> *mut c_void {
    let cls = objc_getClass(b"NSTextField\0".as_ptr() as *const c_char);
    let inst = class_createInstance(cls, 0);
    let mut v = ViewState::new(ViewKind::TextField, frame);
    v.text = text.to_owned();
    store().lock().unwrap().views.insert(inst as usize, v);
    inst
}

/// A plain `NSView` with `frame`.
pub fn make_view_with_frame(frame: CGRect) -> *mut c_void {
    let cls = objc_getClass(b"NSView\0".as_ptr() as *const c_char);
    let inst = class_createInstance(cls, 0);
    store().lock().unwrap().views.insert(inst as usize, ViewState::new(ViewKind::Plain, frame));
    inst
}

pub fn make_button(title: &str, frame: CGRect) -> *mut c_void {
    let cls = objc_getClass(b"NSButton\0".as_ptr() as *const c_char);
    let inst = class_createInstance(cls, 0);
    let mut v = ViewState::new(ViewKind::Button, frame);
    v.text = title.to_owned();
    store().lock().unwrap().views.insert(inst as usize, v);
    inst
}

pub fn make_box(title: &str, frame: CGRect) -> *mut c_void {
    let cls = objc_getClass(b"NSBox\0".as_ptr() as *const c_char);
    let inst = class_createInstance(cls, 0);
    let mut v = ViewState::new(ViewKind::Box, frame);
    v.text = title.to_owned();
    store().lock().unwrap().views.insert(inst as usize, v);
    inst
}

pub struct ViewClasses {
    pub responder: *const ObjcClass,
    pub view: *const ObjcClass,
    pub control: *const ObjcClass,
    pub text_field: *const ObjcClass,
    pub button: *const ObjcClass,
    pub ns_box: *const ObjcClass,
    pub scroll_view: *const ObjcClass,
    pub menu: *const ObjcClass,
    pub menu_item: *const ObjcClass,
    pub color: *const ObjcClass,
    pub font: *const ObjcClass,
    pub image: *const ObjcClass,
}

unsafe impl Send for ViewClasses {}
unsafe impl Sync for ViewClasses {}

pub fn register_view_classes() -> ViewClasses {
    let ns_obj = objc_getClass(b"NSObject\0".as_ptr() as *const c_char);
    let color = register_color_class(ns_obj);

    let (font, _font_desc) = register_font_classes(ns_obj);

    let image = register_image_classes(ns_obj);

    let menu = reg_class("NSMenu", ns_obj);
    add_method(menu, "initWithTitle:", menu_init_title as *const c_void);
    add_method(menu, "addItem:", menu_add_item as *const c_void);
    add_method(menu, "addItemWithTitle:action:keyEquivalent:", menu_add_item_with_title as *const c_void);
    add_method(menu, "insertItem:atIndex:", menu_insert_item_at_index as *const c_void);
    add_method(menu, "insertItemWithTitle:action:keyEquivalent:atIndex:", menu_insert_item_with_title_at_index as *const c_void);
    add_method(menu, "removeAllItems", menu_remove_all_items as *const c_void);
    add_method(menu, "removeItem:", menu_remove_item as *const c_void);
    add_method(menu, "removeItemAtIndex:", menu_remove_item_at_index as *const c_void);
    add_method(menu, "indexOfItem:", menu_index_of_item as *const c_void);
    add_method(menu, "indexOfItemWithTag:", menu_index_of_item_with_tag as *const c_void);
    add_method(menu, "indexOfItemWithTitle:", menu_index_of_item_with_title as *const c_void);
    add_method(menu, "indexOfItemWithTarget:andAction:", menu_index_of_item_with_target_and_action as *const c_void);
    add_method(menu, "indexOfItemWithSubmenu:", menu_index_of_item_with_submenu as *const c_void);
    add_method(menu, "supermenu", menu_supermenu as *const c_void);
    add_method(menu, "setSupermenu:", menu_set_supermenu as *const c_void);
    add_method(menu, "setDelegate:", menu_set_delegate as *const c_void);
    add_method(menu, "delegate", menu_delegate as *const c_void);
    add_method(menu, "itemArray", menu_item_array as *const c_void);
    add_method(menu, "numberOfItems", menu_number_of_items as *const c_void);
    add_method(menu, "itemAtIndex:", menu_item_at_index as *const c_void);
    add_method(menu, "itemWithTitle:", menu_item_with_title as *const c_void);
    add_method(menu, "itemWithTag:", menu_item_with_tag as *const c_void);
    add_method(menu, "title", menu_title as *const c_void);
    add_method(menu, "setTitle:", menu_set_title as *const c_void);

    let menu_item = reg_class("NSMenuItem", ns_obj);
    add_class_method(menu_item, "separatorItem", menu_item_separator as *const c_void);
    add_class_method(menu_item, "sectionHeaderWithTitle:", menu_item_section_header as *const c_void);
    add_method(menu_item, "initWithTitle:action:keyEquivalent:", menu_item_init_with_title as *const c_void);
    add_method(menu_item, "setTitle:", menu_item_set_title as *const c_void);
    add_method(menu_item, "title", menu_item_title as *const c_void);
    add_method(menu_item, "setAction:", menu_item_set_action as *const c_void);
    add_method(menu_item, "action", menu_item_action as *const c_void);
    add_method(menu_item, "setKeyEquivalent:", menu_item_set_key as *const c_void);
    add_method(menu_item, "keyEquivalent", menu_item_key as *const c_void);
    add_method(menu_item, "setTarget:", menu_item_set_target as *const c_void);
    add_method(menu_item, "target", menu_item_target as *const c_void);
    add_method(menu_item, "setEnabled:", menu_item_set_enabled as *const c_void);
    add_method(menu_item, "isEnabled", menu_item_is_enabled as *const c_void);
    add_method(menu_item, "setState:", menu_item_set_state as *const c_void);
    add_method(menu_item, "state", menu_item_state as *const c_void);
    add_method(menu_item, "setSubmenu:", menu_item_set_submenu as *const c_void);
    add_method(menu_item, "submenu", menu_item_submenu as *const c_void);
    add_method(menu_item, "hasSubmenu", menu_item_has_submenu as *const c_void);
    add_method(menu_item, "menu", menu_item_menu as *const c_void);
    add_method(menu_item, "setMenu:", menu_item_set_menu as *const c_void);
    add_method(menu_item, "isHidden", menu_item_is_hidden as *const c_void);
    add_method(menu_item, "setHidden:", menu_item_set_hidden as *const c_void);
    add_method(menu_item, "isHiddenOrHasHiddenAncestor", menu_item_is_hidden as *const c_void);
    add_method(menu_item, "setTag:", menu_item_set_tag as *const c_void);
    add_method(menu_item, "tag", menu_item_tag as *const c_void);
    add_method(menu_item, "setRepresentedObject:", menu_item_set_rep_obj as *const c_void);
    add_method(menu_item, "representedObject", menu_item_rep_obj as *const c_void);
    add_method(menu_item, "setKeyEquivalentModifierMask:", menu_item_set_mod_mask as *const c_void);
    add_method(menu_item, "keyEquivalentModifierMask", menu_item_mod_mask as *const c_void);
    add_method(menu_item, "isSeparatorItem", menu_item_is_separator as *const c_void);

    let responder = reg_class("NSResponder", ns_obj);
    add_method(responder, "initWithCoder:", responder_init_coder as *const c_void);
    add_method(responder, "nextResponder", responder_next as *const c_void);
    add_method(responder, "setNextResponder:", responder_set_next as *const c_void);
    let view = reg_class("NSView", responder);
    add_method(view, "init", view_init as *const c_void);
    add_method(view, "initWithFrame:", view_init as *const c_void);
    add_method(view, "initWithCoder:", view_init_coder as *const c_void);
    add_method(view, "setFrame:", view_set_frame_imp as *const c_void);
    add_method(view, "setFrameSize:", view_set_frame_size_imp as *const c_void);
    add_method(view, "setBounds:", view_set_bounds_imp as *const c_void);
    add_method(view, "frame", view_frame_stret as *const c_void);
    add_method(view, "bounds", view_bounds_stret as *const c_void);
    add_method(view, "visibleRect", view_bounds_stret as *const c_void);
    add_method(view, "convertRect:toView:", view_convert_rect_to_view as *const c_void);
    add_method(view, "convertRect:fromView:", view_convert_rect_from_view as *const c_void);
    add_method(view, "convertPoint:toView:", view_convert_point_to_view as *const c_void);
    add_method(view, "convertPoint:fromView:", view_convert_point_from_view as *const c_void);
    add_method(view, "convertRectToBacking:", view_convert_rect_to_backing as *const c_void);
    add_method(view, "convertRectFromBacking:", view_convert_rect_from_backing as *const c_void);
    add_method(view, "convertSizeToBacking:", view_convert_size_to_backing as *const c_void);
    add_method(view, "convertSizeFromBacking:", view_convert_size_from_backing as *const c_void);
    add_method(view, "sortSubviewsUsingFunction:context:", view_sort_subviews as *const c_void);
    add_method(view, "setAutoresizingMask:", view_set_autoresizing_mask as *const c_void);
    add_method(view, "autoresizingMask", view_autoresizing_mask as *const c_void);
    add_method(view, "setClipsToBounds:", view_set_clips_to_bounds as *const c_void);
    add_method(view, "clipsToBounds", view_clips_to_bounds as *const c_void);
    add_method(view, "addTrackingArea:", view_add_tracking_area as *const c_void);
    add_method(view, "removeTrackingArea:", view_remove_tracking_area as *const c_void);
    add_method(view, "trackingAreas", view_tracking_areas as *const c_void);
    add_method(view, "registerForDraggedTypes:", view_register_dragged_types as *const c_void);
    add_method(view, "inLiveResize", view_in_live_resize as *const c_void);
    add_method(view, "unregisterDraggedTypes", view_unregister_dragged_types as *const c_void);
    add_method(view, "setNextKeyView:", view_set_next_key_view as *const c_void);
    add_method(view, "nextKeyView", view_next_key_view as *const c_void);
    add_method(view, "setAllowedTouchTypes:", view_set_allowed_touch_types as *const c_void);
    add_method(view, "allowedTouchTypes", view_allowed_touch_types as *const c_void);
    add_method(view, "addSubview:", view_add_subview_imp as *const c_void);
    add_method(view, "addSubview:positioned:relativeTo:", view_add_subview_pos_imp as *const c_void);
    add_method(view, "removeFromSuperview", view_remove_from_superview_imp as *const c_void);
    add_method(view, "subviews", view_subviews_imp as *const c_void);
    add_method(view, "superview", view_superview as *const c_void);
    add_method(view, "window", view_window as *const c_void);
    add_method(view, "viewWillMoveToWindow:", view_noop as *const c_void);
    add_method(view, "viewDidMoveToWindow", view_noop as *const c_void);
    add_method(view, "viewWillMoveToSuperview:", view_noop as *const c_void);
    add_method(view, "viewDidMoveToSuperview", view_noop as *const c_void);
    add_method(view, "didAddSubview:", view_noop as *const c_void);
    add_method(view, "willRemoveSubview:", view_noop as *const c_void);
    add_method(view, "resizeSubviewsWithOldSize:", view_resize_subviews_noop as *const c_void);
    add_method(view, "layout", view_noop as *const c_void);
    add_method(view, "updateLayer", view_noop as *const c_void);
    add_method(view, "wantsUpdateLayer", view_wants_update_layer as *const c_void);
    add_method(view, "setNeedsDisplay:", view_set_needs_display as *const c_void);
    add_method(view, "drawRect:", crate::state::view_draw_rect_base as *const c_void);
    add_method(view, "setHidden:", view_set_hidden as *const c_void);
    add_method(view, "isHidden", view_is_hidden as *const c_void);
    add_method(view, "isHiddenOrHasHiddenAncestor", view_is_hidden_or_has_hidden_ancestor as *const c_void);
    add_method(view, "postsFrameChangedNotifications", view_posts_frame_changed as *const c_void);
    add_method(view, "setPostsFrameChangedNotifications:", view_set_posts_frame_changed as *const c_void);
    add_method(view, "postsBoundsChangedNotifications", view_posts_bounds_changed as *const c_void);
    add_method(view, "setPostsBoundsChangedNotifications:", view_set_posts_bounds_changed as *const c_void);
    add_method(view, "setWantsLayer:", view_set_wants_layer as *const c_void);
    add_method(view, "wantsLayer", view_wants_layer as *const c_void);
    add_method(view, "setLayer:", view_set_layer as *const c_void);
    add_method(view, "layer", view_layer as *const c_void);
    add_method(view, "makeBackingLayer", view_make_backing_layer as *const c_void);
    add_method(view, "effectiveAppearance", view_effective_appearance as *const c_void);
    add_method(view, "appearance", view_effective_appearance as *const c_void);
    add_method(view, "setAppearance:", view_noop as *const c_void);
    add_method(
        view,
        "displayLinkWithTarget:selector:",
        crate::extra_classes::create_display_link_for_target_selector as *const c_void,
    );

    let control = reg_class("NSControl", view);
    add_method(control, "setStringValue:", view_set_string_or_title as *const c_void);
    add_method(control, "stringValue", view_string_or_title as *const c_void);
    add_method(control, "setFont:", view_set_font as *const c_void);
    add_method(control, "setEnabled:", control_set_enabled as *const c_void);
    add_method(control, "isEnabled", control_is_enabled as *const c_void);
    add_method(control, "setTarget:", control_set_target as *const c_void);
    add_method(control, "target", control_target as *const c_void);
    add_method(control, "setAction:", control_set_action as *const c_void);
    add_method(control, "action", control_action as *const c_void);

    let text_field = reg_class("NSTextField", control);
    add_class_method(text_field, "labelWithString:", textfield_label_with_string as *const c_void);
    add_method(text_field, "setTextColor:", view_set_text_color as *const c_void);
    add_method(text_field, "setBackgroundColor:", view_set_bg_color as *const c_void);

    let button = reg_class("NSButton", control);
    add_class_method(button, "buttonWithTitle:target:action:", button_with_title as *const c_void);
    add_method(button, "setTitle:", view_set_string_or_title as *const c_void);
    add_method(button, "title", view_string_or_title as *const c_void);
    add_method(button, "setState:", button_set_state as *const c_void);
    add_method(button, "state", button_state as *const c_void);
    add_method(button, "setButtonType:", button_set_type as *const c_void);
    add_method(button, "setBezelStyle:", button_set_bezel_style as *const c_void);
    add_method(button, "bezelStyle", button_bezel_style as *const c_void);
    add_method(button, "performClick:", button_perform_click as *const c_void);

    let ns_box = reg_class("NSBox", view);
    add_method(ns_box, "setTitle:", view_set_string_or_title as *const c_void);
    add_method(ns_box, "setFillColor:", view_set_bg_color as *const c_void);

    let scroll_view = reg_class("NSScrollView", view);
    add_method(scroll_view, "setDocumentView:", scroll_set_doc as *const c_void);

    ViewClasses { responder, view, control, text_field, button, ns_box, scroll_view, menu, menu_item, color, font, image }
}
