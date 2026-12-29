//! Fills with a repeated drawing (`CGPattern`), and the parts of Core Graphics around contexts,
//! paths and image files that need little more than what is there.

use crate::cg_path::CGPath;
use crate::context::CGContext;
use crate::types::*;
use obuntu_abi_darwin::guest_call::call_c;
use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

const DONE: i32 = 0;
const ILLEGAL: i32 = 1001;

// ---------------------------------------------------------------- Patterns

/// One tile as it was drawn, and where it lies.
#[derive(Debug, Clone)]
pub struct Tile {
    image: CGImage,
    /// From device pixels to the pattern's own space.
    from_device: CGAffineTransform,
    bounds: CGRect,
    step: (f64, f64),
    /// Tile pixels to one unit of the pattern.
    detail: (f64, f64),
}
impl Tile {
    /// The colour at a device pixel; nothing between tiles.
    pub(crate) fn colour(&self, x: i32, y: i32) -> [f32; 4] {
        let (px, py) = self.from_device.apply(x as f64 + 0.5, y as f64 + 0.5);
        let u = (px - self.bounds.origin.x).rem_euclid(self.step.0);
        let v = (py - self.bounds.origin.y).rem_euclid(self.step.1);
        if u >= self.bounds.size.width || v >= self.bounds.size.height {
            return [0.0; 4];
        }
        let column = ((u * self.detail.0) as usize).min(self.image.width as usize - 1);
        let row = ((v * self.detail.1) as usize).min(self.image.height as usize - 1);
        let at = (row * self.image.width as usize + column) * 4;
        let p = &self.image.rgba[at..at + 4];
        // What was drawn is premultiplied.
        let a = p[3] as f32 / 255.0;
        if a == 0.0 { [0.0; 4] } else { [p[0], p[1], p[2]].map(|c| (c as f32 / 255.0 / a).min(1.0)).into_iter().chain([a]).collect::<Vec<_>>().try_into().unwrap() }
    }
}

pub struct Pattern {
    uses: AtomicUsize,
    info: usize,
    bounds: CGRect,
    matrix: CGAffineTransform,
    step: (f64, f64),
    has_colours: bool,
    draw: usize,
    release: usize,
}

#[repr(C)]
struct Calls {
    version: u32,
    draw: usize,
    release: usize,
}

#[allow(clippy::too_many_arguments)]
extern "C" fn pattern_create(info: usize, bounds: CGRect, matrix: CGAffineTransform, x_step: f64, y_step: f64, _tiling: i32, has_colours: bool, calls: *const Calls) -> *mut Pattern {
    if calls.is_null() || bounds.size.width <= 0.0 || bounds.size.height <= 0.0 {
        return std::ptr::null_mut();
    }
    let step = |s: f64, size: f64| if s == 0.0 { size } else { s.abs() };
    // SAFETY: the caller's structure.
    let calls = unsafe { &*calls };
    Box::into_raw(Box::new(Pattern {
        uses: AtomicUsize::new(1),
        info,
        bounds,
        matrix,
        step: (step(x_step, bounds.size.width), step(y_step, bounds.size.height)),
        has_colours,
        draw: calls.draw,
        release: calls.release,
    }))
}
extern "C" fn pattern_retain(p: *mut Pattern) -> *mut Pattern {
    // SAFETY: null, or a pattern the caller holds.
    if let Some(p) = unsafe { p.as_ref() } {
        p.uses.fetch_add(1, Ordering::Relaxed);
    }
    p
}
extern "C" fn pattern_release(p: *mut Pattern) {
    // SAFETY: as above; the last use frees it.
    if !p.is_null() && unsafe { &*p }.uses.fetch_sub(1, Ordering::AcqRel) == 1 {
        let p = unsafe { Box::from_raw(p) };
        if p.release != 0 {
            call_c(p.release, &[p.info as u64]);
        }
    }
}

