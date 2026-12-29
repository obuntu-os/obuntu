//! Glyph outlines, from FreeType, for any font the app has: installed files and fonts it
//! downloaded alike.

use crate::cg_path::CGPath;
use crate::context::{CGAffineTransform, CGContext, CGPoint};
use crate::ct_font::SfntFont;
use std::collections::HashMap;
use std::ffi::{c_char, c_int, c_long, c_void};
use std::sync::{Arc, Mutex, OnceLock};

extern "C" {
    fn dlopen(name: *const c_char, flags: c_int) -> *mut c_void;
    fn dlsym(lib: *mut c_void, name: *const c_char) -> *mut c_void;
}

#[repr(C)]
struct FtVector {
    x: c_long,
    y: c_long,
}

type ToOne = extern "C" fn(*const FtVector, *mut c_void) -> c_int;
type ToTwo = extern "C" fn(*const FtVector, *const FtVector, *mut c_void) -> c_int;
type ToThree = extern "C" fn(*const FtVector, *const FtVector, *const FtVector, *mut c_void) -> c_int;

#[repr(C)]
struct FtOutlineFuncs {
    move_to: ToOne,
    line_to: ToOne,
    conic_to: ToTwo,
    cubic_to: ToThree,
    shift: c_int,
    delta: c_long,
}

const FT_LOAD_NO_SCALE: i32 = 1;
const FT_LOAD_NO_HINTING: i32 = 1 << 1;
const FT_LOAD_NO_BITMAP: i32 = 1 << 3;
/// `FT_FaceRec.glyph` and `FT_GlyphSlotRec.outline` on 64-bit Linux.
const FACE_GLYPH: usize = 152;
const SLOT_OUTLINE: usize = 200;

struct FreeType {
    library: usize,
    new_memory_face: extern "C" fn(*mut c_void, *const u8, c_long, c_long, *mut *mut c_void) -> c_int,
    load_glyph: extern "C" fn(*mut c_void, u32, i32) -> c_int,
    decompose: extern "C" fn(*mut c_void, *const FtOutlineFuncs, *mut c_void) -> c_int,
}

fn freetype() -> Option<&'static FreeType> {
    static F: OnceLock<Option<FreeType>> = OnceLock::new();
    F.get_or_init(|| unsafe {
        let lib = dlopen(c"libfreetype.so.6".as_ptr(), 2);
        if lib.is_null() {
            return None;
        }
        let find = |name: &std::ffi::CStr| Some(dlsym(lib, name.as_ptr())).filter(|p| !p.is_null());
        let init: extern "C" fn(*mut *mut c_void) -> c_int = std::mem::transmute(find(c"FT_Init_FreeType")?);
        let mut library = std::ptr::null_mut();
        if init(&mut library) != 0 {
            return None;
        }
        Some(FreeType {
            library: library as usize,
            new_memory_face: std::mem::transmute::<*mut c_void, _>(find(c"FT_New_Memory_Face")?),
            load_glyph: std::mem::transmute::<*mut c_void, _>(find(c"FT_Load_Glyph")?),
            decompose: std::mem::transmute::<*mut c_void, _>(find(c"FT_Outline_Decompose")?),
        })
    })
    .as_ref()
}

/// An opened font: FreeType reads from its bytes for as long as it is open.
struct Face {
    font: Arc<SfntFont>,
    handle: usize,
    outlines: HashMap<u16, Arc<CGPath>>,
}

/// The outline of a glyph in font units, y upwards; empty for a space.
pub fn outline(font: &Arc<SfntFont>, glyph: u16) -> Arc<CGPath> {
    static FACES: OnceLock<Mutex<HashMap<usize, Face>>> = OnceLock::new();
    let mut faces = FACES.get_or_init(|| Mutex::new(HashMap::new())).lock().unwrap();
    let Some(ft) = freetype() else { return Arc::default() };
    let face = faces.entry(Arc::as_ptr(font) as usize).or_insert_with(|| {
        let mut handle = std::ptr::null_mut();
        let rc = (ft.new_memory_face)(ft.library as *mut c_void, font.raw.as_ptr(), font.raw.len() as c_long, 0, &mut handle);
        if rc != 0 {
            eprintln!("[obuntu-mac-aot] font {:?} cannot be opened (FreeType error {rc})", font.full_name);
        }
        Face { font: font.clone(), handle: if rc == 0 { handle as usize } else { 0 }, outlines: HashMap::new() }
    });
    debug_assert!(Arc::ptr_eq(&face.font, font));
    if let Some(p) = face.outlines.get(&glyph) {
        return p.clone();
    }
    let mut path = CGPath::new();
    if face.handle != 0 && (ft.load_glyph)(face.handle as *mut c_void, glyph as u32, FT_LOAD_NO_SCALE | FT_LOAD_NO_HINTING | FT_LOAD_NO_BITMAP) == 0 {
        let slot = unsafe { *((face.handle + FACE_GLYPH) as *const usize) };
        let mut to = Builder { path: &mut path, open: false };
        let funcs = FtOutlineFuncs { move_to, line_to, conic_to, cubic_to, shift: 0, delta: 0 };
        (ft.decompose)((slot + SLOT_OUTLINE) as *mut c_void, &funcs, &mut to as *mut Builder as *mut c_void);
        if to.open {
            path.close_subpath();
        }
    }
    let path = Arc::new(path);
    face.outlines.insert(glyph, path.clone());
    path
}

