//! Making the objects of an interface file, whatever it holds: windows, views, menus,
//! controllers and an app's own objects, connected to each other and to the file's owner.
//!
//! Every object is made when it is first asked for, by the loader itself or by the
//! `initWithCoder:` of another one, so a file's objects may refer to each other in any order.

use crate::extra_classes::{vc_configure_from_nib, wc_configure_from_nib, wc_mark_window_loaded};
use crate::nib::{NibArchive, NibVal};
use crate::state::{store, MenuItemState, MenuState, ViewKind, ViewState};
use crate::storyboard::{invoke_creator_block, parse_ns_rect};
use obuntu_abi_darwin::guest_call::{call_c_with_rect, GuestRect};
use obuntu_abi_foundation::invocation::call_typed;
use obuntu_abi_foundation::support::*;
use obuntu_abi_foundation::{collections, kvc};
use obuntu_abi_objc::runtime::{class_createInstance, class_getMethodImplementation, objc_getClass, object_getClass, pin_objc_immortal, ObjcClass};
use obuntu_abi_objc::selector::intern_sel;
use obuntu_bridge_cg::CGRect;
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::ffi::CString;
use std::path::Path;

/// What came of loading a file.
#[derive(Debug, Default)]
pub struct Loaded {
    pub scene_controller: Id,
    pub first_window: Id,
    pub first_view: Id,
    pub main_menu: Id,
    pub windows_menu: Id,
    pub help_menu: Id,
    pub services_menu: Id,
    pub delegate: Id,
    pub top_level_objects: Vec<Id>,
}
pub struct Request<'a> {
    pub owner: Id,
    pub storyboard: Id,
    pub folder: Option<&'a Path>,
    pub creator: Id,
}

struct Load<'a> {
    archive: &'a NibArchive<'a>,
    ask: Request<'a>,
    root: Option<usize>,
    scene: Option<usize>,
    known: RefCell<HashMap<usize, Id>>,
    /// What is being made, so that nothing is waited for by itself.
    under_way: RefCell<HashSet<usize>>,
    kinds: RefCell<HashMap<usize, Kind>>,
    /// In the order they were made: they are told so when all is connected.
    made: RefCell<Vec<Id>>,
    first_view: Cell<Id>,
}
#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Menu,
    Item,
    View,
    Window,
    WindowController,
    ViewController,
    Other,
}

fn class_of(name: &str) -> *const ObjcClass {
    CString::new(name).map_or(std::ptr::null(), |n| objc_getClass(n.as_ptr()))
}
fn inherits(mut c: *const ObjcClass, from: &str) -> bool {
    let from = class_of(from);
    while !c.is_null() {
        if c == from {
            return true;
        }
        // SAFETY: a class's superclass is a class, or null.
        c = unsafe { (*c).superclass };
    }
    false
}
fn trace(what: std::fmt::Arguments<'_>) {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    if *ON.get_or_init(|| std::env::var_os("OBUNTU_MAC_TRACE_APP").is_some()) {
        eprintln!("[nib] {what}");
    }
}
/// Objects other parts of this library make, when they know everything of the file.
const LATER: [&str; 24] = [
    "NSLayoutConstraint", "NSTableColumn", "NSTabViewItem", "NSToolbarItem", "NSStackViewContainer", "NSTextStorage", "NSLayoutManager", "NSTextContainer", "NSTextViewSharedData", "NSLayoutGuide",
    "NSIBObjectData", "NSNibOutletConnector", "NSNibControlConnector", "NSNibBindingConnector", "NSNibConnector", "NSIBHelpConnector", "NSNibAXAttributeConnector", "NSNibAXRelationshipConnector",
    "NSIBUserDefinedRuntimeAttributesConnector", "NSNibAuxiliaryActionConnector", "IBClassReference", "IBNSViewAutolayoutGuide", "NSNibExternalObjectPlaceholder", "NSNull",
];

