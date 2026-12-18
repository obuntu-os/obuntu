//! NSImage, NSImageRep, NSBitmapImageRep, NSCustomImageRep.
//!
//! Bitmaps are RGBA, 8 bits per sample, premultiplied (NSBitmapFormat 0), the
//! layout CoreGraphics bitmap contexts use here. PNG/JPEG/BMP decode through
//! CoreGraphics; `.icns` files are read for their PNG members.

use super::graphics;
use super::support::*;
use crate::frameworks::corefoundation::cf::{self, bridge};
use crate::frameworks::coregraphics::cg::{color as cgcolor, context as cg, image as cgimage};
use crate::frameworks::objc;
use std::sync::{Mutex, OnceLock};

// ---------------------------------------------------------------------------
// Image reps

pub struct RepState {
    size: NSSize,
    pw: i64,
    ph: i64,
    /// Premultiplied RGBA, row 0 at the top.
    data: Vec<u8>,
    ctx: usize,
    cg: usize,
    has_alpha: bool,
    /// NSCustomImageRep: delegate + selector, or a drawing block.
    draw_delegate: u64,
    draw_sel: u64,
    draw_block: u64,
    draw_flipped: bool,
}

impl Default for RepState {
    fn default() -> Self {
        Self { size: size(0.0, 0.0), pw: 0, ph: 0, data: Vec::new(), ctx: 0, cg: 0, has_alpha: true, draw_delegate: 0, draw_sel: 0, draw_block: 0, draw_flipped: false }
    }
}
fn rs(obj: u64) -> Option<&'static mut RepState> {
    st_of::<RepState>(obj, "NSImageRep")
}

fn premultiply(mut px: Vec<u8>) -> Vec<u8> {
    for p in px.chunks_exact_mut(4) {
        let a = p[3] as u32;
        if a != 255 {
            for c in 0..3 {
                p[c] = ((p[c] as u32 * a + 127) / 255) as u8;
            }
        }
    }
    px
}
fn unpremultiply(px: &[u8]) -> Vec<u8> {
    let mut out = px.to_vec();
    for p in out.chunks_exact_mut(4) {
        let a = p[3] as u32;
        if a != 0 && a != 255 {
            for c in 0..3 {
                p[c] = ((p[c] as u32 * 255 + a / 2) / a).min(255) as u8;
            }
        }
    }
    out
}

fn new_rep(w: i64, h: i64, data: Vec<u8>, pt: NSSize) -> u64 {
    let rep = unsafe { objc::msg_send(class("NSBitmapImageRep"), "alloc", &[]) };
    if let Some(r) = rs(rep) {
        r.pw = w;
        r.ph = h;
        r.data = data;
        r.size = pt;
        r.has_alpha = true;
    }
    rep
}

/// Empty premultiplied bitmap rep (+1) of `w`×`h` pixels representing `pt` points.
pub fn new_bitmap_rep(w: i64, h: i64, pt: NSSize) -> u64 {
    let rep = new_rep(w.max(1), h.max(1), vec![0u8; (w.max(1) * h.max(1) * 4) as usize], pt);
    objc::push_autorelease(rep)
}

/// A CG bitmap context drawing into the rep's pixels (origin bottom left, 1 unit = 1 pixel).
pub fn bitmap_rep_context(rep: u64) -> cf::CFTypeRef {
    let Some(r) = rs(rep) else { return std::ptr::null() };
    if r.ctx != 0 {
        return r.ctx as cf::CFTypeRef;
    }
    if r.pw <= 0 || r.ph <= 0 {
        return std::ptr::null();
    }
    if r.data.len() < (r.pw * r.ph * 4) as usize {
        r.data.resize((r.pw * r.ph * 4) as usize, 0);
    }
    let cs = unsafe { cgcolor::CGColorSpaceCreateDeviceRGB() };
    let ctx = unsafe { cg::CGBitmapContextCreate(r.data.as_mut_ptr(), r.pw as usize, r.ph as usize, 8, r.pw as usize * 4, cs, 1) };
    cf::release(cs);
    r.ctx = ctx as usize;
    invalidate_cg(rep);
    ctx
}

fn invalidate_cg(rep: u64) {
    if let Some(r) = rs(rep) {
        if r.cg != 0 {
            cf::release(r.cg as cf::CFTypeRef);
            r.cg = 0;
        }
    }
}

/// CGImage of a bitmap rep (cached until the pixels change).
fn rep_cgimage(rep: u64) -> cf::CFTypeRef {
    let Some(r) = rs(rep) else { return std::ptr::null() };
    if r.cg != 0 && r.ctx == 0 {
        return r.cg as cf::CFTypeRef;
    }
    if r.pw <= 0 || r.ph <= 0 {
        return std::ptr::null();
    }
    if r.cg != 0 {
        cf::release(r.cg as cf::CFTypeRef);
    }
    let straight = unpremultiply(&r.data);
    let prov = unsafe { cgimage::CGDataProviderCreateWithData(std::ptr::null_mut(), straight.as_ptr(), straight.len(), None) };
    let cs = unsafe { cgcolor::CGColorSpaceCreateDeviceRGB() };
    // kCGImageAlphaLast (straight RGBA).
    let img = unsafe { cgimage::CGImageCreate(r.pw as usize, r.ph as usize, 8, 32, r.pw as usize * 4, cs, 3, prov, std::ptr::null(), false, 0) };
    cf::release(prov);
    cf::release(cs);
    r.cg = img as usize;
    img
}

fn rep_from_cgimage(img: cf::CFTypeRef) -> Option<u64> {
    let body = cgimage::image_body(img)?;
    let px = premultiply(body.rgba.clone());
    Some(new_rep(body.w as i64, body.h as i64, px, size(body.w as f64, body.h as f64)))
}

fn reps_from_bytes(bytes: &[u8]) -> Vec<u64> {
    if bytes.len() > 8 && &bytes[..4] == b"icns" {
        return icns_reps(bytes);
    }
    if bytes.len() > 8 && &bytes[..4] == b"%PDF" {
        if let Some((w, h, pw, ph, rgba)) = super::car::render_pdf_rgba(bytes, 2.0) {
            return vec![new_rep(w as i64, h as i64, rgba, size(pw, ph))];
        }
    }
    if let Some((w, h, px, _)) = cgimage::decode_encoded(bytes) {
        return vec![new_rep(w as i64, h as i64, premultiply(px), size(w as f64, h as f64))];
    }
    Vec::new()
}

/// Apple icon file: PNG (and JPEG 2000, unsupported) members keyed by OSType.
fn icns_reps(d: &[u8]) -> Vec<u64> {
    let total = u32::from_be_bytes([d[4], d[5], d[6], d[7]]) as usize;
    let end = total.min(d.len());
    let mut p = 8;
    let mut out = Vec::new();
    while p + 8 <= end {
        let ty = &d[p..p + 4];
        let len = u32::from_be_bytes([d[p + 4], d[p + 5], d[p + 6], d[p + 7]]) as usize;
        if len < 8 || p + len > end {
            break;
        }
        let body = &d[p + 8..p + len];
        // Points for each member (retina members are 2x).
        let pts = match ty {
            b"ic07" => Some(128.0),
            b"ic08" => Some(256.0),
            b"ic09" => Some(512.0),
            b"ic10" => Some(512.0),
            b"ic11" => Some(16.0),
            b"ic12" => Some(32.0),
            b"ic13" => Some(128.0),
            b"ic14" => Some(256.0),
            b"icp4" => Some(16.0),
            b"icp5" => Some(32.0),
            b"icp6" => Some(64.0),
            _ => None,
        };
        if let Some(pt) = pts {
            if let Some((w, h, px, _)) = cgimage::decode_encoded(body) {
                out.push(new_rep(w as i64, h as i64, premultiply(px), size(pt, pt * h as f64 / w.max(1) as f64)));
            }
        }
        p += len;
    }
    out
}