/// Fills with an image side by side from now on, upright and beginning at the foot of what is
/// drawn on, as `NSColor`'s do. `size` is that of the image in points.
pub fn fill_with_image(c: &mut CGContext, image: &CGImage, size: (f64, f64)) {
    if size.0 <= 0.0 || size.1 <= 0.0 || image.width == 0 || image.height == 0 {
        return;
    }
    let scale = c.base.a.hypot(c.base.b).max(1e-6);
    let to_device = CGAffineTransform::scale(scale, scale).concat(CGAffineTransform::translation(0.0, c.height as f64));
    let mut image = image.clone();
    // A tile is premultiplied.
    image.rgba.chunks_exact_mut(4).for_each(|p| (0..3).for_each(|i| p[i] = (p[i] as u16 * p[3] as u16 / 255) as u8));
    let detail = (image.width as f64 / size.0, image.height as f64 / size.1);
    c.gstate.fill_pattern = Some(Arc::new(Tile { image, from_device: to_device.invert(), bounds: CGRect::new(0.0, 0.0, size.0, size.1), step: size, detail }));
}
fn tile(c: &CGContext, p: &Pattern, colour: Option<[f32; 4]>) -> Option<Tile> {
    // A pattern lies in the space the context began in, whatever was done to it since.
    let to_device = p.matrix.concat(c.base);
    let to_device = to_device.concat(CGAffineTransform::translation(c.gstate.pattern_phase.0, c.gstate.pattern_phase.1));
    let long = |a: f64, b: f64| (a * a + b * b).sqrt().max(1e-6);
    const MOST: f64 = 4096.0;
    let size = |units: f64, detail: f64| (units * detail).ceil().clamp(1.0, MOST);
    let (w, h) = (size(p.bounds.size.width, long(to_device.a, to_device.b)), size(p.bounds.size.height, long(to_device.c, to_device.d)));
    let detail = (w / p.bounds.size.width, h / p.bounds.size.height);
    let mut t = CGContext::new(w as u32, h as u32);
    t.gstate.ctm = CGAffineTransform::translation(-p.bounds.origin.x, -p.bounds.origin.y).concat(CGAffineTransform::scale(detail.0, detail.1));
    if let Some(k) = colour {
        (t.gstate.fill_color, t.gstate.stroke_color) = (k, k);
    }
    if p.draw != 0 {
        call_c(p.draw, &[p.info as u64, &raw mut t as u64]);
    }
    Some(Tile { image: t.to_image(), from_device: to_device.invert(), bounds: p.bounds, step: p.step, detail })
}

fn context<'a>(c: *mut c_void) -> Option<&'a mut CGContext> {
    // SAFETY: null, or a context the caller holds and uses from one thread.
    unsafe { c.cast::<CGContext>().as_mut() }
}

/// `components` ends with how solid it is; before that comes the colour of a pattern without one.
extern "C" fn set_fill_pattern(c: *mut c_void, p: *const Pattern, components: *const f64) {
    // SAFETY: as above.
    let (Some(c), Some(p)) = (context(c), unsafe { p.as_ref() }) else { return };
    // SAFETY: the caller's list, as long as the pattern needs.
    let part = |i: usize| if components.is_null() { 1.0 } else { unsafe { *components.add(i) as f32 } };
    let colour = (!p.has_colours).then(|| [part(0), part(1), part(2), part(3)]);
    let alpha = if p.has_colours { part(0) } else { 1.0 };
    let made = tile(c, p, colour);
    c.gstate.fill_color = [0.0, 0.0, 0.0, alpha];
    c.gstate.fill_pattern = made.map(Arc::new);
}
extern "C" fn set_pattern_phase(c: *mut c_void, phase: CGSize) {
    if let Some(c) = context(c) {
        // In the space the context began in, which may count from the other side.
        let b = c.base;
        c.gstate.pattern_phase = (phase.width * b.a + phase.height * b.c, phase.width * b.b + phase.height * b.d);
    }
}
extern "C" fn pattern_space(_base: *const c_void) -> *mut c_void {
    crate::cg_color_space_create_device_rgb()
}

// ---------------------------------------------------------------- Contexts

/// Uses of a context beyond the first.
static MORE_USES: Mutex<Option<HashMap<usize, usize>>> = Mutex::new(None);
pub(crate) extern "C" fn context_retain(c: *mut c_void) -> *mut c_void {
    if !c.is_null() {
        *MORE_USES.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_default().entry(c as usize).or_default() += 1;
    }
    c
}
/// Gives up one use beyond the first; false if there is none, and the context is to go.
pub(crate) fn had_more_uses(c: *mut c_void) -> bool {
    let mut all = MORE_USES.lock().unwrap_or_else(|e| e.into_inner());
    let Some(all) = all.as_mut() else { return false };
    let Some(n) = all.get_mut(&(c as usize)) else { return false };
    *n -= 1;
    if *n == 0 {
        all.remove(&(c as usize));
    }
    true
}
extern "C" fn clip_to_rects(c: *mut c_void, rects: *const CGRect, n: usize) {
    let Some(c) = context(c) else { return };
    // SAFETY: the caller's list.
    let rects = if rects.is_null() { &[] } else { unsafe { std::slice::from_raw_parts(rects, n) } };
    let mut path = CGPath::new();
    rects.iter().for_each(|&r| path.add_rect(None, r));
    c.begin_path();
    crate::cg_path::replay_path_into_context(c, &path);
    c.clip_current_path(crate::raster::FillRule::NonZero);
}
extern "C" fn text_matrix(c: *const c_void) -> CGAffineTransform {
    let Some(c) = context(c as *mut c_void) else { return CGAffineTransform::default() };
    CGAffineTransform { tx: c.text_x, ty: c.text_y, ..c.gstate.text_matrix }
}
extern "C" fn synchronize(_: *mut c_void) {
    // Drawing is done by the time a function returns.
}

