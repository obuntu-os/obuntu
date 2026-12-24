//! Contexts whose drawing becomes the pages of a PDF.
//!
//! What an app draws itself is there as a picture fine enough for paper; the pages of other
//! PDFs it draws stay what they are, with their text and shapes.

use crate::libs::{Cairo, Matrix, Pdf, Ptr};
use obuntu_bridge_cg::{CGContext, CGPoint, CGRect};
use std::collections::HashMap;
use std::ffi::{c_int, c_uint, c_void};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};

/// Dots in a point: 300 in an inch.
const FINE: f64 = 300.0 / 72.0;
const LARGEST: f64 = 12000.0;

struct Picture {
    x: usize,
    y: usize,
    w: usize,
    h: usize,
    /// Premultiplied, as cairo has it.
    data: Vec<u8>,
}
enum Part {
    Picture(Picture),
    Page { of: Arc<Pdf>, index: usize, at: Matrix },
}
struct Page {
    size: (f64, f64),
    scale: f64,
    parts: Vec<Part>,
}
/// Where the finished PDF goes.
pub type Done = Box<dyn FnOnce(Vec<u8>) + Send>;
struct Output {
    size: (f64, f64),
    scale: f64,
    open: Option<Vec<Part>>,
    pages: Vec<Page>,
    done: Option<Done>,
}
fn outputs() -> MutexGuard<'static, HashMap<usize, Output>> {
    static O: OnceLock<Mutex<HashMap<usize, Output>>> = OnceLock::new();
    O.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner())
}
fn context<'a>(c: *mut c_void) -> &'a mut CGContext {
    unsafe { &mut *(c as *mut CGContext) }
}
pub fn is_ours(c: *mut c_void) -> bool {
    outputs().contains_key(&(c as usize))
}

/// A new context for pages of a size in points; null when the libraries are not there.
pub fn create(size: (f64, f64), done: Done) -> *mut c_void {
    if Cairo::get().is_none() {
        return std::ptr::null_mut();
    }
    let size = (size.0.clamp(1.0, 14400.0), size.1.clamp(1.0, 14400.0));
    let scale = FINE.min(LARGEST / size.0.max(size.1));
    let (w, h) = ((size.0 * scale).ceil() as usize, (size.1 * scale).ceil() as usize);
    let space = obuntu_bridge_cg::cg_color_space_create_device_rgb();
    const PREMULTIPLIED_LAST: u32 = 1;
    let c = obuntu_bridge_cg::cg_bitmap_context_create(std::ptr::null_mut(), w, h, 8, w * 4, space, PREMULTIPLIED_LAST);
    obuntu_bridge_cg::cg_color_space_release(space);
    if !c.is_null() {
        context(c).scale_ctm(scale, scale);
        outputs().insert(c as usize, Output { size, scale, open: None, pages: Vec::new(), done: Some(done) });
    }
    c
}
/// Takes what was drawn since the last time off the context, leaving it empty.
fn lift(c: *mut c_void) -> Option<Picture> {
    let c = context(c);
    let (w, h, row) = (c.width as usize, c.height as usize, c.bytes_per_row);
    let pixels = c.pixels_mut();
    let used = |y: usize| pixels[y * row..y * row + w * 4].iter().any(|b| *b != 0);
    let top = (0..h).find(|&y| used(y))?;
    let foot = (top..h).rev().find(|&y| used(y))? + 1;
    let column = |x: usize| (top..foot).any(|y| pixels[y * row + x * 4..y * row + x * 4 + 4] != [0; 4]);
    let left = (0..w).find(|&x| column(x))?;
    let right = (left..w).rev().find(|&x| column(x))? + 1;
    let data = (top..foot).flat_map(|y| pixels[y * row + left * 4..y * row + right * 4].chunks_exact(4)).flat_map(|p| (u32::from_be_bytes([p[3], p[0], p[1], p[2]])).to_ne_bytes()).collect();
    pixels.fill(0);
    Some(Picture { x: left, y: top, w: right - left, h: foot - top, data })
}
pub fn begin_page(c: *mut c_void) {
    end_page(c);
    context(c).pixels_mut().fill(0);
    context(c).save_gstate();
    if let Some(o) = outputs().get_mut(&(c as usize)) {
        o.open = Some(Vec::new());
    }
}
pub fn end_page(c: *mut c_void) {
    if !outputs().get(&(c as usize)).is_some_and(|o| o.open.is_some()) {
        return;
    }
    let last = lift(c);
    context(c).restore_gstate();
    if let Some(o) = outputs().get_mut(&(c as usize)) {
        let mut parts = o.open.take().unwrap_or_default();
        parts.extend(last.map(Part::Picture));
        o.pages.push(Page { size: o.size, scale: o.scale, parts });
    }
}
/// Draws a page of a PDF into one of these contexts; false if it is another sort of context.
pub fn draw_page(c: *mut c_void, of: &Arc<Pdf>, index: usize) -> bool {
    let Some((_, tall)) = outputs().get(&(c as usize)).filter(|o| o.open.is_some()).map(|o| o.size) else { return false };
    let Some(&(_, h)) = of.pages.get(index) else { return true };
    let before = lift(c);
    // From the page, its top at 0, to what is drawn with now, and from there to the paper.
    let scale = outputs()[&(c as usize)].scale;
    let m = context(c).get_ctm();
    let to = |x: f64, y: f64| {
        let (px, py) = m.apply(x, h - y);
        (px / scale, tall - py / scale)
    };
    let (o, x, y) = (to(0.0, 0.0), to(1.0, 0.0), to(0.0, 1.0));
    let at = [x.0 - o.0, x.1 - o.1, y.0 - o.0, y.1 - o.1, o.0, o.1];
    if let Some(parts) = outputs().get_mut(&(c as usize)).and_then(|o| o.open.as_mut()) {
        parts.extend(before.map(Part::Picture));
        parts.push(Part::Page { of: of.clone(), index, at });
    }
    true
}
/// Ends a document and hands it over. Its context stays until it is released.
pub fn close(c: *mut c_void) {
    end_page(c);
    let o = outputs().get_mut(&(c as usize)).and_then(|o| Some((std::mem::take(&mut o.pages), o.done.take()?)));
    if let Some((pages, done)) = o {
        done(write(&pages).unwrap_or_default());
    }
}
/// For a context that goes.
pub fn forget(c: *mut c_void) {
    if is_ours(c) {
        close(c);
        outputs().remove(&(c as usize));
    }
}

