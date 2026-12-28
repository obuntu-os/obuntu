//! `CGPDFDocument`, `CGPDFPage`, `CGPDFContext`, `CGDataConsumer`, and PDFKit's `PDFDocument`
//! and `PDFPage`.
//!
//! Not provided: what a PDF is made of (its dictionaries), changing one, and notes in it.

use crate::libs::Pdf;
use crate::writer;
use obuntu_abi_darwin::guest_call::call_c;
use obuntu_abi_foundation::support::*;
use obuntu_bridge_cg::{CGAffineTransform, CGRect};
use std::collections::HashMap;
use std::ffi::{c_char, c_void, CStr};
use std::sync::Arc;

const DOCUMENT: &str = "OBCGPDFDocument";
const PAGE: &str = "OBCGPDFPage";
const CONSUMER: &str = "OBCGDataConsumer";
const DOCUMENT_TYPE: usize = 330;
const PAGE_TYPE: usize = 331;
const CONSUMER_TYPE: usize = 332;

#[derive(Default)]
struct Document {
    pdf: Option<Arc<Pdf>>,
    /// One object for each page that was asked for.
    pages: HashMap<usize, Held>,
}
#[derive(Default)]
struct Page {
    pdf: Option<Arc<Pdf>>,
    index: usize,
    document: Weak,
}
/// What takes in bytes.
#[derive(Clone, Default)]
enum Consumer {
    #[default]
    None,
    /// A mutable `NSData`.
    Data(Held),
    File(std::path::PathBuf),
    /// An app's functions: to put bytes, and to let go of what it gave.
    App { info: u64, put: usize },
}

