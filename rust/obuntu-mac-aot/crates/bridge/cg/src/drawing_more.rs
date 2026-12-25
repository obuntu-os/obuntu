//! Shadings (`CGFunction`, `CGShading`), colours in the space they are given in, and smaller
//! calls around contexts, paths, fonts and image files.

use crate::context::CGContext;
use crate::types::*;
use obuntu_abi_darwin::counted::own;
use obuntu_abi_darwin::guest_call::call_c;
use std::collections::HashMap;
use std::ffi::{c_char, c_void};
use std::sync::Arc;

fn context<'a>(c: *mut c_void) -> Option<&'a mut CGContext> {
    // SAFETY: a context the caller holds, used by one thread at a time as Core Graphics asks.
    unsafe { c.cast::<CGContext>().as_mut() }
}

// ---------------------------------------------------------------- Colours in their space

/// CIE L*a*b*, and how far a* and b* go. Colours are relative to the space's white, whichever
/// that is, so its white shows as the screen's.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Lab {
    range: [f64; 4],
}
impl Lab {
    /// The colour in sRGB.
    fn rgb(&self, l: f64, a: f64, b: f64) -> [f32; 3] {
        let (a, b) = (a.clamp(self.range[0], self.range[1]), b.clamp(self.range[2], self.range[3]));
        let y = (l.clamp(0.0, 100.0) + 16.0) / 116.0;
        let back = |t: f64| if t > 6.0 / 29.0 { t * t * t } else { 3.0 * (6.0f64 / 29.0).powi(2) * (t - 4.0 / 29.0) };
        // As much of each as there is in the white of sRGB (D65).
        let [x, y, z] = [back(y + a / 500.0) * 0.95047, back(y), back(y - b / 200.0) * 1.08883];
        let linear = [
            3.2404542 * x - 1.5371385 * y - 0.4985314 * z,
            -0.969266 * x + 1.8760108 * y + 0.041556 * z,
            0.0556434 * x - 0.2040259 * y + 1.0572252 * z,
        ];
        linear.map(|c: f64| (if c <= 0.0031308 { 12.92 * c } else { 1.055 * c.powf(1.0 / 2.4) - 0.055 }).clamp(0.0, 1.0) as f32)
    }
}

/// What the parts of a colour stand for.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Parts {
    Grey,
    Rgb,
    Cmyk,
    Lab(Lab),
}
const LAB: &str = "kCGColorSpaceLab ";
impl Parts {
    pub fn of(space: *const c_void) -> Parts {
        if (space as usize) <= 0x1000 {
            return Parts::Rgb;
        }
        // SAFETY: a colour space of the caller's.
        let s = unsafe { &*space.cast::<CGColorSpace>() };
        if let Some(numbers) = s.name.strip_prefix(LAB) {
            let n: Vec<f64> = numbers.split(' ').filter_map(|n| n.parse().ok()).collect();
            if let [_, _, _, a0, a1, b0, b1] = n[..] {
                return Parts::Lab(Lab { range: [a0, a1, b0, b1] });
            }
        }
        match s.components {
            1 => Parts::Grey,
            4 => Parts::Cmyk,
            _ => Parts::Rgb,
        }
    }
    /// How many there are, without how solid the colour is.
    pub fn count(self) -> usize {
        match self {
            Parts::Grey => 1,
            Parts::Rgb | Parts::Lab(_) => 3,
            Parts::Cmyk => 4,
        }
    }
    /// The colour of these parts and, last, how solid it is.
    pub fn colour(self, p: &[f64]) -> [f32; 4] {
        let at = |i: usize| p.get(i).copied().unwrap_or(1.0) as f32;
        let a = at(self.count());
        match self {
            Parts::Grey => [at(0), at(0), at(0), a],
            Parts::Rgb => [at(0), at(1), at(2), a],
            Parts::Cmyk => [(1.0 - at(0)) * (1.0 - at(3)), (1.0 - at(1)) * (1.0 - at(3)), (1.0 - at(2)) * (1.0 - at(3)), a],
            Parts::Lab(l) => {
                let [r, g, b] = l.rgb(at(0) as f64, at(1) as f64, at(2) as f64);
                [r, g, b, a]
            }
        }
    }
    /// # Safety
    /// `p` has as many numbers as the space has parts, and one more.
    pub unsafe fn colour_at(self, p: *const f64) -> [f32; 4] {
        self.colour(unsafe { std::slice::from_raw_parts(p, self.count() + 1) })
    }
}

