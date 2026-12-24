//! Core Printing: `PMPrintSession` and what goes with it.
//!
//! There is one printer, the desktop's dialog, behind which all the real ones are.

use crate::documents::path_of;
use crate::job::{self, Format, Paper, Settings};
use crate::writer;
use obuntu_abi_foundation::support::*;
use obuntu_bridge_desktop::portal::Refused;
use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::OnceLock;

pub const SESSION: &str = "OBPMSession";
pub const SETTINGS: &str = "OBPMSettings";
pub const FORMAT: &str = "OBPMFormat";
const PRINTER: &str = "OBPMPrinter";
const PAPER: &str = "OBPMPaper";

const DONE: i32 = 0;
const BAD_ARGUMENT: i32 = -50;
const BAD_OBJECT: i32 = -30882;
const NO_CONTEXT: i32 = -30879;
const CANCELLED: i32 = 128;
const FAILED: i32 = -30870;

const TO_PRINTER: u16 = 1;
const TO_FILE: u16 = 2;

#[derive(Default)]
struct Printing {
    context: usize,
    page_open: bool,
    /// Where a finished document goes, and what of it.
    to: u16,
    file: Held,
    title: String,
    token: Option<u32>,
    error: i32,
}
#[derive(Default)]
struct Session {
    now: Printing,
}
#[derive(Default)]
pub struct SettingsState {
    pub s: Settings,
    /// `PMDestinationType`, and the file it is.
    to: u16,
    file: Held,
    kind: Held,
    values: Held,
}

fn new<T: 'static>(name: &str, state: T) -> Id {
    objc_retain(make(class(name), state))
}
pub fn new_session() -> Id {
    new(SESSION, Session::default())
}
pub fn new_settings(s: Settings) -> Id {
    new(SETTINGS, SettingsState { s, ..Default::default() })
}
pub fn new_format(f: Format) -> Id {
    new(FORMAT, f)
}
fn give(out: *mut Id, o: Id) -> i32 {
    if out.is_null() {
        obuntu_abi_objc::dispatch::objc_release(o);
        return BAD_ARGUMENT;
    }
    unsafe { *out = o };
    DONE
}
/// Reads or changes one of ours; what is not gives an error.
fn on<T: Default + 'static>(o: Id, name: &str, f: impl FnOnce(&mut T)) -> i32 {
    if !is_a(o, name) {
        return BAD_OBJECT;
    }
    with::<T, _>(o, f);
    DONE
}
fn read<T: Default + 'static, R>(o: Id, name: &str, out: *mut R, f: impl FnOnce(&mut T) -> R) -> i32 {
    if out.is_null() {
        return BAD_ARGUMENT;
    }
    on::<T>(o, name, |t| unsafe { *out = f(t) })
}
pub fn settings(o: Id) -> Settings {
    if is_a(o, SETTINGS) { with::<SettingsState, _>(o, |s| s.s.clone()) } else { Settings::default() }
}
pub fn set_settings(o: Id, new: Settings) {
    on::<SettingsState>(o, SETTINGS, |s| s.s = new);
}
pub fn format(o: Id) -> Format {
    if is_a(o, FORMAT) { with::<Format, _>(o, |f| f.clone()) } else { Format::default() }
}
pub fn set_format(o: Id, new: Format) {
    on::<Format>(o, FORMAT, |f| *f = new);
}
/// Has what is printed go into a file.
pub fn save_to(o: Id, url: Id) {
    let url = Held::new(url);
    on::<SettingsState>(o, SETTINGS, |s| (s.to, s.file) = (if url.get().is_null() { TO_PRINTER } else { TO_FILE }, url));
}

extern "C" fn retain(o: Id) -> i32 {
    if o.is_null() {
        return BAD_ARGUMENT;
    }
    objc_retain(o);
    DONE
}
extern "C" fn release(o: Id) -> i32 {
    if ![SESSION, SETTINGS, FORMAT, PRINTER, PAPER].iter().any(|c| is_a(o, c)) {
        return BAD_OBJECT;
    }
    obuntu_abi_objc::dispatch::objc_release(o);
    DONE
}

