//! `NSSavePanel` and `NSOpenPanel`, shown by the desktop's own file chooser through its portal
//! (`org.freedesktop.portal.FileChooser`), as every other app's are.
//!
//! The chooser is the desktop's, so an accessory view cannot be put in it.

use obuntu_abi_foundation::collections::nsarray_to_vec;
use obuntu_abi_foundation::props::{self, Kind};
use obuntu_abi_foundation::support::*;
use std::ffi::{c_char, c_void, CStr, CString};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst};
use std::sync::{Arc, Condvar, Mutex, OnceLock};

type Ptr = *mut c_void;

macro_rules! gio {
    ($($name:ident($($arg:ty),*) -> $ret:ty;)*) => {
        #[allow(non_snake_case)]
        struct Gio { $($name: unsafe extern "C" fn($($arg),*) -> $ret,)* }
        fn gio() -> Option<&'static Gio> {
            unsafe extern "C" {
                fn dlopen(name: *const c_char, flags: i32) -> Ptr;
                fn dlsym(h: Ptr, name: *const c_char) -> Ptr;
            }
            static G: OnceLock<Option<Gio>> = OnceLock::new();
            G.get_or_init(|| unsafe {
                let h = dlopen(c"libgio-2.0.so.0".as_ptr(), 2);
                if h.is_null() {
                    return None;
                }
                let find = |name: &str| CString::new(name).ok().map(|n| dlsym(h, n.as_ptr())).filter(|p| !p.is_null());
                Some(Gio { $($name: std::mem::transmute::<Ptr, unsafe extern "C" fn($($arg),*) -> $ret>(find(stringify!($name))?),)* })
            })
            .as_ref()
        }
    };
}
type OnSignal = unsafe extern "C" fn(Ptr, *const c_char, *const c_char, *const c_char, *const c_char, Ptr, Ptr);
gio! {
    g_main_context_new() -> Ptr;
    g_main_context_push_thread_default(Ptr) -> ();
    g_main_context_pop_thread_default(Ptr) -> ();
    g_main_context_iteration(Ptr, i32) -> i32;
    g_main_context_wakeup(Ptr) -> ();
    g_main_context_unref(Ptr) -> ();
    g_dbus_address_get_for_bus_sync(i32, Ptr, *mut Ptr) -> *mut c_char;
    g_dbus_connection_new_for_address_sync(*const c_char, i32, Ptr, Ptr, *mut Ptr) -> Ptr;
    g_free(Ptr) -> ();
    g_dbus_connection_get_unique_name(Ptr) -> *const c_char;
    g_dbus_connection_signal_subscribe(Ptr, *const c_char, *const c_char, *const c_char, *const c_char, *const c_char, i32, OnSignal, Ptr, Ptr) -> u32;
    g_dbus_connection_signal_unsubscribe(Ptr, u32) -> ();
    g_dbus_connection_call_sync(Ptr, *const c_char, *const c_char, *const c_char, *const c_char, Ptr, Ptr, i32, i32, Ptr, *mut Ptr) -> Ptr;
    g_variant_parse(Ptr, *const c_char, *const c_char, *mut *const c_char, *mut Ptr) -> Ptr;
    g_variant_unref(Ptr) -> ();
    g_variant_get_child_value(Ptr, usize) -> Ptr;
    g_variant_n_children(Ptr) -> usize;
    g_variant_get_uint32(Ptr) -> u32;
    g_variant_get_string(Ptr, *mut usize) -> *const c_char;
    g_variant_lookup_value(Ptr, *const c_char, Ptr) -> Ptr;
    g_object_unref(Ptr) -> ();
    g_error_free(Ptr) -> ();
}
/// The message in a `GError`, which is let go.
fn explain(g: &Gio, error: Ptr) -> String {
    if error.is_null() {
        return "no answer".into();
    }
    #[repr(C)]
    struct GError {
        domain: u32,
        code: i32,
        message: *const c_char,
    }
    let t = unsafe { CStr::from_ptr((*(error as *const GError)).message) }.to_string_lossy().into_owned();
    unsafe { (g.g_error_free)(error) };
    t
}