extern "C" fn set_fill_space(c: *mut c_void, space: *const c_void) {
    if let Some(c) = context(c) {
        c.set_rgb_fill_color(0.0, 0.0, 0.0, 1.0);
        c.gstate.fill_parts = Parts::of(space);
    }
}
extern "C" fn set_stroke_space(c: *mut c_void, space: *const c_void) {
    if let Some(c) = context(c) {
        c.set_rgb_stroke_color(0.0, 0.0, 0.0, 1.0);
        c.gstate.stroke_parts = Parts::of(space);
    }
}
extern "C" fn set_fill_colour(c: *mut c_void, parts: *const f64) {
    let Some(c) = context(c).filter(|_| !parts.is_null()) else { return };
    let space = c.gstate.fill_parts;
    // SAFETY: the caller's list is as long as the space it set needs.
    let [r, g, b, a] = unsafe { space.colour_at(parts) };
    c.set_rgb_fill_color(r, g, b, a);
    c.gstate.fill_parts = space;
}
extern "C" fn set_stroke_colour(c: *mut c_void, parts: *const f64) {
    let Some(c) = context(c).filter(|_| !parts.is_null()) else { return };
    let space = c.gstate.stroke_parts;
    // SAFETY: as above.
    let [r, g, b, a] = unsafe { space.colour_at(parts) };
    c.set_rgb_stroke_color(r, g, b, a);
    c.gstate.stroke_parts = space;
}
extern "C" fn lab_space(white: *const f64, _black: *const f64, range: *const f64) -> *mut c_void {
    if white.is_null() {
        return std::ptr::null_mut();
    }
    // SAFETY: three numbers, and four or none.
    let w = unsafe { std::slice::from_raw_parts(white, 3) };
    let r = if range.is_null() { [-100.0, 100.0, -100.0, 100.0] } else { unsafe { *range.cast::<[f64; 4]>() } };
    let numbers: Vec<String> = w.iter().chain(&r).map(f64::to_string).collect();
    own(CGColorSpace { name: format!("{LAB}{}", numbers.join(" ")), components: 3 })
}

// ---------------------------------------------------------------- Functions and shadings

#[repr(C)]
struct Calls {
    version: u32,
    evaluate: usize,
    release: usize,
}
/// Numbers in, numbers out, worked out by the app.
pub struct Function {
    info: usize,
    domain: Vec<(f64, f64)>,
    range: Vec<(f64, f64)>,
    results: usize,
    evaluate: usize,
    release: usize,
}
impl Function {
    fn at(&self, t: f64) -> Vec<f64> {
        let mut out = vec![0.0f64; self.results.max(1)];
        if self.evaluate == 0 {
            return out;
        }
        let input = [self.domain.first().map_or(t, |d| t.clamp(d.0, d.1))];
        call_c(self.evaluate, &[self.info as u64, input.as_ptr() as u64, out.as_mut_ptr() as u64]);
        out.iter_mut().zip(&self.range).for_each(|(v, r)| *v = v.clamp(r.0, r.1));
        out
    }
}
impl Drop for Function {
    fn drop(&mut self) {
        if self.release != 0 {
            call_c(self.release, &[self.info as u64]);
        }
    }
}
/// # Safety
/// `p` is null or has `n` pairs.
unsafe fn pairs(p: *const f64, n: usize) -> Vec<(f64, f64)> {
    if p.is_null() { Vec::new() } else { unsafe { std::slice::from_raw_parts(p.cast::<[f64; 2]>(), n) }.iter().map(|p| (p[0], p[1])).collect() }
}
/// A function as apps hold it: what is shaded with it keeps the inside.
pub struct FunctionRef(Arc<Function>);
extern "C" fn function_create(info: *mut c_void, takes: usize, domain: *const f64, gives: usize, range: *const f64, calls: *const Calls) -> *mut c_void {
    // SAFETY: the caller's structure and lists, as long as it says.
    let Some(calls) = (unsafe { calls.as_ref() }).filter(|c| c.version == 0) else { return std::ptr::null_mut() };
    let (domain, range) = unsafe { (pairs(domain, takes), pairs(range, gives)) };
    own(FunctionRef(Arc::new(Function { info: info as usize, domain, range, results: gives, evaluate: calls.evaluate, release: calls.release })))
}

