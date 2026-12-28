//! `NSDocument` and `NSDocumentController`: opening, saving, reverting and closing an app's
//! documents, asking about changes that would be lost, and the files used last.

use crate::constants::resolve_class_by_name;
use obuntu_abi_foundation::file_wrapper::take_place;
use obuntu_abi_foundation::files::problem;
use obuntu_abi_foundation::invocation::call_typed;
use obuntu_abi_foundation::props::{self, property, Kind};
use obuntu_abi_foundation::support::*;
use obuntu_abi_foundation::uttypes;
use obuntu_abi_objc::blocks::{block_release, host_block};
use obuntu_abi_objc::runtime::{class_getMethodImplementation, object_getClass};
use obuntu_abi_objc::selector::intern_sel;
use std::collections::{HashMap, VecDeque};
use std::ffi::CStr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst};
use std::sync::{Arc, Condvar, Mutex};

/// `NSSaveOperationType`.
const SAVE: usize = 0;
const SAVE_AS: usize = 1;
const SAVE_TO: usize = 2;
const AUTOSAVE_ELSEWHERE: usize = 3;
const AUTOSAVE: usize = 4;
const AUTOSAVE_AS: usize = 5;
/// `NSDocumentChangeType`.
const DONE: usize = 0;
const UNDONE: usize = 1;
const CLEARED: usize = 2;
const READ_OTHER: usize = 3;
const AUTOSAVED: usize = 4;
const REDONE: usize = 5;
const DISCARDABLE: usize = 256;

const COCOA: &str = "NSCocoaErrorDomain";
const CANCELLED: isize = 3072;

/// Sends a message with more arguments than `send` takes, all whole numbers or objects.
fn send_all(o: Id, m: &str, args: &[usize]) {
    let sel = intern_sel(m);
    let types = [b"v@:".to_vec(), vec![b'@'; args.len()]].concat();
    let given: Vec<Vec<u8>> = args.iter().map(|a| (*a as u64).to_le_bytes().to_vec()).collect();
    if !o.is_null() {
        call_typed(o, sel, class_getMethodImplementation(object_getClass(o), sel), &types, &given);
    }
}
fn give(out: *mut Id, error: Id) {
    if !out.is_null() {
        // SAFETY: the caller's place for an error.
        unsafe { *out = error };
    }
}
fn error_of(code: isize, words: &str) -> Id {
    objc_autorelease(obuntu_abi_foundation::extras::nserror_new(COCOA, code, words))
}
fn path_of(url: Id) -> Option<PathBuf> {
    if url.is_null() || !asks(url, "isFileURL", &[]) { None } else { string(send(url, "path", &[])).map(PathBuf::from) }
}
fn url_at(p: &Path) -> Id {
    send(class("NSURL"), "fileURLWithPath:", &[text(&p.to_string_lossy()) as usize])
}
fn app() -> Id {
    crate::app::shared_application()
}
fn defaults() -> Id {
    send(class("NSUserDefaults"), "standardUserDefaults", &[])
}

// ---------------------------------------------------------------- What an app says it opens

struct DocType {
    name: String,
    class: String,
    edits: bool,
    types: Vec<String>,
    endings: Vec<String>,
}
impl DocType {
    /// What a document of this is said to be: the names of its types, or else its own.
    fn names(&self) -> Vec<String> {
        if self.types.is_empty() { vec![self.name.clone()] } else { self.types.clone() }
    }
    fn takes(&self, kind: &str) -> bool {
        self.name == kind || self.types.iter().any(|t| uttypes::conforms(kind, t))
    }
}
fn doc_types() -> Vec<DocType> {
    let info = send(class("NSBundle"), "mainBundle", &[]);
    let all = send(info, "objectForInfoDictionaryKey:", &[text("CFBundleDocumentTypes") as usize]);
    list(all).into_iter().map(|d| {
        let get = |k: &str| send(d, "objectForKey:", &[text(k) as usize]);
        let words = |k: &str| string(get(k)).unwrap_or_default();
        let many = |k: &str| list(get(k)).into_iter().filter_map(string).collect::<Vec<_>>();
        DocType { name: words("CFBundleTypeName"), class: words("NSDocumentClass"), edits: matches!(words("CFBundleTypeRole").as_str(), "" | "Editor"), types: many("LSItemContentTypes"), endings: many("CFBundleTypeExtensions") }
    }).filter(|t| !t.class.is_empty()).collect()
}
/// Whether the app makes documents of its own.
pub(crate) fn makes_documents() -> bool {
    doc_types().iter().any(|t| t.edits)
}
/// The endings files of a type may have; `None` when any may be.
fn endings_of(kind: &str) -> Option<Vec<String>> {
    if let Some(t) = doc_types().into_iter().find(|t| t.name == kind) {
        return Some(t.endings);
    }
    uttypes::endings(kind)
}
fn once(all: Vec<String>) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    all.into_iter().filter(|a| seen.insert(a.clone())).collect()
}
fn texts(all: Vec<String>) -> Id {
    array(all.iter().map(|t| text(t)).collect())
}

// ---------------------------------------------------------------- Answers that come later

type Then = Box<dyn FnOnce(bool) + Send>;
static WAITING: Mutex<Option<HashMap<usize, Then>>> = Mutex::new(None);
const ANSWER: &str = "ObuntuDocumentAnswer";
const ANSWERED: &str = "document:did:contextInfo:";
extern "C-unwind" fn answered(_: Id, _: Sel, _about: Id, yes: bool, key: usize) {
    let then = WAITING.lock().unwrap_or_else(|e| e.into_inner()).as_mut().and_then(|w| w.remove(&key));
    if let Some(then) = then {
        then(yes);
    }
}
/// The delegate, selector and context to give where a method answers through those.
fn asking(then: impl FnOnce(bool) + Send + 'static) -> [usize; 3] {
    static NEXT: AtomicUsize = AtomicUsize::new(1);
    static ONE: AtomicUsize = AtomicUsize::new(0);
    if ONE.load(SeqCst) == 0 {
        ONE.store(send(class(ANSWER), "new", &[]) as usize, SeqCst);
    }
    let key = NEXT.fetch_add(1, SeqCst);
    WAITING.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_default().insert(key, Box::new(then));
    [ONE.load(SeqCst), intern_sel(ANSWERED) as usize, key]
}
/// Someone's delegate, selector and context, to be told what became of it.
struct Asker {
    delegate: Held,
    sel: usize,
    context: usize,
}
impl Asker {
    fn new(delegate: Id, sel: Sel, context: usize) -> Asker {
        Asker { delegate: Held::new(delegate), sel: sel as usize, context }
    }
    fn tell(self, about: Id, yes: bool) {
        if self.sel != 0 && !self.delegate.get().is_null() {
            obuntu_abi_objc::runtime::objc_msgSend(self.delegate.get(), self.sel as Sel, about as usize, yes as usize, self.context, 0);
        }
    }
}
/// Asks in a sheet on a window, or in a window of its own, and says which button was used.
fn ask(window: Id, message: &str, details: &str, buttons: &[&str], then: impl FnOnce(usize) + Send + 'static) {
    const FIRST: isize = 1000;
    let a = objc_autorelease(send(send(class("NSAlert"), "alloc", &[]), "init", &[]));
    send(a, "setMessageText:", &[text(message) as usize]);
    send(a, "setInformativeText:", &[text(details) as usize]);
    for b in buttons {
        send(a, "addButtonWithTitle:", &[text(b) as usize]);
    }
    if window.is_null() || !asks(window, "isVisible", &[]) {
        let code = send(a, "runModal", &[]) as isize;
        return then((code - FIRST) as usize);
    }
    let then = Mutex::new(Some(then));
    let block = host_block(1, move |a| {
        if let Some(then) = then.lock().unwrap_or_else(|e| e.into_inner()).take() {
            then((a[0] as isize - FIRST) as usize);
        }
    });
    send(a, "beginSheetModalForWindow:completionHandler:", &[window as usize, block as usize]);
    block_release(block);
}
/// A block that runs once, with one argument.
fn once_block(f: impl FnOnce(u64) + Send + 'static) -> Held {
    let f = Mutex::new(Some(f));
    Held::owned(host_block(1, move |a| {
        let f = f.lock().unwrap_or_else(|e| e.into_inner()).take();
        if let Some(f) = f {
            f(a[0]);
        }
    }))
}

// ---------------------------------------------------------------- A document

/// Hears of a notification for as long as it is there.
#[derive(Default)]
struct Ear(Held);
impl Drop for Ear {
    fn drop(&mut self) {
        send(send(class("NSNotificationCenter"), "defaultCenter", &[]), "removeObserver:", &[self.0.get() as usize]);
    }
}
/// Work that is done one piece after another.
#[derive(Default)]
struct Line {
    busy: bool,
    waiting: VecDeque<Held>,
}
#[derive(Default)]
struct Doc {
    url: Held,
    kind: Held,
    name: Held,
    date: Held,
    autosaved_url: Held,
    controllers: Vec<Held>,
    undo: Held,
    no_undo: bool,
    ears: Vec<Ear>,
    /// How many steps of the undo manager were counted.
    steps: usize,
    /// How far the document has come, undoing going back; and where it was when it was saved.
    at: i64,
    saved: i64,
    autosaved: i64,
    /// What was saved can no longer be reached by undoing.
    lost: bool,
    untitled: usize,
    draft: bool,
    closing: bool,
    autosave_waits: bool,
    print_info: Held,
    saving: Option<Arc<Saving>>,
    lines: [Line; 2],
    /// Of the last save panel.
    panel_kind: Held,
}
fn doc<R>(o: Id, f: impl FnOnce(&mut Doc) -> R) -> R {
    with::<Doc, _>(o, f)
}
fn class_of(o: Id) -> Id {
    send(o, "class", &[])
}
fn url_of(d: Id) -> Id {
    send(d, "fileURL", &[])
}
fn kind_of(d: Id) -> String {
    string(send(d, "fileType", &[])).unwrap_or_default()
}
fn name_of(d: Id) -> String {
    string(send(d, "displayName", &[])).unwrap_or_default()
}
fn edited(d: Id) -> bool {
    asks(d, "isDocumentEdited", &[])
}
fn window_for(d: Id) -> Id {
    send(d, "windowForSheet", &[])
}

extern "C-unwind" fn d_init(this: Id, _: Sel) -> Id {
    this
}
extern "C-unwind" fn d_init_type(this: Id, _: Sel, kind: Id, _error: *mut Id) -> Id {
    let d = send(this, "init", &[]);
    if !d.is_null() {
        send(d, "setFileType:", &[kind as usize]);
    }
    d
}
extern "C-unwind" fn d_init_contents(this: Id, _: Sel, url: Id, kind: Id, error: *mut Id) -> Id {
    let d = send(this, "init", &[]);
    if d.is_null() {
        return d;
    }
    send(d, "setFileURL:", &[url as usize]);
    send(d, "setFileType:", &[kind as usize]);
    if !asks(d, "readFromURL:ofType:error:", &[url as usize, kind as usize, error as usize]) {
        obuntu_abi_objc::runtime::objc_release(d);
        return NIL;
    }
    send(d, "setFileModificationDate:", &[date_at(url) as usize]);
    send(d, "updateChangeCount:", &[CLEARED]);
    d
}
/// A document whose contents are somewhere else than its file, as after a crash.
extern "C-unwind" fn d_init_other(this: Id, _: Sel, url: Id, contents: Id, kind: Id, error: *mut Id) -> Id {
    let same = !url.is_null() && asks(url, "isEqual:", &[contents as usize]);
    let d = send(this, "initWithContentsOfURL:ofType:error:", &[contents as usize, kind as usize, error as usize]);
    if !d.is_null() && !same {
        send(d, "setFileURL:", &[url as usize]);
        send(d, "setAutosavedContentsFileURL:", &[contents as usize]);
        send(d, "setFileModificationDate:", &[if url.is_null() { NIL } else { date_at(url) } as usize]);
        send(d, "updateChangeCount:", &[READ_OTHER]);
    }
    d
}
fn date_at(url: Id) -> Id {
    let Some(p) = path_of(url) else { return NIL };
    let facts = send(send(class("NSFileManager"), "defaultManager", &[]), "attributesOfItemAtPath:error:", &[text(&p.to_string_lossy()) as usize, 0]);
    send(facts, "objectForKey:", &[text("NSFileModificationDate") as usize])
}

macro_rules! kept {
    ($($get:ident $set:ident $field:ident;)*) => { $(
        extern "C-unwind" fn $get(this: Id, _: Sel) -> Id {
            doc(this, |d| d.$field.clone()).get()
        }
        extern "C-unwind" fn $set(this: Id, _: Sel, v: Id) {
            let v = Held::new(v);
            let _old = doc(this, |d| std::mem::replace(&mut d.$field, v));
        }
    )* };
}
kept! {
    d_url d_keep_url url;
    d_kind d_set_kind kind;
    d_name_set d_keep_name name;
    d_date d_set_date date;
    d_autosaved_url d_set_autosaved_url autosaved_url;
    d_print d_set_print print_info;
}
extern "C-unwind" fn d_set_url(this: Id, s: Sel, url: Id) {
    d_keep_url(this, s, url);
    retitle(this);
}
extern "C-unwind" fn d_set_name(this: Id, s: Sel, name: Id) {
    d_keep_name(this, s, name);
    retitle(this);
}
extern "C-unwind" fn d_name(this: Id, s: Sel) -> Id {
    let own = d_name_set(this, s);
    if !own.is_null() {
        return own;
    }
    let url = url_of(this);
    if !url.is_null() {
        return send(url, "lastPathComponent", &[]);
    }
    let mut n = doc(this, |d| d.untitled);
    if n == 0 {
        let taken: Vec<usize> = documents().into_iter().filter(|&d| d != this && url_of(d).is_null()).map(|d| doc(d, |d| d.untitled)).collect();
        n = (1..).find(|n| !taken.contains(n)).unwrap_or(1);
        doc(this, |d| d.untitled = n);
    }
    let plain = send(class_of(this), "defaultDraftName", &[]);
    if n == 1 { plain } else { text(&format!("{} {n}", string(plain).unwrap_or_default())) }
}
extern "C-unwind" fn c_draft_name(_: Id, _: Sel) -> Id {
    text("Untitled")
}
extern "C-unwind" fn d_draft(this: Id, _: Sel) -> bool {
    doc(this, |d| d.draft)
}
extern "C-unwind" fn d_set_draft(this: Id, _: Sel, on: bool) {
    doc(this, |d| d.draft = on);
}