// ---------------------------------------------------------------------------
// NSImage

pub struct ImgState {
    size: NSSize,
    reps: Vec<u64>,
    name: Option<String>,
    template: bool,
    focus_rep: u64,
    focus_ctx: usize,
    cap_insets: [f64; 4],
    resizing: i64,
    alignment: NSRect,
    a11y: u64,
}

impl Default for ImgState {
    fn default() -> Self {
        Self { size: size(0.0, 0.0), reps: Vec::new(), name: None, template: false, focus_rep: 0, focus_ctx: 0, cap_insets: [0.0; 4], resizing: 0, alignment: zero_rect(), a11y: 0 }
    }
}
fn is(obj: u64) -> Option<&'static mut ImgState> {
    st_of::<ImgState>(obj, "NSImage")
}

fn image_with_reps(this: u64, reps: Vec<u64>) -> u64 {
    if reps.is_empty() {
        release_obj(this);
        return 0;
    }
    let sz = rs(reps[0]).map(|r| r.size).unwrap_or(size(0.0, 0.0));
    if let Some(s) = is(this) {
        // Largest point size wins for the image size.
        let best = reps.iter().filter_map(|r| rs(*r).map(|x| x.size)).fold(sz, |a, b| if b.width > a.width { b } else { a });
        s.size = best;
        s.reps = reps;
    }
    this
}

/// The application icon (Info.plist CFBundleIconFile, .icns in Resources).
pub fn app_icon() -> u64 {
    static ICON: OnceLock<u64> = OnceLock::new();
    *ICON.get_or_init(|| {
        let b = bridge::bundle_main();
        let name = bridge::str_text(bridge::bundle_info_value(b, bridge::str_new("CFBundleIconFile", false))).unwrap_or_default();
        let name = if name.is_empty() { "AppIcon".to_string() } else { name };
        let dir = text(unsafe { objc::msg_send(objc::msg_send(class("NSBundle"), "mainBundle", &[]), "resourcePath", &[]) });
        for cand in [format!("{dir}/{name}"), format!("{dir}/{name}.icns")] {
            if let Ok(d) = std::fs::read(&cand) {
                let img = unsafe { objc::msg_send(class("NSImage"), "alloc", &[]) };
                let img = image_with_reps(img, reps_from_bytes(&d));
                if img != 0 {
                    return img;
                }
            }
        }
        0
    })
}

static NAMED: Mutex<Vec<(String, u64)>> = Mutex::new(Vec::new());

fn bundle_image_file(name: &str) -> Option<Vec<u8>> {
    let dir = text(unsafe { objc::msg_send(objc::msg_send(class("NSBundle"), "mainBundle", &[]), "resourcePath", &[]) });
    if dir.is_empty() {
        return None;
    }
    let base = name.trim_end_matches(".png").trim_end_matches(".icns").trim_end_matches(".tiff");
    let mut cands = vec![format!("{dir}/{name}")];
    for ext in ["png", "icns", "jpg", "jpeg", "bmp"] {
        cands.push(format!("{dir}/{base}@2x.{ext}"));
        cands.push(format!("{dir}/{base}.{ext}"));
    }
    for c in cands {
        if let Ok(d) = std::fs::read(&c) {
            return Some(d);
        }
    }
    // Check Apple CoreUI Assets.car catalogs in Contents/Resources and Contents/Frameworks/*.
    if let Some(contents) = std::path::Path::new(&dir).parent().and_then(|p| p.to_str()) {
        if let Some(d) = super::car::load_car_asset(contents, name) {
            return Some(d);
        }
        if base != name {
            if let Some(d) = super::car::load_car_asset(contents, base) {
                return Some(d);
            }
        }
    }
    None
}

unsafe extern "C" fn c_system_symbol(_: u64, _: u64, name: u64, desc: u64) -> u64 {
    make_system_symbol(name, desc)
}

unsafe extern "C" fn c_system_symbol_var(_: u64, _: u64, name: u64, _val: f64, desc: u64) -> u64 {
    make_system_symbol(name, desc)
}

unsafe fn make_system_symbol(name: u64, desc: u64) -> u64 {
    let n = text(name);
    if n.is_empty() {
        return 0;
    }
    let w = 18usize;
    let h = 18usize;
    let mut rgba = vec![0u8; w * h * 4];
    // Render a crisp monochrome template glyph matching common SF Symbol semantics.
    let set_px = |buf: &mut [u8], x: i32, y: i32, a: u8| {
        if x >= 0 && y >= 0 && (x as usize) < w && (y as usize) < h {
            let o = (y as usize * w + x as usize) * 4;
            buf[o] = 255;
            buf[o + 1] = 255;
            buf[o + 2] = 255;
            buf[o + 3] = a;
        }
    };
    if n.contains("xmark") || n.contains("multiply") {
        for i in 4..14 {
            set_px(&mut rgba, i, i, 230);
            set_px(&mut rgba, i, 17 - i, 230);
        }
    } else if n.contains("checkmark") {
        for i in 0..4 { set_px(&mut rgba, 4 + i, 9 + i, 230); }
        for i in 0..7 { set_px(&mut rgba, 8 + i, 12 - i, 230); }
    } else if n.contains("plus") {
        for i in 4..14 { set_px(&mut rgba, 9, i, 230); set_px(&mut rgba, i, 9, 230); }
    } else if n.contains("minus") {
        for i in 4..14 { set_px(&mut rgba, i, 9, 230); }
    } else if n.contains("chevron.left") || n.contains("arrow.left") {
        for i in 0..5 { set_px(&mut rgba, 11 - i, 4 + i, 230); set_px(&mut rgba, 6 + i, 9 + i, 230); }
    } else if n.contains("chevron.right") || n.contains("arrow.right") {
        for i in 0..5 { set_px(&mut rgba, 6 + i, 4 + i, 230); set_px(&mut rgba, 11 - i, 9 + i, 230); }
    } else {
        // Rounded ring icon for generic SF Symbols.
        for y in 0..h as i32 {
            for x in 0..w as i32 {
                let dx = x as f32 - 8.5;
                let dy = y as f32 - 8.5;
                let d = (dx * dx + dy * dy).sqrt();
                if (4.5..=6.5).contains(&d) {
                    set_px(&mut rgba, x, y, 220);
                }
            }
        }
    }
    let rep = new_rep(w as i64, h as i64, premultiply(rgba), size(w as f64, h as f64));
    let img = objc::msg_send(class("NSImage"), "alloc", &[]);
    let img = image_with_reps(img, vec![rep]);
    if img != 0 {
        if let Some(s) = is(img) {
            s.template = true;
            s.name = Some(n);
            if desc != 0 {
                retain_obj(desc);
                s.a11y = desc;
            }
        }
        objc::push_autorelease(img);
    }
    img
}

