//! `CIImage`, `CIContext`, `CIFilter`, `CIColor` and `CIVector`, as apps know them.
//!
//! Not provided: `CIKernel` and `CIDetector`, drawing straight into a Metal texture, and more
//! than eight bits of each colour in what is given back.

use crate::filters::{self, Given, Usual};
use crate::steps::*;
use obuntu_abi_darwin::guest_call::{call_c, call_c_for_pair};
use obuntu_abi_foundation::payload::{override_class_method, override_method, subclass};
use obuntu_abi_foundation::props::{property, Kind};
use obuntu_abi_foundation::support::*;
use obuntu_abi_objc::variadic::{EntryFrame, VaArgs};
use obuntu_abi_objc::variadic_entry;
use obuntu_bridge_cg::types::{CGAffineTransform, CGColor, CGImage, CGPoint, CGRect, CGSize};
use std::collections::HashMap;
use std::ffi::{c_char, c_void, CStr};
use std::sync::{Arc, OnceLock};

const IMAGE: &str = "CIImage";
const CONTEXT: &str = "CIContext";
const FILTER: &str = "CIFilter";
/// The filters that are here, as an app may make others of `CIFilter`.
const OWN_FILTER: &str = "OBCIBuiltInFilter";

#[derive(Default)]
struct CiImage {
    step: Option<Image>,
    /// What it was made from, for who asks.
    picture: Held,
    url: Held,
    buffer: Held,
    properties: Held,
}
fn step(i: Id) -> Option<Image> {
    if is_a(i, IMAGE) { with::<CiImage, _>(i, |i| Some(i.step.clone().unwrap_or_else(|| Arc::new(Step::Nothing)))) } else { None }
}
fn image(s: Image) -> Id {
    make(class(IMAGE), CiImage { step: Some(s), ..Default::default() })
}
/// The object that a class method gives is new, and one that `init` gives is the one it had.
fn into(this: Id, i: CiImage) -> Id {
    if is_class(this) {
        return make(this, i);
    }
    with::<CiImage, _>(this, |t| *t = i);
    this
}
fn is_class(o: Id) -> bool {
    obuntu_abi_objc::runtime::is_known_objc_class(o as usize)
}
fn refused(this: Id) -> Id {
    if !is_class(this) {
        Held::owned(this);
    }
    NIL
}
fn area_of(r: CGRect) -> Area {
    if r.size.width >= f64::MAX / 2.0 || r.size.height >= f64::MAX / 2.0 { Area::EVERYWHERE } else { Area::new(r.origin.x, r.origin.y, r.size.width, r.size.height) }
}
fn six(t: CGAffineTransform) -> [f64; 6] {
    [t.a, t.b, t.c, t.d, t.tx, t.ty]
}
fn picture(p: *const c_void) -> Option<Image> {
    let p = unsafe { (p as *const CGImage).as_ref() }?;
    (p.rgba.len() >= p.width as usize * p.height as usize * 4).then(|| Arc::new(Step::Picture(Source { w: p.width, h: p.height, rgba: p.rgba.clone(), is_colour: true })) as Image)
}
fn bytes_of(d: Id) -> Vec<u8> {
    if d.is_null() {
        return Vec::new();
    }
    let (at, n) = (send(d, "bytes", &[]) as *const u8, send(d, "length", &[]) as usize);
    if at.is_null() { Vec::new() } else { unsafe { std::slice::from_raw_parts(at, n) }.to_vec() }
}
fn data(b: &[u8]) -> Id {
    send(class("NSData"), "dataWithBytes:length:", &[b.as_ptr() as usize, b.len()])
}
fn decoded(b: &[u8]) -> Option<Image> {
    let d = obuntu_bridge_cg::image_decode::decode_image(b)?;
    Some(Arc::new(Step::Picture(Source { w: d.width, h: d.height, rgba: d.rgba, is_colour: true })))
}
fn number(n: f64) -> Id {
    obuntu_abi_foundation::values::nsnumber_double(n)
}

// ---------------------------------------------------------------- What a picture is made from

extern "C-unwind" fn i_picture(this: Id, _: Sel, p: *const c_void) -> Id {
    match picture(p) {
        Some(s) => into(this, CiImage { step: Some(s), picture: Held::new(p as Id), ..Default::default() }),
        None => refused(this),
    }
}
extern "C-unwind" fn i_picture_options(this: Id, s: Sel, p: *const c_void, _options: Id) -> Id {
    i_picture(this, s, p)
}
extern "C-unwind" fn i_data(this: Id, _: Sel, d: Id) -> Id {
    decoded(&bytes_of(d)).map_or_else(|| refused(this), |s| into(this, CiImage { step: Some(s), ..Default::default() }))
}
extern "C-unwind" fn i_data_options(this: Id, s: Sel, d: Id, _options: Id) -> Id {
    i_data(this, s, d)
}
extern "C-unwind" fn i_url(this: Id, _: Sel, url: Id) -> Id {
    let read = string(send(url, "path", &[])).and_then(|p| std::fs::read(p).ok()).and_then(|b| decoded(&b));
    read.map_or_else(|| refused(this), |s| into(this, CiImage { step: Some(s), url: Held::new(url), ..Default::default() }))
}
extern "C-unwind" fn i_url_options(this: Id, s: Sel, url: Id, _options: Id) -> Id {
    i_url(this, s, url)
}
extern "C-unwind" fn i_colour(this: Id, _: Sel, c: Id) -> Id {
    let c = rgba_of(c);
    into(this, CiImage { step: Some(Arc::new(Step::Made(Area::EVERYWHERE, Box::new(move |_, _, w| w.colour(c))))), ..Default::default() })
}
extern "C-unwind" fn i_empty(this: Id, _: Sel) -> Id {
    into(this, CiImage::default())
}
extern "C-unwind" fn i_buffer(this: Id, _: Sel, b: Id) -> Id {
    read_buffer(b).map_or_else(|| refused(this), |s| into(this, CiImage { step: Some(s), buffer: Held::new(b), ..Default::default() }))
}
extern "C-unwind" fn i_buffer_options(this: Id, s: Sel, b: Id, _options: Id) -> Id {
    i_buffer(this, s, b)
}
extern "C-unwind" fn i_surface(this: Id, _: Sel, s: *mut c_void) -> Id {
    let mut b: usize = 0;
    cv(CREATE_IN_SURFACE, &[0, s as u64, 0, &raw mut b as u64]);
    let b = Held::owned(b as Id);
    read_buffer(b.get()).map_or_else(|| refused(this), |s| into(this, CiImage { step: Some(s), ..Default::default() }))
}
extern "C-unwind" fn i_surface_options(this: Id, s: Sel, surface: *mut c_void, _options: Id) -> Id {
    i_surface(this, s, surface)
}
extern "C-unwind" fn i_bitmap(this: Id, _: Sel, d: Id, row: usize, size: CGSize, format: i32, _space: Id) -> Id {
    let (b, w, h) = (bytes_of(d), size.width as usize, size.height as usize);
    let Some(f) = Layout::of(format).filter(|f| w > 0 && h > 0 && row >= w * f.long && b.len() >= row * (h - 1) + w * f.long) else { return refused(this) };
    let rgba = (0..h).flat_map(|y| b[y * row..].chunks_exact(f.long).take(w).flat_map(|p| f.read(p)).collect::<Vec<_>>()).collect();
    into(this, CiImage { step: Some(Arc::new(Step::Picture(Source { w: w as u32, h: h as u32, rgba, is_colour: true }))), ..Default::default() })
}

// ---------------------------------------------------------------- What is made of it

