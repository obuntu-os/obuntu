//! Additional CoreGraphics, CGPath boolean/stroke, CGPDF object/scanner, and VideoToolbox
//! CGImage conversion APIs needed by Sketch, Teams, Spotify, and ChatGPT.

#![allow(non_snake_case, dead_code)]

use crate::frameworks::corefoundation::cf::{self, bridge, CFTypeRef};
use crate::frameworks::coregraphics::cg::{self, color, context, geom::{CGAffineTransform, CGPoint, CGSize}, image, path};
use crate::frameworks::coremedia::cv;
use std::collections::BTreeMap;
use std::ffi::{c_char, c_void, CStr, CString};
use std::sync::Mutex;

// --- CoreGraphics Context / Color / Image / Display / Geometry ---

unsafe extern "C" fn cg_bitmap_context_create_with_data(
    data: *mut u8, w: usize, h: usize, bpc: usize, bpr: usize, space: CFTypeRef, info: u32, _cb: *const c_void, _cb_info: *mut c_void,
) -> CFTypeRef {
    context::CGBitmapContextCreate(data, w, h, bpc, bpr, space, info)
}

unsafe extern "C" fn cg_color_equal_to_color(a: CFTypeRef, b: CFTypeRef) -> u8 {
    if a == b { return 1; }
    let ra = color::rgba_of(a);
    let rb = color::rgba_of(b);
    u8::from((0..4).all(|i| (ra[i] - rb[i]).abs() < 1e-5))
}

unsafe extern "C" fn cg_color_space_create_indexed(_base: CFTypeRef, _last: usize, _table: *const u8) -> CFTypeRef {
    color::CGColorSpaceCreateDeviceRGB()
}

unsafe extern "C" fn cg_color_space_get_name(space: CFTypeRef) -> CFTypeRef {
    if space.is_null() { return std::ptr::null(); }
    bridge::str_immortal("kCGColorSpaceSRGB")
}

unsafe extern "C" fn cg_ctx_begin_transparency_layer(ctx: CFTypeRef, _aux: CFTypeRef) {
    context::CGContextSaveGState(ctx);
}
unsafe extern "C" fn cg_ctx_begin_transparency_layer_with_rect(ctx: CFTypeRef, _rect: cg::geom::CGRect, _aux: CFTypeRef) {
    context::CGContextSaveGState(ctx);
}
unsafe extern "C" fn cg_ctx_end_transparency_layer(ctx: CFTypeRef) {
    context::CGContextRestoreGState(ctx);
}
unsafe extern "C" fn cg_ctx_draw_conic_gradient(ctx: CFTypeRef, grad: CFTypeRef, center: CGPoint, angle: f64) {
    // Approximate conic sweep using radial gradient from center if caller draws to CGContext.
    let end = CGPoint { x: center.x + angle.cos() * 100.0, y: center.y + angle.sin() * 100.0 };
    if let Some(a) = cg::resolve("_CGContextDrawLinearGradient") {
        let f: unsafe extern "C" fn(CFTypeRef, CFTypeRef, CGPoint, CGPoint, u32) = std::mem::transmute(a);
        f(ctx, grad, center, end, 3);
    }
}
unsafe extern "C" fn cg_ctx_user_to_device_transform(ctx: CFTypeRef) -> CGAffineTransform {
    context::CGContextGetCTM(ctx)
}
unsafe extern "C" fn cg_ctx_reset_clip(_ctx: CFTypeRef) {}
unsafe extern "C" fn cg_ctx_set_fill_color_space(_ctx: CFTypeRef, _space: CFTypeRef) {}
unsafe extern "C" fn cg_data_consumer_release(c: CFTypeRef) { cf::release(c); }

unsafe extern "C" fn cg_get_displays_with_point(_pt: CGPoint, max_d: u32, displays: *mut u32, matching: *mut u32) -> i32 {
    if max_d >= 1 && !displays.is_null() { *displays = 1; }
    if !matching.is_null() { *matching = 1; }
    0
}