impl Load<'_> {
    fn words(&self, i: usize, key: &str) -> Option<String> {
        self.archive.resolve_string_field(i, key)
    }
    fn flag(&self, i: usize, key: &str) -> Option<bool> {
        self.archive.resolve_bool_field(i, key)
    }
    fn whole(&self, i: usize, key: &str) -> Option<i64> {
        self.archive.resolve_int_field(i, key)
    }
    fn part(&self, i: usize, key: &str) -> Option<usize> {
        self.archive.resolve_obj_field(i, key)
    }
    fn known(&self, i: usize) -> Id {
        self.known.borrow().get(&i).copied().unwrap_or(NIL)
    }
    /// The class an object is of here, and the class of ours it began as.
    fn names(&self, i: usize) -> (String, String) {
        let name = self.archive.objects[i].class_name.to_owned();
        match name.as_str() {
            "NSClassSwapper" => {
                let was = self.words(i, "NSOriginalClassName").unwrap_or_default();
                (self.words(i, "NSClassName").filter(|n| !n.is_empty()).unwrap_or_else(|| was.clone()), was)
            }
            // A view of some class, made with a frame rather than from the file.
            "NSCustomView" => (self.words(i, "NSClassName").filter(|n| !n.is_empty()).unwrap_or_else(|| "NSView".into()), "NSView".into()),
            _ => (name.clone(), name),
        }
    }
    fn kind(&self, i: usize) -> Kind {
        let own = self.archive.objects[i].class_name;
        if own == "NSWindowTemplate" {
            return Kind::Window;
        }
        if own == "NSCustomObject" {
            return Kind::Other;
        }
        let (name, was) = self.names(i);
        match was.as_str() {
            "NSMenu" => return Kind::Menu,
            "NSMenuItem" => return Kind::Item,
            "NSWindowController" | "IBNSWindowController" => return Kind::WindowController,
            "NSViewController" | "NSSplitViewController" | "NSTabViewController" | "NSCollectionViewItem" | "NSPageController" => return Kind::ViewController,
            _ => {}
        }
        let is = |n: &str, of: &str| inherits(class_of(n), of);
        if is(&was, "NSView") || is(&name, "NSView") {
            Kind::View
        } else if is(&name, "NSViewController") {
            Kind::ViewController
        } else if is(&name, "NSWindowController") {
            Kind::WindowController
        } else {
            Kind::Other
        }
    }

    /// The object at a place of the file. Nil if it is none, or of a class nobody has.
    fn make(&self, i: usize) -> Id {
        if i >= self.archive.objects.len() {
            return NIL;
        }
        if let Some(&o) = self.known.borrow().get(&i) {
            return o;
        }
        if !self.under_way.borrow_mut().insert(i) {
            return NIL;
        }
        let kind = self.kind(i);
        self.kinds.borrow_mut().insert(i, kind);
        let o = match kind {
            Kind::Menu => self.menu(i),
            Kind::Item => self.item(i),
            Kind::View => self.view(i),
            Kind::Window => self.window(i),
            Kind::WindowController | Kind::ViewController => self.controller(i, kind),
            Kind::Other => self.other(i),
        };
        self.under_way.borrow_mut().remove(&i);
        if !o.is_null() {
            self.known.borrow_mut().insert(i, o);
            if kind != Kind::Other || self.archive.objects[i].class_name == "NSCustomObject" {
                self.made.borrow_mut().push(o);
            }
        }
        o
    }
    fn coder(&self, i: usize) -> Id {
        let c = class_createInstance(class_of("_ObuntuNibCoder"), 0);
        CODERS.with_borrow_mut(|all| all.insert(c as usize, (std::ptr::from_ref(self) as usize, i)));
        c
    }
    /// A new object of a class, by its `initWithCoder:` if it has one.
    fn decoded(&self, c: *const ObjcClass, i: usize) -> Id {
        if c.is_null() {
            return NIL;
        }
        let coder = self.coder(i);
        let new = || send(c as Id, "alloc", &[]);
        if !class_getMethodImplementation(c, intern_sel("initWithCoder:")).is_null() {
            let made = send(new(), "initWithCoder:", &[coder as usize]);
            if !made.is_null() {
                return made;
            }
        }
        send(new(), "init", &[])
    }

    // ------------------------------------------------------------ Menus

    fn menu(&self, i: usize) -> Id {
        let c = class_of(&self.names(i).0);
        let c = if c.is_null() { class_of("NSMenu") } else { c };
        let m = pin_objc_immortal(class_createInstance(c, 0));
        if m.is_null() {
            return m;
        }
        let title = self.words(i, "NSTitle").unwrap_or_default();
        store().lock().unwrap().menus.insert(m as usize, MenuState { title, items: Vec::new(), delegate: 0, supermenu: 0 });
        if self.flag(i, "NSNoAutoenable") == Some(true) {
            send(m, "setAutoenablesItems:", &[0]);
        }
        m
    }
    fn item(&self, i: usize) -> Id {
        let c = class_of(&self.names(i).0);
        let c = if c.is_null() { class_of("NSMenuItem") } else { c };
        let m = pin_objc_immortal(class_createInstance(c, 0));
        if m.is_null() {
            return m;
        }
        let separator = self.flag(i, "NSIsSeparator").unwrap_or(false);
        let state = MenuItemState {
            title: self.words(i, "NSTitle").unwrap_or_default(),
            action_sel: 0,
            key_equivalent: self.words(i, "NSKeyEquiv").unwrap_or_default(),
            submenu: 0,
            target: 0,
            enabled: !self.flag(i, "NSIsDisabled").unwrap_or(false) && !separator,
            state: self.whole(i, "NSState").unwrap_or(0) as isize,
            tag: self.whole(i, "NSTag").unwrap_or(0) as isize,
            represented_object: 0,
            // Interface Builder leaves the modifiers out when there are none.
            key_equivalent_modifier_mask: self.whole(i, "NSKeyEquivModMask").unwrap_or(0) as usize,
            is_separator: separator,
            hidden: self.flag(i, "NSIsHidden").unwrap_or(false),
            parent_menu: 0,
        };
        store().lock().unwrap().menu_items.insert(m as usize, state);
        m
    }
    /// What needs both a menu and its items.
    fn join_menus(&self, res: &mut Loaded) {
        let of = |k: Kind| -> Vec<(usize, Id)> { self.kinds.borrow().iter().filter(|e| *e.1 == k).map(|(&i, _)| (i, self.known(i))).filter(|e| !e.1.is_null()).collect() };
        for (i, m) in of(Kind::Menu) {
            let items: Vec<usize> = self.part(i, "NSMenuItems").map(|a| self.archive.resolve_array_objs(a)).unwrap_or_default().into_iter().map(|n| self.known(n) as usize).filter(|&n| n != 0).collect();
            let mut st = store().lock().unwrap();
            for n in &items {
                if let Some(item) = st.menu_items.get_mut(n) {
                    item.parent_menu = m as usize;
                }
            }
            if let Some(menu) = st.menus.get_mut(&(m as usize)) {
                menu.items = items;
            }
        }
        for (i, item) in of(Kind::Item) {
            if let Some(sub) = self.part(i, "NSSubmenu").map(|s| self.known(s)).filter(|s| !s.is_null()) {
                let mut st = store().lock().unwrap();
                let parent = st.menu_items.get_mut(&(item as usize)).map_or(0, |m| {
                    m.submenu = sub as usize;
                    m.parent_menu
                });
                if let Some(s) = st.menus.get_mut(&(sub as usize)) {
                    s.supermenu = parent;
                }
            }
            let picture = crate::cells::image_in(self.archive, &self.known.borrow(), i, "NSImage");
            if !picture.is_null() {
                send(item, "setImage:", &[picture as usize]);
            }
            if let Some(v) = self.part(i, "NSView").map(|v| self.known(v)).filter(|v| !v.is_null()) {
                send(item, "setView:", &[v as usize]);
            }
            if let Some(n) = self.whole(i, "NSIndent") {
                send(item, "setIndentationLevel:", &[n as usize]);
            }
            if self.flag(i, "NSIsAlternate") == Some(true) {
                send(item, "setAlternate:", &[1]);
            }
        }
        let app = crate::app::shared_application();
        for (i, m) in of(Kind::Menu) {
            let (place, setter) = match self.words(i, "NSName").as_deref() {
                Some("_NSMainMenu") => (&mut res.main_menu, "setMainMenu:"),
                Some("_NSWindowsMenu") => (&mut res.windows_menu, "setWindowsMenu:"),
                Some("_NSHelpMenu") => (&mut res.help_menu, "setHelpMenu:"),
                Some("_NSServicesMenu") => (&mut res.services_menu, "setServicesMenu:"),
                _ => continue,
            };
            *place = m;
            if !app.is_null() && (self.ask.owner == app || setter == "setMainMenu:") {
                send(app, setter, &[m as usize]);
            }
        }
        // A file of nothing but menus whose main one has no name.
        if res.main_menu.is_null() && !app.is_null() && self.ask.owner == app {
            let inner: HashSet<usize> = of(Kind::Item).iter().filter_map(|&(i, _)| self.part(i, "NSSubmenu")).collect();
            let count = |i: usize| self.part(i, "NSMenuItems").map_or(0, |a| self.archive.resolve_array_objs(a).len());
            if let Some((_, m)) = of(Kind::Menu).into_iter().filter(|(i, _)| !inner.contains(i)).max_by_key(|&(i, _)| count(i)) {
                res.main_menu = m;
                send(app, "setMainMenu:", &[m as usize]);
            }
        }
    }

    // ------------------------------------------------------------ Views and windows

    fn view(&self, i: usize) -> Id {
        let own = self.archive.objects[i].class_name;
        let (name, was) = self.names(i);
        let (named, base) = (class_of(&name), class_of(&was));
        let base = if base.is_null() || !inherits(base, "NSView") { class_of("NSView") } else { base };
        let c = if named.is_null() { base } else { named };
        if named.is_null() && name != was {
            trace(format_args!("no class {name}: a {was} is there instead"));
        }
        let frame = ["NSFrame", "NSFrameSize"].iter().find_map(|k| self.words(i, k).and_then(|s| parse_ns_rect(&s))).unwrap_or_else(|| CGRect::new(0.0, 0.0, 200.0, 40.0));
        let kind = match was.as_str() {
            "NSButton" | "NSPopUpButton" => ViewKind::Button,
            "NSTextField" | "NSSearchField" | "NSSecureTextField" | "NSTokenField" | "NSComboBox" => ViewKind::TextField,
            "NSBox" => ViewKind::Box,
            "NSScrollView" => ViewKind::ScrollView,
            _ => ViewKind::Plain,
        };
        let known = self.known.borrow().clone();
        let decoding = |f: &dyn Fn() -> Id| {
            crate::cells::decoding(self.archive, i, &known, self.ask.folder, || {
                let made = f();
                // For one whose own `initWithCoder:` does not ask its superclass.
                if !made.is_null() {
                    store().lock().unwrap().views.entry(made as usize).or_insert_with(|| ViewState::new(kind, frame));
                    crate::cells::decode(made);
                }
                made
            })
        };
        let v = if own == "NSCustomView" {
            let sel = intern_sel("initWithFrame:");
            let new = send(c as Id, "alloc", &[]);
            let r = GuestRect { x: frame.origin.x, y: frame.origin.y, w: frame.size.width, h: frame.size.height };
            let made = call_c_with_rect(class_getMethodImplementation(c, sel) as usize, &[new as u64, sel as u64], r) as Id;
            decoding(&|| made)
        } else if own == "NSClassSwapper" && name != was && !named.is_null() {
            decoding(&|| self.decoded(c, i))
        } else {
            let made = class_createInstance(c, 0);
            store().lock().unwrap().views.insert(made as usize, ViewState::new(kind, frame));
            decoding(&|| made)
        };
        if v.is_null() {
            return v;
        }
        let title = ["NSTitle", "NSStringValue", "NSContents"].iter().find_map(|k| self.words(i, k)).unwrap_or_default();
        {
            let mut st = store().lock().unwrap();
            let s = st.views.entry(v as usize).or_insert_with(|| ViewState::new(kind, frame));
            s.frame = frame;
            if !title.is_empty() {
                s.text = title;
            }
        }
        if let Some(c) = self.part(i, "NSCell").filter(|&c| self.archive.objects[c].class_name == "NSClassSwapper") {
            crate::cell_objects::give_kind(v, &self.names(c).0);
        }
        if self.first_view.get().is_null() {
            self.first_view.set(v);
        }
        v
    }

    fn window(&self, i: usize) -> Id {
        let plain = class_of("NSWindow");
        let name = self.words(i, "NSWindowClass").filter(|s| !s.is_empty()).unwrap_or_else(|| "NSWindow".into());
        let named = class_of(&name);
        let c = if named.is_null() { plain } else { named };
        let title = self.words(i, "NSWindowTitle").unwrap_or_default();
        let rect = self.words(i, "NSWindowRect").and_then(|s| parse_ns_rect(&s)).unwrap_or_else(|| CGRect::new(0.0, 0.0, 800.0, 600.0));
        const BUFFERED: u64 = 2;
        let style = self.whole(i, "NSWindowStyleMask").unwrap_or(0x0f) as u64;
        let own = |m: &str| {
            let of = |c| class_getMethodImplementation(c, intern_sel(m));
            c != plain && of(c) != of(plain)
        };
        let begin = "initWithContentRect:styleMask:backing:defer:";
        let mut w = if own(begin) {
            let r: Vec<u8> = [rect.origin.x, rect.origin.y, rect.size.width, rect.size.height].iter().flat_map(|v| v.to_le_bytes()).collect();
            let word = |v: u64| v.to_le_bytes().to_vec();
            let (new, sel) = (send(c as Id, "alloc", &[]), intern_sel(begin));
            let flags = self.whole(i, "NSWTFlags").unwrap_or(0) as u32;
            let types = b"@@:{CGRect={CGPoint=dd}{CGSize=dd}}QQB";
            let made = call_typed(new, sel, class_getMethodImplementation(c, sel), types, &[r, word(style), word(BUFFERED), vec![(flags >> 29 & 1) as u8]]);
            u64::from_le_bytes(made.try_into().unwrap_or_default()) as Id
        } else {
            crate::window::create_window_for_class(c, &title, rect, style as usize)
        };
        if w.is_null() {
            return w;
        }
        if own("initWithCoder:") && !own(begin) {
            let made = send(w, "initWithCoder:", &[self.coder(i) as usize]);
            w = if made.is_null() { w } else { made };
        }
        send(w, "setTitle:", &[text(&title) as usize]);
        if let Some(flags) = self.whole(i, "NSWTFlags").map(|f| f as u32) {
            // From the top: hides when the app is not active, stays when closed, …, no shadow.
            send(w, "setHidesOnDeactivate:", &[(flags >> 31 & 1) as usize]);
            send(w, "setReleasedWhenClosed:", &[(flags >> 30 & 1 ^ 1) as usize]);
            send(w, "setHasShadow:", &[(flags >> 12 & 1 ^ 1) as usize]);
        }
        for (key, setter) in [("NSWindowIsRestorable", "setRestorable:"), ("NSTitlebarAppearsTransparent", "setTitlebarAppearsTransparent:")] {
            if let Some(v) = self.flag(i, key) {
                send(w, setter, &[v as usize]);
            }
        }
        for (key, setter) in [("NSWindowTabbingMode", "setTabbingMode:"), ("NSWindowTitleVisibility", "setTitleVisibility:"), ("NSWindowCollectionBehavior", "setCollectionBehavior:"), ("NSWindowToolbarStyle", "setToolbarStyle:"), ("NSTitlebarSeparatorStyle", "setTitlebarSeparatorStyle:")] {
            if let Some(v) = self.whole(i, key) {
                send(w, setter, &[v as usize]);
            }
        }
        for (key, setter) in [("NSWindowContentMinSize", "setContentMinSize:"), ("NSWindowContentMaxSize", "setContentMaxSize:")] {
            let Some(size) = self.words(i, key).and_then(|s| parse_ns_rect(&s)) else { continue };
            let sel = intern_sel(setter);
            let given = [size.size.width, size.size.height].iter().flat_map(|v| v.to_le_bytes()).collect();
            call_typed(w, sel, class_getMethodImplementation(object_getClass(w), sel), b"v@:{CGSize=dd}", &[given]);
        }
        for (key, setter) in [("NSUserInterfaceItemIdentifier", "setIdentifier:"), ("NSWindowSubtitle", "setSubtitle:")] {
            if let Some(v) = self.words(i, key).filter(|v| !v.is_empty()) {
                send(w, setter, &[text(&v) as usize]);
            }
        }
        // It may be asked for as its views are made.
        self.known.borrow_mut().insert(i, w);
        if let Some(v) = self.part(i, "NSWindowView").map(|v| self.make(v)).filter(|v| !v.is_null()) {
            send(w, "setContentView:", &[v as usize]);
        }
        if let Some(t) = self.part(i, "NSViewClass").filter(|&t| inherits(class_of(&self.names(t).0), "NSToolbar")).map(|t| self.make(t)).filter(|t| !t.is_null()) {
            send(w, "setToolbar:", &[t as usize]);
        }
        w
    }

    // ------------------------------------------------------------ Controllers and others

    fn controller(&self, i: usize, kind: Kind) -> Id {
        let (name, was) = self.names(i);
        let usual = if kind == Kind::WindowController { "NSWindowController" } else { was.as_str() };
        let c = [name.as_str(), usual, "NSViewController"].into_iter().map(class_of).find(|c| !c.is_null()).unwrap_or(std::ptr::null());
        let made = if Some(i) == self.scene && !self.ask.creator.is_null() { invoke_creator_block(self.ask.creator, self.coder(i)) } else { NIL };
        let made = if made.is_null() { self.decoded(c, i) } else { made };
        if made.is_null() {
            return made;
        }
        if kind == Kind::WindowController {
            wc_configure_from_nib(made as usize, self.ask.storyboard as usize);
            wc_mark_window_loaded(made as usize, false);
        } else {
            vc_configure_from_nib(made as usize, self.words(i, "NSNibName"), self.ask.folder.map(Path::to_path_buf), self.ask.storyboard as usize);
            if self.words(i, "NSNibName").is_none() {
                if let Some(v) = self.part(i, "NSView").map(|v| self.make(v)).filter(|v| !v.is_null()) {
                    send(made, "setView:", &[v as usize]);
                }
            }
        }
        if let Some(t) = self.words(i, "NSTitle").filter(|t| !t.is_empty() && kind == Kind::ViewController) {
            send(made, "setTitle:", &[text(&t) as usize]);
        }
        made
    }
    /// An object the file only names: the owner, the app, or one of a class of the app's.
    fn custom(&self, i: usize) -> Id {
        if Some(i) == self.root {
            return self.ask.owner;
        }
        let name = self.words(i, "NSClassName").unwrap_or_default();
        let c = class_of(&name);
        if name == "NSApplication" || inherits(c, "NSApplication") {
            return crate::app::shared_application();
        }
        match name.as_str() {
            // What handles an action is only known when it is sent.
            "FirstResponder" => return NIL,
            "NSFontManager" => return send(c as Id, "sharedFontManager", &[]),
            _ => {}
        }
        // The delegate may be there already: the app made it itself.
        let delegate = crate::app::get_app_delegate_raw() as Id;
        if !delegate.is_null() && !c.is_null() && object_getClass(delegate) == c {
            return delegate;
        }
        if c.is_null() {
            trace(format_args!("no class {name}"));
            return NIL;
        }
        send(send(c as Id, "alloc", &[]), "init", &[])
    }
    fn other(&self, i: usize) -> Id {
        let own = self.archive.objects[i].class_name;
        if LATER.contains(&own) {
            return NIL;
        }
        // A cell is its control's; one in a table is made for itself.
        if inherits(class_of(&self.names(i).1), "NSCell") {
            let of = self.part(i, "NSControlView").map_or(NIL, |v| self.make(v));
            if is_a(of, "NSControl") && !is_a(of, "NSTableView") {
                return objc_retain(send(of, "cell", &[]));
            }
        }
        let made = match own {
            "NSCustomObject" => return self.custom(i),
            "NSString" | "NSMutableString" | "NSLocalizableString" => text(&self.archive.resolve_string(i).unwrap_or_default()),
            "NSNumber" => match self.archive.objects[i].fields.iter().find(|f| f.0.starts_with("NS.")).map(|f| &f.1) {
                Some(NibVal::Float(v)) => objc_autorelease(collections::nsnumber_double(*v)),
                Some(NibVal::Bool(v)) => send(class("NSNumber"), "numberWithBool:", &[*v as usize]),
                Some(NibVal::Int(v)) if self.archive.get_field(i, "NS.boolval").is_some() => send(class("NSNumber"), "numberWithBool:", &[*v as usize]),
                Some(NibVal::Int(v)) => send(class("NSNumber"), "numberWithInteger:", &[*v as usize]),
                _ => return NIL,
            },
            "NSData" | "NSMutableData" => {
                let b = self.archive.bytes(i).unwrap_or_default();
                send(class(own), "dataWithBytes:length:", &[b.as_ptr() as usize, b.len()])
            }
            "NSArray" | "NSMutableArray" | "NSSet" | "NSMutableSet" => {
                let all = array(self.archive.resolve_array_objs(i).into_iter().map(|o| self.make(o)).filter(|o| !o.is_null()).collect());
                send(class(own), if own.ends_with("Set") { "setWithArray:" } else { "arrayWithArray:" }, &[all as usize])
            }
            "NSDictionary" | "NSMutableDictionary" => {
                let all: Vec<Id> = self.archive.resolve_array_objs(i).into_iter().map(|o| self.make(o)).collect();
                let d = send(class("NSMutableDictionary"), "dictionary", &[]);
                for p in all.chunks_exact(2).filter(|p| !p[0].is_null() && !p[1].is_null()) {
                    send(d, "setObject:forKey:", &[p[1] as usize, p[0] as usize]);
                }
                d
            }
            "NSColor" => crate::cells::color_in(self.archive, &self.known.borrow(), i),
            "NSFont" => crate::cells::font_in(self.archive, i),
            "NSCustomResource" => crate::cells::picture_in(self.archive, &self.known.borrow(), self.ask.folder, i),
            "NSNib" => {
                let Some(b) = self.part(i, "NSNibFileData").and_then(|d| self.archive.bytes(d)) else { return NIL };
                let d = send(class("NSData"), "dataWithBytes:length:", &[b.as_ptr() as usize, b.len()]);
                objc_autorelease(send(send(class("NSNib"), "alloc", &[]), "initWithNibData:bundle:", &[d as usize, 0]))
            }
            _ => {
                let (name, was) = self.names(i);
                let mut c = class_of(&name);
                if c.is_null() {
                    c = class_of(&was);
                }
                if c.is_null() {
                    trace(format_args!("no class {name}"));
                    return NIL;
                }
                if self.flag(i, "NSInitializeWithInit") == Some(true) {
                    return send(send(c as Id, "alloc", &[]), "init", &[]);
                }
                if ["NSToolbar", "NSToolbarItem", "NSSplitViewItem"].contains(&was.as_str()) {
                    return class_createInstance(c, 0);
                }
                return self.decoded(c, i);
            }
        };
        if made.is_null() { made } else { objc_retain(made) }
    }

    // ------------------------------------------------------------ Connections

    fn outlet(&self, i: usize, res: &mut Loaded) {
        let (Some(from), Some(to), Some(name)) = (self.part(i, "NSSource"), self.part(i, "NSDestination"), self.words(i, "NSLabel")) else { return };
        let target = self.known(to);
        if target.is_null() || name.is_empty() {
            return;
        }
        if Some(from) == self.root && name == "sceneController" {
            res.scene_controller = target;
            return;
        }
        let source = self.known(from);
        if source.is_null() {
            return;
        }
        if name == "delegate" {
            if source == crate::app::shared_application() {
                res.delegate = target;
            }
            if let Some(m) = store().lock().unwrap().menus.get_mut(&(source as usize)) {
                m.delegate = target as usize;
                return;
            }
        }
        if !kvc::set_if_known(source, &name, target) {
            trace(format_args!("{} has no outlet {name}", obuntu_abi_foundation::payload::class_name_of(source)));
        }
    }
    fn action(&self, i: usize) {
        let (Some(from), Some(name)) = (self.part(i, "NSSource"), self.words(i, "NSLabel").filter(|n| !n.is_empty())) else { return };
        let (source, target) = (self.known(from), self.part(i, "NSDestination").map_or(NIL, |d| self.known(d)));
        if source.is_null() {
            return;
        }
        let sel = intern_sel(&name) as usize;
        if let Some(m) = store().lock().unwrap().menu_items.get_mut(&(source as usize)) {
            (m.action_sel, m.target) = (sel, target as usize);
            return;
        }
        for (setter, v) in [("setTarget:", target as usize), ("setAction:", sel)] {
            if responds(source, setter) {
                send(source, setter, &[v]);
            }
        }
    }
    fn binding(&self, i: usize) {
        let (Some(from), Some(to), Some(name), Some(path)) = (self.part(i, "NSSource"), self.part(i, "NSDestination"), self.words(i, "NSBinding"), self.words(i, "NSKeyPath")) else { return };
        let (source, target) = (self.known(from), self.known(to));
        if source.is_null() || target.is_null() {
            return trace(format_args!("a binding of {name} to {path} has no object at one end ({}, {})", self.archive.objects[from].class_name, self.archive.objects[to].class_name));
        }
        let options = self.part(i, "NSOptions").map_or(NIL, |o| self.make(o));
        send(source, "bind:toObject:withKeyPath:options:", &[text(&name) as usize, target as usize, text(&path) as usize, options as usize]);
    }
    fn attributes(&self, i: usize) {
        let (Some(o), Some(paths), Some(values)) = (self.part(i, "NSObject").map(|o| self.known(o)).filter(|o| !o.is_null()), self.part(i, "NSKeyPaths"), self.part(i, "NSValues")) else { return };
        for (p, v) in self.archive.resolve_array_objs(paths).into_iter().zip(self.archive.resolve_array_objs(values)) {
            let (Some(path), v) = (self.archive.resolve_string(p), self.make(v)) else { continue };
            if !path.contains('.') {
                kvc::set_if_known(o, &path, v);
            } else {
                send(o, "setValue:forKeyPath:", &[v as usize, text(&path) as usize]);
            }
        }
    }
    fn help(&self, i: usize) {
        let (Some(o), Some(t)) = (self.part(i, "NSDestination").map(|o| self.known(o)).filter(|o| !o.is_null()), self.words(i, "NSMarker")) else { return };
        if self.words(i, "NSFile").as_deref() == Some("NSToolTipHelpKey") && responds(o, "setToolTip:") {
            send(o, "setToolTip:", &[text(&t) as usize]);
        }
    }
    fn accessibility(&self, i: usize) {
        let (Some(o), Some(kind)) = (self.part(i, "AXDestinationArchiveKey").map(|o| self.known(o)).filter(|o| !o.is_null()), self.words(i, "AXAttributeTypeArchiveKey")) else { return };
        let setter = match kind.as_str() {
            "AXDescription" => "setAccessibilityLabel:",
            "AXTitle" => "setAccessibilityTitle:",
            "AXHelp" => "setAccessibilityHelp:",
            "AXRoleDescription" => "setAccessibilityRoleDescription:",
            "AXIdentifier" => "setAccessibilityIdentifier:",
            "AXPlaceholderValue" => "setAccessibilityPlaceholderValue:",
            _ => return,
        };
        if let Some(v) = self.part(i, "AXAttributeValueArchiveKey").map(|v| self.make(v)).filter(|v| !v.is_null() && responds(o, setter)) {
            send(o, setter, &[v as usize]);
        }
    }
}