extern "C-unwind" fn i_extent(this: Id, _: Sel) -> CGRect {
    let a = step(this).map_or(Area::NOTHING, |s| s.area());
    if a.is_empty() {
        // `CGRectNull`.
        return CGRect::new(f64::INFINITY, f64::INFINITY, 0.0, 0.0);
    }
    CGRect::new(a.x, a.y, a.w, a.h)
}
fn next(this: Id, f: impl FnOnce(Image) -> Image) -> Id {
    step(this).map_or(NIL, |s| image(f(s)))
}
extern "C-unwind" fn i_moved(this: Id, _: Sel, t: CGAffineTransform) -> Id {
    next(this, |s| moved(s, six(t), false))
}
extern "C-unwind" fn i_moved_well(this: Id, _: Sel, t: CGAffineTransform, _well: bool) -> Id {
    next(this, |s| moved(s, six(t), false))
}
extern "C-unwind" fn i_cut(this: Id, _: Sel, r: CGRect) -> Id {
    next(this, |s| cut(s, area_of(r)))
}
extern "C-unwind" fn i_held(this: Id, _: Sel) -> Id {
    next(this, |s| {
        let a = s.area();
        Arc::new(Step::Held(s, a))
    })
}
extern "C-unwind" fn i_held_to(this: Id, _: Sel, r: CGRect) -> Id {
    next(this, |s| Arc::new(Step::Held(s, area_of(r))))
}
extern "C-unwind" fn i_over(this: Id, _: Sel, under: Id) -> Id {
    match step(under) {
        Some(u) => next(this, |s| filters::over_another(s, u)),
        None => this,
    }
}
extern "C-unwind" fn i_filter(this: Id, _: Sel, name: Id, inputs: Id) -> Id {
    let f = new_filter(&string(name).unwrap_or_default());
    if f.is_null() {
        return NIL;
    }
    send(f, "setValue:forKey:", &[this as usize, text("inputImage") as usize]);
    give_all(f, inputs);
    send(f, "outputImage", &[])
}
extern "C-unwind" fn i_filter_plain(this: Id, s: Sel, name: Id) -> Id {
    i_filter(this, s, name, NIL)
}
extern "C-unwind" fn i_blurred(this: Id, _: Sel, sigma: f64) -> Id {
    next(this, |s| if sigma > 0.0 { Arc::new(Step::Blurred(s, sigma, sigma)) } else { s })
}
extern "C-unwind" fn i_covered(this: Id, _: Sel) -> Id {
    next(this, |s| Arc::new(Step::Colours(s, Box::new(|c, _| covered(c)))))
}
extern "C-unwind" fn i_uncovered(this: Id, _: Sel) -> Id {
    next(this, |s| Arc::new(Step::Colours(s, Box::new(|c, _| plain(c)))))
}
extern "C-unwind" fn i_solid(this: Id, _: Sel, r: CGRect) -> Id {
    next(this, |s| cut(Arc::new(Step::Colours(s, Box::new(|c, _| [c[0], c[1], c[2], 1.0]))), area_of(r)))
}
extern "C-unwind" fn i_nearest(this: Id, _: Sel) -> Id {
    // It is how it is moved after this that matters, which holds for the picture itself.
    next(this, |s| s)
}
/// The eight ways a camera may be held: 1 is upright.
fn way(n: isize, a: Area) -> [f64; 6] {
    let (w, h) = (a.w, a.h);
    match n {
        2 => [-1.0, 0.0, 0.0, 1.0, w, 0.0],
        3 => [-1.0, 0.0, 0.0, -1.0, w, h],
        4 => [1.0, 0.0, 0.0, -1.0, 0.0, h],
        5 => [0.0, -1.0, -1.0, 0.0, h, w],
        6 => [0.0, -1.0, 1.0, 0.0, 0.0, w],
        7 => [0.0, 1.0, 1.0, 0.0, 0.0, 0.0],
        8 => [0.0, 1.0, -1.0, 0.0, h, 0.0],
        _ => [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
    }
}
extern "C-unwind" fn i_turned(this: Id, _: Sel, n: i32) -> Id {
    next(this, |s| {
        let a = s.area();
        moved(s, way(n as isize, a), false)
    })
}
extern "C-unwind" fn i_turn_for(this: Id, _: Sel, n: i32) -> CGAffineTransform {
    let m = way(n as isize, step(this).map_or(Area::NOTHING, |s| s.area()));
    CGAffineTransform { a: m[0], b: m[1], c: m[2], d: m[3], tx: m[4], ty: m[5] }
}
extern "C-unwind" fn i_with_properties(this: Id, _: Sel, d: Id) -> Id {
    let i = next(this, |s| s);
    with::<CiImage, _>(i, |i| i.properties = Held::new(d));
    i
}
extern "C-unwind" fn i_properties(this: Id, _: Sel) -> Id {
    let d = with::<CiImage, _>(this, |i| i.properties.get());
    if d.is_null() { send(class("NSDictionary"), "dictionary", &[]) } else { d }
}
extern "C-unwind" fn i_cg(this: Id, _: Sel) -> Id {
    with::<CiImage, _>(this, |i| i.picture.get())
}
extern "C-unwind" fn i_its_url(this: Id, _: Sel) -> Id {
    with::<CiImage, _>(this, |i| i.url.get())
}
extern "C-unwind" fn i_its_buffer(this: Id, _: Sel) -> Id {
    with::<CiImage, _>(this, |i| i.buffer.get())
}
extern "C-unwind" fn i_same(this: Id, _: Sel, _: Id) -> Id {
    this
}

// ---------------------------------------------------------------- Pixels elsewhere

/// How the bytes of one pixel lie: where red, green, blue and the cover are.
#[derive(Clone, Copy)]
struct Layout {
    long: usize,
    at: [usize; 4],
}
const ARGB8: i32 = 23;
const BGRA8: i32 = 264;
const ABGR8: i32 = 265;
const RGBA8: i32 = 266;
const L8: i32 = 282;
const R8: i32 = 283;
const NONE: usize = usize::MAX;
impl Layout {
    fn of(format: i32) -> Option<Layout> {
        let (long, at) = match format {
            ARGB8 => (4, [1, 2, 3, 0]),
            // The usual one, for who does not say.
            BGRA8 | 0 => (4, [2, 1, 0, 3]),
            ABGR8 => (4, [3, 2, 1, 0]),
            RGBA8 => (4, [0, 1, 2, 3]),
            L8 => (1, [0, 0, 0, NONE]),
            R8 => (1, [0, NONE, NONE, NONE]),
            _ => return None,
        };
        Some(Layout { long, at })
    }
    /// Bytes with their cover in them, as bitmaps have it.
    fn read(&self, p: &[u8]) -> [u8; 4] {
        let get = |i: usize| p.get(self.at[i]).copied();
        let a = if self.at[3] == NONE { 255 } else { get(3).unwrap_or(255) };
        let c = |i| {
            let v = get(i).unwrap_or(0) as u32;
            if a == 0 { 0 } else { (v * 255 / a as u32).min(255) as u8 }
        };
        [c(0), c(1), c(2), a]
    }
    fn write(&self, c: &[u8], to: &mut [u8], grey: bool) {
        if grey {
            to[0] = ((c[0] as u32 * 54 + c[1] as u32 * 183 + c[2] as u32 * 19) / 256) as u8;
            return;
        }
        for (i, at) in self.at.iter().enumerate().filter(|a| *a.1 != NONE) {
            to[*at] = c[i];
        }
    }
}
/// Core Video's functions, by their places in this list.
const CV: [&str; 13] = [
    "_CVPixelBufferLockBaseAddress",
    "_CVPixelBufferUnlockBaseAddress",
    "_CVPixelBufferGetWidth",
    "_CVPixelBufferGetHeight",
    "_CVPixelBufferGetPixelFormatType",
    "_CVPixelBufferGetBytesPerRow",
    "_CVPixelBufferGetBaseAddress",
    "_CVPixelBufferGetBytesPerRowOfPlane",
    "_CVPixelBufferGetBaseAddressOfPlane",
    "_CVPixelBufferCreateWithIOSurface",
    "_CVPixelBufferGetTypeID",
    "_CVPixelBufferRetain",
    "_CVPixelBufferRelease",
];
const LOCK: usize = 0;
const UNLOCK: usize = 1;
const WIDTH: usize = 2;
const HEIGHT: usize = 3;
const FORMAT: usize = 4;
const ROW: usize = 5;
const BASE: usize = 6;
const ROW_OF: usize = 7;
const BASE_OF: usize = 8;
const CREATE_IN_SURFACE: usize = 9;
fn cv(f: usize, args: &[u64]) -> u64 {
    static AT: OnceLock<Vec<usize>> = OnceLock::new();
    let all = AT.get_or_init(|| {
        let mut syms = HashMap::new();
        obuntu_bridge_surface::register_symbols(&mut syms);
        CV.iter().map(|n| syms.get(n).copied().unwrap_or(0)).collect()
    });
    if all[f] == 0 { 0 } else { call_c(all[f], args) }
}
const fn four(s: &[u8; 4]) -> u32 {
    u32::from_be_bytes(*s)
}
fn layout_of_buffer(format: u32) -> Option<Layout> {
    const ARGB: u32 = 32;
    Layout::of(match format {
        ARGB => ARGB8,
        f if f == four(b"BGRA") => BGRA8,
        f if f == four(b"RGBA") => RGBA8,
        f if f == four(b"ABGR") => ABGR8,
        f if f == four(b"L008") => L8,
        _ => return None,
    })
}
/// Whether a format is brightness and colour apart, and if its numbers go from end to end.
fn two_planes(format: u32) -> Option<bool> {
    if format == four(b"420f") { Some(true) } else { (format == four(b"420v")).then_some(false) }
}
fn read_buffer(b: Id) -> Option<Image> {
    if b.is_null() {
        return None;
    }
    let b = b as u64;
    let (w, h, format) = (cv(WIDTH, &[b]) as usize, cv(HEIGHT, &[b]) as usize, cv(FORMAT, &[b]) as u32);
    if w == 0 || h == 0 {
        return None;
    }
    const ONLY_READ: u64 = 1;
    cv(LOCK, &[b, ONLY_READ]);
    let bytes = |at: u64, n: usize| (at > 0x1000).then(|| unsafe { std::slice::from_raw_parts(at as *const u8, n) });
    let rgba = (|| -> Option<Vec<u8>> {
        if let Some(full) = two_planes(format) {
            let (ry, rc) = (cv(ROW_OF, &[b, 0]) as usize, cv(ROW_OF, &[b, 1]) as usize);
            let (y, c) = (bytes(cv(BASE_OF, &[b, 0]), ry * h)?, bytes(cv(BASE_OF, &[b, 1]), rc * h.div_ceil(2))?);
            let mut out = Vec::with_capacity(w * h * 4);
            for j in 0..h {
                for i in 0..w {
                    let at = j / 2 * rc + i / 2 * 2;
                    let (l, u, v) = (y[j * ry + i] as f32, c[at] as f32 - 128.0, c[at + 1] as f32 - 128.0);
                    let (l, k) = if full { (l, 1.0) } else { ((l - 16.0) * 255.0 / 219.0, 255.0 / 224.0) };
                    // As HD television has it.
                    let p = [l + 1.5748 * v * k, l - (0.1873 * u + 0.4681 * v) * k, l + 1.8556 * u * k];
                    out.extend(p.map(|v| v.round().clamp(0.0, 255.0) as u8));
                    out.push(255);
                }
            }
            return Some(out);
        }
        let (f, row) = (layout_of_buffer(format)?, cv(ROW, &[b]) as usize);
        let all = bytes(cv(BASE, &[b]), row * h)?;
        Some((0..h).flat_map(|y| all[y * row..].chunks_exact(f.long).take(w).flat_map(|p| f.read(p)).collect::<Vec<_>>()).collect())
    })();
    cv(UNLOCK, &[b, ONLY_READ]);
    Some(Arc::new(Step::Picture(Source { w: w as u32, h: h as u32, rgba: rgba?, is_colour: true })))
}
/// Puts pixels, with their cover in them and the top row first, into a buffer.
fn write_buffer(b: Id, x: usize, y: usize, w: usize, h: usize, rgba: &[u8]) -> bool {
    let b = b as u64;
    let (bw, bh, format) = (cv(WIDTH, &[b]) as usize, cv(HEIGHT, &[b]) as usize, cv(FORMAT, &[b]) as u32);
    let (w, h, line) = (w.min(bw.saturating_sub(x)), h.min(bh.saturating_sub(y)), w * 4);
    cv(LOCK, &[b, 0]);
    let bytes = |at: u64, n: usize| (at > 0x1000).then(|| unsafe { std::slice::from_raw_parts_mut(at as *mut u8, n) });
    let done = (|| -> Option<()> {
        if let Some(full) = two_planes(format) {
            let (ry, rc) = (cv(ROW_OF, &[b, 0]) as usize, cv(ROW_OF, &[b, 1]) as usize);
            let (l, c) = (bytes(cv(BASE_OF, &[b, 0]), ry * bh)?, bytes(cv(BASE_OF, &[b, 1]), rc * bh.div_ceil(2))?);
            let (from, most, wide) = if full { (0.0, 255.0, 255.0) } else { (16.0, 219.0, 224.0) };
            for j in 0..h {
                for i in 0..w {
                    let p = &rgba[j * line + i * 4..];
                    let [r, g, b] = [0, 1, 2].map(|k| p[k] as f32 / 255.0);
                    let v = 0.2126 * r + 0.7152 * g + 0.0722 * b;
                    l[(y + j) * ry + x + i] = (from + v * most).round() as u8;
                    if (y + j) % 2 == 0 && (x + i) % 2 == 0 {
                        let at = (y + j) / 2 * rc + (x + i);
                        c[at] = (128.0 + (b - v) / 1.8556 * wide).round().clamp(0.0, 255.0) as u8;
                        c[at + 1] = (128.0 + (r - v) / 1.5748 * wide).round().clamp(0.0, 255.0) as u8;
                    }
                }
            }
            return Some(());
        }
        let (f, row) = (layout_of_buffer(format)?, cv(ROW, &[b]) as usize);
        let all = bytes(cv(BASE, &[b]), row * bh)?;
        for j in 0..h {
            for (p, to) in rgba[j * line..].chunks_exact(4).zip(all[(y + j) * row + x * f.long..].chunks_exact_mut(f.long)).take(w) {
                f.write(p, to, f.long == 1);
            }
        }
        Some(())
    })();
    cv(UNLOCK, &[b, 0]);
    done.is_some()
}

// ---------------------------------------------------------------- CIContext

#[derive(Default)]
struct CiContext {
    /// It leaves colours as they are written.
    without_spaces: bool,
    /// What it draws on; the app keeps it.
    on: usize,
    space: Held,
}
fn work(c: Id) -> Work {
    Work { linear: !with::<CiContext, _>(c, |c| c.without_spaces) }
}
fn begin(this: Id, on: usize, options: Id) -> Id {
    let space = if options.is_null() { NIL } else { send(options, "objectForKey:", &[text("working_color_space") as usize]) };
    let c = CiContext { without_spaces: is_a(space, "NSNull"), on, space: Held::new(if is_a(space, "NSNull") { NIL } else { space }) };
    if is_class(this) {
        return make(this, c);
    }
    with::<CiContext, _>(this, |t| *t = c);
    this
}
extern "C-unwind" fn c_new(this: Id, _: Sel) -> Id {
    begin(this, 0, NIL)
}
extern "C-unwind" fn c_options(this: Id, _: Sel, options: Id) -> Id {
    begin(this, 0, options)
}
extern "C-unwind" fn c_on(this: Id, _: Sel, on: *mut c_void, options: Id) -> Id {
    begin(this, on as usize, options)
}
/// Drawn by the processor here, whichever device an app has.
extern "C-unwind" fn c_device(this: Id, _: Sel, _device: Id) -> Id {
    begin(this, 0, NIL)
}
extern "C-unwind" fn c_device_options(this: Id, _: Sel, _device: Id, options: Id) -> Id {
    begin(this, 0, options)
}
/// As much as fits in what there is for a picture.
const MOST: i32 = 16_384;
fn drawn(c: Id, i: Id, r: CGRect, with_cover: bool) -> Option<(Part, Vec<u8>)> {
    let (s, w) = (step(i)?, work(c));
    let part = area_of(r).part();
    if part.is_empty() || part.w > MOST || part.h > MOST {
        return None;
    }
    let b = bytes(&s.draw(part, w), w, with_cover);
    Some((part, b))
}
extern "C-unwind" fn c_make(this: Id, _: Sel, i: Id, r: CGRect) -> *mut c_void {
    match drawn(this, i, r, false) {
        // The app lets go of it.
        Some((p, rgba)) => obuntu_abi_darwin::counted::own(CGImage { width: p.w as u32, height: p.h as u32, rgba }),
        None => std::ptr::null_mut(),
    }
}
extern "C-unwind" fn c_make_as(this: Id, s: Sel, i: Id, r: CGRect, _format: i32, _space: Id) -> *mut c_void {
    c_make(this, s, i, r)
}
extern "C-unwind" fn c_make_later(this: Id, s: Sel, i: Id, r: CGRect, _format: i32, _space: Id, _later: bool) -> *mut c_void {
    c_make(this, s, i, r)
}
extern "C-unwind" fn c_draw(this: Id, s: Sel, i: Id, to: CGRect, from: CGRect) {
    let on = with::<CiContext, _>(this, |c| c.on);
    if on == 0 {
        return;
    }
    let p = c_make(this, s, i, from);
    if !p.is_null() {
        obuntu_bridge_cg::cg_context_draw_image(on as *mut c_void, to, p);
        obuntu_abi_darwin::sysctl::cf_release(p);
    }
}
extern "C-unwind" fn c_bitmap(this: Id, _: Sel, i: Id, to: *mut u8, row: isize, bounds: CGRect, format: i32, _space: Id) {
    let (Some(f), false) = (Layout::of(format), to.is_null()) else { return };
    let Some((p, rgba)) = drawn(this, i, bounds, true) else { return };
    let row = row.unsigned_abs();
    if row < p.w as usize * f.long {
        return;
    }
    for (y, line) in rgba.chunks_exact(p.w as usize * 4).enumerate() {
        let to = unsafe { std::slice::from_raw_parts_mut(to.add(y * row), p.w as usize * f.long) };
        line.chunks_exact(4).zip(to.chunks_exact_mut(f.long)).for_each(|(c, to)| f.write(c, to, format == L8));
    }
}
fn into_buffer(this: Id, i: Id, b: Id, r: CGRect) {
    let r = area_of(r);
    let h = cv(HEIGHT, &[b as u64]) as f64;
    let whole = Area::new(0.0, 0.0, cv(WIDTH, &[b as u64]) as f64, h);
    let r = if r.is_everywhere() { whole } else { r.both(whole) };
    if let Some((p, rgba)) = drawn(this, i, CGRect::new(r.x, r.y, r.w, r.h), true) {
        // Its rows are counted from the top.
        let top = h as i32 - p.y - p.h;
        write_buffer(b, p.x as usize, top.max(0) as usize, p.w as usize, p.h as usize, &rgba);
    }
}
extern "C-unwind" fn c_buffer(this: Id, _: Sel, i: Id, b: Id) {
    into_buffer(this, i, b, CGRect::new(0.0, 0.0, f64::MAX, f64::MAX));
}
extern "C-unwind" fn c_buffer_in(this: Id, _: Sel, i: Id, b: Id, r: CGRect, _space: Id) {
    into_buffer(this, i, b, r);
}
extern "C-unwind" fn c_surface(this: Id, _: Sel, i: Id, s: *mut c_void, r: CGRect, _space: Id) {
    let mut b: usize = 0;
    cv(CREATE_IN_SURFACE, &[0, s as u64, 0, &raw mut b as u64]);
    let b = Held::owned(b as Id);
    if !b.get().is_null() {
        into_buffer(this, i, b.get(), r);
    }
}
fn written(this: Id, i: Id, format: &str, options: Id) -> Option<Vec<u8>> {
    let a = step(i)?.area();
    let (p, rgba) = drawn(this, i, CGRect::new(a.x, a.y, a.w, a.h), false)?;
    let q = if options.is_null() { NIL } else { send(options, "objectForKey:", &[text("kCGImageDestinationLossyCompressionQuality") as usize]) };
    let q = (!q.is_null()).then(|| asks_real(q, "doubleValue"));
    obuntu_bridge_cg::image_decode::encode(format, p.w as u32, p.h as u32, &rgba, q)
}
extern "C-unwind" fn c_png(this: Id, _: Sel, i: Id, _format: i32, _space: Id, options: Id) -> Id {
    written(this, i, "png", options).map_or(NIL, |b| data(&b))
}
extern "C-unwind" fn c_tiff(this: Id, _: Sel, i: Id, _format: i32, _space: Id, options: Id) -> Id {
    written(this, i, "tiff", options).map_or(NIL, |b| data(&b))
}
extern "C-unwind" fn c_jpeg(this: Id, _: Sel, i: Id, _space: Id, options: Id) -> Id {
    written(this, i, "jpeg", options).map_or(NIL, |b| data(&b))
}
fn into_file(b: Option<Vec<u8>>, url: Id, error: *mut Id) -> bool {
    let done = b.zip(string(send(url, "path", &[]))).is_some_and(|(b, p)| std::fs::write(p, b).is_ok());
    if !done && !error.is_null() {
        const COULD_NOT_WRITE: usize = 512;
        unsafe { *error = send(class("NSError"), "errorWithDomain:code:userInfo:", &[text("NSCocoaErrorDomain") as usize, COULD_NOT_WRITE, 0]) };
    }
    done
}
extern "C-unwind" fn c_png_to(this: Id, _: Sel, i: Id, url: Id, _format: i32, _space: Id, options: Id, error: *mut Id) -> bool {
    into_file(written(this, i, "png", options), url, error)
}
extern "C-unwind" fn c_jpeg_to(this: Id, _: Sel, i: Id, url: Id, _space: Id, options: Id, error: *mut Id) -> bool {
    into_file(written(this, i, "jpeg", options), url, error)
}
extern "C-unwind" fn c_most(_: Id, _: Sel) -> CGSize {
    CGSize { width: MOST as f64, height: MOST as f64 }
}
extern "C-unwind" fn c_space(this: Id, _: Sel) -> Id {
    with::<CiContext, _>(this, |c| c.space.get())
}
/// Nothing is kept from one drawing to the next.
extern "C-unwind" fn c_clear(_: Id, _: Sel) {}

// ---------------------------------------------------------------- CIFilter

#[derive(Default)]
struct CiFilter {
    name: String,
    inputs: HashMap<String, Held>,
}
fn new_filter(name: &str) -> Id {
    if filters::kind(name).is_some() {
        return make(class(OWN_FILTER), CiFilter { name: name.into(), ..Default::default() });
    }
    // One of the app's own.
    let c = class(name);
    if !c.is_null() && asks(c, "isSubclassOfClass:", &[class(FILTER) as usize]) { objc_autorelease(send(c, "new", &[])) } else { NIL }
}
fn give_all(f: Id, inputs: Id) {
    for k in list(send(inputs, "allKeys", &[])) {
        send(f, "setValue:forKey:", &[send(inputs, "objectForKey:", &[k as usize]) as usize, k as usize]);
    }
}
extern "C-unwind" fn f_named(_: Id, _: Sel, name: Id) -> Id {
    new_filter(&string(name).unwrap_or_default())
}
extern "C-unwind" fn f_named_with(_: Id, _: Sel, name: Id, inputs: Id) -> Id {
    let f = new_filter(&string(name).unwrap_or_default());
    give_all(f, inputs);
    f
}
// [CIFilter, selector, name, key, value, …, nil]
extern "C-unwind" fn f_named_with_each(f: &EntryFrame) -> u64 {
    let filter = new_filter(&string(f.gp[2] as Id).unwrap_or_default());
    let all = VaArgs::of_message(f, 3).objects_to_nil();
    for p in all.chunks_exact(2) {
        send(filter, "setValue:forKey:", &[p[1] as usize, p[0] as usize]);
    }
    filter as u64
}
variadic_entry!(e_named_with_each, f_named_with_each);
fn known(f: Id) -> Option<&'static filters::Kind> {
    filters::kind(&with::<CiFilter, _>(f, |f| f.name.clone()))
}
extern "C-unwind" fn f_set(this: Id, _: Sel, v: Id, key: Id) {
    let k = string(key).unwrap_or_default();
    let v = Held::new(if is_a(v, "NSNull") { NIL } else { v });
    // Outside of the lock, as what is let go of may be another filter's.
    let old = with::<CiFilter, _>(this, |f| if v.get().is_null() { f.inputs.remove(&k) } else { f.inputs.insert(k, v) });
    drop(old);
}
/// What an input is before anybody says something.
fn usual(u: Usual) -> Id {
    let vector = |v: &[f64]| send(class("CIVector"), "vectorWithValues:count:", &[v.as_ptr() as usize, v.len()]);
    match u {
        Usual::Number(n) => number(n),
        Usual::Point(x, y) => vector(&[x, y]),
        Usual::Four(v) => vector(&v),
        Usual::Colour(c) => colour(c),
        Usual::Words(w) => text(w),
        Usual::Matrix => objc_autorelease(send(class("NSAffineTransform"), "new", &[])),
        Usual::Image | Usual::Data | Usual::None => NIL,
    }
}
extern "C-unwind" fn f_get(this: Id, _: Sel, key: Id) -> Id {
    let k = string(key).unwrap_or_default();
    if k == "outputImage" {
        return send(this, "outputImage", &[]);
    }
    let v = with::<CiFilter, _>(this, |f| f.inputs.get(&k).map(|v| v.get()));
    v.unwrap_or_else(|| known(this).and_then(|n| n.inputs.iter().find(|i| i.0 == k)).map_or(NIL, |i| usual(i.1)))
}
/// Six numbers of a transform, whichever object has them.
fn transform_of(o: Id) -> Option<[f64; 6]> {
    if is_a(o, "NSAffineTransform") {
        let s = obuntu_abi_objc::selector::intern_sel("transformPoint:");
        let f = obuntu_abi_objc::runtime::class_getMethodImplementation(obuntu_abi_objc::runtime::object_getClass(o), s) as usize;
        let at = |x, y| call_c_for_pair(f, &[o as u64, s as u64], &[x, y]);
        let ((tx, ty), (a, b), (c, d)) = (at(0.0, 0.0), at(1.0, 0.0), at(0.0, 1.0));
        return Some([a - tx, b - ty, c - tx, d - ty, tx, ty]);
    }
    if is_a(o, "CIVector") {
        let v = with::<Vector, _>(o, |v| v.0.clone());
        return v.try_into().ok();
    }
    is_a(o, "NSValue").then(|| {
        let mut m = [0f64; 6];
        send(o, "getValue:size:", &[m.as_mut_ptr() as usize, 48]);
        m
    })
}
fn given(o: Id, want: Option<Usual>) -> Option<Given> {
    if o.is_null() {
        return None;
    }
    if want == Some(Usual::Matrix) {
        return transform_of(o).map(Given::Matrix);
    }
    Some(if is_a(o, IMAGE) {
        Given::Image(step(o)?)
    } else if is_a(o, "CIVector") {
        Given::Vector(with::<Vector, _>(o, |v| v.0.clone()))
    } else if is_a(o, "CIColor") || is_a(o, "NSColor") {
        Given::Colour(rgba_of(o))
    } else if is_a(o, "NSData") {
        Given::Bytes(bytes_of(o))
    } else if is_a(o, "NSString") {
        Given::Words(string(o)?)
    } else if is_a(o, "NSNumber") {
        Given::Number(asks_real(o, "doubleValue"))
    } else {
        return None;
    })
}
extern "C-unwind" fn f_out(this: Id, _: Sel) -> Id {
    let Some(k) = known(this) else { return NIL };
    let all: HashMap<String, Held> = with::<CiFilter, _>(this, |f| f.inputs.clone());
    let get = |key: &str| all.get(key).and_then(|v| given(v.get(), k.inputs.iter().find(|i| i.0 == key).map(|i| i.1)));
    filters::build(k.name, &get).map_or(NIL, image)
}
extern "C-unwind" fn f_defaults(this: Id, _: Sel) {
    let old = with::<CiFilter, _>(this, |f| std::mem::take(&mut f.inputs));
    // Pictures are no defaults, so they stay.
    for (k, v) in old.into_iter().filter(|(_, v)| is_a(v.get(), IMAGE)) {
        with::<CiFilter, _>(this, |f| f.inputs.insert(k, v));
    }
}
extern "C-unwind" fn f_name(this: Id, _: Sel) -> Id {
    let n = with::<CiFilter, _>(this, |f| f.name.clone());
    if n.is_empty() { text(&obuntu_abi_foundation::payload::class_name_of(this)) } else { text(&n) }
}
extern "C-unwind" fn f_inputs(this: Id, _: Sel) -> Id {
    array(known(this).map_or(&[][..], |k| k.inputs).iter().map(|i| text(i.0)).collect())
}
extern "C-unwind" fn f_outputs(_: Id, _: Sel) -> Id {
    array(vec![text("outputImage")])
}
extern "C-unwind" fn f_about(this: Id, _: Sel) -> Id {
    let d = send(class("NSMutableDictionary"), "dictionary", &[]);
    let Some(k) = known(this) else { return d };
    let put = |d: Id, k: &str, v: Id| {
        if !v.is_null() {
            send(d, "setObject:forKey:", &[v as usize, text(k) as usize]);
        }
    };
    put(d, "CIAttributeFilterName", text(k.name));
    put(d, "CIAttributeFilterDisplayName", text(&shown(k.name)));
    put(d, "CIAttributeFilterCategories", array(vec![text(k.category), text("CICategoryBuiltIn"), text("CICategoryStillImage")]));
    for (name, u) in k.inputs {
        let one = send(class("NSMutableDictionary"), "dictionary", &[]);
        put(one, "CIAttributeClass", text(match u {
            Usual::Image => IMAGE,
            Usual::Number(_) => "NSNumber",
            Usual::Point(..) | Usual::Four(_) | Usual::None => "CIVector",
            Usual::Colour(_) => "CIColor",
            Usual::Data => "NSData",
            Usual::Words(_) => "NSString",
            Usual::Matrix => "NSAffineTransform",
        }));
        put(one, "CIAttributeDefault", usual(*u));
        put(d, name, one);
    }
    d
}
/// `Gaussian Blur` for `CIGaussianBlur`.
fn shown(name: &str) -> String {
    let mut out = String::new();
    for c in name.trim_start_matches("CI").chars() {
        if c.is_uppercase() && out.chars().last().is_some_and(char::is_lowercase) {
            out.push(' ');
        }
        out.push(c);
    }
    out
}
extern "C-unwind" fn f_shown(_: Id, _: Sel, name: Id) -> Id {
    text(&shown(&string(name).unwrap_or_default()))
}
extern "C-unwind" fn f_in(_: Id, _: Sel, category: Id) -> Id {
    let c = string(category).filter(|c| !matches!(c.as_str(), "CICategoryBuiltIn" | "CICategoryStillImage"));
    array(filters::KINDS.iter().filter(|k| c.as_ref().is_none_or(|c| c == k.category)).map(|k| text(k.name)).collect())
}
extern "C-unwind" fn f_in_all(this: Id, s: Sel, all: Id) -> Id {
    let c = list(all).into_iter().filter_map(string).find(|c| !matches!(c.as_str(), "CICategoryBuiltIn" | "CICategoryStillImage"));
    f_in(this, s, c.map_or(NIL, |c| text(&c)))
}
fn selector(s: Sel) -> String {
    unsafe { CStr::from_ptr(s as *const c_char) }.to_string_lossy().into_owned()
}
/// `gaussianBlurFilter`: the class's own way to each filter.
extern "C-unwind" fn f_by_message(_: Id, s: Sel) -> Id {
    let s = selector(s);
    let own = |n: &str| way_to(n) == s;
    filters::KINDS.iter().find(|k| own(k.name)).map_or(NIL, |k| new_filter(k.name))
}
fn way_to(name: &str) -> String {
    let short = name.trim_start_matches("CI");
    if short == "QRCodeGenerator" || short == "StraightenFilter" {
        return if short == "QRCodeGenerator" { short.into() } else { "straightenFilter".into() };
    }
    // Capitals at the start are small, but for the one that begins the next word.
    let upper = short.chars().take_while(|c| c.is_uppercase()).count();
    let small = if upper > 1 { upper - 1 } else { 1 };
    format!("{}{}Filter", short[..small].to_lowercase(), &short[small..])
}
/// `inputRadius` for `setRadius:` and `radius`.
fn key_of(s: Sel) -> String {
    let s = selector(s);
    let k = s.strip_prefix("set").map_or(s.as_str(), |k| k.trim_end_matches(':'));
    if k.eq_ignore_ascii_case("inputImage") {
        return "inputImage".into();
    }
    let mut c = k.chars();
    format!("input{}{}", c.next().map(|c| c.to_ascii_uppercase()).unwrap_or_default(), c.as_str())
}
extern "C-unwind" fn p_set(this: Id, s: Sel, v: Id) {
    f_set(this, s, v, text(&key_of(s)));
}
extern "C-unwind" fn p_get(this: Id, s: Sel) -> Id {
    f_get(this, s, text(&key_of(s)))
}
extern "C-unwind" fn p_set_number(this: Id, s: Sel, v: f32) {
    f_set(this, s, number(v as f64), text(&key_of(s)));
}
extern "C-unwind" fn p_get_number(this: Id, s: Sel) -> f32 {
    let n = f_get(this, s, text(&key_of(s)));
    if n.is_null() { 0.0 } else { asks_real(n, "doubleValue") as f32 }
}
extern "C-unwind" fn p_set_point(this: Id, s: Sel, p: CGPoint) {
    let v = [p.x, p.y];
    f_set(this, s, send(class("CIVector"), "vectorWithValues:count:", &[v.as_ptr() as usize, 2]), text(&key_of(s)));
}
extern "C-unwind" fn p_get_point(this: Id, s: Sel) -> CGPoint {
    let v = f_get(this, s, text(&key_of(s)));
    let n = |i| if is_a(v, "CIVector") { with::<Vector, _>(v, |v| v.0.get(i).copied()).unwrap_or(0.0) } else { 0.0 };
    CGPoint { x: n(0), y: n(1) }
}