unsafe extern "C" fn i_with_symbol_cfg(this: u64, _: u64, _cfg: u64) -> u64 {
    this
}

unsafe extern "C" fn c_named(_: u64, _: u64, name: u64) -> u64 {
    let n = text(name);
    if n.is_empty() {
        return 0;
    }
    if let Some((_, o)) = NAMED.lock().unwrap_or_else(|e| e.into_inner()).iter().find(|(k, _)| *k == n) {
        return *o;
    }
    if n == "NSApplicationIcon" {
        return app_icon();
    }
    let reps = if let Some(d) = bundle_image_file(&n) {
        reps_from_bytes(&d)
    } else {
        let dir = text(unsafe { objc::msg_send(objc::msg_send(class("NSBundle"), "mainBundle", &[]), "resourcePath", &[]) });
        let dark = super::appearance::is_dark();
        let base = n.trim_end_matches(".png").trim_end_matches(".icns").trim_end_matches(".tiff");
        let car_res = std::path::Path::new(&dir).parent().and_then(|p| p.to_str()).and_then(|contents| {
            super::car::load_car_rgba(contents, &n, dark)
                .or_else(|| if base != n { super::car::load_car_rgba(contents, base, dark) } else { None })
        });
        if let Some((w, h, pw, ph, rgba)) = car_res {
            vec![new_rep(w as i64, h as i64, rgba, size(pw, ph))]
        } else {
            return 0;
        }
    };
    let img = unsafe { objc::msg_send(class("NSImage"), "alloc", &[]) };
    let img = image_with_reps(img, reps);
    if img != 0 {
        if let Some(s) = is(img) {
            s.name = Some(n.clone());
        }
        NAMED.lock().unwrap_or_else(|e| e.into_inner()).push((n, img));
    }
    img
}
unsafe extern "C" fn i_init(this: u64, _: u64) -> u64 {
    let _ = is(this);
    this
}
unsafe extern "C" fn i_init_size(this: u64, _: u64, s: NSSize) -> u64 {
    if let Some(st) = is(this) {
        st.size = s;
    }
    this
}
unsafe extern "C" fn i_init_file(this: u64, _: u64, path: u64) -> u64 {
    match std::fs::read(text(path)) {
        Ok(d) => image_with_reps(this, reps_from_bytes(&d)),
        Err(_) => {
            release_obj(this);
            0
        }
    }
}
unsafe extern "C" fn i_init_url(this: u64, _: u64, url: u64) -> u64 {
    let p = bridge::url_fs_path(url as _).unwrap_or_default();
    match std::fs::read(p) {
        Ok(d) => image_with_reps(this, reps_from_bytes(&d)),
        Err(_) => {
            release_obj(this);
            0
        }
    }
}
unsafe extern "C" fn i_init_data(this: u64, _: u64, data: u64) -> u64 {
    let d = bridge::data_bytes(data as _).unwrap_or_default();
    image_with_reps(this, reps_from_bytes(&d))
}
unsafe extern "C" fn i_init_cg(this: u64, _: u64, img: u64, s: NSSize) -> u64 {
    let Some(rep) = rep_from_cgimage(img as cf::CFTypeRef) else {
        release_obj(this);
        return 0;
    };
    let this = image_with_reps(this, vec![rep]);
    if s.width > 0.0 && s.height > 0.0 {
        if let Some(st) = is(this) {
            st.size = s;
        }
        if let Some(r) = rs(rep) {
            r.size = s;
        }
    }
    this
}
unsafe extern "C" fn c_with_size_handler(_: u64, _: u64, s: NSSize, flipped: u8, block: u64) -> u64 {
    let img = unsafe { objc::msg_send(class("NSImage"), "alloc", &[]) };
    let rep = unsafe { objc::msg_send(class("NSCustomImageRep"), "alloc", &[]) };
    if let Some(r) = rs(rep) {
        r.size = s;
        r.draw_block = super::support_block_copy(block);
        r.draw_flipped = flipped != 0;
    }
    if let Some(st) = is(img) {
        st.size = s;
        st.reps = vec![rep];
    }
    objc::push_autorelease(img)
}
unsafe extern "C" fn i_size(this: u64, _: u64) -> NSSize { is(this).map(|s| s.size).unwrap_or(size(0.0, 0.0)) }
unsafe extern "C" fn i_set_size(this: u64, _: u64, s: NSSize) {
    if let Some(st) = is(this) {
        st.size = s;
    }
}
unsafe extern "C" fn i_name(this: u64, _: u64) -> u64 {
    match is(this).and_then(|s| s.name.clone()) {
        Some(n) => ns(&n),
        None => 0,
    }
}
unsafe extern "C" fn i_set_name(this: u64, _: u64, n: u64) -> u64 {
    let name = text(n);
    let mut g = NAMED.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(old) = is(this).and_then(|s| s.name.clone()) {
        g.retain(|(k, _)| *k != old);
    }
    if name.is_empty() {
        if let Some(s) = is(this) {
            s.name = None;
        }
        return 1;
    }
    if g.iter().any(|(k, _)| *k == name) {
        return 0;
    }
    retain_obj(this);
    g.push((name.clone(), this));
    if let Some(s) = is(this) {
        s.name = Some(name);
    }
    1
}
unsafe extern "C" fn i_reps(this: u64, _: u64) -> u64 { array_of(&is(this).map(|s| s.reps.clone()).unwrap_or_default()) }
unsafe extern "C" fn i_add_rep(this: u64, _: u64, rep: u64) {
    if rep == 0 {
        return;
    }
    retain_obj(rep);
    if let Some(s) = is(this) {
        if s.size.width == 0.0 && s.size.height == 0.0 {
            s.size = rs(rep).map(|r| r.size).unwrap_or(s.size);
        }
        s.reps.push(rep);
    }
}
unsafe extern "C" fn i_remove_rep(this: u64, _: u64, rep: u64) {
    let had = is(this).map(|s| {
        let n = s.reps.len();
        s.reps.retain(|r| *r != rep);
        n != s.reps.len()
    });
    if had == Some(true) {
        release_obj(rep);
    }
}
fn best_rep(this: u64, scale: f64) -> u64 {
    let Some(s) = is(this) else { return 0 };
    let want = s.size.width * scale;
    let mut best = 0;
    let mut best_w = 0i64;
    for r in &s.reps {
        let w = rs(*r).map(|x| x.pw).unwrap_or(0);
        let custom = rs(*r).map(|x| x.draw_block != 0 || x.draw_delegate != 0).unwrap_or(false);
        if custom {
            return *r;
        }
        if best == 0 || (best_w as f64) < want && w > best_w || (w as f64) >= want && w < best_w {
            best = *r;
            best_w = w;
        }
    }
    best
}
unsafe extern "C" fn i_best_rep(this: u64, _: u64, _r: NSRect, _ctx: u64, _hints: u64) -> u64 { best_rep(this, 2.0) }
fn ctx_scale(ctx: cf::CFTypeRef) -> f64 {
    if ctx.is_null() {
        return 1.0;
    }
    let t = unsafe { cg::CGContextGetCTM(ctx) };
    (t.a * t.a + t.b * t.b).sqrt().max(1.0)
}
/// Render a custom (block/delegate) rep into a bitmap at `scale`.
fn rasterize_custom(rep: u64, scale: f64) -> u64 {
    let Some(r) = rs(rep) else { return 0 };
    let sz = r.size;
    let (block, del, sel, flipped) = (r.draw_block, r.draw_delegate, r.draw_sel, r.draw_flipped);
    let pw = (sz.width * scale).ceil().max(1.0) as i64;
    let ph = (sz.height * scale).ceil().max(1.0) as i64;
    let bmp = new_rep(pw, ph, vec![0u8; (pw * ph * 4) as usize], sz);
    let ctx = bitmap_rep_context(bmp);
    if ctx.is_null() {
        return bmp;
    }
    unsafe {
        cg::CGContextScaleCTM(ctx, scale, scale);
        if flipped {
            cg::CGContextTranslateCTM(ctx, 0.0, sz.height);
            cg::CGContextScaleCTM(ctx, 1.0, -1.0);
        }
    }
    graphics::push(ctx, flipped);
    if block != 0 {
        let invoke = unsafe { *((block + 16) as *const u64) };
        if invoke != 0 {
            let invoke = crate::rosetta::bridge::ensure_host_callable(invoke);
            let f: extern "C" fn(u64, NSRect) -> u8 = unsafe { std::mem::transmute(invoke) };
            f(block, rect(0.0, 0.0, sz.width, sz.height));
        }
    } else if del != 0 && sel != 0 {
        unsafe { objc::msg_send_sel(del, sel, &[rep]) };
    }
    graphics::pop();
    if let Some(b) = rs(bmp) {
        if b.ctx != 0 {
            cf::release(b.ctx as cf::CFTypeRef);
            b.ctx = 0;
        }
    }
    bmp
}
fn image_cg(this: u64, scale: f64) -> cf::CFTypeRef {
    let rep = best_rep(this, scale);
    if rep == 0 {
        return std::ptr::null();
    }
    let custom = rs(rep).map(|x| x.draw_block != 0 || x.draw_delegate != 0).unwrap_or(false);
    if custom {
        let bmp = rasterize_custom(rep, scale);
        objc::push_autorelease(bmp);
        return rep_cgimage(bmp);
    }
    rep_cgimage(rep)
}
unsafe extern "C" fn i_cgimage(this: u64, _: u64, _r: *mut NSRect, gctx: u64, _hints: u64) -> u64 {
    let ctx = if gctx != 0 { graphics::cg_of(gctx) } else { graphics::current_cg() };
    image_cg(this, ctx_scale(ctx)) as u64
}
fn draw(this: u64, dst: NSRect, src: NSRect, op: i64, fraction: f64, respect_flipped: bool) {
    let ctx = graphics::current_cg();
    if ctx.is_null() {
        return;
    }
    let img = image_cg(this, ctx_scale(ctx));
    if img.is_null() {
        return;
    }
    let isz = is(this).map(|s| s.size).unwrap_or(size(1.0, 1.0));
    let pw = unsafe { cgimage::CGImageGetWidth(img) } as f64;
    let ph = unsafe { cgimage::CGImageGetHeight(img) } as f64;
    let src = if src.size.width <= 0.0 || src.size.height <= 0.0 { rect(0.0, 0.0, isz.width, isz.height) } else { src };
    // Crop in pixel space (image rows top-down; AppKit source rect origin is bottom left).
    let sx = pw / isz.width.max(1e-9);
    let sy = ph / isz.height.max(1e-9);
    let crop = rect(src.origin.x * sx, (isz.height - src.origin.y - src.size.height) * sy, src.size.width * sx, src.size.height * sy);
    let full = crop.origin.x <= 0.0 && crop.origin.y <= 0.0 && crop.size.width >= pw && crop.size.height >= ph;
    let piece = if full { img } else { unsafe { cgimage::CGImageCreateWithImageInRect(img, crop) } };
    let flipped = respect_flipped && graphics::current_flipped();
    unsafe {
        cg::CGContextSaveGState(ctx);
        cg::CGContextSetAlpha(ctx, fraction.clamp(0.0, 1.0));
        if op == 1 {
            cg::CGContextSetBlendMode(ctx, 17);
        }
        if flipped {
            cg::CGContextTranslateCTM(ctx, 0.0, dst.origin.y * 2.0 + dst.size.height);
            cg::CGContextScaleCTM(ctx, 1.0, -1.0);
        }
        cg::CGContextDrawImage(ctx, dst, piece);
        cg::CGContextRestoreGState(ctx);
    }
    if !full && !piece.is_null() {
        cf::release(piece);
    }
}
unsafe extern "C" fn i_draw_rect(this: u64, _: u64, r: NSRect) { draw(this, r, zero_rect(), 2, 1.0, true) }
unsafe extern "C" fn i_draw_op(this: u64, _: u64, r: NSRect, from: NSRect, op: i64, f: f64) { draw(this, r, from, op, f, false) }
unsafe extern "C" fn i_draw_op_flip(this: u64, _: u64, r: NSRect, from: NSRect, op: i64, f: f64, flip: u8, _hints: u64) { draw(this, r, from, op, f, flip != 0) }
unsafe extern "C" fn i_draw_at(this: u64, _: u64, p: NSPoint, from: NSRect, op: i64, f: f64) {
    let s = if from.size.width > 0.0 { from.size } else { is(this).map(|x| x.size).unwrap_or(size(0.0, 0.0)) };
    draw(this, rect(p.x, p.y, s.width, s.height), from, op, f, false)
}
unsafe extern "C" fn i_valid(this: u64, _: u64) -> u64 { yes(is(this).map(|s| !s.reps.is_empty() || s.focus_rep != 0).unwrap_or(false)) }
unsafe extern "C" fn i_template(this: u64, _: u64) -> u64 { yes(is(this).map(|s| s.template).unwrap_or(false)) }
unsafe extern "C" fn i_set_template(this: u64, _: u64, f: u64) {
    if let Some(s) = is(this) {
        s.template = f & 0xff != 0;
    }
}
unsafe extern "C" fn i_lock_focus(this: u64, _: u64) {
    let sz = is(this).map(|s| s.size).unwrap_or(size(1.0, 1.0));
    let scale = super::screen::scale_of(0);
    // Draw on top of the existing bitmap if there is one, as AppKit does.
    let existing = is(this).and_then(|s| s.reps.iter().copied().find(|r| rs(*r).map(|x| x.pw > 0).unwrap_or(false)));
    let rep = match existing {
        Some(r) => r,
        None => {
            let r = new_rep((sz.width * scale).ceil().max(1.0) as i64, (sz.height * scale).ceil().max(1.0) as i64, vec![0u8; ((sz.width * scale).ceil().max(1.0) * (sz.height * scale).ceil().max(1.0) * 4.0) as usize], sz);
            if let Some(s) = is(this) {
                s.reps.push(r);
            }
            r
        }
    };
    let ctx = bitmap_rep_context(rep);
    if ctx.is_null() {
        graphics::push(std::ptr::null(), false);
        return;
    }
    let (pw, _) = rs(rep).map(|r| (r.pw, r.ph)).unwrap_or((1, 1));
    let k = pw as f64 / sz.width.max(1e-9);
    unsafe {
        cg::CGContextSaveGState(ctx);
        cg::CGContextScaleCTM(ctx, k, k);
    }
    if let Some(s) = is(this) {
        s.focus_rep = rep;
        s.focus_ctx = ctx as usize;
    }
    graphics::push(ctx, false);
}
unsafe extern "C" fn i_unlock_focus(this: u64, _: u64) {
    graphics::pop();
    let (rep, ctx) = is(this).map(|s| (s.focus_rep, s.focus_ctx)).unwrap_or((0, 0));
    if ctx != 0 {
        unsafe { cg::CGContextRestoreGState(ctx as cf::CFTypeRef) };
    }
    if rep != 0 {
        if let Some(r) = rs(rep) {
            if r.ctx != 0 {
                cf::release(r.ctx as cf::CFTypeRef);
                r.ctx = 0;
            }
        }
        invalidate_cg(rep);
    }
    if let Some(s) = is(this) {
        s.focus_rep = 0;
        s.focus_ctx = 0;
    }
}
unsafe extern "C" fn i_tiff(this: u64, _: u64) -> u64 {
    let rep = best_rep(this, 2.0);
    if rep == 0 {
        return 0;
    }
    unsafe { r_tiff(rep, 0) }
}
unsafe extern "C" fn i_copy(this: u64, _: u64, _: u64) -> u64 {
    let n = unsafe { objc::msg_send(class("NSImage"), "alloc", &[]) };
    let (sz, reps, tmpl) = is(this).map(|s| (s.size, s.reps.clone(), s.template)).unwrap_or((size(0.0, 0.0), Vec::new(), false));
    for r in &reps {
        retain_obj(*r);
    }
    if let Some(s) = is(n) {
        s.size = sz;
        s.reps = reps;
        s.template = tmpl;
    }
    n
}
unsafe extern "C" fn i_set_cap_insets(this: u64, _: u64, ins: super::view::Insets) {
    if let Some(s) = is(this) {
        s.cap_insets = [ins.top, ins.left, ins.bottom, ins.right];
    }
}
unsafe extern "C" fn i_cap_insets(this: u64, _: u64) -> super::view::Insets {
    let c = is(this).map(|s| s.cap_insets).unwrap_or([0.0; 4]);
    super::view::Insets { top: c[0], left: c[1], bottom: c[2], right: c[3] }
}
unsafe extern "C" fn i_set_resizing(this: u64, _: u64, m: i64) {
    if let Some(s) = is(this) {
        s.resizing = m;
    }
}
unsafe extern "C" fn i_resizing(this: u64, _: u64) -> i64 { is(this).map(|s| s.resizing).unwrap_or(0) }
unsafe extern "C" fn i_alignment(this: u64, _: u64) -> NSRect {
    let s = is(this);
    match s {
        Some(s) if s.alignment.size.width > 0.0 => s.alignment,
        Some(s) => rect(0.0, 0.0, s.size.width, s.size.height),
        None => zero_rect(),
    }
}
unsafe extern "C" fn i_set_alignment(this: u64, _: u64, r: NSRect) {
    if let Some(s) = is(this) {
        s.alignment = r;
    }
}
unsafe extern "C" fn i_a11y(this: u64, _: u64) -> u64 { is(this).map(|s| s.a11y).unwrap_or(0) }
unsafe extern "C" fn i_set_a11y(this: u64, _: u64, d: u64) {
    let d = if d != 0 { unsafe { objc::msg_send(d, "copy", &[]) } } else { 0 };
    if let Some(s) = is(this) {
        s.a11y = d;
    }
}
unsafe extern "C" fn i_layer_contents(this: u64, _: u64, scale: f64) -> u64 { image_cg(this, scale) as u64 }
unsafe extern "C" fn i_recommended_scale(_: u64, _: u64, s: f64) -> f64 { s.max(1.0).ceil() }
unsafe extern "C" fn i_dealloc(this: u64, sel: u64) {
    if let Some(s) = st_get::<ImgState>(this) {
        for r in std::mem::take(&mut s.reps) {
            release_obj(r);
        }
    }
    unsafe { slot_dealloc(this, sel) };
}

