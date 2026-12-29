//! Sheets (dialogs that belong to a window and keep it waiting) and `NSAlert`.
//!
//! A sheet is a window of its own on this desktop. While it is up its parent takes no clicks
//! or keys, and only one is up at a time; others wait their turn.

use crate::controls::{view, wrap};
use crate::views::{make_view_with_frame, set_view_frame, view_add_subview};
use crate::window::create_window_for_class;
use obuntu_abi_foundation::strings::nsstring_to_string;
use obuntu_abi_foundation::support::*;
use obuntu_abi_objc::selector::intern_sel;
use obuntu_bridge_cg::{CGRect, CTFont};
use std::sync::Mutex;

struct Sheet {
    parent: usize,
    window: Held,
    done: Held,
    /// What it ended with, kept until it has been told.
    shown: bool,
}
static SHEETS: Mutex<Vec<Sheet>> = Mutex::new(Vec::new());
fn sheets<R>(f: impl FnOnce(&mut Vec<Sheet>) -> R) -> R {
    f(&mut SHEETS.lock().unwrap_or_else(|e| e.into_inner()))
}
/// The sheet a window is waiting for, if any.
pub(crate) fn attached(parent: usize) -> usize {
    sheets(|s| s.iter().find(|s| s.parent == parent && s.shown).map_or(0, |s| s.window.get() as usize))
}
fn show_next(parent: usize) {
    if attached(parent) != 0 {
        return;
    }
    let next = sheets(|s| s.iter_mut().find(|s| s.parent == parent).map(|s| {
        s.shown = true;
        s.window.clone()
    }));
    if let Some(w) = next {
        notify("NSWindowWillBeginSheetNotification", parent as Id, NIL);
        send(w.get(), "center", &[]);
        send(w.get(), "makeKeyAndOrderFront:", &[0]);
    }
}
fn begin(parent: Id, window: Id, done: Id, first: bool) {
    if window.is_null() {
        return;
    }
    let sheet = Sheet { parent: parent as usize, window: Held::new(window), done: keep_block(done), shown: false };
    sheets(|s| {
        // An urgent sheet comes before those still waiting.
        let at = if first { s.iter().position(|s| s.parent == parent as usize && !s.shown).unwrap_or(s.len()) } else { s.len() };
        s.insert(at, sheet);
    });
    show_next(parent as usize);
}
fn end(window: Id, code: isize) {
    let Some(s) = sheets(|s| s.iter().position(|s| s.window.get() == window).map(|i| s.remove(i))) else { return };
    send(window, "orderOut:", &[0]);
    notify("NSWindowDidEndSheetNotification", s.parent as Id, NIL);
    if s.parent != 0 {
        send(s.parent as Id, "makeKeyAndOrderFront:", &[0]);
    }
    call(s.done.get(), &[code as u64]);
    show_next(s.parent);
}
extern "C-unwind" fn w_begin(this: Id, _: Sel, sheet: Id, done: Id) {
    begin(this, sheet, done, false);
}
extern "C-unwind" fn w_begin_critical(this: Id, _: Sel, sheet: Id, done: Id) {
    begin(this, sheet, done, true);
}
const STOP: isize = -1000;
extern "C-unwind" fn w_end(_: Id, _: Sel, sheet: Id) {
    end(sheet, STOP);
}
extern "C-unwind" fn w_end_code(_: Id, _: Sel, sheet: Id, code: isize) {
    end(sheet, code);
}
extern "C-unwind" fn w_attached(this: Id, _: Sel) -> Id {
    attached(this as usize) as Id
}
extern "C-unwind" fn w_sheets(this: Id, _: Sel) -> Id {
    array(sheets(|s| s.iter().filter(|s| s.parent == this as usize).map(|s| objc_retain(s.window.get())).collect()))
}
extern "C-unwind" fn w_parent(this: Id, _: Sel) -> Id {
    sheets(|s| s.iter().find(|s| s.window.get() == this).map_or(NIL, |s| s.parent as Id))
}
extern "C-unwind" fn w_is_sheet(this: Id, _: Sel) -> bool {
    sheets(|s| s.iter().any(|s| s.window.get() == this))
}
/// The older way, which sends a message at the end: `sheetDidEnd:returnCode:contextInfo:`.
extern "C-unwind" fn a_begin(_: Id, _: Sel, sheet: Id, parent: Id, delegate: Id, ended: Sel, context: usize) {
    let done = obuntu_abi_objc::blocks::host_block(1, {
        let (sheet, delegate, ended) = (sheet as usize, delegate as usize, ended as usize);
        move |a| {
            if delegate != 0 && ended != 0 {
                obuntu_abi_objc::runtime::objc_msgSend(delegate as Id, ended as Sel, sheet, a[0] as usize, context, 0);
            }
        }
    });
    begin(parent, sheet, done as Id, false);
    obuntu_abi_objc::blocks::block_release(done);
}

