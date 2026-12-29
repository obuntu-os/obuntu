//! `NSStatusBar` and its items: small pictures or words that an app keeps on the desktop's bar,
//! with a menu or something to do, by the protocol that bars on Linux have for it
//! (`StatusNotifierItem`, and `dbusmenu` for menus).
//!
//! Not provided: something dragged onto one, and a menu's items that are views of their own.

use crate::bus::{Bus, Message, Value};
use obuntu_abi_darwin::guest_call::GuestRect;
use obuntu_abi_darwin::queues;
use obuntu_abi_foundation::payload::{override_method, subclass};
use obuntu_abi_foundation::props::{self, load, load_or, properties, store, Kind};
use obuntu_abi_foundation::support::*;
use obuntu_bridge_appkit::{events, focus, menus};
use obuntu_bridge_cg::{CGPoint, CGRect, CGSize};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};

const WATCHER: &str = "org.kde.StatusNotifierWatcher";
const WATCHER_PATH: &str = "/StatusNotifierWatcher";
const ITEM: &str = "org.kde.StatusNotifierItem";
const MENU: &str = "com.canonical.dbusmenu";
const PROPERTIES: &str = "org.freedesktop.DBus.Properties";
const NO_MENU: &str = "/NO_DBUSMENU";
/// How high the bar's items are.
const HEIGHT: f64 = 24.0;

/// What a bar shows of one, as it was last seen on the main thread.
#[derive(Clone, Debug, Default, PartialEq)]
struct Shown {
    title: String,
    label: String,
    tip: String,
    picture: Option<(i32, i32, Vec<u8>)>,
    visible: bool,
    menu: bool,
    rows: Vec<Row>,
}
#[derive(Clone, Debug, Default, PartialEq)]
struct Row {
    id: i32,
    /// The row it is under, 0 for the menu itself.
    of: i32,
    title: String,
    line: bool,
    enabled: bool,
    ticks: Option<i32>,
    more: bool,
    picture: Vec<u8>,
    keys: Vec<String>,
}
struct One {
    item: Weak,
    shown: Shown,
    /// Each menu item that a bar was told of, by its number.
    known: Vec<(i32, Weak)>,
    revision: u32,
    pending: Arc<AtomicBool>,
    /// Its own, so that a bar drops it when this ends.
    bus: Option<Arc<Bus>>,
}
type All = HashMap<u32, One>;
fn all() -> MutexGuard<'static, All> {
    static A: OnceLock<Mutex<All>> = OnceLock::new();
    A.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner())
}
fn item_path(n: u32) -> String {
    format!("/StatusNotifierItem/{n}")
}
fn menu_path(n: u32) -> String {
    format!("/StatusNotifierMenu/{n}")
}

// ---------------------------------------------------------------- What there is to see

