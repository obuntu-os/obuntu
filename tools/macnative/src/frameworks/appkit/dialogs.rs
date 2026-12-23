//! `NSAlert`, `NSSavePanel` and `NSOpenPanel`.
//!
//! An alert is asked in Obuntu's own question form (`obuntu-form`): its message and details,
//! every button (the first is the default answer, a "Cancel" or Escape button is the form's
//! Cancel, the rest are extra answers), the "Do not show this again" checkbox, and the text
//! fields, checkboxes and pop-up menus of an accessory view. Open and save panels are the
//! desktop's file chooser (`org.freedesktop.portal.FileChooser`, which Obuntu's file manager
//! provides). `runModal` keeps the app's run loop going while the user answers; the sheet and
//! completion-handler forms answer on the main queue, as on macOS.

#![allow(non_snake_case)]

use super::support::*;
use crate::frameworks::mediaplayer::dbus::{self, Conn, Msg, R, V};
use crate::frameworks::objc;
use crate::frameworks::sys::json::{self, J};
use crate::frameworks::sys::objc_util::{call_block, copy_block, release_block, States};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};

pub const FIRST_BUTTON: i64 = 1000;
const RESPONSE_OK: i64 = 1;
const RESPONSE_CANCEL: i64 = 0;

// ---------------------------------------------------------------- shared

/// JSON string literal.
fn js(s: &str) -> String {
    let mut o = String::with_capacity(s.len() + 2);
    o.push('"');
    for c in s.chars() {
        match c {
            '"' => o.push_str("\\\""),
            '\\' => o.push_str("\\\\"),
            '\n' => o.push_str("\\n"),
            '\r' => o.push_str("\\r"),
            '\t' => o.push_str("\\t"),
            c if (c as u32) < 0x20 => o.push_str(&format!("\\u{:04x}", c as u32)),
            c => o.push(c),
        }
    }
    o.push('"');
    o
}

fn retained(obj: u64) -> u64 {
    if obj != 0 {
        retain_obj(obj);
    }
    obj
}

fn replace_obj(slot: &mut u64, obj: u64) {
    let old = *slot;
    *slot = retained(obj);
    if old != 0 {
        release_obj(old);
    }
}

fn send(obj: u64, sel: &str, args: &[u64]) -> u64 {
    if obj == 0 {
        return 0;
    }
    unsafe { objc::msg_send(obj, sel, args) }
}

fn array_items(arr: u64) -> Vec<u64> {
    let n = send(arr, "count", &[]);
    (0..n).map(|i| send(arr, "objectAtIndex:", &[i])).collect()
}

/// Ask in Obuntu's form. `None` when there is no Obuntu shell to ask in.
fn ask_form(spec: &str) -> Option<J> {
    if let Ok(answer) = std::env::var("OBUNTU_MAC_FORM_ANSWER") {
        // test / policy hook: the answer the form would have given
        return json::parse(&answer);
    }
    if std::env::var("OBUNTU_MAC_OFFSCREEN").as_deref() == Ok("1") {
        return None;
    }
    let out = Command::new("obuntu-form").arg(spec).stdin(Stdio::null()).stderr(Stdio::null()).output().ok()?;
    match out.status.code() {
        Some(0) => json::parse(String::from_utf8_lossy(&out.stdout).trim()),
        Some(1) => Some(J::Obj(vec![("ok".into(), J::Bool(false))])),
        _ => None,
    }
}

/// Run `work` off the main thread while the app's run loop keeps going in a modal session;
/// returns its result.
fn run_modal_with<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> T {
    let slot: Arc<Mutex<Option<T>>> = Arc::new(Mutex::new(None));
    let s2 = slot.clone();
    std::thread::spawn(move || {
        let r = work();
        *s2.lock().unwrap_or_else(|e| e.into_inner()) = Some(r);
        crate::frameworks::dispatch::run_on_main(|| super::app::stop_modal(0));
    });
    loop {
        super::app::run_modal(0);
        if let Some(r) = slot.lock().unwrap_or_else(|e| e.into_inner()).take() {
            return r;
        }
        if super::app::terminating() {
            // the app is quitting: wait for the answer without a run loop
            loop {
                if let Some(r) = slot.lock().unwrap_or_else(|e| e.into_inner()).take() {
                    return r;
                }
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
        }
    }
}

/// Run `work` off the main thread and hand its result to `done` on the main queue.
fn run_async<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static, done: impl FnOnce(T) + Send + 'static) {
    std::thread::spawn(move || {
        let r = work();
        crate::frameworks::dispatch::run_on_main(move || done(r));
    });
}

// ---------------------------------------------------------------- NSAlert

#[derive(Default)]
struct Alert {
    message: String,
    info: String,
    style: i64,
    buttons: Vec<u64>,
    shows_suppression: bool,
    suppression: u64,
    accessory: u64,
    delegate: u64,
    icon: u64,
    help_anchor: u64,
    shows_help: bool,
    window: u64,
}

static ALERTS: States<Alert> = States::new();

fn with_alert<R>(this: u64, f: impl FnOnce(&mut Alert) -> R) -> R {
    let a = ALERTS.of(this);
    let mut g = a.lock().unwrap_or_else(|e| e.into_inner());
    f(&mut g)
}

unsafe extern "C" fn al_dealloc(this: u64, sel: u64) {
    if let Some(a) = ALERTS.remove(this) {
        let a = a.lock().unwrap_or_else(|e| e.into_inner());
        for &b in &a.buttons {
            release_obj(b);
        }
        for o in [a.suppression, a.accessory, a.icon, a.help_anchor, a.window] {
            if o != 0 {
                release_obj(o);
            }
        }
    }
    let imp = unsafe { objc::obuntu_objc_lookup(objc::nsobject(), sel) };
    if imp != 0 {
        let f: extern "C" fn(u64, u64) = unsafe { std::mem::transmute(imp) };
        f(this, sel);
    }
}