// ---------------------------------------------------------------- Settings

extern "C" fn s_create(out: *mut Id) -> i32 {
    give(out, new_settings(Settings::default()))
}
extern "C" fn s_default(_session: Id, o: Id) -> i32 {
    on::<SettingsState>(o, SETTINGS, |s| s.s = Settings::default())
}
extern "C" fn s_valid(_session: Id, o: Id, changed: *mut bool) -> i32 {
    if !changed.is_null() {
        unsafe { *changed = false };
    }
    on::<SettingsState>(o, SETTINGS, |_| ())
}
extern "C" fn s_copy(from: Id, to: Id) -> i32 {
    if !is_a(from, SETTINGS) {
        return BAD_OBJECT;
    }
    let (s, t, file, kind, values) = with::<SettingsState, _>(from, |s| (s.s.clone(), s.to, s.file.clone(), s.kind.clone(), s.values.clone()));
    let values = if values.get().is_null() { values } else { Held::new(objc_autorelease(send(values.get(), "mutableCopy", &[]))) };
    on::<SettingsState>(to, SETTINGS, |x| *x = SettingsState { s, to: t, file, kind, values })
}
extern "C" fn s_set_copies(o: Id, n: u32, _lock: bool) -> i32 {
    on::<SettingsState>(o, SETTINGS, |s| s.s.copies = n.max(1))
}
extern "C" fn s_copies(o: Id, out: *mut u32) -> i32 {
    read::<SettingsState, _>(o, SETTINGS, out, |s| s.s.copies)
}
extern "C" fn s_set_collate(o: Id, on_: bool) -> i32 {
    on::<SettingsState>(o, SETTINGS, |s| s.s.collate = on_)
}
extern "C" fn s_collate(o: Id, out: *mut bool) -> i32 {
    read::<SettingsState, _>(o, SETTINGS, out, |s| s.s.collate)
}
extern "C" fn s_set_duplex(o: Id, n: u32) -> i32 {
    on::<SettingsState>(o, SETTINGS, |s| s.s.duplex = n.clamp(1, 3))
}
extern "C" fn s_duplex(o: Id, out: *mut u32) -> i32 {
    read::<SettingsState, _>(o, SETTINGS, out, |s| s.s.duplex)
}
extern "C" fn s_set_first(o: Id, n: u32, _lock: bool) -> i32 {
    on::<SettingsState>(o, SETTINGS, |s| s.s.first = n.max(1))
}
extern "C" fn s_first(o: Id, out: *mut u32) -> i32 {
    read::<SettingsState, _>(o, SETTINGS, out, |s| s.s.first)
}
extern "C" fn s_set_last(o: Id, n: u32, _lock: bool) -> i32 {
    on::<SettingsState>(o, SETTINGS, |s| s.s.last = n.max(1))
}
extern "C" fn s_last(o: Id, out: *mut u32) -> i32 {
    read::<SettingsState, _>(o, SETTINGS, out, |s| s.s.last)
}
extern "C" fn s_set_range(_o: Id, _least: u32, _most: u32) -> i32 {
    // The pages there are to choose from, which the desktop's dialog does not ask.
    DONE
}
extern "C" fn s_range(o: Id, least: *mut u32, most: *mut u32) -> i32 {
    if least.is_null() || most.is_null() {
        return BAD_ARGUMENT;
    }
    unsafe { (*least, *most) = (1, job::TO_THE_LAST) };
    on::<SettingsState>(o, SETTINGS, |_| ())
}
extern "C" fn s_set_title(o: Id, t: Id) -> i32 {
    let t = string(t).unwrap_or_default();
    on::<SettingsState>(o, SETTINGS, |s| s.s.title = t)
}
extern "C" fn s_title(o: Id, out: *mut Id) -> i32 {
    let t = settings(o).title;
    read::<SettingsState, _>(o, SETTINGS, out, |_| text(&t))
}
extern "C" fn s_set_value(o: Id, key: Id, v: Id, _lock: bool) -> i32 {
    if !is_a(o, SETTINGS) || key.is_null() {
        return BAD_OBJECT;
    }
    let mut all = with::<SettingsState, _>(o, |s| s.values.clone());
    if all.get().is_null() {
        all = Held::new(send(class("NSMutableDictionary"), "dictionary", &[]));
        with::<SettingsState, _>(o, |s| s.values = all.clone());
    }
    if v.is_null() {
        send(all.get(), "removeObjectForKey:", &[key as usize]);
    } else {
        send(all.get(), "setObject:forKey:", &[v as usize, key as usize]);
    }
    // What the desktop has a name of its own for: words and numbers of CUPS.
    if let (Some(k), Some(t)) = (string(key), if v.is_null() { None } else { string(v) }) {
        with::<SettingsState, _>(o, |s| s.s.more.insert(format!("cups-{k}"), t));
    }
    DONE
}
extern "C" fn s_value(o: Id, key: Id, out: *mut Id) -> i32 {
    if !is_a(o, SETTINGS) || out.is_null() {
        return BAD_ARGUMENT;
    }
    let all = with::<SettingsState, _>(o, |s| s.values.clone());
    let v = if all.get().is_null() { NIL } else { send(all.get(), "objectForKey:", &[key as usize]) };
    unsafe { *out = v };
    const NO_KEY: i32 = -30898;
    if v.is_null() { NO_KEY } else { DONE }
}

