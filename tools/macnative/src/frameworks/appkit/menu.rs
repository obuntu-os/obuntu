//! NSMenu and NSMenuItem: the menu model, item validation, key equivalents and
//! nib decoding. Presenting menus on screen (menu bar, pop-up menus as
//! xdg_popup surfaces) is not implemented: those entry points stay unresolved.

use super::event;
use super::keys;
use super::support::*;
use crate::frameworks::objc;

#[derive(Default)]
pub struct MenuState {
    title: u64,
    items: Vec<u64>,
    autoenables: bool,
    delegate: u64,
    supermenu: u64,
    name: String,
    min_width: f64,
    font: u64,
    shows_state: bool,
    identifier: u64,
    updating: bool,
}

#[derive(Default)]
pub struct ItemState {
    title: u64,
    attributed: u64,
    action: u64,
    target: u64,
    key: String,
    mods: u64,
    submenu: u64,
    menu: u64,
    enabled: bool,
    state: i64,
    tag: i64,
    hidden: bool,
    image: u64,
    on_image: u64,
    off_image: u64,
    mixed_image: u64,
    separator: bool,
    represented: u64,
    tooltip: u64,
    indent: i64,
    view: u64,
    alternate: bool,
    identifier: u64,
    allows_repeat: bool,
    section_header: bool,
}

fn ms(obj: u64) -> Option<&'static mut MenuState> {
    st_of::<MenuState>(obj, "NSMenu")
}
fn is(obj: u64) -> Option<&'static mut ItemState> {
    st_of::<ItemState>(obj, "NSMenuItem")
}
fn copy_str(s: u64) -> u64 {
    if s == 0 { 0 } else { unsafe { objc::msg_send(s, "copy", &[]) } }
}

pub fn items_of(menu: u64) -> Vec<u64> {
    ms(menu).map(|m| m.items.clone()).unwrap_or_default()
}

/// A menu decoded from a nib: hook up the special menus by their IB name.
pub fn nib_menu_loaded(menu: u64, owner: u64) {
    let name = ms(menu).map(|m| m.name.clone()).unwrap_or_default();
    let app = super::app::NS_APP.load(std::sync::atomic::Ordering::SeqCst);
    if app == 0 || owner != app {
        return;
    }
    match name.as_str() {
        "_NSMainMenu" => unsafe {
            objc::msg_send(app, "setMainMenu:", &[menu]);
        },
        "_NSWindowsMenu" => unsafe {
            objc::msg_send(app, "setWindowsMenu:", &[menu]);
        },
        "_NSServicesMenu" => unsafe {
            objc::msg_send(app, "setServicesMenu:", &[menu]);
        },
        "_NSHelpMenu" => unsafe {
            objc::msg_send(app, "setHelpMenu:", &[menu]);
        },
        _ => {}
    }
}

pub fn main_menu_changed(_menu: u64) {}

/// Whether `item` is enabled now (autoenabling asks the target through validateMenuItem:).
pub fn validate(item: u64) -> bool {
    let Some(st) = is(item) else { return false };
    if st.hidden || st.separator {
        return false;
    }
    let menu = st.menu;
    let auto = ms(menu).map(|m| m.autoenables).unwrap_or(true);
    if !auto {
        return st.enabled;
    }
    let action = st.action;
    if action == 0 {
        return st.submenu != 0;
    }
    let app = super::app::shared();
    let target = super::app::target_for_action(app, action, st.target);
    if target == 0 {
        return false;
    }
    let v = if responds(target, "validateMenuItem:") {
        (unsafe { objc::msg_send(target, "validateMenuItem:", &[item]) } & 0xff) != 0
    } else if responds(target, "validateUserInterfaceItem:") {
        (unsafe { objc::msg_send(target, "validateUserInterfaceItem:", &[item]) } & 0xff) != 0
    } else {
        true
    };
    if let Some(s) = is(item) {
        s.enabled = v;
    }
    v
}

fn key_matches(item: u64, ev: &event::Ev) -> bool {
    let Some(st) = is(item) else { return false };
    if st.key.is_empty() {
        return false;
    }
    let key = st.key.clone();
    let mut want = st.mods & keys::DEVICE_INDEPENDENT & (keys::COMMAND | keys::OPTION | keys::CONTROL | keys::SHIFT | keys::FUNCTION);
    let mut key_chars = key.clone();
    // An uppercase letter as key equivalent implies Shift.
    if key.chars().count() == 1 {
        let c = key.chars().next().unwrap();
        if c.is_uppercase() {
            want |= keys::SHIFT;
            key_chars = c.to_lowercase().collect();
        }
    }
    let have = ev.mods & (keys::COMMAND | keys::OPTION | keys::CONTROL | keys::SHIFT | (want & keys::FUNCTION));
    if have != want {
        return false;
    }
    let ign = ev.chars_ign.to_lowercase();
    ign == key_chars || ev.chars == key
}

fn perform_item(item: u64) {
    let (action, target, menu) = match is(item) {
        Some(s) => (s.action, s.target, s.menu),
        None => return,
    };
    post_notification("NSMenuWillSendActionNotification", menu);
    super::app::send_action(action, target, item);
    post_notification("NSMenuDidSendActionNotification", menu);
}

pub fn perform_key_equivalent(menu: u64, ev: u64) -> bool {
    let Some(e) = event::get(ev) else { return false };
    if e.ty != event::KEY_DOWN {
        return false;
    }
    let d = ms(menu).map(|m| m.delegate).unwrap_or(0);
    if d != 0 && responds(d, "menuHasKeyEquivalent:forEvent:target:action:") {
        let mut target = 0u64;
        let mut action = 0u64;
        let has = (unsafe { objc::msg_send(d, "menuHasKeyEquivalent:forEvent:target:action:", &[menu, ev, &mut target as *mut u64 as u64, &mut action as *mut u64 as u64]) } & 0xff) != 0;
        if !has {
            return false;
        }
    }
    if d != 0 && responds(d, "menuNeedsUpdate:") {
        unsafe { objc::msg_send(d, "menuNeedsUpdate:", &[menu]) };
    }
    for item in items_of(menu) {
        if is(item).map(|s| s.hidden).unwrap_or(true) {
            continue;
        }
        let sub = is(item).map(|s| s.submenu).unwrap_or(0);
        if sub != 0 {
            if (unsafe { objc::msg_send(sub, "performKeyEquivalent:", &[ev]) } & 0xff) != 0 {
                return true;
            }
            continue;
        }
        if key_matches(item, &e) {
            if validate(item) {
                perform_item(item);
                return true;
            }
            return false;
        }
    }
    false
}