// ---------------------------------------------------------------- Its windows

/// The document of a window, by its controller.
pub(crate) fn of_window(w: Id) -> Id {
    let wc = send(w, "windowController", &[]);
    if wc.is_null() { NIL } else { send(wc, "document", &[]) }
}
fn controllers(d: Id) -> Vec<Held> {
    doc(d, |d| d.controllers.clone())
}
extern "C-unwind" fn d_controllers(this: Id, _: Sel) -> Id {
    array(controllers(this).iter().map(|c| c.get()).collect())
}
extern "C-unwind" fn d_add_controller(this: Id, _: Sel, wc: Id) {
    if wc.is_null() || controllers(this).iter().any(|c| c.get() == wc) {
        return;
    }
    let held = Held::new(wc);
    let before = send(wc, "document", &[]);
    if !before.is_null() && before != this {
        send(before, "removeWindowController:", &[wc as usize]);
    }
    doc(this, |d| d.controllers.push(held));
    send(wc, "setDocument:", &[this as usize]);
    title(wc);
}
extern "C-unwind" fn d_remove_controller(this: Id, _: Sel, wc: Id) {
    let old = doc(this, |d| d.controllers.iter().position(|c| c.get() == wc).map(|i| d.controllers.remove(i)));
    if old.is_some() {
        send(wc, "setDocument:", &[0]);
    }
}
/// Without one of its own, a document's window is in the nib it names.
extern "C-unwind" fn d_make_controllers(this: Id, _: Sel) {
    let nib = send(this, "windowNibName", &[]);
    if nib.is_null() {
        return;
    }
    let wc = objc_autorelease(send(send(class("NSWindowController"), "alloc", &[]), "initWithWindowNibName:owner:", &[nib as usize, this as usize]));
    send(this, "addWindowController:", &[wc as usize]);
}
extern "C-unwind" fn d_show(this: Id, _: Sel) {
    for c in controllers(this) {
        send(c.get(), "showWindow:", &[this as usize]);
    }
}
/// Where to ask about it: its window in front.
extern "C-unwind" fn d_window_for_sheet(this: Id, _: Sel) -> Id {
    let all: Vec<Id> = controllers(this).iter().filter(|c| asks(c.get(), "isWindowLoaded", &[])).map(|c| send(c.get(), "window", &[])).filter(|w| !w.is_null()).collect();
    all.iter().copied().find(|w| asks(*w, "isKeyWindow", &[]) || asks(*w, "isMainWindow", &[])).or(all.first().copied()).unwrap_or(NIL)
}
/// Has a window say which document it shows, and whether that has changed.
fn title(wc: Id) {
    send(wc, "synchronizeWindowTitleWithDocumentName", &[]);
    let d = send(wc, "document", &[]);
    if !d.is_null() {
        send(wc, "setDocumentEdited:", &[edited(d) as usize]);
    }
}
fn retitle(d: Id) {
    controllers(d).iter().for_each(|c| title(c.get()));
}
extern "C-unwind" fn wc_title(this: Id, _: Sel) {
    let d = send(this, "document", &[]);
    if d.is_null() || !is_a(d, "NSDocument") || !asks(this, "isWindowLoaded", &[]) {
        return;
    }
    let w = send(this, "window", &[]);
    send(w, "setTitle:", &[send(this, "windowTitleForDocumentDisplayName:", &[send(d, "displayName", &[]) as usize]) as usize]);
    send(w, "setRepresentedURL:", &[url_of(d) as usize]);
}
extern "C-unwind" fn wc_title_for(_: Id, _: Sel, name: Id) -> Id {
    name
}
extern "C-unwind" fn wc_edited(this: Id, _: Sel, on: bool) {
    if asks(this, "isWindowLoaded", &[]) {
        send(send(this, "window", &[]), "setDocumentEdited:", &[on as usize]);
    }
}
/// A controller is about to load its window, or has.
pub(crate) fn window_loads(wc: Id, loaded: bool) {
    let d = send(wc, "document", &[]);
    if d.is_null() || !is_a(d, "NSDocument") {
        return;
    }
    // Only a window whose nib is the document's own is told of.
    if send(wc, "owner", &[]) == d {
        send(d, if loaded { "windowControllerDidLoadNib:" } else { "windowControllerWillLoadNib:" }, &[wc as usize]);
    }
    if loaded {
        title(wc);
    }
}
extern "C-unwind" fn for_subclasses(_: Id, _: Sel, _: Id) {}

// ---------------------------------------------------------------- What has changed

extern "C-unwind" fn d_edited(this: Id, _: Sel) -> bool {
    doc(this, |d| d.lost || d.at != d.saved)
}
extern "C-unwind" fn d_unautosaved(this: Id, _: Sel) -> bool {
    doc(this, |d| (d.lost || d.at != d.saved) && d.at != d.autosaved)
}
extern "C-unwind" fn d_change(this: Id, _: Sel, what: usize) {
    let change = what & !DISCARDABLE;
    tell_change(this, |d| match change {
        DONE | REDONE => {
            // What was undone past the last save and then changed cannot be reached again.
            d.lost |= change == DONE && d.at < d.saved;
            d.at += 1;
        }
        UNDONE => d.at -= 1,
        CLEARED => (d.saved, d.autosaved, d.lost) = (d.at, d.at, false),
        READ_OTHER => (d.lost, d.autosaved) = (true, d.at),
        AUTOSAVED => d.autosaved = d.at,
        _ => (),
    });
}
fn tell_change(this: Id, f: impl FnOnce(&mut Doc)) {
    let before = edited(this);
    doc(this, f);
    let now = edited(this);
    if before != now {
        controllers(this).iter().for_each(|c| {
            send(c.get(), "setDocumentEdited:", &[now as usize]);
        });
    }
    if asks(this, "hasUnautosavedChanges", &[]) {
        send(this, "scheduleAutosaving", &[]);
    }
}
extern "C-unwind" fn d_token(this: Id, _: Sel, _operation: usize) -> Id {
    send(class("NSNumber"), "numberWithLongLong:", &[doc(this, |d| d.at) as usize])
}
extern "C-unwind" fn d_change_token(this: Id, _: Sel, token: Id, operation: usize) {
    let then = send(token, "longLongValue", &[]) as i64;
    tell_change(this, |d| match operation {
        SAVE | SAVE_AS | AUTOSAVE | AUTOSAVE_AS => (d.saved, d.autosaved, d.lost) = (then, then, false),
        AUTOSAVE_ELSEWHERE => d.autosaved = then,
        _ => (),
    });
}
extern "C-unwind" fn d_undo(this: Id, _: Sel) -> Id {
    let (own, none) = doc(this, |d| (d.undo.clone(), d.no_undo));
    if none || !own.get().is_null() {
        return own.get();
    }
    let u = objc_autorelease(send(class("NSUndoManager"), "new", &[]));
    send(this, "setUndoManager:", &[u as usize]);
    u
}
extern "C-unwind" fn d_set_undo(this: Id, _: Sel, u: Id) {
    let mut ears = Vec::new();
    if !u.is_null() {
        let center = send(class("NSNotificationCenter"), "defaultCenter", &[]);
        for (name, what) in [("DidCloseUndoGroup", DONE), ("DidUndoChange", UNDONE), ("DidRedoChange", REDONE)] {
            let of = Weak::new(this);
            let block = host_block(1, move |a| {
                let (d, note) = (of.get(), a[0] as Id);
                if d.is_null() {
                    return;
                }
                let u = send(note, "object", &[]);
                if what == DONE {
                    let steps = obuntu_abi_foundation::undo::steps_made(u);
                    if doc(d, |d| std::mem::replace(&mut d.steps, steps)) == steps {
                        return;
                    }
                }
                send(d, "updateChangeCount:", &[what]);
            });
            let token = send(center, "addObserverForName:object:queue:usingBlock:", &[text(&format!("NSUndoManager{name}Notification")) as usize, u as usize, 0, block as usize]);
            block_release(block);
            ears.push(Ear(Held::new(token)));
        }
    }
    let (held, steps) = (Held::new(u), if u.is_null() { 0 } else { obuntu_abi_foundation::undo::steps_made(u) });
    let _old = doc(this, |d| {
        d.steps = steps;
        d.no_undo = held.get().is_null();
        (std::mem::replace(&mut d.undo, held), std::mem::replace(&mut d.ears, ears))
    });
}
extern "C-unwind" fn d_has_undo(this: Id, _: Sel) -> bool {
    doc(this, |d| !d.no_undo)
}
extern "C-unwind" fn d_set_has_undo(this: Id, _: Sel, on: bool) {
    if on {
        doc(this, |d| d.no_undo = false);
    } else {
        send(this, "setUndoManager:", &[0]);
    }
}

// ---------------------------------------------------------------- Reading

const NOT_DONE: &str = "This app does not say how to do that with this kind of document.";
extern "C-unwind" fn d_read_url(this: Id, _: Sel, url: Id, kind: Id, error: *mut Id) -> bool {
    let w = objc_autorelease(send(send(class("NSFileWrapper"), "alloc", &[]), "initWithURL:options:error:", &[url as usize, 0, error as usize]));
    !w.is_null() && asks(this, "readFromFileWrapper:ofType:error:", &[w as usize, kind as usize, error as usize])
}
extern "C-unwind" fn d_read_wrapper(this: Id, _: Sel, w: Id, kind: Id, error: *mut Id) -> bool {
    if !asks(w, "isRegularFile", &[]) {
        give(error, error_of(256, NOT_DONE));
        return false;
    }
    let data = send(w, "regularFileContents", &[]);
    asks(this, "readFromData:ofType:error:", &[data as usize, kind as usize, error as usize])
}
extern "C-unwind" fn d_read_data(_: Id, _: Sel, _: Id, _: Id, error: *mut Id) -> bool {
    give(error, error_of(256, NOT_DONE));
    false
}
extern "C-unwind" fn d_revert_to(this: Id, _: Sel, url: Id, kind: Id, error: *mut Id) -> bool {
    if !asks(this, "readFromURL:ofType:error:", &[url as usize, kind as usize, error as usize]) {
        return false;
    }
    if send(url_of(this), "isEqual:", &[url as usize]) as usize & 0xff != 0 {
        send(this, "setFileModificationDate:", &[date_at(url) as usize]);
    }
    let u = doc(this, |d| d.undo.clone());
    send(u.get(), "removeAllActions", &[]);
    send(this, "updateChangeCount:", &[CLEARED]);
    forget_autosave(this);
    true
}
extern "C-unwind" fn d_revert(this: Id, _: Sel, _: Id) {
    let url = url_of(this);
    if url.is_null() {
        return;
    }
    let kept = Held::new(this);
    let go = move || {
        let (d, mut error) = (kept.get(), NIL);
        let (url, kind) = (url_of(d), send(d, "fileType", &[]));
        if !asks(d, "revertToContentsOfURL:ofType:error:", &[url as usize, kind as usize, &mut error as *mut Id as usize]) {
            send(d, "presentError:", &[error as usize]);
        }
    };
    if !edited(this) {
        return go();
    }
    let words = format!("Do you want to go back to the last saved version of “{}”?", name_of(this));
    ask(window_for(this), &words, "The changes made since then will be lost.", &["Revert", "Cancel"], move |b| {
        if b == 0 {
            go();
        }
    });
}

// ---------------------------------------------------------------- Writing