fn plist(all: Vec<(&str, Id)>) -> Id {
    let t = send(class("NSMutableDictionary"), "dictionary", &[]);
    for (k, v) in all {
        send(t, "setObject:forKey:", &[v as usize, text(k) as usize]);
    }
    const XML: usize = 100;
    send(class("NSPropertyListSerialization"), "dataWithPropertyList:format:options:error:", &[t as usize, XML, 0, 0])
}
fn number(n: f64) -> Id {
    let c = class("NSNumber");
    let sel = obuntu_abi_objc::selector::intern_sel("numberWithDouble:");
    let f = obuntu_abi_objc::runtime::class_getMethodImplementation(obuntu_abi_objc::runtime::object_getClass(c), sel) as usize;
    obuntu_abi_darwin::guest_call::call_c_fp(f, &[c as u64, sel as u64], &[n]) as Id
}
struct Read(Id);
impl Read {
    fn new(d: Id) -> Option<Read> {
        if d.is_null() {
            return None;
        }
        let t = send(class("NSPropertyListSerialization"), "propertyListWithData:options:format:error:", &[d as usize, 0, 0, 0]);
        is_a(t, "NSDictionary").then_some(Read(t))
    }
    fn get(&self, k: &str) -> Id {
        send(self.0, "objectForKey:", &[text(k) as usize])
    }
    fn number(&self, k: &str, usual: f64) -> f64 {
        let v = self.get(k);
        if v.is_null() { usual } else { asks_real(v, "doubleValue") }
    }
}
extern "C" fn s_to_data(o: Id, out: *mut Id, _how: u32) -> i32 {
    if !is_a(o, SETTINGS) || out.is_null() {
        return BAD_ARGUMENT;
    }
    let s = settings(o);
    let n = |v: u32| number(v as f64);
    let d = plist(vec![("copies", n(s.copies)), ("collate", n(s.collate as u32)), ("duplex", n(s.duplex)), ("first", n(s.first)), ("last", n(s.last)), ("title", text(&s.title))]);
    give(out, objc_retain(d))
}
extern "C" fn s_from_data(d: Id, out: *mut Id) -> i32 {
    let Some(r) = Read::new(d) else { return BAD_ARGUMENT };
    let n = |k: &str, usual: u32| r.number(k, usual as f64) as u32;
    let s = Settings { copies: n("copies", 1), collate: n("collate", 1) != 0, duplex: n("duplex", 1), first: n("first", 1), last: n("last", job::TO_THE_LAST), title: string(r.get("title")).unwrap_or_default(), ..Default::default() };
    give(out, new_settings(s))
}