unsafe extern "C" fn al_set_msg(this: u64, _: u64, s: u64) { with_alert(this, |a| a.message = text(s)) }
unsafe extern "C" fn al_msg(this: u64, _: u64) -> u64 { ns(&with_alert(this, |a| a.message.clone())) }
unsafe extern "C" fn al_set_info(this: u64, _: u64, s: u64) { with_alert(this, |a| a.info = text(s)) }
unsafe extern "C" fn al_info(this: u64, _: u64) -> u64 { ns(&with_alert(this, |a| a.info.clone())) }
unsafe extern "C" fn al_set_style(this: u64, _: u64, s: i64) { with_alert(this, |a| a.style = s) }
unsafe extern "C" fn al_style(this: u64, _: u64) -> i64 { with_alert(this, |a| a.style) }
unsafe extern "C" fn al_set_icon(this: u64, _: u64, i: u64) { with_alert(this, |a| replace_obj(&mut a.icon, i)) }
unsafe extern "C" fn al_icon(this: u64, _: u64) -> u64 {
    let i = with_alert(this, |a| a.icon);
    if i != 0 { i } else { send(send(class("NSApplication"), "sharedApplication", &[]), "applicationIconImage", &[]) }
}
unsafe extern "C" fn al_set_delegate(this: u64, _: u64, d: u64) { with_alert(this, |a| a.delegate = d) }
unsafe extern "C" fn al_delegate(this: u64, _: u64) -> u64 { with_alert(this, |a| a.delegate) }
unsafe extern "C" fn al_set_shows_help(this: u64, _: u64, b: bool) { with_alert(this, |a| a.shows_help = b) }
unsafe extern "C" fn al_shows_help(this: u64, _: u64) -> bool { with_alert(this, |a| a.shows_help) }
unsafe extern "C" fn al_set_help_anchor(this: u64, _: u64, s: u64) { with_alert(this, |a| replace_obj(&mut a.help_anchor, s)) }
unsafe extern "C" fn al_help_anchor(this: u64, _: u64) -> u64 { with_alert(this, |a| a.help_anchor) }
unsafe extern "C" fn al_set_accessory(this: u64, _: u64, v: u64) { with_alert(this, |a| replace_obj(&mut a.accessory, v)) }
unsafe extern "C" fn al_accessory(this: u64, _: u64) -> u64 { with_alert(this, |a| a.accessory) }
unsafe extern "C" fn al_set_shows_supp(this: u64, _: u64, b: bool) { with_alert(this, |a| a.shows_suppression = b) }
unsafe extern "C" fn al_shows_supp(this: u64, _: u64) -> bool { with_alert(this, |a| a.shows_suppression) }

unsafe extern "C" fn al_suppression_button(this: u64, _: u64) -> u64 {
    let b = with_alert(this, |a| a.suppression);
    if b != 0 {
        return b;
    }
    let b = retained(send(class("NSButton"), "checkboxWithTitle:target:action:", &[ns("Do not show this message again"), 0, 0]));
    with_alert(this, |a| {
        if a.suppression == 0 {
            a.suppression = b;
            b
        } else {
            release_obj(b);
            a.suppression
        }
    })
}

unsafe extern "C" fn al_add_button(this: u64, _: u64, title: u64) -> u64 {
    let t = text(title);
    let b = retained(send(class("NSButton"), "buttonWithTitle:target:action:", &[ns(&t), 0, 0]));
    let i = with_alert(this, |a| {
        a.buttons.push(b);
        a.buttons.len() as i64 - 1
    });
    send(b, "setTag:", &[(FIRST_BUTTON + i) as u64]);
    // macOS's key equivalents: Return for the first button, Escape for "Cancel", ⌘D for "Don't Save"
    let key = if i == 0 {
        "\r"
    } else if t.eq_ignore_ascii_case("cancel") {
        "\u{1b}"
    } else if t.starts_with("Don") && t.contains("Save") {
        "d"
    } else {
        ""
    };
    if !key.is_empty() {
        send(b, "setKeyEquivalent:", &[ns(key)]);
    }
    b
}
unsafe extern "C" fn al_buttons(this: u64, _: u64) -> u64 { array_of(&with_alert(this, |a| a.buttons.clone())) }

unsafe extern "C" fn al_window(this: u64, _: u64) -> u64 {
    let w = with_alert(this, |a| a.window);
    if w != 0 {
        return w;
    }
    // The form is the alert's real window; this panel stands for it to code that styles or
    // positions `alert.window` (it is never shown).
    let p = send(class("NSPanel"), "alloc", &[]);
    let p = send(p, "init", &[]);
    with_alert(this, |a| {
        if a.window == 0 {
            a.window = p;
            p
        } else {
            release_obj(p);
            a.window
        }
    })
}
unsafe extern "C" fn al_layout(_: u64, _: u64) {}

/// One control of the accessory view that the form asks for.
enum Acc {
    Text(u64, String),
    Check(u64, String),
    Popup(u64, String),
}

fn collect_accessory(view: u64, out: &mut Vec<Acc>, labels: &mut Vec<String>) {
    if view == 0 {
        return;
    }
    let id = format!("a{}", out.len());
    if is_kind(view, "NSPopUpButton") {
        out.push(Acc::Popup(view, id));
        return;
    }
    if is_kind(view, "NSButton") {
        out.push(Acc::Check(view, id));
        return;
    }
    if is_kind(view, "NSTextField") {
        if send(view, "isEditable", &[]) & 1 != 0 {
            out.push(Acc::Text(view, id));
        } else {
            let t = text(send(view, "stringValue", &[]));
            if !t.trim().is_empty() {
                labels.push(t);
            }
        }
        return;
    }
    for sub in array_items(send(view, "subviews", &[])) {
        collect_accessory(sub, out, labels);
    }
}

struct AlertAsk {
    spec: String,
    /// code for each answer id
    codes: Vec<(String, i64)>,
    cancel_code: i64,
    acc: Vec<Acc>,
    suppression: u64,
    title: String,
}