#[derive(Clone, Copy)]
enum Way {
    Line,
    Circles(f64, f64),
}
pub struct Shading {
    way: Way,
    start: CGPoint,
    end: CGPoint,
    /// Before the start, and after the end.
    goes_on: u32,
    stops: Vec<([f32; 4], f64)>,
}
fn shading(way: Way, space: *const c_void, (start, end): (CGPoint, CGPoint), f: *const c_void, before: bool, after: bool) -> *mut c_void {
    // SAFETY: a function of the caller's.
    let Some(FunctionRef(f)) = (unsafe { f.cast::<FunctionRef>().as_ref() }) else { return std::ptr::null_mut() };
    let parts = Parts::of(space);
    // Fine enough that no step shows.
    const STEPS: usize = 256;
    let (from, to) = f.domain.first().copied().unwrap_or((0.0, 1.0));
    let stops = (0..=STEPS).map(|i| i as f64 / STEPS as f64).map(|t| (parts.colour(&f.at(from + (to - from) * t)), t)).collect();
    own(Shading { way, start, end, goes_on: before as u32 | (after as u32) << 1, stops })
}
extern "C" fn shading_axial(space: *const c_void, start: CGPoint, end: CGPoint, f: *const c_void, before: bool, after: bool) -> *mut c_void {
    shading(Way::Line, space, (start, end), f, before, after)
}
extern "C" fn shading_radial(space: *const c_void, start: CGPoint, r0: f64, end: CGPoint, r1: f64, f: *const c_void, before: bool, after: bool) -> *mut c_void {
    shading(Way::Circles(r0, r1), space, (start, end), f, before, after)
}
extern "C" fn draw_shading(c: *mut c_void, s: *const c_void) {
    // SAFETY: a shading of the caller's.
    let (Some(c), Some(s)) = (context(c), unsafe { s.cast::<Shading>().as_ref() }) else { return };
    match s.way {
        Way::Line => c.draw_linear_stops(s.start, s.end, &s.stops, s.goes_on),
        Way::Circles(r0, r1) => c.draw_radial_stops((s.start, r0), (s.end, r1), &s.stops, s.goes_on),
    }
}
extern "C" fn retain(o: *mut c_void) -> *mut c_void {
    obuntu_abi_darwin::sysctl::cf_retain(o);
    o
}
extern "C" fn release(o: *mut c_void) {
    if !o.is_null() {
        obuntu_abi_darwin::sysctl::cf_release(o);
    }
}
extern "C" fn function_type() -> usize {
    crate::counting::FUNCTION
}
extern "C" fn shading_type() -> usize {
    crate::counting::SHADING
}

// ---------------------------------------------------------------- Contexts

fn onto(m: CGAffineTransform, p: CGPoint) -> CGPoint {
    let (x, y) = m.apply(p.x, p.y);
    CGPoint { x, y }
}
extern "C" fn point_to_device(c: *mut c_void, p: CGPoint) -> CGPoint {
    context(c).map_or(p, |c| onto(c.get_ctm(), p))
}
extern "C" fn point_to_user(c: *mut c_void, p: CGPoint) -> CGPoint {
    context(c).map_or(p, |c| onto(c.get_ctm().invert(), p))
}
fn size_through(m: CGAffineTransform, s: CGSize) -> CGSize {
    CGSize { width: s.width * m.a + s.height * m.c, height: s.width * m.b + s.height * m.d }
}
extern "C" fn size_to_device(c: *mut c_void, s: CGSize) -> CGSize {
    context(c).map_or(s, |c| size_through(c.get_ctm(), s))
}
extern "C" fn size_to_user(c: *mut c_void, s: CGSize) -> CGSize {
    context(c).map_or(s, |c| size_through(c.get_ctm().invert(), s))
}
extern "C" fn rect_to_user(c: *mut c_void, r: CGRect) -> CGRect {
    let Some(c) = context(c) else { return r };
    let m = c.get_ctm().invert();
    let far = CGPoint { x: r.origin.x + r.size.width, y: r.origin.y + r.size.height };
    let all = [r.origin, far, CGPoint { x: r.origin.x, y: far.y }, CGPoint { x: far.x, y: r.origin.y }].map(|p| onto(m, p));
    let least = |f: fn(&CGPoint) -> f64| all.iter().map(f).fold(f64::INFINITY, f64::min);
    let most = |f: fn(&CGPoint) -> f64| all.iter().map(f).fold(f64::NEG_INFINITY, f64::max);
    let (x, y) = (least(|p| p.x), least(|p| p.y));
    CGRect::new(x, y, most(|p| p.x) - x, most(|p| p.y) - y)
}
extern "C" fn is_path_empty(c: *mut c_void) -> bool {
    context(c).is_none_or(|c| c.copy_path().is_empty())
}
/// The line runs along the middle of the rectangle's edge.
pub(crate) extern "C" fn stroke_rect_with(c: *mut c_void, r: CGRect, width: f64) {
    let Some(c) = context(c) else { return };
    let before = std::mem::replace(&mut c.gstate.line_width, width);
    let kept = c.copy_path();
    let mut p = crate::cg_path::CGPath::new();
    p.add_rect(None, r);
    c.begin_path();
    crate::cg_path::replay_path_into_context(c, &p);
    c.stroke_path();
    c.begin_path();
    crate::cg_path::replay_path_into_context(c, &kept);
    c.gstate.line_width = before;
}
extern "C" fn smoothing_style(c: *mut c_void) -> i32 {
    context(c).map_or(0, |c| c.gstate.smoothing_style)
}
extern "C" fn set_smoothing_style(c: *mut c_void, style: i32) {
    if let Some(c) = context(c) {
        c.gstate.smoothing_style = style;
    }
}