/// Text as `GVariant`'s own notation writes it.
fn quoted(s: &str) -> String {
    let mut out = String::from("'");
    for c in s.chars() {
        match c {
            '\'' | '\\' => out.extend(['\\', c]),
            c if c.is_control() => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out + "'"
}
/// A path as bytes, which `GVariant` ends with a zero by itself.
fn bytes(path: &str) -> String {
    let body: String = path.bytes().map(|b| if b.is_ascii_alphanumeric() || b"/._- ".contains(&b) { (b as char).to_string() } else { format!("\\{b:03o}") }).collect();
    format!("b'{body}'")
}

/// What to ask the desktop for.
#[derive(Default, Clone, PartialEq, Debug)]
pub struct Request {
    pub save: bool,
    pub title: String,
    pub accept: String,
    pub multiple: bool,
    pub directory: bool,
    pub name: String,
    pub folder: String,
    /// Patterns such as `*.png`; none is every file.
    pub patterns: Vec<String>,
    /// Whether files of other kinds may be chosen as well.
    pub others: bool,
}
impl Request {
    fn arguments(&self, token: &str) -> String {
        let mut o = vec![format!("'handle_token': <{}>", quoted(token)), "'modal': <true>".into()];
        if !self.accept.is_empty() {
            o.push(format!("'accept_label': <{}>", quoted(&self.accept)));
        }
        if !self.save {
            o.push(format!("'multiple': <{}>", self.multiple));
            o.push(format!("'directory': <{}>", self.directory));
        } else if !self.name.is_empty() {
            o.push(format!("'current_name': <{}>", quoted(&self.name)));
        }
        if !self.folder.is_empty() {
            o.push(format!("'current_folder': <{}>", bytes(&self.folder)));
        }
        if !self.patterns.is_empty() && !self.directory {
            // Capitals do not matter in a kind's ending, which patterns have to spell out.
            let any_case = |p: &str| p.chars().map(|c| if c.is_ascii_alphabetic() { format!("[{}{}]", c.to_ascii_lowercase(), c.to_ascii_uppercase()) } else { c.to_string() }).collect::<String>();
            let globs: Vec<String> = self.patterns.iter().map(|p| format!("(uint32 0, {})", quoted(&any_case(p)))).collect();
            const SHOWN: usize = 6;
            let more = if self.patterns.len() > SHOWN { ", …" } else { "" };
            let name = format!("{}{more}", self.patterns[..self.patterns.len().min(SHOWN)].join(", "));
            let kinds = format!("({}, [{}])", quoted(&name), globs.join(", "));
            let all = if self.others { ", ('All files', [(uint32 0, '*')])" } else { "" };
            o.push(format!("'filters': <[{kinds}{all}]>"));
        }
        format!("('', {}, {{{}}})", quoted(&self.title), o.join(", "))
    }
}

/// A question to the desktop that may be taken back.
#[derive(Default)]
struct Asking {
    context: AtomicUsize,
    cancelled: AtomicBool,
}
impl Asking {
    fn cancel(&self) {
        self.cancelled.store(true, SeqCst);
        if let (Some(g), c @ 1..) = (gio(), self.context.load(SeqCst)) {
            unsafe { (g.g_main_context_wakeup)(c as Ptr) };
        }
    }
}
/// The bus tests use: they never reach the real desktop.
#[cfg(test)]
static TEST_BUS: Mutex<Option<CString>> = Mutex::new(None);
/// A connection of our own to the session's bus. The one GLib shares may belong to a library
/// that uses it in another way.
fn connect(g: &Gio) -> Result<Ptr, String> {
    const SESSION: i32 = 2;
    // As a client of a message bus.
    const CLIENT: i32 = 1 << 0 | 1 << 3;
    let mut error: Ptr = std::ptr::null_mut();
    #[cfg(test)]
    let test = Some(TEST_BUS.lock().unwrap().clone().expect("a bus for the test"));
    #[cfg(not(test))]
    let test: Option<CString> = None;
    let address = if let Some(a) = test { a } else { unsafe {
        let a = (g.g_dbus_address_get_for_bus_sync)(SESSION, std::ptr::null_mut(), &mut error);
        if a.is_null() {
            return Err(explain(g, error));
        }
        let own = CStr::from_ptr(a).to_owned();
        (g.g_free)(a as Ptr);
        own
    } };
    let bus = unsafe { (g.g_dbus_connection_new_for_address_sync)(address.as_ptr(), CLIENT, std::ptr::null_mut(), std::ptr::null_mut(), &mut error) };
    if bus.is_null() { Err(explain(g, error)) } else { Ok(bus) }
}
/// Asks the desktop, waiting for the answer: the chosen files' URLs, none when it was
/// cancelled, or what went wrong.
fn ask(request: &Request, asking: &Asking) -> Result<Vec<String>, String> {
    let g = gio().ok_or("GLib's libgio-2.0 is not installed")?;
    static NEXT: AtomicUsize = AtomicUsize::new(1);
    const BUS: &CStr = c"org.freedesktop.portal.Desktop";
    const REQUEST: &CStr = c"org.freedesktop.portal.Request";
    #[derive(Default)]
    struct Answer(Option<(u32, Vec<String>)>);
    unsafe extern "C" fn answered(_: Ptr, _: *const c_char, _: *const c_char, _: *const c_char, _: *const c_char, values: Ptr, to: Ptr) {
        let Some(g) = gio() else { return };
        unsafe {
            let (code, results) = ((g.g_variant_get_child_value)(values, 0), (g.g_variant_get_child_value)(values, 1));
            let mut uris = Vec::new();
            let list = (g.g_variant_lookup_value)(results, c"uris".as_ptr(), std::ptr::null_mut());
            if !list.is_null() {
                for i in 0..(g.g_variant_n_children)(list) {
                    let u = (g.g_variant_get_child_value)(list, i);
                    uris.push(CStr::from_ptr((g.g_variant_get_string)(u, std::ptr::null_mut())).to_string_lossy().into_owned());
                    (g.g_variant_unref)(u);
                }
                (g.g_variant_unref)(list);
            }
            (*(to as *mut Answer)).0 = Some(((g.g_variant_get_uint32)(code), uris));
            (g.g_variant_unref)(code);
            (g.g_variant_unref)(results);
        }
    }
    unsafe {
        let context = (g.g_main_context_new)();
        (g.g_main_context_push_thread_default)(context);
        asking.context.store(context as usize, SeqCst);
        let mut answer = Box::new(Answer::default());
        let result = (|| {
            let mut error: Ptr = std::ptr::null_mut();
            let bus = connect(g)?;
            let token = format!("obuntu{}_{}", std::process::id(), NEXT.fetch_add(1, SeqCst));
            let own = CStr::from_ptr((g.g_dbus_connection_get_unique_name)(bus)).to_string_lossy().trim_start_matches(':').replace('.', "_");
            // Listened for before asking, so that a quick answer is not missed.
            let handle = CString::new(format!("/org/freedesktop/portal/desktop/request/{own}/{token}")).unwrap_or_default();
            let to = &mut *answer as *mut Answer as Ptr;
            let heard = (g.g_dbus_connection_signal_subscribe)(bus, BUS.as_ptr(), REQUEST.as_ptr(), c"Response".as_ptr(), handle.as_ptr(), std::ptr::null(), 0, answered, to, std::ptr::null_mut());
            let arguments = CString::new(request.arguments(&token)).unwrap_or_default();
            let call = |path: *const c_char, interface: *const c_char, method: *const c_char, arguments: Ptr| {
                let mut error: Ptr = std::ptr::null_mut();
                let r = (g.g_dbus_connection_call_sync)(bus, BUS.as_ptr(), path, interface, method, arguments, std::ptr::null_mut(), 0, 30_000, std::ptr::null_mut(), &mut error);
                if r.is_null() { Err(explain(g, error)) } else { Ok((g.g_variant_unref)(r)) }
            };
            let arguments = (g.g_variant_parse)(std::ptr::null_mut(), arguments.as_ptr(), std::ptr::null(), std::ptr::null_mut(), &mut error);
            let mut result = if arguments.is_null() {
                Err(explain(g, error))
            } else {
                let method = if request.save { c"SaveFile" } else { c"OpenFile" };
                let r = call(c"/org/freedesktop/portal/desktop".as_ptr(), c"org.freedesktop.portal.FileChooser".as_ptr(), method.as_ptr(), arguments);
                (g.g_variant_unref)(arguments);
                r
            };
            while result.is_ok() && (*(to as *const Answer)).0.is_none() {
                if asking.cancelled.load(SeqCst) {
                    result = call(handle.as_ptr(), REQUEST.as_ptr(), c"Close".as_ptr(), std::ptr::null_mut());
                    break;
                }
                (g.g_main_context_iteration)(context, 1);
            }
            (g.g_dbus_connection_signal_unsubscribe)(bus, heard);
            (g.g_object_unref)(bus);
            result
        })();
        // What is still on its way refers to the answer.
        while (g.g_main_context_iteration)(context, 0) != 0 {}
        asking.context.store(0, SeqCst);
        (g.g_main_context_pop_thread_default)(context);
        (g.g_main_context_unref)(context);
        result.map(|()| answer.0.take().filter(|a| a.0 == 0).map_or(Vec::new(), |a| a.1))
    }
}

// ---------------------------------------------------------------- The panels

#[derive(Default)]
struct Panel {
    urls: Held,
    asking: Option<Arc<Asking>>,
}
/// Kept beside the window the panel is.
fn panel<R>(o: Id, f: impl FnOnce(&mut Panel) -> R) -> R {
    static ALL: Mutex<Vec<(usize, Panel)>> = Mutex::new(Vec::new());
    let mut all = ALL.lock().unwrap_or_else(|e| e.into_inner());
    let i = all.iter().position(|p| p.0 == o as usize).unwrap_or_else(|| {
        all.push((o as usize, Panel::default()));
        all.len() - 1
    });
    f(&mut all[i].1)
}
fn is_open(o: Id) -> bool {
    is_a(o, "NSOpenPanel")
}
fn text_of(o: Id, message: &str) -> String {
    string(send(o, message, &[])).unwrap_or_default()
}
/// The endings a panel allows: of types it was given, or endings and names of types.
fn endings(o: Id) -> Vec<String> {
    use obuntu_abi_foundation::uttypes;
    let types = nsarray_to_vec(send(o, "allowedContentTypes", &[])).unwrap_or_default().into_iter().filter_map(uttypes::id_of);
    let old = nsarray_to_vec(send(o, "allowedFileTypes", &[])).unwrap_or_default().into_iter().filter_map(string);
    let (mut all, mut any) = (Vec::new(), false);
    for (t, named) in types.map(|t| (t, true)).chain(old.map(|t| (t.clone(), t.contains('.')))) {
        // A type's name has dots; an ending has none.
        match if named { uttypes::endings(&t) } else { Some(vec![t]) } {
            Some(e) => all.extend(e),
            None => any = true,
        }
    }
    if any {
        return Vec::new();
    }
    let mut seen = std::collections::HashSet::new();
    all.retain(|e: &String| seen.insert(e.clone()));
    all
}
fn request(o: Id) -> Request {
    let open = is_open(o);
    let (files, folders) = (asks(o, "canChooseFiles", &[]), asks(o, "canChooseDirectories", &[]));
    let folder = send(o, "directoryURL", &[]);
    let title = [text_of(o, "message"), text_of(o, "title")].into_iter().find(|t| !t.is_empty());
    let endings = endings(o);
    let mut name = text_of(o, "nameFieldStringValue");
    if !open && name.is_empty() {
        name = "Untitled".into();
    }
    if let (false, Some(first)) = (open, endings.first()) {
        let has = endings.iter().any(|e| name.to_lowercase().ends_with(&format!(".{}", e.to_lowercase())));
        if !has {
            name = format!("{name}.{first}");
        }
    }
    Request {
        save: !open,
        title: title.unwrap_or(if open { "Open".into() } else { "Save".into() }),
        accept: text_of(o, "prompt"),
        multiple: open && asks(o, "allowsMultipleSelection", &[]),
        // The chooser picks files or folders, not either: files come first.
        directory: open && folders && !files,
        name,
        folder: if folder.is_null() { String::new() } else { text_of(folder, "path") },
        patterns: endings.iter().map(|e| format!("*.{e}")).collect(),
        others: open || asks(o, "allowsOtherFileTypes", &[]),
    }
}

/// `NSModalResponse`.
const OK: isize = 1;
const CANCEL: isize = 0;

#[derive(Default)]
struct Wait {
    answer: Mutex<Option<Result<Vec<String>, String>>>,
    came: Condvar,
}
fn start(o: Id) -> Arc<Wait> {
    let (request, wait, asking) = (request(o), Arc::new(Wait::default()), Arc::new(Asking::default()));
    panel(o, |p| p.asking = Some(asking.clone()));
    let own = wait.clone();
    let work = move || {
        let r = ask(&request, &asking);
        *own.answer.lock().unwrap_or_else(|e| e.into_inner()) = Some(r);
        own.came.notify_all();
        // The main run loop may be asleep.
        obuntu_abi_darwin::runloop::cf_runloop_wake_up(obuntu_abi_darwin::runloop::cf_runloop_get_main());
    };
    if obuntu_abi_darwin::gs_tls::spawn_named("file chooser", work).is_err() {
        *wait.answer.lock().unwrap_or_else(|e| e.into_inner()) = Some(Err("no thread to ask on".into()));
    }
    wait
}
/// Takes in the answer; whether the panel is done, or to be shown again.
fn settle(o: Id, answer: Result<Vec<String>, String>) -> Option<isize> {
    panel(o, |p| p.asking = None);
    let uris = answer.unwrap_or_else(|e| {
        eprintln!("[obuntu-mac-aot] The desktop's file chooser could not be shown: {e}");
        Vec::new()
    });
    let urls: Vec<Id> = uris.iter().map(|u| send(class("NSURL"), "URLWithString:", &[text(u) as usize])).filter(|u| !u.is_null()).collect();
    if urls.is_empty() {
        return Some(CANCEL);
    }
    let delegate = send(o, "delegate", &[]);
    if responds(delegate, "panel:validateURL:error:") {
        let mut error = NIL;
        for &u in &urls {
            if !asks(delegate, "panel:validateURL:error:", &[o as usize, u as usize, &mut error as *mut Id as usize]) {
                if !error.is_null() {
                    send(send(class("NSAlert"), "alertWithError:", &[error as usize]), "runModal", &[]);
                }
                return None;
            }
        }
    }
    if !is_open(o) {
        send(o, "setNameFieldStringValue:", &[send(urls[0], "lastPathComponent", &[]) as usize]);
        send(o, "setDirectoryURL:", &[send(urls[0], "URLByDeletingLastPathComponent", &[]) as usize]);
    }
    let kept = Held::new(array(urls.into_iter().map(|u| objc_retain(u)).collect()));
    let _old = panel(o, |p| std::mem::replace(&mut p.urls, kept));
    Some(OK)
}
extern "C-unwind" fn p_run(this: Id, _: Sel) -> isize {
    loop {
        let wait = start(this);
        let answer = loop {
            if let Some(a) = wait.answer.lock().unwrap_or_else(|e| e.into_inner()).take() {
                break a;
            }
            crate::appkit_ext::turn_app(0.05, crate::appkit_ext::MODAL_MODE);
        };
        if let Some(code) = settle(this, answer) {
            return code;
        }
    }
}
extern "C-unwind" fn p_begin(this: Id, _: Sel, done: Id) {
    let (kept, block, wait) = (Held::new(this), keep_block(done), start(this));
    let work = move || {
        let mut answer = wait.answer.lock().unwrap_or_else(|e| e.into_inner());
        while answer.is_none() {
            answer = wait.came.wait(answer).unwrap_or_else(|e| e.into_inner());
        }
        let answer = answer.take().unwrap_or(Ok(Vec::new()));
        obuntu_abi_darwin::sync::on_main_queue(move || match settle(kept.get(), answer) {
            Some(code) => {
                call(block.get(), &[code as u64]);
            }
            None => p_begin(kept.get(), std::ptr::null(), block.get()),
        });
    };
    let _ = obuntu_abi_darwin::gs_tls::spawn_named("file chooser", work);
}
extern "C-unwind" fn p_sheet(this: Id, s: Sel, _parent: Id, done: Id) {
    p_begin(this, s, done);
}
extern "C" fn p_cancel(this: Id, _: Sel, _sender: Id) {
    if let Some(a) = panel(this, |p| p.asking.clone()) {
        a.cancel();
    }
}
extern "C" fn p_urls(this: Id, _: Sel) -> Id {
    let u = panel(this, |p| p.urls.clone()).get();
    if u.is_null() { array(Vec::new()) } else { u }
}
extern "C" fn p_url(this: Id, s: Sel) -> Id {
    send(p_urls(this, s), "firstObject", &[])
}
extern "C" fn p_new(class: Id, _: Sel) -> Id {
    let p = crate::window::create_window_for_class(class as *const _, "", obuntu_bridge_cg::CGRect::new(0.0, 0.0, 600.0, 400.0), 1);
    // The place may have been another panel's.
    let _old = panel(p, std::mem::take);
    objc_autorelease(p)
}
extern "C" fn p_nothing(_: Id, _: Sel) {}

pub fn register() {
    let save = class("NSSavePanel");
    let open = class("NSOpenPanel");
    class_methods(save, &[("savePanel", p_new as P)]);
    class_methods(open, &[("openPanel", p_new as P)]);
    let c = save as *mut _;
    for key in ["message", "prompt", "nameFieldLabel", "nameFieldStringValue"] {
        props::property(c, key, Kind::Copy, None, 0);
    }
    for key in ["directoryURL", "accessoryView", "allowedContentTypes", "allowedFileTypes", "currentContentType", "tagNames"] {
        props::property(c, key, Kind::Strong, None, 0);
    }
    for key in ["canCreateDirectories", "canSelectHiddenExtension", "treatsFilePackagesAsDirectories", "showsHiddenFiles", "allowsOtherFileTypes", "showsTagField", "showsContentTypes"] {
        props::property(c, key, Kind::Int, None, (key == "canCreateDirectories") as u64);
    }
    props::bool_is_properties(c, &[("extensionHidden", false), ("expanded", true)]);
    methods(save, &[
        ("URL", p_url as P),
        ("runModal", p_run as P),
        ("beginWithCompletionHandler:", p_begin as P),
        ("beginSheetModalForWindow:completionHandler:", p_sheet as P),
        ("cancel:", p_cancel as P),
        ("validateVisibleColumns", p_nothing as P),
    ]);
    let o = open as *mut _;
    for (key, on) in [("canChooseFiles", 1), ("canChooseDirectories", 0), ("allowsMultipleSelection", 0), ("resolvesAliases", 1), ("canDownloadUbiquitousContents", 1), ("canResolveUbiquitousConflicts", 1)] {
        props::property(o, key, Kind::Int, None, on);
    }
    methods(open, &[("URLs", p_urls as P)]);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requests_are_written_as_the_portal_reads_them() {
        let _key = crate::KEY_WINDOW.lock().unwrap_or_else(|e| e.into_inner());
        let r = Request { save: true, title: "Save “it's”".into(), name: "a\\b.png".into(), folder: "/home/é".into(), patterns: vec!["*.png".into()], ..Request::default() };
        assert_eq!(
            r.arguments("t1"),
            "('', 'Save “it\\'s”', {'handle_token': <'t1'>, 'modal': <true>, 'current_name': <'a\\\\b.png'>, 'current_folder': <b'/home/\\303\\251'>, 'filters': <[('*.png', [(uint32 0, '*.[pP][nN][gG]')])]>})"
        );
    }

    /// A desktop that answers with what it was asked, on a bus of its own.
    const DESKTOP: &str = r#"
import dbus, dbus.service, sys
from dbus.mainloop.glib import DBusGMainLoop
from gi.repository import GLib
DBusGMainLoop(set_as_default=True)
bus = dbus.SessionBus()
name = dbus.service.BusName('org.freedesktop.portal.Desktop', bus)
class Request(dbus.service.Object):
    @dbus.service.signal('org.freedesktop.portal.Request', signature='ua{sv}')
    def Response(self, code, results): pass
class Desktop(dbus.service.Object):
    def answer(self, sender, options, uris):
        path = '/org/freedesktop/portal/desktop/request/%s/%s' % (sender[1:].replace('.', '_'), options['handle_token'])
        r = Request(bus, path)
        GLib.timeout_add(50, lambda: r.Response(0 if uris else 1, dbus.Dictionary({'uris': dbus.Array(uris, 's')}, 'sv')))
        return dbus.ObjectPath(path)
    @dbus.service.method('org.freedesktop.portal.FileChooser', in_signature='ssa{sv}', out_signature='o', sender_keyword='sender')
    def OpenFile(self, parent, title, options, sender=None):
        return self.answer(sender, options, ['file:///tmp/a%20b.txt', 'file:///tmp/c.txt'] if options['multiple'] else [])
    @dbus.service.method('org.freedesktop.portal.FileChooser', in_signature='ssa{sv}', out_signature='o', sender_keyword='sender')
    def SaveFile(self, parent, title, options, sender=None):
        folder = bytes(options['current_folder']).rstrip(b'\0').decode()
        return self.answer(sender, options, ['file://%s/%s' % (folder, options['current_name'])])
Desktop(bus, '/org/freedesktop/portal/desktop')
print('ready', flush=True)
GLib.MainLoop().run()
"#;

    #[test]
    fn panels_ask_the_desktop() {
        let _key = crate::KEY_WINDOW.lock().unwrap_or_else(|e| e.into_inner());
        use std::io::BufRead;
        use std::process::{Command, Stdio};
        crate::init_appkit_classes();
        // A bus that can start nothing, in a folder of its own: a second one of the person's
        // portals would unmount the first one's files.
        let own = format!("/tmp/omac-fp-{}", std::process::id());
        let _ = std::fs::remove_dir_all(&own);
        std::os::unix::fs::DirBuilderExt::mode(&mut std::fs::DirBuilder::new(), 0o700).create(&own).unwrap();
        let (place, settings) = (format!("{own}/bus"), format!("{own}/settings"));
        let address = format!("unix:path={place}");
        std::fs::write(&settings, format!(r#"<busconfig><type>session</type><listen>{address}</listen><policy context="default"><allow send_destination="*" eavesdrop="true"/><allow eavesdrop="true"/><allow own="*"/></policy></busconfig>"#)).unwrap();
        let mut bus = Command::new("dbus-daemon").args(["--nofork", "--nopidfile", "--config-file", &settings]).env("XDG_RUNTIME_DIR", &own).env("GTK_USE_PORTAL", "0").spawn().expect("dbus-daemon");
        while !std::path::Path::new(&place).exists() {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let mut desktop = Command::new("python3").args(["-c", DESKTOP]).env("DBUS_SESSION_BUS_ADDRESS", &address).env("XDG_RUNTIME_DIR", &own).env("GTK_USE_PORTAL", "0").stdout(Stdio::piped()).spawn().expect("python3");
        let mut line = String::new();
        std::io::BufReader::new(desktop.stdout.take().unwrap()).read_line(&mut line).unwrap();
        assert_eq!(line.trim(), "ready");
        *TEST_BUS.lock().unwrap() = Some(CString::new(address).unwrap());

        let open = send(class("NSOpenPanel"), "openPanel", &[]);
        assert_eq!(send(open, "runModal", &[]) as isize, CANCEL);
        send(open, "setAllowsMultipleSelection:", &[1]);
        assert_eq!(send(open, "runModal", &[]) as isize, OK);
        let paths: Vec<String> = nsarray_to_vec(send(open, "URLs", &[])).unwrap().into_iter().map(|u| text_of(u, "path")).collect();
        assert_eq!(paths, ["/tmp/a b.txt", "/tmp/c.txt"]);

        let save = send(class("NSSavePanel"), "savePanel", &[]);
        send(save, "setNameFieldStringValue:", &[text("Drawing") as usize]);
        send(save, "setDirectoryURL:", &[send(class("NSURL"), "fileURLWithPath:", &[text("/tmp") as usize]) as usize]);
        send(save, "setAllowedFileTypes:", &[array(vec![objc_retain(text("sketch"))]) as usize]);
        assert_eq!(send(save, "runModal", &[]) as isize, OK);
        assert_eq!(text_of(send(save, "URL", &[]), "path"), "/tmp/Drawing.sketch");
        let _ = (desktop.kill(), desktop.wait(), bus.kill(), bus.wait());
        let _ = std::fs::remove_dir_all(&own);
    }
}