extern "C-unwind" fn d_data(_: Id, _: Sel, _kind: Id, error: *mut Id) -> Id {
    give(error, error_of(512, NOT_DONE));
    NIL
}
extern "C-unwind" fn d_wrapper(this: Id, _: Sel, kind: Id, error: *mut Id) -> Id {
    let data = send(this, "dataOfType:error:", &[kind as usize, error as usize]);
    if data.is_null() { NIL } else { objc_autorelease(send(send(class("NSFileWrapper"), "alloc", &[]), "initRegularFileWithContents:", &[data as usize])) }
}
extern "C-unwind" fn d_write(this: Id, _: Sel, url: Id, kind: Id, error: *mut Id) -> bool {
    let w = send(this, "fileWrapperOfType:error:", &[kind as usize, error as usize]);
    !w.is_null() && asks(w, "writeToURL:options:originalContentsURL:error:", &[url as usize, 0, 0, error as usize])
}
extern "C-unwind" fn d_write_for(this: Id, _: Sel, url: Id, kind: Id, _operation: usize, _original: Id, error: *mut Id) -> bool {
    asks(this, "writeToURL:ofType:error:", &[url as usize, kind as usize, error as usize])
}
extern "C-unwind" fn d_attributes(_: Id, _: Sel, _url: Id, _kind: Id, _operation: usize, _original: Id, _error: *mut Id) -> Id {
    send(class("NSDictionary"), "dictionary", &[])
}
/// Writes beside the file and takes its place only once all is there, so that what was saved
/// before is never half gone.
extern "C-unwind" fn d_write_safely(this: Id, _: Sel, url: Id, kind: Id, operation: usize, error: *mut Id) -> bool {
    let Some(path) = path_of(url) else {
        give(error, error_of(518, "Only files can be saved to."));
        return false;
    };
    // Through a link, the file it leads to is the one written.
    let path = std::fs::canonicalize(&path).unwrap_or(path);
    let there = path.symlink_metadata().ok();
    let original = if there.is_some() && matches!(operation, SAVE | AUTOSAVE) { url } else { url_of(this) };
    let write = |to: &Path| -> bool {
        let to = url_at(to);
        let sel = intern_sel("writeToURL:ofType:forSaveOperation:originalContentsURL:error:");
        let given = [to as usize, kind as usize, operation, original as usize, error as usize].map(|a| (a as u64).to_le_bytes().to_vec());
        let b = call_typed(this, sel, class_getMethodImplementation(object_getClass(this), sel), b"B@:@@Q@^@", &given);
        b.first().is_some_and(|&b| b != 0)
    };
    let facts = || -> Id {
        let sel = intern_sel("fileAttributesToWriteToURL:ofType:forSaveOperation:originalContentsURL:error:");
        let given = [url as usize, kind as usize, operation, original as usize, 0].map(|a| (a as u64).to_le_bytes().to_vec());
        let b = call_typed(this, sel, class_getMethodImplementation(object_getClass(this), sel), b"@@:@@Q@^@", &given);
        b.try_into().map_or(NIL, |b| u64::from_le_bytes(b) as Id)
    };
    let manager = send(class("NSFileManager"), "defaultManager", &[]);
    let describe = |p: &Path| {
        let facts = facts();
        if send(facts, "count", &[]) as usize > 0 {
            send(manager, "setAttributes:ofItemAtPath:error:", &[facts as usize, text(&p.to_string_lossy()) as usize, 0]);
        }
    };
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let folder = path.parent().unwrap_or(Path::new("/"));
    // The name keeps its ending, which tells some apps what to write.
    let beside = folder.join(format!(".obuntu-save-{}-{}", std::process::id(), NEXT.fetch_add(1, SeqCst)));
    let new = beside.join(path.file_name().unwrap_or_default());
    if let Err(e) = std::fs::create_dir(&beside) {
        // A folder nothing new can be made in may still hold a file that can be written to.
        if there.as_ref().is_some_and(|t| t.is_file()) && e.kind() == std::io::ErrorKind::PermissionDenied {
            let done = write(&path);
            if done {
                describe(&path);
            }
            return done;
        }
        give(error, problem(&e, Some(&path.to_string_lossy()), true));
        return false;
    }
    let mut done = write(&new);
    if done {
        let put = || -> std::io::Result<()> {
            if let Some(t) = &there {
                if t.is_file() && new.is_file() {
                    std::fs::set_permissions(&new, t.permissions())?;
                }
                if asks(this, "keepBackupFile", &[]) && matches!(operation, SAVE) && t.is_file() {
                    std::fs::copy(&path, path.with_file_name(format!("{}~", path.file_name().unwrap_or_default().to_string_lossy())))?;
                }
            }
            describe(&new);
            if new.is_file() {
                std::fs::File::open(&new)?.sync_all()?;
            }
            take_place(&new, &path)
        };
        if let Err(e) = put() {
            give(error, problem(&e, Some(&path.to_string_lossy()), true));
            done = false;
        }
    }
    let _ = std::fs::remove_dir_all(&beside);
    done
}

/// A save under way on a thread of its own, for which the app waits until it is let go.
#[derive(Default)]
struct Saving {
    now: Mutex<SavingNow>,
    changed: Condvar,
}
type Finish = Box<dyn FnOnce(Option<Held>) + Send>;
#[derive(Default)]
struct SavingNow {
    let_go: bool,
    /// What became of it: nothing yet, all well, or an error.
    result: Option<Option<Held>>,
    finish: Option<Finish>,
}
extern "C-unwind" fn d_let_go(this: Id, _: Sel) {
    if let Some(s) = doc(this, |d| d.saving.clone()) {
        s.now.lock().unwrap_or_else(|e| e.into_inner()).let_go = true;
        s.changed.notify_all();
    }
}
extern "C-unwind" fn d_may_write_aside(_: Id, _: Sel, _: Id, _: Id, _: usize) -> bool {
    false
}
fn write_now(d: Id, url: Id, kind: Id, operation: usize) -> Option<Held> {
    let mut error = NIL;
    let done = asks(d, "writeSafelyToURL:ofType:forSaveOperation:error:", &[url as usize, kind as usize, operation, &mut error as *mut Id as usize]);
    if done {
        return None;
    }
    Some(Held::new(if error.is_null() { error_of(512, "The document could not be saved.") } else { error }))
}
fn trace(what: std::fmt::Arguments) {
    if std::env::var_os("OBUNTU_MAC_TRACE_APP").is_some() {
        let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0.0, |t| t.as_secs_f64() % 1000.0);
        eprintln!("[document] {t:.3} {what}");
    }
}
/// Saves, and tells the block with an error or nil. Everything else that saves ends up here.
extern "C-unwind" fn d_save(this: Id, _: Sel, url: Id, kind: Id, operation: usize, done: Id) {
    while doc(this, |d| d.saving.is_some()) {
        crate::appkit_ext::turn_app(0.02, crate::appkit_ext::MODAL_MODE);
    }
    // Typing that goes on after this is a change to what was saved.
    for w in controllers(this).iter().filter(|c| asks(c.get(), "isWindowLoaded", &[])).map(|c| send(c.get(), "window", &[])) {
        let all = crate::views::collect_view_subtree(send(w, "contentView", &[]) as usize);
        all.into_iter().map(|v| v as Id).filter(|v| is_a(*v, "NSTextView")).for_each(|v| {
            send(v, "breakUndoCoalescing", &[]);
        });
    }
    let token = Held::new(send(this, "changeCountTokenForSaveOperation:", &[operation]));
    let (kept, block, to, of) = (Held::new(this), keep_block(done), Held::new(url), Held::new(kind));
    let finish = {
        let (to, of) = (to.clone(), of.clone());
        move |error: Option<Held>| {
            let (d, url, kind) = (kept.get(), to.get(), of.get());
            doc(d, |d| d.saving = None);
            trace(format_args!("saved, operation {operation}, error {}", error.is_some()));
            if error.is_none() {
                match operation {
                    SAVE | SAVE_AS | AUTOSAVE | AUTOSAVE_AS => {
                        send(d, "setFileType:", &[kind as usize]);
                        send(d, "setFileModificationDate:", &[date_at(url) as usize]);
                        if asks(url_of(d), "isEqual:", &[url as usize]) { retitle(d) } else { send(d, "setFileURL:", &[url as usize]); }
                        forget_autosave(d);
                        if operation != AUTOSAVE {
                            send(d, "setDraft:", &[0]);
                            send(shared(), "noteNewRecentDocument:", &[d as usize]);
                        }
                    }
                    AUTOSAVE_ELSEWHERE => {
                        send(d, "setAutosavedContentsFileURL:", &[url as usize]);
                        note_autosave(d);
                    }
                    _ => (),
                }
                send(d, "updateChangeCountWithToken:forSaveOperation:", &[token.get() as usize, operation]);
            }
            call(block.get(), &[error.map_or(0, |e| e.get() as u64)]);
        }
    };
    trace(format_args!("saving to {:?}, operation {operation}", path_of(url)));
    if !asks(this, "canAsynchronouslyWriteToURL:ofType:forSaveOperation:", &[url as usize, kind as usize, operation]) {
        return finish(write_now(this, url, kind, operation));
    }
    let saving = Arc::new(Saving::default());
    let own = saving.clone();
    doc(this, |d| d.saving = Some(saving.clone()));
    let kept = Held::new(this);
    let work = move || {
        let r = pooled(|| write_now(kept.get(), to.get(), of.get(), operation));
        let mut now = own.now.lock().unwrap_or_else(|e| e.into_inner());
        match now.finish.take() {
            Some(f) => obuntu_abi_darwin::sync::on_main_queue(move || f(r)),
            None => now.result = Some(r),
        }
        own.changed.notify_all();
    };
    if obuntu_abi_darwin::gs_tls::spawn_named("document save", work).is_err() {
        return finish(Some(Held::new(error_of(512, "There is no thread to save on."))));
    }
    let mut now = saving.now.lock().unwrap_or_else(|e| e.into_inner());
    while now.result.is_none() && !now.let_go {
        now = saving.changed.wait(now).unwrap_or_else(|e| e.into_inner());
    }
    match now.result.take() {
        Some(r) => {
            drop(now);
            finish(r);
        }
        None => now.finish = Some(Box::new(finish)),
    }
}
extern "C-unwind" fn d_save_told(this: Id, _: Sel, url: Id, kind: Id, operation: usize, delegate: Id, sel: Sel, context: usize) {
    let (kept, asker) = (Held::new(this), Asker::new(delegate, sel, context));
    let block = once_block(move |error| {
        let (d, error) = (kept.get(), error as Id);
        if !error.is_null() && send(error, "code", &[]) as isize != CANCELLED {
            send(d, "presentError:", &[error as usize]);
        }
        asker.tell(d, error.is_null());
    });
    send(this, "saveToURL:ofType:forSaveOperation:completionHandler:", &[url as usize, kind as usize, operation, block.get() as usize]);
}
fn save_to(d: Id, url: Id, kind: Id, operation: usize, to: [usize; 3]) {
    send_all(d, "saveToURL:ofType:forSaveOperation:delegate:didSaveSelector:contextInfo:", &[url as usize, kind as usize, operation, to[0], to[1], to[2]]);
}
extern "C-unwind" fn d_save_menu(this: Id, _: Sel, _: Id) {
    send(this, "saveDocumentWithDelegate:didSaveSelector:contextInfo:", &[0, 0, 0]);
}
extern "C-unwind" fn d_save_as(this: Id, _: Sel, _: Id) {
    send(this, "runModalSavePanelForSaveOperation:delegate:didSaveSelector:contextInfo:", &[SAVE_AS, 0, 0, 0]);
}
extern "C-unwind" fn d_save_copy(this: Id, _: Sel, _: Id) {
    send(this, "runModalSavePanelForSaveOperation:delegate:didSaveSelector:contextInfo:", &[SAVE_TO, 0, 0, 0]);
}
extern "C-unwind" fn d_save_with(this: Id, _: Sel, delegate: Id, sel: Sel, context: usize) {
    let url = url_of(this);
    let as_asked = [delegate as usize, sel as usize, context];
    if url.is_null() || asks(this, "isDraft", &[]) {
        send(this, "runModalSavePanelForSaveOperation:delegate:didSaveSelector:contextInfo:", &[SAVE_AS, as_asked[0], as_asked[1], as_asked[2]]);
        return;
    }
    let seconds = |d: Id| asks_real(d, "timeIntervalSinceReferenceDate");
    let (known, there) = (send(this, "fileModificationDate", &[]), date_at(url));
    if known.is_null() || there.is_null() || seconds(there) - seconds(known) < 0.01 {
        return save_to(this, url, send(this, "fileType", &[]), SAVE, as_asked);
    }
    let (kept, asker) = (Held::new(this), Asker::new(delegate, sel, context));
    let words = format!("“{}” was changed by another app since you opened or saved it.", name_of(this));
    ask(window_for(this), &words, "Saving now replaces those changes with yours.", &["Save Anyway", "Cancel"], move |b| {
        let d = kept.get();
        if b == 0 { save_to(d, url_of(d), send(d, "fileType", &[]), SAVE, asking(move |yes| asker.tell(kept.get(), yes))) } else { asker.tell(d, false) }
    });
}
/// Which of the types that may be written a chosen name stands for.
fn kind_for(d: Id, url: Id, operation: usize) -> String {
    let own = kind_of(d);
    let ending = string(send(url, "pathExtension", &[])).unwrap_or_default();
    let may: Vec<String> = list(send(d, "writableTypesForSaveOperation:", &[operation])).into_iter().filter_map(string).collect();
    let fits = |t: &String| endings_of(t).is_none_or(|e| e.iter().any(|e| e.eq_ignore_ascii_case(&ending)));
    if may.is_empty() || may.contains(&own) && fits(&own) {
        return own;
    }
    may.iter().find(|t| fits(t)).or(may.first()).cloned().unwrap_or(own)
}
extern "C-unwind" fn d_save_panel(this: Id, _: Sel, operation: usize, delegate: Id, sel: Sel, context: usize) {
    let panel = send(class("NSSavePanel"), "savePanel", &[]);
    let own = kind_of(this);
    let mut may: Vec<String> = list(send(this, "writableTypesForSaveOperation:", &[operation])).into_iter().filter_map(string).collect();
    // The one it is comes first: its ending is what a name without one gets.
    may.sort_by_key(|t| *t != own);
    let kinds: Vec<Id> = may.iter().map(|t| uttypes::uttype(t)).filter(|t| !t.is_null()).collect();
    if kinds.len() == may.len() {
        send(panel, "setAllowedContentTypes:", &[array(kinds) as usize]);
    } else {
        send(panel, "setAllowedFileTypes:", &[texts(once(may.iter().flat_map(|t| endings_of(t).unwrap_or_default()).collect())) as usize]);
    }
    let url = url_of(this);
    let name = name_of(this);
    let stem = Path::new(&name).file_stem().map_or(name.clone(), |s| s.to_string_lossy().into_owned());
    send(panel, "setNameFieldStringValue:", &[text(if url.is_null() { &name } else { &stem }) as usize]);
    let folder = if url.is_null() { send(shared(), "currentDirectory", &[]) } else { send(send(url, "URLByDeletingLastPathComponent", &[]), "path", &[]) };
    if !folder.is_null() {
        send(panel, "setDirectoryURL:", &[send(class("NSURL"), "fileURLWithPath:isDirectory:", &[folder as usize, 1]) as usize]);
    }
    if !asks(this, "prepareSavePanel:", &[panel as usize]) {
        return Asker::new(delegate, sel, context).tell(this, false);
    }
    let (kept, shown, asker) = (Held::new(this), Held::new(panel), Asker::new(delegate, sel, context));
    let block = once_block(move |code| {
        let d = kept.get();
        let url = send(shown.get(), "URL", &[]);
        if code != 1 || url.is_null() {
            return asker.tell(d, false);
        }
        let kind = text(&kind_for(d, url, operation));
        let held = Held::new(kind);
        let _old = doc(d, |d| std::mem::replace(&mut d.panel_kind, held));
        save_to(d, url, kind, operation, asking(move |yes| asker.tell(kept.get(), yes)));
    });
    let w = window_for(this);
    if w.is_null() {
        send(panel, "beginWithCompletionHandler:", &[block.get() as usize]);
    } else {
        send(panel, "beginSheetModalForWindow:completionHandler:", &[w as usize, block.get() as usize]);
    }
}
extern "C-unwind" fn d_prepare(_: Id, _: Sel, _: Id) -> bool {
    true
}
extern "C-unwind" fn d_panel_kind(this: Id, _: Sel) -> Id {
    doc(this, |d| d.panel_kind.clone()).get()
}
extern "C-unwind" fn d_writable(this: Id, _: Sel, operation: usize) -> Id {
    let all = send(class_of(this), "writableTypes", &[]);
    if operation == SAVE_TO {
        return all;
    }
    let native: Vec<Id> = list(all).into_iter().filter(|&t| asks(class_of(this), "isNativeType:", &[t as usize])).collect();
    array(native)
}
extern "C-unwind" fn d_ending(_: Id, _: Sel, kind: Id, _operation: usize) -> Id {
    let e = endings_of(&string(kind).unwrap_or_default()).unwrap_or_default();
    e.first().map_or(NIL, |e| text(e))
}