// ---------------------------------------------------------------- Page format and paper

extern "C" fn f_create(out: *mut Id) -> i32 {
    give(out, new_format(Format::default()))
}
extern "C" fn f_create_with(out: *mut Id, paper: Id) -> i32 {
    if !is_a(paper, PAPER) {
        return BAD_OBJECT;
    }
    let paper = with::<Paper, _>(paper, |p| p.clone());
    give(out, new_format(Format { paper, ..Default::default() }))
}
extern "C" fn f_default(_session: Id, o: Id) -> i32 {
    on::<Format>(o, FORMAT, |f| *f = Format::default())
}
extern "C" fn f_valid(_session: Id, o: Id, changed: *mut bool) -> i32 {
    if !changed.is_null() {
        unsafe { *changed = false };
    }
    on::<Format>(o, FORMAT, |_| ())
}
extern "C" fn f_copy(from: Id, to: Id) -> i32 {
    if !is_a(from, FORMAT) {
        return BAD_OBJECT;
    }
    let f = format(from);
    on::<Format>(to, FORMAT, |x| *x = f)
}
extern "C" fn f_set_turn(o: Id, n: u16, _lock: bool) -> i32 {
    on::<Format>(o, FORMAT, |f| f.orientation = n.clamp(1, 4))
}
extern "C" fn f_turn(o: Id, out: *mut u16) -> i32 {
    read::<Format, _>(o, FORMAT, out, |f| f.orientation)
}
extern "C" fn f_set_scale(o: Id, n: f64) -> i32 {
    on::<Format>(o, FORMAT, |f| f.scale = n)
}
extern "C" fn f_scale(o: Id, out: *mut f64) -> i32 {
    read::<Format, _>(o, FORMAT, out, |f| f.scale)
}
/// `PMRect`: top, left, bottom and right.
type Edges = [f64; 4];
/// What can be printed on, whose corner is where all is measured from.
extern "C" fn f_page(o: Id, out: *mut Edges) -> i32 {
    read::<Format, _>(o, FORMAT, out, |f| {
        let ((w, h), [t, l, b, r], s) = (f.size(), f.margins(), 100.0 / f.scale);
        [0.0, 0.0, (h - t - b) * s, (w - l - r) * s]
    })
}
extern "C" fn f_paper_rect(o: Id, out: *mut Edges) -> i32 {
    read::<Format, _>(o, FORMAT, out, |f| {
        let ((w, h), [t, l, _, _], s) = (f.size(), f.margins(), 100.0 / f.scale);
        [-t * s, -l * s, (h - t) * s, (w - l) * s]
    })
}
extern "C" fn f_paper(o: Id, out: *mut Id) -> i32 {
    if out.is_null() || !is_a(o, FORMAT) {
        return BAD_ARGUMENT;
    }
    // The format keeps it.
    let p = make(class(PAPER), format(o).paper);
    obuntu_abi_foundation::props::store(o, "paper", obuntu_abi_foundation::props::Kind::Strong, p as u64);
    unsafe { *out = p };
    DONE
}
extern "C" fn f_to_data(o: Id, out: *mut Id, _how: u32) -> i32 {
    if !is_a(o, FORMAT) || out.is_null() {
        return BAD_ARGUMENT;
    }
    let f = format(o);
    let m = f.paper.margins;
    let d = plist(vec![
        ("name", text(&f.paper.name)),
        ("title", text(&f.paper.title)),
        ("width", number(f.paper.size.0)),
        ("height", number(f.paper.size.1)),
        ("top", number(m[0])),
        ("left", number(m[1])),
        ("bottom", number(m[2])),
        ("right", number(m[3])),
        ("orientation", number(f.orientation as f64)),
        ("scale", number(f.scale)),
    ]);
    give(out, objc_retain(d))
}
extern "C" fn f_from_data(d: Id, out: *mut Id) -> i32 {
    let Some(r) = Read::new(d) else { return BAD_ARGUMENT };
    let usual = Paper::default();
    let margins = ["top", "left", "bottom", "right"].map(|k| r.number(k, 18.0));
    let paper = Paper { name: string(r.get("name")).unwrap_or(usual.name), title: string(r.get("title")).unwrap_or(usual.title), size: (r.number("width", usual.size.0), r.number("height", usual.size.1)), margins };
    give(out, new_format(Format { paper, orientation: (r.number("orientation", 1.0) as u16).clamp(1, 4), scale: r.number("scale", 100.0) }))
}
extern "C" fn p_custom(_printer: Id, id: Id, name: Id, w: f64, h: f64, margins: *const Edges, out: *mut Id) -> i32 {
    if w <= 0.0 || h <= 0.0 {
        return BAD_ARGUMENT;
    }
    let margins = unsafe { margins.as_ref() }.copied().unwrap_or([18.0; 4]);
    give(out, new(PAPER, Paper { name: string(id).unwrap_or_default(), title: string(name).unwrap_or_default(), size: (w, h), margins }))
}
extern "C" fn p_width(o: Id, out: *mut f64) -> i32 {
    read::<Paper, _>(o, PAPER, out, |p| p.size.0)
}
extern "C" fn p_height(o: Id, out: *mut f64) -> i32 {
    read::<Paper, _>(o, PAPER, out, |p| p.size.1)
}
extern "C" fn p_margins(o: Id, out: *mut Edges) -> i32 {
    read::<Paper, _>(o, PAPER, out, |p| p.margins)
}
extern "C" fn p_name(o: Id, out: *mut Id) -> i32 {
    read::<Paper, _>(o, PAPER, out, |p| text(&p.name))
}
extern "C" fn p_title(o: Id, _printer: Id, out: *mut Id) -> i32 {
    read::<Paper, _>(o, PAPER, out, |p| objc_retain(text(&p.title)))
}