// ---------------------------------------------------------------- Paths and displays

#[allow(clippy::too_many_arguments)]
pub extern "C" fn path_add_arc(path: *mut c_void, m: *const CGAffineTransform, x: f64, y: f64, radius: f64, from: f64, to: f64, clockwise: bool) {
    use std::f64::consts::{FRAC_PI_2, TAU};
    // SAFETY: the caller's path and transform.
    let (Some(path), m) = (unsafe { path.cast::<CGPath>().as_mut() }, unsafe { m.as_ref() }) else { return };
    let mut sweep = to - from;
    if clockwise {
        while sweep > 0.0 { sweep -= TAU }
        sweep = sweep.max(-TAU);
    } else {
        while sweep < 0.0 { sweep += TAU }
        sweep = sweep.min(TAU);
    }
    let point = |a: f64| (x + radius * a.cos(), y + radius * a.sin());
    let (sx, sy) = point(from);
    if path.is_empty() { path.move_to(m, sx, sy) } else { path.add_line_to(m, sx, sy) }
    // A curve for each quarter turn or less.
    let parts = (sweep.abs() / FRAC_PI_2).ceil().max(1.0);
    let each = sweep / parts;
    let k = 4.0 / 3.0 * (each / 4.0).tan() * radius;
    for i in 0..parts as usize {
        let (a, b) = (from + each * i as f64, from + each * (i + 1) as f64);
        let ((ax, ay), (bx, by)) = (point(a), point(b));
        path.add_curve_to(m, ax - k * a.sin(), ay + k * a.cos(), bx + k * b.sin(), by - k * b.cos(), bx, by);
    }
}
/// The arc that rounds the corner at one point on the way to another: where it begins, and its
/// centre and angles. `None` when there is no corner.
fn corner(from: (f64, f64), at: (f64, f64), to: (f64, f64), r: f64) -> Option<((f64, f64), (f64, f64), f64, f64, bool)> {
    let unit = |a: (f64, f64), b: (f64, f64)| {
        let (x, y) = (b.0 - a.0, b.1 - a.1);
        let n = x.hypot(y);
        (n > 0.0).then(|| (x / n, y / n))
    };
    let (u, v) = (unit(at, from)?, unit(at, to)?);
    let turn = u.0 * v.1 - u.1 * v.0;
    if turn.abs() < 1e-9 || r <= 0.0 {
        return None;
    }
    let half = (u.0 * v.0 + u.1 * v.1).clamp(-1.0, 1.0).acos() / 2.0;
    let (along, out) = (r / half.tan(), r / half.sin());
    let begin = (at.0 + u.0 * along, at.1 + u.1 * along);
    let end = (at.0 + v.0 * along, at.1 + v.1 * along);
    let mid = unit((0.0, 0.0), (u.0 + v.0, u.1 + v.1))?;
    let c = (at.0 + mid.0 * out, at.1 + mid.1 * out);
    let angle = |p: (f64, f64)| (p.1 - c.1).atan2(p.0 - c.0);
    Some((begin, c, angle(begin), angle(end), turn > 0.0))
}
extern "C" fn path_add_arc_to(path: *mut c_void, m: *const CGAffineTransform, x1: f64, y1: f64, x2: f64, y2: f64, r: f64) {
    // SAFETY: the caller's path and transform.
    let (Some(p), t) = (unsafe { path.cast::<CGPath>().as_mut() }, unsafe { m.as_ref() }) else { return };
    let here = p.current_point();
    let here = t.map_or(here, |t| {
        let i = t.invert();
        CGPoint { x: here.x * i.a + here.y * i.c + i.tx, y: here.x * i.b + here.y * i.d + i.ty }
    });
    match corner((here.x, here.y), (x1, y1), (x2, y2), r) {
        Some((_, c, from, to, clockwise)) => path_add_arc(path, m, c.0, c.1, r, from, to, clockwise),
        None => p.add_line_to(t, x1, y1),
    }
}
extern "C" fn context_add_arc_to(c: *mut c_void, x1: f64, y1: f64, x2: f64, y2: f64, r: f64) {
    let Some(ctx) = context(c) else { return };
    let Some(here) = ctx.current_point() else { return };
    let mut p = CGPath::new();
    p.move_to(None, here.0, here.1);
    path_add_arc_to((&raw mut p).cast(), std::ptr::null(), x1, y1, x2, y2, r);
    // The context is there already: a move would begin a new outline.
    p.elements.remove(0);
    crate::cg_path::replay_path_into_context(ctx, &p);
}
extern "C" fn color_srgb(r: f64, g: f64, b: f64, a: f64) -> *mut c_void {
    crate::cg_color_create_generic_rgb(r, g, b, a)
}
extern "C" fn image_type() -> usize {
    crate::counting::IMAGE
}
extern "C" fn displays_with_rect(r: CGRect, room: u32, out: *mut u32, n: *mut u32) -> i32 {
    let all: Vec<u32> = obuntu_bridge_wayland::displays().iter().map(|d| d.id).filter(|&id| crate::cg_extra::cg_rect_intersects_rect(crate::cg_display_bounds(id), r)).collect();
    if n.is_null() {
        return ILLEGAL;
    }
    let kept = if out.is_null() { all.len() } else { all.len().min(room as usize) };
    // SAFETY: the caller's room and variable.
    unsafe {
        if !out.is_null() {
            std::ptr::copy_nonoverlapping(all.as_ptr(), out, kept);
        }
        *n = kept as u32;
    }
    DONE
}