struct Builder<'a> {
    path: &'a mut CGPath,
    open: bool,
}

unsafe fn builder<'a>(user: *mut c_void) -> &'a mut Builder<'a> {
    unsafe { &mut *(user as *mut Builder) }
}
unsafe fn point(v: *const FtVector) -> (f64, f64) {
    unsafe { ((*v).x as f64, (*v).y as f64) }
}

extern "C" fn move_to(to: *const FtVector, user: *mut c_void) -> c_int {
    let (b, (x, y)) = unsafe { (builder(user), point(to)) };
    if b.open {
        b.path.close_subpath();
    }
    b.open = true;
    b.path.move_to(None, x, y);
    0
}
extern "C" fn line_to(to: *const FtVector, user: *mut c_void) -> c_int {
    let (b, (x, y)) = unsafe { (builder(user), point(to)) };
    b.path.add_line_to(None, x, y);
    0
}
extern "C" fn conic_to(c: *const FtVector, to: *const FtVector, user: *mut c_void) -> c_int {
    let (b, (cx, cy), (x, y)) = unsafe { (builder(user), point(c), point(to)) };
    b.path.add_quad_curve_to(None, cx, cy, x, y);
    0
}
extern "C" fn cubic_to(c1: *const FtVector, c2: *const FtVector, to: *const FtVector, user: *mut c_void) -> c_int {
    let (b, (ax, ay), (bx, by), (x, y)) = unsafe { (builder(user), point(c1), point(c2), point(to)) };
    b.path.add_curve_to(None, ax, ay, bx, by, x, y);
    0
}

/// How much of each pixel a glyph covers, at one size and place within a pixel.
struct Shape {
    left: i32,
    top: i32,
    width: u32,
    height: u32,
    cover: Vec<u8>,
}
/// A font, a glyph, how it is turned and sized, and the quarter of a pixel it begins at.
type ShapeKey = (usize, u16, [u32; 4], [u8; 2]);
#[derive(Default)]
struct Shapes {
    known: obuntu_abi_darwin::fast::HashMap<ShapeKey, Arc<Shape>>,
    bytes: usize,
}
/// The shape of a glyph for a matrix from font units to pixels, and the pixel it is counted from;
/// `None` for one so large that it is better drawn at once.
fn shape(font: &Arc<SfntFont>, glyph: u16, to: &CGAffineTransform) -> Option<(i32, i32, Arc<Shape>)> {
    const PARTS: f64 = 4.0;
    const MOST_BYTES: usize = 4 << 20;
    const LARGEST: f64 = 256.0;
    static SHAPES: Mutex<Option<Shapes>> = Mutex::new(None);
    if ![to.a, to.b, to.c, to.d, to.tx, to.ty].iter().all(|v| v.is_finite()) || to.tx.abs().max(to.ty.abs()) > 1e6 {
        return None;
    }
    let split = |v: f64| {
        let v = (v * PARTS).round();
        ((v / PARTS).floor() as i32, v.rem_euclid(PARTS) as u8)
    };
    let ((x, px), (y, py)) = (split(to.tx), split(to.ty));
    let key = (Arc::as_ptr(font) as usize, glyph, [to.a, to.b, to.c, to.d].map(|v| (v as f32).to_bits()), [px, py]);
    let lock = || SHAPES.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(s) = lock().get_or_insert_default().known.get(&key) {
        return Some((x, y, s.clone()));
    }
    let own = CGAffineTransform { tx: f64::from(px) / PARTS, ty: f64::from(py) / PARTS, ..*to };
    let mut runs = outline(font, glyph).transformed(&own).flatten(16);
    let points = || runs.iter().flat_map(|r| r.0.iter());
    let (low, high) = points().fold(([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]), |(l, h), p| ([l[0].min(p.x), l[1].min(p.y)], [h[0].max(p.x), h[1].max(p.y)]));
    let new = if low[0] > high[0] {
        Shape { left: 0, top: 0, width: 0, height: 0, cover: Vec::new() }
    } else {
        let (left, top) = (low[0].floor(), low[1].floor());
        let (w, h) = (high[0].ceil() - left, high[1].ceil() - top);
        if w.max(h) > LARGEST {
            return None;
        }
        let (width, height) = (w.max(1.0) as u32, h.max(1.0) as u32);
        let polygons: Vec<crate::raster::Subpath> = runs.drain(..).map(|(p, closed)| crate::raster::Subpath { points: p.iter().map(|p| (p.x - left, p.y - top)).collect(), closed }).collect();
        let mut cover = vec![0u8; (width * height) as usize];
        crate::raster::fill(&polygons, crate::raster::FillRule::NonZero, width, height, |x, y, c| cover[(y as u32 * width + x as u32) as usize] = (c * 255.0 + 0.5) as u8);
        Shape { left: left as i32, top: top as i32, width, height, cover }
    };
    let new = Arc::new(new);
    let mut all = lock();
    let all = all.get_or_insert_default();
    if all.bytes > MOST_BYTES {
        *all = Shapes::default();
    }
    all.bytes += new.cover.len() + size_of::<Shape>() + size_of::<ShapeKey>();
    all.known.insert(key, new.clone());
    Some((x, y, new))
}

