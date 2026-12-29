//! `NSPrintInfo`, `NSPrintPanel`, `NSPrintOperation`, `NSPrinter`, `NSPageLayout`, and what
//! views have for paper.
//!
//! Not provided: an app's own additions to the dialog, which is the desktop's.

use crate::carbon::{self, in_turn};
use crate::documents::data;
use crate::job::{self, Format, Settings, TO_THE_LAST};
use crate::writer;
use obuntu_abi_darwin::guest_call::call_c_for_four;
use obuntu_abi_foundation::props::{define_class, load, load_or, properties, property, store, Kind};
use obuntu_abi_foundation::support::*;
use obuntu_abi_objc::runtime::{class_getMethodImplementation, object_getClass};
use obuntu_abi_objc::selector::intern_sel;
use obuntu_bridge_cg::{CGContext, CGPoint, CGRect, CGSize};
use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::{Arc, Mutex, OnceLock};

const OK: isize = 1;
const CANCEL: isize = 0;
const SAVE: &str = "NSPrintSaveJob";
const SPOOL: &str = "NSPrintSpoolJob";
const WHERE: &str = "NSPrintJobSavingURL";

fn get(o: Id, k: &'static str) -> Id {
    load(o, k) as Id
}
fn keep(o: Id, k: &'static str, v: Id) {
    store(o, k, Kind::Strong, v as u64);
}
fn real(o: Id, k: &'static str, usual: f64) -> f64 {
    f64::from_bits(load_or(o, k, usual.to_bits()))
}
fn method(o: Id, m: &str) -> (usize, u64) {
    let s = intern_sel(m);
    (class_getMethodImplementation(object_getClass(o), s) as usize, s as u64)
}
fn rect_of(o: Id, m: &str) -> CGRect {
    let (f, s) = method(o, m);
    let [x, y, w, h] = call_c_for_four(f, &[o as u64, s]);
    CGRect::new(x, y, w, h)
}

// ---------------------------------------------------------------- NSPrintInfo