// ---------------------------------------------------------------- CIVector and CIColor

#[derive(Default, Clone, PartialEq)]
struct Vector(Vec<f64>);
fn vector(this: Id, v: Vec<f64>) -> Id {
    if is_class(this) {
        return make(this, Vector(v));
    }
    with::<Vector, _>(this, |t| t.0 = v);
    this
}
extern "C-unwind" fn v_values(this: Id, _: Sel, at: *const f64, n: usize) -> Id {
    vector(this, if at.is_null() { vec![0.0; n] } else { unsafe { std::slice::from_raw_parts(at, n) }.to_vec() })
}
extern "C-unwind" fn v_1(this: Id, _: Sel, x: f64) -> Id {
    vector(this, vec![x])
}
extern "C-unwind" fn v_2(this: Id, _: Sel, x: f64, y: f64) -> Id {
    vector(this, vec![x, y])
}
extern "C-unwind" fn v_3(this: Id, _: Sel, x: f64, y: f64, z: f64) -> Id {
    vector(this, vec![x, y, z])
}
extern "C-unwind" fn v_4(this: Id, _: Sel, x: f64, y: f64, z: f64, w: f64) -> Id {
    vector(this, vec![x, y, z, w])
}
extern "C-unwind" fn v_point(this: Id, _: Sel, p: CGPoint) -> Id {
    vector(this, vec![p.x, p.y])
}
extern "C-unwind" fn v_rect(this: Id, _: Sel, r: CGRect) -> Id {
    vector(this, vec![r.origin.x, r.origin.y, r.size.width, r.size.height])
}
extern "C-unwind" fn v_transform(this: Id, _: Sel, t: CGAffineTransform) -> Id {
    vector(this, six(t).to_vec())
}
/// The numbers in `[1 2 3]`, or anything like it.
fn numbers(s: Id) -> Vec<f64> {
    string(s).unwrap_or_default().split(|c: char| !(c.is_ascii_digit() || matches!(c, '.' | '-' | '+' | 'e' | 'E'))).filter_map(|n| n.parse().ok()).collect()
}
extern "C-unwind" fn v_words(this: Id, _: Sel, s: Id) -> Id {
    vector(this, numbers(s))
}
extern "C-unwind" fn v_at(this: Id, _: Sel, i: usize) -> f64 {
    with::<Vector, _>(this, |v| v.0.get(i).copied().unwrap_or(0.0))
}
extern "C-unwind" fn v_nth<const N: usize>(this: Id, s: Sel) -> f64 {
    v_at(this, s, N)
}
extern "C-unwind" fn v_count(this: Id, _: Sel) -> usize {
    with::<Vector, _>(this, |v| v.0.len())
}
extern "C-unwind" fn v_as_point(this: Id, s: Sel) -> CGPoint {
    CGPoint { x: v_at(this, s, 0), y: v_at(this, s, 1) }
}
extern "C-unwind" fn v_as_rect(this: Id, s: Sel) -> CGRect {
    CGRect::new(v_at(this, s, 0), v_at(this, s, 1), v_at(this, s, 2), v_at(this, s, 3))
}
extern "C-unwind" fn v_as_transform(this: Id, s: Sel) -> CGAffineTransform {
    let n = |i| v_at(this, s, i);
    CGAffineTransform { a: n(0), b: n(1), c: n(2), d: n(3), tx: n(4), ty: n(5) }
}
fn written_out(v: &[f64]) -> String {
    v.iter().map(|v| v.to_string()).collect::<Vec<_>>().join(" ")
}
extern "C-unwind" fn v_as_words(this: Id, _: Sel) -> Id {
    text(&format!("[{}]", with::<Vector, _>(this, |v| written_out(&v.0))))
}
extern "C-unwind" fn v_equal(this: Id, _: Sel, o: Id) -> bool {
    this == o || is_a(o, "CIVector") && with::<Vector, _>(this, |v| v.clone()) == with::<Vector, _>(o, |v| v.clone())
}
extern "C-unwind" fn v_hash(this: Id, _: Sel) -> usize {
    with::<Vector, _>(this, |v| v.0.iter().fold(v.0.len(), |h, v| h.wrapping_mul(31) ^ v.to_bits() as usize))
}

