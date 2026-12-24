//! The desktop's libraries for PDF: poppler reads and draws, cairo writes. They are loaded on
//! first use, so an app that has no PDF does without them.

use std::ffi::{c_char, c_int, c_uint, c_void, CStr};
use std::sync::{Arc, Mutex, OnceLock};

pub type Ptr = *mut c_void;
extern "C" {
    fn dlopen(name: *const c_char, flags: c_int) -> Ptr;
    fn dlsym(handle: Ptr, name: *const c_char) -> Ptr;
}

macro_rules! library {
    ($table:ident from $lib:literal { $($name:ident: fn($($arg:ty),*) $(-> $ret:ty)?;)* }) => {
        pub struct $table { $(pub $name: unsafe extern "C" fn($($arg),*) $(-> $ret)?,)* }
        impl $table {
            pub fn get() -> Option<&'static $table> {
                static T: OnceLock<Option<$table>> = OnceLock::new();
                T.get_or_init(|| {
                    const NOW: c_int = 2;
                    let lib = unsafe { dlopen($lib.as_ptr(), NOW) };
                    if lib.is_null() {
                        return None;
                    }
                    Some($table { $($name: {
                        let p = unsafe { dlsym(lib, concat!(stringify!($name), "\0").as_ptr() as *const c_char) };
                        if p.is_null() {
                            return None;
                        }
                        // As the library's headers have it, which stays the same.
                        unsafe { std::mem::transmute::<Ptr, unsafe extern "C" fn($($arg),*) $(-> $ret)?>(p) }
                    },)* })
                }).as_ref()
            }
        }
    };
}
/// `cairo_matrix_t`: xx, yx, xy, yy, x0, y0.
pub type Matrix = [f64; 6];
pub type Write = extern "C" fn(Ptr, *const u8, c_uint) -> c_int;
library! {
    Cairo from c"libcairo.so.2" {
        cairo_image_surface_create: fn(c_int, c_int, c_int) -> Ptr;
        cairo_image_surface_create_for_data: fn(*mut u8, c_int, c_int, c_int, c_int) -> Ptr;
        cairo_image_surface_get_data: fn(Ptr) -> *mut u8;
        cairo_image_surface_get_stride: fn(Ptr) -> c_int;
        cairo_pdf_surface_create_for_stream: fn(Write, Ptr, f64, f64) -> Ptr;
        cairo_pdf_surface_set_size: fn(Ptr, f64, f64);
        cairo_surface_flush: fn(Ptr);
        cairo_surface_finish: fn(Ptr);
        cairo_surface_status: fn(Ptr) -> c_int;
        cairo_surface_destroy: fn(Ptr);
        cairo_create: fn(Ptr) -> Ptr;
        cairo_status: fn(Ptr) -> c_int;
        cairo_destroy: fn(Ptr);
        cairo_save: fn(Ptr);
        cairo_restore: fn(Ptr);
        cairo_transform: fn(Ptr, *const Matrix);
        cairo_rectangle: fn(Ptr, f64, f64, f64, f64);
        cairo_clip: fn(Ptr);
        cairo_set_source_surface: fn(Ptr, Ptr, f64, f64);
        cairo_paint: fn(Ptr);
        cairo_show_page: fn(Ptr);
    }
}
library! {
    GLib from c"libglib-2.0.so.0" {
        g_bytes_new: fn(*const u8, usize) -> Ptr;
        g_bytes_unref: fn(Ptr);
        g_free: fn(Ptr);
    }
}
library! {
    GObject from c"libgobject-2.0.so.0" {
        g_object_unref: fn(Ptr);
    }
}
library! {
    Poppler from c"libpoppler-glib.so.8" {
        poppler_document_new_from_bytes: fn(Ptr, *const c_char, *mut Ptr) -> Ptr;
        poppler_document_get_n_pages: fn(Ptr) -> c_int;
        poppler_document_get_page: fn(Ptr, c_int) -> Ptr;
        poppler_document_get_title: fn(Ptr) -> *mut c_char;
        poppler_page_get_size: fn(Ptr, *mut f64, *mut f64);
        poppler_page_render: fn(Ptr, Ptr);
        poppler_page_render_for_printing: fn(Ptr, Ptr);
        poppler_page_get_text: fn(Ptr) -> *mut c_char;
    }
}

