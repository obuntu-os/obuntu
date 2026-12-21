//! PDF and SVG artwork, drawn by the desktop's own libraries: poppler for PDF, librsvg for
//! SVG, both through cairo. They are loaded on first use, so nothing here is needed to
//! start an app that has no vector artwork.

use std::ffi::{c_char, c_int, c_void, CStr};
use std::sync::OnceLock;

pub struct Rendered {
    pub width: u32,
    pub height: u32,
    /// Straight-alpha RGBA, top row first.
    pub rgba: Vec<u8>,
}

extern "C" {
    fn dlopen(name: *const c_char, flags: c_int) -> *mut c_void;
    fn dlsym(handle: *mut c_void, name: *const c_char) -> *mut c_void;
}
const RTLD_NOW: c_int = 2;

fn library(name: &CStr) -> Option<usize> {
    let h = unsafe { dlopen(name.as_ptr(), RTLD_NOW) };
    (!h.is_null()).then_some(h as usize)
}

macro_rules! functions {
    ($(#[$doc:meta])* $table:ident from $lib:literal { $($name:ident: fn($($arg:ty),*) $(-> $ret:ty)?;)* }) => {
        $(#[$doc])*
        struct $table { $($name: unsafe extern "C" fn($($arg),*) $(-> $ret)?,)* }
        impl $table {
            fn get() -> Option<&'static $table> {
                static T: OnceLock<Option<$table>> = OnceLock::new();
                T.get_or_init(|| {
                    let lib = library($lib)? as *mut c_void;
                    Some($table { $($name: {
                        let sym = concat!(stringify!($name), "\0");
                        let p = unsafe { dlsym(lib, sym.as_ptr() as *const c_char) };
                        if p.is_null() {
                            return None;
                        }
                        // The declared signatures are the libraries' stable C ABI.
                        unsafe { std::mem::transmute::<*mut c_void, unsafe extern "C" fn($($arg),*) $(-> $ret)?>(p) }
                    },)* })
                }).as_ref()
            }
        }
    };
}

type Ptr = *mut c_void;

functions! {
    Cairo from c"libcairo.so.2" {
        cairo_image_surface_create: fn(c_int, c_int, c_int) -> Ptr;
        cairo_image_surface_get_data: fn(Ptr) -> *mut u8;
        cairo_image_surface_get_stride: fn(Ptr) -> c_int;
        cairo_surface_flush: fn(Ptr);
        cairo_surface_status: fn(Ptr) -> c_int;
        cairo_surface_destroy: fn(Ptr);
        cairo_create: fn(Ptr) -> Ptr;
        cairo_status: fn(Ptr) -> c_int;
        cairo_scale: fn(Ptr, f64, f64);
        cairo_destroy: fn(Ptr);
    }
}
functions! {
    GLib from c"libglib-2.0.so.0" {
        g_bytes_new: fn(*const u8, usize) -> Ptr;
        g_bytes_unref: fn(Ptr);
    }
}
functions! {
    GObject from c"libgobject-2.0.so.0" {
        g_object_unref: fn(Ptr);
    }
}
functions! {
    Poppler from c"libpoppler-glib.so.8" {
        poppler_document_new_from_bytes: fn(Ptr, *const c_char, *mut Ptr) -> Ptr;
        poppler_document_get_page: fn(Ptr, c_int) -> Ptr;
        poppler_page_get_size: fn(Ptr, *mut f64, *mut f64);
        poppler_page_render: fn(Ptr, Ptr);
    }
}
functions! {
    Rsvg from c"librsvg-2.so.2" {
        rsvg_handle_new_from_data: fn(*const u8, usize, *mut Ptr) -> Ptr;
        rsvg_handle_get_intrinsic_size_in_pixels: fn(Ptr, *mut f64, *mut f64) -> c_int;
        rsvg_handle_render_document: fn(Ptr, Ptr, *const [f64; 4], *mut Ptr) -> c_int;
    }
}

pub fn is_pdf(data: &[u8]) -> bool {
    data.starts_with(b"%PDF")
}

pub fn is_svg(data: &[u8]) -> bool {
    let head = &data[..data.len().min(1024)];
    head.trim_ascii_start().starts_with(b"<") && head.windows(4).any(|w| w == b"<svg")
}

/// Draws the first page of a PDF, or an SVG document, at `scale` pixels per point.
pub fn render(data: &[u8], scale: f64) -> Option<Rendered> {
    if is_pdf(data) {
        pdf(data, scale)
    } else if is_svg(data) {
        svg(data, scale)
    } else {
        None
    }
}

/// Runs `paint` on a transparent canvas of `w` x `h` points and returns its pixels.
fn canvas(w: f64, h: f64, scale: f64, paint: impl FnOnce(Ptr) -> bool) -> Option<Rendered> {
    let (pw, ph) = ((w * scale).ceil(), (h * scale).ceil());
    if !(1.0..=16384.0).contains(&pw) || !(1.0..=16384.0).contains(&ph) {
        return None;
    }
    let cairo = Cairo::get()?;
    unsafe {
        let surface = (cairo.cairo_image_surface_create)(0, pw as c_int, ph as c_int);
        let cr = (cairo.cairo_create)(surface);
        (cairo.cairo_scale)(cr, scale, scale);
        let drawn = paint(cr) && (cairo.cairo_status)(cr) == 0;
        (cairo.cairo_destroy)(cr);
        (cairo.cairo_surface_flush)(surface);
        let data = (cairo.cairo_image_surface_get_data)(surface);
        let result = (drawn && (cairo.cairo_surface_status)(surface) == 0 && !data.is_null()).then(|| {
            let stride = (cairo.cairo_image_surface_get_stride)(surface) as usize;
            let mut rgba = Vec::with_capacity(pw as usize * ph as usize * 4);
            for y in 0..ph as usize {
                let row = std::slice::from_raw_parts(data.add(y * stride), pw as usize * 4);
                for px in row.chunks_exact(4) {
                    // CAIRO_FORMAT_ARGB32: native-endian, premultiplied.
                    let v = u32::from_ne_bytes([px[0], px[1], px[2], px[3]]);
                    let a = v >> 24;
                    let un = |c: u32| if a == 0 { 0 } else { ((c * 255 + a / 2) / a).min(255) as u8 };
                    rgba.extend_from_slice(&[un(v >> 16 & 255), un(v >> 8 & 255), un(v & 255), a as u8]);
                }
            }
            Rendered { width: pw as u32, height: ph as u32, rgba }
        });
        (cairo.cairo_surface_destroy)(surface);
        result
    }
}

fn pdf(data: &[u8], scale: f64) -> Option<Rendered> {
    let (glib, gobject, poppler) = (GLib::get()?, GObject::get()?, Poppler::get()?);
    unsafe {
        let bytes = (glib.g_bytes_new)(data.as_ptr(), data.len());
        let doc = (poppler.poppler_document_new_from_bytes)(bytes, std::ptr::null(), std::ptr::null_mut());
        (glib.g_bytes_unref)(bytes);
        if doc.is_null() {
            return None;
        }
        let page = (poppler.poppler_document_get_page)(doc, 0);
        let result = (!page.is_null())
            .then(|| {
                let (mut w, mut h) = (0.0, 0.0);
                (poppler.poppler_page_get_size)(page, &mut w, &mut h);
                let r = canvas(w, h, scale, |cr| {
                    (poppler.poppler_page_render)(page, cr);
                    true
                });
                (gobject.g_object_unref)(page);
                r
            })
            .flatten();
        (gobject.g_object_unref)(doc);
        result
    }
}

fn svg(data: &[u8], scale: f64) -> Option<Rendered> {
    let (gobject, rsvg) = (GObject::get()?, Rsvg::get()?);
    unsafe {
        let handle = (rsvg.rsvg_handle_new_from_data)(data.as_ptr(), data.len(), std::ptr::null_mut());
        if handle.is_null() {
            return None;
        }
        let (mut w, mut h) = (0.0, 0.0);
        let sized = (rsvg.rsvg_handle_get_intrinsic_size_in_pixels)(handle, &mut w, &mut h) != 0;
        let result = sized
            .then(|| {
                let viewport = [0.0, 0.0, w, h];
                canvas(w, h, scale, |cr| (rsvg.rsvg_handle_render_document)(handle, cr, &viewport, std::ptr::null_mut()) != 0)
            })
            .flatten();
        (gobject.g_object_unref)(handle);
        result
    }
}