fn document(bytes: Vec<u8>, password: Option<&CStr>) -> Id {
    match Pdf::open(bytes, password) {
        Some(pdf) => objc_retain(make(class(DOCUMENT), Document { pdf: Some(pdf), pages: HashMap::new() })),
        None => NIL,
    }
}
pub(crate) fn bytes_of(data: Id) -> Vec<u8> {
    if data.is_null() {
        return Vec::new();
    }
    let (at, n) = (send(data, "bytes", &[]) as *const u8, send(data, "length", &[]) as usize);
    if at.is_null() { Vec::new() } else { unsafe { std::slice::from_raw_parts(at, n) }.to_vec() }
}
pub(crate) fn data(bytes: &[u8]) -> Id {
    send(class("NSData"), "dataWithBytes:length:", &[bytes.as_ptr() as usize, bytes.len()])
}
pub(crate) fn path_of(url: Id) -> Option<std::path::PathBuf> {
    if url.is_null() { None } else { string(send(url, "path", &[])).map(Into::into) }
}
extern "C" fn d_from_provider(provider: *const c_void) -> Id {
    if provider.is_null() {
        return NIL;
    }
    let d = obuntu_bridge_cg::ct_font::cg_data_provider_copy_data(provider) as Id;
    let b = bytes_of(d);
    obuntu_abi_darwin::sysctl::cf_release(d);
    document(b, None)
}
extern "C" fn d_from_url(url: Id) -> Id {
    path_of(url).and_then(|p| std::fs::read(p).ok()).map_or(NIL, |b| document(b, None))
}
fn pdf_of(o: Id) -> Option<Arc<Pdf>> {
    if is_a(o, DOCUMENT) { with::<Document, _>(o, |d| d.pdf.clone()) } else { None }
}
extern "C" fn d_count(o: Id) -> usize {
    pdf_of(o).map_or(0, |p| p.pages.len())
}
extern "C" fn d_page(o: Id, number: usize) -> Id {
    let Some(pdf) = pdf_of(o).filter(|p| (1..=p.pages.len()).contains(&number)) else { return NIL };
    if let Some(p) = with::<Document, _>(o, |d| d.pages.get(&number).map(Held::get)) {
        return p;
    }
    let p = Held::new(make(class(PAGE), Page { pdf: Some(pdf), index: number - 1, document: Weak::new(o) }));
    with::<Document, _>(o, |d| d.pages.entry(number).or_insert(p).get())
}
extern "C" fn yes(o: Id) -> bool {
    // One that needs a password is not opened without it.
    pdf_of(o).is_some()
}
extern "C" fn no(_: Id) -> bool {
    false
}
extern "C-unwind" fn d_unlock(o: Id, _password: *const c_char) -> bool {
    yes(o)
}
extern "C" fn d_version(o: Id, major: *mut i32, minor: *mut i32) {
    let said = pdf_of(o).and_then(|p| {
        let line = p.bytes.get(5..8)?;
        Some(((line[0] as char).to_digit(10)? as i32, (line[2] as char).to_digit(10)? as i32))
    });
    let (a, b) = said.unwrap_or((1, 4));
    for (p, v) in [(major, a), (minor, b)].into_iter().filter(|x| !x.0.is_null()) {
        unsafe { *p = v };
    }
}
extern "C" fn retain(o: Id) -> Id {
    if o.is_null() { o } else { objc_retain(o) }
}
extern "C" fn release(o: Id) {
    if [DOCUMENT, PAGE, CONSUMER].iter().any(|c| is_a(o, c)) {
        obuntu_abi_objc::dispatch::objc_release(o);
    }
}
fn page_of(o: Id) -> Option<(Arc<Pdf>, usize)> {
    if is_a(o, PAGE) { with::<Page, _>(o, |p| Some((p.pdf.clone()?, p.index))) } else { None }
}
extern "C" fn p_box(o: Id, _which: i32) -> CGRect {
    let (w, h) = page_of(o).map_or((0.0, 0.0), |(p, i)| p.pages[i]);
    CGRect::new(0.0, 0.0, w, h)
}
extern "C" fn p_document(o: Id) -> Id {
    if page_of(o).is_some() { with::<Page, _>(o, |p| p.document.get()) } else { NIL }
}
extern "C" fn p_number(o: Id) -> usize {
    page_of(o).map_or(0, |p| p.1 + 1)
}
extern "C" fn p_turned(_: Id) -> i32 {
    // Its size is that of the page as it is shown, turned already.
    0
}
/// Fits a page in a rectangle, turned, without making it larger than it is.
extern "C" fn p_transform(o: Id, which: i32, r: CGRect, turned: i32, keep: bool) -> CGAffineTransform {
    let b = p_box(o, which);
    let across = turned.rem_euclid(180) != 0;
    let (w, h) = if across { (b.size.height, b.size.width) } else { (b.size.width, b.size.height) };
    if w <= 0.0 || h <= 0.0 {
        return CGAffineTransform::IDENTITY;
    }
    let (mut sx, mut sy) = ((r.size.width / w).min(1.0), (r.size.height / h).min(1.0));
    if keep {
        (sx, sy) = (sx.min(sy), sx.min(sy));
    }
    let (from, to) = (writer::middle(b), writer::middle(r));
    // Clockwise, as pages are turned.
    let (sin, cos) = (-(turned as f64).to_radians()).sin_cos();
    let (a, b, c, d) = (cos * sx, sin * sy, -sin * sx, cos * sy);
    CGAffineTransform { a, b, c, d, tx: to.x - (from.x * a + from.y * c), ty: to.y - (from.x * b + from.y * d) }
}
extern "C" fn draw(context: *mut c_void, page: Id) {
    if let Some((pdf, i)) = page_of(page) {
        writer::draw_into(context, &pdf, i);
    }
}

// ---------------------------------------------------------------- Writing