// ---------------------------------------------------------------- Saving without being asked

const AUTOSAVES: &str = "ObuntuAutosavedDocuments";
fn autosaves_in_place(d: Id) -> bool {
    asks(class_of(d), "autosavesInPlace", &[])
}
extern "C-unwind" fn d_schedule(this: Id, _: Sel) {
    const IN_PLACE: f64 = 30.0;
    let own = asks_real(shared(), "autosavingDelay");
    let wait = if own > 0.0 { own } else if autosaves_in_place(this) && !url_of(this).is_null() { IN_PLACE } else { return };
    if doc(this, |d| std::mem::replace(&mut d.autosave_waits, true)) {
        return;
    }
    let sel = intern_sel("performSelector:withObject:afterDelay:");
    let given = [(intern_sel("obuntuAutosave") as u64).to_le_bytes().to_vec(), 0u64.to_le_bytes().to_vec(), wait.to_le_bytes().to_vec()];
    call_typed(this, sel, class_getMethodImplementation(object_getClass(this), sel), b"v@::@d", &given);
}
extern "C-unwind" fn d_autosave_now(this: Id, _: Sel) {
    doc(this, |d| d.autosave_waits = false);
    if doc(this, |d| d.closing) || !asks(this, "hasUnautosavedChanges", &[]) || !asks(this, "checkAutosavingSafetyAndReturnError:", &[0]) {
        return;
    }
    let block = once_block(|error| {
        if error != 0 {
            eprintln!("[obuntu-mac-aot] A document could not be saved on its own: {}", string(send(error as Id, "localizedDescription", &[])).unwrap_or_default());
        }
    });
    send(this, "autosaveWithImplicitCancellability:completionHandler:", &[1, block.get() as usize]);
}
extern "C-unwind" fn d_autosave(this: Id, _: Sel, _may_stop: bool, done: Id) {
    let url = url_of(this);
    let kind = send(this, "autosavingFileType", &[]);
    if autosaves_in_place(this) && !url.is_null() {
        send(this, "saveToURL:ofType:forSaveOperation:completionHandler:", &[url as usize, kind as usize, AUTOSAVE, done as usize]);
        return;
    }
    let before = send(this, "autosavedContentsFileURL", &[]);
    let to = if !before.is_null() {
        before
    } else {
        let folder = Path::new(&std::env::var("HOME").unwrap_or_default()).join("Library/Autosave Information");
        if let Err(e) = std::fs::create_dir_all(&folder) {
            call(done, &[problem(&e, Some(&folder.to_string_lossy()), true) as u64]);
            return;
        }
        let ending = string(send(this, "fileNameExtensionForType:saveOperation:", &[kind as usize, AUTOSAVE_ELSEWHERE])).map_or(String::new(), |e| format!(".{e}"));
        let id = string(send(send(class("NSProcessInfo"), "processInfo", &[]), "globallyUniqueString", &[])).unwrap_or_default();
        url_at(&folder.join(format!("Unsaved {} {id}{ending}", name_of(this).replace('/', ":"))))
    };
    send(this, "saveToURL:ofType:forSaveOperation:completionHandler:", &[to as usize, kind as usize, AUTOSAVE_ELSEWHERE, done as usize]);
}
extern "C-unwind" fn d_autosave_told(this: Id, _: Sel, delegate: Id, sel: Sel, context: usize) {
    let (kept, asker) = (Held::new(this), Asker::new(delegate, sel, context));
    let block = once_block(move |error| asker.tell(kept.get(), error == 0));
    send(this, "autosaveWithImplicitCancellability:completionHandler:", &[0, block.get() as usize]);
}
extern "C-unwind" fn d_yes_error(_: Id, _: Sel, _: *mut Id) -> bool {
    true
}
/// What is kept elsewhere, each with the file it is of: `contents` and `file`, as paths.
fn autosaved() -> Vec<(String, String)> {
    let get = |d: Id, k: &str| string(send(d, "objectForKey:", &[text(k) as usize])).unwrap_or_default();
    list(send(defaults(), "arrayForKey:", &[text(AUTOSAVES) as usize])).into_iter().map(|d| (get(d, "contents"), get(d, "file"))).collect()
}
fn set_autosaved(all: &[(String, String)]) {
    let one = |(contents, file): &(String, String)| {
        let d = send(class("NSMutableDictionary"), "dictionary", &[]);
        send(d, "setObject:forKey:", &[text(contents) as usize, text("contents") as usize]);
        send(d, "setObject:forKey:", &[text(file) as usize, text("file") as usize]);
        d
    };
    if all.is_empty() {
        send(defaults(), "removeObjectForKey:", &[text(AUTOSAVES) as usize]);
    } else {
        send(defaults(), "setObject:forKey:", &[array(all.iter().map(one).collect()) as usize, text(AUTOSAVES) as usize]);
    }
}
fn note_autosave(d: Id) {
    let Some(contents) = path_of(send(d, "autosavedContentsFileURL", &[])).map(|p| p.to_string_lossy().into_owned()) else { return };
    let file = path_of(url_of(d)).map_or(String::new(), |p| p.to_string_lossy().into_owned());
    let mut all = autosaved();
    all.retain(|a| a.0 != contents);
    all.push((contents, file));
    set_autosaved(&all);
}
/// What was kept elsewhere is no longer needed.
fn forget_autosave(d: Id) {
    let Some(p) = path_of(send(d, "autosavedContentsFileURL", &[])) else { return };
    send(d, "setAutosavedContentsFileURL:", &[0]);
    let _ = if p.is_dir() { std::fs::remove_dir_all(&p) } else { std::fs::remove_file(&p) };
    let mut all = autosaved();
    all.retain(|a| Path::new(&a.0) != p);
    set_autosaved(&all);
}
/// Opens again what an app that did not end as it should had kept. Whether there was any.
pub(crate) fn open_what_was_kept() -> bool {
    let all = autosaved();
    let there: Vec<_> = all.iter().filter(|a| Path::new(&a.0).exists()).cloned().collect();
    if there.len() != all.len() {
        set_autosaved(&there);
    }
    let mut any = false;
    for (contents, file) in there {
        let (contents, url) = (url_at(Path::new(&contents)), if file.is_empty() { NIL } else { url_at(Path::new(&file)) });
        let c = shared();
        let mut error = NIL;
        let kind = send(c, "typeForContentsOfURL:error:", &[contents as usize, 0]);
        let d = send(c, "makeDocumentForURL:withContentsOfURL:ofType:error:", &[url as usize, contents as usize, kind as usize, &mut error as *mut Id as usize]);
        if !d.is_null() {
            show(c, d, true);
            any = true;
        }
    }
    any
}

// ---------------------------------------------------------------- Closing

extern "C-unwind" fn d_can_close(this: Id, _: Sel, delegate: Id, sel: Sel, context: usize) {
    let asker = Asker::new(delegate, sel, context);
    if !edited(this) {
        return asker.tell(this, true);
    }
    let kept = Held::new(this);
    if autosaves_in_place(this) && !url_of(this).is_null() {
        let block = once_block(move |error| {
            if error != 0 {
                send(kept.get(), "presentError:", &[error as usize]);
            }
            asker.tell(kept.get(), error == 0);
        });
        send(this, "autosaveWithImplicitCancellability:completionHandler:", &[0, block.get() as usize]);
        return;
    }
    let w = window_for(this);
    if !w.is_null() {
        send(w, "makeKeyAndOrderFront:", &[0]);
    }
    let words = format!("Do you want to save the changes made to “{}”?", name_of(this));
    ask(w, &words, "Your changes will be lost if you don’t save them.", &["Save", "Cancel", "Don’t Save"], move |b| match b {
        0 => {
            let d = kept.clone();
            send(d.get(), "saveDocumentWithDelegate:didSaveSelector:contextInfo:", &asking(move |yes| asker.tell(kept.get(), yes)));
        }
        2 => asker.tell(kept.get(), true),
        _ => asker.tell(kept.get(), false),
    });
}
extern "C-unwind" fn d_should_close(this: Id, _: Sel, wc: Id, delegate: Id, sel: Sel, context: usize) {
    let last = controllers(this).iter().all(|c| c.get() == wc);
    if last || asks(wc, "shouldCloseDocument", &[]) {
        send(this, "canCloseDocumentWithDelegate:shouldCloseSelector:contextInfo:", &[delegate as usize, sel as usize, context]);
    } else {
        Asker::new(delegate, sel, context).tell(this, true);
    }
}
extern "C-unwind" fn d_close(this: Id, _: Sel) {
    if doc(this, |d| std::mem::replace(&mut d.closing, true)) {
        return;
    }
    let kept = Held::new(this);
    for c in controllers(this) {
        send(c.get(), "close", &[]);
        send(this, "removeWindowController:", &[c.get() as usize]);
    }
    forget_autosave(this);
    let _ears = doc(this, |d| std::mem::take(&mut d.ears));
    send(shared(), "removeDocument:", &[this as usize]);
    drop(kept);
}
/// Whether a window may be closed at once. Where its document has to ask, it closes it later.
pub(crate) fn may_close(w: Id) -> bool {
    let d = of_window(w);
    if d.is_null() || !is_a(d, "NSDocument") {
        return true;
    }
    let kept = Held::new(w);
    trace(format_args!("asked to close a window"));
    let [delegate, sel, context] = asking(move |yes| {
        trace(format_args!("may close: {yes}"));
        if yes {
            send(kept.get(), "close", &[]);
        }
    });
    send(d, "shouldCloseWindowController:delegate:shouldCloseSelector:contextInfo:", &[send(w, "windowController", &[]) as usize, delegate, sel, context]);
    false
}
/// A window was closed: its document goes with the last of them.
pub(crate) fn window_closed(w: Id) {
    let wc = Held::new(send(w, "windowController", &[]));
    let d = Held::new(of_window(w));
    if d.get().is_null() || !is_a(d.get(), "NSDocument") || doc(d.get(), |d| d.closing) {
        return;
    }
    let all = asks(wc.get(), "shouldCloseDocument", &[]);
    send(d.get(), "removeWindowController:", &[wc.get() as usize]);
    if all || controllers(d.get()).is_empty() {
        send(d.get(), "close", &[]);
    }
}

// ---------------------------------------------------------------- Copies, names and places