/// Makes everything in a file, and connects it.
pub fn load(archive: &NibArchive<'_>, ask: Request<'_>) -> Loaded {
    crate::init_appkit_classes();
    let mut res = Loaded::default();
    let places = |name: &str| -> Vec<usize> { archive.objects.iter().enumerate().filter(|(_, o)| o.class_name == name).map(|(i, _)| i).collect() };
    let data = places("NSIBObjectData").first().copied();
    let root = data.and_then(|d| archive.resolve_obj_field(d, "NSRoot"));
    let outlets = places("NSNibOutletConnector");
    let scene = root.and_then(|r| {
        let is = |i: &usize| archive.resolve_obj_field(*i, "NSSource") == Some(r) && archive.resolve_string_field(*i, "NSLabel").as_deref() == Some("sceneController");
        outlets.iter().copied().find(is).and_then(|i| archive.resolve_obj_field(i, "NSDestination"))
    });
    let l = Load {
        archive,
        ask,
        root,
        scene,
        known: RefCell::default(),
        under_way: RefCell::default(),
        kinds: RefCell::default(),
        made: RefCell::default(),
        first_view: Cell::new(NIL),
    };
    let count = archive.objects.len();
    for i in places("NSNibExternalObjectPlaceholder") {
        if l.words(i, "NSExternalObjectPlaceholderIdentifier").as_deref() == Some("NSStoryboardPlaceholder") && !l.ask.storyboard.is_null() {
            l.known.borrow_mut().insert(i, l.ask.storyboard);
        }
    }
    let kinds: Vec<Kind> = (0..count).map(|i| if LATER.contains(&archive.objects[i].class_name) { Kind::Other } else { l.kind(i) }).collect();
    let all = |k: Kind| kinds.iter().enumerate().filter(move |e| *e.1 == k).map(|(i, _)| i);
    // Menus first, which nothing of an app's needs to be there for; then its own objects, whose
    // classes set up what the views may ask for; then the rest from the inside out.
    all(Kind::Menu).chain(all(Kind::Item)).for_each(|i| {
        l.make(i);
    });
    for i in places("NSCustomObject") {
        l.make(i);
    }
    for i in ["NSNumberFormatter", "NSDateFormatter", "NSUserDefaultsController", "NSObjectController", "NSArrayController", "NSTreeController", "NSDictionaryController"].into_iter().flat_map(places) {
        l.make(i);
    }
    for i in all(Kind::Other).filter(|&i| archive.objects[i].class_name == "NSClassSwapper") {
        l.make(i);
    }
    for k in [Kind::View, Kind::Other] {
        for i in all(k).filter(|&i| k == Kind::View || ["NSToolbar", "NSSplitViewItem"].contains(&archive.objects[i].class_name)) {
            l.make(i);
        }
    }
    all(Kind::Window).chain(all(Kind::WindowController)).chain(all(Kind::ViewController)).for_each(|i| {
        l.make(i);
    });
    // What is connected, but is nothing of the above.
    let connected: Vec<usize> = ["NSNibOutletConnector", "NSNibControlConnector", "NSNibBindingConnector"].into_iter().flat_map(places).flat_map(|i| ["NSSource", "NSDestination"].map(|k| archive.resolve_obj_field(i, k))).flatten().collect();
    connected.into_iter().for_each(|i| {
        l.make(i);
    });

    // Views in views, and the parts of each.
    let known = l.known.borrow().clone();
    let by_place = {
        let mut v: Vec<usize> = known.keys().copied().collect();
        v.sort_unstable();
        v
    };
    for &i in by_place.iter().filter(|&&i| l.kinds.borrow().get(&i) == Some(&Kind::View)) {
        for c in archive.resolve_obj_field(i, "NSSubviews").map(|a| archive.resolve_array_objs(a)).unwrap_or_default() {
            if let Some(&c) = known.get(&c) {
                crate::views::view_add_subview(known[&i], c);
            }
        }
    }
    let mut known = known;
    crate::cells::join(archive, &known);
    crate::text_view::from_nib(archive, &known);
    for f in [crate::table::from_nib, crate::panes::from_nib, crate::toolbar::from_nib] {
        let more = f(archive, &known);
        known.extend(more);
    }
    crate::collection::from_nib(archive, &known);
    crate::scrolling::from_nib(archive, &known);
    crate::chooser_panels::from_nib(archive, &known);
    let more = crate::autolayout::from_nib(archive, &known);
    known.extend(more);
    *l.known.borrow_mut() = known;
    l.join_menus(&mut res);

    // In the file's own order, but for what other things may be asked through.
    let order = data.and_then(|d| archive.resolve_obj_field(d, "NSConnections")).map(|c| archive.resolve_array_objs(c)).unwrap_or_default();
    let order = if order.is_empty() { (0..count).collect() } else { order };
    let of = |name: &'static str| order.iter().copied().filter(move |&i| archive.objects[i].class_name == name);
    of("NSNibOutletConnector").for_each(|i| l.outlet(i, &mut res));
    of("NSNibControlConnector").for_each(|i| l.action(i));
    for i in places("IBClassReference").first().map(|_| ()).into_iter().flat_map(|()| all(Kind::WindowController)) {
        l.window_of(i);
    }
    places("NSIBUserDefinedRuntimeAttributesConnector").into_iter().for_each(|i| l.attributes(i));
    of("NSIBHelpConnector").for_each(|i| l.help(i));
    places("NSNibAXAttributeConnector").into_iter().for_each(|i| l.accessibility(i));
    all(Kind::WindowController).for_each(|i| l.window_of(i));
    let is_controller = |&i: &usize| archive.resolve_obj_field(i, "NSSource").is_some_and(|s| is_a(l.known(s), "NSController"));
    let (first, rest): (Vec<usize>, Vec<usize>) = of("NSNibBindingConnector").partition(is_controller);
    first.into_iter().chain(rest).for_each(|i| l.binding(i));

    // All is there: each is told.
    let owner = l.ask.owner;
    let mut told = HashSet::new();
    let last = if l.ask.storyboard.is_null() { owner } else { NIL };
    let made = l.made.borrow().clone();
    for o in made.iter().copied().filter(|&o| o != owner).chain([last]).filter(|o| !o.is_null()) {
        if told.insert(o as usize) && responds(o, "awakeFromNib") {
            send(o, "awakeFromNib", &[]);
        }
    }
    for c in all(Kind::WindowController).map(|i| l.known(i)).filter(|c| !c.is_null()) {
        wc_mark_window_loaded(c as usize, true);
        send(c, "windowDidLoad", &[]);
    }

    // Names under which windows remember where they were, now that their size is settled.
    let windows: Vec<(usize, Id)> = all(Kind::Window).map(|i| (i, l.known(i))).filter(|w| !w.1.is_null()).collect();
    for &(i, w) in &windows {
        if let Some(n) = l.words(i, "NSFrameAutosaveName").filter(|n| !n.is_empty()) {
            send(w, "setFrameAutosaveName:", &[text(&n) as usize]);
        }
    }
    let shown = data.and_then(|d| archive.resolve_obj_field(d, "NSVisibleWindows")).map(|s| archive.resolve_array_objs(s)).unwrap_or_default();
    for w in shown.into_iter().map(|i| l.known(i)).filter(|w| is_a(*w, "NSWindow")) {
        send(w, if asks(w, "canBecomeKeyWindow", &[]) { "makeKeyAndOrderFront:" } else { "orderFront:" }, &[0]);
    }

    res.first_view = l.first_view.get();
    res.first_window = windows.first().map_or(NIL, |w| w.1);
    let controllers: Vec<Id> = all(Kind::WindowController).chain(all(Kind::ViewController)).map(|i| l.known(i)).filter(|c| !c.is_null()).collect();
    if res.scene_controller.is_null() {
        res.scene_controller = controllers.first().copied().unwrap_or(NIL);
    }
    res.top_level_objects = l.top_level(&res);
    // Coders are of no use once the file is gone.
    let me = std::ptr::from_ref(&l) as usize;
    CODERS.with_borrow_mut(|all| all.retain(|_, c| c.0 != me));
    res
}