// --- NSBitmapImageRep -----------------------------------------------------------

unsafe extern "C" fn r_draw_at(this: u64, _: u64, pt: NSPoint) -> u64 {
    let sz = r_size(this, 0);
    r_draw_in(this, 0, rect(pt.x, pt.y, sz.width, sz.height))
}
unsafe extern "C" fn r_draw_in_full(this: u64, _: u64, dst: NSRect, _src: NSRect, _op: u64, _frac: f64, _flip: u8, _hints: u64) -> u64 {
    r_draw_in(this, 0, dst)
}
unsafe extern "C" fn r_colorspace(_this: u64, _: u64) -> u64 {
    objc::msg_send(class("NSColorSpace"), "sRGBColorSpace", &[])
}
unsafe extern "C" fn r_convert_cs(this: u64, _: u64, _cs: u64, _intent: i64) -> u64 { this }
unsafe extern "C" fn r_retag_cs(this: u64, _: u64, _cs: u64) -> u64 { this }
unsafe extern "C" fn r_with_data(_: u64, _: u64, data: u64) -> u64 {
    let d = bridge::data_bytes(data as _).unwrap_or_default();
    let reps = reps_from_bytes(&d);
    match reps.first() {
        Some(r) => {
            for o in &reps[1..] {
                release_obj(*o);
            }
            objc::push_autorelease(*r)
        }
        None => 0,
    }
}
unsafe extern "C" fn r_init_data(this: u64, _: u64, data: u64) -> u64 {
    release_obj(this);
    let r = unsafe { r_with_data(0, 0, data) };
    retain_obj(r);
    r
}
unsafe extern "C" fn r_init_cg(this: u64, _: u64, img: u64) -> u64 {
    release_obj(this);
    rep_from_cgimage(img as cf::CFTypeRef).unwrap_or(0)
}
/// initWithBitmapDataPlanes:pixelsWide:pixelsHigh:bitsPerSample:samplesPerPixel:hasAlpha:isPlanar:colorSpaceName:(bitmapFormat:)bytesPerRow:bitsPerPixel:
unsafe extern "C" fn r_init_planes(this: u64, _: u64, planes: *const *const u8, w: i64, h: i64, bps: i64, spp: i64, alpha: u8, planar: u8, _space: u64, bpr: i64, bpp: i64) -> u64 {
    unsafe { r_init_planes_fmt(this, 0, planes, w, h, bps, spp, alpha, planar, _space, 0, bpr, bpp) }
}
unsafe extern "C" fn r_init_planes_fmt(this: u64, _: u64, planes: *const *const u8, w: i64, h: i64, bps: i64, spp: i64, alpha: u8, planar: u8, _space: u64, fmt: u64, bpr: i64, bpp: i64) -> u64 {
    if w <= 0 || h <= 0 || bps != 8 || planar != 0 {
        release_obj(this);
        return 0;
    }
    let bpp = if bpp == 0 { bps * spp } else { bpp };
    let bpr = if bpr == 0 { w * bpp / 8 } else { bpr };
    let mut out = vec![0u8; (w * h * 4) as usize];
    let src = if planes.is_null() { std::ptr::null() } else { unsafe { *planes } };
    if !src.is_null() {
        let alpha_first = fmt & 1 != 0;
        let non_premul = fmt & 2 != 0;
        for y in 0..h {
            for x in 0..w {
                let p = unsafe { src.add((y * bpr + x * bpp / 8) as usize) };
                let px = |i: i64| unsafe { *p.add(i as usize) };
                let (r, g, b, a) = match (spp, alpha != 0, alpha_first) {
                    (4, true, false) => (px(0), px(1), px(2), px(3)),
                    (4, true, true) => (px(1), px(2), px(3), px(0)),
                    (3, false, _) | (4, false, _) => (px(0), px(1), px(2), 255),
                    (2, true, _) => (px(0), px(0), px(0), px(1)),
                    (1, _, _) => (px(0), px(0), px(0), 255),
                    _ => (0, 0, 0, 255),
                };
                let o = ((y * w + x) * 4) as usize;
                let (r, g, b) = if non_premul && a != 255 {
                    let a32 = a as u32;
                    (((r as u32 * a32 + 127) / 255) as u8, ((g as u32 * a32 + 127) / 255) as u8, ((b as u32 * a32 + 127) / 255) as u8)
                } else {
                    (r, g, b)
                };
                out[o..o + 4].copy_from_slice(&[r, g, b, a]);
            }
        }
    }
    if let Some(r) = rs(this) {
        r.pw = w;
        r.ph = h;
        r.data = out;
        r.size = size(w as f64, h as f64);
        r.has_alpha = alpha != 0;
    }
    this
}
unsafe extern "C" fn r_pw(this: u64, _: u64) -> i64 { rs(this).map(|r| r.pw).unwrap_or(0) }
unsafe extern "C" fn r_ph(this: u64, _: u64) -> i64 { rs(this).map(|r| r.ph).unwrap_or(0) }
unsafe extern "C" fn r_size(this: u64, _: u64) -> NSSize { rs(this).map(|r| r.size).unwrap_or(size(0.0, 0.0)) }
unsafe extern "C" fn r_set_size(this: u64, _: u64, s: NSSize) {
    if let Some(r) = rs(this) {
        r.size = s;
    }
}
unsafe extern "C" fn r_data(this: u64, _: u64) -> u64 {
    invalidate_cg(this);
    rs(this).map(|r| r.data.as_mut_ptr() as u64).unwrap_or(0)
}
unsafe extern "C" fn r_planes(this: u64, s: u64, out: *mut u64) {
    if !out.is_null() {
        unsafe { *out = r_data(this, s) };
    }
}
unsafe extern "C" fn r_bpr(this: u64, _: u64) -> i64 { rs(this).map(|r| r.pw * 4).unwrap_or(0) }
unsafe extern "C" fn r_bpp(_: u64, _: u64) -> i64 { 32 }
unsafe extern "C" fn r_bps(_: u64, _: u64) -> i64 { 8 }
unsafe extern "C" fn r_spp(_: u64, _: u64) -> i64 { 4 }
unsafe extern "C" fn r_has_alpha(this: u64, _: u64) -> u64 { yes(rs(this).map(|r| r.has_alpha).unwrap_or(true)) }
unsafe extern "C" fn r_format(_: u64, _: u64) -> u64 { 0 }
unsafe extern "C" fn r_cg(this: u64, _: u64) -> u64 { rep_cgimage(this) as u64 }
unsafe extern "C" fn r_draw(this: u64, _: u64) -> u64 {
    let sz = rs(this).map(|r| r.size).unwrap_or(size(0.0, 0.0));
    unsafe { r_draw_in(this, 0, rect(0.0, 0.0, sz.width, sz.height)) }
}
unsafe extern "C" fn r_draw_in(this: u64, _: u64, r: NSRect) -> u64 {
    let ctx = graphics::current_cg();
    let img = rep_cgimage(this);
    if ctx.is_null() || img.is_null() {
        return 0;
    }
    unsafe { cg::CGContextDrawImage(ctx, r, img) };
    1
}
unsafe extern "C" fn r_color_at(this: u64, _: u64, x: i64, y: i64) -> u64 {
    let Some(r) = rs(this) else { return 0 };
    if x < 0 || y < 0 || x >= r.pw || y >= r.ph {
        return 0;
    }
    let i = ((y * r.pw + x) * 4) as usize;
    let a = r.data[i + 3] as f64 / 255.0;
    let un = |v: u8| if a > 0.0 { (v as f64 / 255.0 / a).min(1.0) } else { 0.0 };
    let c = super::graphics::make_color(un(r.data[i]), un(r.data[i + 1]), un(r.data[i + 2]), a);
    objc::push_autorelease(c)
}
unsafe extern "C" fn r_set_color(this: u64, _: u64, c: u64, x: i64, y: i64) {
    let [cr, cg_, cb, ca] = super::graphics::rgba_of(c);
    invalidate_cg(this);
    if let Some(r) = rs(this) {
        if x < 0 || y < 0 || x >= r.pw || y >= r.ph {
            return;
        }
        let i = ((y * r.pw + x) * 4) as usize;
        r.data[i] = (cr * ca * 255.0).round() as u8;
        r.data[i + 1] = (cg_ * ca * 255.0).round() as u8;
        r.data[i + 2] = (cb * ca * 255.0).round() as u8;
        r.data[i + 3] = (ca * 255.0).round() as u8;
    }
}
unsafe extern "C" fn r_represent(this: u64, _: u64, ty: u64, props: u64) -> u64 {
    let Some(r) = rs(this) else { return 0 };
    let straight = unpremultiply(&r.data);
    let bytes = match ty {
        4 => cgimage::encode_png(r.pw as u32, r.ph as u32, &straight),
        3 => {
            let _ = props;
            cgimage::encode_jpeg(r.pw as u32, r.ph as u32, &straight)
        }
        0 => Some(tiff(r.pw as u32, r.ph as u32, &straight)),
        _ => None,
    };
    match bytes {
        Some(b) => objc::push_autorelease(bridge::data_new(&b, false) as u64),
        None => 0,
    }
}
unsafe extern "C" fn r_tiff(this: u64, _: u64) -> u64 { unsafe { r_represent(this, 0, 0, 0) } }
unsafe extern "C" fn r_copy(this: u64, _: u64, _: u64) -> u64 {
    let Some(r) = rs(this) else { return 0 };
    new_rep(r.pw, r.ph, r.data.clone(), r.size)
}
unsafe extern "C" fn r_dealloc(this: u64, sel: u64) {
    if let Some(r) = st_get::<RepState>(this) {
        if r.ctx != 0 {
            cf::release(r.ctx as cf::CFTypeRef);
        }
        if r.cg != 0 {
            cf::release(r.cg as cf::CFTypeRef);
        }
    }
    unsafe { slot_dealloc(this, sel) };
}
unsafe extern "C" fn cr_init(this: u64, _: u64, sel: u64, del: u64) -> u64 {
    if let Some(r) = rs(this) {
        r.draw_sel = sel;
        r.draw_delegate = del;
    }
    this
}
unsafe extern "C" fn cr_init_block(this: u64, _: u64, s: NSSize, flipped: u8, block: u64) -> u64 {
    if let Some(r) = rs(this) {
        r.size = s;
        r.draw_flipped = flipped != 0;
        r.draw_block = super::support_block_copy(block);
    }
    this
}