fn build_alert(this: u64) -> AlertAsk {
    let (message, info, style, mut buttons, shows_supp, accessory) =
        with_alert(this, |a| (a.message.clone(), a.info.clone(), a.style, a.buttons.clone(), a.shows_suppression, a.accessory));
    if buttons.is_empty() {
        unsafe { al_add_button(this, 0, ns("OK")) };
        buttons = with_alert(this, |a| a.buttons.clone());
    }
    let titles: Vec<String> = buttons.iter().map(|&b| text(send(b, "title", &[]))).collect();
    let keys: Vec<String> = buttons.iter().map(|&b| text(send(b, "keyEquivalent", &[]))).collect();
    let cancel_idx = (1..buttons.len()).find(|&i| keys[i] == "\u{1b}" || titles[i].eq_ignore_ascii_case("cancel"));
    let mut codes = vec![("ok".to_string(), FIRST_BUTTON)];
    let mut extra = Vec::new();
    for i in 1..buttons.len() {
        if Some(i) == cancel_idx {
            continue;
        }
        let id = format!("b{i}");
        extra.push(format!("{{\"id\":{},\"label\":{}}}", js(&id), js(&titles[i])));
        codes.push((id, FIRST_BUTTON + i as i64));
    }
    // Dismissing the form (Escape, a click outside) answers Cancel, or with no Cancel button the
    // last one, as close to macOS (where such an alert cannot be dismissed) as a form allows.
    let cancel_code = FIRST_BUTTON + cancel_idx.unwrap_or(buttons.len() - 1) as i64;
    let mut fields = Vec::new();
    let mut labels = Vec::new();
    let mut acc = Vec::new();
    collect_accessory(accessory, &mut acc, &mut labels);
    for l in &labels {
        fields.push(format!("{{\"id\":\"l{}\",\"type\":\"info\",\"label\":{}}}", fields.len(), js(l)));
    }
    for a in &acc {
        match a {
            Acc::Text(v, id) => {
                let secure = is_kind(*v, "NSSecureTextField");
                let value = text(send(*v, "stringValue", &[]));
                let ph = text(send(*v, "placeholderString", &[]));
                fields.push(format!(
                    "{{\"id\":{},\"type\":{},\"label\":\"\",\"value\":{},\"placeholder\":{}}}",
                    js(id),
                    js(if secure { "password" } else { "text" }),
                    js(&value),
                    js(&ph)
                ));
            }
            Acc::Check(v, id) => {
                let on = send(*v, "state", &[]) as i64 == 1;
                fields.push(format!(
                    "{{\"id\":{},\"type\":\"toggle\",\"label\":{},\"value\":{on}}}",
                    js(id),
                    js(&text(send(*v, "title", &[])))
                ));
            }
            Acc::Popup(v, id) => {
                let items: Vec<String> = array_items(send(*v, "itemTitles", &[])).into_iter().map(text).collect();
                let sel = text(send(*v, "titleOfSelectedItem", &[]));
                fields.push(format!(
                    "{{\"id\":{},\"type\":\"choice\",\"label\":\"\",\"value\":{},\"options\":[{}]}}",
                    js(id),
                    js(&sel),
                    items.iter().map(|s| js(s)).collect::<Vec<_>>().join(",")
                ));
            }
        }
    }
    let suppression = if shows_supp { unsafe { al_suppression_button(this, 0) } } else { 0 };
    if suppression != 0 {
        let on = send(suppression, "state", &[]) as i64 == 1;
        fields.push(format!(
            "{{\"id\":\"suppress\",\"type\":\"toggle\",\"label\":{},\"value\":{on}}}",
            js(&text(send(suppression, "title", &[])))
        ));
    }
    let icon = match style {
        2 => "warning", // NSAlertStyleCritical
        1 => "info",    // NSAlertStyleInformational
        _ => "question",
    };
    let title = if message.is_empty() { super::app::app_name_pub() } else { message.clone() };
    let spec = format!(
        "{{\"title\":{},\"text\":{},\"icon\":{},\"ok\":{},\"cancel\":{},\"quick_pick\":false,\"buttons\":[{}],\"fields\":[{}]}}",
        js(&title),
        js(&info),
        js(icon),
        js(&titles[0]),
        js(&cancel_idx.map(|i| titles[i].clone()).unwrap_or_default()),
        extra.join(","),
        fields.join(",")
    );
    AlertAsk { spec, codes, cancel_code, acc, suppression, title }
}

/// Puts the form's answers back into the alert's controls; returns the button code.
fn apply_alert_answer(ask: &AlertAsk, answer: Option<J>) -> i64 {
    let Some(answer) = answer else {
        eprintln!("obuntu-mac: an alert (\"{}\") could not be shown: no Obuntu shell is running; answered as dismissed", ask.title);
        return ask.cancel_code;
    };
    if answer.get("ok").and_then(J::bool) != Some(true) {
        return ask.cancel_code;
    }
    let values = answer.get("values");
    let val = |id: &str| values.and_then(|v| v.get(id));
    for a in &ask.acc {
        match a {
            Acc::Text(v, id) => {
                if let Some(s) = val(id).and_then(J::str) {
                    send(*v, "setStringValue:", &[ns(s)]);
                }
            }
            Acc::Check(v, id) => {
                if let Some(b) = val(id).and_then(J::bool) {
                    send(*v, "setState:", &[b as u64]);
                }
            }
            Acc::Popup(v, id) => {
                if let Some(s) = val(id).and_then(J::str) {
                    send(*v, "selectItemWithTitle:", &[ns(s)]);
                }
            }
        }
    }
    if ask.suppression != 0 {
        if let Some(b) = val("suppress").and_then(J::bool) {
            send(ask.suppression, "setState:", &[b as u64]);
        }
    }
    let button = answer.get("button").and_then(J::str).unwrap_or("ok");
    ask.codes.iter().find(|(id, _)| id == button).map(|c| c.1).unwrap_or(FIRST_BUTTON)
}