// ---------------------------------------------------------------- Paths, fonts and files

extern "C" fn add_rounded(path: *mut c_void, m: *const CGAffineTransform, r: CGRect, w: f64, h: f64) {
    let made = crate::cg_drawing::cg_path_create_with_rounded_rect(r, w, h, m);
    crate::cg_drawing::cg_path_add_path(path, std::ptr::null(), made);
    crate::cg_path::cg_path_release(made);
}
extern "C" fn provider_of_file(path: *const c_char) -> *mut c_void {
    if path.is_null() {
        return std::ptr::null_mut();
    }
    use std::os::unix::ffi::OsStrExt;
    // SAFETY: the caller's text.
    let path = std::path::Path::new(std::ffi::OsStr::from_bytes(unsafe { std::ffi::CStr::from_ptr(path) }.to_bytes()));
    let Ok(bytes) = std::fs::read(path) else { return std::ptr::null_mut() };
    let data = obuntu_abi_darwin::sysctl::cf_data_create(std::ptr::null(), bytes.as_ptr(), bytes.len() as isize);
    let made = crate::ct_font::cg_data_provider_create_with_cfdata(data);
    release(data);
    made
}
extern "C" fn font_named(name: *const c_void) -> *mut c_void {
    if name.is_null() {
        return std::ptr::null_mut();
    }
    let font = crate::ct_font_create_with_name(name.cast(), 12.0, std::ptr::null());
    let made = crate::ct_font::ct_font_copy_graphics_font(font, std::ptr::null_mut());
    release(font);
    made
}
extern "C" fn destination_add_from(d: *mut c_void, source: *const c_void, index: usize, properties: *const c_void) {
    let image = crate::cg_extra::cg_image_source_create_image_at_index(source, index, std::ptr::null());
    if !image.is_null() {
        crate::cg_drawing::cg_image_destination_add_image(d, image, properties);
        release(image);
    }
}