/// Uncompressed baseline TIFF (RGBA, straight alpha marked as unassociated).
pub(crate) fn encode_tiff(w: u32, h: u32, rgba: &[u8]) -> Vec<u8> {
    tiff(w, h, rgba)
}

pub(crate) fn image_to_png_bytes(img: u64) -> Option<Vec<u8>> {
    let rep = best_rep(img, 2.0);
    if rep == 0 {
        return None;
    }
    let r = rs(rep)?;
    let straight = unpremultiply(&r.data);
    cgimage::encode_png(r.pw as u32, r.ph as u32, &straight)
}

unsafe extern "C" fn c_image_types(_: u64, _: u64) -> u64 {
    let v: Vec<u64> = [
        "public.png",
        "public.tiff",
        "public.jpeg",
        "com.microsoft.bmp",
        "com.compuserve.gif",
        "org.webmproject.webp",
        "public.heic",
        "com.adobe.pdf",
        "public.svg-image",
    ]
    .iter()
    .map(|t| ns(t))
    .collect();
    array_of(&v)
}

unsafe extern "C" fn c_can_init_with_pb(_: u64, _: u64, pb: u64) -> u64 {
    if pb == 0 {
        return 0;
    }
    let wanted = c_image_types(0, 0);
    let avail = unsafe { objc::msg_send(pb, "availableTypeFromArray:", &[wanted]) };
    yes(avail != 0)
}