fn new_info() -> Id {
    objc_autorelease(send(class("NSPrintInfo"), "new", &[]))
}
/// The parts of one, made when they are first asked for.
fn part(info: Id, k: &'static str, new: impl FnOnce() -> Id) -> Id {
    if get(info, k).is_null() {
        let o = new();
        keep(info, k, o);
        obuntu_abi_objc::dispatch::objc_release(o);
    }
    get(info, k)
}
extern "C-unwind" fn i_session(this: Id, _: Sel) -> Id {
    part(this, "session", carbon::new_session)
}
extern "C-unwind" fn i_settings(this: Id, _: Sel) -> Id {
    part(this, "settings", || carbon::new_settings(Settings::default()))
}
extern "C-unwind" fn i_format(this: Id, _: Sel) -> Id {
    part(this, "format", || carbon::new_format(Format::default()))
}
extern "C-unwind" fn nothing(_: Id, _: Sel) {
    // An info and its parts are the same thing here, so neither has to be told.
}
extern "C-unwind" fn i_shared(_: Id, _: Sel) -> Id {
    static S: OnceLock<usize> = OnceLock::new();
    *S.get_or_init(|| objc_retain(new_info()) as usize) as Id
}
extern "C-unwind" fn i_set_shared(_: Id, _: Sel, _info: Id) {}
extern "C-unwind" fn i_dictionary(this: Id, _: Sel) -> Id {
    part(this, "attributes", || send(class("NSMutableDictionary"), "new", &[]))
}
extern "C-unwind" fn i_init(this: Id, _: Sel, all: Id) -> Id {
    if !all.is_null() {
        send(i_dictionary(this, std::ptr::null()), "addEntriesFromDictionary:", &[all as usize]);
    }
    this
}
extern "C-unwind" fn i_copy(this: Id, _: Sel, _: usize) -> Id {
    let new = send(class("NSPrintInfo"), "new", &[]);
    let (s, f) = (carbon::new_settings(settings(this)), carbon::new_format(format(this)));
    keep(new, "settings", s);
    keep(new, "format", f);
    [s, f].into_iter().for_each(|o| obuntu_abi_objc::dispatch::objc_release(o));
    i_init(new, std::ptr::null(), i_dictionary(this, std::ptr::null()));
    for k in ["leftMargin", "rightMargin", "topMargin", "bottomMargin"] {
        store(new, k, Kind::Real, real(this, k, USUAL_MARGIN).to_bits());
    }
    for k in ["horizontalPagination", "verticalPagination", "horizontallyCentered", "verticallyCentered", "selectionOnly"] {
        store(new, k, Kind::Int, send(this, k, &[]) as u64);
    }
    store(new, "jobDisposition", Kind::Copy, get(this, "jobDisposition") as u64);
    new
}
fn settings(info: Id) -> Settings {
    carbon::settings(i_settings(info, std::ptr::null()))
}
fn format(info: Id) -> Format {
    carbon::format(i_format(info, std::ptr::null()))
}
fn change_format(info: Id, f: impl FnOnce(&mut Format)) {
    let mut x = format(info);
    f(&mut x);
    carbon::set_format(i_format(info, std::ptr::null()), x);
}
extern "C-unwind" fn i_size(this: Id, _: Sel) -> CGSize {
    let (width, height) = format(this).size();
    CGSize { width, height }
}
extern "C-unwind" fn i_set_size(this: Id, _: Sel, s: CGSize) {
    if s.width <= 0.0 || s.height <= 0.0 {
        return;
    }
    change_format(this, |f| {
        // Wider than tall is on its side.
        f.orientation = if s.width > s.height { job::ON_ITS_SIDE } else { job::UPRIGHT };
        let (w, h) = (s.width.min(s.height), s.width.max(s.height));
        let near = |p: &job::Paper| (p.size.0 - w).abs() < 2.0 && (p.size.1 - h).abs() < 2.0;
        f.paper = job::papers().into_iter().find(near).unwrap_or(job::Paper { name: format!("Custom.{w}x{h}"), title: format!("{w} × {h}"), size: (w, h), margins: f.paper.margins });
    });
}
extern "C-unwind" fn i_paper(this: Id, _: Sel) -> Id {
    text(&format(this).paper.name)
}
extern "C-unwind" fn i_set_paper(this: Id, _: Sel, name: Id) {
    let name = string(name).unwrap_or_default().to_lowercase();
    if let Some(p) = job::papers().into_iter().find(|p| name == p.name.to_lowercase() || name.ends_with(&format!("-{}", p.name.to_lowercase()))) {
        change_format(this, |f| f.paper = p);
    }
}
extern "C-unwind" fn i_paper_title(this: Id, _: Sel) -> Id {
    text(&format(this).paper.title)
}
extern "C-unwind" fn i_turn(this: Id, _: Sel) -> isize {
    // `NSPaperOrientation`: upright or on its side.
    format(this).is_sideways() as isize
}
extern "C-unwind" fn i_set_turn(this: Id, _: Sel, n: isize) {
    change_format(this, |f| f.orientation = if n == 1 { job::ON_ITS_SIDE } else { job::UPRIGHT });
}
extern "C-unwind" fn i_scale(this: Id, _: Sel) -> f64 {
    format(this).scale / 100.0
}
extern "C-unwind" fn i_set_scale(this: Id, _: Sel, n: f64) {
    if n > 0.0 {
        change_format(this, |f| f.scale = n * 100.0);
    }
}
extern "C-unwind" fn i_edges(this: Id, _: Sel) -> CGRect {
    let f = format(this);
    let ((w, h), [t, l, b, r]) = (f.size(), f.margins());
    CGRect::new(l, b, w - l - r, h - t - b)
}
extern "C-unwind" fn i_print_settings(this: Id, _: Sel) -> Id {
    part(this, "own", || send(class("NSMutableDictionary"), "new", &[]))
}
extern "C-unwind" fn printer(_: Id, _: Sel) -> Id {
    static S: OnceLock<usize> = OnceLock::new();
    *S.get_or_init(|| send(class("NSPrinter"), "new", &[]) as usize) as Id
}
extern "C-unwind" fn i_printer_default(_: Id, _: Sel) -> Id {
    printer(NIL, std::ptr::null())
}
const PRINTER: &str = "Desktop";
extern "C-unwind" fn r_names(_: Id, _: Sel) -> Id {
    array(vec![text(PRINTER)])
}
extern "C-unwind" fn r_named(_: Id, _: Sel, name: Id) -> Id {
    if string(name).as_deref() == Some(PRINTER) { printer(NIL, std::ptr::null()) } else { NIL }
}
extern "C-unwind" fn r_name(_: Id, _: Sel) -> Id {
    text(PRINTER)
}
const USUAL_MARGIN: f64 = 72.0;

/// What an app put in the dictionary, or by the names of its attributes, as settings.
fn wanted(info: Id) -> Settings {
    let mut s = settings(info);
    let all = i_dictionary(info, std::ptr::null());
    let n = |k: &str| {
        let v = send(all, "objectForKey:", &[text(k) as usize]);
        (!v.is_null()).then(|| send(v, "integerValue", &[]) as isize)
    };
    if let Some(c) = n("NSPrintCopies").or_else(|| n("NSCopies")) {
        s.copies = c.max(1) as u32;
    }
    if n("NSPrintAllPages").or_else(|| n("NSAllPages")) == Some(0) {
        s.first = n("NSPrintFirstPage").or_else(|| n("NSFirstPage")).unwrap_or(1).max(1) as u32;
        s.last = n("NSPrintLastPage").or_else(|| n("NSLastPage")).unwrap_or(TO_THE_LAST as isize).max(1) as u32;
    }
    s
}
/// Notes what the person chose, where apps look for it.
fn chosen(info: Id, s: Settings, f: Format) {
    let all = i_dictionary(info, std::ptr::null());
    let every = s.first == 1 && s.last == TO_THE_LAST;
    let put = |k: &str, n: isize| {
        let v = send(class("NSNumber"), "numberWithInteger:", &[n as usize]);
        send(all, "setObject:forKey:", &[v as usize, text(k) as usize]);
    };
    // By their names now and before, and as apps link them.
    for before in ["NS", "NSPrint"] {
        put(&format!("{before}Copies"), s.copies as isize);
        put(&format!("{before}AllPages"), every as isize);
        put(&format!("{before}FirstPage"), s.first as isize);
        put(&format!("{before}LastPage"), s.last as isize);
    }
    put("NSPrintMustCollate", s.collate as isize);
    carbon::set_settings(i_settings(info, std::ptr::null()), s);
    carbon::set_format(i_format(info, std::ptr::null()), f);
}