// ---------------------------------------------------------------- The printer

const PRINTER_NAME: &str = "Desktop";
fn printer() -> Id {
    static P: OnceLock<usize> = OnceLock::new();
    *P.get_or_init(|| new(PRINTER, 0u8) as usize) as Id
}
extern "C" fn r_by_id(id: Id) -> Id {
    if string(id).as_deref() == Some(PRINTER_NAME) { objc_retain(printer()) } else { NIL }
}
extern "C" fn r_id(o: Id) -> Id {
    if is_a(o, PRINTER) { text(PRINTER_NAME) } else { NIL }
}
extern "C" fn r_papers(o: Id, out: *mut Id) -> i32 {
    if !is_a(o, PRINTER) || out.is_null() {
        return BAD_ARGUMENT;
    }
    // The printer keeps the list.
    static ALL: OnceLock<usize> = OnceLock::new();
    let all = *ALL.get_or_init(|| objc_retain(array(job::papers().into_iter().map(|p| make(class(PAPER), p)).collect())) as usize);
    unsafe { *out = all as Id };
    DONE
}
extern "C" fn r_resolutions(o: Id, out: *mut u32) -> i32 {
    if !is_a(o, PRINTER) || out.is_null() {
        return BAD_ARGUMENT;
    }
    unsafe { *out = 1 };
    DONE
}
const DOTS: f64 = 300.0;
extern "C" fn r_resolution(o: Id, which: u32, out: *mut [f64; 2]) -> i32 {
    if !is_a(o, PRINTER) || out.is_null() || which != 1 {
        return BAD_ARGUMENT;
    }
    unsafe { *out = [DOTS; 2] };
    DONE
}
extern "C" fn r_set_resolution(o: Id, s: Id, dots: *const [f64; 2]) -> i32 {
    let (true, Some(d)) = (is_a(o, PRINTER), unsafe { dots.as_ref() }) else { return BAD_ARGUMENT };
    let n = format!("{}", d[0].round());
    on::<SettingsState>(s, SETTINGS, |s| {
        s.s.more.insert("resolution".into(), n);
    })
}
extern "C" fn r_is_default(o: Id) -> bool {
    is_a(o, PRINTER)
}
extern "C" fn r_all(_server: Id, out: *mut Id) -> i32 {
    give(out, objc_retain(array(vec![printer()])))
}