impl Load<'_> {
    /// A window controller's window, where no outlet says it.
    fn window_of(&self, i: usize) {
        let c = self.known(i);
        if c.is_null() {
            return;
        }
        if let Some(w) = self.part(i, "IBWindowTemplate").map(|w| self.known(w)).filter(|w| !w.is_null()) {
            if send(c, "window", &[]).is_null() {
                send(c, "setWindow:", &[w as usize]);
            }
        }
        if let Some(v) = self.part(i, "IBWindowTemplateContentViewController").map(|v| self.known(v)).filter(|v| !v.is_null()) {
            if send(c, "contentViewController", &[]).is_null() {
                send(c, "setContentViewController:", &[v as usize]);
            }
        }
    }
    /// The objects that are in nothing else of the file.
    fn top_level(&self, res: &Loaded) -> Vec<Id> {
        let mut inner: HashSet<usize> = HashSet::new();
        for (i, o) in self.archive.objects.iter().enumerate() {
            for (k, v) in &o.fields {
                let NibVal::Obj(to) = v else { continue };
                if ["NSSubmenu", "NSWindowView", "NSContentView", "NSDocView", "NSHeaderView", "NSCornerView", "NSHScroller", "NSVScroller", "NSView", "NSHeaderClipView"].contains(k) {
                    inner.insert(*to);
                } else if ["NSSubviews", "NSMenuItems"].contains(k) {
                    inner.extend(self.archive.resolve_array_objs(*to));
                } else if *k == "NSMenu" && self.kinds.borrow().get(&i) != Some(&Kind::Menu) {
                    inner.insert(*to);
                }
            }
        }
        let mut all = Vec::new();
        let mut add = |o: Id| {
            if !o.is_null() && !all.contains(&o) {
                all.push(o);
            }
        };
        add(res.scene_controller);
        let mut places: Vec<(usize, Kind)> = self.kinds.borrow().iter().map(|(&i, &k)| (i, k)).collect();
        places.sort_unstable_by_key(|p| p.0);
        for (i, k) in places {
            let own = self.archive.objects[i].class_name;
            let whole = k != Kind::Other || own == "NSCustomObject" && Some(i) != self.root || own.ends_with("Controller") || own == "NSClassSwapper";
            if whole && !inner.contains(&i) && k != Kind::Item {
                add(self.known(i));
            }
        }
        all
    }
}