// ---------------------------------------------------------------- NSPrintPanel

fn title_of(info: Id) -> String {
    let t = settings(info).title;
    if !t.is_empty() {
        return t;
    }
    let bundle = send(class("NSBundle"), "mainBundle", &[]);
    string(send(bundle, "objectForInfoDictionaryKey:", &[text("CFBundleName") as usize])).unwrap_or_else(|| "Print".into())
}
type Answer = Result<(Settings, Format), obuntu_bridge_desktop::portal::Refused>;
fn take(info: Id, a: Answer) -> isize {
    match a {
        Ok((s, f)) => {
            chosen(info, s, f);
            OK
        }
        Err(e) => {
            if let obuntu_bridge_desktop::portal::Refused::Failed(e) = e {
                eprintln!("[obuntu-mac-aot] The desktop's print dialog could not be shown: {e}");
            }
            CANCEL
        }
    }
}
fn ask(info: Id) -> isize {
    let (t, s, f) = (title_of(info), wanted(info), format(info));
    take(info, in_turn(move || job::choose(&t, &s, &f)))
}
/// Asks without waiting; `then` gets the answer on the main thread.
fn ask_beside(info: Id, then: impl FnOnce(isize) + Send + 'static) {
    let (t, s, f, info) = (title_of(info), wanted(info), format(info), Held::new(info));
    let work = move || {
        let a = job::choose(&t, &s, &f);
        obuntu_abi_darwin::queues::on_main_queue(move || pooled(|| then(take(info.get(), a))));
    };
    let _ = obuntu_abi_darwin::gs_tls::spawn_named("print dialog", work);
}
extern "C-unwind" fn p_new(_: Id, _: Sel) -> Id {
    objc_autorelease(send(class("NSPrintPanel"), "new", &[]))
}
extern "C-unwind" fn p_run_with(this: Id, _: Sel, info: Id) -> isize {
    keep(this, "printInfo", info);
    ask(info)
}
extern "C-unwind" fn p_run(this: Id, _: Sel) -> isize {
    let now = OPERATION.lock().unwrap_or_else(|e| e.into_inner()).clone();
    let info = if now.get().is_null() { i_shared(NIL, std::ptr::null()) } else { get(now.get(), "printInfo") };
    p_run_with(this, std::ptr::null(), info)
}
/// Calls `selector(this, how, context)` of a delegate, if it has one.
fn tell(delegate: &Held, this: Id, sel: usize, how: u64, context: u64) {
    if !delegate.get().is_null() && sel != 0 {
        let f = class_getMethodImplementation(object_getClass(delegate.get()), sel as Sel) as usize;
        if f != 0 {
            obuntu_abi_darwin::guest_call::call_c(f, &[delegate.get() as u64, sel as u64, this as u64, how, context]);
        }
    }
}
extern "C-unwind" fn p_sheet(this: Id, _: Sel, info: Id, _window: Id, delegate: Id, sel: usize, context: u64) {
    keep(this, "printInfo", info);
    let (this, delegate) = (Held::new(this), Held::new(delegate));
    ask_beside(info, move |code| tell(&delegate, this.get(), sel, code as u64, context));
}
extern "C-unwind" fn p_sheet_block(this: Id, _: Sel, info: Id, _window: Id, block: Id) {
    keep(this, "printInfo", info);
    let block = keep_block(block);
    ask_beside(info, move |code| {
        call(block.get(), &[code as u64]);
    });
}
extern "C-unwind" fn p_add(this: Id, _: Sel, c: Id) {
    let all = part(this, "accessories", || send(class("NSMutableArray"), "new", &[]));
    send(all, "addObject:", &[c as usize]);
}
extern "C-unwind" fn p_remove(this: Id, _: Sel, c: Id) {
    send(get(this, "accessories"), "removeObject:", &[c as usize]);
}
extern "C-unwind" fn p_added(this: Id, _: Sel) -> Id {
    part(this, "accessories", || send(class("NSMutableArray"), "new", &[]))
}

// ---------------------------------------------------------------- NSPrintOperation

static OPERATION: Mutex<Held> = Mutex::new(Held::none());