unsafe extern "C" fn al_run_modal(this: u64, _: u64) -> i64 {
    let ask = build_alert(this);
    let spec = ask.spec.clone();
    let answer = run_modal_with(move || ask_form(&spec));
    apply_alert_answer(&ask, answer)
}

fn alert_async(this: u64, done: impl FnOnce(i64) + Send + 'static) {
    retain_obj(this);
    let ask = build_alert(this);
    let spec = ask.spec.clone();
    let ask_ptr = Box::into_raw(Box::new(ask)) as usize;
    run_async(
        move || ask_form(&spec),
        move |answer| {
            let ask = unsafe { Box::from_raw(ask_ptr as *mut AlertAsk) };
            let code = apply_alert_answer(&ask, answer);
            done(code);
            release_obj(this);
        },
    );
}

unsafe extern "C" fn al_begin_sheet(this: u64, _: u64, _win: u64, handler: u64) {
    let h = copy_block(handler);
    alert_async(this, move |code| {
        if h != 0 {
            call_block(h, &[code as u64]);
            release_block(h);
        }
    });
}

unsafe extern "C" fn al_begin_sheet_delegate(this: u64, _: u64, _win: u64, del: u64, sel: u64, ctx: u64) {
    alert_async(this, move |code| {
        if del != 0 && sel != 0 {
            unsafe { objc::msg_send_sel(del, sel, &[this, code as u64, ctx]) };
        }
    });
}

unsafe extern "C" fn al_with_error(cls: u64, _: u64, err: u64) -> u64 {
    let a = send(send(cls, "alloc", &[]), "init", &[]);
    objc::push_autorelease(a);
    let desc = text(send(err, "localizedDescription", &[]));
    let mut info = text(send(err, "localizedRecoverySuggestion", &[]));
    if info.is_empty() {
        info = text(send(err, "localizedFailureReason", &[]));
    }
    with_alert(a, |s| {
        s.message = desc;
        s.info = info;
        s.style = 2;
    });
    for o in array_items(send(err, "localizedRecoveryOptions", &[])) {
        unsafe { al_add_button(a, 0, o) };
    }
    a
}

// ---------------------------------------------------------------- NSSavePanel / NSOpenPanel

#[derive(Default)]
struct Panel {
    open: bool,
    title: String,
    message: String,
    prompt: String,
    name_label: String,
    name: String,
    directory: u64,
    can_choose_files: bool,
    can_choose_dirs: bool,
    multiple: bool,
    can_create_dirs: bool,
    shows_hidden: bool,
    ext_hidden: bool,
    allows_other_types: bool,
    resolves_aliases: bool,
    allowed: Vec<String>,
    accessory: u64,
    delegate: u64,
    urls: Vec<u64>,
}

static PANELS: States<Panel> = States::new();

fn with_panel<R>(this: u64, f: impl FnOnce(&mut Panel) -> R) -> R {
    let p = PANELS.of(this);
    let mut g = p.lock().unwrap_or_else(|e| e.into_inner());
    f(&mut g)
}

fn panel_urls_set(this: u64, urls: Vec<u64>) {
    with_panel(this, |p| {
        for &u in &p.urls {
            release_obj(u);
        }
        p.urls = urls.into_iter().map(retained).collect();
    });
}

unsafe extern "C" fn pn_dealloc(this: u64, sel: u64) {
    if let Some(p) = PANELS.remove(this) {
        let p = p.lock().unwrap_or_else(|e| e.into_inner());
        for &u in &p.urls {
            release_obj(u);
        }
        for o in [p.directory, p.accessory] {
            if o != 0 {
                release_obj(o);
            }
        }
    }
    let imp = unsafe { objc::obuntu_objc_lookup(class("NSPanel"), sel) };
    if imp != 0 {
        let f: extern "C" fn(u64, u64) = unsafe { std::mem::transmute(imp) };
        f(this, sel);
    }
}

unsafe extern "C" fn sp_save_panel(cls: u64, _: u64) -> u64 {
    let p = send(send(cls, "alloc", &[]), "init", &[]);
    with_panel(p, |s| {
        s.can_choose_files = true;
        s.can_create_dirs = true;
        s.resolves_aliases = true;
    });
    objc::push_autorelease(p);
    p
}
unsafe extern "C" fn op_open_panel(cls: u64, _: u64) -> u64 {
    let p = unsafe { sp_save_panel(cls, 0) };
    with_panel(p, |s| {
        s.open = true;
        s.can_create_dirs = false;
    });
    p
}

macro_rules! str_prop {
    ($get:ident, $set:ident, $field:ident) => {
        unsafe extern "C" fn $get(this: u64, _: u64) -> u64 { ns(&with_panel(this, |p| p.$field.clone())) }
        unsafe extern "C" fn $set(this: u64, _: u64, s: u64) { let t = text(s); with_panel(this, |p| p.$field = t) }
    };
}
macro_rules! bool_prop {
    ($get:ident, $set:ident, $field:ident) => {
        unsafe extern "C" fn $get(this: u64, _: u64) -> bool { with_panel(this, |p| p.$field) }
        unsafe extern "C" fn $set(this: u64, _: u64, b: bool) { with_panel(this, |p| p.$field = b) }
    };
}
str_prop!(pn_title, pn_set_title, title);
str_prop!(pn_message, pn_set_message, message);
str_prop!(pn_prompt, pn_set_prompt, prompt);
str_prop!(pn_name_label, pn_set_name_label, name_label);
str_prop!(pn_name, pn_set_name, name);
bool_prop!(pn_choose_files, pn_set_choose_files, can_choose_files);
bool_prop!(pn_choose_dirs, pn_set_choose_dirs, can_choose_dirs);
bool_prop!(pn_multiple, pn_set_multiple, multiple);
bool_prop!(pn_create_dirs, pn_set_create_dirs, can_create_dirs);
bool_prop!(pn_hidden, pn_set_hidden, shows_hidden);
bool_prop!(pn_ext_hidden, pn_set_ext_hidden, ext_hidden);
bool_prop!(pn_other_types, pn_set_other_types, allows_other_types);
bool_prop!(pn_resolves, pn_set_resolves, resolves_aliases);