unsafe extern "C" fn i_init_with_pb(this: u64, _: u64, pb: u64) -> u64 {
    if pb == 0 {
        release_obj(this);
        return 0;
    }
    for ty in ["public.png", "public.tiff", "public.jpeg", "com.microsoft.bmp"] {
        let d = unsafe { objc::msg_send(pb, "dataForType:", &[ns(ty)]) };
        if d != 0 {
            let bytes = bridge::data_bytes(d as _).unwrap_or_default();
            if !bytes.is_empty() {
                let reps = reps_from_bytes(&bytes);
                if !reps.is_empty() {
                    return image_with_reps(this, reps);
                }
            }
        }
    }
    release_obj(this);
    0
}

unsafe extern "C" fn c_readable_pb_types(_: u64, _: u64, _pb: u64) -> u64 {
    c_image_types(0, 0)
}

unsafe extern "C" fn c_reading_pb_opts(_: u64, _: u64, _ty: u64, _pb: u64) -> u64 {
    1 // NSPasteboardReadingAsData
}

unsafe extern "C" fn i_writable_pb_types(_: u64, _: u64, _pb: u64) -> u64 {
    let v = [ns("public.png"), ns("public.tiff")];
    array_of(&v)
}

unsafe extern "C" fn i_pb_plist_for_type(this: u64, _: u64, ty: u64) -> u64 {
    let u = super::pasteboard::uti(&text(ty));
    if u == "public.png" {
        if let Some(b) = image_to_png_bytes(this) {
            return objc::push_autorelease(bridge::data_new(&b, false) as u64);
        }
    }
    unsafe { i_tiff(this, 0) }
}