// ---------------------------------------------------------------- Images

extern "C" fn image_in_space(img: *const CGImage, _space: *const c_void) -> *mut CGImage {
    // Every picture is kept in the one space the desktop shows.
    // SAFETY: null, or an image the caller holds.
    unsafe { img.as_ref() }.map_or(std::ptr::null_mut(), |i| Box::into_raw(Box::new(i.clone())))
}

#[repr(C)]
struct Sequential {
    version: u32,
    read: usize,
    skip: usize,
    rewind: usize,
    release: usize,
}
/// Reads all of it now: what is asked for later is asked for as a whole anyway.
extern "C" fn provider_sequential(info: usize, calls: *const Sequential) -> *mut c_void {
    // SAFETY: the caller's structure.
    let Some(calls) = (unsafe { calls.as_ref() }).filter(|c| c.read != 0) else { return std::ptr::null_mut() };
    let mut all = Vec::new();
    let mut part = vec![0u8; 1 << 16];
    loop {
        let n = call_c(calls.read, &[info as u64, part.as_mut_ptr() as u64, part.len() as u64]) as usize;
        if n == 0 || n > part.len() {
            break;
        }
        all.extend_from_slice(&part[..n]);
    }
    if calls.release != 0 {
        call_c(calls.release, &[info as u64]);
    }
    crate::ct_font::cg_data_provider_create_with_data(std::ptr::null_mut(), all.as_ptr().cast(), all.len(), None)
}

#[repr(C)]
struct Consumer {
    put: usize,
    release: usize,
}
/// A consumer that calls the program, over one that collects.
extern "C" fn consumer_create(info: usize, calls: *const Consumer) -> *mut c_void {
    // SAFETY: the caller's structure.
    let Some(calls) = (unsafe { calls.as_ref() }) else { return std::ptr::null_mut() };
    let (put, release) = (calls.put, calls.release);
    crate::cg_drawing::consumer_that(Box::new(move |bytes: Option<&[u8]>| match bytes {
        Some(b) if put != 0 => {
            call_c(put, &[info as u64, b.as_ptr() as u64, b.len() as u64]);
        }
        None if release != 0 => {
            call_c(release, &[info as u64]);
        }
        _ => {}
    }))
}

fn names(all: &[&str]) -> *mut c_void {
    use obuntu_abi_darwin::{cf, cf_extra as cx};
    let all: Vec<*const c_void> = all.iter().map(|n| cx::cf_string_create_with_bytes(std::ptr::null(), n.as_ptr(), n.len() as isize, 0x0800_0100, false) as *const c_void).collect();
    let made = cf::cf_array_create(std::ptr::null(), all.as_ptr(), all.len() as isize, &raw const cx::K_CF_TYPE_ARRAY_CALLBACKS as *const c_void);
    all.iter().for_each(|&n| obuntu_abi_darwin::sysctl::cf_release(n as *mut c_void));
    made
}
extern "C" fn readable_types() -> *mut c_void {
    names(&["public.png", "public.jpeg", "com.compuserve.gif", "public.tiff", "com.microsoft.bmp", "com.microsoft.ico", "org.webmproject.webp", "public.svg-image", "com.apple.icns"])
}
extern "C" fn writable_types() -> *mut c_void {
    names(&["public.png", "public.jpeg", "public.tiff", "com.microsoft.bmp"])
}