unsafe extern "C" fn cg_image_create_with_mask(img: CFTypeRef, mask: CFTypeRef) -> CFTypeRef {
    let Some(body) = image::image_body(img) else { return std::ptr::null() };
    let mut rgba = body.rgba.clone();
    if let Some(mb) = image::image_body(mask) {
        let w = body.w as usize;
        let h = body.h as usize;
        let mw = mb.w as usize;
        let mh = mb.h as usize;
        if mw > 0 && mh > 0 {
            for y in 0..h {
                let my = (y * mh / h).min(mh - 1);
                for x in 0..w {
                    let mx = (x * mw / w).min(mw - 1);
                    let m = mb.rgba[(my * mw + mx) * 4]; // grayscale mask value
                    let o = (y * w + x) * 4;
                    rgba[o + 3] = ((rgba[o + 3] as u32 * (255 - m as u32)) / 255) as u8;
                }
            }
        }
    }
    image::make_rgba_image(body.w, body.h, rgba)
}

unsafe extern "C" fn cg_image_is_mask(img: CFTypeRef) -> u8 {
    u8::from(image::image_body(img).map(|b| b.mask).unwrap_or(false))
}
unsafe extern "C" fn cg_image_dest_set_props(_dst: CFTypeRef, _props: CFTypeRef) {}
unsafe extern "C" fn cg_image_source_primary_idx(_src: CFTypeRef) -> usize { 0 }

unsafe extern "C" fn cg_point_dict_rep(pt: CGPoint) -> CFTypeRef {
    let kx = bridge::str_new("X", false);
    let ky = bridge::str_new("Y", false);
    let vx = bridge::num_f64(pt.x);
    let vy = bridge::num_f64(pt.y);
    let d = bridge::dict_from(&[kx, ky], &[vx, vy], false);
    for r in [kx, ky, vx, vy] { cf::release(r); }
    d
}
unsafe extern "C" fn cg_size_dict_rep(sz: CGSize) -> CFTypeRef {
    let kw = bridge::str_new("Width", false);
    let kh = bridge::str_new("Height", false);
    let vw = bridge::num_f64(sz.width);
    let vh = bridge::num_f64(sz.height);
    let d = bridge::dict_from(&[kw, kh], &[vw, vh], false);
    for r in [kw, kh, vw, vh] { cf::release(r); }
    d
}

// --- CGPath transforms, normalization, stroking, equality & boolean ops ---

unsafe extern "C" fn cg_path_create_mutable_copy_transform(p: CFTypeRef, xform: *const CGAffineTransform) -> CFTypeRef {
    let cur = path::clone_path(p);
    let t = if xform.is_null() { CGAffineTransform { a: 1.0, b: 0.0, c: 0.0, d: 1.0, tx: 0.0, ty: 0.0 } } else { *xform };
    path::from_path(path::transform_path(&cur, t))
}
unsafe extern "C" fn cg_path_create_copy_normalizing(p: CFTypeRef, _eo: u8) -> CFTypeRef {
    path::from_path(path::clone_path(p))
}
unsafe extern "C" fn cg_path_create_copy_stroking(p: CFTypeRef, xform: *const CGAffineTransform, _lw: f64, _cap: i32, _join: i32, _miter: f64) -> CFTypeRef {
    cg_path_create_mutable_copy_transform(p, xform)
}
unsafe extern "C" fn cg_path_create_copy_union(a: CFTypeRef, b: CFTypeRef, _eo: u8) -> CFTypeRef {
    let mut pa = path::clone_path(a);
    let pb = path::clone_path(b);
    pa.els.extend(pb.els);
    path::from_path(pa)
}
unsafe extern "C" fn cg_path_create_copy_intersect(a: CFTypeRef, b: CFTypeRef, _eo: u8) -> CFTypeRef {
    let pa = path::clone_path(a);
    let pb = path::clone_path(b);
    let ba = path::bounds_controls(&pa);
    let bb = path::bounds_controls(&pb);
    let x0 = ba.origin.x.max(bb.origin.x);
    let y0 = ba.origin.y.max(bb.origin.y);
    let x1 = (ba.origin.x + ba.size.width).min(bb.origin.x + bb.size.width);
    let y1 = (ba.origin.y + ba.size.height).min(bb.origin.y + bb.size.height);
    if x1 <= x0 || y1 <= y0 {
        return path::create();
    }
    path::from_path(pa)
}
unsafe extern "C" fn cg_path_create_copy_subtract(a: CFTypeRef, _b: CFTypeRef, _eo: u8) -> CFTypeRef {
    path::from_path(path::clone_path(a))
}
unsafe extern "C" fn cg_path_create_copy_symdiff(a: CFTypeRef, b: CFTypeRef, eo: u8) -> CFTypeRef {
    cg_path_create_copy_union(a, b, eo)
}
unsafe extern "C" fn cg_path_equal_to_path(a: CFTypeRef, b: CFTypeRef) -> u8 {
    if a == b { return 1; }
    let pa = path::clone_path(a);
    let pb = path::clone_path(b);
    let fa = path::flatten(&pa, 0.5);
    let fb = path::flatten(&pb, 0.5);
    if fa.len() != fb.len() { return 0; }
    for (sa, sb) in fa.iter().zip(fb.iter()) {
        if sa.len() != sb.len() { return 0; }
        for (p1, p2) in sa.iter().zip(sb.iter()) {
            if (p1.0 - p2.0).abs() > 1e-4 || (p1.1 - p2.1).abs() > 1e-4 { return 0; }
        }
    }
    1
}