// ---------------------------------------------------------------- NSAlert

const FIRST_BUTTON: isize = 1000;
#[derive(Default)]
struct Alert {
    window: Held,
    message: Held,
    details: Held,
    icon: Held,
    accessory: Held,
    suppression: Held,
    shows_suppression: bool,
    shows_help: bool,
    help_anchor: Held,
    buttons: Vec<Held>,
    style: usize,
    delegate: usize,
    laid_out: bool,
}
fn alert<R>(o: Id, f: impl FnOnce(&mut Alert) -> R) -> R {
    with::<Alert, _>(o, f)
}

macro_rules! kept {
    ($($get:ident $set:ident $field:ident;)*) => { $(
        extern "C-unwind" fn $get(this: Id, _: Sel) -> Id {
            alert(this, |a| a.$field.clone()).get()
        }
        extern "C-unwind" fn $set(this: Id, _: Sel, v: Id) {
            let v = Held::new(v);
            let _old = alert(this, |a| {
                a.laid_out = false;
                std::mem::replace(&mut a.$field, v)
            });
        }
    )* };
}
kept! {
    al_message al_set_message message;
    al_details al_set_details details;
    al_icon al_set_icon icon;
    al_accessory al_set_accessory accessory;
    al_anchor al_set_anchor help_anchor;
}
macro_rules! plain {
    ($($get:ident $set:ident $field:ident $ty:ty;)*) => { $(
        extern "C-unwind" fn $get(this: Id, _: Sel) -> $ty {
            alert(this, |a| a.$field as $ty)
        }
        extern "C-unwind" fn $set(this: Id, _: Sel, v: $ty) {
            alert(this, |a| (a.$field, a.laid_out) = (v as _, false));
        }
    )* };
}
plain! {
    al_style al_set_style style usize;
    al_delegate al_set_delegate delegate usize;
    al_shows_suppression al_set_shows_suppression shows_suppression bool;
    al_shows_help al_set_shows_help shows_help bool;
}