fn write(pages: &[Page]) -> Option<Vec<u8>> {
    let c = Cairo::get()?;
    extern "C" fn take(to: Ptr, b: *const u8, n: c_uint) -> c_int {
        unsafe { (*(to as *mut Vec<u8>)).extend_from_slice(std::slice::from_raw_parts(b, n as usize)) };
        0
    }
    let mut out: Vec<u8> = Vec::new();
    let first = pages.first().map_or((612.0, 792.0), |p| p.size);
    unsafe {
        let s = (c.cairo_pdf_surface_create_for_stream)(take, &raw mut out as Ptr, first.0, first.1);
        let cr = (c.cairo_create)(s);
        for p in pages {
            (c.cairo_pdf_surface_set_size)(s, p.size.0, p.size.1);
            for part in &p.parts {
                (c.cairo_save)(cr);
                match part {
                    Part::Page { of, index, at } => {
                        (c.cairo_transform)(cr, at);
                        let (w, h) = of.pages[*index];
                        (c.cairo_rectangle)(cr, 0.0, 0.0, w, h);
                        (c.cairo_clip)(cr);
                        of.draw(*index, cr, true);
                    }
                    Part::Picture(i) => {
                        const ARGB: c_int = 0;
                        let image = (c.cairo_image_surface_create_for_data)(i.data.as_ptr() as *mut u8, ARGB, i.w as c_int, i.h as c_int, (i.w * 4) as c_int);
                        (c.cairo_transform)(cr, &[1.0 / p.scale, 0.0, 0.0, 1.0 / p.scale, 0.0, 0.0]);
                        (c.cairo_set_source_surface)(cr, image, i.x as f64, i.y as f64);
                        (c.cairo_paint)(cr);
                        // It is written now, while its dots are there.
                        (c.cairo_surface_destroy)(image);
                    }
                }
                (c.cairo_restore)(cr);
            }
            (c.cairo_show_page)(cr);
        }
        let fine = (c.cairo_status)(cr) == 0;
        (c.cairo_destroy)(cr);
        (c.cairo_surface_finish)(s);
        let fine = fine && (c.cairo_surface_status)(s) == 0;
        (c.cairo_surface_destroy)(s);
        fine.then_some(out)
    }
}

/// Draws a page of a PDF into any context, its foot at 0, 0 and y up.
pub fn draw_into(c: *mut c_void, of: &Arc<Pdf>, index: usize) {
    if c.is_null() || draw_page(c, of, index) {
        return;
    }
    let Some(&(w, h)) = of.pages.get(index) else { return };
    let m = context(c).get_ctm();
    let scale = (m.a * m.d - m.b * m.c).abs().sqrt().clamp(0.05, 16.0);
    if let Some((width, height, rgba)) = of.picture(index, scale) {
        let image = obuntu_bridge_cg::CGImage { width, height, rgba };
        context(c).draw_image_from_foot(CGRect::new(0.0, 0.0, w, h), &image);
    }
}
pub fn middle(r: CGRect) -> CGPoint {
    CGPoint { x: r.origin.x + r.size.width / 2.0, y: r.origin.y + r.size.height / 2.0 }
}