unsafe extern "C" fn i_init_pb_plist(this: u64, _: u64, plist: u64, _ty: u64) -> u64 {
    if plist == 0 {
        release_obj(this);
        return 0;
    }
    unsafe { i_init_data(this, 0, plist) }
}

fn tiff(w: u32, h: u32, rgba: &[u8]) -> Vec<u8> {
    let data_off = 8u32;
    let n = rgba.len() as u32;
    let ifd_off = data_off + n + (n & 1);
    let bps_off = ifd_off + 2 + 12 * 11 + 4;
    let mut out = Vec::new();
    out.extend_from_slice(b"II*\0");
    out.extend_from_slice(&ifd_off.to_le_bytes());
    out.extend_from_slice(rgba);
    if n & 1 == 1 {
        out.push(0);
    }
    let entries: [(u16, u16, u32, u32); 11] = [
        (256, 4, 1, w),
        (257, 4, 1, h),
        (258, 3, 4, bps_off),
        (259, 3, 1, 1),
        (262, 3, 1, 2),
        (273, 4, 1, data_off),
        (277, 3, 1, 4),
        (278, 4, 1, h),
        (279, 4, 1, n),
        (284, 3, 1, 1),
        (338, 3, 1, 2),
    ];
    out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
    for (tag, ty, count, val) in entries {
        out.extend_from_slice(&tag.to_le_bytes());
        out.extend_from_slice(&ty.to_le_bytes());
        out.extend_from_slice(&count.to_le_bytes());
        if ty == 3 && count == 1 {
            out.extend_from_slice(&(val as u16).to_le_bytes());
            out.extend_from_slice(&[0, 0]);
        } else {
            out.extend_from_slice(&val.to_le_bytes());
        }
    }
    out.extend_from_slice(&0u32.to_le_bytes());
    for _ in 0..4 {
        out.extend_from_slice(&8u16.to_le_bytes());
    }
    out
}