pub fn register() {
    register_services_menu();
    let _ = root("NSMenu")
        .meta("menuBarVisible", ret_no as *const (), "B@:")
        .meta("setMenuBarVisible:", nop1 as *const (), "v@:B")
        .inst("menuBarHeight", m_menubar_height as *const (), "d@:")
        .inst("size", m_size as *const (), "{CGSize=dd}@:")
        .inst("initWithTitle:", m_init_title as *const (), "@@:@")
        .inst("init", m_init as *const (), "@@:")
        .inst("initWithCoder:", m_init_coder as *const (), "@@:@")
        .inst("title", m_title as *const (), "@@:")
        .inst("setTitle:", m_set_title as *const (), "v@:@")
        .inst("addItem:", m_add as *const (), "v@:@")
        .inst("addItemWithTitle:action:keyEquivalent:", m_add_title as *const (), "@@:@:@")
        .inst("insertItem:atIndex:", m_insert as *const (), "v@:@q")
        .inst("insertItemWithTitle:action:keyEquivalent:atIndex:", m_insert_title as *const (), "@@:@:@q")
        .inst("removeItem:", m_remove as *const (), "v@:@")
        .inst("removeItemAtIndex:", m_remove_at as *const (), "v@:q")
        .inst("removeAllItems", m_remove_all as *const (), "v@:")
        .inst("itemAtIndex:", m_at as *const (), "@@:q")
        .inst("itemWithTitle:", m_with_title as *const (), "@@:@")
        .inst("itemWithTag:", m_with_tag as *const (), "@@:q")
        .inst("indexOfItem:", m_index as *const (), "q@:@")
        .inst("indexOfItemWithTitle:", m_index_title as *const (), "q@:@")
        .inst("indexOfItemWithTag:", m_index_tag as *const (), "q@:q")
        .inst("indexOfItemWithSubmenu:", m_index_sub as *const (), "q@:@")
        .inst("indexOfItemWithTarget:andAction:", m_index_ta as *const (), "q@:@:")
        .inst("numberOfItems", m_count as *const (), "q@:")
        .inst("itemArray", m_items as *const (), "@@:")
        .inst("items", m_items as *const (), "@@:")
        .inst("setItemArray:", m_set_items as *const (), "v@:@")
        .inst("setItems:", m_set_items as *const (), "v@:@")
        .inst("setAutoenablesItems:", m_set_auto as *const (), "v@:B")
        .inst("autoenablesItems", m_auto as *const (), "B@:")
        .inst("update", m_update as *const (), "v@:")
        .inst("setDelegate:", m_set_delegate as *const (), "v@:@")
        .inst("delegate", m_delegate as *const (), "@@:")
        .inst("supermenu", m_supermenu as *const (), "@@:")
        .inst("setSupermenu:", m_set_supermenu as *const (), "v@:@")
        .inst("setSubmenu:forItem:", m_set_sub_for as *const (), "v@:@@")
        .inst("itemChanged:", nop1 as *const (), "v@:@")
        .inst("performKeyEquivalent:", m_perform_key as *const (), "B@:@")
        .inst("performActionForItemAtIndex:", m_perform_index as *const (), "v@:q")
        .inst("minimumWidth", m_min_width as *const (), "d@:")
        .inst("setMinimumWidth:", m_set_min_width as *const (), "v@:d")
        .inst("font", m_font as *const (), "@@:")
        .inst("setFont:", m_set_font as *const (), "v@:@")
        .inst("showsStateColumn", m_shows_state as *const (), "B@:")
        .inst("setShowsStateColumn:", m_set_shows_state as *const (), "v@:B")
        .inst("identifier", m_ident as *const (), "@@:")
        .inst("setIdentifier:", m_set_ident as *const (), "v@:@")
        .inst("dealloc", m_dealloc as *const (), "v@:");
    let _ = root("NSMenuItem")
        .meta("separatorItem", i_separator as *const (), "@@:")
        .meta("sectionHeaderWithTitle:", i_section_header as *const (), "@@:@")
        .meta("writingToolsItems", i_empty_arr as *const (), "@@:")
        .meta("usesUserKeyEquivalents", ret_no as *const (), "B@:")
        .inst("initWithTitle:action:keyEquivalent:", i_init as *const (), "@@:@:@")
        .inst("init", i_init0 as *const (), "@@:")
        .inst("initWithCoder:", i_init_coder as *const (), "@@:@")
        .inst("title", i_title as *const (), "@@:")
        .inst("setTitle:", i_set_title as *const (), "v@:@")
        .inst("attributedTitle", i_attr as *const (), "@@:")
        .inst("setAttributedTitle:", i_set_attr as *const (), "v@:@")
        .inst("setAction:", i_set_action as *const (), "v@::")
        .inst("action", i_action as *const (), ":@:")
        .inst("setTarget:", i_set_target as *const (), "v@:@")
        .inst("target", i_target as *const (), "@@:")
        .inst("setKeyEquivalent:", i_set_key as *const (), "v@:@")
        .inst("keyEquivalent", i_key as *const (), "@@:")
        .inst("setKeyEquivalentModifierMask:", i_set_mods as *const (), "v@:Q")
        .inst("keyEquivalentModifierMask", i_mods as *const (), "Q@:")
        .inst("userKeyEquivalent", i_empty_str as *const (), "@@:")
        .inst("setSubmenu:", i_set_sub as *const (), "v@:@")
        .inst("submenu", i_sub as *const (), "@@:")
        .inst("hasSubmenu", i_has_sub as *const (), "B@:")
        .inst("menu", i_menu as *const (), "@@:")
        .inst("setMenu:", i_set_menu as *const (), "v@:@")
        .inst("parentItem", i_parent as *const (), "@@:")
        .inst("setEnabled:", i_set_enabled as *const (), "v@:B")
        .inst("isEnabled", i_enabled as *const (), "B@:")
        .inst("setState:", i_set_state as *const (), "v@:q")
        .inst("state", i_state as *const (), "q@:")
        .inst("setTag:", i_set_tag as *const (), "v@:q")
        .inst("tag", i_tag as *const (), "q@:")
        .inst("setHidden:", i_set_hidden as *const (), "v@:B")
        .inst("isHidden", i_hidden as *const (), "B@:")
        .inst("isHiddenOrHasHiddenAncestor", i_hidden as *const (), "B@:")
        .inst("setImage:", i_set_image as *const (), "v@:@")
        .inst("image", i_image as *const (), "@@:")
        .inst("setPreferredImageVisibility:", nop1 as *const (), "v@:q")
        .inst("preferredImageVisibility", ret_zero as *const (), "q@:")
        .inst("setBadge:", nop1 as *const (), "v@:@")
        .inst("badge", ret_zero as *const (), "@@:")
        .inst("setSubtitle:", nop1 as *const (), "v@:@")
        .inst("subtitle", i_empty_str as *const (), "@@:")
        .inst("setAllowsAutomaticKeyEquivalentLocalization:", nop1 as *const (), "v@:B")
        .inst("setAllowsAutomaticKeyEquivalentMirroring:", nop1 as *const (), "v@:B")
        .inst("setOnStateImage:", i_set_on_image as *const (), "v@:@")
        .inst("onStateImage", i_on_image as *const (), "@@:")
        .inst("setOffStateImage:", i_set_off_image as *const (), "v@:@")
        .inst("offStateImage", i_off_image as *const (), "@@:")
        .inst("setMixedStateImage:", i_set_mixed_image as *const (), "v@:@")
        .inst("mixedStateImage", i_mixed_image as *const (), "@@:")
        .inst("isSeparatorItem", i_is_sep as *const (), "B@:")
        .inst("isSectionHeader", i_is_header as *const (), "B@:")
        .inst("setRepresentedObject:", i_set_repr as *const (), "v@:@")
        .inst("representedObject", i_repr as *const (), "@@:")
        .inst("setToolTip:", i_set_tip as *const (), "v@:@")
        .inst("toolTip", i_tip as *const (), "@@:")
        .inst("setIndentationLevel:", i_set_indent as *const (), "v@:q")
        .inst("indentationLevel", i_indent as *const (), "q@:")
        .inst("setView:", i_set_view as *const (), "v@:@")
        .inst("view", i_view as *const (), "@@:")
        .inst("setAlternate:", i_set_alt as *const (), "v@:B")
        .inst("isAlternate", i_alt as *const (), "B@:")
        .inst("isHighlighted", ret_no as *const (), "B@:")
        .inst("setAllowsKeyEquivalentWhenHidden:", i_set_repeat as *const (), "v@:B")
        .inst("identifier", i_ident as *const (), "@@:")
        .inst("setIdentifier:", i_set_ident as *const (), "v@:@")
        .inst("copyWithZone:", i_copy as *const (), "@@:^v")
        .inst("dealloc", i_dealloc as *const (), "v@:");
    register_status_bar();
}