fn get(o: Id, k: &str) -> Id {
    send(o, k, &[])
}
fn words(o: Id, k: &str) -> String {
    string(get(o, k)).unwrap_or_default()
}
fn yes(o: Id, k: &str) -> bool {
    asks(o, k, &[])
}
fn button(item: Id) -> Id {
    load(item, "button") as Id
}
fn app_name() -> String {
    let b = send(class("NSBundle"), "mainBundle", &[]);
    let name = string(send(b, "objectForInfoDictionaryKey:", &[text("CFBundleName") as usize]));
    name.or_else(|| string(get(send(class("NSProcessInfo"), "processInfo", &[]), "processName"))).unwrap_or_default()
}
fn data(d: Id) -> Vec<u8> {
    if d.is_null() {
        return Vec::new();
    }
    let (at, n) = (get(d, "bytes") as *const u8, get(d, "length") as usize);
    if at.is_null() { Vec::new() } else { unsafe { std::slice::from_raw_parts(at, n) }.to_vec() }
}
/// A view's picture, as the protocol has it: each point with how much it covers first, and its
/// colours as they are and not with that in them.
fn picture(v: Id) -> Option<(i32, i32, Vec<u8>)> {
    let b = rect(v, "bounds");
    if b.size.width < 1.0 || b.size.height < 1.0 {
        return None;
    }
    let m = |k: &str| obuntu_abi_objc::selector::intern_sel(k);
    let of = |k: &str| obuntu_abi_objc::runtime::class_getMethodImplementation(obuntu_abi_objc::runtime::object_getClass(v), m(k)) as usize;
    let r = [b.origin.x, b.origin.y, b.size.width, b.size.height];
    let rep = obuntu_abi_darwin::guest_call::call_c_with_rect(of("bitmapImageRepForCachingDisplayInRect:"), &[v as u64, m("bitmapImageRepForCachingDisplayInRect:") as u64], guest_rect(r)) as Id;
    if rep.is_null() {
        return None;
    }
    obuntu_abi_darwin::guest_call::call_c_with_rect(of("cacheDisplayInRect:toBitmapImageRep:"), &[v as u64, m("cacheDisplayInRect:toBitmapImageRep:") as u64, rep as u64], guest_rect(r));
    let (w, h, row) = (get(rep, "pixelsWide") as usize, get(rep, "pixelsHigh") as usize, get(rep, "bytesPerRow") as usize);
    let at = get(rep, "bitmapData") as *const u8;
    if at.is_null() || w == 0 || h == 0 || row < w * 4 {
        return None;
    }
    let all = unsafe { std::slice::from_raw_parts(at, row * h) };
    let mut out = Vec::with_capacity(w * h * 4);
    for line in all.chunks_exact(row) {
        for p in line[..w * 4].chunks_exact(4) {
            let plain = |c: u8| if p[3] == 0 { 0 } else { (c as u32 * 255 / p[3] as u32).min(255) as u8 };
            out.extend([p[3], plain(p[0]), plain(p[1]), plain(p[2])]);
        }
    }
    // One with nothing on it is none.
    out.chunks_exact(4).any(|p| p[0] != 0).then_some((w as i32, h as i32, out))
}
fn guest_rect([x, y, w, h]: [f64; 4]) -> GuestRect {
    GuestRect { x, y, w, h }
}
fn rect(o: Id, k: &str) -> CGRect {
    let s = obuntu_abi_objc::selector::intern_sel(k);
    let f = obuntu_abi_objc::runtime::class_getMethodImplementation(obuntu_abi_objc::runtime::object_getClass(o), s) as usize;
    let [x, y, w, h] = obuntu_abi_darwin::guest_call::call_c_for_four(f, &[o as u64, s as u64]);
    CGRect::new(x, y, w, h)
}
fn set_frame(v: Id, r: CGRect) {
    let s = obuntu_abi_objc::selector::intern_sel("setFrame:");
    let f = obuntu_abi_objc::runtime::class_getMethodImplementation(obuntu_abi_objc::runtime::object_getClass(v), s) as usize;
    obuntu_abi_darwin::guest_call::call_c_with_rect(f, &[v as u64, s as u64], guest_rect([r.origin.x, r.origin.y, r.size.width, r.size.height]));
}
/// The keys of a menu item, by the names that bars know.
fn keys(i: Id) -> Vec<String> {
    let key = words(i, "keyEquivalent");
    let Some(c) = key.chars().next() else { return Vec::new() };
    let held = get(i, "keyEquivalentModifierMask") as usize;
    let mut all: Vec<String> = [(1usize << 18, "Control"), (1 << 19, "Alt"), (1 << 17, "Shift"), (1 << 20, "Super")].iter().filter(|m| held & m.0 != 0).map(|m| m.1.to_owned()).collect();
    if c.is_uppercase() && held & 1 << 17 == 0 {
        all.push("Shift".into());
    }
    all.push(match c {
        '\r' => "Return".into(),
        '\t' => "Tab".into(),
        '\u{1b}' => "Escape".into(),
        ' ' => "space".into(),
        c => c.to_lowercase().collect(),
    });
    all
}
fn rows(menu: Id, of: i32, known: &mut Vec<(i32, Weak)>, last: &AtomicU32, out: &mut Vec<Row>, deep: u32) {
    const DEEPEST: u32 = 12;
    for i in list(get(menu, "itemArray")) {
        if yes(i, "isHidden") {
            continue;
        }
        let id = known.iter().find(|k| k.1.get() == i).map(|k| k.0).unwrap_or_else(|| {
            let id = last.fetch_add(1, Ordering::Relaxed) as i32 + 1;
            known.push((id, Weak::new(i)));
            id
        });
        let line = yes(i, "isSeparatorItem");
        let more = get(i, "submenu");
        let state = get(i, "state") as isize as i32;
        let image = get(i, "image");
        let png = if image.is_null() {
            Vec::new()
        } else {
            let rep = send(class("NSBitmapImageRep"), "imageRepWithData:", &[get(image, "TIFFRepresentation") as usize]);
            const PNG: usize = 4;
            if rep.is_null() { Vec::new() } else { data(send(rep, "representationUsingType:properties:", &[PNG, get(class("NSDictionary"), "dictionary") as usize])) }
        };
        out.push(Row { id, of, title: words(i, "title"), line, enabled: !line && yes(i, "isEnabled"), ticks: (state != 0).then_some(if state < 0 { -1 } else { 1 }), more: !more.is_null(), picture: png, keys: if line { Vec::new() } else { keys(i) } });
        if !more.is_null() && deep < DEEPEST {
            rows(more, id, known, last, out, deep + 1);
        }
    }
}
fn look(item: Id, known: &mut Vec<(i32, Weak)>) -> Shown {
    static LAST: AtomicU32 = AtomicU32::new(0);
    let b = button(item);
    let title = words(b, "title");
    let mut size = obuntu_abi_foundation::props::load(item, "length");
    let own = load(item, "view") as Id;
    let shows = if own.is_null() { b } else { own };
    if own.is_null() {
        // As long as the app says, square, or as what is in it needs.
        let s = obuntu_abi_objc::selector::intern_sel("intrinsicContentSize");
        let f = obuntu_abi_objc::runtime::class_getMethodImplementation(obuntu_abi_objc::runtime::object_getClass(b), s) as usize;
        let (needs, _) = obuntu_abi_darwin::guest_call::call_c_for_pair(f, &[b as u64, s as u64], &[]);
        let l = f64::from_bits(size);
        size = if l > 0.0 { l } else if l == -2.0 { HEIGHT } else { needs.clamp(HEIGHT * 0.5, 400.0) }.to_bits();
        set_frame(b, CGRect { origin: CGPoint { x: 0.0, y: 0.0 }, size: CGSize { width: f64::from_bits(size), height: HEIGHT } });
    }
    let menu = load(item, "menu") as Id;
    let mut all = Vec::new();
    known.retain(|k| !k.1.is_gone());
    if !menu.is_null() {
        rows(menu, 0, known, &LAST, &mut all, 0);
    }
    let tip = words(b, "toolTip");
    Shown {
        label: title.clone(),
        title: if title.is_empty() { app_name() } else { title },
        tip,
        picture: picture(shows),
        visible: load_or(item, "visible", 1) != 0,
        menu: !menu.is_null(),
        rows: all,
    }
}