extern "C-unwind" fn d_duplicate(this: Id, _: Sel, _: Id) {
    let mut error = NIL;
    if send(this, "duplicateAndReturnError:", &[&mut error as *mut Id as usize]).is_null() {
        send(this, "presentError:", &[error as usize]);
    }
}
extern "C-unwind" fn d_duplicate_error(this: Id, _: Sel, error: *mut Id) -> Id {
    let kind = send(this, "fileType", &[]);
    let name = name_of(this);
    let stem = Path::new(&name).file_stem().map_or(name.clone(), |s| s.to_string_lossy().into_owned());
    let folder = std::env::temp_dir().join(format!("obuntu-copy-{}-{:x}", std::process::id(), this as usize));
    let ending = string(send(this, "fileNameExtensionForType:saveOperation:", &[kind as usize, SAVE_TO])).map_or(String::new(), |e| format!(".{e}"));
    if let Err(e) = std::fs::create_dir_all(&folder) {
        give(error, problem(&e, Some(&folder.to_string_lossy()), true));
        return NIL;
    }
    let at = url_at(&folder.join(format!("{stem}{ending}")));
    let c = shared();
    let d = if asks(this, "writeSafelyToURL:ofType:forSaveOperation:error:", &[at as usize, kind as usize, SAVE_TO, error as usize]) {
        send(c, "duplicateDocumentWithContentsOfURL:copying:displayName:error:", &[at as usize, 1, text(&format!("{stem} copy")) as usize, error as usize])
    } else {
        NIL
    };
    let _ = std::fs::remove_dir_all(&folder);
    d
}
extern "C-unwind" fn d_move(this: Id, _: Sel, _: Id) {
    let url = url_of(this);
    if url.is_null() {
        d_save_as(this, std::ptr::null(), NIL);
        return;
    }
    let p = send(class("NSOpenPanel"), "openPanel", &[]);
    for (m, on) in [("setCanChooseFiles:", 0), ("setCanChooseDirectories:", 1)] {
        send(p, m, &[on]);
    }
    send(p, "setPrompt:", &[text("Move") as usize]);
    let (kept, shown) = (Held::new(this), Held::new(p));
    let block = once_block(move |code| {
        let folder = path_of(send(shown.get(), "URL", &[]));
        let (Some(folder), 1) = (folder, code) else { return };
        let name = string(send(url_of(kept.get()), "lastPathComponent", &[])).unwrap_or_default();
        move_to(kept.get(), &folder.join(name));
    });
    send(p, "beginWithCompletionHandler:", &[block.get() as usize]);
}
fn move_to(d: Id, to: &Path) {
    let kept = Held::new(d);
    let block = once_block(move |error| {
        if error != 0 {
            send(kept.get(), "presentError:", &[error as usize]);
        }
    });
    send(d, "moveToURL:completionHandler:", &[url_at(to) as usize, block.get() as usize]);
}
extern "C-unwind" fn d_move_to(this: Id, _: Sel, to: Id, done: Id) {
    let (Some(from), Some(there)) = (path_of(url_of(this)), path_of(to)) else {
        call(done, &[error_of(512, "Only a saved document can be moved.") as u64]);
        return;
    };
    let moved = if there.symlink_metadata().is_ok() { Err(std::io::ErrorKind::AlreadyExists.into()) } else { std::fs::rename(&from, &there) };
    let error = match moved {
        Ok(()) => {
            send(this, "setFileURL:", &[to as usize]);
            send(shared(), "noteNewRecentDocument:", &[this as usize]);
            NIL
        }
        Err(e) => problem(&e, Some(&there.to_string_lossy()), true),
    };
    call(done, &[error as u64]);
}
extern "C-unwind" fn d_rename(this: Id, _: Sel, _: Id) {
    let Some(path) = path_of(url_of(this)) else { return d_save_as(this, std::ptr::null(), NIL) };
    let a = objc_autorelease(send(send(class("NSAlert"), "alloc", &[]), "init", &[]));
    send(a, "setMessageText:", &[text("Rename the document") as usize]);
    send(a, "addButtonWithTitle:", &[text("Rename") as usize]);
    send(a, "addButtonWithTitle:", &[text("Cancel") as usize]);
    let field = send(class("NSTextField"), "textFieldWithString:", &[text("") as usize]);
    crate::views::set_view_frame(field, obuntu_bridge_cg::CGRect::new(0.0, 0.0, 300.0, 24.0));
    send(field, "setEditable:", &[1]);
    send(field, "setBezeled:", &[1]);
    let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
    send(field, "setStringValue:", &[text(&name) as usize]);
    send(a, "setAccessoryView:", &[field as usize]);
    if send(a, "runModal", &[]) as usize != 1000 {
        return;
    }
    let new = string(send(field, "stringValue", &[])).unwrap_or_default().trim().replace('/', ":");
    if !new.is_empty() && new != name {
        move_to(this, &path.with_file_name(new));
    }
}
fn locked(d: Id) -> bool {
    path_of(url_of(d)).and_then(|p| p.metadata().ok()).is_some_and(|m| m.permissions().readonly())
}
extern "C-unwind" fn d_locked(this: Id, _: Sel) -> bool {
    locked(this)
}
fn set_locked(d: Id, on: bool) {
    let Some(p) = path_of(url_of(d)) else { return };
    let set = || -> std::io::Result<()> {
        use std::os::unix::fs::PermissionsExt;
        let mode = p.metadata()?.permissions().mode();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(if on { mode & !0o222 } else { mode | 0o200 }))
    };
    if let Err(e) = set() {
        send(d, "presentError:", &[problem(&e, Some(&p.to_string_lossy()), true) as usize]);
    }
}
extern "C-unwind" fn d_lock(this: Id, _: Sel, _: Id) {
    set_locked(this, true);
}
extern "C-unwind" fn d_unlock(this: Id, _: Sel, _: Id) {
    set_locked(this, false);
}

// ---------------------------------------------------------------- Printing, errors and menus

extern "C-unwind" fn d_print_info(this: Id, s: Sel) -> Id {
    let own = d_print(this, s);
    if !own.is_null() {
        return own;
    }
    let i = objc_autorelease(send(send(class("NSPrintInfo"), "sharedPrintInfo", &[]), "copy", &[]));
    send(this, "setPrintInfo:", &[i as usize]);
    i
}
extern "C-unwind" fn d_print_menu(this: Id, _: Sel, _: Id) {
    send_all(this, "printDocumentWithSettings:showPrintPanel:delegate:didPrintSelector:contextInfo:", &[send(class("NSDictionary"), "dictionary", &[]) as usize, 1, 0, 0, 0]);
}
extern "C-unwind" fn d_print_with(this: Id, _: Sel, settings: Id, panel: bool, delegate: Id, sel: Sel, context: usize) {
    let mut error = NIL;
    let op = send(this, "printOperationWithSettings:error:", &[settings as usize, &mut error as *mut Id as usize]);
    let done = if op.is_null() {
        if !error.is_null() {
            send(this, "presentError:", &[error as usize]);
        }
        false
    } else {
        send(op, "setShowsPrintPanel:", &[panel as usize]);
        asks(op, "runOperation", &[])
    };
    Asker::new(delegate, sel, context).tell(this, done);
}
extern "C-unwind" fn d_print_operation(_: Id, _: Sel, _: Id, error: *mut Id) -> Id {
    give(error, error_of(3328, "This app does not say how to print this kind of document."));
    NIL
}
extern "C-unwind" fn d_page_layout(this: Id, _: Sel, _: Id) {
    const OK: usize = 1;
    let info = send(this, "printInfo", &[]);
    let l = send(class("NSPageLayout"), "pageLayout", &[]);
    if send(l, "runModalWithPrintInfo:", &[info as usize]) as usize == OK {
        send(this, "setPrintInfo:", &[info as usize]);
        send(this, "updateChangeCount:", &[DONE]);
    }
}
extern "C-unwind" fn as_it_is(_: Id, _: Sel, error: Id) -> Id {
    error
}
extern "C-unwind" fn present(this: Id, _: Sel, error: Id) -> bool {
    if std::env::var_os("OBUNTU_MAC_TRACE_APP").is_some() {
        let of = |m: &str| string(send(error, m, &[])).unwrap_or_default();
        eprintln!("[appkit] a document's error: {} {} {} {} {}", string(send(send(error, "class", &[]), "description", &[])).unwrap_or_default(), format!("{:p} {:?} type {:x?}", send(error, "domain", &[]), of("domain"), unsafe { *(error as *const [usize; 7]) }), send(error, "code", &[]) as isize, of("localizedDescription"), string(send(send(error, "userInfo", &[]), "description", &[])).unwrap_or_default());
    }
    let e = send(this, "willPresentError:", &[error as usize]);
    !e.is_null() && asks(app(), "presentError:", &[e as usize])
}
extern "C-unwind" fn present_for(this: Id, s: Sel, error: Id, _window: Id, delegate: Id, sel: Sel, context: usize) {
    let yes = present(this, s, error);
    if !delegate.is_null() && !sel.is_null() {
        obuntu_abi_objc::runtime::objc_msgSend(delegate, sel, yes as usize, context, 0, 0);
    }
}
pub(crate) fn action_of(item: Id) -> String {
    let a = send(item, "action", &[]) as Sel;
    // SAFETY: a selector is a string that stays.
    if a.is_null() { String::new() } else { unsafe { CStr::from_ptr(a) }.to_string_lossy().into_owned() }
}
extern "C-unwind" fn d_validate(this: Id, _: Sel, item: Id) -> bool {
    let there = !url_of(this).is_null();
    match action_of(item).as_str() {
        "revertDocumentToSaved:" => there && edited(this),
        "lockDocument:" => there && !locked(this),
        "unlockDocument:" => there && locked(this),
        // No earlier versions are kept.
        "browseDocumentVersions:" => false,
        _ => true,
    }
}

// ---------------------------------------------------------------- One thing after another

/// Runs a block that says when it is done, after those before it.
fn in_line(d: Id, line: usize, block: Id, wait: bool) {
    if wait {
        while doc(d, |d| d.lines[line].busy) {
            crate::appkit_ext::turn_app(0.02, crate::appkit_ext::MODAL_MODE);
        }
    }
    let held = keep_block(block);
    let now = doc(d, |d| {
        let l = &mut d.lines[line];
        if std::mem::replace(&mut l.busy, true) {
            l.waiting.push_back(held);
            return None;
        }
        Some(held)
    });
    if let Some(b) = now {
        run_in_line(d, line, b);
    }
}
fn run_in_line(d: Id, line: usize, block: Held) {
    let kept = Held::new(d);
    let ended = AtomicBool::new(false);
    let done = Held::owned(host_block(0, move |_| {
        if ended.swap(true, SeqCst) {
            return;
        }
        let next = doc(kept.get(), |d| {
            let l = &mut d.lines[line];
            let n = l.waiting.pop_front();
            l.busy = n.is_some();
            n
        });
        if let Some(n) = next {
            run_in_line(kept.get(), line, n);
        }
    }));
    call(block.get(), &[done.get() as u64]);
}
const ACTIVITIES: usize = 0;
const FILES: usize = 1;
extern "C-unwind" fn d_activity(this: Id, _: Sel, wait: bool, block: Id) {
    in_line(this, ACTIVITIES, block, wait);
}
extern "C-unwind" fn d_file_access(this: Id, _: Sel, block: Id) {
    in_line(this, FILES, block, false);
}
extern "C-unwind" fn d_file_access_now(this: Id, _: Sel, block: Id) {
    let inner = keep_block(block);
    let outer = Held::owned(host_block(1, move |a| {
        call(inner.get(), &[]);
        call(a[0] as Id, &[]);
    }));
    in_line(this, FILES, outer.get(), true);
}
extern "C-unwind" fn d_run(_: Id, _: Sel, block: Id) {
    call(block, &[]);
}
extern "C-unwind" fn d_run_on_main(_: Id, _: Sel, block: Id) {
    let b = keep_block(block);
    obuntu_abi_darwin::sync::on_main_queue(move || {
        call(b.get(), &[]);
    });
}

// ---------------------------------------------------------------- What a class of documents says

extern "C-unwind" fn c_no(_: Id, _: Sel) -> bool {
    false
}
extern "C-unwind" fn c_no_for(_: Id, _: Sel, _: Id) -> bool {
    false
}
extern "C-unwind" fn c_as_autosaves(c: Id, _: Sel) -> bool {
    asks(c, "autosavesInPlace", &[])
}
fn types_of(c: Id, writes: bool) -> Vec<String> {
    let own = |t: &DocType| {
        let k = resolve_class_by_name(&t.class) as Id;
        !k.is_null() && asks(c, "isSubclassOfClass:", &[k as usize])
    };
    once(doc_types().iter().filter(|t| own(t) && (t.edits || !writes)).flat_map(DocType::names).collect())
}
extern "C-unwind" fn c_readable(c: Id, _: Sel) -> Id {
    texts(types_of(c, false))
}
extern "C-unwind" fn c_writable(c: Id, _: Sel) -> Id {
    texts(types_of(c, true))
}
extern "C-unwind" fn c_native(c: Id, _: Sel, kind: Id) -> bool {
    let kind = string(kind).unwrap_or_default();
    types_of(c, true).contains(&kind) || doc_types().iter().any(|t| t.edits && t.takes(&kind))
}

// ---------------------------------------------------------------- The controller

static SHARED: AtomicUsize = AtomicUsize::new(0);
/// The app's document controller: the first made is the one, which an app uses to have its own.
fn shared() -> Id {
    send(class("NSDocumentController"), "sharedDocumentController", &[])
}
/// The controller, if the app has documents at all.
pub(crate) fn controller() -> Id {
    if SHARED.load(SeqCst) != 0 || makes_documents() { shared() } else { NIL }
}
#[derive(Default)]
struct Controller {
    documents: Vec<Held>,
}
fn documents() -> Vec<Id> {
    let c = SHARED.load(SeqCst) as Id;
    if c.is_null() { Vec::new() } else { list(send(c, "documents", &[])) }
}
extern "C-unwind" fn k_init(this: Id, _: Sel) -> Id {
    if SHARED.compare_exchange(0, this as usize, SeqCst, SeqCst).is_ok() {
        objc_retain(this);
    }
    this
}
extern "C-unwind" fn k_shared(c: Id, _: Sel) -> Id {
    if SHARED.load(SeqCst) == 0 {
        let made = send(c, "new", &[]);
        let _ = SHARED.compare_exchange(0, made as usize, SeqCst, SeqCst);
    }
    SHARED.load(SeqCst) as Id
}
extern "C-unwind" fn k_documents(this: Id, _: Sel) -> Id {
    array(with::<Controller, _>(this, |c| c.documents.clone()).iter().map(|d| d.get()).collect())
}
extern "C-unwind" fn k_add(this: Id, _: Sel, d: Id) {
    let held = Held::new(d);
    with::<Controller, _>(this, |c| {
        if !d.is_null() && !c.documents.iter().any(|x| x.get() == d) {
            c.documents.push(held);
        }
    });
}
extern "C-unwind" fn k_remove(this: Id, _: Sel, d: Id) {
    let _old = with::<Controller, _>(this, |c| c.documents.iter().position(|x| x.get() == d).map(|i| c.documents.remove(i)));
}
extern "C-unwind" fn k_current(_: Id, _: Sel) -> Id {
    ["mainWindow", "keyWindow"].iter().map(|w| of_window(send(app(), w, &[]))).find(|d| !d.is_null()).unwrap_or(NIL)
}
extern "C-unwind" fn k_folder(_: Id, _: Sel) -> Id {
    let current = path_of(url_of(k_current(NIL, std::ptr::null()))).and_then(|p| p.parent().map(Path::to_owned));
    let recent = || recents().first().and_then(|u| path_of(send(class("NSURL"), "URLWithString:", &[text(u) as usize]))).and_then(|p| p.parent().map(Path::to_owned));
    current.or_else(recent).filter(|p| p.is_dir()).map_or(NIL, |p| text(&p.to_string_lossy()))
}
extern "C-unwind" fn k_for_url(this: Id, _: Sel, url: Id) -> Id {
    let real = |u: Id| path_of(u).map(|p| std::fs::canonicalize(&p).unwrap_or(p));
    let wanted = real(url);
    list(send(this, "documents", &[])).into_iter().find(|&d| wanted.is_some() && real(url_of(d)) == wanted).unwrap_or(NIL)
}
extern "C-unwind" fn k_for_window(_: Id, _: Sel, w: Id) -> Id {
    of_window(w)
}
extern "C-unwind" fn k_has_edited(this: Id, _: Sel) -> bool {
    list(send(this, "documents", &[])).into_iter().any(edited)
}