unsafe extern "C" fn m_menubar_height(_: u64, _: u64) -> f64 {
    24.0
}
extern "C" fn m_size(_: u64, _: u64) -> NSSize {
    size(200.0, 24.0)
}
extern "C" fn m_init(this: u64, _: u64) -> u64 { unsafe { m_init_title(this, 0, 0) } }
unsafe extern "C" fn m_init_title(this: u64, _: u64, title: u64) -> u64 {
    if let Some(m) = ms(this) {
        m.title = copy_str(title);
        m.autoenables = true;
    }
    this
}
unsafe extern "C" fn m_init_coder(this: u64, _: u64, coder: u64) -> u64 {
    let title = super::nib::coder_object(coder, "NSTitle");
    unsafe { m_init_title(this, 0, title) };
    if let Some(n) = super::nib::coder_string(coder, "NSName") {
        if let Some(m) = ms(this) {
            m.name = n;
        }
    }
    if let Some(m) = ms(this) {
        m.autoenables = !super::nib::coder_bool(coder, "NSNoAutoenable").unwrap_or(false);
    }
    let items = super::nib::coder_object(coder, "NSMenuItems");
    if items != 0 {
        let n = unsafe { objc::msg_send(items, "count", &[]) };
        for i in 0..n {
            let it = unsafe { objc::msg_send(items, "objectAtIndex:", &[i]) };
            unsafe { m_add(this, 0, it) };
        }
    }
    this
}
unsafe extern "C" fn m_title(this: u64, _: u64) -> u64 {
    let t = ms(this).map(|m| m.title).unwrap_or(0);
    if t != 0 { t } else { ns("") }
}
unsafe extern "C" fn m_set_title(this: u64, _: u64, t: u64) {
    if let Some(m) = ms(this) {
        m.title = copy_str(t);
    }
}
fn attach(menu: u64, item: u64) {
    if let Some(s) = is(item) {
        s.menu = menu;
        let sub = s.submenu;
        if sub != 0 {
            if let Some(m) = ms(sub) {
                m.supermenu = menu;
            }
        }
    }
}
unsafe extern "C" fn m_add(this: u64, _: u64, item: u64) {
    if item == 0 {
        return;
    }
    retain_obj(item);
    if let Some(m) = ms(this) {
        m.items.push(item);
    }
    attach(this, item);
    post_notification("NSMenuDidAddItemNotification", this);
}
unsafe extern "C" fn m_add_title(this: u64, _: u64, title: u64, action: u64, key: u64) -> u64 {
    let item = unsafe { objc::msg_send(class("NSMenuItem"), "alloc", &[]) };
    let item = unsafe { i_init(item, 0, title, action, key) };
    unsafe { m_add(this, 0, item) };
    release_obj(item);
    item
}
unsafe extern "C" fn m_insert(this: u64, _: u64, item: u64, index: i64) {
    if item == 0 {
        return;
    }
    retain_obj(item);
    if let Some(m) = ms(this) {
        let i = (index.max(0) as usize).min(m.items.len());
        m.items.insert(i, item);
    }
    attach(this, item);
}
unsafe extern "C" fn m_insert_title(this: u64, _: u64, title: u64, action: u64, key: u64, index: i64) -> u64 {
    let item = unsafe { objc::msg_send(class("NSMenuItem"), "alloc", &[]) };
    let item = unsafe { i_init(item, 0, title, action, key) };
    unsafe { m_insert(this, 0, item, index) };
    release_obj(item);
    item
}
fn remove_index(this: u64, index: usize) {
    let item = ms(this).and_then(|m| if index < m.items.len() { Some(m.items.remove(index)) } else { None });
    if let Some(it) = item {
        if let Some(s) = is(it) {
            s.menu = 0;
        }
        release_obj(it);
    }
}
unsafe extern "C" fn m_remove(this: u64, _: u64, item: u64) {
    if let Some(i) = items_of(this).iter().position(|x| *x == item) {
        remove_index(this, i);
    }
}
unsafe extern "C" fn m_remove_at(this: u64, _: u64, index: i64) {
    if index >= 0 {
        remove_index(this, index as usize);
    }
}
unsafe extern "C" fn m_remove_all(this: u64, _: u64) {
    while !items_of(this).is_empty() {
        remove_index(this, 0);
    }
}
unsafe extern "C" fn m_at(this: u64, _: u64, index: i64) -> u64 {
    if index < 0 {
        return 0;
    }
    items_of(this).get(index as usize).copied().unwrap_or(0)
}
fn title_of(item: u64) -> String {
    is(item).map(|s| text(s.title)).unwrap_or_default()
}
unsafe extern "C" fn m_with_title(this: u64, _: u64, t: u64) -> u64 {
    let want = text(t);
    items_of(this).into_iter().find(|i| title_of(*i) == want).unwrap_or(0)
}
unsafe extern "C" fn m_with_tag(this: u64, _: u64, tag: i64) -> u64 {
    items_of(this).into_iter().find(|i| is(*i).map(|s| s.tag == tag).unwrap_or(false)).unwrap_or(0)
}
unsafe extern "C" fn m_index(this: u64, _: u64, item: u64) -> i64 { items_of(this).iter().position(|x| *x == item).map(|i| i as i64).unwrap_or(-1) }
unsafe extern "C" fn m_index_title(this: u64, _: u64, t: u64) -> i64 {
    let want = text(t);
    items_of(this).iter().position(|i| title_of(*i) == want).map(|i| i as i64).unwrap_or(-1)
}
unsafe extern "C" fn m_index_tag(this: u64, _: u64, tag: i64) -> i64 {
    items_of(this).iter().position(|i| is(*i).map(|s| s.tag == tag).unwrap_or(false)).map(|i| i as i64).unwrap_or(-1)
}
unsafe extern "C" fn m_index_sub(this: u64, _: u64, sub: u64) -> i64 {
    items_of(this).iter().position(|i| is(*i).map(|s| s.submenu == sub).unwrap_or(false)).map(|i| i as i64).unwrap_or(-1)
}
unsafe extern "C" fn m_index_ta(this: u64, _: u64, target: u64, action: u64) -> i64 {
    items_of(this)
        .iter()
        .position(|i| is(*i).map(|s| s.target == target && (action == 0 || s.action == action)).unwrap_or(false))
        .map(|i| i as i64)
        .unwrap_or(-1)
}
unsafe extern "C" fn m_count(this: u64, _: u64) -> i64 { items_of(this).len() as i64 }
unsafe extern "C" fn m_items(this: u64, _: u64) -> u64 { array_of(&items_of(this)) }
unsafe extern "C" fn m_set_items(this: u64, s: u64, arr: u64) {
    unsafe { m_remove_all(this, s) };
    let n = unsafe { objc::msg_send(arr, "count", &[]) };
    for i in 0..n {
        let it = unsafe { objc::msg_send(arr, "objectAtIndex:", &[i]) };
        unsafe { m_add(this, s, it) };
    }
}
unsafe extern "C" fn m_set_auto(this: u64, _: u64, f: u64) {
    if let Some(m) = ms(this) {
        m.autoenables = f & 0xff != 0;
    }
}
unsafe extern "C" fn m_auto(this: u64, _: u64) -> u64 { yes(ms(this).map(|m| m.autoenables).unwrap_or(true)) }
unsafe extern "C" fn m_update(this: u64, _: u64) {
    let d = match ms(this) {
        Some(m) => {
            if m.updating {
                return;
            }
            m.updating = true;
            m.delegate
        }
        None => 0,
    };
    tell(d, "menuNeedsUpdate:", &[this]);
    for it in items_of(this) {
        validate(it);
    }
    if let Some(m) = ms(this) {
        m.updating = false;
    }
}
unsafe extern "C" fn m_set_delegate(this: u64, _: u64, d: u64) {
    if let Some(m) = ms(this) {
        m.delegate = d;
    }
}
unsafe extern "C" fn m_delegate(this: u64, _: u64) -> u64 { ms(this).map(|m| m.delegate).unwrap_or(0) }
unsafe extern "C" fn m_supermenu(this: u64, _: u64) -> u64 { ms(this).map(|m| m.supermenu).unwrap_or(0) }
unsafe extern "C" fn m_set_supermenu(this: u64, _: u64, s: u64) {
    if let Some(m) = ms(this) {
        m.supermenu = s;
    }
}
unsafe extern "C" fn m_set_sub_for(this: u64, _: u64, sub: u64, item: u64) {
    unsafe { objc::msg_send(item, "setSubmenu:", &[sub]) };
    if let Some(m) = ms(sub) {
        m.supermenu = this;
    }
}
unsafe extern "C" fn m_perform_key(this: u64, _: u64, ev: u64) -> u64 { yes(perform_key_equivalent(this, ev)) }
unsafe extern "C" fn m_perform_index(this: u64, _: u64, index: i64) {
    if let Some(it) = items_of(this).get(index.max(0) as usize).copied() {
        perform_item(it);
    }
}
unsafe extern "C" fn m_min_width(this: u64, _: u64) -> f64 { ms(this).map(|m| m.min_width).unwrap_or(0.0) }
unsafe extern "C" fn m_set_min_width(this: u64, _: u64, w: f64) {
    if let Some(m) = ms(this) {
        m.min_width = w;
    }
}
unsafe extern "C" fn m_font(this: u64, _: u64) -> u64 {
    let f = ms(this).map(|m| m.font).unwrap_or(0);
    if f != 0 { f } else { unsafe { send_f(class("NSFont"), "menuFontOfSize:", 0.0) } }
}
unsafe extern "C" fn m_set_font(this: u64, _: u64, f: u64) {
    retain_obj(f);
    if let Some(m) = ms(this) {
        m.font = f;
    }
}
unsafe extern "C" fn m_shows_state(this: u64, _: u64) -> u64 { yes(ms(this).map(|m| m.shows_state).unwrap_or(true)) }
unsafe extern "C" fn m_set_shows_state(this: u64, _: u64, f: u64) {
    if let Some(m) = ms(this) {
        m.shows_state = f & 0xff != 0;
    }
}
unsafe extern "C" fn m_ident(this: u64, _: u64) -> u64 { ms(this).map(|m| m.identifier).unwrap_or(0) }
unsafe extern "C" fn m_set_ident(this: u64, _: u64, v: u64) {
    if let Some(m) = ms(this) {
        m.identifier = copy_str(v);
    }
}
unsafe extern "C" fn m_dealloc(this: u64, sel: u64) {
    for it in items_of(this) {
        if let Some(s) = is(it) {
            s.menu = 0;
        }
        release_obj(it);
    }
    unsafe { slot_dealloc(this, sel) };
}