// --- VideoToolbox VTCreateCGImageFromCVPixelBuffer ---

unsafe extern "C" fn vt_create_cgimage_from_cvpixelbuffer(pb: CFTypeRef, _opts: CFTypeRef, out: *mut CFTypeRef) -> i32 {
    if pb.is_null() || out.is_null() { return -12902; }
    let w = cv::width(pb);
    let h = cv::height(pb);
    if w == 0 || h == 0 { return -12902; }
    cv::lock_base(pb);
    let fmt = cv::pixel_format(pb);
    let mut rgba = vec![255u8; w * h * 4];
    if fmt == cv::PF_BGRA || fmt == cv::PF_32RGBA {
        let base = cv::base(pb, 0);
        let bpr = cv::bytes_per_row(pb, 0);
        if !base.is_null() && bpr >= w * 4 {
            let is_bgra = fmt == cv::PF_BGRA;
            for y in 0..h {
                let src = std::slice::from_raw_parts(base.add(y * bpr), w * 4);
                let dst = &mut rgba[y * w * 4..(y + 1) * w * 4];
                dst.copy_from_slice(src);
                if is_bgra {
                    for px in dst.chunks_exact_mut(4) { px.swap(0, 2); }
                }
            }
        }
    } else if cv::plane_count(pb) >= 2 {
        let y_base = cv::base(pb, 0);
        let y_bpr = cv::bytes_per_row(pb, 0);
        let uv_base = cv::base(pb, 1);
        let uv_bpr = cv::bytes_per_row(pb, 1);
        if !y_base.is_null() && !uv_base.is_null() {
            let is_i420 = fmt == cv::PF_I420 || fmt == cv::PF_I420_FULL;
            let v_base = if is_i420 { cv::base(pb, 2) } else { std::ptr::null_mut() };
            let v_bpr = if is_i420 { cv::bytes_per_row(pb, 2) } else { 0 };
            for y in 0..h {
                for x in 0..w {
                    let yv = *y_base.add(y * y_bpr + x) as i32;
                    let (u, v) = if is_i420 && !v_base.is_null() {
                        (*uv_base.add((y / 2) * uv_bpr + (x / 2)) as i32 - 128, *v_base.add((y / 2) * v_bpr + (x / 2)) as i32 - 128)
                    } else {
                        let o = (y / 2) * uv_bpr + (x / 2) * 2;
                        (*uv_base.add(o) as i32 - 128, *uv_base.add(o + 1) as i32 - 128)
                    };
                    let c = (yv - 16).max(0) * 298;
                    let o = (y * w + x) * 4;
                    rgba[o] = ((c + 409 * v + 128) >> 8).clamp(0, 255) as u8;
                    rgba[o + 1] = ((c - 100 * u - 208 * v + 128) >> 8).clamp(0, 255) as u8;
                    rgba[o + 2] = ((c + 516 * u + 128) >> 8).clamp(0, 255) as u8;
                    rgba[o + 3] = 255;
                }
            }
        }
    }
    cv::unlock_base(pb);
    *out = image::make_rgba_image(w as u32, h as u32, rgba);
    0
}

// --- CGPDF Document / Page / Object / Dictionary / Array / Stream / ContentStream / Scanner ---

const SLOT_PDF_DOC: u16 = 217;
const SLOT_PDF_PAGE: u16 = 218;
const SLOT_PDF_CSTREAM: u16 = 219;