unsafe extern "C" fn pn_directory(this: u64, _: u64) -> u64 { with_panel(this, |p| p.directory) }
unsafe extern "C" fn pn_set_directory(this: u64, _: u64, u: u64) { with_panel(this, |p| replace_obj(&mut p.directory, u)) }
unsafe extern "C" fn pn_accessory(this: u64, _: u64) -> u64 { with_panel(this, |p| p.accessory) }
unsafe extern "C" fn pn_set_accessory(this: u64, _: u64, v: u64) { with_panel(this, |p| replace_obj(&mut p.accessory, v)) }
unsafe extern "C" fn pn_delegate(this: u64, _: u64) -> u64 { with_panel(this, |p| p.delegate) }
unsafe extern "C" fn pn_set_delegate(this: u64, _: u64, d: u64) { with_panel(this, |p| p.delegate = d) }

/// Extension for an allowed type given as an extension or a type identifier.
fn type_ext(t: &str) -> Option<String> {
    let t = t.trim_start_matches('.');
    if t.is_empty() || t == "*" {
        return None;
    }
    if t.contains('.') {
        return crate::frameworks::services::ext_from_uti(t).map(str::to_string).or_else(|| t.strip_prefix("dyn.ext.").map(str::to_string));
    }
    Some(t.to_string())
}

unsafe extern "C" fn pn_set_allowed_types(this: u64, _: u64, arr: u64) {
    let v: Vec<String> = array_items(arr).into_iter().filter_map(|s| type_ext(&text(s))).collect();
    with_panel(this, |p| p.allowed = v);
}
unsafe extern "C" fn pn_allowed_types(this: u64, _: u64) -> u64 {
    let v = with_panel(this, |p| p.allowed.clone());
    if v.is_empty() {
        return 0;
    }
    let items: Vec<u64> = v.iter().map(|s| ns(s)).collect();
    array_of(&items)
}
unsafe extern "C" fn pn_set_content_types(this: u64, _: u64, arr: u64) {
    let v: Vec<String> = array_items(arr)
        .into_iter()
        .filter_map(|t| {
            let e = text(send(t, "preferredFilenameExtension", &[]));
            if !e.is_empty() { Some(e) } else { type_ext(&text(send(t, "identifier", &[]))) }
        })
        .collect();
    with_panel(this, |p| p.allowed = v);
}
unsafe extern "C" fn pn_content_types(this: u64, _: u64) -> u64 {
    let v = with_panel(this, |p| p.allowed.clone());
    let ut = class("UTType");
    let items: Vec<u64> = v.iter().map(|e| send(ut, "typeWithFilenameExtension:", &[ns(e)])).filter(|&t| t != 0).collect();
    array_of(&items)
}

unsafe extern "C" fn pn_url(this: u64, _: u64) -> u64 { with_panel(this, |p| p.urls.first().copied().unwrap_or(0)) }
unsafe extern "C" fn pn_urls(this: u64, _: u64) -> u64 { array_of(&with_panel(this, |p| p.urls.clone())) }

/// What one chooser request asks for.
#[derive(Clone)]
struct ChooserAsk {
    save: bool,
    title: String,
    accept: String,
    multiple: bool,
    directory: bool,
    name: String,
    folder: String,
    allowed: Vec<String>,
}

fn chooser_ask(this: u64) -> ChooserAsk {
    let dir_url = with_panel(this, |p| p.directory);
    let folder = if dir_url != 0 { text(send(dir_url, "path", &[])) } else { String::new() };
    with_panel(this, |p| ChooserAsk {
        save: !p.open,
        title: [p.title.clone(), p.message.clone()].into_iter().find(|s| !s.is_empty()).unwrap_or_else(|| {
            if p.open { "Open".into() } else { "Save".into() }
        }),
        accept: p.prompt.clone(),
        multiple: p.open && p.multiple,
        directory: p.open && p.can_choose_dirs && !p.can_choose_files,
        name: p.name.clone(),
        folder,
        allowed: p.allowed.clone(),
    })
}

fn path_bytes(p: &str) -> V {
    let mut b: Vec<V> = p.bytes().map(V::U8).collect();
    b.push(V::U8(0));
    V::TypedArray("y".into(), b)
}

fn uri_path(uri: &str) -> Option<String> {
    let rest = uri.strip_prefix("file://")?;
    let rest = rest.strip_prefix("localhost").unwrap_or(rest);
    let bytes = rest.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(v) = u8::from_str_radix(std::str::from_utf8(&bytes[i + 1..i + 3]).ok()?, 16) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8(out).ok()
}

static NEXT_TOKEN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