// ---------------------------------------------------------------- Sessions

extern "C" fn n_create(out: *mut Id) -> i32 {
    give(out, new_session())
}
extern "C" fn n_printer(o: Id, out: *mut Id) -> i32 {
    if !is_a(o, SESSION) || out.is_null() {
        return BAD_ARGUMENT;
    }
    unsafe { *out = printer() };
    DONE
}
extern "C" fn n_set_printer(o: Id, p: Id) -> i32 {
    if is_a(o, SESSION) && is_a(p, PRINTER) { DONE } else { BAD_OBJECT }
}
extern "C" fn n_to(_o: Id, s: Id, out: *mut u16) -> i32 {
    read::<SettingsState, _>(s, SETTINGS, out, |s| if s.to == 0 { TO_PRINTER } else { s.to })
}
extern "C" fn n_set_to(_o: Id, s: Id, to: u16, kind: Id, url: Id) -> i32 {
    let (kind, url) = (Held::new(kind), Held::new(url));
    on::<SettingsState>(s, SETTINGS, |s| (s.to, s.kind, s.file) = (to, kind, url))
}
extern "C" fn n_kind(_o: Id, s: Id, out: *mut Id) -> i32 {
    read::<SettingsState, _>(s, SETTINGS, out, |s| if s.kind.get().is_null() { objc_retain(text("application/pdf")) } else { objc_retain(s.kind.get()) })
}
extern "C" fn n_file(_o: Id, s: Id, out: *mut Id) -> i32 {
    read::<SettingsState, _>(s, SETTINGS, out, |s| if s.file.get().is_null() { NIL } else { objc_retain(s.file.get()) })
}
pub extern "C" fn begin(o: Id, s: Id, f: Id) -> i32 {
    if !is_a(o, SESSION) || !is_a(s, SETTINGS) || !is_a(f, FORMAT) {
        return BAD_OBJECT;
    }
    let (state, to, file) = with::<SettingsState, _>(s, |s| (s.s.clone(), s.to, s.file.clone()));
    // A choice is good for one job.
    with::<SettingsState, _>(s, |s| s.s.token = None);
    let keeper = Weak::new(o);
    let context = writer::create(format(f).size(), Box::new(move |pdf| finish(&keeper, pdf)));
    if context.is_null() {
        return NO_CONTEXT;
    }
    let now = Printing { context: context as usize, page_open: false, to, file, title: state.title, token: state.token, error: DONE };
    on::<Session>(o, SESSION, |x| x.now = now)
}
fn finish(o: &Weak, pdf: Vec<u8>) {
    let o = o.held();
    let Some((to, file, title, token)) = (!o.get().is_null()).then(|| with::<Session, _>(o.get(), |s| (s.now.to, s.now.file.clone(), s.now.title.clone(), s.now.token))) else { return };
    let error = if pdf.is_empty() {
        FAILED
    } else if to == TO_FILE {
        path_of(file.get()).map_or(BAD_ARGUMENT, |p| if std::fs::write(p, &pdf).is_ok() { DONE } else { FAILED })
    } else {
        match in_turn(move || job::print(&title, token, &pdf)) {
            Ok(()) => DONE,
            Err(Refused::ByPerson) => CANCELLED,
            Err(Refused::Failed(e)) => {
                eprintln!("[obuntu-mac-aot] It could not be printed: {e}");
                FAILED
            }
        }
    };
    with::<Session, _>(o.get(), |s| s.now.error = error);
}
/// Does something that waits for the person, while the app goes on as behind a dialog.
pub fn in_turn<R: Send + 'static>(f: impl FnOnce() -> R + Send + 'static) -> R {
    if !obuntu_abi_darwin::runloop::is_main_thread() {
        return f();
    }
    let (tell, hear) = std::sync::mpsc::channel();
    let job = std::sync::Arc::new(std::sync::Mutex::new(Some(f)));
    let own = job.clone();
    let work = move || {
        let f = own.lock().unwrap_or_else(|e| e.into_inner()).take();
        if let Some(f) = f {
            let _ = tell.send(f());
        }
    };
    let _ = obuntu_abi_darwin::gs_tls::spawn_named("print", work);
    loop {
        match hear.try_recv() {
            Ok(r) => return r,
            Err(std::sync::mpsc::TryRecvError::Empty) => obuntu_bridge_appkit::appkit_ext::turn_app(0.05, obuntu_bridge_appkit::appkit_ext::MODAL_MODE),
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                // There was no thread for it.
                let f = job.lock().unwrap_or_else(|e| e.into_inner()).take();
                return f.expect("it was done or is still to do")();
            }
        }
    }
}
pub fn context_of(o: Id) -> *mut c_void {
    if is_a(o, SESSION) { with::<Session, _>(o, |s| s.now.context) as *mut c_void } else { std::ptr::null_mut() }
}
pub extern "C" fn begin_page(o: Id, _format: Id, _frame: *const Edges) -> i32 {
    let c = context_of(o);
    if c.is_null() {
        return NO_CONTEXT;
    }
    writer::begin_page(c);
    on::<Session>(o, SESSION, |s| s.now.page_open = true)
}
extern "C" fn context(o: Id, out: *mut *mut c_void) -> i32 {
    let c = context_of(o);
    if out.is_null() {
        return BAD_ARGUMENT;
    }
    unsafe { *out = c };
    if c.is_null() { NO_CONTEXT } else { DONE }
}
pub extern "C" fn end_page(o: Id) -> i32 {
    let c = context_of(o);
    if c.is_null() {
        return NO_CONTEXT;
    }
    writer::end_page(c);
    on::<Session>(o, SESSION, |s| s.now.page_open = false)
}
pub extern "C" fn end(o: Id) -> i32 {
    let c = context_of(o);
    if c.is_null() {
        return NO_CONTEXT;
    }
    writer::forget(c);
    obuntu_bridge_cg::cg_context_release(c);
    with::<Session, _>(o, |s| {
        s.now.context = 0;
        s.now.error
    })
}
extern "C" fn error(o: Id) -> i32 {
    if is_a(o, SESSION) { with::<Session, _>(o, |s| s.now.error) } else { BAD_OBJECT }
}
extern "C" fn set_error(o: Id, e: i32) -> i32 {
    on::<Session>(o, SESSION, |s| s.now.error = e)
}
/// `PMPrinterPrintWithFile`: prints a PDF that is there.
extern "C" fn print_file(o: Id, s: Id, _format: Id, _kind: Id, url: Id) -> i32 {
    let (true, Some(b)) = (is_a(o, PRINTER), path_of(url).and_then(|p| std::fs::read(p).ok())) else { return BAD_ARGUMENT };
    let s = settings(s);
    match in_turn(move || job::print(&s.title, s.token, &b)) {
        Ok(()) => DONE,
        Err(Refused::ByPerson) => CANCELLED,
        Err(_) => FAILED,
    }
}