pub fn register() {
    let _ = root("NSImageRep")
        .inst("init", init_self as *const (), "@@:")
        .inst("pixelsWide", r_pw as *const (), "q@:")
        .inst("pixelsHigh", r_ph as *const (), "q@:")
        .inst("size", r_size as *const (), "{CGSize=dd}@:")
        .inst("setSize:", r_set_size as *const (), "v@:{CGSize=dd}")
        .inst("hasAlpha", r_has_alpha as *const (), "B@:")
        .inst("bitsPerSample", r_bps as *const (), "q@:")
        .inst("draw", r_draw as *const (), "B@:")
        .inst("drawAtPoint:", r_draw_at as *const (), "B@:{CGPoint=dd}")
        .inst("drawInRect:", r_draw_in as *const (), "B@:{CGRect=dddd}")
        .inst("drawInRect:fromRect:operation:fraction:respectFlipped:hints:", r_draw_in_full as *const (), "B@:{CGRect=dddd}{CGRect=dddd}QdB@")
        .inst("CGImageForProposedRect:context:hints:", r_cg as *const (), "^v@:^{CGRect=dddd}@@")
        .inst("dealloc", r_dealloc as *const (), "v@:");
    let _ = sub("NSBitmapImageRep", "NSImageRep")
        .meta("imageRepWithData:", r_with_data as *const (), "@@:@")
        .inst("initWithData:", r_init_data as *const (), "@@:@")
        .inst("initWithCGImage:", r_init_cg as *const (), "@@:^v")
        .inst("initWithBitmapDataPlanes:pixelsWide:pixelsHigh:bitsPerSample:samplesPerPixel:hasAlpha:isPlanar:colorSpaceName:bytesPerRow:bitsPerPixel:", r_init_planes as *const (), "@@:^*qqqqBB@qq")
        .inst("initWithBitmapDataPlanes:pixelsWide:pixelsHigh:bitsPerSample:samplesPerPixel:hasAlpha:isPlanar:colorSpaceName:bitmapFormat:bytesPerRow:bitsPerPixel:", r_init_planes_fmt as *const (), "@@:^*qqqqBB@Qqq")
        .inst("bitmapData", r_data as *const (), "*@:")
        .inst("getBitmapDataPlanes:", r_planes as *const (), "v@:^*")
        .inst("bytesPerRow", r_bpr as *const (), "q@:")
        .inst("bytesPerPlane", r_bpr as *const (), "q@:")
        .inst("bitsPerPixel", r_bpp as *const (), "q@:")
        .inst("samplesPerPixel", r_spp as *const (), "q@:")
        .inst("isPlanar", ret_no as *const (), "B@:")
        .inst("numberOfPlanes", r_one as *const (), "q@:")
        .inst("bitmapFormat", r_format as *const (), "Q@:")
        .inst("CGImage", r_cg as *const (), "^v@:")
        .inst("colorAtX:y:", r_color_at as *const (), "@@:qq")
        .inst("setColor:atX:y:", r_set_color as *const (), "v@:@qq")
        .inst("representationUsingType:properties:", r_represent as *const (), "@@:Q@")
        .inst("TIFFRepresentation", r_tiff as *const (), "@@:")
        .inst("colorSpace", r_colorspace as *const (), "@@:")
        .inst("bitmapImageRepByConvertingToColorSpace:renderingIntent:", r_convert_cs as *const (), "@@:@q")
        .inst("bitmapImageRepByRetaggingWithColorSpace:", r_retag_cs as *const (), "@@:@")
        .inst("copyWithZone:", r_copy as *const (), "@@:^v");
    let _ = sub("NSCustomImageRep", "NSImageRep")
        .inst("initWithDrawSelector:delegate:", cr_init as *const (), "@@::@")
        .inst("initWithSize:flipped:drawingHandler:", cr_init_block as *const (), "@@:{CGSize=dd}B@?");
    let _ = root("NSImage")
        .meta("imageNamed:", c_named as *const (), "@@:@")
        .meta("imageWithSize:flipped:drawingHandler:", c_with_size_handler as *const (), "@@:{CGSize=dd}B@?")
        .meta("imageWithSystemSymbolName:accessibilityDescription:", c_system_symbol as *const (), "@@:@@")
        .meta("imageWithSystemSymbolName:variableValue:accessibilityDescription:", c_system_symbol_var as *const (), "@@:@d@")
        .meta("imageTypes", c_image_types as *const (), "@@:")
        .meta("imageUnfilteredTypes", c_image_types as *const (), "@@:")
        .meta("canInitWithPasteboard:", c_can_init_with_pb as *const (), "B@:@")
        .meta("readableTypesForPasteboard:", c_readable_pb_types as *const (), "@@:@")
        .meta("readingOptionsForType:pasteboard:", c_reading_pb_opts as *const (), "Q@:@@")
        .inst("imageWithSymbolConfiguration:", i_with_symbol_cfg as *const (), "@@:@")
        .inst("init", i_init as *const (), "@@:")
        .inst("initWithSize:", i_init_size as *const (), "@@:{CGSize=dd}")
        .inst("initWithContentsOfFile:", i_init_file as *const (), "@@:@")
        .inst("initByReferencingFile:", i_init_file as *const (), "@@:@")
        .inst("initWithContentsOfURL:", i_init_url as *const (), "@@:@")
        .inst("initByReferencingURL:", i_init_url as *const (), "@@:@")
        .inst("initWithData:", i_init_data as *const (), "@@:@")
        .inst("initWithPasteboard:", i_init_with_pb as *const (), "@@:@")
        .inst("initWithPasteboardPropertyList:ofType:", i_init_pb_plist as *const (), "@@:@@")
        .inst("writableTypesForPasteboard:", i_writable_pb_types as *const (), "@@:@")
        .inst("pasteboardPropertyListForType:", i_pb_plist_for_type as *const (), "@@:@")
        .inst("initWithCGImage:size:", i_init_cg as *const (), "@@:^v{CGSize=dd}")
        .inst("size", i_size as *const (), "{CGSize=dd}@:")
        .inst("setSize:", i_set_size as *const (), "v@:{CGSize=dd}")
        .inst("name", i_name as *const (), "@@:")
        .inst("setName:", i_set_name as *const (), "B@:@")
        .inst("representations", i_reps as *const (), "@@:")
        .inst("addRepresentation:", i_add_rep as *const (), "v@:@")
        .inst("removeRepresentation:", i_remove_rep as *const (), "v@:@")
        .inst("bestRepresentationForRect:context:hints:", i_best_rep as *const (), "@@:{CGRect=dddd}@@")
        .inst("CGImageForProposedRect:context:hints:", i_cgimage as *const (), "^v@:^{CGRect=dddd}@@")
        .inst("drawInRect:", i_draw_rect as *const (), "v@:{CGRect=dddd}")
        .inst("drawInRect:fromRect:operation:fraction:", i_draw_op as *const (), "v@:{CGRect=dddd}{CGRect=dddd}Qd")
        .inst("drawInRect:fromRect:operation:fraction:respectFlipped:hints:", i_draw_op_flip as *const (), "v@:{CGRect=dddd}{CGRect=dddd}QdB@")
        .inst("drawAtPoint:fromRect:operation:fraction:", i_draw_at as *const (), "v@:{CGPoint=dd}{CGRect=dddd}Qd")
        .inst("isValid", i_valid as *const (), "B@:")
        .inst("isTemplate", i_template as *const (), "B@:")
        .inst("setTemplate:", i_set_template as *const (), "v@:B")
        .inst("lockFocus", i_lock_focus as *const (), "v@:")
        .inst("unlockFocus", i_unlock_focus as *const (), "v@:")
        .inst("TIFFRepresentation", i_tiff as *const (), "@@:")
        .inst("copyWithZone:", i_copy as *const (), "@@:^v")
        .inst("setCapInsets:", i_set_cap_insets as *const (), "v@:{NSEdgeInsets=dddd}")
        .inst("capInsets", i_cap_insets as *const (), "{NSEdgeInsets=dddd}@:")
        .inst("setResizingMode:", i_set_resizing as *const (), "v@:q")
        .inst("resizingMode", i_resizing as *const (), "q@:")
        .inst("alignmentRect", i_alignment as *const (), "{CGRect=dddd}@:")
        .inst("setAlignmentRect:", i_set_alignment as *const (), "v@:{CGRect=dddd}")
        .inst("accessibilityDescription", i_a11y as *const (), "@@:")
        .inst("setAccessibilityDescription:", i_set_a11y as *const (), "v@:@")
        .inst("layerContentsForContentsScale:", i_layer_contents as *const (), "@@:d")
        .inst("recommendedLayerContentsScale:", i_recommended_scale as *const (), "d@:d")
        .inst("dealloc", i_dealloc as *const (), "v@:");
}
unsafe extern "C" fn r_one(_: u64, _: u64) -> i64 { 1 }