fn show(c: Id, d: Id, display: bool) {
    send(c, "addDocument:", &[d as usize]);
    if display {
        if controllers(d).is_empty() {
            send(d, "makeWindowControllers", &[]);
        }
        send(d, "showWindows", &[]);
    }
}
extern "C-unwind" fn k_new(this: Id, _: Sel, _: Id) {
    let mut error = NIL;
    if send(this, "openUntitledDocumentAndDisplay:error:", &[1, &mut error as *mut Id as usize]).is_null() && !error.is_null() {
        send(this, "presentError:", &[error as usize]);
    }
}
extern "C-unwind" fn k_open_untitled(this: Id, _: Sel, display: bool, error: *mut Id) -> Id {
    let kind = send(this, "defaultType", &[]);
    let d = send(this, "makeUntitledDocumentOfType:error:", &[kind as usize, error as usize]);
    if !d.is_null() {
        show(this, d, display);
    }
    d
}
fn class_for(this: Id, kind: Id) -> Id {
    let c = send(this, "documentClassForType:", &[kind as usize]);
    if c.is_null() { class("NSDocument") } else { c }
}
extern "C-unwind" fn k_make_untitled(this: Id, _: Sel, kind: Id, error: *mut Id) -> Id {
    objc_autorelease(send(send(class_for(this, kind), "alloc", &[]), "initWithType:error:", &[kind as usize, error as usize]))
}
fn known_kind(this: Id, kind: Id, error: *mut Id) -> bool {
    let known = !send(this, "documentClassForType:", &[kind as usize]).is_null();
    if !known {
        let name = string(send(this, "displayNameForType:", &[kind as usize])).unwrap_or_default();
        give(error, error_of(256, &format!("This app cannot open files of this kind ({name}).")));
    }
    known
}
extern "C-unwind" fn k_make(this: Id, _: Sel, url: Id, kind: Id, error: *mut Id) -> Id {
    if !known_kind(this, kind, error) {
        return NIL;
    }
    objc_autorelease(send(send(class_for(this, kind), "alloc", &[]), "initWithContentsOfURL:ofType:error:", &[url as usize, kind as usize, error as usize]))
}
extern "C-unwind" fn k_make_other(this: Id, _: Sel, url: Id, contents: Id, kind: Id, error: *mut Id) -> Id {
    if !known_kind(this, kind, error) {
        return NIL;
    }
    objc_autorelease(send(send(class_for(this, kind), "alloc", &[]), "initForURL:withContentsOfURL:ofType:error:", &[url as usize, contents as usize, kind as usize, error as usize]))
}
extern "C-unwind" fn k_open_url(this: Id, _: Sel, url: Id, display: bool, done: Id) {
    let there = send(this, "documentForURL:", &[url as usize]);
    if !there.is_null() {
        if display {
            show(this, there, true);
        }
        call(done, &[there as u64, 1, 0]);
        return;
    }
    let mut error = NIL;
    let e = &mut error as *mut Id as usize;
    let kind = send(this, "typeForContentsOfURL:error:", &[url as usize, e]);
    let d = if kind.is_null() { NIL } else { send(this, "makeDocumentWithContentsOfURL:ofType:error:", &[url as usize, kind as usize, e]) };
    if std::env::var_os("OBUNTU_MAC_TRACE_APP").is_some() {
        eprintln!("[appkit] opening {:?} as {:?}: {d:p}, error {error:p}", path_of(url), string(kind));
    }
    if !d.is_null() {
        show(this, d, display);
        send(this, "noteNewRecentDocument:", &[d as usize]);
    } else if error.is_null() {
        error = error_of(256, "The document could not be opened.");
    }
    call(done, &[d as u64, 0, if d.is_null() { error as u64 } else { 0 }]);
}
/// The older one, which gives the document at once.
extern "C-unwind" fn k_open_url_now(this: Id, _: Sel, url: Id, display: bool, out: *mut Id) -> Id {
    let got = Arc::new(Mutex::new((Held::default(), Held::default())));
    let own = got.clone();
    let block = Held::owned(host_block(3, move |a| *own.lock().unwrap_or_else(|e| e.into_inner()) = (Held::new(a[0] as Id), Held::new(a[2] as Id))));
    send(this, "openDocumentWithContentsOfURL:display:completionHandler:", &[url as usize, display as usize, block.get() as usize]);
    let g = got.lock().unwrap_or_else(|e| e.into_inner());
    if g.0.get().is_null() {
        give(out, g.1.get());
    }
    g.0.get()
}
extern "C-unwind" fn k_reopen(this: Id, _: Sel, url: Id, contents: Id, display: bool, done: Id) {
    let mut error = NIL;
    let e = &mut error as *mut Id as usize;
    let kind = send(this, "typeForContentsOfURL:error:", &[contents as usize, e]);
    let d = if kind.is_null() { NIL } else { send(this, "makeDocumentForURL:withContentsOfURL:ofType:error:", &[url as usize, contents as usize, kind as usize, e]) };
    if !d.is_null() {
        show(this, d, display);
    }
    call(done, &[d as u64, 0, if d.is_null() { error as u64 } else { 0 }]);
}
extern "C-unwind" fn k_duplicate(this: Id, _: Sel, url: Id, _copying: bool, name: Id, error: *mut Id) -> Id {
    let kind = send(this, "typeForContentsOfURL:error:", &[url as usize, error as usize]);
    let d = if kind.is_null() { NIL } else { send(this, "makeDocumentWithContentsOfURL:ofType:error:", &[url as usize, kind as usize, error as usize]) };
    if !d.is_null() {
        send(d, "setFileURL:", &[0]);
        send(d, "setFileModificationDate:", &[0]);
        send(d, "setDisplayName:", &[name as usize]);
        send(d, "updateChangeCount:", &[READ_OTHER]);
        show(this, d, true);
    }
    d
}
/// Opens files one after another, and says what went wrong with each that would not.
pub(crate) fn open_all(urls: Vec<Id>) {
    let c = shared();
    for u in urls {
        let block = once_block_3(move |d, error| {
            if d == 0 && error != 0 {
                send(shared(), "presentError:", &[error as usize]);
            }
        });
        send(c, "openDocumentWithContentsOfURL:display:completionHandler:", &[u as usize, 1, block.get() as usize]);
    }
}
fn once_block_3(f: impl Fn(u64, u64) + Send + Sync + 'static) -> Held {
    Held::owned(host_block(3, move |a| f(a[0], a[2])))
}
extern "C-unwind" fn k_open(this: Id, _: Sel, _: Id) {
    let block = once_block(move |urls| {
        let urls: Vec<Id> = list(urls as Id);
        open_all(urls);
    });
    send(this, "beginOpenPanelWithCompletionHandler:", &[block.get() as usize]);
}
extern "C-unwind" fn k_panel(this: Id, _: Sel, done: Id) {
    let p = send(class("NSOpenPanel"), "openPanel", &[]);
    send(p, "setAllowsMultipleSelection:", &[1]);
    let folder = send(this, "currentDirectory", &[]);
    if !folder.is_null() {
        send(p, "setDirectoryURL:", &[send(class("NSURL"), "fileURLWithPath:isDirectory:", &[folder as usize, 1]) as usize]);
    }
    let kinds = once(doc_types().iter().flat_map(DocType::names).collect());
    let (shown, then) = (Held::new(p), keep_block(done));
    let block = once_block(move |code| {
        let urls = if code == 1 { send(shown.get(), "URLs", &[]) } else { NIL };
        call(then.get(), &[urls as u64]);
    });
    send(this, "beginOpenPanel:forTypes:completionHandler:", &[p as usize, texts(kinds) as usize, block.get() as usize]);
}
fn allow(panel: Id, kinds: Id) {
    let kinds: Vec<String> = list(kinds).into_iter().filter_map(string).collect();
    if kinds.is_empty() {
        return;
    }
    let types: Vec<Id> = kinds.iter().map(|k| uttypes::uttype(k)).filter(|t| !t.is_null()).collect();
    if types.len() == kinds.len() {
        send(panel, "setAllowedContentTypes:", &[array(types) as usize]);
    } else {
        send(panel, "setAllowedFileTypes:", &[texts(once(kinds.iter().flat_map(|k| endings_of(k).unwrap_or_default()).collect())) as usize]);
    }
}
extern "C-unwind" fn k_panel_for(_: Id, _: Sel, panel: Id, kinds: Id, done: Id) {
    allow(panel, kinds);
    send(panel, "beginWithCompletionHandler:", &[done as usize]);
}
extern "C-unwind" fn k_panel_run(_: Id, _: Sel, panel: Id, kinds: Id) -> isize {
    allow(panel, kinds);
    send(panel, "runModal", &[]) as isize
}
extern "C-unwind" fn k_save_all(this: Id, _: Sel, _: Id) {
    for d in list(send(this, "documents", &[])).into_iter().filter(|&d| edited(d)) {
        send(d, "saveDocument:", &[0]);
    }
}

// ---------------------------------------------------------------- Closing them all

fn close_next(c: Held, mut left: VecDeque<Held>, then: Then) {
    let Some(d) = left.pop_front() else { return then(true) };
    let kept = d.clone();
    let [delegate, sel, context] = asking(move |yes| {
        if !yes {
            return then(false);
        }
        send(kept.get(), "close", &[]);
        close_next(c, left, then);
    });
    send(d.get(), "canCloseDocumentWithDelegate:shouldCloseSelector:contextInfo:", &[delegate, sel, context]);
}
extern "C-unwind" fn k_close_all(this: Id, _: Sel, delegate: Id, sel: Sel, context: usize) {
    let (kept, asker) = (Held::new(this), Asker::new(delegate, sel, context));
    let all = list(send(this, "documents", &[])).into_iter().map(Held::new).collect();
    let about = kept.clone();
    close_next(kept, all, Box::new(move |yes| asker.tell(about.get(), yes)));
}
extern "C-unwind" fn k_review(this: Id, _: Sel, title: Id, may_stop: bool, delegate: Id, sel: Sel, context: usize) {
    let changed = list(send(this, "documents", &[])).into_iter().filter(|&d| edited(d)).count();
    let asker = Asker::new(delegate, sel, context);
    if changed == 0 {
        return asker.tell(this, true);
    }
    let kept = Held::new(this);
    let close = move |asker: Asker| {
        send(kept.get(), "closeAllDocumentsWithDelegate:didCloseAllSelector:contextInfo:", &asking({
            let about = kept.clone();
            move |yes| asker.tell(about.get(), yes)
        }));
    };
    if changed == 1 {
        return close(asker);
    }
    let words = string(title).unwrap_or_else(|| format!("{changed} documents have changes that are not saved. Do you want to look at them one by one?"));
    let buttons: &[&str] = if may_stop { &["Review Changes…", "Cancel", "Discard Changes"] } else { &["Review Changes…", "Discard Changes"] };
    let about = Held::new(this);
    ask(NIL, &words, "If you do not, all your changes will be lost.", buttons, move |b| match (b, may_stop) {
        (0, _) => close(asker),
        (1, true) => asker.tell(about.get(), false),
        _ => asker.tell(about.get(), true),
    });
}
/// The app was asked to quit: whether it may at once. Otherwise it is asked about what has
/// changed, and told to quit again if it still may.
pub(crate) fn may_quit() -> bool {
    static ASKED: AtomicBool = AtomicBool::new(false);
    static AGREED: AtomicBool = AtomicBool::new(false);
    let c = SHARED.load(SeqCst) as Id;
    if AGREED.load(SeqCst) || c.is_null() || !asks(c, "hasEditedDocuments", &[]) {
        return true;
    }
    if ASKED.swap(true, SeqCst) {
        return false;
    }
    trace(format_args!("asked to quit with changes"));
    let [delegate, sel, context] = asking(|yes| {
        trace(format_args!("may quit: {yes}"));
        ASKED.store(false, SeqCst);
        if yes {
            AGREED.store(true, SeqCst);
            send(app(), "terminate:", &[0]);
            // The app itself may still have said no.
            AGREED.store(false, SeqCst);
        }
    });
    send_all(c, "reviewUnsavedDocumentsWithAlertTitle:cancellable:delegate:didReviewAllSelector:contextInfo:", &[0, 1, delegate, sel, context]);
    false
}

// ---------------------------------------------------------------- Kinds of files