// ---------------------------------------------------------------- What an object is given to read

thread_local! {
    /// The file and the place each coder reads from.
    static CODERS: RefCell<HashMap<usize, (usize, usize)>> = RefCell::default();
}
fn reading<R>(coder: Id, key: Id, f: impl FnOnce(&Load<'_>, usize, &NibVal<'_>) -> R) -> Option<R> {
    let (l, i) = CODERS.with_borrow(|c| c.get(&(coder as usize)).copied())?;
    // SAFETY: a coder is forgotten before the file it reads is let go of.
    let l = unsafe { &*(l as *const Load<'_>) };
    let key = string(key)?;
    let v = l.archive.get_field(i, &key)?;
    Some(f(l, i, v))
}
extern "C-unwind" fn d_has(c: Id, _: Sel, key: Id) -> bool {
    reading(c, key, |_, _, v| !matches!(v, NibVal::Nil)).unwrap_or(false)
}
extern "C-unwind" fn d_object(c: Id, _: Sel, key: Id) -> Id {
    let made = reading(c, key, |l, _, v| match v {
        NibVal::Obj(i) => l.make(*i),
        NibVal::Data(b) => text(&String::from_utf8_lossy(b)),
        _ => NIL,
    });
    made.unwrap_or(NIL)
}
extern "C-unwind" fn d_object_of(c: Id, s: Sel, _class: Id, key: Id) -> Id {
    d_object(c, s, key)
}
extern "C-unwind" fn d_whole(c: Id, _: Sel, key: Id) -> i64 {
    let n = reading(c, key, |_, _, v| match v {
        NibVal::Int(v) => *v,
        NibVal::Bool(v) => *v as i64,
        NibVal::Float(v) => *v as i64,
        _ => 0,
    });
    n.unwrap_or(0)
}
extern "C-unwind" fn d_flag(c: Id, s: Sel, key: Id) -> bool {
    d_whole(c, s, key) != 0
}
extern "C-unwind" fn d_double(c: Id, _: Sel, key: Id) -> f64 {
    let n = reading(c, key, |_, _, v| match v {
        NibVal::Int(v) => *v as f64,
        NibVal::Float(v) => *v,
        _ => 0.0,
    });
    n.unwrap_or(0.0)
}
extern "C-unwind" fn d_float(c: Id, s: Sel, key: Id) -> f32 {
    d_double(c, s, key) as f32
}
extern "C-unwind" fn d_bytes(c: Id, _: Sel, key: Id, n: *mut usize) -> *const u8 {
    let d = d_object(c, std::ptr::null(), key);
    let d = if is_a(d, "NSData") { d } else { NIL };
    if !n.is_null() {
        // SAFETY: a place of the caller's.
        unsafe { *n = send(d, "length", &[]) as usize };
    }
    send(d, "bytes", &[]) as *const u8
}
fn rect(c: Id, key: Id) -> CGRect {
    let words = reading(c, key, |l, i, _| string(key).and_then(|k| l.words(i, &k))).flatten();
    words.and_then(|w| parse_ns_rect(&w)).unwrap_or_else(|| CGRect::new(0.0, 0.0, 0.0, 0.0))
}
extern "C-unwind" fn d_rect(c: Id, _: Sel, key: Id) -> CGRect {
    rect(c, key)
}
extern "C-unwind" fn d_size(c: Id, _: Sel, key: Id) -> obuntu_bridge_cg::CGSize {
    rect(c, key).size
}
extern "C-unwind" fn d_point(c: Id, _: Sel, key: Id) -> obuntu_bridge_cg::CGPoint {
    let s = rect(c, key).size;
    obuntu_bridge_cg::CGPoint { x: s.width, y: s.height }
}
extern "C-unwind" fn yes(_: Id, _: Sel) -> bool {
    true
}

pub fn register() {
    let c = define::<()>("_ObuntuNibCoder", "NSCoder");
    methods(c, &[
        ("allowsKeyedCoding", yes as P),
        ("containsValueForKey:", d_has as P),
        ("decodeObjectForKey:", d_object as P),
        ("decodePropertyListForKey:", d_object as P),
        ("decodeObjectOfClass:forKey:", d_object_of as P),
        ("decodeObjectOfClasses:forKey:", d_object_of as P),
        ("decodeArrayOfObjectsOfClass:forKey:", d_object_of as P),
        ("decodeArrayOfObjectsOfClasses:forKey:", d_object_of as P),
        ("decodeBoolForKey:", d_flag as P),
        ("decodeIntegerForKey:", d_whole as P),
        ("decodeIntForKey:", d_whole as P),
        ("decodeInt32ForKey:", d_whole as P),
        ("decodeInt64ForKey:", d_whole as P),
        ("decodeDoubleForKey:", d_double as P),
        ("decodeFloatForKey:", d_float as P),
        ("decodeBytesForKey:returnedLength:", d_bytes as P),
        ("decodeRectForKey:", d_rect as P),
        ("decodeSizeForKey:", d_size as P),
        ("decodePointForKey:", d_point as P),
    ]);
}