pub fn register(syms: &mut HashMap<&'static str, usize>) {
    define::<Session>(SESSION, "NSObject");
    define::<SettingsState>(SETTINGS, "NSObject");
    define::<Format>(FORMAT, "NSObject");
    define::<u8>(PRINTER, "NSObject");
    define::<Paper>(PAPER, "NSObject");
    let functions: &[(&'static str, P)] = &[
        ("_PMRetain", retain as P),
        ("_PMRelease", release as P),
        ("_PMCreatePrintSettings", s_create as P),
        ("_PMSessionDefaultPrintSettings", s_default as P),
        ("_PMSessionValidatePrintSettings", s_valid as P),
        ("_PMCopyPrintSettings", s_copy as P),
        ("_PMSetCopies", s_set_copies as P),
        ("_PMGetCopies", s_copies as P),
        ("_PMSetCollate", s_set_collate as P),
        ("_PMGetCollate", s_collate as P),
        ("_PMSetDuplex", s_set_duplex as P),
        ("_PMGetDuplex", s_duplex as P),
        ("_PMSetFirstPage", s_set_first as P),
        ("_PMGetFirstPage", s_first as P),
        ("_PMSetLastPage", s_set_last as P),
        ("_PMGetLastPage", s_last as P),
        ("_PMSetPageRange", s_set_range as P),
        ("_PMGetPageRange", s_range as P),
        ("_PMPrintSettingsSetJobName", s_set_title as P),
        ("_PMPrintSettingsGetJobName", s_title as P),
        ("_PMPrintSettingsSetValue", s_set_value as P),
        ("_PMPrintSettingsGetValue", s_value as P),
        ("_PMPrintSettingsCreateDataRepresentation", s_to_data as P),
        ("_PMPrintSettingsCreateWithDataRepresentation", s_from_data as P),
        ("_PMCreatePageFormat", f_create as P),
        ("_PMCreatePageFormatWithPMPaper", f_create_with as P),
        ("_PMSessionDefaultPageFormat", f_default as P),
        ("_PMSessionValidatePageFormat", f_valid as P),
        ("_PMCopyPageFormat", f_copy as P),
        ("_PMSetOrientation", f_set_turn as P),
        ("_PMGetOrientation", f_turn as P),
        ("_PMSetScale", f_set_scale as P),
        ("_PMGetScale", f_scale as P),
        ("_PMGetAdjustedPageRect", f_page as P),
        ("_PMGetAdjustedPaperRect", f_paper_rect as P),
        ("_PMGetPageFormatPaper", f_paper as P),
        ("_PMPageFormatCreateDataRepresentation", f_to_data as P),
        ("_PMPageFormatCreateWithDataRepresentation", f_from_data as P),
        ("_PMPaperCreateCustom", p_custom as P),
        ("_PMPaperGetWidth", p_width as P),
        ("_PMPaperGetHeight", p_height as P),
        ("_PMPaperGetMargins", p_margins as P),
        ("_PMPaperGetPPDPaperName", p_name as P),
        ("_PMPaperGetID", p_name as P),
        ("_PMPaperCreateLocalizedName", p_title as P),
        ("_PMServerCreatePrinterList", r_all as P),
        ("_PMPrinterCreateFromPrinterID", r_by_id as P),
        ("_PMPrinterGetID", r_id as P),
        ("_PMPrinterGetName", r_id as P),
        ("_PMPrinterGetPaperList", r_papers as P),
        ("_PMPrinterGetPrinterResolutionCount", r_resolutions as P),
        ("_PMPrinterGetIndexedPrinterResolution", r_resolution as P),
        ("_PMPrinterSetOutputResolution", r_set_resolution as P),
        ("_PMPrinterIsDefault", r_is_default as P),
        ("_PMPrinterPrintWithFile", print_file as P),
        ("_PMCreateSession", n_create as P),
        ("_PMSessionGetCurrentPrinter", n_printer as P),
        ("_PMSessionSetCurrentPMPrinter", n_set_printer as P),
        ("_PMSessionGetDestinationType", n_to as P),
        ("_PMSessionSetDestination", n_set_to as P),
        ("_PMSessionCopyDestinationFormat", n_kind as P),
        ("_PMSessionCopyDestinationLocation", n_file as P),
        ("_PMSessionBeginCGDocumentNoDialog", begin as P),
        ("_PMSessionBeginPageNoDialog", begin_page as P),
        ("_PMSessionGetCGGraphicsContext", context as P),
        ("_PMSessionEndPageNoDialog", end_page as P),
        ("_PMSessionEndDocumentNoDialog", end as P),
        ("_PMSessionError", error as P),
        ("_PMSessionSetError", set_error as P),
    ];
    syms.extend(functions.iter().map(|&(n, f)| (n, f as usize)));
}