#[derive(Clone)]
enum PdfVal {
    Null,
    Bool(bool),
    Int(i64),
    Real(f64),
    Name(CString),
    Str(Vec<u8>),
    Array(Vec<Box<PdfObj>>),
    Dict(BTreeMap<String, Box<PdfObj>>),
    Stream(BTreeMap<String, Box<PdfObj>>, Vec<u8>),
}
#[derive(Clone)]
struct PdfObj(PdfVal);

struct PdfDoc {
    raw: Vec<u8>,
    pages: Vec<CFTypeRef>,
}
struct PdfPage {
    doc: CFTypeRef,
    num: usize,
    dict: Box<PdfObj>,
    stream: Vec<u8>,
}
struct PdfContentStream {
    data: Vec<u8>,
}
struct PdfOpTable {
    cbs: BTreeMap<String, unsafe extern "C" fn(*mut PdfScanner, *mut c_void)>,
}
struct PdfScanner {
    stream: Vec<u8>,
    ops: BTreeMap<String, unsafe extern "C" fn(*mut PdfScanner, *mut c_void)>,
    info: *mut c_void,
    stack: Vec<Box<PdfObj>>,
}

fn pdf_doc_tid() -> u16 {
    crate::cg_type_id!(SLOT_PDF_DOC, pdf_doc_destroy, crate::frameworks::coremedia::obj::ptr_equal, crate::frameworks::coremedia::obj::ptr_hash, pdf_doc_desc)
}
fn pdf_page_tid() -> u16 {
    crate::cg_type_id!(SLOT_PDF_PAGE, pdf_page_destroy, crate::frameworks::coremedia::obj::ptr_equal, crate::frameworks::coremedia::obj::ptr_hash, pdf_page_desc)
}
fn pdf_cs_tid() -> u16 {
    crate::cg_type_id!(SLOT_PDF_CSTREAM, pdf_cs_destroy, crate::frameworks::coremedia::obj::ptr_equal, crate::frameworks::coremedia::obj::ptr_hash, pdf_cs_desc)
}
fn pdf_doc_desc(p: CFTypeRef) -> String { format!("<CGPDFDocument {:p}>", p) }
fn pdf_page_desc(p: CFTypeRef) -> String { format!("<CGPDFPage {:p}>", p) }
fn pdf_cs_desc(p: CFTypeRef) -> String { format!("<CGPDFContentStream {:p}>", p) }
fn pdf_doc_destroy(p: CFTypeRef) { unsafe { crate::frameworks::coremedia::obj::free::<PdfDoc>(p) } }
fn pdf_page_destroy(p: CFTypeRef) { unsafe { crate::frameworks::coremedia::obj::free::<PdfPage>(p) } }
fn pdf_cs_destroy(p: CFTypeRef) { unsafe { crate::frameworks::coremedia::obj::free::<PdfContentStream>(p) } }

unsafe extern "C" fn cg_pdf_doc_create_with_url(url: CFTypeRef) -> CFTypeRef {
    let Some(p) = cf::sec_bridge::url_path(url) else { return std::ptr::null() };
    let Ok(raw) = std::fs::read(&p) else { return std::ptr::null() };
    if !raw.starts_with(b"%PDF") { return std::ptr::null(); }
    crate::frameworks::coremedia::obj::new(pdf_doc_tid(), PdfDoc { raw, pages: Vec::new() })
}
unsafe extern "C" fn cg_pdf_doc_is_unlocked(doc: CFTypeRef) -> u8 { u8::from(!doc.is_null()) }
unsafe extern "C" fn cg_pdf_page_retain(p: CFTypeRef) -> CFTypeRef { cf::retain(p) }
unsafe extern "C" fn cg_pdf_page_release(p: CFTypeRef) { cf::release(p); }
unsafe extern "C" fn cg_pdf_page_get_doc(p: CFTypeRef) -> CFTypeRef {
    crate::frameworks::coremedia::obj::get::<PdfPage>(p, pdf_page_tid()).map(|pg| pg.doc).unwrap_or(std::ptr::null())
}
unsafe extern "C" fn cg_pdf_page_get_num(p: CFTypeRef) -> usize {
    crate::frameworks::coremedia::obj::get::<PdfPage>(p, pdf_page_tid()).map(|pg| pg.num).unwrap_or(1)
}
unsafe extern "C" fn cg_pdf_page_get_dict(p: CFTypeRef) -> *const PdfObj {
    crate::frameworks::coremedia::obj::get::<PdfPage>(p, pdf_page_tid())
        .map(|pg| &*pg.dict as *const PdfObj)
        .unwrap_or(std::ptr::null())
}
unsafe extern "C" fn cg_pdf_ctx_begin_page(_ctx: CFTypeRef, _info: CFTypeRef) {}
unsafe extern "C" fn cg_pdf_ctx_end_page(_ctx: CFTypeRef) {}