unsafe extern "C" fn i_init(this: u64, _: u64, title: u64, action: u64, key: u64) -> u64 {
    if let Some(s) = is(this) {
        s.title = copy_str(title);
        s.action = action;
        s.key = text(key);
        s.mods = keys::COMMAND;
        s.enabled = true;
    }
    this
}
unsafe extern "C" fn i_init0(this: u64, _: u64) -> u64 { unsafe { i_init(this, 0, 0, 0, 0) } }
unsafe extern "C" fn i_init_coder(this: u64, _: u64, coder: u64) -> u64 {
    let title = super::nib::coder_object(coder, "NSTitle");
    let key = super::nib::coder_object(coder, "NSKeyEquiv");
    unsafe { i_init(this, 0, title, 0, key) };
    let mods = super::nib::coder_int(coder, "NSKeyEquivModMask").unwrap_or(keys::COMMAND as i64);
    let sub = super::nib::coder_object(coder, "NSSubmenu");
    let sep = super::nib::coder_bool(coder, "NSIsSeparator").unwrap_or(false);
    let hidden = super::nib::coder_bool(coder, "NSIsHidden").unwrap_or(false);
    let disabled = super::nib::coder_bool(coder, "NSIsDisabled").unwrap_or(false);
    let tag = super::nib::coder_int(coder, "NSTag").unwrap_or(0);
    let state = super::nib::coder_int(coder, "NSState").unwrap_or(0);
    let alt = super::nib::coder_bool(coder, "NSIsAlternate").unwrap_or(false);
    let indent = super::nib::coder_int(coder, "NSIndent").unwrap_or(0);
    let image = super::nib::coder_object(coder, "NSImage");
    if let Some(s) = is(this) {
        s.mods = mods as u64;
        s.separator = sep;
        s.hidden = hidden;
        s.enabled = !disabled;
        s.tag = tag;
        s.state = state;
        s.alternate = alt;
        s.indent = indent;
    }
    if image != 0 {
        unsafe { i_set_image(this, 0, image) };
    }
    if sub != 0 {
        unsafe { i_set_sub(this, 0, sub) };
    }
    this
}
unsafe extern "C" fn i_empty_arr(_: u64, _: u64) -> u64 { empty_array() }
unsafe extern "C" fn i_separator(_: u64, _: u64) -> u64 {
    let it = unsafe { objc::msg_send(class("NSMenuItem"), "alloc", &[]) };
    let it = unsafe { i_init(it, 0, ns(""), 0, ns("")) };
    if let Some(s) = is(it) {
        s.separator = true;
        s.enabled = false;
    }
    objc::push_autorelease(it)
}
unsafe extern "C" fn i_section_header(_: u64, _: u64, title: u64) -> u64 {
    let it = unsafe { objc::msg_send(class("NSMenuItem"), "alloc", &[]) };
    let it = unsafe { i_init(it, 0, title, 0, ns("")) };
    if let Some(s) = is(it) {
        s.section_header = true;
        s.enabled = false;
    }
    objc::push_autorelease(it)
}
unsafe extern "C" fn i_title(this: u64, _: u64) -> u64 {
    let t = is(this).map(|s| s.title).unwrap_or(0);
    if t != 0 { t } else { ns("") }
}
unsafe extern "C" fn i_set_title(this: u64, _: u64, t: u64) {
    if let Some(s) = is(this) {
        s.title = copy_str(t);
    }
}
unsafe extern "C" fn i_attr(this: u64, _: u64) -> u64 { is(this).map(|s| s.attributed).unwrap_or(0) }
unsafe extern "C" fn i_set_attr(this: u64, _: u64, a: u64) {
    let a = copy_str(a);
    if let Some(s) = is(this) {
        s.attributed = a;
        if a != 0 {
            s.title = copy_str(unsafe { objc::msg_send(a, "string", &[]) });
        }
    }
}
unsafe extern "C" fn i_set_action(this: u64, _: u64, a: u64) {
    if let Some(s) = is(this) {
        s.action = a;
    }
}
unsafe extern "C" fn i_action(this: u64, _: u64) -> u64 { is(this).map(|s| s.action).unwrap_or(0) }
unsafe extern "C" fn i_set_target(this: u64, _: u64, t: u64) {
    if let Some(s) = is(this) {
        s.target = t;
    }
}
unsafe extern "C" fn i_target(this: u64, _: u64) -> u64 { is(this).map(|s| s.target).unwrap_or(0) }
unsafe extern "C" fn i_set_key(this: u64, _: u64, k: u64) {
    if let Some(s) = is(this) {
        s.key = text(k);
    }
}
unsafe extern "C" fn i_key(this: u64, _: u64) -> u64 { ns(&is(this).map(|s| s.key.clone()).unwrap_or_default()) }
unsafe extern "C" fn i_set_mods(this: u64, _: u64, m: u64) {
    if let Some(s) = is(this) {
        s.mods = m;
    }
}
unsafe extern "C" fn i_mods(this: u64, _: u64) -> u64 { is(this).map(|s| s.mods).unwrap_or(keys::COMMAND) }
unsafe extern "C" fn i_empty_str(_: u64, _: u64) -> u64 { ns("") }
unsafe extern "C" fn i_set_sub(this: u64, _: u64, m: u64) {
    retain_obj(m);
    let (old, menu) = match is(this) {
        Some(s) => (std::mem::replace(&mut s.submenu, m), s.menu),
        None => return,
    };
    if old != m {
        release_obj(old);
    }
    if m != 0 {
        if let Some(sm) = ms(m) {
            sm.supermenu = menu;
        }
    }
}
unsafe extern "C" fn i_sub(this: u64, _: u64) -> u64 { is(this).map(|s| s.submenu).unwrap_or(0) }
unsafe extern "C" fn i_has_sub(this: u64, _: u64) -> u64 { yes(is(this).map(|s| s.submenu != 0).unwrap_or(false)) }
unsafe extern "C" fn i_menu(this: u64, _: u64) -> u64 { is(this).map(|s| s.menu).unwrap_or(0) }
unsafe extern "C" fn i_set_menu(this: u64, _: u64, m: u64) {
    if let Some(s) = is(this) {
        s.menu = m;
    }
}
unsafe extern "C" fn i_parent(this: u64, _: u64) -> u64 {
    let menu = is(this).map(|s| s.menu).unwrap_or(0);
    let sup = ms(menu).map(|m| m.supermenu).unwrap_or(0);
    items_of(sup).into_iter().find(|i| is(*i).map(|s| s.submenu == menu).unwrap_or(false)).unwrap_or(0)
}
unsafe extern "C" fn i_set_enabled(this: u64, _: u64, f: u64) {
    if let Some(s) = is(this) {
        s.enabled = f & 0xff != 0;
    }
}
unsafe extern "C" fn i_enabled(this: u64, _: u64) -> u64 { yes(is(this).map(|s| s.enabled).unwrap_or(false)) }
unsafe extern "C" fn i_set_state(this: u64, _: u64, v: i64) {
    if let Some(s) = is(this) {
        s.state = v;
    }
}
unsafe extern "C" fn i_state(this: u64, _: u64) -> i64 { is(this).map(|s| s.state).unwrap_or(0) }
unsafe extern "C" fn i_set_tag(this: u64, _: u64, v: i64) {
    if let Some(s) = is(this) {
        s.tag = v;
    }
}
unsafe extern "C" fn i_tag(this: u64, _: u64) -> i64 { is(this).map(|s| s.tag).unwrap_or(0) }
unsafe extern "C" fn i_set_hidden(this: u64, _: u64, f: u64) {
    if let Some(s) = is(this) {
        s.hidden = f & 0xff != 0;
    }
}
unsafe extern "C" fn i_hidden(this: u64, _: u64) -> u64 { yes(is(this).map(|s| s.hidden).unwrap_or(false)) }
fn set_obj(slot: &mut u64, v: u64) {
    retain_obj(v);
    let old = std::mem::replace(slot, v);
    if old != v {
        release_obj(old);
    }
}
unsafe extern "C" fn i_set_image(this: u64, _: u64, v: u64) {
    if let Some(s) = is(this) {
        set_obj(&mut s.image, v);
    }
}
unsafe extern "C" fn i_image(this: u64, _: u64) -> u64 { is(this).map(|s| s.image).unwrap_or(0) }
unsafe extern "C" fn i_set_on_image(this: u64, _: u64, v: u64) {
    if let Some(s) = is(this) {
        set_obj(&mut s.on_image, v);
    }
}
unsafe extern "C" fn i_on_image(this: u64, _: u64) -> u64 { is(this).map(|s| s.on_image).unwrap_or(0) }
unsafe extern "C" fn i_set_off_image(this: u64, _: u64, v: u64) {
    if let Some(s) = is(this) {
        set_obj(&mut s.off_image, v);
    }
}
unsafe extern "C" fn i_off_image(this: u64, _: u64) -> u64 { is(this).map(|s| s.off_image).unwrap_or(0) }
unsafe extern "C" fn i_set_mixed_image(this: u64, _: u64, v: u64) {
    if let Some(s) = is(this) {
        set_obj(&mut s.mixed_image, v);
    }
}
unsafe extern "C" fn i_mixed_image(this: u64, _: u64) -> u64 { is(this).map(|s| s.mixed_image).unwrap_or(0) }
unsafe extern "C" fn i_is_sep(this: u64, _: u64) -> u64 { yes(is(this).map(|s| s.separator).unwrap_or(false)) }
unsafe extern "C" fn i_is_header(this: u64, _: u64) -> u64 { yes(is(this).map(|s| s.section_header).unwrap_or(false)) }
unsafe extern "C" fn i_set_repr(this: u64, _: u64, v: u64) {
    if let Some(s) = is(this) {
        set_obj(&mut s.represented, v);
    }
}
unsafe extern "C" fn i_repr(this: u64, _: u64) -> u64 { is(this).map(|s| s.represented).unwrap_or(0) }
unsafe extern "C" fn i_set_tip(this: u64, _: u64, v: u64) {
    if let Some(s) = is(this) {
        s.tooltip = copy_str(v);
    }
}
unsafe extern "C" fn i_tip(this: u64, _: u64) -> u64 { is(this).map(|s| s.tooltip).unwrap_or(0) }
unsafe extern "C" fn i_set_indent(this: u64, _: u64, v: i64) {
    if let Some(s) = is(this) {
        s.indent = v.clamp(0, 15);
    }
}
unsafe extern "C" fn i_indent(this: u64, _: u64) -> i64 { is(this).map(|s| s.indent).unwrap_or(0) }
unsafe extern "C" fn i_set_view(this: u64, _: u64, v: u64) {
    if let Some(s) = is(this) {
        set_obj(&mut s.view, v);
    }
}
unsafe extern "C" fn i_view(this: u64, _: u64) -> u64 { is(this).map(|s| s.view).unwrap_or(0) }
unsafe extern "C" fn i_set_alt(this: u64, _: u64, f: u64) {
    if let Some(s) = is(this) {
        s.alternate = f & 0xff != 0;
    }
}
unsafe extern "C" fn i_alt(this: u64, _: u64) -> u64 { yes(is(this).map(|s| s.alternate).unwrap_or(false)) }
unsafe extern "C" fn i_set_repeat(this: u64, _: u64, f: u64) {
    if let Some(s) = is(this) {
        s.allows_repeat = f & 0xff != 0;
    }
}
unsafe extern "C" fn i_ident(this: u64, _: u64) -> u64 { is(this).map(|s| s.identifier).unwrap_or(0) }
unsafe extern "C" fn i_set_ident(this: u64, _: u64, v: u64) {
    if let Some(s) = is(this) {
        s.identifier = copy_str(v);
    }
}
unsafe extern "C" fn i_copy(this: u64, _: u64, _: u64) -> u64 {
    let n = unsafe { objc::msg_send(class("NSMenuItem"), "alloc", &[]) };
    let Some(src) = is(this) else { return n };
    let (t, a, k, m, tag, st, en, img, sub) = (src.title, src.action, src.key.clone(), src.mods, src.tag, src.state, src.enabled, src.image, src.submenu);
    unsafe { i_init(n, 0, t, a, ns(&k)) };
    if let Some(d) = is(n) {
        d.mods = m;
        d.tag = tag;
        d.state = st;
        d.enabled = en;
        set_obj(&mut d.image, img);
    }
    if sub != 0 {
        let sc = unsafe { objc::msg_send(sub, "copy", &[]) };
        unsafe { i_set_sub(n, 0, sc) };
    }
    n
}
unsafe extern "C" fn i_dealloc(this: u64, sel: u64) {
    if let Some(s) = st_get::<ItemState>(this) {
        for o in [s.submenu, s.image, s.on_image, s.off_image, s.mixed_image, s.represented, s.view] {
            release_obj(o);
        }
    }
    unsafe { slot_dealloc(this, sel) };
}