extern "C-unwind" fn al_add_button(this: Id, _: Sel, title: Id) -> Id {
    let n = alert(this, |a| a.buttons.len());
    let b = send(class("NSButton"), "buttonWithTitle:target:action:", &[title as usize, this as usize, intern_sel("_obuntuPressed:") as usize]);
    send(b, "setTag:", &[(FIRST_BUTTON + n as isize) as usize]);
    // Return presses the first button, Escape one called Cancel, and Command-D "Don't Save".
    const COMMAND: usize = 1 << 20;
    let name = nsstring_to_string(title).unwrap_or_default();
    let (key, held) = match name.as_str() {
        _ if n == 0 => ("\r", 0),
        "Cancel" => ("\u{1b}", 0),
        "Don't Save" | "Don’t Save" => ("d", COMMAND),
        _ => ("", 0),
    };
    send(b, "setKeyEquivalent:", &[text(key) as usize]);
    send(b, "setKeyEquivalentModifierMask:", &[held]);
    let kept = Held::new(b);
    alert(this, |a| {
        a.buttons.push(kept);
        a.laid_out = false;
    });
    b
}
extern "C-unwind" fn al_buttons(this: Id, _: Sel) -> Id {
    array(alert(this, |a| a.buttons.iter().map(|b| objc_retain(b.get())).collect()))
}
extern "C-unwind" fn al_suppression(this: Id, _: Sel) -> Id {
    if alert(this, |a| a.suppression.get().is_null()) {
        let b = send(class("NSButton"), "checkboxWithTitle:target:action:", &[text("Do not show this message again") as usize, 0, 0]);
        let b = Held::new(b);
        alert(this, |a| a.suppression = b);
    }
    alert(this, |a| a.suppression.clone()).get()
}
extern "C-unwind" fn al_pressed(this: Id, _: Sel, button: Id) {
    finish(this, send(button, "tag", &[]) as isize);
}
fn finish(this: Id, code: isize) {
    let w = al_window(this, std::ptr::null());
    if asks(w, "isSheet", &[]) {
        end(w, code);
    } else {
        send(crate::app::shared_application(), "stopModalWithCode:", &[code as usize]);
        send(w, "orderOut:", &[0]);
    }
}
extern "C-unwind" fn al_help(this: Id, _: Sel, _button: Id) {
    let d = alert(this, |a| a.delegate) as Id;
    if responds(d, "alertShowHelp:") && asks(d, "alertShowHelp:", &[this as usize]) {
        return;
    }
    let anchor = al_anchor(this, std::ptr::null());
    send(send(class("NSHelpManager"), "sharedHelpManager", &[]), "openHelpAnchor:inBook:", &[anchor as usize, 0]);
}
extern "C-unwind" fn al_window(this: Id, _: Sel) -> Id {
    if alert(this, |a| a.window.get().is_null()) {
        const TITLED: usize = 1;
        let w = create_window_for_class(class("NSPanel") as *const _, "Alert", CGRect::new(0.0, 0.0, 420.0, 160.0), TITLED);
        let name = send(send(class("NSProcessInfo"), "processInfo", &[]), "processName", &[]);
        send(w, "setTitle:", &[name as usize]);
        let w = Held::new(objc_autorelease(w));
        alert(this, |a| a.window = w);
    }
    alert(this, |a| a.window.clone()).get()
}