/// Red, green, blue and the cover, kept where an app may read them.
struct Colour(Box<[f64; 4]>);
impl Default for Colour {
    fn default() -> Self {
        Colour(Box::new([0.0, 0.0, 0.0, 1.0]))
    }
}
fn colour(c: Rgba) -> Id {
    make(class("CIColor"), Colour(Box::new(c.map(f64::from))))
}
fn colour_into(this: Id, c: [f64; 4]) -> Id {
    if is_class(this) {
        return make(this, Colour(Box::new(c)));
    }
    with::<Colour, _>(this, |t| *t.0 = c);
    this
}
/// Of a `CIColor` or an `NSColor`.
fn rgba_of(o: Id) -> Rgba {
    if is_a(o, "CIColor") {
        return with::<Colour, _>(o, |c| c.0.map(|v| v as f32));
    }
    if o.is_null() {
        return [0.0, 0.0, 0.0, 1.0];
    }
    of_cg(send(o, "CGColor", &[]) as *const c_void).map(|v| v as f32)
}
fn of_cg(c: *const c_void) -> [f64; 4] {
    unsafe { (c as *const CGColor).as_ref() }.map_or([0.0, 0.0, 0.0, 1.0], |c| [c.r, c.g, c.b, c.a].map(f64::from))
}
extern "C-unwind" fn o_4(this: Id, _: Sel, r: f64, g: f64, b: f64, a: f64) -> Id {
    colour_into(this, [r, g, b, a])
}
extern "C-unwind" fn o_3(this: Id, _: Sel, r: f64, g: f64, b: f64) -> Id {
    colour_into(this, [r, g, b, 1.0])
}
extern "C-unwind" fn o_4_in(this: Id, s: Sel, r: f64, g: f64, b: f64, a: f64, _space: Id) -> Id {
    o_4(this, s, r, g, b, a)
}
extern "C-unwind" fn o_3_in(this: Id, s: Sel, r: f64, g: f64, b: f64, _space: Id) -> Id {
    o_3(this, s, r, g, b)
}
extern "C-unwind" fn o_cg(this: Id, _: Sel, c: *const c_void) -> Id {
    colour_into(this, of_cg(c))
}
extern "C-unwind" fn o_kit(this: Id, _: Sel, c: Id) -> Id {
    colour_into(this, rgba_of(c).map(f64::from))
}
extern "C-unwind" fn o_words(this: Id, _: Sel, s: Id) -> Id {
    let n = numbers(s);
    let at = |i: usize, usual| n.get(i).copied().unwrap_or(usual);
    colour_into(this, [at(0, 0.0), at(1, 0.0), at(2, 0.0), at(3, 1.0)])
}
extern "C-unwind" fn o_part<const N: usize>(this: Id, _: Sel) -> f64 {
    with::<Colour, _>(this, |c| c.0[N])
}
extern "C-unwind" fn o_all(this: Id, _: Sel) -> *const f64 {
    // They stay where they are for as long as the colour does.
    with::<Colour, _>(this, |c| c.0.as_ptr())
}
extern "C-unwind" fn o_count(_: Id, _: Sel) -> usize {
    4
}
extern "C-unwind" fn o_as_words(this: Id, _: Sel) -> Id {
    text(&with::<Colour, _>(this, |c| written_out(&c.0[..])))
}
extern "C-unwind" fn o_space(_: Id, _: Sel) -> *mut c_void {
    static S: OnceLock<usize> = OnceLock::new();
    *S.get_or_init(|| obuntu_bridge_cg::cg_color_space_create_device_rgb() as usize) as *mut c_void
}
extern "C-unwind" fn o_equal(this: Id, _: Sel, o: Id) -> bool {
    this == o || is_a(o, "CIColor") && with::<Colour, _>(this, |c| *c.0) == with::<Colour, _>(o, |c| *c.0)
}
extern "C-unwind" fn o_named(this: Id, s: Sel) -> Id {
    let c = match selector(s).as_str() {
        "whiteColor" => [1.0, 1.0, 1.0, 1.0],
        "grayColor" => [0.5, 0.5, 0.5, 1.0],
        "redColor" => [1.0, 0.0, 0.0, 1.0],
        "greenColor" => [0.0, 1.0, 0.0, 1.0],
        "blueColor" => [0.0, 0.0, 1.0, 1.0],
        "cyanColor" => [0.0, 1.0, 1.0, 1.0],
        "magentaColor" => [1.0, 0.0, 1.0, 1.0],
        "yellowColor" => [1.0, 1.0, 0.0, 1.0],
        "clearColor" => [0.0; 4],
        _ => [0.0, 0.0, 0.0, 1.0],
    };
    colour_into(this, c)
}