/// Draws glyphs at `positions`, in the context's text space. `matrix` takes font units to
/// that space.
pub fn draw(ctx: &mut CGContext, font: &Arc<SfntFont>, matrix: CGAffineTransform, glyphs: &[u16], positions: &[CGPoint]) {
    const INVISIBLE: i32 = 3;
    let mode = ctx.gstate.text_drawing_mode;
    if mode == INVISIBLE {
        return;
    }
    // Text modes 0 to 2 are fill, stroke and both; from 4 the same again, also clipping.
    let drawing = [0, 2, 3][(mode & 3).clamp(0, 2) as usize];
    // Filled in one colour, a glyph looks the same each time.
    let plain = mode == 0 && ctx.gstate.shadow.is_none() && ctx.gstate.fill_pattern.is_none();
    let text = CGAffineTransform { tx: ctx.text_x, ty: ctx.text_y, ..ctx.gstate.text_matrix }.concat(ctx.device_matrix());
    for (&glyph, p) in glyphs.iter().zip(positions) {
        if plain {
            let to = matrix.concat(CGAffineTransform { a: 1.0, b: 0.0, c: 0.0, d: 1.0, tx: p.x, ty: p.y }).concat(text);
            if let Some((x, y, s)) = shape(font, glyph, &to) {
                ctx.blend_alpha_mask(x + s.left, y + s.top, s.width, s.height, &s.cover);
                continue;
            }
        }
        let path = outline(font, glyph);
        if path.is_empty() {
            continue;
        }
        ctx.save_gstate();
        // The text position is where the matrix moves to.
        ctx.concat_ctm(CGAffineTransform { tx: ctx.text_x, ty: ctx.text_y, ..ctx.gstate.text_matrix });
        ctx.translate_ctm(p.x, p.y);
        ctx.begin_path();
        crate::cg_path::replay_path_into_context(ctx, &path.transformed(&matrix));
        ctx.draw_path(drawing);
        ctx.restore_gstate();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pixel_format::PixelFormat;

    /// An `L` drawn in a bitmap like the ones Skia makes: solid at the left and along the
    /// bottom, empty at the top right.
    #[test]
    fn glyphs_have_their_shape_and_stand_upright() {
        let font = crate::ct_font::default_sfnt_font();
        let glyph = font.glyph_for_codepoint('L' as u32);
        let format = PixelFormat::from_bitmap_info(8, 3, 2 | 0x2000).unwrap();
        let mut ctx = unsafe { CGContext::bitmap(std::ptr::null_mut(), 40, 40, 0, format) }.unwrap();
        ctx.set_rgb_fill_color(1.0, 0.0, 0.0, 1.0);
        let scale = 40.0 / font.units_per_em as f64;
        draw(&mut ctx, &font, CGAffineTransform::scale(scale, scale), &[glyph], &[CGPoint { x: 4.0, y: 4.0 }]);
        let img = ctx.to_image();
        let inked = |xs: std::ops::Range<usize>, ys: std::ops::Range<usize>| {
            ys.flat_map(|y| xs.clone().map(move |x| (x, y))).filter(|(x, y)| img.rgba[(y * 40 + x) * 4 + 3] > 128).count()
        };
        // Rows count from the top.
        assert!(inked(4..14, 10..34) > 40, "the stem");
        assert!(inked(4..26, 31..38) > 30, "the foot is at the bottom");
        assert_eq!(inked(18..40, 0..26), 0, "nothing at the top right");
        let p = ctx.pixels().chunks_exact(4).find(|p| p[3] == 255).unwrap();
        assert_eq!(p, [0, 0, 255, 255], "red, blue first");
    }

    /// Drawn from a kept shape and from its outline, a glyph covers the same.
    #[test]
    fn a_kept_shape_is_the_glyph() {
        let font = crate::ct_font::default_sfnt_font();
        let glyph = font.glyph_for_codepoint('g' as u32);
        let format = PixelFormat::from_bitmap_info(8, 3, 1).unwrap();
        let scale = 30.0 / font.units_per_em as f64;
        let draw_at = |x: f64, y: f64, turned: f64, outlined: bool| {
            let mut ctx = unsafe { CGContext::bitmap(std::ptr::null_mut(), 60, 60, 0, format) }.unwrap();
            ctx.set_rgb_fill_color(1.0, 1.0, 1.0, 1.0);
            if outlined {
                // A pattern or shadow takes the other way; so does clipping to text.
                ctx.gstate.text_drawing_mode = 4;
            }
            ctx.concat_ctm(CGAffineTransform { a: turned.cos(), b: turned.sin(), c: -turned.sin(), d: turned.cos(), tx: 0.0, ty: 0.0 });
            draw(&mut ctx, &font, CGAffineTransform::scale(scale, scale), &[glyph, glyph], &[CGPoint { x, y }, CGPoint { x: x + 18.25, y }]);
            ctx.to_image().rgba.chunks_exact(4).map(|p| i32::from(p[3])).collect::<Vec<_>>()
        };
        for (x, y, turned) in [(4.0, 20.0, 0.0), (4.25, 20.5, 0.0), (14.0, 12.0, 0.3)] {
            let (kept, drawn) = (draw_at(x, y, turned, false), draw_at(x, y, turned, true));
            assert!(kept.iter().sum::<i32>() > 10_000);
            let worst = kept.iter().zip(&drawn).map(|(a, b)| (a - b).abs()).max().unwrap();
            // A turned one is moved by up to an eighth of a pixel.
            assert!(worst <= if turned == 0.0 { 3 } else { 48 }, "{worst} at {x},{y} turned {turned}");
        }
    }

    #[test]
    fn eight_bit_masks_stay_inside_their_memory() {
        let format = PixelFormat::from_bitmap_info(8, 1, 7).unwrap();
        let mut memory = [0u8; 10 * 10 + 64];
        let mut ctx = unsafe { CGContext::bitmap(memory.as_mut_ptr(), 10, 10, 10, format) }.unwrap();
        ctx.fill_rect(crate::context::CGRect::new(0.0, 0.0, 10.0, 5.0));
        drop(ctx);
        // The bottom half is filled, and nothing after the bitmap is touched.
        assert!(memory[..50].iter().all(|&b| b == 0) && memory[50..100].iter().all(|&b| b == 255));
        assert!(memory[100..].iter().all(|&b| b == 0));
    }

    /// Chromium copies web fonts with attributes that only say how to vary them.
    #[test]
    fn copying_a_font_with_other_attributes_keeps_the_font() {
        use crate::ct_font::*;
        let bytes = crate::ct_font::default_sfnt_font().raw.clone();
        // Loaded from its own copy of the data, so falling back to the default font would show.
        let data = obuntu_abi_darwin::sysctl::cf_data_create(std::ptr::null(), bytes.as_ptr(), bytes.len() as isize);
        let desc = ct_font_manager_create_font_descriptor_from_data(data);
        let web = ct_font_create_with_font_descriptor(desc, 12.0, std::ptr::null());
        let only_size = ct_font_descriptor_create_with_attributes(std::ptr::null());
        let copy = ct_font_create_copy_with_attributes(web, 20.0, std::ptr::null(), only_size);
        assert!(same_font_data(web, copy));
    }
}