/// The file chooser portal: chosen paths, or `None` when cancelled or unavailable.
fn choose_files(ask: &ChooserAsk) -> Option<Vec<String>> {
    if let Ok(answer) = std::env::var("OBUNTU_MAC_CHOOSER_ANSWER") {
        // test / policy hook: the paths the chooser would have returned ("" = cancelled)
        return (!answer.is_empty()).then(|| answer.split('\n').map(str::to_string).collect());
    }
    if std::env::var("OBUNTU_MAC_OFFSCREEN").as_deref() == Ok("1") {
        return None;
    }
    let conn = match Conn::open(None) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("obuntu-mac: the file chooser is not available: {e}");
            return None;
        }
    };
    let token = format!("obuntu_mac_{}_{}", std::process::id(), NEXT_TOKEN.fetch_add(1, std::sync::atomic::Ordering::Relaxed));
    let response: Arc<Mutex<Option<(u32, Vec<(String, R)>)>>> = Arc::new(Mutex::new(None));
    let r2 = response.clone();
    let tok2 = token.clone();
    conn.set_handler(Box::new(move |_c: &Conn, m: &Msg| -> bool {
        if m.kind() == dbus::TYPE_SIGNAL && m.interface() == "org.freedesktop.portal.Request" && m.member() == "Response" && m.path().ends_with(&tok2) {
            let args = m.args();
            let code = match args.first() {
                Some(R::U32(c)) => *c,
                _ => 2,
            };
            let res = match args.get(1) {
                Some(R::Dict(d)) => d.clone(),
                _ => Vec::new(),
            };
            *r2.lock().unwrap_or_else(|e| e.into_inner()) = Some((code, res));
            return true;
        }
        false
    }));
    conn.add_match("type='signal',interface='org.freedesktop.portal.Request',member='Response'");
    let mut opts = vec![("handle_token".to_string(), V::Str(token.clone())), ("modal".to_string(), V::Bool(true))];
    if !ask.accept.is_empty() {
        opts.push(("accept_label".into(), V::Str(ask.accept.clone())));
    }
    if !ask.folder.is_empty() {
        opts.push(("current_folder".into(), path_bytes(&ask.folder)));
    }
    if !ask.allowed.is_empty() {
        let globs: Vec<V> = ask
            .allowed
            .iter()
            .map(|e| V::Struct(vec![V::U32(0), V::Str(format!("*.{e}"))]))
            .collect();
        let label = ask.allowed.iter().map(|e| e.to_uppercase()).collect::<Vec<_>>().join(", ");
        let filter = V::Struct(vec![V::Str(label), V::TypedArray("(us)".into(), globs)]);
        opts.push(("filters".into(), V::TypedArray("(sa(us))".into(), vec![filter.clone()])));
        opts.push(("current_filter".into(), filter));
    }
    let method = if ask.save {
        if !ask.name.is_empty() {
            opts.push(("current_name".into(), V::Str(ask.name.clone())));
        }
        "SaveFile"
    } else {
        opts.push(("multiple".into(), V::Bool(ask.multiple)));
        opts.push(("directory".into(), V::Bool(ask.directory)));
        "OpenFile"
    };
    let args = [V::Str(String::new()), V::Str(ask.title.clone()), V::Dict(opts)];
    if let Err(e) = conn.call(
        "org.freedesktop.portal.Desktop",
        "/org/freedesktop/portal/desktop",
        "org.freedesktop.portal.FileChooser",
        method,
        &args,
        10_000,
    ) {
        eprintln!("obuntu-mac: the file chooser could not open: {e}");
        return None;
    }
    loop {
        if let Some((code, res)) = response.lock().unwrap_or_else(|e| e.into_inner()).take() {
            if code != 0 {
                return None;
            }
            let uris = res.iter().find(|(k, _)| k == "uris").map(|(_, v)| v.clone());
            let mut out = Vec::new();
            let mut v = uris?;
            while let R::Variant(inner) = v {
                v = *inner;
            }
            if let R::Array(items) = v {
                for i in items {
                    if let R::Str(u) = i {
                        if let Some(p) = uri_path(&u) {
                            out.push(p);
                        }
                    }
                }
            }
            return (!out.is_empty()).then_some(out);
        }
        if !conn.pump(100) {
            return None;
        }
    }
}

/// Stores the chosen files as the panel's URLs; returns the modal response.
fn apply_choice(this: u64, ask: &ChooserAsk, paths: Option<Vec<String>>) -> i64 {
    let Some(mut paths) = paths else {
        panel_urls_set(this, Vec::new());
        return RESPONSE_CANCEL;
    };
    if ask.save {
        // the chooser lets any name through; add the first allowed extension, as macOS does
        if let (Some(p), Some(ext)) = (paths.first_mut(), ask.allowed.first()) {
            let has_allowed = ask.allowed.iter().any(|e| p.to_lowercase().ends_with(&format!(".{}", e.to_lowercase())));
            if !has_allowed && !with_panel(this, |s| s.allows_other_types) {
                p.push('.');
                p.push_str(ext);
            }
        }
        if let Some(p) = paths.first() {
            let name = p.rsplit('/').next().unwrap_or("").to_string();
            with_panel(this, |s| s.name = name);
        }
    }
    let nsurl = class("NSURL");
    let urls: Vec<u64> = paths
        .iter()
        .map(|p| send(nsurl, "fileURLWithPath:isDirectory:", &[ns(p), std::path::Path::new(p).is_dir() as u64]))
        .filter(|&u| u != 0)
        .collect();
    if let Some(&first) = urls.first() {
        let dir = send(first, "URLByDeletingLastPathComponent", &[]);
        with_panel(this, |s| replace_obj(&mut s.directory, dir));
    }
    panel_urls_set(this, urls);
    RESPONSE_OK
}

unsafe extern "C" fn pn_run_modal(this: u64, _: u64) -> i64 {
    let ask = chooser_ask(this);
    let a2 = ask.clone();
    let paths = run_modal_with(move || choose_files(&a2));
    apply_choice(this, &ask, paths)
}

fn panel_async(this: u64, handler: u64) {
    retain_obj(this);
    let h = copy_block(handler);
    let ask = chooser_ask(this);
    let a2 = ask.clone();
    let ask_ptr = Box::into_raw(Box::new(ask)) as usize;
    run_async(
        move || choose_files(&a2),
        move |paths| {
            let ask = unsafe { Box::from_raw(ask_ptr as *mut ChooserAsk) };
            let code = apply_choice(this, &ask, paths);
            if h != 0 {
                call_block(h, &[code as u64]);
                release_block(h);
            }
            release_obj(this);
        },
    );
}
unsafe extern "C" fn pn_begin_sheet(this: u64, _: u64, _win: u64, handler: u64) { panel_async(this, handler) }
unsafe extern "C" fn pn_begin(this: u64, _: u64, handler: u64) { panel_async(this, handler) }
unsafe extern "C" fn pn_run_modal_for_dir(this: u64, _: u64, dir: u64, file: u64) -> i64 {
    if dir != 0 {
        let u = send(class("NSURL"), "fileURLWithPath:", &[dir]);
        with_panel(this, |p| replace_obj(&mut p.directory, u));
    }
    if file != 0 {
        let t = text(file);
        with_panel(this, |p| p.name = t);
    }
    unsafe { pn_run_modal(this, 0) }
}