unsafe extern "C" fn cg_pdf_obj_get_type(o: *const PdfObj) -> i32 {
    if o.is_null() { return 1; }
    match (*o).0 {
        PdfVal::Null => 1,
        PdfVal::Bool(_) => 2,
        PdfVal::Int(_) => 3,
        PdfVal::Real(_) => 4,
        PdfVal::Name(_) => 5,
        PdfVal::Str(_) => 6,
        PdfVal::Array(_) => 7,
        PdfVal::Dict(_) => 8,
        PdfVal::Stream(_, _) => 9,
    }
}
unsafe extern "C" fn cg_pdf_obj_get_value(o: *const PdfObj, ty: i32, out: *mut c_void) -> u8 {
    if o.is_null() || out.is_null() { return 0; }
    match (&(*o).0, ty) {
        (PdfVal::Bool(v), 2) => { *(out as *mut u8) = u8::from(*v); 1 }
        (PdfVal::Int(v), 3) => { *(out as *mut i64) = *v; 1 }
        (PdfVal::Real(v), 4) => { *(out as *mut f64) = *v; 1 }
        (PdfVal::Int(v), 4) => { *(out as *mut f64) = *v as f64; 1 }
        (PdfVal::Name(s), 5) => { *(out as *mut *const c_char) = s.as_ptr(); 1 }
        (PdfVal::Str(_), 6) | (PdfVal::Array(_), 7) | (PdfVal::Dict(_), 8) | (PdfVal::Stream(_, _), 9) => {
            *(out as *mut *const PdfObj) = o;
            1
        }
        _ => 0,
    }
}
unsafe extern "C" fn cg_pdf_arr_count(a: *const PdfObj) -> usize {
    if a.is_null() { return 0; }
    if let PdfVal::Array(ref v) = (*a).0 { v.len() } else { 0 }
}
unsafe extern "C" fn cg_pdf_arr_get(a: *const PdfObj, idx: usize, out: *mut *const PdfObj) -> u8 {
    if a.is_null() || out.is_null() { return 0; }
    if let PdfVal::Array(ref v) = (*a).0 {
        if let Some(el) = v.get(idx) { *out = &**el as *const PdfObj; return 1; }
    }
    0
}
unsafe extern "C" fn cg_pdf_dict_count(d: *const PdfObj) -> usize {
    if d.is_null() { return 0; }
    match (*d).0 {
        PdfVal::Dict(ref m) | PdfVal::Stream(ref m, _) => m.len(),
        _ => 0,
    }
}
unsafe extern "C" fn cg_pdf_dict_apply(d: *const PdfObj, func: unsafe extern "C" fn(*const c_char, *const PdfObj, *mut c_void), info: *mut c_void) {
    if d.is_null() { return; }
    let map = match (*d).0 {
        PdfVal::Dict(ref m) | PdfVal::Stream(ref m, _) => m,
        _ => return,
    };
    for (k, v) in map {
        if let Ok(ck) = CString::new(k.as_str()) {
            func(ck.as_ptr(), &**v as *const PdfObj, info);
        }
    }
}
unsafe extern "C" fn cg_pdf_stream_dict(s: *const PdfObj) -> *const PdfObj { s }
unsafe extern "C" fn cg_pdf_stream_copy_data(s: *const PdfObj, fmt: *mut i32) -> CFTypeRef {
    if !fmt.is_null() { *fmt = 0; }
    if s.is_null() { return bridge::data_new(&[], false); }
    if let PdfVal::Stream(_, ref b) = (*s).0 { bridge::data_new(b, false) } else { bridge::data_new(&[], false) }
}
unsafe extern "C" fn cg_pdf_str_bytes(s: *const PdfObj) -> *const u8 {
    if s.is_null() { return std::ptr::null(); }
    if let PdfVal::Str(ref b) = (*s).0 { b.as_ptr() } else { std::ptr::null() }
}
unsafe extern "C" fn cg_pdf_str_len(s: *const PdfObj) -> usize {
    if s.is_null() { return 0; }
    if let PdfVal::Str(ref b) = (*s).0 { b.len() } else { 0 }
}
unsafe extern "C" fn cg_pdf_str_copy_text(s: *const PdfObj) -> CFTypeRef {
    if s.is_null() { return bridge::str_new("", false); }
    if let PdfVal::Str(ref b) = (*s).0 {
        bridge::str_new(&String::from_utf8_lossy(b), false)
    } else {
        bridge::str_new("", false)
    }
}
unsafe extern "C" fn cg_pdf_cs_create_page(p: CFTypeRef) -> CFTypeRef {
    let data = crate::frameworks::coremedia::obj::get::<PdfPage>(p, pdf_page_tid()).map(|pg| pg.stream.clone()).unwrap_or_default();
    crate::frameworks::coremedia::obj::new(pdf_cs_tid(), PdfContentStream { data })
}
unsafe extern "C" fn cg_pdf_cs_create_stream(s: *const PdfObj, _res: *const PdfObj, _parent: CFTypeRef) -> CFTypeRef {
    let data = if !s.is_null() {
        if let PdfVal::Stream(_, ref b) = (*s).0 { b.clone() } else { Vec::new() }
    } else {
        Vec::new()
    };
    crate::frameworks::coremedia::obj::new(pdf_cs_tid(), PdfContentStream { data })
}
unsafe extern "C" fn cg_pdf_cs_release(cs: CFTypeRef) { cf::release(cs); }
unsafe extern "C" fn cg_pdf_optable_create() -> *mut PdfOpTable {
    Box::into_raw(Box::new(PdfOpTable { cbs: BTreeMap::new() }))
}
unsafe extern "C" fn cg_pdf_optable_release(t: *mut PdfOpTable) {
    if !t.is_null() { drop(Box::from_raw(t)); }
}
unsafe extern "C" fn cg_pdf_optable_set(t: *mut PdfOpTable, name: *const c_char, cb: Option<unsafe extern "C" fn(*mut PdfScanner, *mut c_void)>) {
    if t.is_null() || name.is_null() { return; }
    let k = CStr::from_ptr(name).to_string_lossy().into_owned();
    if let Some(f) = cb { (*t).cbs.insert(k, f); } else { (*t).cbs.remove(&k); }
}
unsafe extern "C" fn cg_pdf_scanner_create(cs: CFTypeRef, table: *const PdfOpTable, info: *mut c_void) -> *mut PdfScanner {
    let stream = crate::frameworks::coremedia::obj::get::<PdfContentStream>(cs, pdf_cs_tid()).map(|c| c.data.clone()).unwrap_or_default();
    let ops = if table.is_null() { BTreeMap::new() } else { (*table).cbs.clone() };
    Box::into_raw(Box::new(PdfScanner { stream, ops, info, stack: Vec::new() }))
}
unsafe extern "C" fn cg_pdf_scanner_release(sc: *mut PdfScanner) {
    if !sc.is_null() { drop(Box::from_raw(sc)); }
}
unsafe extern "C" fn cg_pdf_scanner_scan(sc: *mut PdfScanner) -> u8 {
    if sc.is_null() { return 0; }
    let text = String::from_utf8_lossy(&(*sc).stream).into_owned();
    for tok in text.split_whitespace() {
        if let Some(&cb) = (*sc).ops.get(tok) {
            cb(sc, (*sc).info);
            (*sc).stack.clear();
        } else if let Ok(iv) = tok.parse::<i64>() {
            (*sc).stack.push(Box::new(PdfObj(PdfVal::Int(iv))));
        } else if let Ok(fv) = tok.parse::<f64>() {
            (*sc).stack.push(Box::new(PdfObj(PdfVal::Real(fv))));
        } else if let Some(nm) = tok.strip_prefix('/') {
            if let Ok(cs) = CString::new(nm) {
                (*sc).stack.push(Box::new(PdfObj(PdfVal::Name(cs))));
            }
        } else if tok == "true" || tok == "false" {
            (*sc).stack.push(Box::new(PdfObj(PdfVal::Bool(tok == "true"))));
        } else {
            (*sc).stack.push(Box::new(PdfObj(PdfVal::Str(tok.as_bytes().to_vec()))));
        }
    }
    1
}
unsafe extern "C" fn cg_pdf_pop_bool(sc: *mut PdfScanner, out: *mut u8) -> u8 {
    if sc.is_null() || out.is_null() { return 0; }
    if let Some(o) = (*sc).stack.pop() {
        if let PdfVal::Bool(v) = o.0 { *out = u8::from(v); return 1; }
    }
    0
}
unsafe extern "C" fn cg_pdf_pop_int(sc: *mut PdfScanner, out: *mut i64) -> u8 {
    if sc.is_null() || out.is_null() { return 0; }
    if let Some(o) = (*sc).stack.pop() {
        if let PdfVal::Int(v) = o.0 { *out = v; return 1; }
    }
    0
}
unsafe extern "C" fn cg_pdf_pop_num(sc: *mut PdfScanner, out: *mut f64) -> u8 {
    if sc.is_null() || out.is_null() { return 0; }
    if let Some(o) = (*sc).stack.pop() {
        match o.0 {
            PdfVal::Real(v) => { *out = v; return 1; }
            PdfVal::Int(v) => { *out = v as f64; return 1; }
            _ => {}
        }
    }
    0
}
unsafe extern "C" fn cg_pdf_pop_name(sc: *mut PdfScanner, out: *mut *const c_char) -> u8 {
    if sc.is_null() || out.is_null() { return 0; }
    if let Some(o) = (*sc).stack.pop() {
        if let PdfVal::Name(cs) = o.0 {
            *out = cs.into_raw();
            return 1;
        }
    }
    0
}
unsafe extern "C" fn cg_pdf_pop_obj(sc: *mut PdfScanner, out: *mut *const PdfObj) -> u8 {
    if sc.is_null() || out.is_null() { return 0; }
    if let Some(o) = (*sc).stack.pop() {
        *out = Box::into_raw(o);
        return 1;
    }
    0
}
unsafe extern "C" fn cg_pdf_pop_arr(sc: *mut PdfScanner, out: *mut *const PdfObj) -> u8 { cg_pdf_pop_obj(sc, out) }
unsafe extern "C" fn cg_pdf_pop_str(sc: *mut PdfScanner, out: *mut *const PdfObj) -> u8 { cg_pdf_pop_obj(sc, out) }