fn register_services_menu() {
    let _ = root("_NSServiceEntry")
        .inst("bundleIdentifier", se_bundle as *const (), "@@:")
        .inst("title", se_title as *const (), "@@:")
        .inst("menuItemTitle", se_title as *const (), "@@:");
    let _ = root("_NSServicesMenuUpdater")
        .inst("populateMenu:withServiceEntries:forDisplay:", smu_populate as *const (), "v@:@@B")
        .inst("plugMenu:intoMenu:", smu_plug as *const (), "v@:@@");
}

unsafe extern "C" fn se_bundle(_this: u64, _: u64) -> u64 {
    ns("")
}
unsafe extern "C" fn se_title(_this: u64, _: u64) -> u64 {
    ns("")
}
unsafe extern "C" fn smu_populate(_this: u64, _: u64, menu: u64, entries: u64, _display: u8) {
    if menu == 0 || entries == 0 {
        return;
    }
    let count = unsafe { objc::msg_send(entries, "count", &[]) };
    for i in 0..count {
        let entry = unsafe { objc::msg_send(entries, "objectAtIndex:", &[i]) };
        let title = unsafe { objc::msg_send(entry, "menuItemTitle", &[]) };
        if title != 0 {
            unsafe { objc::msg_send(menu, "addItemWithTitle:action:keyEquivalent:", &[title, 0, ns("")]) };
        }
    }
}
unsafe extern "C" fn smu_plug(_this: u64, _: u64, sub: u64, into: u64) {
    if sub == 0 || into == 0 {
        return;
    }
    let title = unsafe { objc::msg_send(sub, "title", &[]) };
    let item = unsafe { objc::msg_send(into, "addItemWithTitle:action:keyEquivalent:", &[if title != 0 { title } else { ns("Services") }, 0, ns("")]) };
    if item != 0 {
        unsafe { objc::msg_send(item, "setSubmenu:", &[sub]) };
    }
}