// ---------------------------------------------------------------- registration

pub fn register() {
    let _ = root("NSAlert")
        .meta("alertWithError:", al_with_error as *const (), "@@:@")
        .inst("dealloc", al_dealloc as *const (), "v@:")
        .inst("messageText", al_msg as *const (), "@@:")
        .inst("setMessageText:", al_set_msg as *const (), "v@:@")
        .inst("informativeText", al_info as *const (), "@@:")
        .inst("setInformativeText:", al_set_info as *const (), "v@:@")
        .inst("alertStyle", al_style as *const (), "q@:")
        .inst("setAlertStyle:", al_set_style as *const (), "v@:q")
        .inst("icon", al_icon as *const (), "@@:")
        .inst("setIcon:", al_set_icon as *const (), "v@:@")
        .inst("delegate", al_delegate as *const (), "@@:")
        .inst("setDelegate:", al_set_delegate as *const (), "v@:@")
        .inst("showsHelp", al_shows_help as *const (), "B@:")
        .inst("setShowsHelp:", al_set_shows_help as *const (), "v@:B")
        .inst("helpAnchor", al_help_anchor as *const (), "@@:")
        .inst("setHelpAnchor:", al_set_help_anchor as *const (), "v@:@")
        .inst("accessoryView", al_accessory as *const (), "@@:")
        .inst("setAccessoryView:", al_set_accessory as *const (), "v@:@")
        .inst("showsSuppressionButton", al_shows_supp as *const (), "B@:")
        .inst("setShowsSuppressionButton:", al_set_shows_supp as *const (), "v@:B")
        .inst("suppressionButton", al_suppression_button as *const (), "@@:")
        .inst("addButtonWithTitle:", al_add_button as *const (), "@@:@")
        .inst("buttons", al_buttons as *const (), "@@:")
        .inst("window", al_window as *const (), "@@:")
        .inst("layout", al_layout as *const (), "v@:")
        .inst("runModal", al_run_modal as *const (), "q@:")
        .inst("beginSheetModalForWindow:completionHandler:", al_begin_sheet as *const (), "v@:@@?")
        .inst("beginSheetModalForWindow:modalDelegate:didEndSelector:contextInfo:", al_begin_sheet_delegate as *const (), "v@:@@:^v");

    let _ = sub("NSSavePanel", "NSPanel")
        .meta("savePanel", sp_save_panel as *const (), "@@:")
        .inst("dealloc", pn_dealloc as *const (), "v@:")
        .inst("title", pn_title as *const (), "@@:")
        .inst("setTitle:", pn_set_title as *const (), "v@:@")
        .inst("message", pn_message as *const (), "@@:")
        .inst("setMessage:", pn_set_message as *const (), "v@:@")
        .inst("prompt", pn_prompt as *const (), "@@:")
        .inst("setPrompt:", pn_set_prompt as *const (), "v@:@")
        .inst("nameFieldLabel", pn_name_label as *const (), "@@:")
        .inst("setNameFieldLabel:", pn_set_name_label as *const (), "v@:@")
        .inst("nameFieldStringValue", pn_name as *const (), "@@:")
        .inst("setNameFieldStringValue:", pn_set_name as *const (), "v@:@")
        .inst("directoryURL", pn_directory as *const (), "@@:")
        .inst("setDirectoryURL:", pn_set_directory as *const (), "v@:@")
        .inst("canCreateDirectories", pn_create_dirs as *const (), "B@:")
        .inst("setCanCreateDirectories:", pn_set_create_dirs as *const (), "v@:B")
        .inst("showsHiddenFiles", pn_hidden as *const (), "B@:")
        .inst("setShowsHiddenFiles:", pn_set_hidden as *const (), "v@:B")
        .inst("isExtensionHidden", pn_ext_hidden as *const (), "B@:")
        .inst("setExtensionHidden:", pn_set_ext_hidden as *const (), "v@:B")
        .inst("allowsOtherFileTypes", pn_other_types as *const (), "B@:")
        .inst("setAllowsOtherFileTypes:", pn_set_other_types as *const (), "v@:B")
        .inst("allowedFileTypes", pn_allowed_types as *const (), "@@:")
        .inst("setAllowedFileTypes:", pn_set_allowed_types as *const (), "v@:@")
        .inst("allowedContentTypes", pn_content_types as *const (), "@@:")
        .inst("setAllowedContentTypes:", pn_set_content_types as *const (), "v@:@")
        .inst("accessoryView", pn_accessory as *const (), "@@:")
        .inst("setAccessoryView:", pn_set_accessory as *const (), "v@:@")
        .inst("delegate", pn_delegate as *const (), "@@:")
        .inst("setDelegate:", pn_set_delegate as *const (), "v@:@")
        .inst("URL", pn_url as *const (), "@@:")
        .inst("runModal", pn_run_modal as *const (), "q@:")
        .inst("runModalForDirectory:file:", pn_run_modal_for_dir as *const (), "q@:@@")
        .inst("beginSheetModalForWindow:completionHandler:", pn_begin_sheet as *const (), "v@:@@?")
        .inst("beginWithCompletionHandler:", pn_begin as *const (), "v@:@?");

    let _ = sub("NSOpenPanel", "NSSavePanel")
        .meta("openPanel", op_open_panel as *const (), "@@:")
        .inst("canChooseFiles", pn_choose_files as *const (), "B@:")
        .inst("setCanChooseFiles:", pn_set_choose_files as *const (), "v@:B")
        .inst("canChooseDirectories", pn_choose_dirs as *const (), "B@:")
        .inst("setCanChooseDirectories:", pn_set_choose_dirs as *const (), "v@:B")
        .inst("allowsMultipleSelection", pn_multiple as *const (), "B@:")
        .inst("setAllowsMultipleSelection:", pn_set_multiple as *const (), "v@:B")
        .inst("resolvesAliases", pn_resolves as *const (), "B@:")
        .inst("setResolvesAliases:", pn_set_resolves as *const (), "v@:B")
        .inst("URLs", pn_urls as *const (), "@@:");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_strings_are_escaped() {
        assert_eq!(js("a\"b\\c\nd"), "\"a\\\"b\\\\c\\nd\"");
        assert_eq!(js("\u{1}"), "\"\\u0001\"");
    }

    #[test]
    fn file_uris_become_paths() {
        assert_eq!(uri_path("file:///home/u/My%20File.txt").as_deref(), Some("/home/u/My File.txt"));
        assert_eq!(uri_path("file:///a/%E2%9C%93").as_deref(), Some("/a/\u{2713}"));
        assert_eq!(uri_path("https://x/y"), None);
    }

    fn send_(o: u64, sel: &str, args: &[u64]) -> u64 {
        unsafe { objc::msg_send(o, sel, args) }
    }

    #[test]
    fn alert_asks_every_button_and_the_checkbox_and_maps_the_answer() {
        super::super::ensure();
        let a = send_(send_(class("NSAlert"), "alloc", &[]), "init", &[]);
        send_(a, "setMessageText:", &[ns("Leave the call?")]);
        send_(a, "setInformativeText:", &[ns("You are still in a call.")]);
        let leave = send_(a, "addButtonWithTitle:", &[ns("Leave")]);
        send_(a, "addButtonWithTitle:", &[ns("Cancel")]);
        send_(a, "addButtonWithTitle:", &[ns("Later")]);
        assert_eq!(send_(leave, "tag", &[]) as i64, 1000);
        assert_eq!(send_(send_(a, "buttons", &[]), "count", &[]), 3);
        send_(a, "setShowsSuppressionButton:", &[1]);
        let supp = send_(a, "suppressionButton", &[]);
        assert_ne!(supp, 0);
        assert_eq!(send_(a, "suppressionButton", &[]), supp, "one suppression button per alert");

        let ask = build_alert(a);
        let spec = json::parse(&ask.spec).expect("valid spec");
        assert_eq!(spec.get("title").and_then(J::str), Some("Leave the call?"));
        assert_eq!(spec.get("ok").and_then(J::str), Some("Leave"));
        assert_eq!(spec.get("cancel").and_then(J::str), Some("Cancel"));
        let extra = spec.get("buttons").map(|b| b.arr().to_vec()).unwrap_or_default();
        assert_eq!(extra.len(), 1);
        assert_eq!(extra[0].get("label").and_then(J::str), Some("Later"));
        let fields = spec.get("fields").map(|f| f.arr().to_vec()).unwrap_or_default();
        assert!(fields.iter().any(|f| f.get("id").and_then(J::str) == Some("suppress")));

        let later = json::parse(r#"{"ok":true,"button":"b2","values":{"suppress":true}}"#);
        assert_eq!(apply_alert_answer(&ask, later), 1002);
        assert_eq!(send_(supp, "state", &[]) as i64, 1, "the checkbox answer reaches the suppression button");
        assert_eq!(apply_alert_answer(&ask, json::parse(r#"{"ok":true,"button":"ok","values":{}}"#)), 1000);
        assert_eq!(apply_alert_answer(&ask, json::parse(r#"{"ok":false}"#)), 1001, "dismissing answers Cancel");
        assert_eq!(apply_alert_answer(&ask, None), 1001, "no shell to ask in answers Cancel");
    }

    #[test]
    fn alert_without_buttons_gets_ok() {
        super::super::ensure();
        let a = send_(send_(class("NSAlert"), "alloc", &[]), "init", &[]);
        let ask = build_alert(a);
        let spec = json::parse(&ask.spec).unwrap();
        assert_eq!(spec.get("ok").and_then(J::str), Some("OK"));
        assert_eq!(apply_alert_answer(&ask, json::parse(r#"{"ok":false}"#)), 1000);
    }

    #[test]
    fn save_panel_adds_the_allowed_extension_and_stores_the_url() {
        super::super::ensure();
        let p = send_(class("NSSavePanel"), "savePanel", &[]);
        send_(p, "setNameFieldStringValue:", &[ns("Untitled")]);
        send_(p, "setAllowedFileTypes:", &[array_of(&[ns("sketch")])]);
        let ask = chooser_ask(p);
        assert!(ask.save);
        assert_eq!(ask.allowed, vec!["sketch".to_string()]);
        assert_eq!(apply_choice(p, &ask, Some(vec!["/tmp/zyxq/Design".into()])), RESPONSE_OK);
        assert_eq!(text(send_(send_(p, "URL", &[]), "path", &[])), "/tmp/zyxq/Design.sketch");
        assert_eq!(text(send_(p, "nameFieldStringValue", &[])), "Design.sketch");
        assert_eq!(apply_choice(p, &ask, None), RESPONSE_CANCEL);
        assert_eq!(send_(p, "URL", &[]), 0);

        let o = send_(class("NSOpenPanel"), "openPanel", &[]);
        send_(o, "setAllowsMultipleSelection:", &[1]);
        let ask = chooser_ask(o);
        assert!(!ask.save && ask.multiple && !ask.directory);
        apply_choice(o, &ask, Some(vec!["/tmp/a.txt".into(), "/tmp/b.txt".into()]));
        assert_eq!(send_(send_(o, "URLs", &[]), "count", &[]), 2);
    }

    #[test]
    fn allowed_types_map_to_extensions() {
        assert_eq!(type_ext("png").as_deref(), Some("png"));
        assert_eq!(type_ext(".txt").as_deref(), Some("txt"));
        assert_eq!(type_ext("public.plain-text").as_deref(), Some("txt"));
        assert_eq!(type_ext("*"), None);
    }
}