fn operation(view: Id, info: Id) -> Id {
    let o = objc_autorelease(send(class("NSPrintOperation"), "new", &[]));
    let info = if info.is_null() { i_shared(NIL, std::ptr::null()) } else { info };
    // Its own, so that what is chosen for it is not chosen for the next.
    let own = objc_autorelease(i_copy(info, std::ptr::null(), 0));
    keep(o, "view", view);
    keep(o, "printInfo", own);
    o
}
extern "C-unwind" fn o_view(_: Id, _: Sel, view: Id) -> Id {
    operation(view, NIL)
}
extern "C-unwind" fn o_view_info(_: Id, _: Sel, view: Id, info: Id) -> Id {
    operation(view, info)
}
extern "C-unwind" fn o_pdf(_: Id, _: Sel, view: Id, r: CGRect, to: Id) -> Id {
    let o = operation(view, NIL);
    keep(o, "data", to);
    store(o, "showsPrintPanel", Kind::Int, 0);
    with_rect(o, r);
    o
}
extern "C-unwind" fn o_pdf_info(_: Id, _: Sel, view: Id, r: CGRect, to: Id, info: Id) -> Id {
    let o = operation(view, info);
    keep(o, "data", to);
    store(o, "showsPrintPanel", Kind::Int, 0);
    with_rect(o, r);
    o
}
fn with_rect(o: Id, r: CGRect) {
    for (k, v) in [("x", r.origin.x), ("y", r.origin.y), ("w", r.size.width), ("h", r.size.height)] {
        store(o, k, Kind::Real, v.to_bits());
    }
}
extern "C-unwind" fn o_current(_: Id, _: Sel) -> Id {
    let o = OPERATION.lock().unwrap_or_else(|e| e.into_inner()).clone();
    if o.get().is_null() { NIL } else { objc_autorelease(objc_retain(o.get())) }
}
extern "C-unwind" fn o_set_current(_: Id, _: Sel, o: Id) {
    let old = std::mem::replace(&mut *OPERATION.lock().unwrap_or_else(|e| e.into_inner()), Held::new(o));
    drop(old);
}
extern "C-unwind" fn o_range(this: Id, _: Sel) -> obuntu_abi_foundation::strings::NSRange {
    let n = pages(get(this, "view"), get(this, "printInfo")).len();
    obuntu_abi_foundation::strings::NSRange { location: 1, length: n }
}

/// A part of a view that goes on a page, and where its upper left corner is there.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Sheet {
    part: CGRect,
    at: CGPoint,
    scale: f64,
}
/// The part an app says is on each page, or else as many as it takes.
fn pages(view: Id, info: Id) -> Vec<Sheet> {
    let b = rect_of(view, "bounds");
    let (w, h) = format(info).size();
    let margin = |k: &'static str| real(info, k, USUAL_MARGIN);
    let mut scale = format(info).scale / 100.0;
    let mut range = obuntu_abi_foundation::strings::NSRange { location: 0, length: 0 };
    let at = CGPoint { x: margin("leftMargin"), y: margin("topMargin") };
    if asks(view, "knowsPageRange:", &[&raw mut range as usize]) {
        const MOST: usize = 100_000;
        return (range.location..range.location.saturating_add(range.length.min(MOST)))
            .map(|n| {
                let (f, s) = method(view, "rectForPage:");
                let [x, y, pw, ph] = call_c_for_four(f, &[view as u64, s, n as u64]);
                Sheet { part: CGRect::new(x, y, pw, ph), at, scale }
            })
            .collect();
    }
    let room = ((w - margin("leftMargin") - margin("rightMargin")).max(1.0), (h - margin("topMargin") - margin("bottomMargin")).max(1.0));
    // `NSPrintingPaginationMode`: as many as it takes, fitted on one, or cut off.
    const FIT: usize = 1;
    const CLIP: usize = 2;
    let (across, down) = (load(info, "horizontalPagination") as usize, load(info, "verticalPagination") as usize);
    if across == FIT {
        scale = scale.min(room.0 / b.size.width.max(1.0));
    }
    if down == FIT {
        scale = scale.min(room.1 / b.size.height.max(1.0));
    }
    let (pw, ph) = (room.0 / scale, room.1 / scale);
    let count = |all: f64, one: f64, how: usize| if how == CLIP || how == FIT { 1 } else { ((all / one) - 1e-6).ceil().max(1.0) as usize };
    let (columns, rows) = (count(b.size.width, pw, across), count(b.size.height, ph, down));
    let is_flipped = asks(view, "isFlipped", &[]);
    let middle = |k: &'static str, all: f64, one: f64| if load(info, k) != 0 && all < one { (one - all) / 2.0 * scale } else { 0.0 };
    let at = CGPoint { x: at.x + middle("horizontallyCentered", b.size.width, pw), y: at.y + middle("verticallyCentered", b.size.height, ph) };
    (0..columns)
        .flat_map(|c| (0..rows).map(move |r| (c, r)))
        .map(|(c, r)| {
            let (x, down) = (c as f64 * pw, r as f64 * ph);
            let (pw, ph) = (pw.min(b.size.width - x), ph.min(b.size.height - down));
            // Pages begin at the top, wherever the view counts from.
            let y = if is_flipped { down } else { b.size.height - down - ph };
            Sheet { part: CGRect::new(b.origin.x + x, b.origin.y + y, pw, ph), at, scale }
        })
        .collect()
}
/// Draws part of a view with its upper left corner at 0, 0 of a context with y down.
fn draw(view: Id, part: CGRect, c: &mut CGContext) {
    let b = rect_of(view, "bounds");
    let top = if asks(view, "isFlipped", &[]) { part.origin.y - b.origin.y } else { b.origin.y + b.size.height - part.origin.y - part.size.height };
    c.clip_to_rect(CGRect::new(0.0, 0.0, part.size.width, part.size.height));
    c.translate_ctm(-(part.origin.x - b.origin.x), -top);
    obuntu_bridge_appkit::state::render_view_tree(view as usize, c);
}
/// A page of a writer's, turned to have y down as views are drawn.
fn on_page(context: *mut c_void, height: f64, f: impl FnOnce(&mut CGContext)) {
    let c = unsafe { &mut *(context as *mut CGContext) };
    c.save_gstate();
    c.translate_ctm(0.0, height);
    c.scale_ctm(1.0, -1.0);
    f(c);
    c.restore_gstate();
}
/// A PDF of one page with part of a view on it.
fn pdf_of(view: Id, part: CGRect) -> Vec<u8> {
    let out: Arc<Mutex<Vec<u8>>> = Arc::default();
    let own = out.clone();
    let size = (part.size.width, part.size.height);
    let c = writer::create(size, Box::new(move |b| *own.lock().unwrap_or_else(|e| e.into_inner()) = b));
    if c.is_null() {
        return Vec::new();
    }
    writer::begin_page(c);
    on_page(c, size.1, |c| draw(view, part, c));
    writer::forget(c);
    obuntu_bridge_cg::cg_context_release(c);
    let b = std::mem::take(&mut *out.lock().unwrap_or_else(|e| e.into_inner()));
    b
}

