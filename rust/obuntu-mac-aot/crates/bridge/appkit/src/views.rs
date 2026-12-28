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

extern "C-unwind" fn responder_set_next(obj: *mut c_void, _sel: *const c_char, next: *mut c_void) {
    const OBJC_ASSOCIATION_ASSIGN: usize = 0;
    obuntu_abi_objc::assoc::objc_setAssociatedObject(obj, &NEXT_RESPONDER_KEY as *const u8 as *const c_void, next, OBJC_ASSOCIATION_ASSIGN);
}

/// `-nextResponder`: the one set explicitly, else a view's superview (AppKit's default).
extern "C-unwind" fn responder_next(obj: *mut c_void, _sel: *const c_char) -> *mut c_void {
    let set = obuntu_abi_objc::assoc::objc_getAssociatedObject(obj, &NEXT_RESPONDER_KEY as *const u8 as *const c_void);
    if !set.is_null() {
        return set;
    }
    let view_cls = objc_getClass(c"NSView".as_ptr());
    if !view_cls.is_null() && obuntu_abi_objc::dispatch::objc_opt_isKindOfClass(obj, view_cls) {
        let sup = objc_msgSend(obj, intern_sel("superview"), 0, 0, 0, 0);
        // After the topmost view comes its window.
        return if sup.is_null() { resolve_window_for_view(obj as usize) } else { sup };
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

extern "C-unwind" fn menu_init_title(obj: *mut c_void, _: *const c_char, title: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let title_str = extract_string(title as *const c_void);
    store().lock().unwrap().menus.insert(obj as usize, MenuState {
        title: title_str,
        items: Vec::new(),
        delegate: 0,
        supermenu: 0,
    });
    obj
}

extern "C-unwind" fn menu_add_item(obj: *mut c_void, _: *const c_char, item: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    if item == 0 {
        return std::ptr::null_mut();
    }
    retain_objc(item);
    let mut st = store().lock().unwrap();
    st.menus.entry(obj as usize).or_default().items.push(item);
    st.menu_items.entry(item).or_default().parent_menu = obj as usize;
    std::ptr::null_mut()
}

extern "C-unwind" fn menu_insert_item_at_index(obj: *mut c_void, _: *const c_char, item: usize, idx: usize, _: usize, _: usize) -> *mut c_void {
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

extern "C-unwind" fn menu_insert_item_with_title_at_index(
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

extern "C-unwind" fn menu_add_item_with_title(obj: *mut c_void, _: *const c_char, title: usize, action: usize, key: usize, _: usize) -> *mut c_void {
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

extern "C-unwind" fn menu_remove_all_items(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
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

extern "C-unwind" fn menu_remove_item(obj: *mut c_void, _: *const c_char, item: usize, _: usize, _: usize, _: usize) -> *mut c_void {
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

extern "C-unwind" fn menu_remove_item_at_index(obj: *mut c_void, _: *const c_char, idx: usize, _: usize, _: usize, _: usize) -> *mut c_void {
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

extern "C-unwind" fn menu_index_of_item(obj: *mut c_void, _: *const c_char, item: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let st = store().lock().unwrap();
    if let Some(m) = st.menus.get(&(obj as usize)) {
        if let Some(pos) = m.items.iter().position(|&it| it == item) {
            return pos as *mut c_void;
        }
    }
    (-1isize) as usize as *mut c_void
}

extern "C-unwind" fn menu_index_of_item_with_tag(obj: *mut c_void, _: *const c_char, tag: usize, _: usize, _: usize, _: usize) -> *mut c_void {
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

extern "C-unwind" fn menu_index_of_item_with_title(obj: *mut c_void, _: *const c_char, title: usize, _: usize, _: usize, _: usize) -> *mut c_void {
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

extern "C-unwind" fn menu_index_of_item_with_target_and_action(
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

extern "C-unwind" fn menu_index_of_item_with_submenu(obj: *mut c_void, _: *const c_char, submenu: usize, _: usize, _: usize, _: usize) -> *mut c_void {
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

extern "C-unwind" fn menu_supermenu(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    store().lock().unwrap().menus.get(&(obj as usize)).map(|m| m.supermenu).unwrap_or(0) as *mut c_void
}

extern "C-unwind" fn menu_set_supermenu(obj: *mut c_void, _: *const c_char, sup: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    store().lock().unwrap().menus.entry(obj as usize).or_default().supermenu = sup;
    std::ptr::null_mut()
}

extern "C-unwind" fn menu_set_delegate(obj: *mut c_void, _: *const c_char, del: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    store().lock().unwrap().menus.entry(obj as usize).or_default().delegate = del;
    std::ptr::null_mut()
}

extern "C-unwind" fn menu_delegate(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    store().lock().unwrap().menus.get(&(obj as usize)).map(|m| m.delegate).unwrap_or(0) as *mut c_void
}

extern "C-unwind" fn menu_item_array(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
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

extern "C-unwind" fn menu_number_of_items(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    store().lock().unwrap().menus.get(&(obj as usize)).map(|m| m.items.len()).unwrap_or(0) as *mut c_void
}

extern "C-unwind" fn menu_item_at_index(obj: *mut c_void, _: *const c_char, idx: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    store()
        .lock()
        .unwrap()
        .menus
        .get(&(obj as usize))
        .and_then(|m| m.items.get(idx).copied())
        .unwrap_or(0) as *mut c_void
}

extern "C-unwind" fn menu_item_with_title(obj: *mut c_void, _: *const c_char, title: usize, _: usize, _: usize, _: usize) -> *mut c_void {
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

extern "C-unwind" fn menu_item_with_tag(obj: *mut c_void, _: *const c_char, tag: usize, _: usize, _: usize, _: usize) -> *mut c_void {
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

extern "C-unwind" fn menu_title(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let s = store().lock().unwrap().menus.get(&(obj as usize)).map(|m| m.title.clone()).unwrap_or_default();
    init_foundation_classes();
    nsstring_from_str(&s)
}

extern "C-unwind" fn menu_set_title(obj: *mut c_void, _: *const c_char, title: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let s = extract_string(title as *const c_void);
    store().lock().unwrap().menus.entry(obj as usize).or_default().title = s;
    std::ptr::null_mut()
}

extern "C-unwind" fn menu_item_init_with_title(obj: *mut c_void, _: *const c_char, title: usize, action: usize, key: usize, _: usize) -> *mut c_void {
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

extern "C-unwind" fn menu_item_separator(cls: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let inst = class_createInstance(cls as *const ObjcClass, 0);
    store().lock().unwrap().menu_items.insert(inst as usize, MenuItemState {
        enabled: false,
        is_separator: true,
        ..MenuItemState::default()
    });
    inst
}

extern "C-unwind" fn menu_item_section_header(cls: *mut c_void, _: *const c_char, title: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let title_str = extract_string(title as *const c_void);
    let inst = class_createInstance(cls as *const ObjcClass, 0);
    store().lock().unwrap().menu_items.insert(inst as usize, MenuItemState {
        title: title_str,
        enabled: false,
        ..MenuItemState::default()
    });
    inst
}

extern "C-unwind" fn menu_item_set_title(obj: *mut c_void, _: *const c_char, t: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let title_str = extract_string(t as *const c_void);
    store().lock().unwrap().menu_items.entry(obj as usize).or_default().title = title_str;
    std::ptr::null_mut()
}
extern "C-unwind" fn menu_item_title(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let s = store().lock().unwrap().menu_items.get(&(obj as usize)).map(|m| m.title.clone()).unwrap_or_default();
    init_foundation_classes();
    nsstring_from_str(&s)
}
extern "C-unwind" fn menu_item_set_action(obj: *mut c_void, _: *const c_char, a: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    store().lock().unwrap().menu_items.entry(obj as usize).or_default().action_sel = a;
    std::ptr::null_mut()
}
extern "C-unwind" fn menu_item_action(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    store().lock().unwrap().menu_items.get(&(obj as usize)).map(|m| m.action_sel).unwrap_or(0) as *mut c_void
}
extern "C-unwind" fn menu_item_set_key(obj: *mut c_void, _: *const c_char, k: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let key_str = extract_string(k as *const c_void);
    store().lock().unwrap().menu_items.entry(obj as usize).or_default().key_equivalent = key_str;
    std::ptr::null_mut()
}
extern "C-unwind" fn menu_item_key(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let s = store().lock().unwrap().menu_items.get(&(obj as usize)).map(|m| m.key_equivalent.clone()).unwrap_or_default();
    init_foundation_classes();
    nsstring_from_str(&s)
}
extern "C-unwind" fn menu_item_set_target(obj: *mut c_void, _: *const c_char, t: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    store().lock().unwrap().menu_items.entry(obj as usize).or_default().target = t;
    std::ptr::null_mut()
}
extern "C-unwind" fn menu_item_target(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    store().lock().unwrap().menu_items.get(&(obj as usize)).map(|m| m.target).unwrap_or(0) as *mut c_void
}
extern "C-unwind" fn menu_item_set_enabled(obj: *mut c_void, _: *const c_char, e: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    store().lock().unwrap().menu_items.entry(obj as usize).or_default().enabled = e & 0xff != 0;
    std::ptr::null_mut()
}
extern "C-unwind" fn menu_item_is_enabled(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let e = store().lock().unwrap().menu_items.get(&(obj as usize)).map(|m| m.enabled).unwrap_or(true);
    usize::from(e) as *mut c_void
}
extern "C-unwind" fn menu_item_set_state(obj: *mut c_void, _: *const c_char, s: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    store().lock().unwrap().menu_items.entry(obj as usize).or_default().state = s as isize;
    std::ptr::null_mut()
}
extern "C-unwind" fn menu_item_state(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    store().lock().unwrap().menu_items.get(&(obj as usize)).map(|m| m.state).unwrap_or(0) as usize as *mut c_void
}
extern "C-unwind" fn menu_item_set_submenu(obj: *mut c_void, _: *const c_char, sub: usize, _: usize, _: usize, _: usize) -> *mut c_void {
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
extern "C-unwind" fn menu_item_submenu(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    store().lock().unwrap().menu_items.get(&(obj as usize)).map(|m| m.submenu).unwrap_or(0) as *mut c_void
}
extern "C-unwind" fn menu_item_has_submenu(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let has = store().lock().unwrap().menu_items.get(&(obj as usize)).is_some_and(|m| m.submenu != 0);
    usize::from(has) as *mut c_void
}
extern "C-unwind" fn menu_item_menu(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    store().lock().unwrap().menu_items.get(&(obj as usize)).map(|m| m.parent_menu).unwrap_or(0) as *mut c_void
}
extern "C-unwind" fn menu_item_set_menu(obj: *mut c_void, _: *const c_char, menu: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    store().lock().unwrap().menu_items.entry(obj as usize).or_default().parent_menu = menu;
    std::ptr::null_mut()
}
extern "C-unwind" fn menu_item_is_hidden(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let h = store().lock().unwrap().menu_items.get(&(obj as usize)).map(|m| m.hidden).unwrap_or(false);
    usize::from(h) as *mut c_void
}
extern "C-unwind" fn menu_item_set_hidden(obj: *mut c_void, _: *const c_char, h: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    store().lock().unwrap().menu_items.entry(obj as usize).or_default().hidden = h != 0;
    std::ptr::null_mut()
}
extern "C-unwind" fn menu_item_set_tag(obj: *mut c_void, _: *const c_char, tag: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    store().lock().unwrap().menu_items.entry(obj as usize).or_default().tag = tag as isize;
    std::ptr::null_mut()
}
extern "C-unwind" fn menu_item_tag(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    store().lock().unwrap().menu_items.get(&(obj as usize)).map(|m| m.tag).unwrap_or(0) as usize as *mut c_void
}
extern "C-unwind" fn menu_item_set_rep_obj(obj: *mut c_void, _: *const c_char, rep: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    retain_objc(rep);
    let old = std::mem::replace(&mut store().lock().unwrap().menu_items.entry(obj as usize).or_default().represented_object, rep);
    release_objc(old);
    std::ptr::null_mut()
}
/// An item is gone, and with it what it held.
extern "C-unwind" fn menu_item_destruct(obj: *mut c_void, _: *const c_char) {
    let Some(i) = store().lock().unwrap().menu_items.remove(&(obj as usize)) else { return };
    release_objc(i.submenu);
    release_objc(i.represented_object);
}
extern "C-unwind" fn menu_destruct(obj: *mut c_void, _: *const c_char) {
    let items = {
        let mut st = store().lock().unwrap();
        let Some(m) = st.menus.remove(&(obj as usize)) else { return };
        for i in &m.items {
            if let Some(i) = st.menu_items.get_mut(i) {
                i.parent_menu = 0;
            }
        }
        m.items
    };
    items.into_iter().for_each(release_objc);
}
extern "C-unwind" fn menu_item_rep_obj(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    store().lock().unwrap().menu_items.get(&(obj as usize)).map(|m| m.represented_object).unwrap_or(0) as *mut c_void
}
extern "C-unwind" fn menu_item_set_mod_mask(obj: *mut c_void, _: *const c_char, mask: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    store().lock().unwrap().menu_items.entry(obj as usize).or_default().key_equivalent_modifier_mask = mask;
    std::ptr::null_mut()
}
extern "C-unwind" fn menu_item_mod_mask(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    store().lock().unwrap().menu_items.get(&(obj as usize)).map(|m| m.key_equivalent_modifier_mask).unwrap_or(1 << 20) as *mut c_void
}
extern "C-unwind" fn menu_item_is_separator(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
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
    let mut seen = std::collections::HashSet::new();
    let mut stack = vec![root];
    while let Some(vptr) = stack.pop() {
        if !seen.insert(vptr) {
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
        if ws.frame_view == cur || ws.content_view == cur || ws.content_view == view {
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
    let frame_view = crate::window::windows().lock().unwrap().get(&(win as usize)).map_or(0, |w| w.frame_view);
    let will_move_win = intern_sel("viewWillMoveToWindow:");
    let did_move_win = intern_sel("viewDidMoveToWindow");

    if old_view != 0 && old_view != new_view as usize {
        let old_sub = collect_view_subtree(old_view);
        for &v in &old_sub {
            retain_objc(v);
        }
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
            if let Some(vs) = st.views.get_mut(&old_view) {
                vs.superview = 0;
            }
            if let Some(f) = st.views.get_mut(&frame_view) {
                f.subviews.retain(|&s| s != old_view);
            }
        }
        for &v in &old_sub {
            objc_msgSend(v as *mut c_void, did_move_win, 0, 0, 0, 0);
        }
        for &v in old_sub.iter().rev() {
            release_objc(v);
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
            let from = st.views.get_mut(&new_ptr).map_or(0, |vs| std::mem::replace(&mut vs.superview, frame_view));
            if let Some(p) = st.views.get_mut(&from) {
                p.subviews.retain(|&s| s != new_ptr);
            }
            if let Some(f) = st.views.get_mut(&frame_view) {
                // Behind whatever the app put beside it.
                f.subviews.insert(0, new_ptr);
            }
        }
        change_view_frame(new_view, frame);
        for &v in &new_sub {
            objc_msgSend(v as *mut c_void, did_move_win, 0, 0, 0, 0);
        }
    }
}

/// The method a view would run for `sel` when an app replaced ours, `base`.
fn overridden(view: *mut c_void, sel: &str, base: *const c_void) -> Option<(usize, u64)> {
    let cls = object_getClass(view as *const c_void);
    if cls.is_null() {
        return None;
    }
    let sel = intern_sel(sel);
    let imp = class_getMethodImplementation(cls, sel);
    (!imp.is_null() && imp != base).then_some((imp as usize, sel as u64))
}

/// Moves and sizes a view the way AppKit does: through its own `-setFrame:`, or the
/// `-setFrameOrigin:` and `-setFrameSize:` that one calls. Views override these to follow
/// their size.
pub fn change_view_frame(view: *mut c_void, frame: CGRect) {
    if let Some((imp, sel)) = overridden(view, "setFrame:", view_set_frame_imp as *const c_void) {
        let r = obuntu_abi_darwin::guest_call::GuestRect { x: frame.origin.x, y: frame.origin.y, w: frame.size.width, h: frame.size.height };
        obuntu_abi_darwin::guest_call::call_c_with_rect(imp, &[view as u64, sel], r);
    } else {
        change_view_origin_and_size(view, frame);
    }
}

fn change_view_origin_and_size(view: *mut c_void, frame: CGRect) {
    let current = store().lock().unwrap().views.get(&(view as usize)).map(|v| v.frame);
    let (o, s) = (frame.origin, frame.size);
    let call = |imp: usize, sel: u64, a: f64, b: f64| obuntu_abi_darwin::guest_call::call_c_fp(imp, &[view as u64, sel], &[a, b]);
    let moved = current.is_none_or(|c| (c.origin.x, c.origin.y) != (o.x, o.y));
    let origin = moved.then(|| overridden(view, "setFrameOrigin:", view_set_frame_origin_imp as *const c_void)).flatten();
    let size = overridden(view, "setFrameSize:", view_set_frame_size_imp as *const c_void);
    if let Some((imp, sel)) = origin {
        call(imp, sel, o.x, o.y);
    }
    match size {
        Some((imp, sel)) => {
            if origin.is_none() {
                set_view_frame(view, CGRect { origin: o, size: current.map_or(s, |c| c.size) });
            }
            call(imp, sel, s.width, s.height);
        }
        None if origin.is_some() => {
            let at = store().lock().unwrap().views.get(&(view as usize)).map_or(o, |v| v.frame.origin);
            set_view_frame(view, CGRect { origin: at, size: s });
        }
        None => set_view_frame(view, frame),
    }
}

extern "C-unwind" fn view_set_frame_origin_imp(obj: *mut c_void, _: *const c_char, x: f64, y: f64) {
    if !(x.is_finite() && y.is_finite()) {
        return;
    }
    let size = store().lock().unwrap().views.get(&(obj as usize)).map(|v| v.frame.size);
    if let Some(size) = size {
        set_view_frame(obj, CGRect { origin: obuntu_bridge_cg::CGPoint { x, y }, size });
    }
}

/// `NSAutoresizingMaskOptions` along one axis: which of the space before a view, its
/// length and the space after take up a change in the superview's length.
fn autoresize(start: f64, length: f64, change: f64, before: bool, own: bool, after: bool) -> (f64, f64) {
    let parts = before as u32 + own as u32 + after as u32;
    if parts == 0 {
        return (start, length);
    }
    let share = change / parts as f64;
    (if before { start + share } else { start }, if own { (length + share).max(0.0) } else { length })
}

/// `-resizeSubviewsWithOldSize:`.
extern "C-unwind" fn view_resize_subviews(obj: *mut c_void, _: *const c_char, old_w: f64, old_h: f64) {
    let subviews = {
        let st = store().lock().unwrap();
        match st.views.get(&(obj as usize)) {
            Some(v) if v.autoresizes_subviews => v.subviews.clone(),
            _ => return,
        }
    };
    for sub in subviews {
        let sel = intern_sel("resizeWithOldSuperviewSize:");
        let imp = class_getMethodImplementation(object_getClass(sub as *const c_void), sel) as usize;
        obuntu_abi_darwin::guest_call::call_c_fp(imp, &[sub as u64, sel as u64], &[old_w, old_h]);
    }
}

/// `-resizeWithOldSuperviewSize:`: follows the superview as `autoresizingMask` says.
extern "C-unwind" fn view_resize_with_old(obj: *mut c_void, _: *const c_char, old_w: f64, old_h: f64) {
    let Some((frame, mask, now)) = ({
        let st = store().lock().unwrap();
        st.views.get(&(obj as usize)).and_then(|v| Some((v.frame, v.autoresizing_mask, st.views.get(&v.superview)?.frame.size)))
    }) else {
        return;
    };
    if !crate::autolayout::keeps_its_frame(obj) {
        return;
    }
    let on = |bit: u32| mask >> bit & 1 != 0;
    let (x, w) = autoresize(frame.origin.x, frame.size.width, now.width - old_w, on(0), on(1), on(2));
    let (y, h) = autoresize(frame.origin.y, frame.size.height, now.height - old_h, on(3), on(4), on(5));
    if (x, y, w, h) != (frame.origin.x, frame.origin.y, frame.size.width, frame.size.height) {
        change_view_frame(obj, CGRect::new(x, y, w, h));
    }
}

extern "C-unwind" fn view_autoresizes_subviews(obj: *mut c_void, _: *const c_char) -> bool {
    store().lock().unwrap().views.get(&(obj as usize)).is_none_or(|v| v.autoresizes_subviews)
}
extern "C-unwind" fn view_set_autoresizes_subviews(obj: *mut c_void, _: *const c_char, on: bool) {
    if let Some(v) = store().lock().unwrap().views.get_mut(&(obj as usize)) {
        v.autoresizes_subviews = on;
    }
}

/// Gives a view its frame, tells whoever follows it, and resizes its subviews.
pub fn set_view_frame(view: *mut c_void, frame: CGRect) {
    if view.is_null() {
        return;
    }
    let (old, resized, posts_frame) = {
        let mut st = store().lock().unwrap();
        let v = st.views.entry(view as usize).or_insert_with(|| ViewState::new(ViewKind::Plain, frame));
        let old = v.frame.size;
        let resized = (old.width - frame.size.width).abs() > 1e-6 || (old.height - frame.size.height).abs() > 1e-6;
        v.frame = frame;
        if let Some(b) = v.bounds.as_mut().filter(|_| resized) {
            // Bounds keep their scale to the frame.
            let scaled = |b: f64, old: f64, new: f64| if old > 0.0 { b * new / old } else { new };
            b.size.width = scaled(b.size.width, old.width, frame.size.width);
            b.size.height = scaled(b.size.height, old.height, frame.size.height);
        }
        if let Some(ref mut layer) = v.layer {
            layer.frame = CGRect::new(0.0, 0.0, frame.size.width, frame.size.height);
        }
        v.needs_display |= resized;
        (old, resized, v.posts_frame_changed_notifications)
    };
    if !resized {
        return;
    }
    let depth = FRAME_NOTIFY_DEPTH.with(|d| d.get());
    if depth >= 64 {
        return;
    }
    FRAME_NOTIFY_DEPTH.with(|d| d.set(depth + 1));
    let sel = intern_sel("resizeSubviewsWithOldSize:");
    let imp = class_getMethodImplementation(object_getClass(view as *const c_void), sel) as usize;
    if imp != 0 {
        obuntu_abi_darwin::guest_call::call_c_fp(imp, &[view as u64, sel as u64], &[old.width, old.height]);
    }
    if posts_frame {
        post_notification("NSViewFrameDidChangeNotification", view);
    }
    objc_msgSend(view, intern_sel("layout"), 0, 0, 0, 0);
    FRAME_NOTIFY_DEPTH.with(|d| d.set(depth));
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
    crate::autolayout::arrived(c_ptr);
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
    crate::autolayout::detach(c_ptr);
    let old_win = resolve_window_for_view(c_ptr);
    let subtree = collect_view_subtree(c_ptr);
    // Keep superview and every view in the removed subtree alive across all lifecycle callbacks
    // even if a callback drops the last external reference during window teardown.
    retain_objc(old_sv);
    for &v in &subtree {
        retain_objc(v);
    }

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
    if let Some(ws) = crate::window::windows().lock().unwrap().get_mut(&(old_win as usize)) {
        if ws.content_view == c_ptr {
            ws.content_view = 0;
        }
        ws.dirty = true;
    }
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
    for &v in subtree.iter().rev() {
        release_objc(v);
    }
    release_objc(old_sv);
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

extern "C-unwind" fn responder_init_coder(obj: *mut c_void, _: *const c_char, _coder: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    obj
}

extern "C-unwind" fn view_init_coder(obj: *mut c_void, _: *const c_char, _coder: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let kind = kind_for_objc_view(obj);
    store()
        .lock()
        .unwrap()
        .views
        .entry(obj as usize)
        .or_insert_with(|| ViewState::new(kind, CGRect::new(0.0, 0.0, 200.0, 40.0)));
    crate::cells::decode(obj);
    obj
}

extern "C-unwind" fn view_init(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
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

/// How one axis of a view's own coordinates maps to its window's: `window = at + by * local`.
#[derive(Clone, Copy)]
struct Axis {
    at: f64,
    by: f64,
}

impl Axis {
    const SAME: Self = Self { at: 0.0, by: 1.0 };
    fn out(self, v: f64) -> f64 {
        self.at + self.by * v
    }
    fn back(self, v: f64) -> f64 {
        (v - self.at) / self.by
    }
    /// `self` seen through the axis it is measured on.
    fn within(self, outer: Self) -> Self {
        Self { at: outer.out(self.at), by: self.by * outer.by }
    }
}

/// Maps a view's coordinates to its window's (or, outside a window, to those its topmost
/// superview is placed in), through every frame, bounds and flipped view on the way.
/// No view stands for the window itself, as in `convertPoint:toView:nil`.
fn view_to_window(view: usize) -> (Axis, Axis) {
    let (mut x, mut y) = (Axis::SAME, Axis::SAME);
    let mut cur = view;
    while cur != 0 {
        let Some((f, b, sup)) = store().lock().unwrap().views.get(&cur).map(|v| (v.frame, v.bounds, v.superview)) else { break };
        let b = b.unwrap_or(CGRect::new(0.0, 0.0, f.size.width, f.size.height));
        let scale = |f: f64, b: f64| if f > 0.0 && b > 0.0 { f / b } else { 1.0 };
        let (sx, sy) = (scale(f.size.width, b.size.width), scale(f.size.height, b.size.height));
        let flipped = crate::state::view_is_flipped(cur);
        let up_flipped = sup != 0 && crate::state::view_is_flipped(sup);
        x = x.within(Axis { at: f.origin.x - b.origin.x * sx, by: sx });
        y = y.within(if flipped == up_flipped {
            Axis { at: f.origin.y - b.origin.y * sy, by: sy }
        } else {
            Axis { at: f.origin.y + f.size.height + b.origin.y * sy, by: -sy }
        });
        cur = sup;
    }
    (x, y)
}

pub(crate) fn convert_point(p: CGPoint, from: usize, to: usize) -> CGPoint {
    let ((fx, fy), (tx, ty)) = (view_to_window(from), view_to_window(to));
    CGPoint { x: tx.back(fx.out(p.x)), y: ty.back(fy.out(p.y)) }
}

pub(crate) fn convert_rect(r: CGRect, from: usize, to: usize) -> CGRect {
    let a = convert_point(r.origin, from, to);
    let b = convert_point(CGPoint { x: r.origin.x + r.size.width, y: r.origin.y + r.size.height }, from, to);
    CGRect::new(a.x.min(b.x), a.y.min(b.y), (b.x - a.x).abs(), (b.y - a.y).abs())
}

pub(crate) fn view_bounds_rect(view: usize) -> CGRect {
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

fn backing_scale_for_view(obj: *mut c_void) -> f64 {
    let win = resolve_window_for_view(obj as usize);
    if !win.is_null() {
        let cls = object_getClass(win as *const c_void);
        if !cls.is_null() {
            let sel = intern_sel("backingScaleFactor");
            let imp = class_getMethodImplementation(cls, sel);
            if !imp.is_null() {
                let f: extern "C-unwind" fn(*mut c_void, *const c_char) -> f64 = unsafe { std::mem::transmute(imp) };
                let s = f(win, sel);
                if s.is_finite() && s > 0.0 {
                    return s;
                }
            }
        }
    }
    1.0
}

extern "C-unwind" fn view_convert_rect_to_view(obj: *mut c_void, _: *const c_char, rect: CGRect, to_view: *mut c_void) -> CGRect {
    convert_rect(rect, obj as usize, to_view as usize)
}

extern "C-unwind" fn view_convert_rect_from_view(obj: *mut c_void, _: *const c_char, rect: CGRect, from_view: *mut c_void) -> CGRect {
    convert_rect(rect, from_view as usize, obj as usize)
}

extern "C-unwind" fn view_convert_point_to_view(obj: *mut c_void, _: *const c_char, pt: CGPoint, to_view: *mut c_void) -> CGPoint {
    convert_point(pt, obj as usize, to_view as usize)
}

extern "C-unwind" fn view_convert_point_from_view(obj: *mut c_void, _: *const c_char, pt: CGPoint, from_view: *mut c_void) -> CGPoint {
    convert_point(pt, from_view as usize, obj as usize)
}

extern "C-unwind" fn view_convert_rect_to_backing(
    obj: *mut c_void,
    _: *const c_char,
    rect: CGRect,
) -> CGRect {
    let r = rect;
    let scale = backing_scale_for_view(obj);
    CGRect::new(r.origin.x * scale, r.origin.y * scale, r.size.width * scale, r.size.height * scale)
}

extern "C-unwind" fn view_convert_rect_from_backing(
    obj: *mut c_void,
    _: *const c_char,
    rect: CGRect,
) -> CGRect {
    let r = rect;
    let scale = backing_scale_for_view(obj);
    CGRect::new(r.origin.x / scale, r.origin.y / scale, r.size.width / scale, r.size.height / scale)
}

extern "C-unwind" fn view_convert_size_to_backing(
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

extern "C-unwind" fn view_convert_size_from_backing(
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

extern "C-unwind" fn view_sort_subviews(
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

extern "C-unwind" fn view_set_autoresizing_mask(obj: *mut c_void, _: *const c_char, mask: usize) {
    if let Some(v) = store().lock().unwrap().views.get_mut(&(obj as usize)) {
        v.autoresizing_mask = mask;
    }
}

extern "C-unwind" fn view_autoresizing_mask(obj: *mut c_void, _: *const c_char) -> usize {
    store().lock().unwrap().views.get(&(obj as usize)).map(|v| v.autoresizing_mask).unwrap_or(0)
}

extern "C-unwind" fn view_set_clips_to_bounds(obj: *mut c_void, _: *const c_char, flag: usize) {
    if let Some(v) = store().lock().unwrap().views.get_mut(&(obj as usize)) {
        v.clips_to_bounds = flag != 0;
    }
}

extern "C-unwind" fn view_clips_to_bounds(obj: *mut c_void, _: *const c_char) -> usize {
    usize::from(store().lock().unwrap().views.get(&(obj as usize)).map(|v| v.clips_to_bounds).unwrap_or(false))
}

/// A view is no more: what is known of it goes, and what it held is let go of.
extern "C-unwind" fn view_destruct(obj: *mut c_void, _: *const c_char) {
    crate::gestures::view_gone(obj as usize);
    let Some(v) = store().lock().unwrap().views.remove(&(obj as usize)) else { return };
    for &sub in &v.subviews {
        let below = collect_view_subtree(sub);
        {
            let mut st = store().lock().unwrap();
            if let Some(s) = st.views.get_mut(&sub) {
                s.superview = 0;
            }
            for b in below {
                if let Some(s) = st.views.get_mut(&b) {
                    s.window = 0;
                }
            }
        }
        release_objc(sub);
    }
    v.tracking_areas.into_iter().for_each(release_objc);
    if v.objc_layer != 0 {
        let layer = v.objc_layer as *mut c_void;
        if objc_msgSend(layer, intern_sel("delegate"), 0, 0, 0, 0) == obj {
            objc_msgSend(layer, intern_sel("setDelegate:"), 0, 0, 0, 0);
        }
        release_objc(v.objc_layer);
    }
}
extern "C-unwind" fn view_add_tracking_area(obj: *mut c_void, _: *const c_char, ta: usize) {
    if ta == 0 { return; }
    let mut st = store().lock().unwrap();
    let v = st.views.entry(obj as usize).or_insert_with(|| ViewState::new(ViewKind::Plain, CGRect::new(0.0, 0.0, 200.0, 40.0)));
    if !v.tracking_areas.contains(&ta) {
        retain_objc(ta);
        v.tracking_areas.push(ta);
    }
}

extern "C-unwind" fn view_remove_tracking_area(obj: *mut c_void, _: *const c_char, ta: usize) {
    let gone = store().lock().unwrap().views.get_mut(&(obj as usize)).map_or(0, |v| {
        let before = v.tracking_areas.len();
        v.tracking_areas.retain(|&x| x != ta);
        before - v.tracking_areas.len()
    });
    if gone > 0 {
        release_objc(ta);
    }
}

extern "C-unwind" fn view_tracking_areas(obj: *mut c_void, _: *const c_char) -> *mut c_void {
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

extern "C-unwind" fn view_in_live_resize(obj: *mut c_void, _: *const c_char) -> bool {
    let win = objc_msgSend(obj, intern_sel("window"), 0, 0, 0, 0);
    crate::window::window_in_live_resize(win as usize)
}

extern "C-unwind" fn view_register_dragged_types(obj: *mut c_void, _: *const c_char, arr: *mut c_void) {
    let types = string_array(arr);
    let mut st = store().lock().unwrap();
    let v = st.views.entry(obj as usize).or_insert_with(|| ViewState::new(ViewKind::Plain, CGRect::new(0.0, 0.0, 200.0, 40.0)));
    v.dragged_types = types;
}

extern "C-unwind" fn view_unregister_dragged_types(obj: *mut c_void, _: *const c_char) {
    if let Some(v) = store().lock().unwrap().views.get_mut(&(obj as usize)) {
        v.dragged_types.clear();
    }
}

extern "C-unwind" fn view_set_next_key_view(obj: *mut c_void, _: *const c_char, next: usize) {
    let mut st = store().lock().unwrap();
    let v = st.views.entry(obj as usize).or_insert_with(|| ViewState::new(ViewKind::Plain, CGRect::new(0.0, 0.0, 200.0, 40.0)));
    v.next_key_view = next;
}

extern "C-unwind" fn view_next_key_view(obj: *mut c_void, _: *const c_char) -> *mut c_void {
    store().lock().unwrap().views.get(&(obj as usize)).map(|v| v.next_key_view).unwrap_or(0) as *mut c_void
}

extern "C-unwind" fn view_set_allowed_touch_types(obj: *mut c_void, _: *const c_char, mask: usize) {
    let mut st = store().lock().unwrap();
    let v = st.views.entry(obj as usize).or_insert_with(|| ViewState::new(ViewKind::Plain, CGRect::new(0.0, 0.0, 200.0, 40.0)));
    v.allowed_touch_types = mask;
}

extern "C-unwind" fn view_allowed_touch_types(obj: *mut c_void, _: *const c_char) -> usize {
    store().lock().unwrap().views.get(&(obj as usize)).map(|v| v.allowed_touch_types).unwrap_or(0)
}

extern "C-unwind" fn view_set_frame_imp(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let cur = store()
        .lock()
        .unwrap()
        .views
        .get(&(obj as usize))
        .map(|v| v.frame)
        .unwrap_or_else(|| CGRect::new(0.0, 0.0, 200.0, 40.0));
    let rect = read_rect_arg_or_default(cur);
    change_view_origin_and_size(obj, rect);
    std::ptr::null_mut()
}

extern "C-unwind" fn view_set_frame_size_imp(obj: *mut c_void, _: *const c_char, w: f64, h: f64) {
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

extern "C-unwind" fn view_set_bounds_imp(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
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

extern "C-unwind" fn view_add_subview_imp(obj: *mut c_void, _: *const c_char, sub: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    view_add_subview(obj, sub as *mut c_void);
    std::ptr::null_mut()
}

extern "C-unwind" fn view_add_subview_pos_imp(obj: *mut c_void, _: *const c_char, sub: usize, pos: usize, rel: usize, _: usize) -> *mut c_void {
    view_add_subview_positioned(obj, sub as *mut c_void, pos as isize, rel as *mut c_void);
    std::ptr::null_mut()
}

extern "C-unwind" fn view_remove_from_superview_imp(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    view_remove_from_superview_impl(obj);
    std::ptr::null_mut()
}

extern "C-unwind" fn view_subviews_imp(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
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

/// `-mouse:inRect:`: the top edge counts as inside in a flipped view, the bottom one otherwise.
extern "C-unwind" fn view_mouse_in_rect(obj: *mut c_void, _: *const c_char, p: CGPoint, r: CGRect) -> bool {
    let (top, bottom) = (r.origin.y, r.origin.y + r.size.height);
    let y_inside = if crate::state::view_is_flipped(obj as usize) { p.y >= top && p.y < bottom } else { p.y > top && p.y <= bottom };
    p.x >= r.origin.x && p.x < r.origin.x + r.size.width && y_inside
}

extern "C-unwind" fn view_is_hidden(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let h = store().lock().unwrap().views.get(&(obj as usize)).map(|v| v.hidden).unwrap_or(false);
    usize::from(h) as *mut c_void
}

extern "C-unwind" fn view_is_hidden_or_has_hidden_ancestor(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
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

extern "C-unwind" fn view_posts_frame_changed(obj: *mut c_void, _: *const c_char) -> usize {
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

extern "C-unwind" fn view_set_posts_frame_changed(obj: *mut c_void, _: *const c_char, flag: usize) {
    if let Some(v) = store().lock().unwrap().views.get_mut(&(obj as usize)) {
        v.posts_frame_changed_notifications = flag != 0;
    }
}

extern "C-unwind" fn view_posts_bounds_changed(obj: *mut c_void, _: *const c_char) -> usize {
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

extern "C-unwind" fn view_set_posts_bounds_changed(obj: *mut c_void, _: *const c_char, flag: usize) {
    if let Some(v) = store().lock().unwrap().views.get_mut(&(obj as usize)) {
        v.posts_bounds_changed_notifications = flag != 0;
    }
}

extern "C-unwind" fn view_noop(_: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    std::ptr::null_mut()
}


extern "C-unwind" fn view_wants_update_layer(_: *mut c_void, _: *const c_char) -> usize { 0 }

extern "C-unwind" fn view_set_needs_display(obj: *mut c_void, _: *const c_char, flag: usize, _: usize, _: usize, _: usize) -> *mut c_void {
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
            if ws.frame_view == root || ws.content_view == root {
                ws.dirty = true;
            }
        }
    }
}

extern "C-unwind" fn view_set_hidden(obj: *mut c_void, _: *const c_char, flag: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    if let Some(v) = store().lock().unwrap().views.get_mut(&(obj as usize)) { v.hidden = flag != 0; }
    crate::autolayout::may_have_changed();
    mark_window_of_view_dirty(obj as usize);
    std::ptr::null_mut()
}

extern "C-unwind" fn view_alpha(obj: *mut c_void, _: *const c_char) -> f64 {
    store().lock().unwrap().views.get(&(obj as usize)).map_or(1.0, |v| v.alpha)
}
extern "C-unwind" fn view_set_alpha(obj: *mut c_void, _: *const c_char, to: f64) {
    if let Some(v) = store().lock().unwrap().views.get_mut(&(obj as usize)) {
        v.alpha = to.clamp(0.0, 1.0);
    }
    mark_window_of_view_dirty(obj as usize);
}

extern "C-unwind" fn view_set_wants_layer(obj: *mut c_void, _: *const c_char, flag: usize, _: usize, _: usize, _: usize) -> *mut c_void {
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
            // A view is the delegate of the layer that is its own.
            obuntu_abi_objc::runtime::objc_msgSend(l, intern_sel("setDelegate:"), obj as usize, 0, 0, 0);
        }
    }
    mark_window_of_view_dirty(obj as usize);
    std::ptr::null_mut()
}
/// Changes to a view's own layer are seen at once, unless the app animates them.
extern "C-unwind" fn view_action_for_layer(_: *mut c_void, _: *const c_char, _layer: *mut c_void, _key: *mut c_void) -> *mut c_void {
    let c = objc_getClass(c"NSNull".as_ptr()) as *mut c_void;
    objc_msgSend(c, intern_sel("null"), 0, 0, 0, 0)
}

extern "C-unwind" fn view_wants_layer(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let want = store().lock().unwrap().views.get(&(obj as usize)).map(|v| v.wants_layer).unwrap_or(false);
    usize::from(want) as *mut c_void
}

extern "C-unwind" fn view_set_layer(obj: *mut c_void, _: *const c_char, layer: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    retain_objc(layer);
    let old_layer = {
        let mut st = store().lock().unwrap();
        let v = st.views.entry(obj as usize).or_insert_with(|| ViewState::new(ViewKind::Plain, CGRect::new(0.0, 0.0, 1280.0, 720.0)));
        std::mem::replace(&mut v.objc_layer, layer)
    };
    release_objc(old_layer);
    std::ptr::null_mut()
}

extern "C-unwind" fn view_layer(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let Some((layer, frame, bounds)) = store().lock().unwrap().views.get(&(obj as usize)).filter(|v| v.objc_layer != 0).map(|v| (v.objc_layer, v.frame, v.bounds)) else { return std::ptr::null_mut() };
    // It is as large as the view when it is asked for, not only once it is painted.
    let b = bounds.filter(|b| b.size.width > 0.0 && b.size.height > 0.0).unwrap_or(CGRect::new(0.0, 0.0, frame.size.width, frame.size.height));
    let scale = obuntu_bridge_cg::ca_layers::layer_state_snapshot(layer as *const c_void).map_or(1.0, |l| l.contents_scale);
    obuntu_bridge_cg::fit_view_layer(layer as *const c_void, frame, b, scale);
    layer as *mut c_void
}

extern "C-unwind" fn view_make_backing_layer(_: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let cls = objc_getClass(b"CALayer\0".as_ptr() as *const c_char);
    if !cls.is_null() {
        obuntu_abi_objc::dispatch::objc_autorelease(obuntu_abi_objc::runtime::objc_alloc_init(cls))
    } else {
        std::ptr::null_mut()
    }
}

extern "C-unwind" fn view_superview(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    store().lock().unwrap().views.get(&(obj as usize)).map(|v| v.superview).unwrap_or(0) as *mut c_void
}

extern "C-unwind" fn view_window(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    resolve_window_for_view(obj as usize)
}

extern "C-unwind" fn view_set_string_or_title(obj: *mut c_void, _: *const c_char, s: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let text = extract_string(s as *const c_void);
    // Plain text has none of the looks there were.
    use obuntu_abi_foundation::props;
    if props::load(obj, "attributed") != 0 {
        props::store(obj, "attributed", props::Kind::Copy, 0);
    }
    let mut st = store().lock().unwrap();
    st.views
        .entry(obj as usize)
        .or_insert_with(|| ViewState::new(ViewKind::Plain, CGRect::new(0.0, 0.0, 120.0, 32.0)))
        .text = text.clone();
    drop(st);
    crate::field_editor::text_was_set(obj, &text);
    crate::autolayout::may_have_changed();
    std::ptr::null_mut()
}

extern "C-unwind" fn view_string_or_title(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let s = store().lock().unwrap().views.get(&(obj as usize)).map(|v| v.text.clone()).unwrap_or_default();
    init_foundation_classes();
    nsstring_from_str(&s)
}

extern "C-unwind" fn control_set_enabled(obj: *mut c_void, _: *const c_char, flag: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let mut st = store().lock().unwrap();
    st.views
        .entry(obj as usize)
        .or_insert_with(|| ViewState::new(ViewKind::Plain, CGRect::new(0.0, 0.0, 120.0, 32.0)))
        .enabled = flag != 0;
    drop(st);
    mark_window_of_view_dirty(obj as usize);
    std::ptr::null_mut()
}

extern "C-unwind" fn control_is_enabled(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let en = store().lock().unwrap().views.get(&(obj as usize)).map(|v| v.enabled).unwrap_or(true);
    usize::from(en) as *mut c_void
}

extern "C-unwind" fn control_set_target(obj: *mut c_void, _: *const c_char, target: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let mut st = store().lock().unwrap();
    st.views
        .entry(obj as usize)
        .or_insert_with(|| ViewState::new(ViewKind::Plain, CGRect::new(0.0, 0.0, 120.0, 32.0)))
        .target = target;
    std::ptr::null_mut()
}

extern "C-unwind" fn control_target(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    store().lock().unwrap().views.get(&(obj as usize)).map(|v| v.target).unwrap_or(0) as *mut c_void
}

extern "C-unwind" fn control_set_action(obj: *mut c_void, _: *const c_char, action: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let mut st = store().lock().unwrap();
    st.views
        .entry(obj as usize)
        .or_insert_with(|| ViewState::new(ViewKind::Plain, CGRect::new(0.0, 0.0, 120.0, 32.0)))
        .action_sel = action;
    std::ptr::null_mut()
}

extern "C-unwind" fn control_action(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    store().lock().unwrap().views.get(&(obj as usize)).map(|v| v.action_sel).unwrap_or(0) as *mut c_void
}

extern "C-unwind" fn button_set_state(obj: *mut c_void, _: *const c_char, state: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let mut st = store().lock().unwrap();
    st.views
        .entry(obj as usize)
        .or_insert_with(|| ViewState::new(ViewKind::Button, CGRect::new(0.0, 0.0, 120.0, 32.0)))
        .control_state = state as isize;
    std::ptr::null_mut()
}

extern "C-unwind" fn button_state(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    store().lock().unwrap().views.get(&(obj as usize)).map(|v| v.control_state).unwrap_or(0) as usize as *mut c_void
}

extern "C-unwind" fn button_set_type(obj: *mut c_void, _: *const c_char, btype: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let mut st = store().lock().unwrap();
    st.views
        .entry(obj as usize)
        .or_insert_with(|| ViewState::new(ViewKind::Button, CGRect::new(0.0, 0.0, 120.0, 32.0)))
        .button_type = btype;
    std::ptr::null_mut()
}

extern "C-unwind" fn button_set_bezel_style(obj: *mut c_void, _: *const c_char, style: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let mut st = store().lock().unwrap();
    st.views
        .entry(obj as usize)
        .or_insert_with(|| ViewState::new(ViewKind::Button, CGRect::new(0.0, 0.0, 120.0, 32.0)))
        .bezel_style = style;
    std::ptr::null_mut()
}

extern "C-unwind" fn button_bezel_style(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    store().lock().unwrap().views.get(&(obj as usize)).map(|v| v.bezel_style).unwrap_or(1) as *mut c_void
}

/// The font a control was given, or one like it shows.
pub(crate) fn font_object(view: *mut c_void, v: &ViewState) -> *mut c_void {
    let own = obuntu_abi_foundation::props::load(view, "font") as *mut c_void;
    if own.is_null() { font_make_font(&v.font_family, v.font_size) } else { own }
}

extern "C-unwind" fn view_set_font(obj: *mut c_void, _: *const c_char, font_ptr: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    obuntu_abi_foundation::props::store(obj, "font", obuntu_abi_foundation::props::Kind::Strong, font_ptr as u64);
    let mut st = store().lock().unwrap();
    if let Some(f) = st.fonts.get(&font_ptr).cloned() {
        if let Some(v) = st.views.get_mut(&(obj as usize)) {
            v.font_family = f.family;
            v.font_size = f.size;
            const SEMIBOLD: f64 = 0.3;
            v.font_bold = f.weight >= SEMIBOLD;
        }
    }
    drop(st);
    crate::autolayout::may_have_changed();
    std::ptr::null_mut()
}

extern "C-unwind" fn view_set_text_color(obj: *mut c_void, _: *const c_char, col_ptr: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    if let Some(c) = crate::color::rgba(col_ptr) {
        let from = crate::color::source_of(col_ptr);
        if let Some(v) = store().lock().unwrap().views.get_mut(&(obj as usize)) { (v.text_color, v.text_from) = (c, from); }
    }
    std::ptr::null_mut()
}

extern "C-unwind" fn view_set_bg_color(obj: *mut c_void, _: *const c_char, col_ptr: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    if let Some(c) = crate::color::rgba(col_ptr) {
        let from = crate::color::source_of(col_ptr);
        if let Some(v) = store().lock().unwrap().views.get_mut(&(obj as usize)) { (v.bg_color, v.bg_from, v.draws_background) = (c, from, true); }
    }
    std::ptr::null_mut()
}

extern "C-unwind" fn textfield_label_with_string(_cls: *mut c_void, _: *const c_char, s: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let text = extract_string(s as *const c_void);
    let field = make_text_field(&text, CGRect::new(0.0, 0.0, 260.0, 28.0));
    // Labels are neither editable nor selectable.
    obuntu_abi_foundation::props::store(field, "editable", obuntu_abi_foundation::props::Kind::Int, 0);
    obuntu_abi_foundation::props::store(field, "selectable", obuntu_abi_foundation::props::Kind::Int, 0);
    field
}

extern "C-unwind" fn button_with_title(_cls: *mut c_void, _: *const c_char, title: usize, target: usize, action: usize, _: usize) -> *mut c_void {
    let text = extract_string(title as *const c_void);
    let btn = make_button(&text, CGRect::new(0.0, 0.0, 120.0, 34.0));
    if let Some(v) = store().lock().unwrap().views.get_mut(&(btn as usize)) {
        v.target = target;
        v.action_sel = action;
    }
    btn
}

extern "C-unwind" fn button_perform_click(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let pair = store().lock().unwrap().views.get(&(obj as usize)).map(|v| (v.target, v.action_sel));
    if let Some((target, sel)) = pair {
        if target != 0 && sel != 0 {
            objc_msgSend(target as *mut c_void, sel as *const c_char, obj as usize, 0, 0, 0);
        }
    }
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
    add_method(menu, ".cxx_destruct", menu_destruct as *const c_void);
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
    add_method(menu_item, ".cxx_destruct", menu_item_destruct as *const c_void);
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
    add_method(view, ".cxx_destruct", view_destruct as *const c_void);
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
    add_method(view, "resizeSubviewsWithOldSize:", view_resize_subviews as *const c_void);
    add_method(view, "resizeWithOldSuperviewSize:", view_resize_with_old as *const c_void);
    add_method(view, "autoresizesSubviews", view_autoresizes_subviews as *const c_void);
    add_method(view, "setAutoresizesSubviews:", view_set_autoresizes_subviews as *const c_void);
    add_method(view, "setFrameOrigin:", view_set_frame_origin_imp as *const c_void);
    add_method(view, "layout", view_noop as *const c_void);
    add_method(view, "updateLayer", view_noop as *const c_void);
    add_method(view, "actionForLayer:forKey:", view_action_for_layer as *const c_void);
    add_method(view, "wantsUpdateLayer", view_wants_update_layer as *const c_void);
    add_method(view, "setNeedsDisplay:", view_set_needs_display as *const c_void);
    add_method(view, "drawRect:", crate::state::view_draw_rect_base as *const c_void);
    add_method(view, "alphaValue", view_alpha as *const c_void);
    add_method(view, "setAlphaValue:", view_set_alpha as *const c_void);
    add_method(view, "setHidden:", view_set_hidden as *const c_void);
    add_method(view, "mouse:inRect:", view_mouse_in_rect as *const c_void);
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

    reg_class("NSThemeFrame", view);
    let scroll_view = reg_class("NSScrollView", view);

    ViewClasses { responder, view, control, text_field, button, ns_box, scroll_view, menu, menu_item, color, font, image }
}

#[cfg(test)]
mod resize_tests {
    use super::*;

    #[test]
    fn views_follow_their_superview_as_their_mask_says() {
        crate::init_appkit_classes();
        let new = |frame: CGRect, mask: usize| {
            let v = class_createInstance(objc_getClass(c"NSView".as_ptr()), 0);
            let mut state = ViewState::new(ViewKind::Plain, frame);
            state.autoresizing_mask = mask;
            store().lock().unwrap().views.insert(v as usize, state);
            v
        };
        let frame_of = |v: *mut c_void| {
            let f = store().lock().unwrap().views[&(v as usize)].frame;
            (f.origin.x, f.origin.y, f.size.width, f.size.height)
        };
        // Chromium makes its views one point large and lets them grow with the window.
        let root = new(CGRect::new(0.0, 0.0, 1.0, 1.0), 0);
        let fills = new(CGRect::new(0.0, 0.0, 1.0, 1.0), 2 | 16);
        let nested = new(CGRect::new(0.0, 0.0, 1.0, 1.0), 2 | 16);
        let corner = new(CGRect::new(-9.0, -9.0, 10.0, 10.0), 1 | 8);
        let centred = new(CGRect::new(0.0, 0.0, 1.0, 1.0), 1 | 4 | 8 | 32);
        view_add_subview(root, fills);
        view_add_subview(fills, nested);
        view_add_subview(root, corner);
        view_add_subview(root, centred);
        change_view_frame(root, CGRect::new(0.0, 0.0, 801.0, 601.0));
        assert_eq!(frame_of(fills), (0.0, 0.0, 801.0, 601.0));
        assert_eq!(frame_of(nested), (0.0, 0.0, 801.0, 601.0));
        assert_eq!(frame_of(corner), (791.0, 591.0, 10.0, 10.0));
        assert_eq!(frame_of(centred), (400.0, 300.0, 1.0, 1.0));
    }

    #[test]
    fn views_stay_alive_across_remove_from_superview_callbacks() {
        let _key = crate::KEY_WINDOW.lock().unwrap_or_else(|e| e.into_inner());
        crate::init_appkit_classes();
        use obuntu_abi_objc::runtime::{class_addMethod, is_objc_object, objc_allocateClassPair, objc_registerClassPair, objc_release};
        use std::sync::atomic::{AtomicBool, Ordering};

        static DID_MOVE_ALIVE: AtomicBool = AtomicBool::new(false);
        extern "C-unwind" fn did_move(this: *mut c_void, _: *const c_char) {
            DID_MOVE_ALIVE.store(is_objc_object(this as *const c_void), Ordering::SeqCst);
        }
        let cls = objc_allocateClassPair(objc_getClass(c"NSView".as_ptr()), c"ObuntuRetainDuringRemoveView".as_ptr(), 0);
        class_addMethod(cls, intern_sel("viewDidMoveToWindow"), did_move as *const c_void, std::ptr::null());
        objc_registerClassPair(cls);

        let win = crate::window::create_window("retain-cb", 200, 100);
        let content = objc_msgSend(win, intern_sel("contentView"), 0, 0, 0, 0);
        let child = class_createInstance(cls, 0);
        view_add_subview(content, child);
        // Drop the caller's reference so only the superview owns `child`.
        objc_release(child);
        DID_MOVE_ALIVE.store(false, Ordering::SeqCst);
        objc_msgSend(child, intern_sel("removeFromSuperview"), 0, 0, 0, 0);
        assert!(DID_MOVE_ALIVE.load(Ordering::SeqCst), "view must remain live through viewDidMoveToWindow");
    }
}

#[cfg(test)]
mod end_tests {
    use super::*;
    use obuntu_abi_foundation::support::*;

    #[test]
    fn a_view_that_is_gone_takes_what_was_in_it() {
        let _key = crate::KEY_WINDOW.lock().unwrap_or_else(|e| e.into_inner());
        crate::init_appkit_classes();
        let known = |v: usize| store().lock().unwrap().views.contains_key(&v);
        let new = || send(send(class("NSView"), "alloc", &[]), "init", &[]);
        let (parent, child, kept) = (new(), new(), new());
        for v in [child, kept] {
            view_add_subview(parent, v);
        }
        send(child, "setWantsLayer:", &[1]);
        obuntu_abi_objc::dispatch::objc_release(child);
        let weak = Weak::new(child);
        assert!(known(child as usize) && !weak.is_gone());
        obuntu_abi_objc::dispatch::objc_release(parent);
        assert!(!known(parent as usize) && !known(child as usize) && weak.is_gone());
        // One that somebody else has stays, by itself.
        assert_eq!(view_superview(kept), 0);
        obuntu_abi_objc::dispatch::objc_release(kept);
        assert!(!known(kept as usize));
    }
    fn view_superview(v: Id) -> usize {
        store().lock().unwrap().views[&(v as usize)].superview
    }
}