const WIDTH: f64 = 420.0;
const EDGE: f64 = 20.0;
const ICON: f64 = 64.0;
fn label(s: &str, size: f64, bold: bool, width: f64) -> (Id, f64) {
    let make = if bold { "boldSystemFontOfSize:" } else { "systemFontOfSize:" };
    let l = send(class("NSTextField"), "wrappingLabelWithString:", &[text(s) as usize]);
    let sel = intern_sel(make);
    let f: extern "C-unwind" fn(Id, Sel, f64) -> Id = unsafe { std::mem::transmute(obuntu_abi_objc::runtime::class_getMethodImplementation(obuntu_abi_objc::runtime::object_getClass(class("NSFont")), sel)) };
    send(l, "setFont:", &[f(class("NSFont"), sel, size) as usize]);
    let lines = wrap(s, &CTFont::styled("SF Pro", size, bold), width - 8.0).len();
    (l, lines as f64 * (size * 1.25).ceil() + 4.0)
}
/// Builds what the alert shows, from the top down, and gives the window its size.
extern "C-unwind" fn al_layout(this: Id, s: Sel) {
    if alert(this, |a| std::mem::replace(&mut a.laid_out, true)) {
        return;
    }
    if alert(this, |a| a.buttons.is_empty()) {
        al_add_button(this, s, text("OK"));
        alert(this, |a| a.laid_out = true);
    }
    let window = al_window(this, s);
    let own = alert(this, |a| (a.message.clone(), a.details.clone(), a.icon.clone(), a.accessory.clone(), a.buttons.clone(), a.shows_suppression, a.shows_help));
    let (message, details, icon, accessory, buttons, suppressible, helpful) = own;
    let left = EDGE + ICON + 16.0;
    let room = WIDTH - left - EDGE;
    // Each piece with its height, left edge and width; places come once the whole is known.
    let mut pieces: Vec<(Id, f64, f64, f64)> = Vec::new();
    let title = string(message.get()).unwrap_or("Alert".into());
    let (l, h) = label(&title, 14.0, true, room);
    pieces.push((l, h, left, room));
    if let Some(d) = string(details.get()).filter(|d| !d.is_empty()) {
        let (l, h) = label(&d, 12.0, false, room);
        pieces.push((l, h, left, room));
    }
    if let Some(v) = view(accessory.get()) {
        pieces.push((accessory.get(), v.frame.size.height, left, v.frame.size.width));
    }
    if suppressible {
        pieces.push((al_suppression(this, s), 18.0, left, room));
    }
    const SPACE: f64 = 10.0;
    const BUTTON: f64 = 28.0;
    let body: f64 = pieces.iter().map(|p| p.1 + SPACE).sum::<f64>() - SPACE;
    let widest = pieces.iter().map(|p| p.2 + p.3 + EDGE).fold(WIDTH, f64::max);
    // Buttons that do not fit beside each other are stacked.
    let widths: Vec<f64> = buttons.iter().map(|b| fitted(b.get()).max(84.0)).collect();
    let row = widths.iter().map(|w| w + SPACE).sum::<f64>() - SPACE + if helpful { BUTTON + SPACE } else { 0.0 };
    let stacked = row > widest - left - EDGE;
    let feet = if stacked { buttons.len() as f64 * (BUTTON + 6.0) - 6.0 } else { BUTTON };
    let height = EDGE + body.max(ICON) + EDGE + feet + EDGE;

    let content = make_view_with_frame(CGRect::new(0.0, 0.0, widest, height));
    let mut top = height - EDGE;
    let image = Some(icon.get()).filter(|i| !i.is_null()).unwrap_or_else(|| send(crate::app::shared_application(), "applicationIconImage", &[]));
    if !image.is_null() {
        let v = send(class("NSImageView"), "imageViewWithImage:", &[image as usize]);
        const UP_OR_DOWN: usize = 3;
        send(v, "setImageScaling:", &[UP_OR_DOWN]);
        place(content, v, CGRect::new(EDGE, top - ICON, ICON, ICON));
    }
    for (v, h, x, w) in pieces {
        place(content, v, CGRect::new(x, top - h, w, h));
        top -= h + SPACE;
    }
    // The first button is the furthest right, or on top.
    let mut x = widest - EDGE;
    let mut y = EDGE + feet;
    for (b, w) in buttons.iter().zip(&widths) {
        if stacked {
            y -= BUTTON;
            place(content, b.get(), CGRect::new(left, y, widest - left - EDGE, BUTTON));
            y -= 6.0;
        } else {
            x -= w;
            place(content, b.get(), CGRect::new(x, EDGE, *w, BUTTON));
            x -= SPACE;
        }
    }
    if helpful {
        let b = send(class("NSButton"), "buttonWithTitle:target:action:", &[text("?") as usize, this as usize, intern_sel("_obuntuHelp:") as usize]);
        place(content, b, CGRect::new(EDGE, EDGE, BUTTON, BUTTON));
    }
    let sel = intern_sel("setContentSize:");
    let f: extern "C-unwind" fn(Id, Sel, obuntu_bridge_cg::CGSize) =
        unsafe { std::mem::transmute(obuntu_abi_objc::runtime::class_getMethodImplementation(obuntu_abi_objc::runtime::object_getClass(window), sel)) };
    f(window, sel, obuntu_bridge_cg::CGSize { width: widest, height });
    send(window, "setContentView:", &[content as usize]);
}
fn fitted(b: Id) -> f64 {
    send(b, "sizeToFit", &[]);
    view(b).map_or(0.0, |v| v.frame.size.width)
}
fn place(content: Id, v: Id, frame: CGRect) {
    send(v, "removeFromSuperview", &[]);
    set_view_frame(v, frame);
    view_add_subview(content, v);
}
extern "C-unwind" fn al_run(this: Id, _: Sel) -> isize {
    let kept = Held::new(this);
    if std::env::var_os("OBUNTU_MAC_TRACE_APP").is_some() {
        let msg = string(send(this, "messageText", &[])).unwrap_or_default();
        let info = string(send(this, "informativeText", &[])).unwrap_or_default();
        eprintln!("[appkit] NSAlert runModal: message={msg:?} info={info:?}");
    }
    send(this, "layout", &[]);
    let w = al_window(this, std::ptr::null());
    let code = send(crate::app::shared_application(), "runModalForWindow:", &[w as usize]) as isize;
    send(w, "orderOut:", &[0]);
    drop(kept);
    code
}
extern "C-unwind" fn al_sheet(this: Id, _: Sel, parent: Id, done: Id) {
    send(this, "layout", &[]);
    // The alert has to last as long as its sheet.
    let (kept, block) = (Held::new(this), keep_block(done));
    let ended = obuntu_abi_objc::blocks::host_block(1, move |a| {
        call(block.get(), &[a[0]]);
        let _ = &kept;
    });
    begin(parent, al_window(this, std::ptr::null()), ended as Id, false);
    obuntu_abi_objc::blocks::block_release(ended);
}
extern "C-unwind" fn al_with_error(class: Id, _: Sel, error: Id) -> Id {
    let a = make(class, Alert::default());
    let of = |m: &str| send(error, m, &[]);
    send(a, "setMessageText:", &[of("localizedDescription") as usize]);
    if responds(error, "localizedRecoverySuggestion") {
        let more = of("localizedRecoverySuggestion");
        let more = if more.is_null() && responds(error, "localizedFailureReason") { of("localizedFailureReason") } else { more };
        send(a, "setInformativeText:", &[more as usize]);
        for title in obuntu_abi_foundation::collections::nsarray_to_vec(of("localizedRecoveryOptions")).unwrap_or_default() {
            send(a, "addButtonWithTitle:", &[title as usize]);
        }
    }
    a
}