/// Prints; whether it was done. The person was asked already, if they were to be.
fn run(this: Id) -> bool {
    let (view, info, to) = (get(this, "view"), get(this, "printInfo"), get(this, "data"));
    if !to.is_null() {
        let r = CGRect::new(real(this, "x", 0.0), real(this, "y", 0.0), real(this, "w", 0.0), real(this, "h", 0.0));
        let b = pdf_of(view, r);
        send(to, "setData:", &[data(&b) as usize]);
        return !b.is_empty();
    }
    let (session, s, f) = (i_session(info, std::ptr::null()), i_settings(info, std::ptr::null()), i_format(info, std::ptr::null()));
    let mut all = wanted(info);
    if let Some(t) = string(get(this, "jobTitle")).or_else(|| string(send(view, "printJobTitle", &[]))) {
        all.title = t;
    }
    let (first, last) = (all.first as usize, all.last as usize);
    carbon::set_settings(s, all);
    let saves = string(get(info, "jobDisposition")).as_deref() == Some(SAVE);
    let url = send(i_dictionary(info, std::ptr::null()), "objectForKey:", &[text(WHERE) as usize]);
    if saves {
        carbon::save_to(s, url);
    }
    let sheets = pages(view, info);
    if carbon::begin(session, s, f) != 0 {
        return false;
    }
    let height = format(info).size().1;
    o_set_current(NIL, std::ptr::null(), this);
    send(view, "beginDocument", &[]);
    for (i, sheet) in sheets.iter().enumerate().filter(|(i, _)| (first..=last).contains(&(i + 1))) {
        store(this, "currentPage", Kind::Int, i as u64 + 1);
        pooled(|| {
            carbon::begin_page(session, f, std::ptr::null());
            on_page(carbon::context_of(session), height, |c| {
                c.translate_ctm(sheet.at.x, sheet.at.y);
                c.scale_ctm(sheet.scale, sheet.scale);
                draw(view, sheet.part, c);
            });
            carbon::end_page(session);
        });
    }
    send(view, "endDocument", &[]);
    o_set_current(NIL, std::ptr::null(), NIL);
    carbon::end(session) == 0
}
fn shows_panel(this: Id) -> bool {
    load_or(this, "showsPrintPanel", 1) != 0 && get(this, "data").is_null()
}
extern "C-unwind" fn o_run(this: Id, _: Sel) -> bool {
    if shows_panel(this) && ask(get(this, "printInfo")) != OK {
        return false;
    }
    run(this)
}
extern "C-unwind" fn o_run_beside(this: Id, _: Sel, _window: Id, delegate: Id, sel: usize, context: u64) {
    let (kept, delegate) = (Held::new(this), Held::new(delegate));
    let then = move |code: isize| {
        let done = code == OK && run(kept.get());
        tell(&delegate, kept.get(), sel, done as u64, context);
    };
    if shows_panel(this) {
        ask_beside(get(this, "printInfo"), then);
    } else {
        obuntu_abi_darwin::queues::on_main_queue(move || pooled(|| then(OK)));
    }
}
extern "C-unwind" fn o_context(this: Id, _: Sel) -> Id {
    let c = carbon::context_of(i_session(get(this, "printInfo"), std::ptr::null()));
    if c.is_null() { NIL } else { send(class("NSGraphicsContext"), "graphicsContextWithCGContext:flipped:", &[c as usize, 0]) }
}