// ---------------------------------------------------------------- AppKit's part

/// A picture's part made from one of these, worked out when it is made.
extern "C-unwind" fn r_init(this: Id, _: Sel, i: Id) -> Id {
    let Some(s) = step(i) else { return refused(this) };
    let a = s.area();
    let c = begin(class(CONTEXT), 0, NIL);
    let p = c_make(c, std::ptr::null(), i, CGRect::new(a.x, a.y, a.w, a.h));
    if p.is_null() {
        return refused(this);
    }
    let r = send(this, "initWithCGImage:", &[p as usize]);
    obuntu_abi_darwin::sysctl::cf_release(p);
    obuntu_abi_foundation::props::store(r, "CIImage", Kind::Strong, i as u64);
    r
}
extern "C-unwind" fn r_new(this: Id, s: Sel, i: Id) -> Id {
    objc_autorelease(r_init(send(this, "alloc", &[]), s, i))
}
extern "C-unwind" fn i_of_rep(this: Id, s: Sel, rep: Id) -> Id {
    i_picture(this, s, send(rep, "CGImage", &[]) as *const c_void)
}

pub fn register(syms: &mut HashMap<&'static str, usize>) {
    define::<CiImage>(IMAGE, "NSObject");
    let i = class(IMAGE);
    let made: &[(&str, P)] = &[
        ("WithCGImage:", i_picture as P),
        ("WithCGImage:options:", i_picture_options as P),
        ("WithData:", i_data as P),
        ("WithData:options:", i_data_options as P),
        ("WithContentsOfURL:", i_url as P),
        ("WithContentsOfURL:options:", i_url_options as P),
        ("WithColor:", i_colour as P),
        ("WithCVPixelBuffer:", i_buffer as P),
        ("WithCVPixelBuffer:options:", i_buffer_options as P),
        ("WithCVImageBuffer:", i_buffer as P),
        ("WithCVImageBuffer:options:", i_buffer_options as P),
        ("WithIOSurface:", i_surface as P),
        ("WithIOSurface:options:", i_surface_options as P),
        ("WithBitmapData:bytesPerRow:size:format:colorSpace:", i_bitmap as P),
    ];
    for (name, f) in made {
        class_methods(i, &[(&format!("image{name}"), *f)]);
        methods(i, &[(&format!("init{name}"), *f)]);
    }
    class_methods(i, &[("emptyImage", i_empty as P)]);
    methods(i, &[
        ("init", i_empty as P),
        ("initWithBitmapImageRep:", i_of_rep as P),
        ("extent", i_extent as P),
        ("properties", i_properties as P),
        ("CGImage", i_cg as P),
        ("url", i_its_url as P),
        ("pixelBuffer", i_its_buffer as P),
        ("imageByApplyingTransform:", i_moved as P),
        ("imageByApplyingTransform:highQualityDownsample:", i_moved_well as P),
        ("imageByCroppingToRect:", i_cut as P),
        ("imageByClampingToExtent", i_held as P),
        ("imageByClampingToRect:", i_held_to as P),
        ("imageByCompositingOverImage:", i_over as P),
        ("imageByApplyingFilter:withInputParameters:", i_filter as P),
        ("imageByApplyingFilter:", i_filter_plain as P),
        ("imageByApplyingGaussianBlurWithSigma:", i_blurred as P),
        ("imageByPremultiplyingAlpha", i_covered as P),
        ("imageByUnpremultiplyingAlpha", i_uncovered as P),
        ("imageBySettingAlphaOneInExtent:", i_solid as P),
        ("imageBySettingProperties:", i_with_properties as P),
        ("imageByApplyingOrientation:", i_turned as P),
        ("imageByApplyingCGOrientation:", i_turned as P),
        ("imageTransformForOrientation:", i_turn_for as P),
        ("imageTransformForCGOrientation:", i_turn_for as P),
        ("imageBySamplingLinear", i_nearest as P),
        ("imageByColorMatchingColorSpaceToWorkingSpace:", i_same as P),
        ("imageByColorMatchingWorkingSpaceToColorSpace:", i_same as P),
    ]);

    define::<CiContext>(CONTEXT, "NSObject");
    let c = class(CONTEXT);
    class_methods(c, &[
        ("context", c_new as P),
        ("contextWithOptions:", c_options as P),
        ("contextWithCGContext:options:", c_on as P),
        ("contextWithMTLDevice:", c_device as P),
        ("contextWithMTLDevice:options:", c_device_options as P),
        ("contextWithMTLCommandQueue:", c_device as P),
        ("contextWithMTLCommandQueue:options:", c_device_options as P),
    ]);
    methods(c, &[
        ("init", c_new as P),
        ("initWithOptions:", c_options as P),
        ("createCGImage:fromRect:", c_make as P),
        ("createCGImage:fromRect:format:colorSpace:", c_make_as as P),
        ("createCGImage:fromRect:format:colorSpace:deferred:", c_make_later as P),
        ("drawImage:inRect:fromRect:", c_draw as P),
        ("render:toBitmap:rowBytes:bounds:format:colorSpace:", c_bitmap as P),
        ("render:toCVPixelBuffer:", c_buffer as P),
        ("render:toCVPixelBuffer:bounds:colorSpace:", c_buffer_in as P),
        ("render:toIOSurface:bounds:colorSpace:", c_surface as P),
        ("PNGRepresentationOfImage:format:colorSpace:options:", c_png as P),
        ("TIFFRepresentationOfImage:format:colorSpace:options:", c_tiff as P),
        ("JPEGRepresentationOfImage:colorSpace:options:", c_jpeg as P),
        ("writePNGRepresentationOfImage:toURL:format:colorSpace:options:error:", c_png_to as P),
        ("writeJPEGRepresentationOfImage:toURL:colorSpace:options:error:", c_jpeg_to as P),
        ("inputImageMaximumSize", c_most as P),
        ("outputImageMaximumSize", c_most as P),
        ("workingColorSpace", c_space as P),
        ("clearCaches", c_clear as P),
    ]);

    define::<CiFilter>(FILTER, "NSObject");
    let f = class(FILTER);
    class_methods(f, &[
        ("filterWithName:", f_named as P),
        ("filterWithName:withInputParameters:", f_named_with as P),
        ("filterWithName:keysAndValues:", e_named_with_each as P),
        ("filterNamesInCategory:", f_in as P),
        ("filterNamesInCategories:", f_in_all as P),
        ("localizedNameForFilterName:", f_shown as P),
    ]);
    for k in filters::KINDS {
        class_methods(f, &[(&way_to(k.name), f_by_message as P)]);
    }
    methods(f, &[
        ("outputImage", f_out as P),
        ("name", f_name as P),
        ("setDefaults", f_defaults as P),
        ("inputKeys", f_inputs as P),
        ("outputKeys", f_outputs as P),
        ("attributes", f_about as P),
    ]);
    // An app's own filters have their inputs as any object has its values.
    let own = subclass(OWN_FILTER, FILTER);
    override_method(own as *mut _, "setValue:forKey:", f_set as P);
    override_method(own as *mut _, "valueForKey:", f_get as P);
    for k in filters::KINDS {
        for (name, u) in k.inputs {
            // The picture itself has its whole name.
            let short = if *name == "inputImage" { "InputImage" } else { name.trim_start_matches("input") };
            let (get, set): (P, P) = match u {
                Usual::Number(_) => (p_get_number as P, p_set_number as P),
                Usual::Point(..) => (p_get_point as P, p_set_point as P),
                _ => (p_get as P, p_set as P),
            };
            let capitals = short.chars().take_while(|c| c.is_uppercase()).count();
            let first = if capitals > 1 { short.to_owned() } else { short[..1].to_lowercase() + &short[1..] };
            methods(own, &[(&first, get), (&format!("set{short}:"), set)]);
        }
    }

    define::<Vector>("CIVector", "NSObject");
    let v = class("CIVector");
    let made: &[(&str, P)] = &[
        ("WithValues:count:", v_values as P),
        ("WithX:", v_1 as P),
        ("WithX:Y:", v_2 as P),
        ("WithX:Y:Z:", v_3 as P),
        ("WithX:Y:Z:W:", v_4 as P),
        ("WithCGPoint:", v_point as P),
        ("WithCGRect:", v_rect as P),
        ("WithCGAffineTransform:", v_transform as P),
        ("WithString:", v_words as P),
    ];
    for (name, f) in made {
        class_methods(v, &[(&format!("vector{name}"), *f)]);
        methods(v, &[(&format!("init{name}"), *f)]);
    }
    methods(v, &[
        ("valueAtIndex:", v_at as P),
        ("count", v_count as P),
        ("X", v_nth::<0> as P),
        ("Y", v_nth::<1> as P),
        ("Z", v_nth::<2> as P),
        ("W", v_nth::<3> as P),
        ("CGPointValue", v_as_point as P),
        ("CGRectValue", v_as_rect as P),
        ("CGAffineTransformValue", v_as_transform as P),
        ("stringRepresentation", v_as_words as P),
        ("isEqual:", v_equal as P),
        ("hash", v_hash as P),
    ]);

    define::<Colour>("CIColor", "NSObject");
    let o = class("CIColor");
    let made: &[(&str, P)] = &[
        ("WithRed:green:blue:alpha:", o_4 as P),
        ("WithRed:green:blue:", o_3 as P),
        ("WithRed:green:blue:alpha:colorSpace:", o_4_in as P),
        ("WithRed:green:blue:colorSpace:", o_3_in as P),
        ("WithCGColor:", o_cg as P),
        ("WithString:", o_words as P),
    ];
    for (name, f) in made {
        class_methods(o, &[(&format!("color{name}"), *f)]);
        methods(o, &[(&format!("init{name}"), *f)]);
    }
    for n in ["blackColor", "whiteColor", "grayColor", "redColor", "greenColor", "blueColor", "cyanColor", "magentaColor", "yellowColor", "clearColor"] {
        class_methods(o, &[(n, o_named as P)]);
    }
    methods(o, &[
        ("initWithColor:", o_kit as P),
        ("red", o_part::<0> as P),
        ("green", o_part::<1> as P),
        ("blue", o_part::<2> as P),
        ("alpha", o_part::<3> as P),
        ("components", o_all as P),
        ("numberOfComponents", o_count as P),
        ("stringRepresentation", o_as_words as P),
        ("colorSpace", o_space as P),
        ("isEqual:", o_equal as P),
    ]);
    let rep = class("NSBitmapImageRep");
    if !rep.is_null() {
        let r = subclass("NSCIImageRep", "NSBitmapImageRep");
        property(r as *mut _, "CIImage", Kind::Strong, None, 0);
        for c in [rep, r] {
            override_method(c as *mut _, "initWithCIImage:", r_init as P);
        }
        override_class_method(r as *mut _, "imageRepWithCIImage:", r_new as P);
    }
    for name in [IMAGE, CONTEXT, FILTER, "CIVector", "CIColor", "NSCIImageRep"] {
        let c = class(name);
        if !c.is_null() {
            syms.insert(format!("_OBJC_CLASS_$_{name}").leak(), c as usize);
            syms.insert(format!("_OBJC_METACLASS_$_{name}").leak(), obuntu_abi_objc::runtime::object_getClass(c) as usize);
        }
    }
    for (name, v) in [("ARGB8", ARGB8), ("BGRA8", BGRA8), ("ABGR8", ABGR8), ("RGBA8", RGBA8), ("L8", L8), ("R8", R8)] {
        syms.insert(format!("_kCIFormat{name}").leak(), Box::leak(Box::new(v)) as *const i32 as usize);
    }
    for (name, words) in [
        ("_kCIContextWorkingColorSpace", "working_color_space"),
        ("_kCIContextOutputColorSpace", "output_color_space"),
        ("_kCIContextWorkingFormat", "working_format"),
        ("_kCIContextUseSoftwareRenderer", "software_renderer"),
        ("_kCIContextHighQualityDownsample", "high_quality_downsample"),
        ("_kCIContextCacheIntermediates", "kCIContextCacheIntermediates"),
        ("_kCIContextPriorityRequestLow", "low_priority"),
        ("_kCIContextOutputPremultiplied", "output_premultiplied"),
        ("_kCIContextAllowLowPower", "kCIContextAllowLowPower"),
        ("_kCIContextName", "kCIContextName"),
        ("_kCIImageColorSpace", "CIImageColorSpace"),
        ("_kCIImageProperties", "CIImageProperties"),
        ("_kCIImageApplyOrientationProperty", "CIImageApplyOrientationProperty"),
        ("_kCIInputBackgroundImageKey", "inputBackgroundImage"),
        ("_kCIInputMaskImageKey", "inputMaskImage"),
        ("_kCIInputIntensityKey", "inputIntensity"),
        ("_kCIInputTransformKey", "inputTransform"),
        ("_kCIInputCenterKey", "inputCenter"),
        ("_kCIInputWidthKey", "inputWidth"),
        ("_kCIInputSharpnessKey", "inputSharpness"),
        ("_kCIInputAspectRatioKey", "inputAspectRatio"),
        ("_kCIInputEVKey", "inputEV"),
        ("_kCIInputWeightsKey", "inputWeights"),
        ("_kCIInputBiasKey", "inputBias"),
        ("_kCIAttributeClass", "CIAttributeClass"),
        ("_kCIAttributeDefault", "CIAttributeDefault"),
        ("_kCIAttributeFilterName", "CIAttributeFilterName"),
        ("_kCIAttributeFilterDisplayName", "CIAttributeFilterDisplayName"),
        ("_kCIAttributeFilterCategories", "CIAttributeFilterCategories"),
        ("_kCICategoryBuiltIn", "CICategoryBuiltIn"),
        ("_kCICategoryStillImage", "CICategoryStillImage"),
        ("_kCICategoryBlur", "CICategoryBlur"),
        ("_kCICategoryColorAdjustment", "CICategoryColorAdjustment"),
        ("_kCICategoryColorEffect", "CICategoryColorEffect"),
        ("_kCICategoryCompositeOperation", "CICategoryCompositeOperation"),
        ("_kCICategoryGenerator", "CICategoryGenerator"),
        ("_kCICategoryGradient", "CICategoryGradient"),
        ("_kCICategoryStylize", "CICategoryStylize"),
        ("_kCICategorySharpen", "CICategorySharpen"),
        ("_kCICategoryGeometryAdjustment", "CICategoryGeometryAdjustment"),
        ("_kCICategoryTileEffect", "CICategoryTileEffect"),
        ("_kCICategoryReduction", "CICategoryReduction"),
    ] {
        let place: &'static usize = Box::leak(Box::new(obuntu_abi_foundation::payload::pin_immortal(obuntu_abi_foundation::strings::nsstring_from_str(words)) as usize));
        syms.insert(name, place as *const usize as usize);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cg(w: u32, h: u32, c: [u8; 4]) -> *mut c_void {
        obuntu_abi_darwin::counted::own(CGImage { width: w, height: h, rgba: c.repeat((w * h) as usize) })
    }
    fn ready() -> HashMap<&'static str, usize> {
        let mut syms = HashMap::new();
        crate::register_symbols(&mut syms);
        syms
    }
    fn pixels(c: Id, i: Id, r: CGRect) -> Vec<u8> {
        let p = c_make(c, std::ptr::null(), i, r);
        let out = unsafe { (*(p as *const CGImage)).rgba.clone() };
        obuntu_abi_darwin::sysctl::cf_release(p);
        out
    }
    #[test]
    fn an_app_filters_a_picture_and_gets_its_pixels() {
        ready();
        pooled(|| {
            let s = std::ptr::null();
            let i = send(class(IMAGE), "imageWithCGImage:", &[cg(4, 4, [200, 100, 50, 255]) as usize]);
            let c = send(class(CONTEXT), "context", &[]);
            assert_eq!(i_extent(i, s), CGRect::new(0.0, 0.0, 4.0, 4.0));
            assert_eq!(pixels(c, i, i_extent(i, s)), [200, 100, 50, 255].repeat(16));
            let f = send(class(FILTER), "filterWithName:", &[text("CIColorInvert") as usize]);
            assert!(send(f, "outputImage", &[]).is_null());
            send(f, "setValue:forKey:", &[i as usize, text("inputImage") as usize]);
            let plain = begin(class(CONTEXT), 0, {
                let d = send(class("NSMutableDictionary"), "dictionary", &[]);
                send(d, "setObject:forKey:", &[send(class("NSNull"), "null", &[]) as usize, text("working_color_space") as usize]);
                d
            });
            assert_eq!(pixels(plain, send(f, "valueForKey:", &[text("outputImage") as usize]), CGRect::new(0.0, 0.0, 1.0, 1.0)), [55, 155, 205, 255]);
            // By the class's own ways, and numbers as an app has them.
            let b = send(class(FILTER), "gaussianBlurFilter", &[]);
            assert_eq!((string(send(b, "name", &[])).as_deref(), p_get_number(b, obuntu_abi_objc::selector::intern_sel("radius"))), (Some("CIGaussianBlur"), 10.0));
            p_set_number(b, obuntu_abi_objc::selector::intern_sel("setRadius:"), 2.0);
            p_set(b, obuntu_abi_objc::selector::intern_sel("setInputImage:"), i);
            assert_eq!(i_extent(send(b, "outputImage", &[]), s), CGRect::new(-6.0, -6.0, 16.0, 16.0));
            assert_eq!(string(send(list(send(b, "inputKeys", &[]))[1], "self", &[])).as_deref(), Some("inputRadius"));
            assert!(send(class(FILTER), "filterWithName:", &[text("CINoSuch") as usize]).is_null());
            // Bytes in another order, with their cover in them.
            let half = send(class(IMAGE), "imageWithCGImage:", &[cg(2, 2, [255, 0, 0, 128]) as usize]);
            let mut to = [9u8; 20];
            c_bitmap(c, s, half, to.as_mut_ptr(), 10, CGRect::new(0.0, 0.0, 2.0, 2.0), BGRA8, NIL);
            assert_eq!((&to[..4], &to[8..10], &to[10..14]), (&[0, 0, 128, 128][..], &[9, 9][..], &[0, 0, 128, 128][..]));
        });
    }
    #[test]
    fn frames_of_a_video_are_read_and_written() {
        let mut syms = HashMap::new();
        obuntu_bridge_surface::register_symbols(&mut syms);
        ready();
        for format in [four(b"BGRA"), four(b"420v"), four(b"420f")] {
            pooled(|| {
                let mut b = 0usize;
                call_c(syms["_CVPixelBufferCreate"], &[0, 8, 6, format as u64, 0, &raw mut b as u64]);
                let i = send(class(IMAGE), "imageWithCGImage:", &[cg(8, 6, [40, 160, 220, 255]) as usize]);
                let c = send(class(CONTEXT), "context", &[]);
                c_buffer(c, std::ptr::null(), i, b as Id);
                let back = send(class(IMAGE), "imageWithCVPixelBuffer:", &[b]);
                assert!(!back.is_null());
                let p = pixels(c, back, CGRect::new(3.0, 3.0, 1.0, 1.0));
                assert!(p.iter().zip([40, 160, 220, 255]).all(|(a, b)| a.abs_diff(b) <= 3), "{format:x}: {p:?}");
            });
        }
    }
    #[test]
    fn vectors_and_colours_keep_what_they_are_given() {
        ready();
        pooled(|| {
            let v = send(class("CIVector"), "vectorWithString:", &[text("[1 2.5 -3]") as usize]);
            assert_eq!((v_count(v, std::ptr::null()), v_at(v, std::ptr::null(), 1), string(send(v, "stringRepresentation", &[])).as_deref()), (3, 2.5, Some("[1 2.5 -3]")));
            let c = send(class("CIColor"), "redColor", &[]);
            assert_eq!(unsafe { std::slice::from_raw_parts(o_all(c, std::ptr::null()), 4) }, [1.0, 0.0, 0.0, 1.0]);
            assert!(asks(c, "isEqual:", &[send(class("CIColor"), "colorWithString:", &[text("1 0 0") as usize]) as usize]));
        });
        assert_eq!([way_to("CIGaussianBlur"), way_to("CIQRCodeGenerator"), way_to("CIColorControls")], ["gaussianBlurFilter", "QRCodeGenerator", "colorControlsFilter"]);
        assert_eq!(shown("CIGaussianBlur"), "Gaussian Blur");
    }
}