extern "C-unwind" fn k_default(_: Id, _: Sel) -> Id {
    let all = doc_types();
    all.iter().find(|t| t.edits).or(all.first()).and_then(|t| t.names().into_iter().next()).map_or(NIL, |n| text(&n))
}
extern "C-unwind" fn k_class_for(_: Id, _: Sel, kind: Id) -> Id {
    let (kind, all) = (string(kind).unwrap_or_default(), doc_types());
    let exact = all.iter().find(|t| t.name == kind || t.types.iter().any(|x| x.eq_ignore_ascii_case(&kind)));
    exact.or_else(|| all.iter().find(|t| t.takes(&kind))).map_or(NIL, |t| resolve_class_by_name(&t.class) as Id)
}
extern "C-unwind" fn k_class_names(_: Id, _: Sel) -> Id {
    texts(once(doc_types().into_iter().map(|t| t.class).collect()))
}
extern "C-unwind" fn k_name_for(_: Id, _: Sel, kind: Id) -> Id {
    let k = string(kind).unwrap_or_default();
    if doc_types().iter().any(|t| t.name == k) {
        return kind;
    }
    let said = send(uttypes::uttype(&k), "localizedDescription", &[]);
    if said.is_null() { kind } else { said }
}
extern "C-unwind" fn k_type_at(_: Id, _: Sel, url: Id, error: *mut Id) -> Id {
    let Some(path) = path_of(url) else {
        give(error, error_of(262, "Only files can be opened."));
        return NIL;
    };
    let path = std::fs::canonicalize(&path).unwrap_or(path);
    if let Err(e) = path.metadata() {
        give(error, problem(&e, Some(&path.to_string_lossy()), false));
        return NIL;
    }
    let ending = path.extension().map(|e| e.to_string_lossy().into_owned()).unwrap_or_default();
    // Apps that name no types go by the endings they list.
    let by_ending = doc_types().into_iter().find(|t| t.types.is_empty() && t.endings.iter().any(|e| e.eq_ignore_ascii_case(&ending)));
    if let Some(t) = by_ending {
        return text(&t.name);
    }
    let kind = uttypes::of_file(&path).unwrap_or("public.data".into());
    // A file whose name says nothing may still be text.
    let kind = if kind == "public.data" && looks_like_text(&path) { "public.plain-text".into() } else { kind };
    text(&kind)
}
fn looks_like_text(p: &Path) -> bool {
    use std::io::Read;
    let mut b = [0u8; 4096];
    let Ok(n) = std::fs::File::open(p).and_then(|mut f| f.read(&mut b)) else { return false };
    let whole = match std::str::from_utf8(&b[..n]) {
        Ok(_) => true,
        // The last letter may be cut in two.
        Err(e) => n == b.len() && e.error_len().is_none(),
    };
    whole && !b[..n].contains(&0)
}
extern "C-unwind" fn k_endings(_: Id, _: Sel, kind: Id) -> Id {
    texts(endings_of(&string(kind).unwrap_or_default()).unwrap_or_default())
}

// ---------------------------------------------------------------- The files used last

const RECENT: &str = "NSRecentDocumentURLs";
fn recents() -> Vec<String> {
    list(send(defaults(), "arrayForKey:", &[text(RECENT) as usize])).into_iter().filter_map(string).collect()
}
fn set_recents(all: Vec<String>) {
    send(defaults(), "setObject:forKey:", &[texts(all) as usize, text(RECENT) as usize]);
    fill_recent_menu();
}
extern "C-unwind" fn k_recents(_: Id, _: Sel) -> Id {
    let urls = recents().iter().map(|u| send(class("NSURL"), "URLWithString:", &[text(u) as usize])).filter(|u| !u.is_null() && path_of(*u).is_none_or(|p| p.exists())).collect();
    array(urls)
}
extern "C-unwind" fn k_most_recents(_: Id, _: Sel) -> usize {
    10
}
extern "C-unwind" fn k_note(this: Id, _: Sel, d: Id) {
    let url = url_of(d);
    if !url.is_null() {
        send(this, "noteNewRecentDocumentURL:", &[url as usize]);
    }
}
extern "C-unwind" fn k_note_url(this: Id, _: Sel, url: Id) {
    let Some(u) = string(send(url, "absoluteString", &[])) else { return };
    let mut all = recents();
    all.retain(|a| *a != u);
    all.insert(0, u);
    all.truncate(send(this, "maximumRecentDocumentCount", &[]) as usize);
    set_recents(all);
}
extern "C-unwind" fn k_clear_recents(_: Id, _: Sel, _: Id) {
    set_recents(Vec::new());
}
extern "C-unwind" fn k_open_recent(_: Id, _: Sel, item: Id) {
    let url = send(item, "representedObject", &[]);
    // An app without documents of this kind opens the file itself.
    if !tell_app(&[url]) {
        open_all(vec![url]);
    }
}
const OPEN_RECENT: &str = "obuntuOpenRecentDocument:";
/// Puts the files used last in the menu that has the item to clear them.
pub(crate) fn fill_recent_menu() {
    fn find(menu: Id) -> Id {
        for i in list(send(menu, "itemArray", &[])) {
            if action_of(i) == "clearRecentDocuments:" {
                return menu;
            }
            let sub = send(i, "submenu", &[]);
            let there = if sub.is_null() { NIL } else { find(sub) };
            if !there.is_null() {
                return there;
            }
        }
        NIL
    }
    let bar = send(app(), "mainMenu", &[]);
    let menu = if bar.is_null() { NIL } else { find(bar) };
    if menu.is_null() {
        return;
    }
    for i in list(send(menu, "itemArray", &[])).into_iter().filter(|&i| action_of(i) == OPEN_RECENT || send(i, "tag", &[]) as isize == LINE) {
        send(menu, "removeItem:", &[i as usize]);
    }
    const LINE: isize = -7_301;
    let c = shared();
    let urls = list(send(c, "recentDocumentURLs", &[]));
    for (n, &u) in urls.iter().enumerate() {
        let i = objc_autorelease(send(send(class("NSMenuItem"), "alloc", &[]), "initWithTitle:action:keyEquivalent:", &[send(u, "lastPathComponent", &[]) as usize, intern_sel(OPEN_RECENT) as usize, text("") as usize]));
        send(i, "setTarget:", &[c as usize]);
        send(i, "setRepresentedObject:", &[u as usize]);
        send(menu, "insertItem:atIndex:", &[i as usize, n]);
    }
    if !urls.is_empty() {
        let line = send(class("NSMenuItem"), "separatorItem", &[]);
        send(line, "setTag:", &[LINE as usize]);
        send(menu, "insertItem:atIndex:", &[line as usize, urls.len()]);
    }
}
extern "C-unwind" fn k_validate(this: Id, _: Sel, item: Id) -> bool {
    match action_of(item).as_str() {
        "saveAllDocuments:" => asks(this, "hasEditedDocuments", &[]),
        "clearRecentDocuments:" => !recents().is_empty(),
        _ => true,
    }
}

// ---------------------------------------------------------------- Files and links given to the app

static GIVEN: Mutex<Vec<String>> = Mutex::new(Vec::new());
/// Files and links the app was started with, to be opened once it is up.
pub fn open_at_start(what: Vec<String>) {
    GIVEN.lock().unwrap_or_else(|e| e.into_inner()).extend(what);
}
/// Gives files to the app's delegate, in the newest way it knows. Whether it took them.
fn tell_app(urls: &[Id]) -> bool {
    let (app, d) = (app(), send(app(), "delegate", &[]));
    let paths = || -> Vec<Id> { urls.iter().filter_map(|&u| path_of(u)).map(|p| text(&p.to_string_lossy())).collect() };
    let held = |v: Vec<Id>| array(v) as usize;
    if responds(d, "application:openURLs:") {
        send(d, "application:openURLs:", &[app as usize, held(urls.to_vec())]);
        return true;
    }
    if paths().is_empty() {
        return false;
    }
    if responds(d, "application:openFiles:") {
        send(d, "application:openFiles:", &[app as usize, held(paths())]);
        return true;
    }
    responds(d, "application:openFile:") && paths().into_iter().fold(true, |all, p| asks(d, "application:openFile:", &[app as usize, p as usize]) && all)
}
/// Opens what the app was started with. Whether there was anything.
pub(crate) fn open_given() -> bool {
    let given = std::mem::take(&mut *GIVEN.lock().unwrap_or_else(|e| e.into_inner()));
    let (mut files, mut links) = (Vec::new(), Vec::new());
    for g in &given {
        if g.contains("://") && !g.starts_with("file://") {
            links.push(send(class("NSURL"), "URLWithString:", &[text(g) as usize]));
        } else if g.starts_with("file://") {
            files.push(send(class("NSURL"), "URLWithString:", &[text(g) as usize]));
        } else {
            files.push(url_at(Path::new(g)));
        }
    }
    files.retain(|f| !f.is_null());
    links.retain(|f| !f.is_null());
    for &l in &links {
        const GET_URL: u32 = u32::from_be_bytes(*b"GURL");
        let words = string(send(l, "absoluteString", &[])).unwrap_or_default();
        // An app that asked for the event is given it, even if it knows the newer way too.
        let event = obuntu_abi_foundation::apple_descriptor::event_about(GET_URL, GET_URL, &words);
        if !obuntu_abi_foundation::extras::deliver_apple_event(GET_URL, GET_URL, event) {
            tell_app(&[l]);
        }
    }
    if !files.is_empty() && !tell_app(&files) && !controller().is_null() {
        open_all(files.clone());
    }
    !given.is_empty()
}
/// Documents in the order of their windows.
extern "C-unwind" fn a_ordered(this: Id, _: Sel) -> Id {
    let mut all: Vec<Id> = Vec::new();
    for w in list(send(this, "orderedWindows", &[])) {
        let d = of_window(w);
        if !d.is_null() && !all.contains(&d) {
            all.push(d);
        }
    }
    array(all)
}

pub(crate) fn register() {
    use obuntu_abi_foundation::payload::override_method;
    let answer = define::<()>(ANSWER, "NSObject");
    methods(answer, &[(ANSWERED, answered as P)]);

    let d = define::<Doc>("NSDocument", "NSObject");
    class_methods(d, &[
        ("autosavesInPlace", c_no as P), ("preservesVersions", c_as_autosaves as P), ("autosavesDrafts", c_as_autosaves as P), ("canConcurrentlyReadDocumentsOfType:", c_no_for as P), ("usesUbiquitousStorage", c_no as P),
        ("readableTypes", c_readable as P), ("writableTypes", c_writable as P), ("isNativeType:", c_native as P), ("defaultDraftName", c_draft_name as P),
    ]);
    methods(d, &[
        ("init", d_init as P), ("initWithType:error:", d_init_type as P), ("initWithContentsOfURL:ofType:error:", d_init_contents as P), ("initForURL:withContentsOfURL:ofType:error:", d_init_other as P),
        ("fileURL", d_url as P), ("setFileURL:", d_set_url as P), ("fileType", d_kind as P), ("setFileType:", d_set_kind as P), ("displayName", d_name as P), ("setDisplayName:", d_set_name as P),
        ("fileModificationDate", d_date as P), ("setFileModificationDate:", d_set_date as P), ("autosavedContentsFileURL", d_autosaved_url as P), ("setAutosavedContentsFileURL:", d_set_autosaved_url as P), ("isDraft", d_draft as P), ("setDraft:", d_set_draft as P),
        ("windowControllers", d_controllers as P), ("addWindowController:", d_add_controller as P), ("removeWindowController:", d_remove_controller as P), ("makeWindowControllers", d_make_controllers as P), ("showWindows", d_show as P), ("windowForSheet", d_window_for_sheet as P),
        ("windowControllerWillLoadNib:", for_subclasses as P), ("windowControllerDidLoadNib:", for_subclasses as P),
        ("isDocumentEdited", d_edited as P), ("hasUnautosavedChanges", d_unautosaved as P), ("updateChangeCount:", d_change as P), ("changeCountTokenForSaveOperation:", d_token as P), ("updateChangeCountWithToken:forSaveOperation:", d_change_token as P),
        ("undoManager", d_undo as P), ("setUndoManager:", d_set_undo as P), ("hasUndoManager", d_has_undo as P), ("setHasUndoManager:", d_set_has_undo as P),
        ("readFromURL:ofType:error:", d_read_url as P), ("readFromFileWrapper:ofType:error:", d_read_wrapper as P), ("readFromData:ofType:error:", d_read_data as P), ("revertToContentsOfURL:ofType:error:", d_revert_to as P), ("revertDocumentToSaved:", d_revert as P),
        ("dataOfType:error:", d_data as P), ("fileWrapperOfType:error:", d_wrapper as P), ("writeToURL:ofType:error:", d_write as P), ("writeToURL:ofType:forSaveOperation:originalContentsURL:error:", d_write_for as P),
        ("fileAttributesToWriteToURL:ofType:forSaveOperation:originalContentsURL:error:", d_attributes as P), ("writeSafelyToURL:ofType:forSaveOperation:error:", d_write_safely as P), ("canAsynchronouslyWriteToURL:ofType:forSaveOperation:", d_may_write_aside as P),
        ("unblockUserInteraction", d_let_go as P), ("saveToURL:ofType:forSaveOperation:completionHandler:", d_save as P), ("saveToURL:ofType:forSaveOperation:delegate:didSaveSelector:contextInfo:", d_save_told as P),
        ("saveDocument:", d_save_menu as P), ("saveDocumentAs:", d_save_as as P), ("saveDocumentTo:", d_save_copy as P), ("saveDocumentWithDelegate:didSaveSelector:contextInfo:", d_save_with as P),
        ("runModalSavePanelForSaveOperation:delegate:didSaveSelector:contextInfo:", d_save_panel as P), ("prepareSavePanel:", d_prepare as P), ("fileTypeFromLastRunSavePanel", d_panel_kind as P), ("writableTypesForSaveOperation:", d_writable as P), ("fileNameExtensionForType:saveOperation:", d_ending as P),
        ("scheduleAutosaving", d_schedule as P), ("obuntuAutosave", d_autosave_now as P), ("autosaveWithImplicitCancellability:completionHandler:", d_autosave as P), ("autosaveDocumentWithDelegate:didAutosaveSelector:contextInfo:", d_autosave_told as P),
        ("autosavingFileType", d_kind_for_autosave as P), ("checkAutosavingSafetyAndReturnError:", d_yes_error as P), ("autosavingIsImplicitlyCancellable", c_no as P),
        ("canCloseDocumentWithDelegate:shouldCloseSelector:contextInfo:", d_can_close as P), ("shouldCloseWindowController:delegate:shouldCloseSelector:contextInfo:", d_should_close as P), ("close", d_close as P),
        ("duplicateDocument:", d_duplicate as P), ("duplicateAndReturnError:", d_duplicate_error as P), ("moveDocument:", d_move as P), ("moveToURL:completionHandler:", d_move_to as P), ("renameDocument:", d_rename as P),
        ("isLocked", d_locked as P), ("lockDocument:", d_lock as P), ("unlockDocument:", d_unlock as P),
        ("printInfo", d_print_info as P), ("setPrintInfo:", d_set_print as P), ("printDocument:", d_print_menu as P), ("printDocumentWithSettings:showPrintPanel:delegate:didPrintSelector:contextInfo:", d_print_with as P), ("printOperationWithSettings:error:", d_print_operation as P), ("runPageLayout:", d_page_layout as P),
        ("willPresentError:", as_it_is as P), ("presentError:", present as P), ("presentError:modalForWindow:delegate:didPresentSelector:contextInfo:", present_for as P), ("validateUserInterfaceItem:", d_validate as P),
        ("performActivityWithSynchronousWaiting:usingBlock:", d_activity as P), ("continueActivityUsingBlock:", d_run as P), ("performAsynchronousFileAccessUsingBlock:", d_file_access as P), ("performSynchronousFileAccessUsingBlock:", d_file_access_now as P),
        ("continueAsynchronousWorkOnMainThreadUsingBlock:", d_run_on_main as P), ("windowNibName", none as P),
    ]);
    property(d as *mut _, "keepBackupFile", Kind::Int, None, 0);
    property(d as *mut _, "window", Kind::Assign, None, 0);
    property(d as *mut _, "userActivity", Kind::Strong, None, 0);

    let c = define::<Controller>("NSDocumentController", "NSObject");
    class_methods(c, &[("sharedDocumentController", k_shared as P)]);
    methods(c, &[
        ("init", k_init as P), ("documents", k_documents as P), ("addDocument:", k_add as P), ("removeDocument:", k_remove as P), ("currentDocument", k_current as P), ("currentDirectory", k_folder as P), ("documentForURL:", k_for_url as P), ("documentForWindow:", k_for_window as P), ("hasEditedDocuments", k_has_edited as P),
        ("newDocument:", k_new as P), ("openUntitledDocumentAndDisplay:error:", k_open_untitled as P), ("makeUntitledDocumentOfType:error:", k_make_untitled as P), ("makeDocumentWithContentsOfURL:ofType:error:", k_make as P), ("makeDocumentForURL:withContentsOfURL:ofType:error:", k_make_other as P),
        ("openDocument:", k_open as P), ("openDocumentWithContentsOfURL:display:completionHandler:", k_open_url as P), ("openDocumentWithContentsOfURL:display:error:", k_open_url_now as P), ("reopenDocumentForURL:withContentsOfURL:display:completionHandler:", k_reopen as P),
        ("duplicateDocumentWithContentsOfURL:copying:displayName:error:", k_duplicate as P), ("beginOpenPanelWithCompletionHandler:", k_panel as P), ("beginOpenPanel:forTypes:completionHandler:", k_panel_for as P), ("runModalOpenPanel:forTypes:", k_panel_run as P), ("saveAllDocuments:", k_save_all as P),
        ("closeAllDocumentsWithDelegate:didCloseAllSelector:contextInfo:", k_close_all as P), ("reviewUnsavedDocumentsWithAlertTitle:cancellable:delegate:didReviewAllSelector:contextInfo:", k_review as P),
        ("defaultType", k_default as P), ("documentClassForType:", k_class_for as P), ("documentClassNames", k_class_names as P), ("displayNameForType:", k_name_for as P), ("typeForContentsOfURL:error:", k_type_at as P), ("fileExtensionsFromType:", k_endings as P),
        ("recentDocumentURLs", k_recents as P), ("maximumRecentDocumentCount", k_most_recents as P), ("noteNewRecentDocument:", k_note as P), ("noteNewRecentDocumentURL:", k_note_url as P), ("clearRecentDocuments:", k_clear_recents as P), (OPEN_RECENT, k_open_recent as P),
        ("validateUserInterfaceItem:", k_validate as P), ("willPresentError:", as_it_is as P), ("presentError:", present as P), ("presentError:modalForWindow:delegate:didPresentSelector:contextInfo:", present_for as P),
    ]);
    property(c as *mut _, "autosavingDelay", Kind::Real, None, 0);

    let wc = class("NSWindowController");
    methods(wc, &[("synchronizeWindowTitleWithDocumentName", wc_title as P), ("windowTitleForDocumentDisplayName:", wc_title_for as P), ("setDocumentEdited:", wc_edited as P)]);
    for (key, usual) in [("shouldCloseDocument", 0), ("shouldCascadeWindows", 1)] {
        props::property(wc as *mut _, key, Kind::Int, None, usual);
    }
    override_method(class("NSApplication") as *mut _, "orderedDocuments", a_ordered as P);
}
extern "C-unwind" fn d_kind_for_autosave(this: Id, _: Sel) -> Id {
    send(this, "fileType", &[])
}
extern "C-unwind" fn none(_: Id, _: Sel) -> Id {
    NIL
}