pub fn symbols(syms: &mut HashMap<&'static str, usize>) {
    type P = *const c_void;
    let all: [(&'static str, P); 32] = [
        ("_CGContextSetFillColorSpace", set_fill_space as P),
        ("_CGContextSetStrokeColorSpace", set_stroke_space as P),
        ("_CGContextSetFillColor", set_fill_colour as P),
        ("_CGContextSetStrokeColor", set_stroke_colour as P),
        ("_CGColorSpaceCreateLab", lab_space as P),
        ("_CGFunctionCreate", function_create as P),
        ("_CGFunctionRetain", retain as P),
        ("_CGFunctionRelease", release as P),
        ("_CGFunctionGetTypeID", function_type as P),
        ("_CGShadingCreateAxial", shading_axial as P),
        ("_CGShadingCreateRadial", shading_radial as P),
        ("_CGShadingRetain", retain as P),
        ("_CGShadingRelease", release as P),
        ("_CGShadingGetTypeID", shading_type as P),
        ("_CGContextDrawShading", draw_shading as P),
        ("_CGContextConvertPointToDeviceSpace", point_to_device as P),
        ("_CGContextConvertPointToUserSpace", point_to_user as P),
        ("_CGContextConvertSizeToDeviceSpace", size_to_device as P),
        ("_CGContextConvertSizeToUserSpace", size_to_user as P),
        ("_CGContextConvertRectToUserSpace", rect_to_user as P),
        ("_CGContextIsPathEmpty", is_path_empty as P),
        ("_CGContextStrokeRectWithWidth", stroke_rect_with as P),
        ("_CGContextGetFontSmoothingStyle", smoothing_style as P),
        ("_CGContextSetFontSmoothingStyle", set_smoothing_style as P),
        ("_CGPathAddRoundedRect", add_rounded as P),
        ("_CGDataProviderCreateWithFilename", provider_of_file as P),
        ("_CGFontCreateWithFontName", font_named as P),
        ("_CGImageDestinationAddImageFromSource", destination_add_from as P),
        ("_CGPathGetTypeID", path_type as P),
        ("_CGContextGetTypeID", context_type as P),
        ("_CGFontGetTypeID", font_type as P),
        ("_CGDataProviderGetTypeID", provider_type as P),
    ];
    syms.extend(all.map(|(n, f)| (n, f as usize)));
}
extern "C" fn path_type() -> usize {
    crate::counting::PATH
}
extern "C" fn context_type() -> usize {
    crate::counting::CONTEXT
}
extern "C" fn font_type() -> usize {
    crate::counting::CG_FONT
}
extern "C" fn provider_type() -> usize {
    crate::counting::PROVIDER
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(c: &CGContext, x: usize, y: usize) -> [u8; 4] {
        c.pixels()[y * c.bytes_per_row + x * 4..][..4].try_into().unwrap()
    }
    fn raw(c: &mut CGContext) -> *mut c_void {
        std::ptr::from_mut(c).cast()
    }

    #[test]
    fn a_colour_is_read_as_its_space_says() {
        let mut c = CGContext::new(1, 1);
        let fill = |c: &mut CGContext, space: *mut c_void, parts: &[f64]| {
            set_fill_space(raw(c), space);
            set_fill_colour(raw(c), parts.as_ptr());
            release(space);
            c.gstate.fill_color
        };
        assert_eq!(fill(&mut c, crate::cg_path::cg_color_space_create_device_gray(), &[0.5, 0.25]), [0.5, 0.5, 0.5, 0.25]);
        assert_eq!(fill(&mut c, crate::cg_colorspace::cg_color_space_create_device_cmyk(), &[0.0, 1.0, 1.0, 0.0, 1.0]), [1.0, 0.0, 0.0, 1.0]);
        let white = [0.9505, 1.0, 1.089];
        let [r, g, b, _] = fill(&mut c, lab_space(white.as_ptr(), std::ptr::null(), std::ptr::null()), &[53.24, 80.09, 67.2, 1.0]);
        assert!(r > 0.99 && g < 0.02 && b < 0.02, "the red of sRGB: {r} {g} {b}");
    }

    #[test]
    fn a_shading_asks_the_app_for_its_colours() {
        extern "C" fn red_to_green(_: *mut c_void, t: *const f64, out: *mut f64) {
            let t = unsafe { *t };
            unsafe { *out.cast::<[f64; 4]>() = [1.0 - t, t, 0.0, 1.0] };
        }
        static LET_GO: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        extern "C" fn gone(_: *mut c_void) {
            LET_GO.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
        let calls = Calls { version: 0, evaluate: red_to_green as *const () as usize, release: gone as *const () as usize };
        let f = function_create(std::ptr::null_mut(), 1, [0.0, 1.0].as_ptr(), 4, std::ptr::null(), &calls);
        let s = shading_axial(std::ptr::null(), CGPoint { x: 0.0, y: 0.0 }, CGPoint { x: 100.0, y: 0.0 }, f, false, false);
        release(f);
        assert_eq!(LET_GO.load(std::sync::atomic::Ordering::Relaxed), 1);
        let mut c = CGContext::new(120, 2);
        draw_shading(raw(&mut c), s);
        release(s);
        let (first, middle, after) = (at(&c, 0, 0), at(&c, 50, 0), at(&c, 110, 0));
        assert!(first[0] > 250 && first[1] < 5, "{first:?}");
        assert!(middle[0].abs_diff(127) < 4 && middle[1].abs_diff(127) < 4, "{middle:?}");
        assert_eq!(after, [0; 4], "it does not go on past its end");
    }

    #[test]
    fn a_rectangles_line_runs_along_the_middle_of_its_edge() {
        let mut c = CGContext::new(20, 20);
        c.set_rgb_stroke_color(1.0, 0.0, 0.0, 1.0);
        stroke_rect_with(raw(&mut c), CGRect::new(5.0, 5.0, 10.0, 10.0), 2.0);
        assert_eq!([at(&c, 3, 10)[3], at(&c, 4, 10)[3], at(&c, 5, 10)[3], at(&c, 6, 10)[3]], [0, 255, 255, 0]);
        assert!(is_path_empty(raw(&mut c)));
        c.translate_ctm(3.0, 4.0);
        c.scale_ctm(2.0, 2.0);
        let p = point_to_device(raw(&mut c), CGPoint { x: 1.0, y: 1.0 });
        assert_eq!((p.x, p.y), (5.0, 6.0));
        let back = point_to_user(raw(&mut c), p);
        assert_eq!((back.x, back.y), (1.0, 1.0));
    }
}