struct StatusItemState {
    bar: u64,
    length: f64,
    button: u64,
    menu: u64,
    visible: bool,
    behavior: u64,
    autosave_name: String,
    title: String,
    image: u64,
    alt_image: u64,
    tooltip: String,
    target: u64,
    action: u64,
    enabled: bool,
    highlight_mode: bool,
}

static STATUS_ITEMS: std::sync::LazyLock<std::sync::Mutex<std::collections::HashMap<u64, StatusItemState>>> =
    std::sync::LazyLock::new(|| std::sync::Mutex::new(std::collections::HashMap::new()));
static SYSTEM_STATUS_BAR: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

fn register_status_bar() {
    let _ = sub("NSStatusBarButton", "NSButton")
        .inst("appearsDisabled", sbb_appears_disabled as *const (), "B@:")
        .inst("setAppearsDisabled:", sbb_set_appears_disabled as *const (), "v@:B");
    let _ = root("NSStatusBar")
        .meta("systemStatusBar", sb_system as *const (), "@@:")
        .inst("isVertical", ret_no as *const (), "B@:")
        .inst("thickness", sb_thickness as *const (), "d@:")
        .inst("statusItemWithLength:", sb_item_with_len as *const (), "@@:d")
        .inst("removeStatusItem:", sb_remove_item as *const (), "v@:@");
    let _ = root("NSStatusItem")
        .inst("statusBar", si_bar as *const (), "@@:")
        .inst("length", si_length as *const (), "d@:")
        .inst("setLength:", si_set_length as *const (), "v@:d")
        .inst("button", si_button as *const (), "@@:")
        .inst("menu", si_menu as *const (), "@@:")
        .inst("setMenu:", si_set_menu as *const (), "v@:@")
        .inst("isVisible", si_visible as *const (), "B@:")
        .inst("setVisible:", si_set_visible as *const (), "v@:B")
        .inst("behavior", si_behavior as *const (), "Q@:")
        .inst("setBehavior:", si_set_behavior as *const (), "v@:Q")
        .inst("autosaveName", si_autosave as *const (), "@@:")
        .inst("setAutosaveName:", si_set_autosave as *const (), "v@:@")
        .inst("title", si_title as *const (), "@@:")
        .inst("setTitle:", si_set_title as *const (), "v@:@")
        .inst("image", si_image as *const (), "@@:")
        .inst("setImage:", si_set_image as *const (), "v@:@")
        .inst("alternateImage", si_alt_image as *const (), "@@:")
        .inst("setAlternateImage:", si_set_alt_image as *const (), "v@:@")
        .inst("toolTip", si_tooltip as *const (), "@@:")
        .inst("setToolTip:", si_set_tooltip as *const (), "v@:@")
        .inst("target", si_target as *const (), "@@:")
        .inst("setTarget:", si_set_target as *const (), "v@:@")
        .inst("action", si_action as *const (), ":@:")
        .inst("setAction:", si_set_action as *const (), "v@::")
        .inst("isEnabled", si_enabled as *const (), "B@:")
        .inst("setEnabled:", si_set_enabled as *const (), "v@:B")
        .inst("highlightMode", si_highlight as *const (), "B@:")
        .inst("setHighlightMode:", si_set_highlight as *const (), "v@:B")
        .inst("dealloc", si_dealloc as *const (), "v@:");
}