// ---------------------------------------------------------------- What bars ask

fn pixmap(p: &Option<(i32, i32, Vec<u8>)>) -> Value {
    let one = p.iter().map(|(w, h, b)| Value::Struct(vec![Value::I32(*w), Value::I32(*h), Value::Array("y".into(), b.iter().map(|b| Value::Byte(*b)).collect())]));
    Value::Array("(iiay)".into(), one.collect())
}
fn item_properties(n: u32, s: &Shown) -> Vec<(&'static str, Value)> {
    let empty = || pixmap(&None);
    vec![
        ("Category", "ApplicationStatus".into()),
        ("Id", app_id().as_str().into()),
        ("Title", s.title.as_str().into()),
        ("Status", if s.visible { "Active" } else { "Passive" }.into()),
        ("WindowId", Value::I32(0)),
        ("IconName", "".into()),
        ("IconPixmap", pixmap(&s.picture)),
        ("OverlayIconName", "".into()),
        ("OverlayIconPixmap", empty()),
        ("AttentionIconName", "".into()),
        ("AttentionIconPixmap", empty()),
        ("AttentionMovieName", "".into()),
        ("ToolTip", Value::Struct(vec!["".into(), empty(), if s.tip.is_empty() { s.title.as_str() } else { &s.tip }.into(), "".into()])),
        // The bar opens the menu for either button then.
        ("ItemIsMenu", Value::Bool(s.menu)),
        ("Menu", Value::Path(if s.menu { menu_path(n) } else { NO_MENU.into() })),
        ("XAyatanaLabel", s.label.as_str().into()),
    ]
}
fn app_id() -> String {
    static ID: OnceLock<String> = OnceLock::new();
    ID.get_or_init(|| pooled(|| string(get(send(class("NSBundle"), "mainBundle", &[]), "bundleIdentifier"))).unwrap_or_else(|| "mac-app".into())).clone()
}
fn menu_properties() -> Vec<(&'static str, Value)> {
    vec![("Version", Value::U32(3)), ("Status", "normal".into()), ("TextDirection", "ltr".into()), ("IconThemePath", Value::strings(&[]))]
}
/// What any object answers of its properties.
fn asked_property(m: &Message, own: &str, all: Vec<(&'static str, Value)>) -> Option<Vec<Value>> {
    if m.body.first().and_then(Value::text) != Some(own) {
        return None;
    }
    match m.member.as_str() {
        "GetAll" => Some(vec![Value::table(all)]),
        "Get" => {
            let k = m.body.get(1)?.text()?;
            all.into_iter().find(|p| p.0 == k).map(|p| vec![p.1.variant()])
        }
        _ => None,
    }
}
fn row_properties(r: &Row, wanted: &[&str]) -> Value {
    let mut all: Vec<(&str, Value)> = Vec::new();
    if r.line {
        all.push(("type", "separator".into()));
    } else {
        // One line under a letter means the key for it, which Macs do not have.
        all.push(("label", r.title.replace('_', "__").as_str().into()));
    }
    if !r.enabled {
        all.push(("enabled", Value::Bool(false)));
    }
    if let Some(t) = r.ticks {
        all.extend([("toggle-type", "checkmark".into()), ("toggle-state", Value::I32(t))]);
    }
    if r.more {
        all.push(("children-display", "submenu".into()));
    }
    if !r.picture.is_empty() {
        all.push(("icon-data", Value::Array("y".into(), r.picture.iter().map(|b| Value::Byte(*b)).collect())));
    }
    if !r.keys.is_empty() {
        let keys: Vec<&str> = r.keys.iter().map(String::as_str).collect();
        all.push(("shortcut", Value::Array("as".into(), vec![Value::strings(&keys)])));
    }
    Value::table(all.into_iter().filter(|p| wanted.is_empty() || wanted.contains(&p.0)).collect())
}
fn layout(rows: &[Row], of: i32, deep: i64, wanted: &[&str]) -> Value {
    let own = match rows.iter().find(|r| r.id == of) {
        Some(r) => row_properties(r, wanted),
        None => Value::table(vec![("children-display", "submenu".into())]),
    };
    let under = if deep == 0 { Vec::new() } else { rows.iter().filter(|r| r.of == of).map(|r| layout(rows, r.id, deep - 1, wanted).variant()).collect() };
    Value::Struct(vec![Value::I32(of), own, Value::Array("v".into(), under)])
}
fn shown(n: u32) -> Option<(Shown, u32)> {
    all().get(&n).map(|o| (o.shown.clone(), o.revision))
}
fn serve_menu(n: u32, m: &Message) -> Option<Vec<Value>> {
    let (s, revision) = shown(n)?;
    if m.interface == PROPERTIES {
        return asked_property(m, MENU, menu_properties());
    }
    let number = |i: usize| m.body.get(i).and_then(Value::number);
    let names = |i: usize| m.body.get(i).map(|v| v.items().iter().filter_map(Value::text).collect::<Vec<_>>()).unwrap_or_default();
    match m.member.as_str() {
        "GetLayout" => Some(vec![Value::U32(revision), layout(&s.rows, number(0)? as i32, number(1)?, &names(2))]),
        "GetGroupProperties" => {
            let ids: Vec<i64> = m.body.first()?.items().iter().filter_map(Value::number).collect();
            let names = names(1);
            let of = s.rows.iter().filter(|r| ids.is_empty() || ids.contains(&(r.id as i64)));
            Some(vec![Value::Array("(ia{sv})".into(), of.map(|r| Value::Struct(vec![Value::I32(r.id), row_properties(r, &names)])).collect())])
        }
        "GetProperty" => {
            let r = s.rows.iter().find(|r| Some(r.id as i64) == number(0))?;
            let p = row_properties(r, &[]);
            Some(vec![p.get(m.body.get(1)?.text()?)?.clone().variant()])
        }
        "Event" => {
            happened(n, number(0)? as i32, m.body.get(1)?.text()?);
            Some(vec![])
        }
        "EventGroup" => {
            for e in m.body.first()?.items() {
                if let [id, what, ..] = e.items() {
                    happened(n, id.number()? as i32, what.text()?);
                }
            }
            Some(vec![Value::Array("i".into(), vec![])])
        }
        "AboutToShow" => {
            opens(n, number(0)? as i32);
            // If it is another by then it is told so.
            Some(vec![Value::Bool(false)])
        }
        "AboutToShowGroup" => {
            m.body.first()?.items().iter().filter_map(Value::number).for_each(|id| opens(n, id as i32));
            Some(vec![Value::Array("i".into(), vec![]), Value::Array("i".into(), vec![])])
        }
        _ => None,
    }
}
fn serve_item(n: u32, m: &Message) -> Option<Vec<Value>> {
    let (s, _) = shown(n)?;
    if m.interface == PROPERTIES {
        return asked_property(m, ITEM, item_properties(n, &s));
    }
    let at = || (m.body.first().and_then(Value::number).unwrap_or(0) as f64, m.body.get(1).and_then(Value::number).unwrap_or(0) as f64);
    match m.member.as_str() {
        "Activate" => press(n, false, at()),
        "SecondaryActivate" | "ContextMenu" => press(n, true, at()),
        "ProvideXdgActivationToken" => {
            if let Some(t) = m.body.first().and_then(Value::text) {
                *TOKEN.lock().unwrap_or_else(|e| e.into_inner()) = Some(t.to_owned());
            }
        }
        "Scroll" => {}
        _ => return None,
    }
    Some(vec![])
}

// ---------------------------------------------------------------- What people do

static TOKEN: Mutex<Option<String>> = Mutex::new(None);
fn on_main(n: u32, f: impl FnOnce(Id) + Send + 'static) {
    let item = all().get(&n).map(|o| o.item.held());
    if let Some(item) = item.filter(|i| !i.get().is_null()) {
        queues::on_main_queue(move || {
            pooled(|| f(item.get()));
            refresh(n);
        });
    }
}
fn to_front() {
    let token = TOKEN.lock().unwrap_or_else(|e| e.into_inner()).take();
    if let Some(t) = token {
        focus::bring_to_front(&t);
    }
}
fn press(n: u32, right: bool, at: (f64, f64)) {
    on_main(n, move |item| {
        to_front();
        let b = button(item);
        // Where it is on the screen, which apps put their own windows by.
        let w = get(b, "window");
        let screen = rect(send(class("NSScreen"), "mainScreen", &[]), "frame");
        let width = rect(b, "frame").size.width;
        let s = obuntu_abi_objc::selector::intern_sel("setFrame:display:");
        let f = obuntu_abi_objc::runtime::class_getMethodImplementation(obuntu_abi_objc::runtime::object_getClass(w), s) as usize;
        obuntu_abi_darwin::guest_call::call_c_with_rect(f, &[w as u64, s as u64, 0], guest_rect([at.0 - width * 0.5, screen.size.height - at.1.max(HEIGHT), width, HEIGHT]));
        const LEFT_UP: u64 = 2;
        const RIGHT_UP: u64 = 4;
        let kind = if right { RIGHT_UP } else { LEFT_UP };
        let e = objc_autorelease(get(class("NSEvent"), "new"));
        store(e, "type", Kind::Int, kind);
        store(e, "window", Kind::Strong, w as u64);
        events::set_current_event(e);
        // The app says which buttons mean something, or it is the left one.
        let mask = load_or(item, "mask", 1 << LEFT_UP | 1 << 1);
        let action = get(b, "action");
        if action.is_null() || mask & (1 << kind | 1 << (kind - 1)) == 0 {
            if std::env::var_os("OBUNTU_MAC_TRACE_INPUT").is_some() {
                eprintln!("[input] the item on the bar has no use for a press: action {action:p}, kinds {mask:#x}, title {:?}", string(get(b, "title")));
            }
            return;
        }
        send(send(class("NSApplication"), "sharedApplication", &[]), "sendAction:to:from:", &[action as usize, get(b, "target") as usize, b as usize]);
    });
}
/// The menu that a row opens, or the item's own.
fn menu_of(n: u32, item: Id, row: i32) -> Id {
    if row == 0 {
        return load(item, "menu") as Id;
    }
    let i = all().get(&n).and_then(|o| o.known.iter().find(|k| k.0 == row).map(|k| k.1.held()));
    i.filter(|i| !i.get().is_null()).map_or(NIL, |i| get(i.get(), "submenu"))
}
fn opens(n: u32, row: i32) {
    on_main(n, move |item| {
        let m = menu_of(n, item, row);
        if !m.is_null() {
            menus::prepare(m);
        }
    });
}
fn happened(n: u32, row: i32, what: &str) {
    match what {
        "clicked" => on_main(n, move |_| {
            to_front();
            let i = all().get(&n).and_then(|o| o.known.iter().find(|k| k.0 == row).map(|k| k.1.held()));
            let Some(i) = i.filter(|i| !i.get().is_null()) else { return };
            let menu = get(i.get(), "menu");
            let place = send(menu, "indexOfItem:", &[i.get() as usize]) as isize;
            if place >= 0 && yes(i.get(), "isEnabled") {
                send(menu, "performActionForItemAtIndex:", &[place as usize]);
            }
        }),
        "closed" => on_main(n, move |item| {
            let m = menu_of(n, item, row);
            if !m.is_null() {
                menus::finished(m);
            }
        }),
        _ => {}
    }
}

// ---------------------------------------------------------------- Telling the bar

/// Looks at an item again and tells the bar what is other. On the main thread.
fn refresh(n: u32) {
    let Some((item, mut known)) = all().get_mut(&n).map(|o| {
        o.pending.store(false, Ordering::Release);
        (o.item.held(), std::mem::take(&mut o.known))
    }) else { return };
    if item.get().is_null() {
        return;
    }
    let new = pooled(|| look(item.get(), &mut known));
    let mut told: Vec<(String, &str, &str, Vec<Value>)> = Vec::new();
    {
        let mut a = all();
        let Some(o) = a.get_mut(&n) else { return };
        o.known = known;
        let old = std::mem::replace(&mut o.shown, new);
        let new = &o.shown;
        let mut tell = |is: bool, member, body| {
            if is {
                told.push((item_path(n), ITEM, member, body));
            }
        };
        tell(old.picture != new.picture, "NewIcon", vec![]);
        tell(old.title != new.title, "NewTitle", vec![]);
        tell(old.tip != new.tip || old.title != new.title, "NewToolTip", vec![]);
        tell(old.visible != new.visible, "NewStatus", vec![if new.visible { "Active" } else { "Passive" }.into()]);
        tell(old.menu != new.menu, "NewMenu", vec![]);
        tell(old.label != new.label, "XAyatanaNewLabel", vec![new.label.as_str().into(), new.label.as_str().into()]);
        if old.rows != new.rows {
            o.revision += 1;
            told.push((menu_path(n), MENU, "LayoutUpdated", vec![Value::U32(o.revision), Value::I32(0)]));
        }
    }
    if !told.is_empty() {
        let bus = all().get(&n).and_then(|o| o.bus.clone());
        if let Some(b) = bus {
            told.iter().for_each(|(path, interface, member, body)| b.signal(path, interface, member, body.clone()));
        }
    }
}
fn changed(item: Id) {
    let n = load(item, "number") as u32;
    let is_new = all().get(&n).is_some_and(|o| !o.pending.swap(true, Ordering::AcqRel));
    if is_new {
        // Once for all that changes now.
        queues::on_main_queue(move || refresh(n));
    }
}
fn announce(b: &Bus, n: u32) {
    let _ = b.call(WATCHER, WATCHER_PATH, WATCHER, "RegisterStatusNotifierItem", vec![item_path(n).as_str().into()]);
}
/// Offers an item to the bar that there is, and to one that comes later.
fn offer(n: u32) {
    let _ = obuntu_abi_darwin::gs_tls::spawn_named("status item", move || {
        let Some(b) = Bus::another() else { return };
        b.serve(&item_path(n), move |m| serve_item(n, m));
        b.serve(&menu_path(n), move |m| serve_menu(n, m));
        let again = Arc::downgrade(&b);
        let _ = b.hear("org.freedesktop.DBus", move |m| {
            let came = m.member == "NameOwnerChanged" && m.body.first().and_then(Value::text) == Some(WATCHER) && m.body.get(2).and_then(Value::text).is_some_and(|o| !o.is_empty());
            if let Some(b) = again.upgrade().filter(|_| came) {
                // This thread hears the answers, so another asks.
                let _ = obuntu_abi_darwin::gs_tls::spawn_named("status item", move || announce(&b, n));
            }
        });
        // It may be gone by now.
        match all().get_mut(&n) {
            Some(o) => o.bus = Some(b.clone()),
            None => return b.end(),
        }
        announce(&b, n);
    });
}

// ---------------------------------------------------------------- What apps call

extern "C-unwind" fn new_item(bar: Id, _: Sel, length: f64) -> Id {
    static LAST: AtomicU32 = AtomicU32::new(0);
    let n = LAST.fetch_add(1, Ordering::Relaxed) + 1;
    let item = objc_autorelease(get(class("NSStatusItem"), "new"));
    let b = objc_autorelease(send(send(class("NSStatusBarButton"), "alloc", &[]), "init", &[]));
    send(b, "setBordered:", &[0]);
    let w = objc_autorelease(send(send(class("NSStatusBarWindow"), "alloc", &[]), "init", &[]));
    send(w, "setReleasedWhenClosed:", &[0]);
    send(get(w, "contentView"), "addSubview:", &[b as usize]);
    // The window keeps the button, and the button its item's window.
    store(item, "window", Kind::Strong, w as u64);
    store(item, "button", Kind::Strong, b as u64);
    store(b, "statusItem", Kind::Assign, item as u64);
    store(item, "statusBar", Kind::Assign, bar as u64);
    store(item, "length", Kind::Real, length.to_bits());
    store(item, "number", Kind::Int, n as u64);
    let one = One { item: Weak::new(item), shown: Shown { visible: true, ..Default::default() }, known: Vec::new(), revision: 1, pending: Arc::new(AtomicBool::new(true)), bus: None };
    all().insert(n, one);
    queues::on_main_queue(move || {
        refresh(n);
        // An app that let go of it at once does not want it.
        if all().contains_key(&n) {
            offer(n);
        }
    });
    item
}
fn end(item: Id) {
    let n = load(item, "number") as u32;
    let one = all().remove(&n);
    if let Some(o) = one {
        store(button(item), "statusItem", Kind::Assign, 0);
        o.bus.iter().for_each(|b| b.end());
    }
}
extern "C-unwind" fn remove(_: Id, _: Sel, item: Id) {
    if is_a(item, "NSStatusItem") {
        end(item);
    }
}
extern "C-unwind" fn gone(this: Id, _: Sel) {
    end(this);
}
extern "C-unwind" fn thickness(_: Id, _: Sel) -> f64 {
    HEIGHT
}
extern "C-unwind" fn no(_: Id, _: Sel) -> bool {
    false
}
/// Each setter does as it did, and has the bar told.
macro_rules! tells {
    ($name:ident, $key:literal, $kind:expr) => {
        extern "C-unwind" fn $name(this: Id, _: Sel, v: u64) {
            store(this, $key, $kind, v);
            changed(this);
        }
    };
}
tells!(set_menu, "menu", Kind::Strong);
tells!(set_view, "view", Kind::Strong);
extern "C-unwind" fn set_visible(this: Id, _: Sel, yes: bool) {
    store(this, "visible", Kind::Int, yes as u64);
    changed(this);
}
extern "C-unwind" fn is_visible(this: Id, _: Sel) -> bool {
    load_or(this, "visible", 1) != 0
}
extern "C-unwind" fn set_length(this: Id, _: Sel, l: f64) {
    store(this, "length", Kind::Real, l.to_bits());
    changed(this);
}
extern "C-unwind" fn length(this: Id, _: Sel) -> f64 {
    f64::from_bits(load(this, "length"))
}
extern "C-unwind" fn pop_up(this: Id, _: Sel, menu: Id) {
    // The bar opens the menus of its items, so this one is its own from here on.
    set_menu(this, std::ptr::null(), menu as u64);
}
extern "C-unwind" fn send_on(this: Id, _: Sel, mask: usize) -> usize {
    store(this, "mask", Kind::Int, mask as u64 & 0xffff_ffff);
    0
}
/// The older ways, which are the button's.
macro_rules! buttons {
    ($($name:ident $get:ident $key:literal $set:literal)*) => {
        $(extern "C-unwind" fn $name(this: Id, _: Sel, v: usize) {
            send(button(this), $set, &[v]);
            changed(this);
        }
        extern "C-unwind" fn $get(this: Id, _: Sel) -> Id {
            get(button(this), $key)
        })*
    };
}
buttons! {
    set_title title "title" "setTitle:"
    set_styled styled "attributedTitle" "setAttributedTitle:"
    set_image image "image" "setImage:"
    set_other_image other_image "alternateImage" "setAlternateImage:"
    set_tip tip "toolTip" "setToolTip:"
    set_target target "target" "setTarget:"
    set_action action "action" "setAction:"
}
extern "C-unwind" fn set_enabled(this: Id, _: Sel, yes: bool) {
    send(button(this), "setEnabled:", &[yes as usize]);
    changed(this);
}
extern "C-unwind" fn is_enabled(this: Id, _: Sel) -> bool {
    self::yes(button(this), "isEnabled")
}
/// Does what every button does, and then has the bar told.
extern "C-unwind" fn button_changed(this: Id, sel: Sel, v: u64) {
    let f = obuntu_abi_objc::runtime::class_getMethodImplementation(class("NSButton") as _, sel) as usize;
    obuntu_abi_darwin::guest_call::call_c(f, &[this as u64, sel as u64, v]);
    let item = load(this, "statusItem") as Id;
    if !item.is_null() {
        changed(item);
    }
}
/// The older function that asks which mouse buttons mean something.
extern "C-unwind" fn button_send_on(this: Id, _: Sel, mask: usize) -> isize {
    const USUAL: u64 = 1 << 2 | 1 << 1;
    let item = load(this, "statusItem") as Id;
    if item.is_null() {
        return USUAL as isize;
    }
    let old = load_or(item, "mask", USUAL);
    store(item, "mask", Kind::Int, mask as u64);
    old as isize
}

/// The number on an app's icon in the dock, by the signal that docks here know for it.
fn mark(words: &str) {
    let count: i64 = words.trim().parse().unwrap_or(0);
    let shown = !words.trim().is_empty();
    let id = app_id();
    let safe: String = id.chars().map(|c| if c.is_ascii_alphanumeric() || matches!(c, '.' | '-') { c } else { '_' }).collect();
    let _ = obuntu_abi_darwin::gs_tls::spawn_named("icon", move || {
        if let Some(b) = Bus::session() {
            // What is no number, such as a dot, still asks to be looked at.
            let all = Value::table(vec![("count", Value::I64(count)), ("count-visible", Value::Bool(count > 0)), ("urgent", Value::Bool(shown && count == 0))]);
            b.signal("/org/obuntu/mac", "com.canonical.Unity.LauncherEntry", "Update", vec![format!("application://obuntu-mac-aot-{safe}.desktop").as_str().into(), all]);
        }
    });
}
pub fn register(syms: &mut HashMap<&'static str, usize>) {
    obuntu_bridge_appkit::init_appkit_classes();
    obuntu_bridge_appkit::effects::set_marker(mark);
    obuntu_bridge_appkit::input::set_press_item(|| {
        let mut known: Vec<(u32, Held)> = all().iter().filter(|o| o.1.shown.visible).map(|(&n, o)| (n, o.item.held())).collect();
        known.sort_unstable_by_key(|k| k.0);
        // An app may have one that it does not use.
        let used = |i: Id| !i.is_null() && (!get(button(i), "action").is_null() || load(i, "menu") != 0);
        eprintln!("[input] {} items on the bar, {} in use", known.len(), known.iter().filter(|k| used(k.1.get())).count());
        match known.iter().find(|k| used(k.1.get())).map(|k| k.0) {
            Some(n) => press(n, false, (1000.0, 12.0)),
            None => eprintln!("[input] the app has nothing on the bar"),
        }
    });
    let bar = class("NSStatusBar") as *mut _;
    for (s, f) in [("statusItemWithLength:", new_item as P), ("removeStatusItem:", remove as P), ("thickness", thickness as P), ("isVertical", no as P)] {
        override_method(bar, s, f);
    }
    subclass("NSStatusBarWindow", "NSPanel");
    let b = subclass("NSStatusBarButton", "NSButton") as *mut _;
    props::property(b, "statusItem", Kind::Assign, None, 0);
    props::property(b, "appearsDisabled", Kind::Int, None, 0);
    for k in ["setNeedsDisplay:", "setImage:", "setAlternateImage:", "setTitle:", "setAttributedTitle:", "setToolTip:", "setState:", "setEnabled:", "setContentTintColor:", "setImagePosition:"] {
        override_method(b, k, button_changed as P);
    }
    override_method(b, "sendActionOn:", button_send_on as P);
    let i = class("NSStatusItem") as *mut _;
    properties(i, Kind::Strong, &["button", "window"]);
    properties(i, Kind::Assign, &["statusBar"]);
    properties(i, Kind::Copy, &["autosaveName"]);
    properties(i, Kind::Int, &["behavior", "highlightMode"]);
    properties(i, Kind::Strong, &["menu", "view"]);
    for (s, f) in [
        ("setMenu:", set_menu as P),
        ("setView:", set_view as P),
        ("setVisible:", set_visible as P),
        ("isVisible", is_visible as P),
        ("setLength:", set_length as P),
        ("length", length as P),
        ("popUpStatusItemMenu:", pop_up as P),
        ("sendActionOn:", send_on as P),
        ("title", title as P),
        ("setTitle:", set_title as P),
        ("attributedTitle", styled as P),
        ("setAttributedTitle:", set_styled as P),
        ("image", image as P),
        ("setImage:", set_image as P),
        ("alternateImage", other_image as P),
        ("setAlternateImage:", set_other_image as P),
        ("toolTip", tip as P),
        ("setToolTip:", set_tip as P),
        ("target", target as P),
        ("setTarget:", set_target as P),
        ("action", action as P),
        ("setAction:", set_action as P),
        ("isEnabled", is_enabled as P),
        ("setEnabled:", set_enabled as P),
        (".cxx_destruct", gone as P),
    ] {
        override_method(i, s, f);
    }
    crate::publish(syms, &["NSStatusBar", "NSStatusItem", "NSStatusBarButton"]);
}