#[cfg(test)]
mod tests {
    use super::*;
    use obuntu_abi_foundation::payload::subclass;

    // A document whose contents are the text kept under `body`.
    extern "C-unwind" fn data(this: Id, _: Sel, _: Id, _: *mut Id) -> Id {
        let s = string(props::load(this, "body") as Id).unwrap_or_default();
        objc_autorelease(obuntu_abi_foundation::values::nsdata_from_bytes(s.as_bytes()))
    }
    extern "C-unwind" fn read(this: Id, _: Sel, data: Id, _: Id, _: *mut Id) -> bool {
        let b = obuntu_abi_foundation::values::nsdata_to_vec(data).unwrap_or_default();
        set_body(this, std::ptr::null(), text(&String::from_utf8_lossy(&b)));
        true
    }
    extern "C-unwind" fn set_body(this: Id, _: Sel, s: Id) {
        props::store(this, "body", Kind::Copy, s as u64);
    }
    extern "C-unwind" fn yes_aside(_: Id, _: Sel, _: Id, _: Id, _: usize) -> bool {
        true
    }
    fn note_class(name: &str) -> Id {
        crate::init_appkit_classes();
        let c = subclass(name, "NSDocument") as Id;
        methods(c, &[("setBody:", set_body as P)]);
        for (s, f) in [("dataOfType:error:", data as P), ("readFromData:ofType:error:", read as P)] {
            obuntu_abi_foundation::payload::override_method(c as *mut _, s, f);
        }
        c
    }
    fn folder(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("obuntu-documents-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }
    fn body(d: Id) -> String {
        string(props::load(d, "body") as Id).unwrap_or_default()
    }
    /// Changes the text as an app does: in a way that can be undone.
    fn write(d: Id, s: &str) {
        let u = send(d, "undoManager", &[]);
        send(u, "setGroupsByEvent:", &[0]);
        send(u, "beginUndoGrouping", &[]);
        send(u, "registerUndoWithTarget:selector:object:", &[d as usize, intern_sel("setBody:") as usize, props::load(d, "body") as usize]);
        send(d, "setBody:", &[text(s) as usize]);
        send(u, "endUndoGrouping", &[]);
    }
    fn save(d: Id, to: &Path, operation: usize) -> bool {
        let ok = Arc::new(AtomicUsize::new(2));
        let own = ok.clone();
        let block = once_block(move |e| own.store((e == 0) as usize, SeqCst));
        send(d, "saveToURL:ofType:forSaveOperation:completionHandler:", &[url_at(to) as usize, text("public.plain-text") as usize, operation, block.get() as usize]);
        assert_ne!(ok.load(SeqCst), 2, "it was told");
        ok.load(SeqCst) == 1
    }

    #[test]
    fn a_document_is_changed_saved_undone_and_reverted() {
        let c = note_class("TestNote");
        let dir = folder("save");
        let d = objc_autorelease(send(send(c, "alloc", &[]), "initWithType:error:", &[text("public.plain-text") as usize, 0]));
        assert!(string(send(d, "displayName", &[])).unwrap().starts_with("Untitled"));
        assert!(!edited(d));
        write(d, "one");
        assert!(edited(d), "an undo step is a change");
        let at = dir.join("note.txt");
        assert!(save(d, &at, SAVE_AS));
        assert_eq!((std::fs::read_to_string(&at).unwrap().as_str(), edited(d), name_of(d).as_str()), ("one", false, "note.txt"));
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1, "nothing is left beside it");

        let u = send(d, "undoManager", &[]);
        write(d, "two");
        send(u, "undo", &[]);
        assert_eq!((body(d).as_str(), edited(d)), ("one", false), "back to what was saved");
        send(u, "undo", &[]);
        assert!(edited(d), "before what was saved");
        write(d, "three");
        assert!(edited(d), "another way: what was saved cannot be undone to");

        // Only its owner may read it, and that stays so.
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&at, std::fs::Permissions::from_mode(0o600)).unwrap();
        assert!(save(d, &at, SAVE) && !edited(d));
        assert_eq!(std::fs::metadata(&at).unwrap().permissions().mode() & 0o777, 0o600);

        std::fs::write(&at, "from elsewhere").unwrap();
        let mut e = NIL;
        write(d, "lost");
        assert!(asks(d, "revertToContentsOfURL:ofType:error:", &[url_of(d) as usize, send(d, "fileType", &[]) as usize, &mut e as *mut Id as usize]));
        assert_eq!((body(d).as_str(), edited(d), asks(u, "canUndo", &[])), ("from elsewhere", false, false));

        assert!(!save(d, &dir.join("no/such/place.txt"), SAVE_TO), "what cannot be written is said");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_document_may_be_written_on_a_thread_of_its_own() {
        let c = note_class("TestNoteAside");
        obuntu_abi_foundation::payload::override_method(c as *mut _, "canAsynchronouslyWriteToURL:ofType:forSaveOperation:", yes_aside as P);
        let dir = folder("aside");
        let d = objc_autorelease(send(c, "new", &[]));
        send(d, "setBody:", &[text("aside") as usize]);
        assert!(save(d, &dir.join("a.txt"), SAVE_AS));
        assert_eq!(std::fs::read_to_string(dir.join("a.txt")).unwrap(), "aside");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn its_windows_carry_its_name_and_close_with_it() {
        extern "C-unwind" fn make_windows(this: Id, _: Sel) {
            let w = crate::window::create_window("", 200, 100);
            let wc = objc_autorelease(send(send(class("NSWindowController"), "alloc", &[]), "initWithWindow:", &[w as usize]));
            send(this, "addWindowController:", &[wc as usize]);
        }
        let c = note_class("TestNoteShown");
        obuntu_abi_foundation::payload::override_method(c as *mut _, "makeWindowControllers", make_windows as P);
        let dir = folder("window");
        std::fs::write(dir.join("seen.txt"), "seen").unwrap();
        let mut e = NIL;
        let url = url_at(&dir.join("seen.txt"));
        let d = objc_autorelease(send(send(c, "alloc", &[]), "initWithContentsOfURL:ofType:error:", &[url as usize, text("public.plain-text") as usize, &mut e as *mut Id as usize]));
        assert_eq!(body(d), "seen");
        show(shared(), d, true);
        assert_eq!(send(shared(), "documentForURL:", &[url as usize]), d);
        let w = window_for(d);
        assert_eq!(string(send(w, "title", &[])).as_deref(), Some("seen.txt"));
        assert_eq!(send(w, "undoManager", &[]), send(d, "undoManager", &[]));
        send(d, "updateChangeCount:", &[DONE]);
        assert!(asks(w, "isDocumentEdited", &[]) && asks(shared(), "hasEditedDocuments", &[]));
        send(d, "updateChangeCount:", &[CLEARED]);
        assert!(!asks(w, "isDocumentEdited", &[]));
        send(w, "performClose:", &[0]);
        assert!(!documents().contains(&d), "it goes with its last window");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn what_a_crashed_app_had_is_kept_elsewhere() {
        let c = note_class("TestNoteKept");
        let dir = folder("kept");
        let d = objc_autorelease(send(c, "new", &[]));
        write(d, "unsaved");
        let kept = dir.join("kept.txt");
        assert!(save(d, &kept, AUTOSAVE_ELSEWHERE));
        assert!(edited(d) && !asks(d, "hasUnautosavedChanges", &[]), "it is not saved, only safe");
        assert!(autosaved().iter().any(|a| Path::new(&a.0) == kept));
        assert!(save(d, &dir.join("real.txt"), SAVE_AS));
        assert!(!kept.exists() && !autosaved().iter().any(|a| Path::new(&a.0) == kept), "once saved it is not needed");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn files_used_last_are_known_newest_first() {
        crate::init_appkit_classes();
        let dir = folder("recent");
        let c = shared();
        for n in ["a", "b", "a"] {
            std::fs::write(dir.join(n), n).unwrap();
            send(c, "noteNewRecentDocumentURL:", &[url_at(&dir.join(n)) as usize]);
        }
        let names: Vec<_> = list(send(c, "recentDocumentURLs", &[])).into_iter().filter(|u| path_of(*u).unwrap().starts_with(&dir)).map(|u| string(send(u, "lastPathComponent", &[])).unwrap()).collect();
        assert_eq!(names, ["a", "b"]);
        assert_eq!(string(send(c, "typeForContentsOfURL:error:", &[url_at(&dir.join("a")) as usize, 0])).as_deref(), Some("public.plain-text"));
        send(c, "clearRecentDocuments:", &[0]);
        assert_eq!(list(send(c, "recentDocumentURLs", &[])).len(), 0);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn pieces_of_work_wait_for_those_before() {
        let c = note_class("TestNoteBusy");
        let d = objc_autorelease(send(c, "new", &[]));
        let (said, ends) = (Arc::new(Mutex::new(Vec::new())), Arc::new(Mutex::new(Held::default())));
        let (own, end) = (said.clone(), ends.clone());
        let first = Held::owned(host_block(1, move |a| {
            own.lock().unwrap().push(1);
            *end.lock().unwrap() = keep_block(a[0] as Id);
        }));
        let own = said.clone();
        let second = Held::owned(host_block(1, move |a| {
            own.lock().unwrap().push(2);
            call(a[0] as Id, &[]);
        }));
        send(d, "performActivityWithSynchronousWaiting:usingBlock:", &[0, first.get() as usize]);
        send(d, "performActivityWithSynchronousWaiting:usingBlock:", &[0, second.get() as usize]);
        assert_eq!(*said.lock().unwrap(), [1]);
        let end = ends.lock().unwrap().clone();
        call(end.get(), &[]);
        assert_eq!(*said.lock().unwrap(), [1, 2]);
    }
}