unsafe extern "C" fn sbb_appears_disabled(_this: u64, _: u64) -> u8 { 0 }
unsafe extern "C" fn sbb_set_appears_disabled(_this: u64, _: u64, _v: u8) {}
unsafe extern "C" fn sb_system(cls_id: u64, _: u64) -> u64 {
    let cur = SYSTEM_STATUS_BAR.load(std::sync::atomic::Ordering::Acquire);
    if cur != 0 { return cur; }
    let obj = objc::msg_send(cls_id, "new", &[]);
    if SYSTEM_STATUS_BAR.compare_exchange(0, obj, std::sync::atomic::Ordering::Release, std::sync::atomic::Ordering::Acquire).is_err() {
        release_obj(obj);
        return SYSTEM_STATUS_BAR.load(std::sync::atomic::Ordering::Acquire);
    }
    obj
}
unsafe extern "C" fn sb_thickness(_this: u64, _: u64) -> f64 { 22.0 }
unsafe extern "C" fn sb_item_with_len(this: u64, _: u64, length: f64) -> u64 {
    let item = objc::msg_send(objc::class_by_name("NSStatusItem"), "new", &[]);
    let btn_cls = objc::class_by_name("NSStatusBarButton");
    let button = if btn_cls != 0 {
        let b = objc::msg_send(btn_cls, "alloc", &[]);
        objc::msg_send(b, "init", &[])
    } else { 0 };
    STATUS_ITEMS.lock().unwrap_or_else(|e| e.into_inner()).insert(item, StatusItemState {
        bar: this,
        length,
        button,
        menu: 0,
        visible: true,
        behavior: 0,
        autosave_name: String::new(),
        title: String::new(),
        image: 0,
        alt_image: 0,
        tooltip: String::new(),
        target: 0,
        action: 0,
        enabled: true,
        highlight_mode: true,
    });
    objc::msg_send(item, "autorelease", &[])
}
unsafe extern "C" fn sb_remove_item(_this: u64, _: u64, item: u64) {
    if let Some(st) = STATUS_ITEMS.lock().unwrap_or_else(|e| e.into_inner()).get_mut(&item) {
        st.visible = false;
    }
}
unsafe extern "C" fn si_bar(this: u64, _: u64) -> u64 {
    STATUS_ITEMS.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|s| s.bar).unwrap_or(0)
}
unsafe extern "C" fn si_length(this: u64, _: u64) -> f64 {
    STATUS_ITEMS.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|s| s.length).unwrap_or(-1.0)
}
unsafe extern "C" fn si_set_length(this: u64, _: u64, l: f64) {
    if let Some(s) = STATUS_ITEMS.lock().unwrap_or_else(|e| e.into_inner()).get_mut(&this) { s.length = l; }
}
unsafe extern "C" fn si_button(this: u64, _: u64) -> u64 {
    STATUS_ITEMS.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|s| s.button).unwrap_or(0)
}
unsafe extern "C" fn si_menu(this: u64, _: u64) -> u64 {
    STATUS_ITEMS.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|s| s.menu).unwrap_or(0)
}
unsafe extern "C" fn si_set_menu(this: u64, _: u64, m: u64) {
    retain_obj(m);
    let old = STATUS_ITEMS.lock().unwrap_or_else(|e| e.into_inner()).get_mut(&this).map(|s| std::mem::replace(&mut s.menu, m)).unwrap_or(0);
    release_obj(old);
}
unsafe extern "C" fn si_visible(this: u64, _: u64) -> u64 {
    u64::from(STATUS_ITEMS.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|s| s.visible).unwrap_or(false))
}
unsafe extern "C" fn si_set_visible(this: u64, _: u64, v: u8) {
    if let Some(s) = STATUS_ITEMS.lock().unwrap_or_else(|e| e.into_inner()).get_mut(&this) { s.visible = v != 0; }
}
unsafe extern "C" fn si_behavior(this: u64, _: u64) -> u64 {
    STATUS_ITEMS.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|s| s.behavior).unwrap_or(0)
}
unsafe extern "C" fn si_set_behavior(this: u64, _: u64, b: u64) {
    if let Some(s) = STATUS_ITEMS.lock().unwrap_or_else(|e| e.into_inner()).get_mut(&this) { s.behavior = b; }
}
unsafe extern "C" fn si_autosave(this: u64, _: u64) -> u64 {
    let v = STATUS_ITEMS.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|s| s.autosave_name.clone()).unwrap_or_default();
    if v.is_empty() { 0 } else { ns(&v) }
}
unsafe extern "C" fn si_set_autosave(this: u64, _: u64, name: u64) {
    let v = text(name);
    if let Some(s) = STATUS_ITEMS.lock().unwrap_or_else(|e| e.into_inner()).get_mut(&this) { s.autosave_name = v; }
}
unsafe extern "C" fn si_title(this: u64, _: u64) -> u64 {
    let v = STATUS_ITEMS.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|s| s.title.clone()).unwrap_or_default();
    ns(&v)
}
unsafe extern "C" fn si_set_title(this: u64, _: u64, t: u64) {
    let v = text(t);
    if let Some(s) = STATUS_ITEMS.lock().unwrap_or_else(|e| e.into_inner()).get_mut(&this) { s.title = v; }
}
unsafe extern "C" fn si_image(this: u64, _: u64) -> u64 {
    STATUS_ITEMS.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|s| s.image).unwrap_or(0)
}
unsafe extern "C" fn si_set_image(this: u64, _: u64, img: u64) {
    retain_obj(img);
    let old = STATUS_ITEMS.lock().unwrap_or_else(|e| e.into_inner()).get_mut(&this).map(|s| std::mem::replace(&mut s.image, img)).unwrap_or(0);
    release_obj(old);
}
unsafe extern "C" fn si_alt_image(this: u64, _: u64) -> u64 {
    STATUS_ITEMS.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|s| s.alt_image).unwrap_or(0)
}
unsafe extern "C" fn si_set_alt_image(this: u64, _: u64, img: u64) {
    retain_obj(img);
    let old = STATUS_ITEMS.lock().unwrap_or_else(|e| e.into_inner()).get_mut(&this).map(|s| std::mem::replace(&mut s.alt_image, img)).unwrap_or(0);
    release_obj(old);
}
unsafe extern "C" fn si_tooltip(this: u64, _: u64) -> u64 {
    let v = STATUS_ITEMS.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|s| s.tooltip.clone()).unwrap_or_default();
    ns(&v)
}
unsafe extern "C" fn si_set_tooltip(this: u64, _: u64, t: u64) {
    let v = text(t);
    if let Some(s) = STATUS_ITEMS.lock().unwrap_or_else(|e| e.into_inner()).get_mut(&this) { s.tooltip = v; }
}
unsafe extern "C" fn si_target(this: u64, _: u64) -> u64 {
    STATUS_ITEMS.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|s| s.target).unwrap_or(0)
}
unsafe extern "C" fn si_set_target(this: u64, _: u64, t: u64) {
    if let Some(s) = STATUS_ITEMS.lock().unwrap_or_else(|e| e.into_inner()).get_mut(&this) { s.target = t; }
}
unsafe extern "C" fn si_action(this: u64, _: u64) -> u64 {
    STATUS_ITEMS.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|s| s.action).unwrap_or(0)
}
unsafe extern "C" fn si_set_action(this: u64, _: u64, a: u64) {
    if let Some(s) = STATUS_ITEMS.lock().unwrap_or_else(|e| e.into_inner()).get_mut(&this) { s.action = a; }
}
unsafe extern "C" fn si_enabled(this: u64, _: u64) -> u64 {
    u64::from(STATUS_ITEMS.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|s| s.enabled).unwrap_or(true))
}
unsafe extern "C" fn si_set_enabled(this: u64, _: u64, v: u8) {
    if let Some(s) = STATUS_ITEMS.lock().unwrap_or_else(|e| e.into_inner()).get_mut(&this) { s.enabled = v != 0; }
}
unsafe extern "C" fn si_highlight(this: u64, _: u64) -> u64 {
    u64::from(STATUS_ITEMS.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|s| s.highlight_mode).unwrap_or(true))
}
unsafe extern "C" fn si_set_highlight(this: u64, _: u64, v: u8) {
    if let Some(s) = STATUS_ITEMS.lock().unwrap_or_else(|e| e.into_inner()).get_mut(&this) { s.highlight_mode = v != 0; }
}
unsafe extern "C" fn si_dealloc(this: u64, sel: u64) {
    if let Some(st) = STATUS_ITEMS.lock().unwrap_or_else(|e| e.into_inner()).remove(&this) {
        release_obj(st.button);
        release_obj(st.menu);
        release_obj(st.image);
        release_obj(st.alt_image);
    }
    slot_dealloc(this, sel);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_bar_and_status_item_lifecycle() {
        crate::frameworks::foundation::ensure();
        crate::frameworks::appkit::ensure();
        let bar_cls = objc::class_by_name("NSStatusBar");
        assert_ne!(bar_cls, 0);
        let bar1 = unsafe { objc::msg_send(bar_cls, "systemStatusBar", &[]) };
        let bar2 = unsafe { objc::msg_send(bar_cls, "systemStatusBar", &[]) };
        assert_ne!(bar1, 0);
        assert_eq!(bar1, bar2);

        let imp: unsafe extern "C" fn(u64, u64, f64) -> u64 = unsafe {
            std::mem::transmute(objc::find_method_imp(bar1, objc::selector("statusItemWithLength:")))
        };
        let item = unsafe { imp(bar1, objc::selector("statusItemWithLength:"), -1.0) };
        assert_ne!(item, 0);
        assert_eq!(unsafe { objc::msg_send(item, "isVisible", &[]) }, 1);
        assert_ne!(unsafe { objc::msg_send(item, "button", &[]) }, 0);
        let menu = unsafe { objc::msg_send(objc::class_by_name("NSMenu"), "new", &[]) };
        unsafe { objc::msg_send(item, "setMenu:", &[menu]) };
        assert_eq!(unsafe { objc::msg_send(item, "menu", &[]) }, menu);
        unsafe { objc::msg_send(bar1, "removeStatusItem:", &[item]) };
        assert_eq!(unsafe { objc::msg_send(item, "isVisible", &[]) }, 0);
        release_obj(menu);
    }
}