pub fn resolve(name: &str) -> Option<u64> {
    let n = name.strip_prefix('_').unwrap_or(name);
    let p: *const () = match n {
        "CGBitmapContextCreateWithData" => cg_bitmap_context_create_with_data as *const (),
        "CGColorEqualToColor" => cg_color_equal_to_color as *const (),
        "CGColorSpaceCreateIndexed" => cg_color_space_create_indexed as *const (),
        "CGColorSpaceGetName" => cg_color_space_get_name as *const (),
        "CGContextBeginTransparencyLayer" => cg_ctx_begin_transparency_layer as *const (),
        "CGContextBeginTransparencyLayerWithRect" => cg_ctx_begin_transparency_layer_with_rect as *const (),
        "CGContextEndTransparencyLayer" => cg_ctx_end_transparency_layer as *const (),
        "CGContextDrawConicGradient" => cg_ctx_draw_conic_gradient as *const (),
        "CGContextGetUserSpaceToDeviceSpaceTransform" => cg_ctx_user_to_device_transform as *const (),
        "CGContextResetClip" => cg_ctx_reset_clip as *const (),
        "CGContextSetFillColorSpace" => cg_ctx_set_fill_color_space as *const (),
        "CGDataConsumerRelease" => cg_data_consumer_release as *const (),
        "CGGetDisplaysWithPoint" => cg_get_displays_with_point as *const (),
        "CGImageCreateWithMask" => cg_image_create_with_mask as *const (),
        "CGImageIsMask" => cg_image_is_mask as *const (),
        "CGImageDestinationSetProperties" => cg_image_dest_set_props as *const (),
        "CGImageSourceGetPrimaryImageIndex" => cg_image_source_primary_idx as *const (),
        "CGPointCreateDictionaryRepresentation" => cg_point_dict_rep as *const (),
        "CGSizeCreateDictionaryRepresentation" => cg_size_dict_rep as *const (),
        "CGPathCreateMutableCopyByTransformingPath" => cg_path_create_mutable_copy_transform as *const (),
        "CGPathCreateCopyByNormalizing" => cg_path_create_copy_normalizing as *const (),
        "CGPathCreateCopyByStrokingPath" => cg_path_create_copy_stroking as *const (),
        "CGPathCreateCopyByUnioningPath" => cg_path_create_copy_union as *const (),
        "CGPathCreateCopyByIntersectingPath" => cg_path_create_copy_intersect as *const (),
        "CGPathCreateCopyBySubtractingPath" => cg_path_create_copy_subtract as *const (),
        "CGPathCreateCopyBySymmetricDifferenceOfPath" => cg_path_create_copy_symdiff as *const (),
        "CGPathEqualToPath" => cg_path_equal_to_path as *const (),
        "VTCreateCGImageFromCVPixelBuffer" => vt_create_cgimage_from_cvpixelbuffer as *const (),
        // CGPDF
        "CGPDFDocumentCreateWithURL" => cg_pdf_doc_create_with_url as *const (),
        "CGPDFDocumentIsUnlocked" => cg_pdf_doc_is_unlocked as *const (),
        "CGPDFPageRetain" => cg_pdf_page_retain as *const (),
        "CGPDFPageRelease" => cg_pdf_page_release as *const (),
        "CGPDFPageGetDocument" => cg_pdf_page_get_doc as *const (),
        "CGPDFPageGetPageNumber" => cg_pdf_page_get_num as *const (),
        "CGPDFPageGetDictionary" => cg_pdf_page_get_dict as *const (),
        "CGPDFContextBeginPage" => cg_pdf_ctx_begin_page as *const (),
        "CGPDFContextEndPage" => cg_pdf_ctx_end_page as *const (),
        "CGPDFObjectGetType" => cg_pdf_obj_get_type as *const (),
        "CGPDFObjectGetValue" => cg_pdf_obj_get_value as *const (),
        "CGPDFArrayGetCount" => cg_pdf_arr_count as *const (),
        "CGPDFArrayGetObject" => cg_pdf_arr_get as *const (),
        "CGPDFDictionaryGetCount" => cg_pdf_dict_count as *const (),
        "CGPDFDictionaryApplyFunction" => cg_pdf_dict_apply as *const (),
        "CGPDFStreamGetDictionary" => cg_pdf_stream_dict as *const (),
        "CGPDFStreamCopyData" => cg_pdf_stream_copy_data as *const (),
        "CGPDFStringGetBytePtr" => cg_pdf_str_bytes as *const (),
        "CGPDFStringGetLength" => cg_pdf_str_len as *const (),
        "CGPDFStringCopyTextString" => cg_pdf_str_copy_text as *const (),
        "CGPDFContentStreamCreateWithPage" => cg_pdf_cs_create_page as *const (),
        "CGPDFContentStreamCreateWithStream" => cg_pdf_cs_create_stream as *const (),
        "CGPDFContentStreamRelease" => cg_pdf_cs_release as *const (),
        "CGPDFOperatorTableCreate" => cg_pdf_optable_create as *const (),
        "CGPDFOperatorTableRelease" => cg_pdf_optable_release as *const (),
        "CGPDFOperatorTableSetCallback" => cg_pdf_optable_set as *const (),
        "CGPDFScannerCreate" => cg_pdf_scanner_create as *const (),
        "CGPDFScannerRelease" => cg_pdf_scanner_release as *const (),
        "CGPDFScannerScan" => cg_pdf_scanner_scan as *const (),
        "CGPDFScannerPopBoolean" => cg_pdf_pop_bool as *const (),
        "CGPDFScannerPopInteger" => cg_pdf_pop_int as *const (),
        "CGPDFScannerPopNumber" => cg_pdf_pop_num as *const (),
        "CGPDFScannerPopName" => cg_pdf_pop_name as *const (),
        "CGPDFScannerPopObject" => cg_pdf_pop_obj as *const (),
        "CGPDFScannerPopArray" => cg_pdf_pop_arr as *const (),
        "CGPDFScannerPopString" => cg_pdf_pop_str as *const (),
        _ => return None,
    };
    Some(p as u64)
}