pub fn register() {
    methods(class("NSWindow"), &[
        ("beginSheet:completionHandler:", w_begin as P),
        ("beginCriticalSheet:completionHandler:", w_begin_critical as P),
        ("endSheet:", w_end as P),
        ("endSheet:returnCode:", w_end_code as P),
        ("attachedSheet", w_attached as P),
        ("sheets", w_sheets as P),
        ("sheetParent", w_parent as P),
        ("isSheet", w_is_sheet as P),
    ]);
    methods(class("NSApplication"), &[
        ("beginSheet:modalForWindow:modalDelegate:didEndSelector:contextInfo:", a_begin as P),
        ("endSheet:", w_end as P),
        ("endSheet:returnCode:", w_end_code as P),
    ]);
    let a = define::<Alert>("NSAlert", "NSObject");
    class_methods(a, &[("alertWithError:", al_with_error as P)]);
    methods(a, &[
        ("init", init::<Alert> as P),
        ("messageText", al_message as P),
        ("setMessageText:", al_set_message as P),
        ("informativeText", al_details as P),
        ("setInformativeText:", al_set_details as P),
        ("icon", al_icon as P),
        ("setIcon:", al_set_icon as P),
        ("accessoryView", al_accessory as P),
        ("setAccessoryView:", al_set_accessory as P),
        ("helpAnchor", al_anchor as P),
        ("setHelpAnchor:", al_set_anchor as P),
        ("alertStyle", al_style as P),
        ("setAlertStyle:", al_set_style as P),
        ("delegate", al_delegate as P),
        ("setDelegate:", al_set_delegate as P),
        ("showsSuppressionButton", al_shows_suppression as P),
        ("setShowsSuppressionButton:", al_set_shows_suppression as P),
        ("showsHelp", al_shows_help as P),
        ("setShowsHelp:", al_set_shows_help as P),
        ("suppressionButton", al_suppression as P),
        ("addButtonWithTitle:", al_add_button as P),
        ("buttons", al_buttons as P),
        ("window", al_window as P),
        ("layout", al_layout as P),
        ("runModal", al_run as P),
        ("beginSheetModalForWindow:completionHandler:", al_sheet as P),
        ("_obuntuPressed:", al_pressed as P),
        ("_obuntuHelp:", al_help as P),
    ]);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn question() -> Id {
        crate::init_appkit_classes();
        let a = objc_autorelease(obuntu_abi_objc::runtime::objc_alloc_init(obuntu_abi_foundation::payload::get_class("NSAlert")));
        send(a, "setMessageText:", &[text("Do you want to save the changes you made to “Drawing”?") as usize]);
        send(a, "setInformativeText:", &[text("Your changes will be lost if you don’t save them. This text is long enough to need another line.") as usize]);
        for t in ["Save", "Cancel", "Don’t Save"] {
            send(a, "addButtonWithTitle:", &[text(t) as usize]);
        }
        send(a, "setShowsSuppressionButton:", &[1]);
        a
    }
    fn button(a: Id, i: usize) -> Id {
        send(send(a, "buttons", &[]), "objectAtIndex:", &[i])
    }

    #[test]
    fn alerts_show_themselves_and_say_what_was_pressed() {
        let _key = crate::KEY_WINDOW.lock().unwrap_or_else(|e| e.into_inner());
        let a = question();
        send(a, "layout", &[]);
        let w = send(a, "window", &[]);
        assert!(crate::window::composite_window(w as usize));
        let (width, height, rgba) = crate::window::window_rgba_snapshot(w as usize).unwrap();
        if let Some(to) = std::env::var_os("OBUNTU_TEST_PICTURES") {
            crate::window::save_window_screenshot(w as usize, &std::path::Path::new(&to).join("alert.png")).unwrap();
        }
        let colours: std::collections::HashSet<[u8; 4]> = rgba.chunks_exact(4).map(|p| p.try_into().unwrap()).collect();
        assert!(width > height && colours.len() > 40, "{width}x{height} with {} colours", colours.len());
        let (frame, other) = (view(button(a, 0)).unwrap().frame, view(button(a, 1)).unwrap().frame);
        assert!(frame.origin.x > other.origin.x, "the first button is on the right");

        // As the main thread's run loop has it.
        use obuntu_abi_darwin::runloop::{cf_runloop_add_common_mode, cf_runloop_get_current};
        cf_runloop_add_common_mode(cf_runloop_get_current(), text(crate::appkit_ext::MODAL_MODE));
        obuntu_abi_foundation::nsobject_ext::perform_soon(button(a, 2), "performClick:");
        assert_eq!(send(a, "runModal", &[]) as isize, FIRST_BUTTON + 2);
    }

    #[test]
    fn sheets_hold_their_window_and_take_turns() {
        let _key = crate::KEY_WINDOW.lock().unwrap_or_else(|e| e.into_inner());
        crate::init_appkit_classes();
        static SAID: Mutex<Vec<(u8, u64)>> = Mutex::new(Vec::new());
        let parent = crate::window::create_window("parent", 300, 200);
        let (first, second) = (crate::window::create_window("first", 100, 100), crate::window::create_window("second", 100, 100));
        let done = |n: u8| obuntu_abi_objc::blocks::host_block(1, move |a| SAID.lock().unwrap().push((n, a[0]))) as usize;
        send(parent, "beginSheet:completionHandler:", &[first as usize, done(1)]);
        send(parent, "beginSheet:completionHandler:", &[second as usize, done(2)]);
        assert_eq!(send(parent, "attachedSheet", &[]), first);
        assert!(crate::appkit_ext::is_waiting(parent) && !crate::appkit_ext::is_waiting(first));
        send(parent, "endSheet:returnCode:", &[first as usize, 7]);
        assert_eq!((send(parent, "attachedSheet", &[]), send(second, "sheetParent", &[])), (second, parent));
        send(parent, "endSheet:", &[second as usize]);
        assert_eq!(*SAID.lock().unwrap(), [(1, 7), (2, STOP as u64)]);
        assert!(!crate::appkit_ext::is_waiting(parent));
    }
}