// ---------------------------------------------------------------- What views have

extern "C-unwind" fn v_knows(_: Id, _: Sel, _range: usize) -> bool {
    false
}
extern "C-unwind" fn v_rect(_: Id, _: Sel, _page: isize) -> CGRect {
    CGRect::new(0.0, 0.0, 0.0, 0.0)
}
extern "C-unwind" fn v_title(this: Id, _: Sel) -> Id {
    let w = send(this, "window", &[]);
    if w.is_null() { NIL } else { send(w, "title", &[]) }
}
extern "C-unwind" fn v_print(this: Id, _: Sel, _sender: Id) {
    send(operation(this, NIL), "runOperation", &[]);
}
extern "C-unwind" fn v_pdf(this: Id, _: Sel, r: CGRect) -> Id {
    data(&pdf_of(this, r))
}
extern "C-unwind" fn v_write_pdf(this: Id, _: Sel, r: CGRect, board: Id) {
    let d = data(&pdf_of(this, r));
    send(board, "setData:forType:", &[d as usize, text("com.adobe.pdf") as usize]);
}
extern "C-unwind" fn l_run(this: Id, s: Sel) -> isize {
    l_run_with(this, s, i_shared(NIL, std::ptr::null()))
}
/// The desktop has one dialog for paper and printing; what it is asked here is only of paper.
extern "C-unwind" fn l_run_with(_: Id, _: Sel, info: Id) -> isize {
    let (t, s, f) = (title_of(info), wanted(info), format(info));
    match in_turn(move || job::choose(&t, &s, &f)) {
        Ok((_, f)) => {
            carbon::set_format(i_format(info, std::ptr::null()), f);
            OK
        }
        Err(_) => CANCEL,
    }
}
extern "C-unwind" fn l_new(_: Id, _: Sel) -> Id {
    objc_autorelease(send(class("NSPageLayout"), "new", &[]))
}