fn put(to: &Consumer, b: &[u8]) {
    match to {
        Consumer::None => {}
        Consumer::Data(d) => {
            send(d.get(), "appendBytes:length:", &[b.as_ptr() as usize, b.len()]);
        }
        Consumer::File(p) => {
            if let Err(e) = std::fs::write(p, b) {
                eprintln!("[pdf] {}: {e}", p.display());
            }
        }
        Consumer::App { info, put } => {
            let mut left = b;
            while !left.is_empty() {
                let n = call_c(*put, &[*info, left.as_ptr() as u64, left.len() as u64]) as usize;
                if n == 0 || n > left.len() {
                    return;
                }
                left = &left[n..];
            }
        }
    }
}
fn consumer(c: Consumer) -> Id {
    objc_retain(make(class(CONSUMER), c))
}
extern "C" fn c_data(d: Id) -> Id {
    if d.is_null() { NIL } else { consumer(Consumer::Data(Held::new(d))) }
}
extern "C" fn c_url(u: Id) -> Id {
    path_of(u).map_or(NIL, |p| consumer(Consumer::File(p)))
}
extern "C" fn c_app(info: u64, functions: *const [usize; 2]) -> Id {
    match unsafe { functions.as_ref() } {
        Some([put, _]) if *put != 0 => consumer(Consumer::App { info, put: *put }),
        _ => NIL,
    }
}
fn paper(r: *const CGRect) -> (f64, f64) {
    unsafe { r.as_ref() }.map_or((612.0, 792.0), |r| (r.size.width.abs(), r.size.height.abs()))
}
extern "C" fn w_create(to: Id, size: *const CGRect, _about: Id) -> *mut c_void {
    if !is_a(to, CONSUMER) {
        return std::ptr::null_mut();
    }
    let to = with::<Consumer, _>(to, |c| c.clone());
    writer::create(paper(size), Box::new(move |b| put(&to, &b)))
}
extern "C" fn w_create_url(url: Id, size: *const CGRect, _about: Id) -> *mut c_void {
    let Some(p) = path_of(url) else { return std::ptr::null_mut() };
    writer::create(paper(size), Box::new(move |b| put(&Consumer::File(p), &b)))
}
extern "C" fn w_begin(c: *mut c_void, _about: Id) {
    if writer::is_ours(c) {
        writer::begin_page(c);
    }
}
extern "C" fn w_begin_box(c: *mut c_void, _box: *const CGRect) {
    w_begin(c, NIL);
}
extern "C" fn w_end(c: *mut c_void) {
    if writer::is_ours(c) {
        writer::end_page(c);
    }
}
extern "C" fn w_close(c: *mut c_void) {
    if writer::is_ours(c) {
        writer::close(c);
    }
}
extern "C" fn w_release(c: *mut c_void) {
    // A document that was not closed is when it goes.
    writer::forget(c);
    obuntu_bridge_cg::cg_context_release(c);
}

// ---------------------------------------------------------------- PDFKit