pub fn symbols(syms: &mut HashMap<&'static str, usize>) {
    type P = *const c_void;
    let all: [(&'static str, P); 24] = [
        ("_CGPatternCreate", pattern_create as P),
        ("_CGPatternRetain", pattern_retain as P),
        ("_CGPatternRelease", pattern_release as P),
        ("_CGColorSpaceCreatePattern", pattern_space as P),
        ("_CGContextSetFillPattern", set_fill_pattern as P),
        ("_CGContextSetPatternPhase", set_pattern_phase as P),
        ("_CGContextRetain", context_retain as P),
        ("_CGContextClipToRects", clip_to_rects as P),
        ("_CGContextGetTextMatrix", text_matrix as P),
        ("_CGContextSynchronize", synchronize as P),
        ("_CGPathAddArc", path_add_arc as P),
        ("_CGPathAddArcToPoint", path_add_arc_to as P),
        ("_CGContextAddArcToPoint", context_add_arc_to as P),
        ("_CGColorCreateSRGB", color_srgb as P),
        ("_CGImageGetTypeID", image_type as P),
        ("_CGGetDisplaysWithRect", displays_with_rect as P),
        ("_CGImageCreateCopyWithColorSpace", image_in_space as P),
        ("_CGDataProviderCreateSequential", provider_sequential as P),
        ("_CGDataConsumerCreate", consumer_create as P),
        ("_CGImageSourceCopyTypeIdentifiers", readable_types as P),
        ("_CGImageDestinationCopyTypeIdentifiers", writable_types as P),
        ("_CGImageSourceCreateWithDataProvider", crate::cg_drawing::image_source_from_provider as P),
        ("_CGImageDestinationCreateWithDataConsumer", crate::cg_drawing::image_destination_to_consumer as P),
        ("_CGPatternGetTypeID", pattern_type as P),
    ];
    syms.extend(all.map(|(n, f)| (n, f as usize)));
}
extern "C" fn pattern_type() -> usize {
    243
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pattern_repeats_over_what_is_filled() {
        extern "C" fn left_half(_: usize, c: *mut c_void) {
            let c = context(c).unwrap();
            c.set_rgb_fill_color(1.0, 0.0, 0.0, 1.0);
            c.fill_rect(CGRect::new(0.0, 0.0, 2.0, 4.0));
        }
        let calls = Calls { version: 0, draw: left_half as *const () as usize, release: 0 };
        let p = pattern_create(0, CGRect::new(0.0, 0.0, 4.0, 4.0), CGAffineTransform::IDENTITY, 4.0, 4.0, 0, true, &calls);
        let mut c = CGContext::new(16, 4);
        set_fill_pattern(&raw mut c as *mut c_void, p, &1.0);
        c.fill_rect(CGRect::new(0.0, 0.0, 16.0, 4.0));
        let red: Vec<bool> = c.pixels()[..16 * 4].chunks_exact(4).map(|p| p == [255, 0, 0, 255]).collect();
        assert_eq!(red, [true, true, false, false].repeat(4));
        c.set_rgb_fill_color(0.0, 1.0, 0.0, 1.0);
        c.fill_rect(CGRect::new(0.0, 0.0, 16.0, 4.0));
        assert_eq!(c.pixels()[8..12], [0, 255, 0, 255], "a plain colour takes the pattern's place");
        pattern_release(p);
    }

    #[test]
    fn a_context_goes_with_its_last_use() {
        let c = Box::into_raw(Box::new(CGContext::new(1, 1))) as *mut c_void;
        context_retain(c);
        assert!(had_more_uses(c) && !had_more_uses(c));
        crate::cg_context_release(c);
    }

    #[test]
    fn pictures_are_written_as_what_was_asked_for() {
        let rgba = [255, 0, 0, 255, 0, 0, 255, 255];
        let png = crate::image_decode::encode("png", 2, 1, &rgba, None).unwrap();
        assert!(png.starts_with(b"\x89PNG"));
        assert_eq!(crate::image_decode::decode_image(&png).unwrap().rgba, rgba);
        assert!(crate::image_decode::encode("jpeg", 2, 1, &rgba, Some(0.9)).unwrap().starts_with(&[0xff, 0xd8]));
    }
}