pub fn register(syms: &mut HashMap<&'static str, usize>) {
    use Kind::{Assign, Copy, Int, Real, Strong};
    let object = class("NSObject") as *mut _;
    let c = define_class("NSPrintInfo", object);
    class_methods(c as Id, &[("sharedPrintInfo", i_shared as P), ("setSharedPrintInfo:", i_set_shared as P), ("defaultPrinter", i_printer_default as P)]);
    for k in ["leftMargin", "rightMargin", "topMargin", "bottomMargin"] {
        property(c, k, Real, None, USUAL_MARGIN.to_bits());
    }
    properties(c, Int, &["horizontalPagination", "verticalPagination", "horizontallyCentered", "verticallyCentered", "selectionOnly"]);
    properties(c, Copy, &["jobDisposition"]);
    methods(c as Id, &[
        ("initWithDictionary:", i_init as P),
        ("dictionary", i_dictionary as P),
        ("copyWithZone:", i_copy as P),
        ("paperSize", i_size as P),
        ("setPaperSize:", i_set_size as P),
        ("paperName", i_paper as P),
        ("setPaperName:", i_set_paper as P),
        ("localizedPaperName", i_paper_title as P),
        ("orientation", i_turn as P),
        ("setOrientation:", i_set_turn as P),
        ("scalingFactor", i_scale as P),
        ("setScalingFactor:", i_set_scale as P),
        ("imageablePageBounds", i_edges as P),
        ("printer", printer as P),
        ("setPrinter:", nothing as P),
        ("setUpPrintOperationDefaultValues", nothing as P),
        ("printSettings", i_print_settings as P),
        ("PMPrintSession", i_session as P),
        ("PMPrintSettings", i_settings as P),
        ("PMPageFormat", i_format as P),
        ("updateFromPMPageFormat", nothing as P),
        ("updateFromPMPrintSettings", nothing as P),
    ]);
    let c = define_class("NSPrinter", object);
    class_methods(c as Id, &[("printerNames", r_names as P), ("printerWithName:", r_named as P)]);
    methods(c as Id, &[("name", r_name as P), ("type", r_name as P)]);
    let c = define_class("NSPrintPanel", object);
    class_methods(c as Id, &[("printPanel", p_new as P)]);
    const USUAL_OPTIONS: u64 = 1 | 2;
    property(c, "options", Int, None, USUAL_OPTIONS);
    properties(c, Copy, &["jobStyleHint", "helpAnchor", "defaultButtonTitle"]);
    properties(c, Strong, &["printInfo"]);
    methods(c as Id, &[
        ("runModal", p_run as P),
        ("runModalWithPrintInfo:", p_run_with as P),
        ("beginSheetWithPrintInfo:modalForWindow:delegate:didEndSelector:contextInfo:", p_sheet as P),
        ("beginSheetUsingPrintInfo:onWindow:completionHandler:", p_sheet_block as P),
        ("addAccessoryController:", p_add as P),
        ("removeAccessoryController:", p_remove as P),
        ("accessoryControllers", p_added as P),
    ]);
    let c = define_class("NSPrintOperation", object);
    class_methods(c as Id, &[
        ("printOperationWithView:", o_view as P),
        ("printOperationWithView:printInfo:", o_view_info as P),
        ("PDFOperationWithView:insideRect:toData:", o_pdf as P),
        ("PDFOperationWithView:insideRect:toData:printInfo:", o_pdf_info as P),
        ("currentOperation", o_current as P),
        ("setCurrentOperation:", o_set_current as P),
    ]);
    property(c, "showsPrintPanel", Int, None, 1);
    property(c, "showsProgressPanel", Int, None, 1);
    properties(c, Int, &["canSpawnSeparateThread", "currentPage", "pageOrder", "preferredRenderingQuality"]);
    properties(c, Copy, &["jobTitle"]);
    properties(c, Strong, &["view", "printInfo", "printPanel", "PDFPanel"]);
    methods(c as Id, &[
        ("runOperation", o_run as P),
        ("runOperationModalForWindow:delegate:didRunSelector:contextInfo:", o_run_beside as P),
        ("pageRange", o_range as P),
        ("context", o_context as P),
    ]);
    let c = define_class("NSPageLayout", object);
    class_methods(c as Id, &[("pageLayout", l_new as P)]);
    properties(c, Assign, &["printInfo"]);
    methods(c as Id, &[("runModal", l_run as P), ("runModalWithPrintInfo:", l_run_with as P)]);
    let v = class("NSView");
    methods(v, &[
        ("knowsPageRange:", v_knows as P),
        ("rectForPage:", v_rect as P),
        ("beginDocument", nothing as P),
        ("endDocument", nothing as P),
        ("printJobTitle", v_title as P),
        ("print:", v_print as P),
        ("dataWithPDFInsideRect:", v_pdf as P),
        ("writePDFInsideRect:toPasteboard:", v_write_pdf as P),
    ]);
    for name in ["NSPrintInfo", "NSPrinter", "NSPrintPanel", "NSPrintOperation", "NSPageLayout"] {
        let c = class(name);
        syms.insert(format!("_OBJC_CLASS_$_{name}").leak(), c as usize);
        syms.insert(format!("_OBJC_METACLASS_$_{name}").leak(), object_getClass(c) as usize);
    }
    for (symbol, value) in [("_NSPrintJobSavingURL", WHERE), ("_NSPrintSaveJob", SAVE), ("_NSPrintSpoolJob", SPOOL)] {
        let place: &'static usize = Box::leak(Box::new(obuntu_abi_foundation::strings::nsstring_from_str(value) as usize));
        syms.insert(symbol, place as *const usize as usize);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::libs::Pdf;
    use obuntu_bridge_desktop::bus::{Bus, TestBus, Value};

    static DRAWN: Mutex<Vec<isize>> = Mutex::new(Vec::new());
    /// Red in its upper half, blue in the lower: 300 by 1200 points.
    extern "C-unwind" fn paint(_: Id, _: Sel, _: CGRect) {
        DRAWN.lock().unwrap().push(send(send(class("NSPrintOperation"), "currentOperation", &[]), "currentPage", &[]) as isize);
        let g = send(class("NSGraphicsContext"), "currentContext", &[]);
        let c = unsafe { &mut *(send(g, "CGContext", &[]) as *mut CGContext) };
        c.set_rgb_fill_color(0.0, 0.0, 1.0, 1.0);
        c.fill_rect(CGRect::new(0.0, 0.0, 300.0, 600.0));
        c.set_rgb_fill_color(1.0, 0.0, 0.0, 1.0);
        c.fill_rect(CGRect::new(0.0, 600.0, 300.0, 600.0));
    }

    #[test]
    fn a_view_is_printed_as_the_person_chooses() {
        obuntu_abi_foundation::init_foundation_classes();
        obuntu_bridge_appkit::init_appkit_classes();
        crate::register_symbols(&mut HashMap::new());
        if crate::libs::Cairo::get().is_none() || crate::libs::Poppler::get().is_none() {
            return eprintln!("SKIP: the libraries for PDF are not here");
        }
        let v = obuntu_abi_foundation::payload::subclass("TestPrintedView", "NSView") as Id;
        methods(v, &[("drawRect:", paint as P)]);
        let view = send(v, "new", &[]);
        let (f, s) = method(view, "setFrameSize:");
        obuntu_abi_darwin::guest_call::call_c_fp(f, &[view as u64, s], &[300.0, 1200.0]);
        let dot = |pdf: &Pdf, page: usize, x: usize, y: usize| {
            let (w, _, rgba) = pdf.picture(page, 1.0).unwrap();
            rgba[(y * w as usize + x) * 4..][..4].to_vec()
        };
        let (red, blue, none) = (vec![255, 0, 0, 255], vec![0, 0, 255, 255], vec![0; 4]);

        // Part of it, as a PDF of its own.
        let d = v_pdf(view, std::ptr::null(), CGRect::new(0.0, 500.0, 300.0, 200.0));
        let pdf = Pdf::open(crate::documents::bytes_of(d), None).unwrap();
        assert_eq!((pdf.pages.clone(), dot(&pdf, 0, 10, 50), dot(&pdf, 0, 10, 150)), (vec![(300.0, 200.0)], red.clone(), blue.clone()));

        // To a file, on as many pages as it takes.
        let info = new_info();
        i_set_size(info, std::ptr::null(), CGSize { width: 595.0, height: 842.0 });
        let path = std::env::temp_dir().join(format!("print-test-{}.pdf", std::process::id()));
        store(info, "jobDisposition", Kind::Copy, text(SAVE) as u64);
        let url = send(class("NSURL"), "fileURLWithPath:", &[text(path.to_str().unwrap()) as usize]);
        send(i_dictionary(info, std::ptr::null()), "setObject:forKey:", &[url as usize, text(WHERE) as usize]);
        let o = operation(view, info);
        store(o, "showsPrintPanel", Kind::Int, 0);
        DRAWN.lock().unwrap().clear();
        assert!(asks(o, "runOperation", &[]));
        let pdf = Pdf::open(std::fs::read(&path).unwrap(), None).unwrap();
        std::fs::remove_file(&path).unwrap();
        // 698 points of it are on the first page, the other 502 on the second.
        assert_eq!((pdf.pages.len(), pdf.pages[0], DRAWN.lock().unwrap().clone()), (2, (595.0, 842.0), vec![1, 2]));
        assert_eq!((dot(&pdf, 0, 80, 80), dot(&pdf, 0, 80, 72 + 650), dot(&pdf, 0, 60, 80)), (red, blue.clone(), none.clone()));
        assert_eq!((dot(&pdf, 1, 80, 80), dot(&pdf, 1, 80, 72 + 510)), (blue, none));

        // To the printer: the person takes two copies of the second page, on its side.
        let bus = TestBus::new();
        std::env::set_var("DBUS_SESSION_BUS_ADDRESS", &bus.1);
        let service = Bus::connect(&bus.1).unwrap();
        let asked: Arc<Mutex<Vec<(String, Vec<Value>)>>> = Arc::default();
        let (heard, own) = (asked.clone(), service.clone());
        const PORTAL: &str = "/org/freedesktop/portal/desktop";
        service.serve(PORTAL, move |m| {
            let n = {
                let mut a = heard.lock().unwrap();
                a.push((m.member.clone(), m.body.clone()));
                a.len()
            };
            let path = format!("{PORTAL}/request/{n}");
            let no = n == 4;
            let what = if m.member == "PreparePrint" {
                let settings = Value::table(vec![("n-copies", "2".into()), ("print-pages", "ranges".into()), ("page-ranges", "1".into())]);
                let paper = Value::table(vec![("PPDName", "A4".into()), ("Width", Value::F64(210.0)), ("Height", Value::F64(297.0)), ("Orientation", "landscape".into())]);
                vec![("settings", settings), ("page-setup", paper), ("token", Value::U32(7))]
            } else {
                vec![]
            };
            own.signal(&path, "org.freedesktop.portal.Request", "Response", vec![Value::U32(no as u32), Value::table(what)]);
            Some(vec![Value::Path(path)])
        });
        assert!(service.own("org.freedesktop.portal.Desktop"));
        let o = operation(view, new_info());
        store(o, "jobTitle", Kind::Copy, text("Two halves") as u64);
        assert!(asks(o, "runOperation", &[]));
        let info = get(o, "printInfo");
        assert_eq!((settings(info).copies, settings(info).first, settings(info).last, i_turn(info, std::ptr::null())), (2, 2, 2, 1));
        let a = asked.lock().unwrap().clone();
        assert_eq!(a.iter().map(|a| a.0.as_str()).collect::<Vec<_>>(), ["PreparePrint", "Print"]);
        // With a file, which the test's own bus does not take in, and the leave that was given.
        assert_eq!((a[1].1[1].text(), a[1].1[3].get("token").and_then(Value::number)), (Some("Two halves"), Some(7)));
        // The next time they say no to printing after all.
        assert!(!asks(operation(view, new_info()), "runOperation", &[]));
    }
}