fn kit_document(this: Id, bytes: Vec<u8>) -> Id {
    let d = document(bytes, None);
    if d.is_null() {
        return NIL;
    }
    obuntu_abi_foundation::props::store(this, "documentRef", obuntu_abi_foundation::props::Kind::Strong, d as u64);
    release(d);
    this
}
extern "C-unwind" fn k_init_data(this: Id, _: Sel, d: Id) -> Id {
    kit_document(this, bytes_of(d))
}
extern "C-unwind" fn k_init_url(this: Id, _: Sel, u: Id) -> Id {
    obuntu_abi_foundation::props::store(this, "documentURL", obuntu_abi_foundation::props::Kind::Copy, u as u64);
    path_of(u).and_then(|p| std::fs::read(p).ok()).map_or(NIL, |b| kit_document(this, b))
}
fn kit(this: Id) -> Id {
    obuntu_abi_foundation::props::load(this, "documentRef") as Id
}
extern "C-unwind" fn k_count(this: Id, _: Sel) -> usize {
    d_count(kit(this))
}
extern "C-unwind" fn k_page(this: Id, _: Sel, i: usize) -> Id {
    let page = d_page(kit(this), i.saturating_add(1));
    if page.is_null() {
        return NIL;
    }
    // The same object each time, as apps compare them.
    let had = obuntu_abi_foundation::props::load(page, "kitPage") as Id;
    if !had.is_null() {
        return had;
    }
    let p = objc_autorelease(send(class("PDFPage"), "new", &[]));
    obuntu_abi_foundation::props::store(p, "pageRef", obuntu_abi_foundation::props::Kind::Assign, page as u64);
    obuntu_abi_foundation::props::store(p, "document", obuntu_abi_foundation::props::Kind::Assign, this as u64);
    obuntu_abi_foundation::props::store(page, "kitPage", obuntu_abi_foundation::props::Kind::Strong, p as u64);
    p
}
extern "C-unwind" fn k_index(this: Id, _: Sel, page: Id) -> usize {
    let p = kit_page(page);
    if p.is_null() || p_document(p) != kit(this) { NOT_FOUND } else { p_number(p) - 1 }
}
extern "C-unwind" fn k_text(this: Id, _: Sel) -> Id {
    let t: Vec<String> = pdf_of(kit(this)).map(|p| (0..p.pages.len()).map(|i| p.text(i)).collect()).unwrap_or_default();
    text(&t.join("\n"))
}
extern "C-unwind" fn k_data(this: Id, _: Sel) -> Id {
    pdf_of(kit(this)).map_or(NIL, |p| data(&p.bytes))
}
extern "C-unwind" fn k_write(this: Id, _: Sel, url: Id) -> bool {
    matches!((pdf_of(kit(this)), path_of(url)), (Some(p), Some(to)) if std::fs::write(&to, &p.bytes).is_ok())
}
extern "C-unwind" fn k_write_path(this: Id, _: Sel, path: Id) -> bool {
    matches!((pdf_of(kit(this)), string(path)), (Some(p), Some(to)) if std::fs::write(&to, &p.bytes).is_ok())
}
extern "C-unwind" fn k_about(this: Id, _: Sel) -> Id {
    let all = send(class("NSMutableDictionary"), "dictionary", &[]);
    if let Some(t) = pdf_of(kit(this)).map(|p| p.title()).filter(|t| !t.is_empty()) {
        send(all, "setObject:forKey:", &[text(&t) as usize, text("Title") as usize]);
    }
    all
}
extern "C-unwind" fn k_locked(_: Id, _: Sel) -> bool {
    false
}
fn kit_page(p: Id) -> Id {
    if p.is_null() { NIL } else { obuntu_abi_foundation::props::load(p, "pageRef") as Id }
}
extern "C-unwind" fn k_box(this: Id, _: Sel, which: isize) -> CGRect {
    p_box(kit_page(this), which as i32)
}
extern "C-unwind" fn k_draw(this: Id, _: Sel, _which: isize, context: *mut c_void) {
    draw(context, kit_page(this));
}
extern "C-unwind" fn k_label(this: Id, _: Sel) -> Id {
    text(&p_number(kit_page(this)).to_string())
}
extern "C-unwind" fn k_page_text(this: Id, _: Sel) -> Id {
    page_of(kit_page(this)).map_or(NIL, |(p, i)| text(&p.text(i)))
}
extern "C-unwind" fn k_letters(this: Id, _: Sel) -> usize {
    page_of(kit_page(this)).map_or(0, |(p, i)| p.text(i).encode_utf16().count())
}
extern "C-unwind" fn k_page_data(this: Id, _: Sel) -> Id {
    let Some((pdf, i)) = page_of(kit_page(this)) else { return NIL };
    let d = send(class("NSMutableData"), "data", &[]);
    let to = Consumer::Data(Held::new(d));
    let c = writer::create(pdf.pages[i], Box::new(move |b| put(&to, &b)));
    if c.is_null() {
        return NIL;
    }
    writer::begin_page(c);
    writer::draw_into(c, &pdf, i);
    w_release(c);
    d
}