/// A PDF that is open. Its library is asked one thing at a time.
pub struct Pdf {
    document: Mutex<usize>,
    pub bytes: Vec<u8>,
    /// Width and height of each page, as it is shown.
    pub pages: Vec<(f64, f64)>,
}
impl Drop for Pdf {
    fn drop(&mut self) {
        if let (Some(g), Ok(d)) = (GObject::get(), self.document.get_mut()) {
            unsafe { (g.g_object_unref)(*d as Ptr) };
        }
    }
}
impl Pdf {
    pub fn open(bytes: Vec<u8>, password: Option<&CStr>) -> Option<Arc<Pdf>> {
        let (g, p) = (GLib::get()?, Poppler::get()?);
        let document = unsafe {
            let b = (g.g_bytes_new)(bytes.as_ptr(), bytes.len());
            let d = (p.poppler_document_new_from_bytes)(b, password.map_or(std::ptr::null(), CStr::as_ptr), std::ptr::null_mut());
            (g.g_bytes_unref)(b);
            d
        };
        if document.is_null() {
            return None;
        }
        let mut pdf = Pdf { document: Mutex::new(document as usize), bytes, pages: Vec::new() };
        let n = unsafe { (p.poppler_document_get_n_pages)(document) };
        pdf.pages = (0..n.max(0) as usize)
            .map(|i| {
                let (mut w, mut h) = (0.0, 0.0);
                pdf.page(i, |page| unsafe { (p.poppler_page_get_size)(page, &mut w, &mut h) });
                (w, h)
            })
            .collect();
        Some(Arc::new(pdf))
    }
    fn page<R>(&self, i: usize, f: impl FnOnce(Ptr) -> R) -> Option<R> {
        let d = self.document.lock().unwrap_or_else(|e| e.into_inner());
        let (o, p) = (GObject::get()?, Poppler::get()?);
        let page = unsafe { (p.poppler_document_get_page)(*d as Ptr, i as c_int) };
        if page.is_null() {
            return None;
        }
        let r = f(page);
        unsafe { (o.g_object_unref)(page) };
        Some(r)
    }
    /// Draws a page, its top left corner at 0, 0 and y down.
    pub fn draw(&self, i: usize, to: Ptr, for_paper: bool) {
        let Some(p) = Poppler::get() else { return };
        self.page(i, |page| unsafe { if for_paper { (p.poppler_page_render_for_printing)(page, to) } else { (p.poppler_page_render)(page, to) } });
    }
    pub fn text(&self, i: usize) -> String {
        let Some(p) = Poppler::get() else { return String::new() };
        self.page(i, |page| taken(unsafe { (p.poppler_page_get_text)(page) })).unwrap_or_default()
    }
    pub fn title(&self) -> String {
        let d = self.document.lock().unwrap_or_else(|e| e.into_inner());
        Poppler::get().map_or(String::new(), |p| taken(unsafe { (p.poppler_document_get_title)(*d as Ptr) }))
    }
    /// Part of a page as a picture, `scale` dots to a point: RGBA, the top row first.
    pub fn picture(&self, i: usize, scale: f64) -> Option<(u32, u32, Vec<u8>)> {
        const LARGEST: f64 = 16384.0;
        let (w, h) = *self.pages.get(i)?;
        let (pw, ph) = ((w * scale).ceil().clamp(1.0, LARGEST), (h * scale).ceil().clamp(1.0, LARGEST));
        let c = Cairo::get()?;
        const ARGB: c_int = 0;
        unsafe {
            let s = (c.cairo_image_surface_create)(ARGB, pw as c_int, ph as c_int);
            let cr = (c.cairo_create)(s);
            (c.cairo_transform)(cr, &[pw / w, 0.0, 0.0, ph / h, 0.0, 0.0]);
            self.draw(i, cr, false);
            (c.cairo_destroy)(cr);
            (c.cairo_surface_flush)(s);
            let data = (c.cairo_image_surface_get_data)(s);
            let r = (!data.is_null() && (c.cairo_surface_status)(s) == 0).then(|| {
                let row = (c.cairo_image_surface_get_stride)(s) as usize;
                let rows = (0..ph as usize).flat_map(|y| std::slice::from_raw_parts(data.add(y * row), pw as usize * 4).chunks_exact(4));
                rows.flat_map(|p| {
                    let v = u32::from_ne_bytes([p[0], p[1], p[2], p[3]]);
                    let a = v >> 24;
                    let whole = |c: u32| if a == 0 { 0 } else { ((c * 255 + a / 2) / a).min(255) as u8 };
                    [whole(v >> 16 & 255), whole(v >> 8 & 255), whole(v & 255), a as u8]
                })
                .collect()
            });
            (c.cairo_surface_destroy)(s);
            r.map(|rgba| (pw as u32, ph as u32, rgba))
        }
    }
}
fn taken(t: *mut c_char) -> String {
    if t.is_null() {
        return String::new();
    }
    let s = unsafe { CStr::from_ptr(t) }.to_string_lossy().into_owned();
    if let Some(g) = GLib::get() {
        unsafe { (g.g_free)(t as Ptr) };
    }
    s
}