pub fn register(syms: &mut HashMap<&'static str, usize>) {
    use obuntu_abi_foundation::props::{define_class, properties, Kind};
    define::<Document>(DOCUMENT, "NSObject");
    define::<Page>(PAGE, "NSObject");
    define::<Consumer>(CONSUMER, "NSObject");
    for (c, t) in [(DOCUMENT, DOCUMENT_TYPE), (PAGE, PAGE_TYPE), (CONSUMER, CONSUMER_TYPE)] {
        obuntu_abi_foundation::toll_free::add_type(c, t);
    }
    let c = define_class("PDFDocument", class("NSObject") as _);
    properties(c, Kind::Strong, &["documentRef"]);
    properties(c, Kind::Copy, &["documentURL"]);
    properties(c, Kind::Assign, &["delegate"]);
    methods(c as Id, &[
        ("initWithData:", k_init_data as P),
        ("initWithURL:", k_init_url as P),
        ("pageCount", k_count as P),
        ("pageAtIndex:", k_page as P),
        ("indexForPage:", k_index as P),
        ("string", k_text as P),
        ("dataRepresentation", k_data as P),
        ("writeToURL:", k_write as P),
        ("writeToFile:", k_write_path as P),
        ("documentAttributes", k_about as P),
        ("isLocked", k_locked as P),
        ("isEncrypted", k_locked as P),
    ]);
    let c = define_class("PDFPage", class("NSObject") as _);
    properties(c, Kind::Assign, &["pageRef", "document"]);
    methods(c as Id, &[
        ("boundsForBox:", k_box as P),
        ("drawWithBox:toContext:", k_draw as P),
        ("label", k_label as P),
        ("string", k_page_text as P),
        ("numberOfCharacters", k_letters as P),
        ("dataRepresentation", k_page_data as P),
    ]);
    for name in ["PDFDocument", "PDFPage"] {
        let c = class(name);
        syms.insert(format!("_OBJC_CLASS_$_{name}").leak(), c as usize);
        syms.insert(format!("_OBJC_METACLASS_$_{name}").leak(), obuntu_abi_objc::runtime::object_getClass(c) as usize);
    }
    let functions: &[(&'static str, P)] = &[
        ("_CGPDFDocumentCreateWithProvider", d_from_provider as P),
        ("_CGPDFDocumentCreateWithURL", d_from_url as P),
        ("_CGPDFDocumentGetNumberOfPages", d_count as P),
        ("_CGPDFDocumentGetPage", d_page as P),
        ("_CGPDFDocumentIsUnlocked", yes as P),
        ("_CGPDFDocumentIsEncrypted", no as P),
        ("_CGPDFDocumentAllowsPrinting", yes as P),
        ("_CGPDFDocumentAllowsCopying", yes as P),
        ("_CGPDFDocumentUnlockWithPassword", d_unlock as P),
        ("_CGPDFDocumentGetVersion", d_version as P),
        ("_CGPDFDocumentRetain", retain as P),
        ("_CGPDFDocumentRelease", release as P),
        ("_CGPDFPageGetBoxRect", p_box as P),
        ("_CGPDFPageGetDocument", p_document as P),
        ("_CGPDFPageGetPageNumber", p_number as P),
        ("_CGPDFPageGetRotationAngle", p_turned as P),
        ("_CGPDFPageGetDrawingTransform", p_transform as P),
        ("_CGPDFPageRetain", retain as P),
        ("_CGPDFPageRelease", release as P),
        ("_CGContextDrawPDFPage", draw as P),
        ("_CGDataConsumerCreate", c_app as P),
        ("_CGDataConsumerCreateWithCFData", c_data as P),
        ("_CGDataConsumerCreateWithURL", c_url as P),
        ("_CGDataConsumerRetain", retain as P),
        ("_CGDataConsumerRelease", release as P),
        ("_CGPDFContextCreate", w_create as P),
        ("_CGPDFContextCreateWithURL", w_create_url as P),
        ("_CGPDFContextBeginPage", w_begin as P),
        ("_CGPDFContextEndPage", w_end as P),
        ("_CGPDFContextClose", w_close as P),
        ("_CGContextBeginPage", w_begin_box as P),
        ("_CGContextEndPage", w_end as P),
        ("_CGContextRelease", w_release as P),
    ];
    syms.extend(functions.iter().map(|&(n, f)| (n, f as usize)));
}

#[cfg(test)]
mod tests {
    use super::*;
    use obuntu_bridge_cg::CGContext;

    fn pixel(c: &CGContext, x: usize, y: usize) -> [u8; 3] {
        let at = y * c.bytes_per_row + x * 4;
        c.pixels()[at..at + 3].try_into().unwrap()
    }

    #[test]
    fn what_is_drawn_can_be_read_back() {
        obuntu_abi_foundation::init_foundation_classes();
        register(&mut HashMap::new());
        let d = send(class("NSMutableData"), "data", &[]);
        let to = c_data(d);
        let c = w_create(to, &CGRect::new(0.0, 0.0, 200.0, 100.0), NIL);
        if c.is_null() {
            return eprintln!("SKIP: cairo is not here");
        }
        let draw_in = |c: *mut c_void, r: CGRect, colour: [f32; 3]| {
            let c = unsafe { &mut *(c as *mut CGContext) };
            c.set_rgb_fill_color(colour[0], colour[1], colour[2], 1.0);
            c.fill_rect(r);
        };
        // Red at the foot on the left, and nothing on the second page.
        w_begin(c, NIL);
        draw_in(c, CGRect::new(0.0, 0.0, 100.0, 50.0), [1.0, 0.0, 0.0]);
        w_end(c);
        w_begin(c, NIL);
        w_close(c);
        w_release(c);
        release(to);
        let bytes = bytes_of(d);
        assert!(bytes.starts_with(b"%PDF"));

        let doc = document(bytes.clone(), None);
        assert_eq!((d_count(doc), d_page(doc, 3)), (2, NIL));
        let page = d_page(doc, 1);
        assert_eq!((page, p_number(page), p_document(page)), (d_page(doc, 1), 1, doc));
        let b = p_box(page, 0);
        assert_eq!((b.size.width, b.size.height), (200.0, 100.0));
        let mut on = CGContext::new(200, 100);
        // As apps' contexts are, with y up.
        on.translate_ctm(0.0, 100.0);
        on.scale_ctm(1.0, -1.0);
        draw(&mut on as *mut CGContext as *mut c_void, page);
        assert_eq!((pixel(&on, 50, 75), pixel(&on, 150, 75), pixel(&on, 50, 25)), ([255, 0, 0], [0, 0, 0], [0, 0, 0]));

        // A page in a page: half as large in the upper right corner, over blue.
        let d = send(class("NSMutableData"), "data", &[]);
        let c = w_create(c_data(d), &CGRect::new(0.0, 0.0, 200.0, 100.0), NIL);
        w_begin(c, NIL);
        draw_in(c, CGRect::new(0.0, 0.0, 200.0, 100.0), [0.0, 0.0, 1.0]);
        let g = unsafe { &mut *(c as *mut CGContext) };
        g.save_gstate();
        g.translate_ctm(100.0, 50.0);
        g.scale_ctm(0.5, 0.5);
        draw(c, page);
        g.restore_gstate();
        w_release(c);
        let two = document(bytes_of(d), None);
        assert_eq!(d_count(two), 1);
        let pdf = pdf_of(two).unwrap();
        let (w, h, rgba) = pdf.picture(0, 1.0).unwrap();
        let at = |x: usize, y: usize| rgba[(y * w as usize + x) * 4..][..3].to_vec();
        assert_eq!((w, h, at(120, 40), at(120, 10), at(20, 80)), (200, 100, vec![255, 0, 0], vec![0, 0, 255], vec![0, 0, 255]));

        // PDFKit has the same.
        let k = send(send(class("PDFDocument"), "alloc", &[]), "initWithData:", &[data(&bytes) as usize]);
        let p = send(k, "pageAtIndex:", &[1]);
        assert_eq!((send(k, "pageCount", &[]) as usize, send(k, "indexForPage:", &[p as usize]) as usize, k_box(p, std::ptr::null(), 0).size.width), (2, 1, 200.0));
        assert!(send(send(class("PDFDocument"), "alloc", &[]), "initWithData:", &[data(b"no") as usize]).is_null());
        let t = p_transform(page, 0, CGRect::new(0.0, 0.0, 100.0, 100.0), 0, true);
        assert_eq!(t.apply(100.0, 50.0), (50.0, 50.0));
        let t = p_transform(page, 0, CGRect::new(0.0, 0.0, 100.0, 200.0), 90, true);
        // What was on the left is at the top.
        let (x, y) = t.apply(0.0, 50.0);
        assert!((x - 50.0).abs() < 1e-9 && (y - 200.0).abs() < 1e-9, "{x} {y}");
    }
}
