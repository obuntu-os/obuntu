//! QuartzCore Objective-C class hierarchy (`CALayer`, `CAMetalLayer`, `CAShapeLayer`,
//! `CAGradientLayer`, `CATextLayer`, `CATransformLayer`, `CAAnimation`, `CAPropertyAnimation`,
//! `CABasicAnimation`, `CASpringAnimation`, `CAKeyframeAnimation`, `CAAnimationGroup`,
//! `CATransaction`, `CAMediaTimingFunction`) registered with `obuntu-abi-objc`.

use crate::ca_animation::{
    AnimValue, CAAnimation, CAAnimationGroup, CABasicAnimation, CAKeyframeAnimation,
    CAMediaTimingFunction, CASpringAnimation, CATransaction,
};
use crate::ca_transform::CATransform3D;
use crate::context::CGContext;
use crate::types::{CGAffineTransform, CGColor, CGPoint, CGRect, CGSize};
use obuntu_abi_objc::runtime::{
    class_addMethod, class_add_class_method, class_createInstance,
    objc_allocateClassPair, objc_getClass, objc_msgSend, objc_registerClassPair, objc_release,
    objc_retain, object_getClass, ObjcClass,
};
use obuntu_abi_objc::selector::intern_sel;
use std::collections::HashMap;
use std::ffi::{c_char, c_void, CStr, CString};
use std::sync::{Mutex, OnceLock};

// --- Layer State Store ---

#[derive(Debug, Clone)]
pub struct ObjCLayerState {
    pub frame: CGRect,
    pub bounds: CGRect,
    pub position: CGPoint,
    pub anchor_point: CGPoint,
    pub z_position: f64,
    pub transform: CATransform3D,
    pub sublayer_transform: CATransform3D,
    pub opacity: f32,
    pub hidden: bool,
    pub masks_to_bounds: bool,
    pub corner_radius: f64,
    pub border_width: f64,
    pub border_color: usize,
    pub background_color: usize,
    pub shadow_opacity: f32,
    pub shadow_radius: f64,
    pub shadow_color: usize,
    pub contents: usize,
    pub contents_scale: f64,
    /// Part of the contents shown, in the unit square.
    pub contents_rect: CGRect,
    pub geometry_flipped: bool,
    pub autoresizing_mask: u32,
    pub name: String,
    pub delegate: usize,
    pub superlayer: usize,
    pub sublayers: Vec<usize>,
    pub animations: HashMap<String, usize>,
    pub needs_display: bool,
    pub needs_layout: bool,
    // CAMetalLayer fields
    pub metal_device: usize,
    pub pixel_format: u32,
    pub framebuffer_only: bool,
    pub drawable_size: CGSize,
    pub presents_with_transaction: bool,
    /// `CAMetalLayer.colorspace` (a retained `CGColorSpaceRef`, or 0 for none).
    pub colorspace: usize,
    /// `CAMetalLayer.allowsNextDrawableTimeout`.
    pub allows_next_drawable_timeout: bool,
    pub maximum_drawable_count: usize,
    pub display_sync_enabled: bool,
    // CAShapeLayer fields
    pub shape_path: usize,
    pub fill_color: usize,
    pub stroke_color: usize,
    pub line_width: f64,
    pub stroke_start: f64,
    pub stroke_end: f64,
    pub miter_limit: f64,
    pub line_cap: String,
    pub line_join: String,
    pub fill_rule: String,
    // CAGradientLayer fields
    pub gradient_colors: usize,
    pub gradient_locations: usize,
    pub start_point: CGPoint,
    pub end_point: CGPoint,
    pub gradient_type: String,
    // CATextLayer fields
    pub text_string: String,
    pub text_string_obj: usize,
    pub text_font: usize,
    pub font_size: f64,
    pub foreground_color: usize,
    pub wrapped: bool,
    pub alignment_mode: String,
    pub truncation_mode: String,
    // CALayerHost fields
    pub context_id: u32,
    pub preserves_flip: bool,
    pub renders_asynchronously: bool,
}

impl Default for ObjCLayerState {
    fn default() -> Self {
        Self {
            frame: CGRect::default(),
            bounds: CGRect::default(),
            position: CGPoint::default(),
            anchor_point: CGPoint { x: 0.5, y: 0.5 },
            z_position: 0.0,
            transform: CATransform3D::IDENTITY,
            sublayer_transform: CATransform3D::IDENTITY,
            opacity: 1.0,
            hidden: false,
            masks_to_bounds: false,
            corner_radius: 0.0,
            border_width: 0.0,
            border_color: 0,
            background_color: 0,
            shadow_opacity: 0.0,
            shadow_radius: 3.0,
            shadow_color: 0,
            contents: 0,
            contents_scale: 1.0,
            contents_rect: CGRect::new(0.0, 0.0, 1.0, 1.0),
            geometry_flipped: false,
            autoresizing_mask: 0,
            name: String::new(),
            delegate: 0,
            superlayer: 0,
            sublayers: Vec::new(),
            animations: HashMap::new(),
            needs_display: false,
            needs_layout: true,
            metal_device: 0,
            pixel_format: 80, // MTLPixelFormatBGRA8Unorm
            framebuffer_only: true,
            drawable_size: CGSize::default(),
            presents_with_transaction: false,
            colorspace: 0,
            allows_next_drawable_timeout: true,
            maximum_drawable_count: 3,
            display_sync_enabled: true,
            shape_path: 0,
            fill_color: 0,
            stroke_color: 0,
            line_width: 1.0,
            stroke_start: 0.0,
            stroke_end: 1.0,
            miter_limit: 10.0,
            line_cap: "butt".into(),
            line_join: "miter".into(),
            fill_rule: "non-zero".into(),
            gradient_colors: 0,
            gradient_locations: 0,
            start_point: CGPoint { x: 0.5, y: 0.0 },
            end_point: CGPoint { x: 0.5, y: 1.0 },
            gradient_type: "axial".into(),
            text_string: String::new(),
            text_string_obj: 0,
            text_font: 0,
            font_size: 36.0,
            foreground_color: 0,
            wrapped: false,
            alignment_mode: "natural".into(),
            truncation_mode: "none".into(),
            context_id: 0,
            preserves_flip: false,
            renders_asynchronously: false,
        }
    }
}

#[derive(Debug, Clone)]
pub enum ObjCAnimKind {
    Base(CAAnimation),
    Basic(CABasicAnimation),
    Spring(CASpringAnimation),
    Keyframe(CAKeyframeAnimation),
    Group(CAAnimationGroup),
}

impl ObjCAnimKind {
    pub fn base(&self) -> &CAAnimation {
        match self {
            Self::Base(a) => a,
            Self::Basic(b) => &b.base,
            Self::Spring(s) => &s.basic.base,
            Self::Keyframe(k) => &k.base,
            Self::Group(g) => &g.base,
        }
    }

    pub fn base_mut(&mut self) -> &mut CAAnimation {
        match self {
            Self::Base(a) => a,
            Self::Basic(b) => &mut b.base,
            Self::Spring(s) => &mut s.basic.base,
            Self::Keyframe(k) => &mut k.base,
            Self::Group(g) => &mut g.base,
        }
    }
}

/// Every layer by address. Reaching in to change one marks the layer tree as changed, so no
/// setter can forget to.
#[derive(Default)]
struct Layers(HashMap<usize, ObjCLayerState>);

impl std::ops::Deref for Layers {
    type Target = HashMap<usize, ObjCLayerState>;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl std::ops::DerefMut for Layers {
    fn deref_mut(&mut self) -> &mut Self::Target {
        mark_layer_tree_dirty();
        &mut self.0
    }
}

#[derive(Default)]
struct CAStore {
    layers: Layers,
    anims: HashMap<usize, ObjCAnimKind>,
    timing_fns: HashMap<usize, CAMediaTimingFunction>,
}

static CA_STORE: OnceLock<Mutex<CAStore>> = OnceLock::new();

fn store() -> &'static Mutex<CAStore> {
    CA_STORE.get_or_init(|| Mutex::new(CAStore::default()))
}

pub fn layer_state_snapshot(obj: *const c_void) -> Option<ObjCLayerState> {
    store().lock().unwrap().layers.get(&(obj as usize)).cloned()
}

pub fn animation_state_snapshot(obj: *const c_void) -> Option<ObjCAnimKind> {
    store().lock().unwrap().anims.get(&(obj as usize)).cloned()
}

pub fn timing_function_snapshot(obj: *const c_void) -> Option<CAMediaTimingFunction> {
    store().lock().unwrap().timing_fns.get(&(obj as usize)).copied()
}

pub fn set_layer_host_context_id(obj: *const c_void, cid: u32) {
    if !obj.is_null() {
        store().lock().unwrap().layers.entry(obj as usize).or_default().context_id = cid;
        mark_layer_tree_dirty();
    }
}

pub fn set_layer_host_preserves_flip(obj: *const c_void, flip: bool) {
    if !obj.is_null() {
        store().lock().unwrap().layers.entry(obj as usize).or_default().preserves_flip = flip;
    }
}

pub fn set_layer_host_renders_async(obj: *const c_void, renders_async: bool) {
    if !obj.is_null() {
        store().lock().unwrap().layers.entry(obj as usize).or_default().renders_asynchronously =
            renders_async;
    }
}

pub fn hosted_context_ids() -> Vec<u32> {
    let mut ids: Vec<u32> = store()
        .lock()
        .unwrap()
        .layers
        .values()
        .filter(|l| l.context_id != 0)
        .map(|l| l.context_id)
        .collect();
    ids.sort_unstable();
    ids.dedup();
    ids
}

pub const IOSURFACE_HANDLE_MAGIC: u64 = 0x494f_5355_5246_3031; // "IOSURF01"

#[repr(C)]
pub struct GpuIoSurfaceLayout {
    pub magic: u64,
    pub width: u32,
    pub height: u32,
    pub bytes_per_element: u32,
    pub bytes_per_row: u32,
    pub pixel_format: u32,
    pub alloc_size: u32,
    pub base_ptr: *const u8,
    pub map_len: usize,
    pub fd: i32,
    pub id: u32,
}

#[derive(Clone, Copy, Debug)]
enum ContentsPixelOrder {
    Bgra,
    Rgba,
    Argb,
    Abgr,
}

impl ContentsPixelOrder {
    fn from_fourcc(fmt: u32) -> Option<Self> {
        match fmt {
            0x4247_5241 => Some(Self::Bgra), // 'BGRA'
            0x5247_4241 => Some(Self::Rgba), // 'RGBA'
            0x4152_4742 | 32 => Some(Self::Argb), // 'ARGB' / kCVPixelFormatType_32ARGB
            0x4142_4752 => Some(Self::Abgr), // 'ABGR'
            _ => None,
        }
    }

    #[inline]
    fn to_rgba_f32(self, px: &[u8]) -> [f32; 4] {
        match self {
            Self::Bgra => [
                px[2] as f32 / 255.0,
                px[1] as f32 / 255.0,
                px[0] as f32 / 255.0,
                px[3] as f32 / 255.0,
            ],
            Self::Rgba => [
                px[0] as f32 / 255.0,
                px[1] as f32 / 255.0,
                px[2] as f32 / 255.0,
                px[3] as f32 / 255.0,
            ],
            Self::Argb => [
                px[1] as f32 / 255.0,
                px[2] as f32 / 255.0,
                px[3] as f32 / 255.0,
                px[0] as f32 / 255.0,
            ],
            Self::Abgr => [
                px[3] as f32 / 255.0,
                px[2] as f32 / 255.0,
                px[1] as f32 / 255.0,
                px[0] as f32 / 255.0,
            ],
        }
    }
}

/// Inspect a `CALayer.contents` pointer (either an `IOSurface` handle or a `CGImage`) and return
/// `(width, height, bytes_per_row, pixel_order, data_ptr)`.
fn inspect_layer_contents(contents: usize) -> Option<(u32, u32, usize, ContentsPixelOrder, *const u8)> {
    if contents < 0x1000 || (contents & 7) != 0 {
        return None;
    }
    // 1. Check `obuntu-bridge-gpu` zero-copy memfd `IoSurfaceHandle` layout
    let surf = unsafe { &*(contents as *const GpuIoSurfaceLayout) };
    if surf.magic == IOSURFACE_HANDLE_MAGIC {
        let order = ContentsPixelOrder::from_fourcc(surf.pixel_format)
            .unwrap_or(ContentsPixelOrder::Bgra);
        if surf.width >= 1
            && surf.width <= 16384
            && surf.height >= 1
            && surf.height <= 16384
            && surf.bytes_per_element == 4
            && surf.bytes_per_row >= surf.width * 4
            && surf.bytes_per_row <= surf.width * 4 + 65536
        {
            let needed = (surf.bytes_per_row as usize).saturating_mul(surf.height as usize);
            let mapped_ok = surf.map_len == 0 || surf.map_len >= needed;
            if (surf.alloc_size as usize) >= needed
                && mapped_ok
                && (surf.base_ptr as usize) >= 0x1000
            {
                return Some((
                    surf.width,
                    surf.height,
                    surf.bytes_per_row as usize,
                    order,
                    surf.base_ptr,
                ));
            }
        }
    }
    // 2. Check `cv_display::IOSurfaceHandle` layout (from CVPixelBufferGetIOSurface)
    let cv_surf = unsafe { &*(contents as *const crate::cv_display::IOSurfaceHandle) };
    if let Some(order) = ContentsPixelOrder::from_fourcc(cv_surf.pixel_format) {
        if cv_surf.width >= 1
            && cv_surf.width <= 16384
            && cv_surf.height >= 1
            && cv_surf.height <= 16384
            && cv_surf.bytes_per_row >= cv_surf.width * 4
            && cv_surf.bytes_per_row <= cv_surf.width * 4 + 65536
            && (cv_surf.base_address as usize) >= 0x1000
        {
            return Some((
                cv_surf.width as u32,
                cv_surf.height as u32,
                cv_surf.bytes_per_row,
                order,
                cv_surf.base_address as *const u8,
            ));
        }
    }
    // 3. Check `CGImage` layout
    let img = unsafe { &*(contents as *const crate::types::CGImage) };
    if img.width >= 1 && img.width <= 16384 && img.height >= 1 && img.height <= 16384 {
        let needed = (img.width as usize).saturating_mul(img.height as usize).saturating_mul(4);
        if img.rgba.len() == needed && (img.rgba.as_ptr() as usize) >= 0x1000 {
            return Some((
                img.width,
                img.height,
                (img.width as usize) * 4,
                ContentsPixelOrder::Rgba,
                img.rgba.as_ptr(),
            ));
        }
    }
    None
}

/// Compute the pixel dimensions of a `CALayer` tree (checking frame, bounds, contents `IOSurface`,
/// `CAMetalLayer.drawable_size`, and sublayers).
/// One line per layer of a tree (for traces).
pub fn describe_layer_tree(root: *const c_void) -> String {
    fn walk(id: usize, depth: usize, out: &mut String) {
        let Some(st) = layer_state_snapshot(id as *const c_void) else { return };
        let (f, b, r) = (&st.frame, &st.bounds, &st.contents_rect);
        out.push_str(&format!(
            "    {:indent$}layer frame=({},{} {}x{}) bounds=({},{} {}x{}) scale={} contents={:?} rect=({:.3},{:.3} {:.3}x{:.3}) hidden={} mask={} opacity={} flipped={} transform={:?} host={}\n",
            "", f.origin.x, f.origin.y, f.size.width, f.size.height, b.origin.x, b.origin.y, b.size.width, b.size.height,
            st.contents_scale, inspect_layer_contents(st.contents).map(|c| (c.0, c.1)), r.origin.x, r.origin.y, r.size.width, r.size.height,
            st.hidden, st.masks_to_bounds, st.opacity, st.geometry_flipped,
            (st.transform.m11, st.transform.m22, st.transform.m41, st.transform.m42), st.context_id, indent = depth * 2
        ));
        if depth < 12 {
            for sub in st.sublayers {
                walk(sub, depth + 1, out);
            }
        }
    }
    let mut out = String::new();
    walk(root as usize, 0, &mut out);
    out
}

/// Size in points of everything a layer tree draws right of and below its root's origin,
/// and the largest contents scale in it.
pub fn layer_tree_extent(root: *const c_void) -> (f64, f64, f64) {
    fn walk(id: usize, m: CGAffineTransform, clipped: bool, depth: usize, out: &mut (f64, f64, f64)) {
        if depth > 64 {
            return;
        }
        let Some(st) = layer_state_snapshot(id as *const c_void) else { return };
        if st.hidden {
            return;
        }
        let scale = st.contents_scale.max(1.0);
        let (mut w, mut h) = (st.bounds.size.width.max(st.frame.size.width), st.bounds.size.height.max(st.frame.size.height));
        if w <= 0.0 || h <= 0.0 {
            if let Some((cw, ch, ..)) = inspect_layer_contents(st.contents) {
                (w, h) = (cw as f64 / scale, ch as f64 / scale);
            }
            w = w.max(st.drawable_size.width / scale);
            h = h.max(st.drawable_size.height / scale);
        }
        let mut m = CGAffineTransform::translation(st.frame.origin.x, st.frame.origin.y).concat(m);
        if is_valid_non_identity_affine_3d(&st.transform) {
            let (ax, ay, t) = (w * st.anchor_point.x, h * st.anchor_point.y, &st.transform);
            let t = CGAffineTransform { a: t.m11, b: t.m12, c: t.m21, d: t.m22, tx: t.m41, ty: t.m42 };
            m = CGAffineTransform::translation(-ax, -ay).concat(t).concat(CGAffineTransform::translation(ax, ay)).concat(m);
        }
        if w > 0.0 && h > 0.0 {
            out.2 = out.2.max(scale);
            if !clipped {
                for (x, y) in [(0.0, 0.0), (w, 0.0), (0.0, h), (w, h)] {
                    let (px, py) = m.apply(x, y);
                    (out.0, out.1) = (out.0.max(px), out.1.max(py));
                }
            }
        }
        // A clipping layer shows nothing outside itself, but what is inside still sets the scale.
        let clipped = clipped || (st.masks_to_bounds && w > 0.0);
        let inner = CGAffineTransform::translation(-st.bounds.origin.x, -st.bounds.origin.y).concat(m);
        for sub in st.sublayers {
            walk(sub, inner, clipped, depth + 1, out);
        }
    }
    let mut out = (0.0, 0.0, 1.0);
    walk(root as usize, CGAffineTransform::IDENTITY, false, 0, &mut out);
    out
}

pub fn layer_tree_pixel_size(root: *const c_void) -> (u32, u32) {
    let mut best_w = 0u32;
    let mut best_h = 0u32;
    let mut stack = vec![root as usize];
    let mut visited = 0usize;
    while let Some(id) = stack.pop() {
        if id == 0 || visited >= 256 {
            continue;
        }
        visited += 1;
        let Some(st) = layer_state_snapshot(id as *const c_void) else { continue };
        let scale = st.contents_scale.max(1.0);
        let fw = (st.frame.size.width.max(st.bounds.size.width) * scale).round().max(0.0) as u32;
        let fh = (st.frame.size.height.max(st.bounds.size.height) * scale).round().max(0.0) as u32;
        best_w = best_w.max(fw).max(st.drawable_size.width.round().max(0.0) as u32);
        best_h = best_h.max(fh).max(st.drawable_size.height.round().max(0.0) as u32);
        if let Some((cw, ch, _, _, _)) = inspect_layer_contents(st.contents) {
            best_w = best_w.max(cw);
            best_h = best_h.max(ch);
        }
        for sub in st.sublayers {
            stack.push(sub);
        }
    }
    (best_w, best_h)
}

// --- ABI Argument Decoding Helpers ---

fn extract_str(ptr: usize) -> String {
    if ptr < 0x1000 {
        return String::new();
    }
    if let Some(s) = obuntu_abi_foundation::strings::nsstring_to_string(ptr as *const c_void) {
        return s;
    }
    if obuntu_abi_objc::runtime::is_objc_object(ptr as *const c_void) {
        let utf8 = objc_msgSend(ptr as *mut c_void, intern_sel("UTF8String"), 0, 0, 0, 0) as *const c_char;
        return if utf8.is_null() { String::new() } else { unsafe { CStr::from_ptr(utf8) }.to_string_lossy().into_owned() };
    }
    unsafe { CStr::from_ptr(ptr as *const c_char).to_string_lossy().into_owned() }
}

fn read_f64(fp_idx: usize, reg_bits: usize) -> f64 {
    let v = obuntu_abi_objc::dispatch::msg_f64(fp_idx, reg_bits);
    if v.is_finite() { v } else { 0.0 }
}

fn read_f32(fp_idx: usize, reg_bits: usize) -> f32 {
    let v = obuntu_abi_objc::dispatch::msg_f32(fp_idx, reg_bits);
    if v.is_nan() { 0.0 } else { v }
}

fn read_rect(a0: usize, a1: usize, a2: usize, a3: usize) -> CGRect {
    let [x, y, w, h] = obuntu_abi_objc::dispatch::msg_rect([a0, a1, a2, a3]);
    CGRect::new(x, y, w, h)
}

fn read_point(a0: usize, a1: usize) -> CGPoint {
    CGPoint { x: read_f64(0, a0), y: read_f64(1, a1) }
}

pub(crate) fn cgcolor_rgba(ptr: usize) -> Option<[f32; 4]> {
    if ptr < 0x1000 {
        return None;
    }
    let c = unsafe { &*(ptr as *const CGColor) };
    Some([c.r, c.g, c.b, c.a])
}

fn is_valid_non_identity_affine_3d(t: &CATransform3D) -> bool {
    if (t.m11 - 1.0).abs() < 1e-6
        && t.m12.abs() < 1e-6
        && t.m21.abs() < 1e-6
        && (t.m22 - 1.0).abs() < 1e-6
        && t.m41.abs() < 1e-6
        && t.m42.abs() < 1e-6
        && (t.m44 - 1.0).abs() < 1e-6
    {
        return false;
    }
    let vals = [t.m11, t.m12, t.m21, t.m22, t.m41, t.m42, t.m44];
    vals.iter().all(|v| v.is_finite())
        && (t.m44 - 1.0).abs() < 1e-3
        && (t.m11.abs() > 1e-4 || t.m12.abs() > 1e-4)
        && (t.m22.abs() > 1e-4 || t.m21.abs() > 1e-4)
}

/// Composites a layer and all in it into `ctx`; see `ca_show`.
pub fn composite_objc_layer(obj: *const c_void, ctx: &mut CGContext) {
    crate::ca_show::paint_tree(obj, ctx);
}

/// The size in pixels of what a layer shows.
pub(crate) fn contents_size(contents: usize) -> Option<(u32, u32)> {
    inspect_layer_contents(picture_of(contents)).map(|c| (c.0, c.1))
}
/// Whether something a layer shows is a surface others draw into.
pub(crate) fn is_surface(contents: usize) -> bool {
    if contents < 0x1000 || contents & 7 != 0 {
        return false;
    }
    let surf = unsafe { &*(contents as *const GpuIoSurfaceLayout) };
    let other = unsafe { &*(contents as *const crate::cv_display::IOSurfaceHandle) };
    surf.magic == IOSURFACE_HANDLE_MAGIC || (ContentsPixelOrder::from_fourcc(other.pixel_format).is_some() && (1..=16384).contains(&other.width) && (1..=16384).contains(&other.height) && other.base_address as usize >= 0x1000)
}
/// The picture of an object that has one, such as an `NSImage`.
fn picture_of(contents: usize) -> usize {
    use obuntu_abi_foundation::support::{responds, send, Id};
    if contents < 0x1000 || !obuntu_abi_objc::runtime::is_objc_object(contents as *const c_void) {
        return contents;
    }
    let m = "CGImageForProposedRect:context:hints:";
    if responds(contents as Id, m) { send(contents as Id, m, &[0, 0, 0]) as usize } else { contents }
}
/// Draws `part` (in the unit square, from the top) of what a layer shows over a rectangle.
pub(crate) fn contents_picture(contents: usize, ctx: &mut CGContext, dst_rect: CGRect, part: CGRect) {
    let contents = picture_of(contents);
    let Some((cw, ch, bpr, order, ptr)) = inspect_layer_contents(contents) else { return };
    let m = ctx.device_matrix();
    let upright = m.b.abs() < 1e-9 && m.c.abs() < 1e-9;
    let as_is = |have: f64, want: f64| (have - want.abs()).abs() < 1.0;
    let sharp = as_is(cw as f64 * part.size.width, dst_rect.size.width * m.a) && as_is(ch as f64 * part.size.height, dst_rect.size.height * m.d);
    if !upright || !sharp && !is_surface(contents) || ctx.gstate.shadow.is_some() {
        // Turned or made larger or smaller: each dot is a mix of those around it.
        let src = unsafe { std::slice::from_raw_parts(ptr, bpr * ch as usize) };
        let mut rgba = Vec::with_capacity(cw as usize * ch as usize * 4);
        for y in 0..ch as usize {
            rgba.extend(src[y * bpr..y * bpr + cw as usize * 4].chunks_exact(4).flat_map(|p| order.to_rgba_f32(p).map(|c| (c * 255.0).round() as u8)));
        }
        let img = crate::types::CGImage { width: cw, height: ch, rgba };
        let cut = crate::ca_show::crop(&img, part);
        return ctx.draw_image(dst_rect, cut.as_ref().unwrap_or(&img));
    }
    let (p0x, p0y) = m.apply(dst_rect.origin.x, dst_rect.origin.y);
    let (p1x, p1y) = m.apply(dst_rect.origin.x + dst_rect.size.width, dst_rect.origin.y + dst_rect.size.height);
    let flip_x = p1x < p0x;
    let x0 = (p0x.min(p1x).floor() as i32).max(0);
    let y0 = (p0y.min(p1y).floor() as i32).max(0);
    let x1 = (p0x.max(p1x).ceil() as i32).min(ctx.width as i32);
    let y1 = (p0y.max(p1y).ceil() as i32).min(ctx.height as i32);
    if x1 <= x0 || y1 <= y0 {
        return;
    }
    let (dw, dh) = ((x1 - x0) as usize, (y1 - y0) as usize);
    let src_slice = unsafe { std::slice::from_raw_parts(ptr, bpr * (ch as usize)) };
    // The layer may be partly outside the context, so samples are placed from its unclipped
    // edges. A picture is upright whichever way y counts.
    let (left, top) = (p0x.min(p1x), p0y.min(p1y));
    let (full_w, full_h) = ((p1x - p0x).abs().max(1e-6), (p1y - p0y).abs().max(1e-6));
    let sample = |pixel: i32, start: f64, full: f64, flip: bool, origin: f64, extent: f64, count: u32| -> usize {
        let t = (pixel as f64 + 0.5 - start) / full;
        let t = if flip { 1.0 - t } else { t };
        ((origin + t * extent) * count as f64).clamp(0.0, count as f64 - 1.0) as usize
    };
    let columns: Vec<usize> = (0..dw).map(|dx| sample(x0 + dx as i32, left, full_w, flip_x, part.origin.x, part.size.width, cw)).collect();
    for dy in 0..dh {
        let sy = sample(y0 + dy as i32, top, full_h, p1y < p0y, part.origin.y, part.size.height, ch);
        let row_off = sy * bpr;
        for (dx, &sx) in columns.iter().enumerate() {
            let sp = row_off + sx * 4;
            let col = order.to_rgba_f32(&src_slice[sp..sp + 4]);
            ctx.blend_pixel(x0 + dx as i32, y0 + dy as i32, col, 1.0);
        }
    }
}
pub(crate) fn center_of(id: usize) -> CGRect {
    crate::ca_more::center(id)
}
pub(crate) fn replicator_step(id: usize) -> CATransform3D {
    crate::ca_more::step(id)
}
/// Makes a view's layer as large as the view, and as fine as what it is shown on.
pub fn fit_view_layer(layer: *const c_void, frame: CGRect, bounds: CGRect, scale: f64) {
    let fits = |l: &ObjCLayerState| l.bounds == bounds && l.frame == frame && l.contents_scale == scale;
    if layer.is_null() || layer_state_snapshot(layer).is_some_and(|l| fits(&l)) {
        return;
    }
    let mut s = store().lock().unwrap();
    let old = {
        let l = s.layers.entry(layer as usize).or_default();
        let old = l.bounds.size;
        l.needs_layout |= old != bounds.size;
        (l.bounds, l.frame) = (bounds, frame);
        l.position = CGPoint { x: frame.origin.x + frame.size.width * l.anchor_point.x, y: frame.origin.y + frame.size.height * l.anchor_point.y };
        if l.contents == 0 || l.contents_scale == 1.0 {
            l.contents_scale = scale;
        }
        old
    };
    resize_sublayers(&mut s.layers, layer as usize, old, bounds.size);
}
/// Changes a layer's state.
pub(crate) fn change<R>(id: usize, f: impl FnOnce(&mut ObjCLayerState) -> R) -> R {
    f(store().lock().unwrap().layers.entry(id).or_default())
}
/// Puts something in a layer that it keeps, and lets go of what was there.
pub(crate) fn replace_held(id: usize, field: impl Fn(&mut ObjCLayerState) -> &mut usize, v: usize, kind: crate::ca_more::Held) {
    if matches!(kind, crate::ca_more::Held::Path) && v >= 0x1000 && !obuntu_abi_objc::runtime::is_objc_object(v as *const c_void) {
        crate::cg_path::cg_path_retain(v as *mut c_void);
    } else {
        crate::ca_more::keep(v);
    }
    let old = change(id, |s| std::mem::replace(field(s), v));
    crate::ca_more::let_go(old, kind);
}
pub(crate) fn copy_animation(a: *mut c_void) -> *mut c_void {
    use obuntu_abi_foundation::props::{load, store as keep, Kind};
    let c = class_createInstance(object_getClass(a), 0);
    let kind = store().lock().unwrap().anims.get(&(a as usize)).cloned();
    if let Some(k) = kind {
        store().lock().unwrap().anims.insert(c as usize, k);
    }
    for k in ANIM_OBJECTS {
        keep(c, k, Kind::Strong, load(a, k));
    }
    for k in ["otherValues"] {
        let d = load(a, k) as *mut c_void;
        if !d.is_null() {
            let d = objc_msgSend(d, intern_sel("mutableCopy"), 0, 0, 0, 0);
            keep(c, k, Kind::Strong, d as u64);
        }
    }
    for k in ["durationSet", "additive", "cumulative"] {
        keep(c, k, Kind::Int, load(a, k));
    }
    for k in ["timeOffset", "repeatDuration"] {
        keep(c, k, Kind::Real, load(a, k));
    }
    c
}
/// The objects an animation keeps.
const ANIM_OBJECTS: [&str; 8] = ["delegate", "timingFunction", "fromValue", "toValue", "byValue", "values", "timingFunctions", "animations"];

// --- CALayer Methods ---

extern "C" fn layer_class_layer(cls: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let inst = class_createInstance(cls as *const ObjcClass, 0);
    objc_msgSend(inst, intern_sel("init"), 0, 0, 0, 0)
}

extern "C" fn layer_init(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let is_shape = obuntu_abi_foundation::support::is_a(obj, "CAShapeLayer");
    let black = if is_shape { crate::ca_more::black() } else { 0 };
    let new = change(obj as usize, |s| {
        let new = s.fill_color == 0;
        if new {
            s.fill_color = black;
        }
        new
    });
    if !new {
        crate::ca_more::let_go(black, crate::ca_more::Held::Color);
    }
    obj
}

extern "C" fn layer_init_with_layer(obj: *mut c_void, _: *const c_char, src: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let mut cloned = layer_state_snapshot(src as *const c_void).unwrap_or_default();
    crate::ca_more::share(&cloned);
    // What is in the other stays in it.
    cloned.sublayers.clear();
    cloned.superlayer = 0;
    cloned.animations.clear();
    store().lock().unwrap().layers.insert(obj as usize, cloned);
    obj
}

extern "C" fn layer_dealloc(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let gone = store().lock().unwrap().layers.remove(&(obj as usize));
    crate::ca_show::forget(obj as usize);
    crate::ca_show::was_never_painted(obj as usize);
    if let Some(st) = gone {
        for sub in &st.sublayers {
            let ours = store().lock().unwrap().layers.get_mut(sub).is_some_and(|l| std::mem::take(&mut l.superlayer) == obj as usize);
            if ours {
                objc_release(*sub as *mut c_void);
            }
        }
        crate::ca_more::empty(&st);
    }
    end_of_root(obj)
}

/// What `NSObject` does when an object is no more.
fn end_of_root(obj: *mut c_void) -> *mut c_void {
    let root = objc_getClass(c"NSObject".as_ptr());
    let f = obuntu_abi_objc::runtime::class_getMethodImplementation(root, intern_sel("dealloc"));
    if !root.is_null() && !f.is_null() {
        let f: extern "C" fn(*mut c_void, *const c_char) = unsafe { std::mem::transmute(f) };
        f(obj, intern_sel("dealloc"));
    }
    std::ptr::null_mut()
}

const K_CA_LAYER_WIDTH_SIZABLE: u32 = 1 << 1; // 2
const K_CA_LAYER_HEIGHT_SIZABLE: u32 = 1 << 4; // 16

fn resize_sublayers(
    layers: &mut HashMap<usize, ObjCLayerState>,
    parent_id: usize,
    old_size: CGSize,
    new_size: CGSize,
) {
    let dw = new_size.width - old_size.width;
    let dh = new_size.height - old_size.height;
    if dw.abs() < 1e-9 && dh.abs() < 1e-9 {
        return;
    }
    let subs = match layers.get(&parent_id) {
        Some(p) if !p.sublayers.is_empty() => p.sublayers.clone(),
        _ => return,
    };
    for sub_id in subs {
        let (child_old, child_new) = {
            let Some(c) = layers.get_mut(&sub_id) else { continue };
            let mask = c.autoresizing_mask;
            if (mask & (K_CA_LAYER_WIDTH_SIZABLE | K_CA_LAYER_HEIGHT_SIZABLE)) == 0 {
                continue;
            }
            let old = c.bounds.size;
            let nw = if (mask & K_CA_LAYER_WIDTH_SIZABLE) != 0 {
                (old.width + dw).max(0.0)
            } else {
                old.width
            };
            let nh = if (mask & K_CA_LAYER_HEIGHT_SIZABLE) != 0 {
                (old.height + dh).max(0.0)
            } else {
                old.height
            };
            c.bounds.size = CGSize { width: nw, height: nh };
            c.frame.size = CGSize { width: nw, height: nh };
            c.position = CGPoint {
                x: c.frame.origin.x + nw * c.anchor_point.x,
                y: c.frame.origin.y + nh * c.anchor_point.y,
            };
            (old, CGSize { width: nw, height: nh })
        };
        resize_sublayers(layers, sub_id, child_old, child_new);
    }
}

extern "C" fn layer_frame(obj: *mut c_void, _: *const c_char) -> CGRect {
    store().lock().unwrap().layers.get(&(obj as usize)).map(|l| l.frame).unwrap_or_default()
}

extern "C" fn layer_bounds(obj: *mut c_void, _: *const c_char) -> CGRect {
    store().lock().unwrap().layers.get(&(obj as usize)).map(|l| l.bounds).unwrap_or_default()
}

extern "C" fn layer_position(obj: *mut c_void, _: *const c_char) -> CGPoint {
    store().lock().unwrap().layers.get(&(obj as usize)).map(|l| l.position).unwrap_or_default()
}

extern "C" fn layer_anchor_point(obj: *mut c_void, _: *const c_char) -> CGPoint {
    store()
        .lock()
        .unwrap()
        .layers
        .get(&(obj as usize))
        .map(|l| l.anchor_point)
        .unwrap_or(CGPoint { x: 0.5, y: 0.5 })
}

pub(crate) extern "C" fn layer_set_frame(obj: *mut c_void, _: *const c_char, a0: usize, a1: usize, a2: usize, a3: usize) -> *mut c_void {
    let rect = read_rect(a0, a1, a2, a3);
    crate::ca_show::implicitly(obj as usize, "position", || {
    crate::ca_show::implicitly(obj as usize, "bounds", || {

    let mut s = store().lock().unwrap();
    let old_size = {
        let l = s.layers.entry(obj as usize).or_default();
        let old = l.bounds.size;
        l.frame = rect;
        l.needs_layout |= l.bounds.size != rect.size;
        l.bounds.size = rect.size;
        l.position = CGPoint {
            x: rect.origin.x + rect.size.width * l.anchor_point.x,
            y: rect.origin.y + rect.size.height * l.anchor_point.y,
        };
        old
    };
    resize_sublayers(&mut s.layers, obj as usize, old_size, rect.size);
    });
    });
    std::ptr::null_mut()
}

extern "C" fn layer_set_bounds(obj: *mut c_void, _: *const c_char, a0: usize, a1: usize, a2: usize, a3: usize) -> *mut c_void {
    let rect = read_rect(a0, a1, a2, a3);
    crate::ca_show::implicitly(obj as usize, "bounds", || {

    let mut s = store().lock().unwrap();
    let old_size = {
        let l = s.layers.entry(obj as usize).or_default();
        let old = l.bounds.size;
        l.needs_layout |= l.bounds.size != rect.size;
        l.bounds = rect;
        l.frame.size = rect.size;
        l.frame.origin = CGPoint {
            x: l.position.x - rect.size.width * l.anchor_point.x,
            y: l.position.y - rect.size.height * l.anchor_point.y,
        };
        old
    };
    resize_sublayers(&mut s.layers, obj as usize, old_size, rect.size);
    });
    std::ptr::null_mut()
}

extern "C" fn layer_set_position(obj: *mut c_void, _: *const c_char, a0: usize, a1: usize, _: usize, _: usize) -> *mut c_void {
    let pt = read_point(a0, a1);
    crate::ca_show::implicitly(obj as usize, "position", || {

    let mut s = store().lock().unwrap();
    let l = s.layers.entry(obj as usize).or_default();
    l.position = pt;
    l.frame.origin = CGPoint {
        x: pt.x - l.bounds.size.width * l.anchor_point.x,
        y: pt.y - l.bounds.size.height * l.anchor_point.y,
    };
    });
    std::ptr::null_mut()
}

extern "C" fn layer_set_anchor_point(obj: *mut c_void, _: *const c_char, a0: usize, a1: usize, _: usize, _: usize) -> *mut c_void {
    let pt = read_point(a0, a1);
    let mut s = store().lock().unwrap();
    let l = s.layers.entry(obj as usize).or_default();
    l.anchor_point = pt;
    l.frame.origin = CGPoint {
        x: l.position.x - l.bounds.size.width * pt.x,
        y: l.position.y - l.bounds.size.height * pt.y,
    };
    std::ptr::null_mut()
}

extern "C" fn layer_geometry_flipped(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let flipped = store()
        .lock()
        .unwrap()
        .layers
        .get(&(obj as usize))
        .map(|l| l.geometry_flipped)
        .unwrap_or(false);
    usize::from(flipped) as *mut c_void
}

extern "C" fn layer_set_geometry_flipped(obj: *mut c_void, _: *const c_char, v: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    store().lock().unwrap().layers.entry(obj as usize).or_default().geometry_flipped = (v & 0xff) != 0;
    std::ptr::null_mut()
}

extern "C" fn layer_autoresizing_mask(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let mask = store()
        .lock()
        .unwrap()
        .layers
        .get(&(obj as usize))
        .map(|l| l.autoresizing_mask as usize)
        .unwrap_or(0);
    mask as *mut c_void
}

extern "C" fn layer_set_autoresizing_mask(obj: *mut c_void, _: *const c_char, v: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    store().lock().unwrap().layers.entry(obj as usize).or_default().autoresizing_mask = v as u32;
    std::ptr::null_mut()
}

extern "C" fn layer_set_z_position(obj: *mut c_void, _: *const c_char, v: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let new = read_f64(0, v);
    crate::ca_show::implicitly(obj as usize, "zPosition", || change(obj as usize, |s| s.z_position = new));
    std::ptr::null_mut()
}

extern "C" fn layer_z_position(obj: *mut c_void, _: *const c_char) -> f64 {
    let z = store().lock().unwrap().layers.get(&(obj as usize)).map(|l| l.z_position).unwrap_or(0.0);
    z
}

// The matrices travel by value: on the stack on x86_64, behind a pointer on arm64. Rust's C ABI
// knows both, so they are declared as what they are.
extern "C" fn layer_set_transform(obj: *mut c_void, _: *const c_char, t: CATransform3D) {
    let new = t;
    crate::ca_show::implicitly(obj as usize, "transform", || change(obj as usize, |s| s.transform = new));
}

extern "C" fn layer_transform(obj: *mut c_void, _: *const c_char) -> CATransform3D {
    layer_state_snapshot(obj).map_or(CATransform3D::IDENTITY, |l| l.transform)
}

extern "C" fn layer_set_sublayer_transform(obj: *mut c_void, _: *const c_char, t: CATransform3D) {
    let new = t;
    crate::ca_show::implicitly(obj as usize, "sublayerTransform", || change(obj as usize, |s| s.sublayer_transform = new));
}

extern "C" fn layer_sublayer_transform(obj: *mut c_void, _: *const c_char) -> CATransform3D {
    layer_state_snapshot(obj).map_or(CATransform3D::IDENTITY, |l| l.sublayer_transform)
}

extern "C" fn layer_set_affine_transform(obj: *mut c_void, _: *const c_char, m: CGAffineTransform) {
    let new = crate::ca_transform::CATransform3DMakeAffineTransform(m);
    crate::ca_show::implicitly(obj as usize, "transform", || change(obj as usize, |s| s.transform = new));
}

extern "C" fn layer_affine_transform(obj: *mut c_void, _: *const c_char) -> CGAffineTransform {
    crate::ca_transform::CATransform3DGetAffineTransform(layer_transform(obj, std::ptr::null()))
}

extern "C" fn layer_opacity(obj: *mut c_void, _: *const c_char) -> f32 {
    let v = store().lock().unwrap().layers.get(&(obj as usize)).map(|l| l.opacity).unwrap_or(1.0);
    v
}

extern "C" fn layer_set_opacity(obj: *mut c_void, _: *const c_char, v: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let new = read_f32(0, v).clamp(0.0, 1.0);
    crate::ca_show::implicitly(obj as usize, "opacity", || change(obj as usize, |s| s.opacity = new));
    std::ptr::null_mut()
}

extern "C" fn layer_is_hidden(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let h = store().lock().unwrap().layers.get(&(obj as usize)).map(|l| l.hidden).unwrap_or(false);
    usize::from(h) as *mut c_void
}

extern "C" fn layer_set_hidden(obj: *mut c_void, _: *const c_char, v: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    store().lock().unwrap().layers.entry(obj as usize).or_default().hidden = (v & 0xff) != 0;
    std::ptr::null_mut()
}

extern "C" fn layer_masks_to_bounds(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let m = store().lock().unwrap().layers.get(&(obj as usize)).map(|l| l.masks_to_bounds).unwrap_or(false);
    usize::from(m) as *mut c_void
}

extern "C" fn layer_set_masks_to_bounds(obj: *mut c_void, _: *const c_char, v: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    store().lock().unwrap().layers.entry(obj as usize).or_default().masks_to_bounds = (v & 0xff) != 0;
    std::ptr::null_mut()
}

extern "C" fn layer_corner_radius(obj: *mut c_void, _: *const c_char) -> f64 {
    let r = store().lock().unwrap().layers.get(&(obj as usize)).map(|l| l.corner_radius).unwrap_or(0.0);
    r
}

extern "C" fn layer_set_corner_radius(obj: *mut c_void, _: *const c_char, v: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let new = read_f64(0, v).max(0.0);
    crate::ca_show::implicitly(obj as usize, "cornerRadius", || change(obj as usize, |s| s.corner_radius = new));
    std::ptr::null_mut()
}

extern "C" fn layer_border_width(obj: *mut c_void, _: *const c_char) -> f64 {
    let w = store().lock().unwrap().layers.get(&(obj as usize)).map(|l| l.border_width).unwrap_or(0.0);
    w
}

extern "C" fn layer_set_border_width(obj: *mut c_void, _: *const c_char, v: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let new = read_f64(0, v).max(0.0);
    crate::ca_show::implicitly(obj as usize, "borderWidth", || change(obj as usize, |s| s.border_width = new));
    std::ptr::null_mut()
}

extern "C" fn layer_border_color(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    store().lock().unwrap().layers.get(&(obj as usize)).map(|l| l.border_color).unwrap_or(0) as *mut c_void
}

extern "C" fn layer_set_border_color(obj: *mut c_void, _: *const c_char, v: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    crate::ca_show::implicitly(obj as usize, "borderColor", || replace_held(obj as usize, |s| &mut s.border_color, v, crate::ca_more::Held::Color));
    std::ptr::null_mut()
}

extern "C" fn layer_background_color(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    store().lock().unwrap().layers.get(&(obj as usize)).map(|l| l.background_color).unwrap_or(0) as *mut c_void
}

extern "C" fn layer_set_background_color(obj: *mut c_void, _: *const c_char, v: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    crate::ca_show::implicitly(obj as usize, "backgroundColor", || replace_held(obj as usize, |s| &mut s.background_color, v, crate::ca_more::Held::Color));
    std::ptr::null_mut()
}

extern "C" fn layer_shadow_opacity(obj: *mut c_void, _: *const c_char) -> f32 {
    let v = store().lock().unwrap().layers.get(&(obj as usize)).map(|l| l.shadow_opacity).unwrap_or(0.0);
    v
}

extern "C" fn layer_set_shadow_opacity(obj: *mut c_void, _: *const c_char, v: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let new = read_f32(0, v);
    crate::ca_show::implicitly(obj as usize, "shadowOpacity", || change(obj as usize, |s| s.shadow_opacity = new));
    std::ptr::null_mut()
}

extern "C" fn layer_shadow_radius(obj: *mut c_void, _: *const c_char) -> f64 {
    let v = store().lock().unwrap().layers.get(&(obj as usize)).map(|l| l.shadow_radius).unwrap_or(3.0);
    v
}

extern "C" fn layer_set_shadow_radius(obj: *mut c_void, _: *const c_char, v: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let new = read_f64(0, v);
    crate::ca_show::implicitly(obj as usize, "shadowRadius", || change(obj as usize, |s| s.shadow_radius = new));
    std::ptr::null_mut()
}

extern "C" fn layer_shadow_color(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    store().lock().unwrap().layers.get(&(obj as usize)).map(|l| l.shadow_color).unwrap_or(0) as *mut c_void
}

extern "C" fn layer_set_shadow_color(obj: *mut c_void, _: *const c_char, v: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    crate::ca_show::implicitly(obj as usize, "shadowColor", || replace_held(obj as usize, |s| &mut s.shadow_color, v, crate::ca_more::Held::Color));
    std::ptr::null_mut()
}

extern "C" fn layer_contents(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    store().lock().unwrap().layers.get(&(obj as usize)).map(|l| l.contents).unwrap_or(0) as *mut c_void
}

static SET_CONTENTS_TRACE_COUNT: std::sync::atomic::AtomicUsize =
    std::sync::atomic::AtomicUsize::new(0);
static LAYER_TREE_GEN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static LAYER_TREE_CONSUMED_GEN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

#[inline]
pub(crate) fn mark_layer_tree_dirty() {
    LAYER_TREE_GEN.fetch_add(1, std::sync::atomic::Ordering::Release);
}

/// Counts changes to any layer in this process, and to the pictures layers show.
pub fn layer_tree_generation() -> u64 {
    let read = |c: &std::sync::atomic::AtomicU64| c.load(std::sync::atomic::Ordering::Acquire);
    read(&LAYER_TREE_GEN).wrapping_add(read(&obuntu_abi_darwin::runloop::SURFACE_WRITES))
}

/// Returns `true` if any in-process `CALayer` (contents, sublayers, frame, background)
/// mutated since the previous call — used by AppKit's frame pump to repaint native Wayland windows.
pub fn take_layer_tree_dirty() -> bool {
    let cur = layer_tree_generation();
    let prev = LAYER_TREE_CONSUMED_GEN.swap(cur, std::sync::atomic::Ordering::AcqRel);
    cur != prev
}

extern "C" fn layer_set_contents(obj: *mut c_void, _: *const c_char, v: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    if std::env::var_os("OBUNTU_MAC_TRACE_METAL").is_some() {
        let n = SET_CONTENTS_TRACE_COUNT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        if n < 5 {
            eprintln!(
                "[calayer] setContents#{} layer={obj:?} contents=0x{v:x} inspected={:?}",
                n + 1,
                inspect_layer_contents(v)
            );
        }
    }
    replace_held(obj as usize, |s| &mut s.contents, v, crate::ca_more::Held::Image);
    mark_layer_tree_dirty();
    std::ptr::null_mut()
}

extern "C" fn layer_contents_scale(obj: *mut c_void, _: *const c_char) -> f64 {
    store().lock().unwrap().layers.get(&(obj as usize)).map(|l| l.contents_scale).unwrap_or(1.0)
}

extern "C" fn layer_set_contents_scale(obj: *mut c_void, _: *const c_char, v: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    store().lock().unwrap().layers.entry(obj as usize).or_default().contents_scale = read_f64(0, v).max(0.5);
    std::ptr::null_mut()
}

extern "C" fn layer_set_name(obj: *mut c_void, _: *const c_char, v: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    store().lock().unwrap().layers.entry(obj as usize).or_default().name = extract_str(v);
    std::ptr::null_mut()
}

extern "C" fn layer_delegate(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    store().lock().unwrap().layers.get(&(obj as usize)).map(|l| l.delegate).unwrap_or(0) as *mut c_void
}

extern "C" fn layer_set_delegate(obj: *mut c_void, _: *const c_char, v: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    store().lock().unwrap().layers.entry(obj as usize).or_default().delegate = v;
    std::ptr::null_mut()
}

extern "C" fn layer_superlayer(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    store().lock().unwrap().layers.get(&(obj as usize)).map(|l| l.superlayer).unwrap_or(0) as *mut c_void
}

extern "C" fn layer_add_sublayer(obj: *mut c_void, _: *const c_char, sub: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    if sub == 0 || sub == obj as usize {
        return std::ptr::null_mut();
    }
    let need_retain = {
        let mut s = store().lock().unwrap();
        let old_parent = s.layers.get(&sub).map(|l| l.superlayer).unwrap_or(0);
        if old_parent != 0 {
            if let Some(p) = s.layers.get_mut(&old_parent) {
                p.sublayers.retain(|&id| id != sub);
            }
        }
        s.layers.entry(sub).or_default().superlayer = obj as usize;
        let parent = s.layers.entry(obj as usize).or_default();
        let added = if !parent.sublayers.contains(&sub) {
            parent.sublayers.push(sub);
            true
        } else {
            false
        };
        added && old_parent == 0
    };
    if need_retain && sub >= 0x1000 {
        objc_retain(sub as *mut c_void);
    }
    mark_layer_tree_dirty();
    std::ptr::null_mut()
}

extern "C" fn layer_insert_sublayer_at(obj: *mut c_void, _: *const c_char, sub: usize, idx: usize, _: usize, _: usize) -> *mut c_void {
    if sub == 0 || sub == obj as usize {
        return std::ptr::null_mut();
    }
    let need_retain = {
        let mut s = store().lock().unwrap();
        let old_parent = s.layers.get(&sub).map(|l| l.superlayer).unwrap_or(0);
        if old_parent != 0 && old_parent != obj as usize {
            if let Some(p) = s.layers.get_mut(&old_parent) {
                p.sublayers.retain(|&id| id != sub);
            }
        }
        s.layers.entry(sub).or_default().superlayer = obj as usize;
        let parent = s.layers.entry(obj as usize).or_default();
        let existed = parent.sublayers.contains(&sub);
        parent.sublayers.retain(|&id| id != sub);
        let pos = idx.min(parent.sublayers.len());
        parent.sublayers.insert(pos, sub);
        !existed && old_parent == 0
    };
    if need_retain && sub >= 0x1000 {
        objc_retain(sub as *mut c_void);
    }
    mark_layer_tree_dirty();
    std::ptr::null_mut()
}

/// Inserts `sub` next to `sibling` (`offset` 1 above it, 0 below); without a sibling here,
/// at the top or the bottom.
fn insert_beside(obj: *mut c_void, sub: usize, sibling: usize, offset: usize) -> *mut c_void {
    if sub == sibling {
        return std::ptr::null_mut();
    }
    let index = {
        let s = store().lock().unwrap();
        let order: Vec<usize> =
            s.layers.get(&(obj as usize)).map(|p| p.sublayers.iter().copied().filter(|&id| id != sub).collect()).unwrap_or_default();
        match order.iter().position(|&id| id == sibling) {
            Some(i) => i + offset,
            None => offset * order.len(),
        }
    };
    layer_insert_sublayer_at(obj, std::ptr::null(), sub, index, 0, 0)
}

extern "C" fn layer_insert_sublayer_above(obj: *mut c_void, _: *const c_char, sub: usize, sibling: usize, _: usize, _: usize) -> *mut c_void {
    insert_beside(obj, sub, sibling, 1)
}

extern "C" fn layer_insert_sublayer_below(obj: *mut c_void, _: *const c_char, sub: usize, sibling: usize, _: usize, _: usize) -> *mut c_void {
    insert_beside(obj, sub, sibling, 0)
}

extern "C" fn layer_contents_rect(obj: *mut c_void, _: *const c_char) -> CGRect {
    store().lock().unwrap().layers.get(&(obj as usize)).map(|l| l.contents_rect).unwrap_or(CGRect::new(0.0, 0.0, 1.0, 1.0))
}

extern "C" fn layer_set_contents_rect(obj: *mut c_void, _: *const c_char, a0: usize, a1: usize, a2: usize, a3: usize) -> *mut c_void {
    let rect = read_rect(a0, a1, a2, a3);
    store().lock().unwrap().layers.entry(obj as usize).or_default().contents_rect = rect;
    mark_layer_tree_dirty();
    std::ptr::null_mut()
}

extern "C" fn layer_remove_from_superlayer(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let had_parent = {
        let mut s = store().lock().unwrap();
        let parent_id = s.layers.get_mut(&(obj as usize)).map(|l| {
            let p = l.superlayer;
            l.superlayer = 0;
            p
        }).unwrap_or(0);
        if parent_id != 0 {
            if let Some(p) = s.layers.get_mut(&parent_id) {
                let before = p.sublayers.len();
                p.sublayers.retain(|&id| id != obj as usize);
                p.sublayers.len() < before
            } else {
                false
            }
        } else {
            false
        }
    };
    if had_parent && (obj as usize) >= 0x1000 {
        objc_release(obj);
    }
    mark_layer_tree_dirty();
    std::ptr::null_mut()
}

extern "C" fn layer_add_animation(obj: *mut c_void, _: *const c_char, anim: usize, key: usize, _: usize, _: usize) -> *mut c_void {
    if anim == 0 {
        return std::ptr::null_mut();
    }
    let k = if key == 0 { format!("anon-{anim:#x}") } else { extract_str(key) };
    // The layer has a copy, so that what is done with the app's own changes nothing.
    let copy = copy_animation(anim as *mut c_void);
    let old = change(obj as usize, |s| s.animations.insert(k.clone(), anim));
    objc_retain(anim as *mut c_void);
    crate::ca_show::add(obj as usize, copy as usize, k);
    objc_release(copy);
    if let Some(o) = old {
        objc_release(o as *mut c_void);
    }
    std::ptr::null_mut()
}

extern "C" fn layer_animation_for_key(obj: *mut c_void, _: *const c_char, key: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let k = extract_str(key);
    if !crate::ca_show::keys(obj as usize).contains(&k) {
        return std::ptr::null_mut();
    }
    store().lock().unwrap().layers.get(&(obj as usize)).and_then(|l| l.animations.get(&k).copied()).unwrap_or(0) as *mut c_void
}

extern "C" fn layer_remove_animation(obj: *mut c_void, _: *const c_char, key: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let k = extract_str(key);
    crate::ca_show::remove(obj as usize, Some(&k));
    if let Some(a) = change(obj as usize, |s| s.animations.remove(&k)) {
        objc_release(a as *mut c_void);
    }
    std::ptr::null_mut()
}

extern "C" fn layer_remove_all_animations(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    crate::ca_show::remove(obj as usize, None);
    for (_, a) in change(obj as usize, |s| std::mem::take(&mut s.animations)) {
        objc_release(a as *mut c_void);
    }
    std::ptr::null_mut()
}

extern "C" fn layer_set_needs_display(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    store().lock().unwrap().layers.entry(obj as usize).or_default().needs_display = true;
    std::ptr::null_mut()
}

extern "C" fn layer_set_needs_layout(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    store().lock().unwrap().layers.entry(obj as usize).or_default().needs_layout = true;
    std::ptr::null_mut()
}

extern "C" fn layer_display_if_needed(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    store().lock().unwrap().layers.entry(obj as usize).or_default().needs_display = false;
    std::ptr::null_mut()
}

extern "C" fn layer_layout_if_needed(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    store().lock().unwrap().layers.entry(obj as usize).or_default().needs_layout = false;
    std::ptr::null_mut()
}

extern "C" fn layer_self_ret(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    obj
}

// --- CAMetalLayer Methods ---

extern "C" fn metal_device(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    store().lock().unwrap().layers.get(&(obj as usize)).map(|l| l.metal_device).unwrap_or(0) as *mut c_void
}
extern "C" fn metal_set_device(obj: *mut c_void, _: *const c_char, v: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    store().lock().unwrap().layers.entry(obj as usize).or_default().metal_device = v;
    std::ptr::null_mut()
}
extern "C" fn metal_pixel_format(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    store().lock().unwrap().layers.get(&(obj as usize)).map(|l| l.pixel_format as usize).unwrap_or(80) as *mut c_void
}
extern "C" fn metal_set_pixel_format(obj: *mut c_void, _: *const c_char, v: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    store().lock().unwrap().layers.entry(obj as usize).or_default().pixel_format = v as u32;
    std::ptr::null_mut()
}
extern "C" fn metal_fb_only(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    usize::from(store().lock().unwrap().layers.get(&(obj as usize)).map(|l| l.framebuffer_only).unwrap_or(true)) as *mut c_void
}
extern "C" fn metal_set_fb_only(obj: *mut c_void, _: *const c_char, v: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    store().lock().unwrap().layers.entry(obj as usize).or_default().framebuffer_only = (v & 0xff) != 0;
    std::ptr::null_mut()
}
extern "C" fn metal_set_drawable_size(obj: *mut c_void, _: *const c_char, a0: usize, a1: usize, _: usize, _: usize) -> *mut c_void {
    let pt = read_point(a0, a1);
    store().lock().unwrap().layers.entry(obj as usize).or_default().drawable_size =
        CGSize { width: pt.x.max(1.0), height: pt.y.max(1.0) };
    std::ptr::null_mut()
}
extern "C" fn metal_colorspace(obj: *mut c_void, _: *const c_char) -> *mut c_void {
    store().lock().unwrap().layers.get(&(obj as usize)).map(|l| l.colorspace).unwrap_or(0) as *mut c_void
}
extern "C" fn metal_set_colorspace(obj: *mut c_void, _: *const c_char, space: *mut c_void) {
    if !space.is_null() {
        crate::cg_drawing::cg_color_space_retain(space);
    }
    let old = std::mem::replace(&mut store().lock().unwrap().layers.entry(obj as usize).or_default().colorspace, space as usize);
    if old != 0 {
        crate::cg_color_space_release(old as *mut c_void);
    }
}
extern "C" fn metal_allows_timeout(obj: *mut c_void, _: *const c_char) -> bool {
    store().lock().unwrap().layers.get(&(obj as usize)).is_none_or(|l| l.allows_next_drawable_timeout)
}
extern "C" fn metal_set_allows_timeout(obj: *mut c_void, _: *const c_char, v: bool) {
    store().lock().unwrap().layers.entry(obj as usize).or_default().allows_next_drawable_timeout = v;
}
extern "C" fn metal_presents_tx(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    usize::from(store().lock().unwrap().layers.get(&(obj as usize)).map(|l| l.presents_with_transaction).unwrap_or(false)) as *mut c_void
}
extern "C" fn metal_set_presents_tx(obj: *mut c_void, _: *const c_char, v: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    store().lock().unwrap().layers.entry(obj as usize).or_default().presents_with_transaction = (v & 0xff) != 0;
    std::ptr::null_mut()
}
extern "C" fn metal_max_drawables(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    store().lock().unwrap().layers.get(&(obj as usize)).map(|l| l.maximum_drawable_count).unwrap_or(3) as *mut c_void
}
extern "C" fn metal_set_max_drawables(obj: *mut c_void, _: *const c_char, v: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    store().lock().unwrap().layers.entry(obj as usize).or_default().maximum_drawable_count = v.clamp(2, 3);
    std::ptr::null_mut()
}
extern "C" fn metal_display_sync(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    usize::from(store().lock().unwrap().layers.get(&(obj as usize)).map(|l| l.display_sync_enabled).unwrap_or(true)) as *mut c_void
}
extern "C" fn metal_set_display_sync(obj: *mut c_void, _: *const c_char, v: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    store().lock().unwrap().layers.entry(obj as usize).or_default().display_sync_enabled = (v & 0xff) != 0;
    std::ptr::null_mut()
}

// --- CAShapeLayer Methods ---

extern "C" fn shape_path(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    store().lock().unwrap().layers.get(&(obj as usize)).map(|l| l.shape_path).unwrap_or(0) as *mut c_void
}
extern "C" fn shape_set_path(obj: *mut c_void, _: *const c_char, v: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    replace_held(obj as usize, |s| &mut s.shape_path, v, crate::ca_more::Held::Path);
    std::ptr::null_mut()
}
extern "C" fn shape_fill_color(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    store().lock().unwrap().layers.get(&(obj as usize)).map(|l| l.fill_color).unwrap_or(0) as *mut c_void
}
extern "C" fn shape_set_fill_color(obj: *mut c_void, _: *const c_char, v: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    crate::ca_show::implicitly(obj as usize, "fillColor", || replace_held(obj as usize, |s| &mut s.fill_color, v, crate::ca_more::Held::Color));
    std::ptr::null_mut()
}
extern "C" fn shape_stroke_color(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    store().lock().unwrap().layers.get(&(obj as usize)).map(|l| l.stroke_color).unwrap_or(0) as *mut c_void
}
extern "C" fn shape_set_stroke_color(obj: *mut c_void, _: *const c_char, v: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    crate::ca_show::implicitly(obj as usize, "strokeColor", || replace_held(obj as usize, |s| &mut s.stroke_color, v, crate::ca_more::Held::Color));
    std::ptr::null_mut()
}
extern "C" fn shape_line_width(obj: *mut c_void, _: *const c_char) -> f64 {
    store().lock().unwrap().layers.get(&(obj as usize)).map(|l| l.line_width).unwrap_or(1.0)
}
extern "C" fn shape_set_line_width(obj: *mut c_void, _: *const c_char, v: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let new = read_f64(0, v).max(0.0);
    crate::ca_show::implicitly(obj as usize, "lineWidth", || change(obj as usize, |s| s.line_width = new));
    std::ptr::null_mut()
}
extern "C" fn shape_stroke_start(obj: *mut c_void, _: *const c_char) -> f64 {
    store().lock().unwrap().layers.get(&(obj as usize)).map(|l| l.stroke_start).unwrap_or(0.0)
}
extern "C" fn shape_set_stroke_start(obj: *mut c_void, _: *const c_char, v: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let new = read_f64(0, v).clamp(0.0, 1.0);
    crate::ca_show::implicitly(obj as usize, "strokeStart", || change(obj as usize, |s| s.stroke_start = new));
    std::ptr::null_mut()
}
extern "C" fn shape_stroke_end(obj: *mut c_void, _: *const c_char) -> f64 {
    store().lock().unwrap().layers.get(&(obj as usize)).map(|l| l.stroke_end).unwrap_or(1.0)
}
extern "C" fn shape_set_stroke_end(obj: *mut c_void, _: *const c_char, v: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let new = read_f64(0, v).clamp(0.0, 1.0);
    crate::ca_show::implicitly(obj as usize, "strokeEnd", || change(obj as usize, |s| s.stroke_end = new));
    std::ptr::null_mut()
}
extern "C" fn shape_set_line_cap(obj: *mut c_void, _: *const c_char, v: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    store().lock().unwrap().layers.entry(obj as usize).or_default().line_cap = extract_str(v);
    std::ptr::null_mut()
}
extern "C" fn shape_set_line_join(obj: *mut c_void, _: *const c_char, v: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    store().lock().unwrap().layers.entry(obj as usize).or_default().line_join = extract_str(v);
    std::ptr::null_mut()
}
extern "C" fn shape_set_fill_rule(obj: *mut c_void, _: *const c_char, v: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    store().lock().unwrap().layers.entry(obj as usize).or_default().fill_rule = extract_str(v);
    std::ptr::null_mut()
}

// --- CAGradientLayer Methods ---

extern "C" fn grad_colors(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    store().lock().unwrap().layers.get(&(obj as usize)).map(|l| l.gradient_colors).unwrap_or(0) as *mut c_void
}
extern "C" fn grad_set_colors(obj: *mut c_void, _: *const c_char, v: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    crate::ca_show::implicitly(obj as usize, "colors", || replace_held(obj as usize, |s| &mut s.gradient_colors, v, crate::ca_more::Held::Color));
    std::ptr::null_mut()
}
extern "C" fn grad_locations(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    store().lock().unwrap().layers.get(&(obj as usize)).map(|l| l.gradient_locations).unwrap_or(0) as *mut c_void
}
extern "C" fn grad_set_locations(obj: *mut c_void, _: *const c_char, v: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    crate::ca_show::implicitly(obj as usize, "locations", || replace_held(obj as usize, |s| &mut s.gradient_locations, v, crate::ca_more::Held::Color));
    std::ptr::null_mut()
}
extern "C" fn grad_set_start_point(obj: *mut c_void, _: *const c_char, a0: usize, a1: usize, _: usize, _: usize) -> *mut c_void {
    let new = read_point(a0, a1);
    crate::ca_show::implicitly(obj as usize, "startPoint", || change(obj as usize, |s| s.start_point = new));
    std::ptr::null_mut()
}
extern "C" fn grad_set_end_point(obj: *mut c_void, _: *const c_char, a0: usize, a1: usize, _: usize, _: usize) -> *mut c_void {
    let new = read_point(a0, a1);
    crate::ca_show::implicitly(obj as usize, "endPoint", || change(obj as usize, |s| s.end_point = new));
    std::ptr::null_mut()
}
extern "C" fn grad_set_type(obj: *mut c_void, _: *const c_char, v: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    store().lock().unwrap().layers.entry(obj as usize).or_default().gradient_type = extract_str(v);
    std::ptr::null_mut()
}

// --- CATextLayer Methods ---

extern "C" fn text_string(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    store().lock().unwrap().layers.get(&(obj as usize)).map(|l| l.text_string_obj).unwrap_or(0) as *mut c_void
}
extern "C" fn text_set_string(obj: *mut c_void, _: *const c_char, v: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    use obuntu_abi_foundation::support::{is_a, send};
    let is_object = obuntu_abi_objc::runtime::is_objc_object(v as *const c_void);
    let text = if is_object && is_a(v as *mut c_void, "NSAttributedString") { extract_str(send(v as *mut c_void, "string", &[]) as usize) } else { extract_str(v) };
    // One built into an app is an object too, though nothing here made it.
    if is_object || v == 0 || obuntu_abi_foundation::strings::nsstring_to_string(v as *const c_void).is_some() {
        replace_held(obj as usize, |s| &mut s.text_string_obj, v, crate::ca_more::Held::Color);
    }
    change(obj as usize, |s| s.text_string = text);
    std::ptr::null_mut()
}
extern "C" fn text_font(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    store().lock().unwrap().layers.get(&(obj as usize)).map(|l| l.text_font).unwrap_or(0) as *mut c_void
}
extern "C" fn text_set_font(obj: *mut c_void, _: *const c_char, v: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    replace_held(obj as usize, |s| &mut s.text_font, v, crate::ca_more::Held::Color);
    std::ptr::null_mut()
}
extern "C" fn text_font_size(obj: *mut c_void, _: *const c_char) -> f64 {
    store().lock().unwrap().layers.get(&(obj as usize)).map(|l| l.font_size).unwrap_or(36.0)
}
extern "C" fn text_set_font_size(obj: *mut c_void, _: *const c_char, v: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let new = read_f64(0, v).max(1.0);
    crate::ca_show::implicitly(obj as usize, "fontSize", || change(obj as usize, |s| s.font_size = new));
    std::ptr::null_mut()
}
extern "C" fn text_fg_color(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    store().lock().unwrap().layers.get(&(obj as usize)).map(|l| l.foreground_color).unwrap_or(0) as *mut c_void
}
extern "C" fn text_set_fg_color(obj: *mut c_void, _: *const c_char, v: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    crate::ca_show::implicitly(obj as usize, "foregroundColor", || replace_held(obj as usize, |s| &mut s.foreground_color, v, crate::ca_more::Held::Color));
    std::ptr::null_mut()
}
extern "C" fn text_is_wrapped(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    usize::from(store().lock().unwrap().layers.get(&(obj as usize)).map(|l| l.wrapped).unwrap_or(false)) as *mut c_void
}
extern "C" fn text_set_wrapped(obj: *mut c_void, _: *const c_char, v: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    store().lock().unwrap().layers.entry(obj as usize).or_default().wrapped = (v & 0xff) != 0;
    std::ptr::null_mut()
}
extern "C" fn text_set_alignment(obj: *mut c_void, _: *const c_char, v: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    store().lock().unwrap().layers.entry(obj as usize).or_default().alignment_mode = extract_str(v);
    std::ptr::null_mut()
}
extern "C" fn text_set_truncation(obj: *mut c_void, _: *const c_char, v: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    store().lock().unwrap().layers.entry(obj as usize).or_default().truncation_mode = extract_str(v);
    std::ptr::null_mut()
}

// --- CAAnimation / CABasicAnimation / CASpringAnimation / CAKeyframeAnimation / CAAnimationGroup ---

/// Keeps an object for an animation. Colours and paths are not objects, and stay with the app
/// until the animation is added.
fn hold(obj: *mut c_void, key: &'static str, v: usize) {
    use obuntu_abi_foundation::props::{store, Kind};
    if v == 0 || obuntu_abi_objc::runtime::is_objc_object(v as *const c_void) {
        store(obj, key, Kind::Strong, v as u64);
    } else {
        store(obj, key, Kind::Strong, 0);
        crate::ca_more::keep(v);
    }
}
extern "C" fn held<const K: usize>(obj: *mut c_void, _: *const c_char) -> *mut c_void {
    const KEYS: [&str; 7] = ["delegate", "timingFunction", "values", "timingFunctions", "animations", "keyTimes", "byValue"];
    obuntu_abi_foundation::props::load(obj, KEYS[K]) as *mut c_void
}
extern "C" fn anim_words<const K: usize>(obj: *mut c_void, _: *const c_char) -> *mut c_void {
    let k = animation_state_snapshot(obj);
    let said = match (K, &k) {
        (0, Some(k)) => k.base().fill_mode.clone(),
        (1, Some(ObjCAnimKind::Basic(b))) => b.key_path.clone(),
        (1, Some(ObjCAnimKind::Spring(s))) => s.basic.key_path.clone(),
        (1, Some(ObjCAnimKind::Keyframe(f))) => f.key_path.clone(),
        (2, Some(ObjCAnimKind::Keyframe(f))) => f.calculation_mode.clone(),
        _ => return std::ptr::null_mut(),
    };
    obuntu_abi_foundation::support::text(&said)
}
extern "C" fn kf_path(obj: *mut c_void, _: *const c_char) -> *mut c_void {
    match animation_state_snapshot(obj) {
        Some(ObjCAnimKind::Keyframe(k)) => k.path as *mut c_void,
        _ => std::ptr::null_mut(),
    }
}

fn default_anim_for_class(cls: *const ObjcClass) -> ObjCAnimKind {
    if cls.is_null() {
        return ObjCAnimKind::Base(CAAnimation::default());
    }
    let name = unsafe { (*cls).name.as_str() };
    match name {
        "CASpringAnimation" => ObjCAnimKind::Spring(CASpringAnimation::default()),
        "CABasicAnimation" | "CAPropertyAnimation" => ObjCAnimKind::Basic(CABasicAnimation::default()),
        "CAKeyframeAnimation" => ObjCAnimKind::Keyframe(CAKeyframeAnimation::default()),
        "CAAnimationGroup" => ObjCAnimKind::Group(CAAnimationGroup::default()),
        _ => ObjCAnimKind::Base(CAAnimation::default()),
    }
}

extern "C" fn anim_class_animation(cls: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let inst = class_createInstance(cls as *const ObjcClass, 0);
    if !inst.is_null() {
        let kind = default_anim_for_class(cls as *const ObjcClass);
        store().lock().unwrap().anims.insert(inst as usize, kind);
    }
    inst
}

extern "C" fn anim_with_key_path(cls: *mut c_void, _: *const c_char, kp: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let inst = anim_class_animation(cls, std::ptr::null(), 0, 0, 0, 0);
    let key = extract_str(kp);
    if !inst.is_null() {
        if let Some(a) = store().lock().unwrap().anims.get_mut(&(inst as usize)) {
            match a {
                ObjCAnimKind::Basic(b) => b.key_path = key,
                ObjCAnimKind::Spring(s) => s.basic.key_path = key,
                ObjCAnimKind::Keyframe(k) => k.key_path = key,
                _ => {}
            }
        }
    }
    inst
}

extern "C" fn anim_init(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let cls = object_getClass(obj);
    store().lock().unwrap().anims.entry(obj as usize).or_insert_with(|| default_anim_for_class(cls));
    obj
}

extern "C" fn anim_dealloc(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    store().lock().unwrap().anims.remove(&(obj as usize));
    end_of_root(obj)
}

extern "C" fn anim_duration(obj: *mut c_void, _: *const c_char) -> f64 {
    let d = store().lock().unwrap().anims.get(&(obj as usize)).map(|a| a.base().duration).unwrap_or(0.25);
    d
}
extern "C" fn anim_set_duration(obj: *mut c_void, _: *const c_char, v: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let v = read_f64(0, v).to_bits() as usize;
    obuntu_abi_foundation::props::store(obj, "durationSet", obuntu_abi_foundation::props::Kind::Int, 1);
    let cls = object_getClass(obj);
    let mut s = store().lock().unwrap();
    s.anims.entry(obj as usize).or_insert_with(|| default_anim_for_class(cls)).base_mut().duration = read_f64(0, v).max(0.0);
    std::ptr::null_mut()
}
extern "C" fn anim_begin_time(obj: *mut c_void, _: *const c_char) -> f64 {
    let d = store().lock().unwrap().anims.get(&(obj as usize)).map(|a| a.base().begin_time).unwrap_or(0.0);
    d
}
extern "C" fn anim_set_begin_time(obj: *mut c_void, _: *const c_char, v: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let cls = object_getClass(obj);
    let mut s = store().lock().unwrap();
    s.anims.entry(obj as usize).or_insert_with(|| default_anim_for_class(cls)).base_mut().begin_time = read_f64(0, v);
    std::ptr::null_mut()
}
extern "C" fn anim_speed(obj: *mut c_void, _: *const c_char) -> f32 {
    let d = store().lock().unwrap().anims.get(&(obj as usize)).map(|a| a.base().speed).unwrap_or(1.0);
    d
}
extern "C" fn anim_set_speed(obj: *mut c_void, _: *const c_char, v: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let cls = object_getClass(obj);
    let mut s = store().lock().unwrap();
    s.anims.entry(obj as usize).or_insert_with(|| default_anim_for_class(cls)).base_mut().speed = read_f32(0, v);
    std::ptr::null_mut()
}
extern "C" fn anim_repeat_count(obj: *mut c_void, _: *const c_char) -> f32 {
    let d = store().lock().unwrap().anims.get(&(obj as usize)).map(|a| a.base().repeat_count).unwrap_or(0.0);
    d
}
extern "C" fn anim_set_repeat_count(obj: *mut c_void, _: *const c_char, v: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let cls = object_getClass(obj);
    let mut s = store().lock().unwrap();
    s.anims.entry(obj as usize).or_insert_with(|| default_anim_for_class(cls)).base_mut().repeat_count = read_f32(0, v);
    std::ptr::null_mut()
}
extern "C" fn anim_autoreverses(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    usize::from(store().lock().unwrap().anims.get(&(obj as usize)).map(|a| a.base().autoreverses).unwrap_or(false)) as *mut c_void
}
extern "C" fn anim_set_autoreverses(obj: *mut c_void, _: *const c_char, v: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let cls = object_getClass(obj);
    let mut s = store().lock().unwrap();
    s.anims.entry(obj as usize).or_insert_with(|| default_anim_for_class(cls)).base_mut().autoreverses = (v & 0xff) != 0;
    std::ptr::null_mut()
}
extern "C" fn anim_set_fill_mode(obj: *mut c_void, _: *const c_char, v: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let cls = object_getClass(obj);
    let fm = extract_str(v);
    let mut s = store().lock().unwrap();
    s.anims.entry(obj as usize).or_insert_with(|| default_anim_for_class(cls)).base_mut().fill_mode = fm;
    std::ptr::null_mut()
}
extern "C" fn anim_is_removed(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    usize::from(store().lock().unwrap().anims.get(&(obj as usize)).map(|a| a.base().removed_on_completion).unwrap_or(true)) as *mut c_void
}
extern "C" fn anim_set_removed(obj: *mut c_void, _: *const c_char, v: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let cls = object_getClass(obj);
    let mut s = store().lock().unwrap();
    s.anims.entry(obj as usize).or_insert_with(|| default_anim_for_class(cls)).base_mut().removed_on_completion = (v & 0xff) != 0;
    std::ptr::null_mut()
}
extern "C" fn anim_set_timing_fn(obj: *mut c_void, _: *const c_char, tf_obj: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    hold(obj, "timingFunction", tf_obj);
    let cls = object_getClass(obj);
    let mut s = store().lock().unwrap();
    if let Some(tf) = s.timing_fns.get(&tf_obj).copied() {
        s.anims.entry(obj as usize).or_insert_with(|| default_anim_for_class(cls)).base_mut().timing_function = tf;
    }
    std::ptr::null_mut()
}
extern "C" fn anim_set_delegate(obj: *mut c_void, _: *const c_char, v: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    hold(obj, "delegate", v);
    let cls = object_getClass(obj);
    let mut s = store().lock().unwrap();
    s.anims.entry(obj as usize).or_insert_with(|| default_anim_for_class(cls)).base_mut().delegate = v;
    std::ptr::null_mut()
}

extern "C" fn prop_set_key_path(obj: *mut c_void, _: *const c_char, kp: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let key = extract_str(kp);
    let cls = object_getClass(obj);
    let mut s = store().lock().unwrap();
    match s.anims.entry(obj as usize).or_insert_with(|| default_anim_for_class(cls)) {
        ObjCAnimKind::Basic(b) => b.key_path = key,
        ObjCAnimKind::Spring(sp) => sp.basic.key_path = key,
        ObjCAnimKind::Keyframe(k) => k.key_path = key,
        _ => {}
    }
    std::ptr::null_mut()
}

extern "C" fn basic_set_from(obj: *mut c_void, _: *const c_char, v: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    hold(obj, "fromValue", v);
    let cls = object_getClass(obj);
    let mut s = store().lock().unwrap();
    let val = if v == 0 { None } else { Some(AnimValue::RawObj(v)) };
    match s.anims.entry(obj as usize).or_insert_with(|| default_anim_for_class(cls)) {
        ObjCAnimKind::Basic(b) => b.from_value = val,
        ObjCAnimKind::Spring(sp) => sp.basic.from_value = val,
        _ => {}
    }
    std::ptr::null_mut()
}
extern "C" fn basic_from(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let s = store().lock().unwrap();
    match s.anims.get(&(obj as usize)) {
        Some(ObjCAnimKind::Basic(b)) => match b.from_value { Some(AnimValue::RawObj(p)) => p as *mut c_void, _ => std::ptr::null_mut() },
        Some(ObjCAnimKind::Spring(sp)) => match sp.basic.from_value { Some(AnimValue::RawObj(p)) => p as *mut c_void, _ => std::ptr::null_mut() },
        _ => std::ptr::null_mut(),
    }
}
extern "C" fn basic_set_to(obj: *mut c_void, _: *const c_char, v: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    hold(obj, "toValue", v);
    let cls = object_getClass(obj);
    let mut s = store().lock().unwrap();
    let val = if v == 0 { None } else { Some(AnimValue::RawObj(v)) };
    match s.anims.entry(obj as usize).or_insert_with(|| default_anim_for_class(cls)) {
        ObjCAnimKind::Basic(b) => b.to_value = val,
        ObjCAnimKind::Spring(sp) => sp.basic.to_value = val,
        _ => {}
    }
    std::ptr::null_mut()
}
extern "C" fn basic_to(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let s = store().lock().unwrap();
    match s.anims.get(&(obj as usize)) {
        Some(ObjCAnimKind::Basic(b)) => match b.to_value { Some(AnimValue::RawObj(p)) => p as *mut c_void, _ => std::ptr::null_mut() },
        Some(ObjCAnimKind::Spring(sp)) => match sp.basic.to_value { Some(AnimValue::RawObj(p)) => p as *mut c_void, _ => std::ptr::null_mut() },
        _ => std::ptr::null_mut(),
    }
}
extern "C" fn basic_set_by(obj: *mut c_void, _: *const c_char, v: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    hold(obj, "byValue", v);
    let cls = object_getClass(obj);
    let mut s = store().lock().unwrap();
    let val = if v == 0 { None } else { Some(AnimValue::RawObj(v)) };
    match s.anims.entry(obj as usize).or_insert_with(|| default_anim_for_class(cls)) {
        ObjCAnimKind::Basic(b) => b.by_value = val,
        ObjCAnimKind::Spring(sp) => sp.basic.by_value = val,
        _ => {}
    }
    std::ptr::null_mut()
}

// --- CASpringAnimation Methods ---

extern "C" fn spring_mass(obj: *mut c_void, _: *const c_char) -> f64 {
    let v = match store().lock().unwrap().anims.get(&(obj as usize)) {
        Some(ObjCAnimKind::Spring(sp)) => sp.mass,
        _ => 1.0,
    };
    v
}
extern "C" fn spring_set_mass(obj: *mut c_void, _: *const c_char, v: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let mut s = store().lock().unwrap();
    if let ObjCAnimKind::Spring(sp) = s.anims.entry(obj as usize).or_insert_with(|| ObjCAnimKind::Spring(CASpringAnimation::default())) {
        sp.mass = read_f64(0, v).max(1e-6);
    }
    std::ptr::null_mut()
}
extern "C" fn spring_stiffness(obj: *mut c_void, _: *const c_char) -> f64 {
    let v = match store().lock().unwrap().anims.get(&(obj as usize)) {
        Some(ObjCAnimKind::Spring(sp)) => sp.stiffness,
        _ => 100.0,
    };
    v
}
extern "C" fn spring_set_stiffness(obj: *mut c_void, _: *const c_char, v: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let mut s = store().lock().unwrap();
    if let ObjCAnimKind::Spring(sp) = s.anims.entry(obj as usize).or_insert_with(|| ObjCAnimKind::Spring(CASpringAnimation::default())) {
        sp.stiffness = read_f64(0, v).max(1e-6);
    }
    std::ptr::null_mut()
}
extern "C" fn spring_damping(obj: *mut c_void, _: *const c_char) -> f64 {
    let v = match store().lock().unwrap().anims.get(&(obj as usize)) {
        Some(ObjCAnimKind::Spring(sp)) => sp.damping,
        _ => 10.0,
    };
    v
}
extern "C" fn spring_set_damping(obj: *mut c_void, _: *const c_char, v: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let mut s = store().lock().unwrap();
    if let ObjCAnimKind::Spring(sp) = s.anims.entry(obj as usize).or_insert_with(|| ObjCAnimKind::Spring(CASpringAnimation::default())) {
        sp.damping = read_f64(0, v).max(0.0);
    }
    std::ptr::null_mut()
}
extern "C" fn spring_velocity(obj: *mut c_void, _: *const c_char) -> f64 {
    let v = match store().lock().unwrap().anims.get(&(obj as usize)) {
        Some(ObjCAnimKind::Spring(sp)) => sp.initial_velocity,
        _ => 0.0,
    };
    v
}
extern "C" fn spring_set_velocity(obj: *mut c_void, _: *const c_char, v: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let mut s = store().lock().unwrap();
    if let ObjCAnimKind::Spring(sp) = s.anims.entry(obj as usize).or_insert_with(|| ObjCAnimKind::Spring(CASpringAnimation::default())) {
        sp.initial_velocity = read_f64(0, v);
    }
    std::ptr::null_mut()
}
extern "C" fn spring_settling_duration(obj: *mut c_void, _: *const c_char) -> f64 {
    let v = match store().lock().unwrap().anims.get(&(obj as usize)) {
        Some(ObjCAnimKind::Spring(sp)) => sp.settling_duration(),
        _ => CASpringAnimation::default().settling_duration(),
    };
    v
}

// --- CAKeyframeAnimation & CAAnimationGroup Methods ---

extern "C" fn kf_set_values(obj: *mut c_void, _: *const c_char, arr: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    hold(obj, "values", arr);
    let mut vals = Vec::new();
    if arr != 0 && obuntu_abi_objc::runtime::is_objc_object(arr as *const c_void) {
        let count = objc_msgSend(arr as *mut c_void, intern_sel("count"), 0, 0, 0, 0) as usize;
        for i in 0..count {
            let item = objc_msgSend(arr as *mut c_void, intern_sel("objectAtIndex:"), i, 0, 0, 0) as usize;
            vals.push(AnimValue::RawObj(item));
        }
    } else if arr != 0 {
        vals.push(AnimValue::RawObj(arr));
    }
    let mut s = store().lock().unwrap();
    if let ObjCAnimKind::Keyframe(kf) = s.anims.entry(obj as usize).or_insert_with(|| ObjCAnimKind::Keyframe(CAKeyframeAnimation::default())) {
        kf.values = vals;
    }
    std::ptr::null_mut()
}
extern "C" fn kf_set_key_times(obj: *mut c_void, _: *const c_char, arr: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    hold(obj, "keyTimes", arr);
    let mut times = Vec::new();
    if arr != 0 && obuntu_abi_objc::runtime::is_objc_object(arr as *const c_void) {
        let count = objc_msgSend(arr as *mut c_void, intern_sel("count"), 0, 0, 0, 0) as usize;
        for i in 0..count {
            let item = objc_msgSend(arr as *mut c_void, intern_sel("objectAtIndex:"), i, 0, 0, 0);
            if !item.is_null() {
                let v = obuntu_abi_foundation::support::asks_real(item, "doubleValue");
                times.push(if v.is_finite() { v } else { 0.0 });
            }
        }
    }
    let mut s = store().lock().unwrap();
    if let ObjCAnimKind::Keyframe(kf) = s.anims.entry(obj as usize).or_insert_with(|| ObjCAnimKind::Keyframe(CAKeyframeAnimation::default())) {
        kf.key_times = times;
    }
    std::ptr::null_mut()
}
extern "C" fn kf_set_timing_fns(obj: *mut c_void, _: *const c_char, arr: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    hold(obj, "timingFunctions", arr);
    let mut fns = Vec::new();
    let mut s = store().lock().unwrap();
    if arr != 0 && obuntu_abi_objc::runtime::is_objc_object(arr as *const c_void) {
        let count = objc_msgSend(arr as *mut c_void, intern_sel("count"), 0, 0, 0, 0) as usize;
        for i in 0..count {
            let item = objc_msgSend(arr as *mut c_void, intern_sel("objectAtIndex:"), i, 0, 0, 0) as usize;
            if let Some(&tf) = s.timing_fns.get(&item) {
                fns.push(tf);
            }
        }
    }
    if let ObjCAnimKind::Keyframe(kf) = s.anims.entry(obj as usize).or_insert_with(|| ObjCAnimKind::Keyframe(CAKeyframeAnimation::default())) {
        kf.timing_functions = fns;
    }
    std::ptr::null_mut()
}
extern "C" fn kf_set_path(obj: *mut c_void, _: *const c_char, p: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    if p >= 0x1000 {
        crate::cg_path::cg_path_retain(p as *mut c_void);
    }
    let mut s = store().lock().unwrap();
    if let ObjCAnimKind::Keyframe(kf) = s.anims.entry(obj as usize).or_insert_with(|| ObjCAnimKind::Keyframe(CAKeyframeAnimation::default())) {
        kf.path = p;
    }
    std::ptr::null_mut()
}
extern "C" fn kf_set_calc_mode(obj: *mut c_void, _: *const c_char, m: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let mode = extract_str(m);
    let mut s = store().lock().unwrap();
    if let ObjCAnimKind::Keyframe(kf) = s.anims.entry(obj as usize).or_insert_with(|| ObjCAnimKind::Keyframe(CAKeyframeAnimation::default())) {
        kf.calculation_mode = mode;
    }
    std::ptr::null_mut()
}
extern "C" fn grp_set_animations(obj: *mut c_void, _: *const c_char, arr: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    hold(obj, "animations", arr);
    let mut list = Vec::new();
    if arr != 0 && obuntu_abi_objc::runtime::is_objc_object(arr as *const c_void) {
        let count = objc_msgSend(arr as *mut c_void, intern_sel("count"), 0, 0, 0, 0) as usize;
        for i in 0..count {
            let item = objc_msgSend(arr as *mut c_void, intern_sel("objectAtIndex:"), i, 0, 0, 0) as usize;
            list.push(item);
        }
    } else if arr != 0 {
        list.push(arr);
    }
    let mut s = store().lock().unwrap();
    if let ObjCAnimKind::Group(g) = s.anims.entry(obj as usize).or_insert_with(|| ObjCAnimKind::Group(CAAnimationGroup::default())) {
        g.animations = list;
    }
    std::ptr::null_mut()
}

// --- CATransaction ObjC Class Methods ---

extern "C" fn tx_begin(_: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    CATransaction::begin();
    std::ptr::null_mut()
}
/// The completion block runs on the main queue once the last animation that began in the
/// transaction has ended; at once if there was none.
extern "C" fn tx_commit(_: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let done = CATransaction::done();
    let blk = CATransaction::commit();
    if let Some(d) = done {
        d.set(blk);
    }
    std::ptr::null_mut()
}

extern "C" fn tx_add_commit_handler(_: *mut c_void, _: *const c_char, blk: *mut c_void, phase: i64) {
    if blk.is_null() {
        return;
    }
    CATransaction::add_commit_handler(obuntu_abi_objc::blocks::block_copy(blk) as usize, phase);
}
extern "C" fn tx_flush(_: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    CATransaction::flush();
    std::ptr::null_mut()
}
extern "C" fn tx_duration(_: *mut c_void, _: *const c_char) -> f64 {
    CATransaction::animation_duration()
}
extern "C" fn tx_set_duration(_: *mut c_void, _: *const c_char, v: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    CATransaction::set_animation_duration(read_f64(0, v));
    std::ptr::null_mut()
}
extern "C" fn tx_disable_actions(_: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    usize::from(CATransaction::disable_actions()) as *mut c_void
}
extern "C" fn tx_set_disable_actions(_: *mut c_void, _: *const c_char, v: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    CATransaction::set_disable_actions((v & 0xff) != 0);
    std::ptr::null_mut()
}
extern "C" fn tx_set_timing_fn(_: *mut c_void, _: *const c_char, tf_obj: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let tf = store().lock().unwrap().timing_fns.get(&tf_obj).copied();
    CATransaction::set_animation_timing_function(tf);
    CATransaction::set_other("timing function object", tf_obj);
    std::ptr::null_mut()
}
extern "C" fn tx_timing_fn(_: *mut c_void, _: *const c_char) -> *mut c_void {
    CATransaction::other("timing function object") as *mut c_void
}
extern "C" fn tx_completion_block(_: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    CATransaction::completion_block() as *mut c_void
}
extern "C" fn tx_set_completion_block(_: *mut c_void, _: *const c_char, blk: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let old = CATransaction::completion_block();
    let copy = if blk != 0 { obuntu_abi_objc::blocks::block_copy(blk as *const c_void) as usize } else { 0 };
    CATransaction::set_completion_block(copy);
    if old >= 0x1000 {
        obuntu_abi_objc::blocks::block_release(old as *mut c_void);
    }
    std::ptr::null_mut()
}

// --- CAMediaTimingFunction ObjC Class Methods ---

extern "C" fn tf_with_name(cls: *mut c_void, _: *const c_char, name_ptr: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let name = extract_str(name_ptr);
    let inst = class_createInstance(cls as *const ObjcClass, 0);
    if !inst.is_null() {
        store().lock().unwrap().timing_fns.insert(inst as usize, CAMediaTimingFunction::from_name(&name));
    }
    inst
}

extern "C" fn tf_with_control_points(
    cls: *mut c_void,
    _: *const c_char,
    c1x: usize,
    c1y: usize,
    c2x: usize,
    c2y: usize,
) -> *mut c_void {
    let tf = CAMediaTimingFunction::new(
        read_f32(0, c1x) as f64,
        read_f32(1, c1y) as f64,
        read_f32(2, c2x) as f64,
        read_f32(3, c2y) as f64,
    );
    let inst = class_createInstance(cls as *const ObjcClass, 0);
    if !inst.is_null() {
        store().lock().unwrap().timing_fns.insert(inst as usize, tf);
    }
    inst
}

extern "C" fn tf_init_control_points(
    obj: *mut c_void,
    _: *const c_char,
    c1x: usize,
    c1y: usize,
    c2x: usize,
    c2y: usize,
) -> *mut c_void {
    let tf = CAMediaTimingFunction::new(
        read_f32(0, c1x) as f64,
        read_f32(1, c1y) as f64,
        read_f32(2, c2x) as f64,
        read_f32(3, c2y) as f64,
    );
    store().lock().unwrap().timing_fns.insert(obj as usize, tf);
    obj
}

extern "C" fn tf_get_control_point(obj: *mut c_void, _: *const c_char, idx: usize, out: usize, _: usize, _: usize) -> *mut c_void {
    if out >= 0x1000 {
        let tf = store().lock().unwrap().timing_fns.get(&(obj as usize)).copied().unwrap_or_default();
        let (x, y) = tf.control_point(idx);
        unsafe {
            let p = out as *mut f32;
            *p = x;
            *p.add(1) = y;
        }
    }
    std::ptr::null_mut()
}

extern "C" fn tf_dealloc(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    store().lock().unwrap().timing_fns.remove(&(obj as usize));
    std::ptr::null_mut()
}

// --- Class Registration ---

pub struct QuartzCoreClasses {
    pub ca_layer: *const ObjcClass,
    pub ca_metal_layer: *const ObjcClass,
    pub ca_shape_layer: *const ObjcClass,
    pub ca_gradient_layer: *const ObjcClass,
    pub ca_text_layer: *const ObjcClass,
    pub ca_transform_layer: *const ObjcClass,
    pub ca_animation: *const ObjcClass,
    pub ca_property_animation: *const ObjcClass,
    pub ca_basic_animation: *const ObjcClass,
    pub ca_spring_animation: *const ObjcClass,
    pub ca_keyframe_animation: *const ObjcClass,
    pub ca_animation_group: *const ObjcClass,
    pub ca_transaction: *const ObjcClass,
    pub ca_media_timing_function: *const ObjcClass,
}

unsafe impl Send for QuartzCoreClasses {}
unsafe impl Sync for QuartzCoreClasses {}

static QC_CLASSES: OnceLock<QuartzCoreClasses> = OnceLock::new();

fn reg_class(
    name: &str,
    super_cls: *const ObjcClass,
    class_methods: &[(&str, *const c_void)],
    inst_methods: &[(&str, *const c_void)],
) -> *const ObjcClass {
    let cname = CString::new(name).unwrap();
    let existing = objc_getClass(cname.as_ptr());
    if !existing.is_null() {
        return existing;
    }
    let cls = objc_allocateClassPair(super_cls, cname.as_ptr(), 0);
    for &(sel, imp) in class_methods {
        class_add_class_method(cls, intern_sel(sel), imp);
    }
    for &(sel, imp) in inst_methods {
        class_addMethod(cls, intern_sel(sel), imp, std::ptr::null());
    }
    objc_registerClassPair(cls);
    cls as *const ObjcClass
}

extern "C" fn layer_sublayers(obj: *mut c_void, _: *const c_char) -> *mut c_void {
    let subs: Vec<*mut c_void> = store()
        .lock()
        .unwrap()
        .layers
        .get(&(obj as usize))
        .map(|l| l.sublayers.iter().map(|&p| p as *mut c_void).collect())
        .unwrap_or_default();
    if subs.is_empty() {
        return std::ptr::null_mut();
    }
    obuntu_abi_objc::dispatch::objc_autorelease(obuntu_abi_foundation::collections::nsarray_from_vec(subs))
}

/// `-setSublayers:` removes the current sublayers and adds the new ones in order.
extern "C" fn layer_set_sublayers(obj: *mut c_void, _: *const c_char, arr: *mut c_void) {
    let old: Vec<usize> = store().lock().unwrap().layers.get(&(obj as usize)).map(|l| l.sublayers.clone()).unwrap_or_default();
    for sub in old {
        layer_remove_from_superlayer(sub as *mut c_void, std::ptr::null(), 0, 0, 0, 0);
    }
    for sub in obuntu_abi_foundation::collections::nsarray_to_vec(arr).unwrap_or_default() {
        layer_add_sublayer(obj, std::ptr::null(), sub as usize, 0, 0, 0);
    }
}

/// Layer properties the compositor does not consume (opacity hints, EDR metadata) are
/// stored so they read back as set.
fn register_layer_props(layer: *const ObjcClass) {
    use obuntu_abi_foundation::props::{bool_is_properties, properties, property, Kind};
    let layer = layer as *mut ObjcClass;
    class_addMethod(layer, intern_sel("sublayers"), layer_sublayers as *const c_void, std::ptr::null());
    class_addMethod(layer, intern_sel("setSublayers:"), layer_set_sublayers as *const c_void, std::ptr::null());
    bool_is_properties(layer, &[("opaque", false), ("doubleSided", true)]);
    property(layer, "contentsHeadroom", Kind::Real, None, 0);
    property(layer, "wantsExtendedDynamicRangeContent", Kind::Int, None, 0);
    property(layer, "drawsAsynchronously", Kind::Int, None, 0);
    property(layer, "allowsGroupOpacity", Kind::Int, None, 1);
    property(layer, "allowsEdgeAntialiasing", Kind::Int, None, 0);
    property(layer, "edgeAntialiasingMask", Kind::Int, None, 15);
    property(layer, "needsDisplayOnBoundsChange", Kind::Int, None, 0);
    property(layer, "rasterizationScale", Kind::Real, None, 1.0f64.to_bits());
    property(layer, "shouldRasterize", Kind::Int, None, 0);
    property(layer, "cornerCurve", Kind::Copy, None, 0);
    property(layer, "maskedCorners", Kind::Int, None, 15);
    properties(layer, Kind::Copy, &["contentsFormat", "preferredDynamicRange", "toneMapMode", "minificationFilter", "magnificationFilter", "contentsGravity"]);
    properties(layer, Kind::Strong, &["mask", "filters", "backgroundFilters", "compositingFilter", "style", "actions"]);
}

/// Initialize and register all QuartzCore Objective-C classes once per process.
pub fn init_quartzcore_classes() -> &'static QuartzCoreClasses {
    QC_CLASSES.get_or_init(|| {
        obuntu_abi_foundation::init_foundation_classes();
        let root = objc_getClass(c"NSObject".as_ptr());
        let ca_layer = reg_class(
            "CALayer",
            root,
            &[("layer", layer_class_layer as *const c_void)],
            &[
                ("init", layer_init as *const c_void),
                ("initWithLayer:", layer_init_with_layer as *const c_void),
                ("dealloc", layer_dealloc as *const c_void),
                ("frame", layer_frame as *const c_void),
                ("setFrame:", layer_set_frame as *const c_void),
                ("bounds", layer_bounds as *const c_void),
                ("setBounds:", layer_set_bounds as *const c_void),
                ("position", layer_position as *const c_void),
                ("setPosition:", layer_set_position as *const c_void),
                ("anchorPoint", layer_anchor_point as *const c_void),
                ("setAnchorPoint:", layer_set_anchor_point as *const c_void),
                ("isGeometryFlipped", layer_geometry_flipped as *const c_void),
                ("geometryFlipped", layer_geometry_flipped as *const c_void),
                ("contentsAreFlipped", layer_geometry_flipped as *const c_void),
                ("setGeometryFlipped:", layer_set_geometry_flipped as *const c_void),
                ("autoresizingMask", layer_autoresizing_mask as *const c_void),
                ("setAutoresizingMask:", layer_set_autoresizing_mask as *const c_void),
                ("zPosition", layer_z_position as *const c_void),
                ("setZPosition:", layer_set_z_position as *const c_void),
                ("setTransform:", layer_set_transform as *const c_void),
                ("transform", layer_transform as *const c_void),
                ("sublayerTransform", layer_sublayer_transform as *const c_void),
                ("affineTransform", layer_affine_transform as *const c_void),
                ("setSublayerTransform:", layer_set_sublayer_transform as *const c_void),
                ("setAffineTransform:", layer_set_affine_transform as *const c_void),
                ("opacity", layer_opacity as *const c_void),
                ("setOpacity:", layer_set_opacity as *const c_void),
                ("isHidden", layer_is_hidden as *const c_void),
                ("hidden", layer_is_hidden as *const c_void),
                ("setHidden:", layer_set_hidden as *const c_void),
                ("masksToBounds", layer_masks_to_bounds as *const c_void),
                ("setMasksToBounds:", layer_set_masks_to_bounds as *const c_void),
                ("cornerRadius", layer_corner_radius as *const c_void),
                ("setCornerRadius:", layer_set_corner_radius as *const c_void),
                ("borderWidth", layer_border_width as *const c_void),
                ("setBorderWidth:", layer_set_border_width as *const c_void),
                ("borderColor", layer_border_color as *const c_void),
                ("setBorderColor:", layer_set_border_color as *const c_void),
                ("backgroundColor", layer_background_color as *const c_void),
                ("setBackgroundColor:", layer_set_background_color as *const c_void),
                ("shadowOpacity", layer_shadow_opacity as *const c_void),
                ("setShadowOpacity:", layer_set_shadow_opacity as *const c_void),
                ("shadowRadius", layer_shadow_radius as *const c_void),
                ("setShadowRadius:", layer_set_shadow_radius as *const c_void),
                ("shadowColor", layer_shadow_color as *const c_void),
                ("setShadowColor:", layer_set_shadow_color as *const c_void),
                ("contents", layer_contents as *const c_void),
                ("setContents:", layer_set_contents as *const c_void),
                ("contentsScale", layer_contents_scale as *const c_void),
                ("setContentsScale:", layer_set_contents_scale as *const c_void),
                ("setName:", layer_set_name as *const c_void),
                ("delegate", layer_delegate as *const c_void),
                ("setDelegate:", layer_set_delegate as *const c_void),
                ("superlayer", layer_superlayer as *const c_void),
                ("addSublayer:", layer_add_sublayer as *const c_void),
                ("insertSublayer:atIndex:", layer_insert_sublayer_at as *const c_void),
                ("insertSublayer:above:", layer_insert_sublayer_above as *const c_void),
                ("insertSublayer:below:", layer_insert_sublayer_below as *const c_void),
                ("contentsRect", layer_contents_rect as *const c_void),
                ("setContentsRect:", layer_set_contents_rect as *const c_void),
                ("removeFromSuperlayer", layer_remove_from_superlayer as *const c_void),
                ("addAnimation:forKey:", layer_add_animation as *const c_void),
                ("animationForKey:", layer_animation_for_key as *const c_void),
                ("removeAnimationForKey:", layer_remove_animation as *const c_void),
                ("removeAllAnimations", layer_remove_all_animations as *const c_void),
                ("setNeedsDisplay", layer_set_needs_display as *const c_void),
                ("setNeedsLayout", layer_set_needs_layout as *const c_void),
                ("displayIfNeeded", layer_display_if_needed as *const c_void),
                ("layoutIfNeeded", layer_layout_if_needed as *const c_void),
                ("presentationLayer", layer_self_ret as *const c_void),
                ("modelLayer", layer_self_ret as *const c_void),
            ],
        );
        register_layer_props(ca_layer);

        let ca_metal_layer = reg_class(
            "CAMetalLayer",
            ca_layer,
            &[],
            &[
                ("device", metal_device as *const c_void),
                ("setDevice:", metal_set_device as *const c_void),
                ("pixelFormat", metal_pixel_format as *const c_void),
                ("setPixelFormat:", metal_set_pixel_format as *const c_void),
                ("framebufferOnly", metal_fb_only as *const c_void),
                ("setFramebufferOnly:", metal_set_fb_only as *const c_void),
                ("setDrawableSize:", metal_set_drawable_size as *const c_void),
                ("presentsWithTransaction", metal_presents_tx as *const c_void),
                ("colorspace", metal_colorspace as *const c_void),
                ("setColorspace:", metal_set_colorspace as *const c_void),
                ("allowsNextDrawableTimeout", metal_allows_timeout as *const c_void),
                ("setAllowsNextDrawableTimeout:", metal_set_allows_timeout as *const c_void),
                ("setPresentsWithTransaction:", metal_set_presents_tx as *const c_void),
                ("maximumDrawableCount", metal_max_drawables as *const c_void),
                ("setMaximumDrawableCount:", metal_set_max_drawables as *const c_void),
                ("displaySyncEnabled", metal_display_sync as *const c_void),
                ("setDisplaySyncEnabled:", metal_set_display_sync as *const c_void),
            ],
        );

        let ca_shape_layer = reg_class(
            "CAShapeLayer",
            ca_layer,
            &[],
            &[
                ("path", shape_path as *const c_void),
                ("setPath:", shape_set_path as *const c_void),
                ("fillColor", shape_fill_color as *const c_void),
                ("setFillColor:", shape_set_fill_color as *const c_void),
                ("strokeColor", shape_stroke_color as *const c_void),
                ("setStrokeColor:", shape_set_stroke_color as *const c_void),
                ("lineWidth", shape_line_width as *const c_void),
                ("setLineWidth:", shape_set_line_width as *const c_void),
                ("strokeStart", shape_stroke_start as *const c_void),
                ("setStrokeStart:", shape_set_stroke_start as *const c_void),
                ("strokeEnd", shape_stroke_end as *const c_void),
                ("setStrokeEnd:", shape_set_stroke_end as *const c_void),
                ("setLineCap:", shape_set_line_cap as *const c_void),
                ("setLineJoin:", shape_set_line_join as *const c_void),
                ("setFillRule:", shape_set_fill_rule as *const c_void),
            ],
        );

        let ca_gradient_layer = reg_class(
            "CAGradientLayer",
            ca_layer,
            &[],
            &[
                ("colors", grad_colors as *const c_void),
                ("setColors:", grad_set_colors as *const c_void),
                ("locations", grad_locations as *const c_void),
                ("setLocations:", grad_set_locations as *const c_void),
                ("setStartPoint:", grad_set_start_point as *const c_void),
                ("setEndPoint:", grad_set_end_point as *const c_void),
                ("setType:", grad_set_type as *const c_void),
            ],
        );

        let ca_text_layer = reg_class(
            "CATextLayer",
            ca_layer,
            &[],
            &[
                ("string", text_string as *const c_void),
                ("setString:", text_set_string as *const c_void),
                ("font", text_font as *const c_void),
                ("setFont:", text_set_font as *const c_void),
                ("fontSize", text_font_size as *const c_void),
                ("setFontSize:", text_set_font_size as *const c_void),
                ("foregroundColor", text_fg_color as *const c_void),
                ("setForegroundColor:", text_set_fg_color as *const c_void),
                ("isWrapped", text_is_wrapped as *const c_void),
                ("setWrapped:", text_set_wrapped as *const c_void),
                ("setAlignmentMode:", text_set_alignment as *const c_void),
                ("setTruncationMode:", text_set_truncation as *const c_void),
            ],
        );

        let ca_transform_layer = reg_class("CATransformLayer", ca_layer, &[], &[]);

        let ca_animation = reg_class(
            "CAAnimation",
            root,
            &[("animation", anim_class_animation as *const c_void)],
            &[
                ("init", anim_init as *const c_void),
                ("dealloc", anim_dealloc as *const c_void),
                ("duration", anim_duration as *const c_void),
                ("setDuration:", anim_set_duration as *const c_void),
                ("beginTime", anim_begin_time as *const c_void),
                ("setBeginTime:", anim_set_begin_time as *const c_void),
                ("speed", anim_speed as *const c_void),
                ("setSpeed:", anim_set_speed as *const c_void),
                ("repeatCount", anim_repeat_count as *const c_void),
                ("setRepeatCount:", anim_set_repeat_count as *const c_void),
                ("autoreverses", anim_autoreverses as *const c_void),
                ("setAutoreverses:", anim_set_autoreverses as *const c_void),
                ("setFillMode:", anim_set_fill_mode as *const c_void),
                ("isRemovedOnCompletion", anim_is_removed as *const c_void),
                ("setRemovedOnCompletion:", anim_set_removed as *const c_void),
                ("setTimingFunction:", anim_set_timing_fn as *const c_void),
                ("setDelegate:", anim_set_delegate as *const c_void),
                ("delegate", held::<0> as *const c_void),
                ("timingFunction", held::<1> as *const c_void),
                ("fillMode", anim_words::<0> as *const c_void),
            ],
        );

        let ca_property_animation = reg_class(
            "CAPropertyAnimation",
            ca_animation,
            &[("animationWithKeyPath:", anim_with_key_path as *const c_void)],
            &[("setKeyPath:", prop_set_key_path as *const c_void), ("keyPath", anim_words::<1> as *const c_void)],
        );

        let ca_basic_animation = reg_class(
            "CABasicAnimation",
            ca_property_animation,
            &[("animationWithKeyPath:", anim_with_key_path as *const c_void)],
            &[
                ("fromValue", basic_from as *const c_void),
                ("setFromValue:", basic_set_from as *const c_void),
                ("toValue", basic_to as *const c_void),
                ("setToValue:", basic_set_to as *const c_void),
                ("setByValue:", basic_set_by as *const c_void),
                ("byValue", held::<6> as *const c_void),
            ],
        );

        let ca_spring_animation = reg_class(
            "CASpringAnimation",
            ca_basic_animation,
            &[("animationWithKeyPath:", anim_with_key_path as *const c_void)],
            &[
                ("mass", spring_mass as *const c_void),
                ("setMass:", spring_set_mass as *const c_void),
                ("stiffness", spring_stiffness as *const c_void),
                ("setStiffness:", spring_set_stiffness as *const c_void),
                ("damping", spring_damping as *const c_void),
                ("setDamping:", spring_set_damping as *const c_void),
                ("initialVelocity", spring_velocity as *const c_void),
                ("setInitialVelocity:", spring_set_velocity as *const c_void),
                ("settlingDuration", spring_settling_duration as *const c_void),
            ],
        );

        let ca_keyframe_animation = reg_class(
            "CAKeyframeAnimation",
            ca_property_animation,
            &[("animationWithKeyPath:", anim_with_key_path as *const c_void)],
            &[
                ("setValues:", kf_set_values as *const c_void),
                ("setKeyTimes:", kf_set_key_times as *const c_void),
                ("setTimingFunctions:", kf_set_timing_fns as *const c_void),
                ("setPath:", kf_set_path as *const c_void),
                ("setCalculationMode:", kf_set_calc_mode as *const c_void),
                ("values", held::<2> as *const c_void),
                ("keyTimes", held::<5> as *const c_void),
                ("timingFunctions", held::<3> as *const c_void),
                ("path", kf_path as *const c_void),
                ("calculationMode", anim_words::<2> as *const c_void),
            ],
        );

        let ca_animation_group = reg_class(
            "CAAnimationGroup",
            ca_animation,
            &[],
            &[("setAnimations:", grp_set_animations as *const c_void), ("animations", held::<4> as *const c_void)],
        );

        let ca_transaction = reg_class(
            "CATransaction",
            std::ptr::null(),
            &[
                ("begin", tx_begin as *const c_void),
                ("commit", tx_commit as *const c_void),
                ("flush", tx_flush as *const c_void),
                ("animationDuration", tx_duration as *const c_void),
                ("setAnimationDuration:", tx_set_duration as *const c_void),
                ("disableActions", tx_disable_actions as *const c_void),
                ("setDisableActions:", tx_set_disable_actions as *const c_void),
                ("setAnimationTimingFunction:", tx_set_timing_fn as *const c_void),
                ("animationTimingFunction", tx_timing_fn as *const c_void),
                ("completionBlock", tx_completion_block as *const c_void),
                ("setCompletionBlock:", tx_set_completion_block as *const c_void),
                ("addCommitHandler:forPhase:", tx_add_commit_handler as *const c_void),
            ],
            &[],
        );

        let ca_media_timing_function = reg_class(
            "CAMediaTimingFunction",
            std::ptr::null(),
            &[
                ("functionWithName:", tf_with_name as *const c_void),
                ("functionWithControlPoints::::", tf_with_control_points as *const c_void),
            ],
            &[
                ("initWithControlPoints::::", tf_init_control_points as *const c_void),
                ("getControlPointAtIndex:values:", tf_get_control_point as *const c_void),
                ("dealloc", tf_dealloc as *const c_void),
            ],
        );

        let all = QuartzCoreClasses {
            ca_layer,
            ca_metal_layer,
            ca_shape_layer,
            ca_gradient_layer,
            ca_text_layer,
            ca_transform_layer,
            ca_animation,
            ca_property_animation,
            ca_basic_animation,
            ca_spring_animation,
            ca_keyframe_animation,
            ca_animation_group,
            ca_transaction,
            ca_media_timing_function,
        };
        crate::ca_more::register(&all);
        all
    })
}

pub fn register_symbols(syms: &mut HashMap<&'static str, usize>) {
    let c = init_quartzcore_classes();
    let pairs: &[(&'static str, &'static str, *const ObjcClass)] = &[
        ("_OBJC_CLASS_$_CALayer", "_OBJC_METACLASS_$_CALayer", c.ca_layer),
        ("_OBJC_CLASS_$_CAMetalLayer", "_OBJC_METACLASS_$_CAMetalLayer", c.ca_metal_layer),
        ("_OBJC_CLASS_$_CAShapeLayer", "_OBJC_METACLASS_$_CAShapeLayer", c.ca_shape_layer),
        ("_OBJC_CLASS_$_CAGradientLayer", "_OBJC_METACLASS_$_CAGradientLayer", c.ca_gradient_layer),
        ("_OBJC_CLASS_$_CATextLayer", "_OBJC_METACLASS_$_CATextLayer", c.ca_text_layer),
        ("_OBJC_CLASS_$_CATransformLayer", "_OBJC_METACLASS_$_CATransformLayer", c.ca_transform_layer),
        ("_OBJC_CLASS_$_CAAnimation", "_OBJC_METACLASS_$_CAAnimation", c.ca_animation),
        ("_OBJC_CLASS_$_CAPropertyAnimation", "_OBJC_METACLASS_$_CAPropertyAnimation", c.ca_property_animation),
        ("_OBJC_CLASS_$_CABasicAnimation", "_OBJC_METACLASS_$_CABasicAnimation", c.ca_basic_animation),
        ("_OBJC_CLASS_$_CASpringAnimation", "_OBJC_METACLASS_$_CASpringAnimation", c.ca_spring_animation),
        ("_OBJC_CLASS_$_CAKeyframeAnimation", "_OBJC_METACLASS_$_CAKeyframeAnimation", c.ca_keyframe_animation),
        ("_OBJC_CLASS_$_CAAnimationGroup", "_OBJC_METACLASS_$_CAAnimationGroup", c.ca_animation_group),
        ("_OBJC_CLASS_$_CATransaction", "_OBJC_METACLASS_$_CATransaction", c.ca_transaction),
        ("_OBJC_CLASS_$_CAMediaTimingFunction", "_OBJC_METACLASS_$_CAMediaTimingFunction", c.ca_media_timing_function),
    ];
    for &(cls_sym, meta_sym, ptr) in pairs {
        syms.insert(cls_sym, ptr as usize);
        syms.insert(meta_sym, object_getClass(ptr as *const c_void) as usize);
    }
    for (name, cls_sym, meta_sym) in [
        (c"CAReplicatorLayer", "_OBJC_CLASS_$_CAReplicatorLayer", "_OBJC_METACLASS_$_CAReplicatorLayer"),
        (c"CAScrollLayer", "_OBJC_CLASS_$_CAScrollLayer", "_OBJC_METACLASS_$_CAScrollLayer"),
        (c"CATiledLayer", "_OBJC_CLASS_$_CATiledLayer", "_OBJC_METACLASS_$_CATiledLayer"),
    ] {
        let ptr = objc_getClass(name.as_ptr());
        syms.insert(cls_sym, ptr as usize);
        syms.insert(meta_sym, object_getClass(ptr as *const c_void) as usize);
    }
}

#[cfg(test)]
mod extent_tests {
    use super::*;

    #[test]
    fn a_clipped_tile_sets_the_scale_but_not_the_size() {
        let cls = init_quartzcore_classes().ca_layer as *mut c_void;
        let [root, clip, tile] = [0; 3].map(|_| objc_msgSend(cls, intern_sel("layer"), 0, 0, 0, 0));
        objc_msgSend(root, intern_sel("addSublayer:"), clip as usize, 0, 0, 0);
        objc_msgSend(clip, intern_sel("addSublayer:"), tile as usize, 0, 0, 0);
        {
            let mut st = store().lock().unwrap();
            let l = st.layers.entry(clip as usize).or_default();
            (l.frame, l.bounds, l.masks_to_bounds) = (CGRect::new(0.0, 0.0, 80.0, 60.0), CGRect::new(0.0, 0.0, 80.0, 60.0), true);
            let l = st.layers.entry(tile as usize).or_default();
            (l.frame, l.bounds, l.contents_scale) = (CGRect::new(0.0, 0.0, 200.0, 200.0), CGRect::new(0.0, 0.0, 200.0, 200.0), 2.0);
        }
        assert_eq!(layer_tree_extent(root), (80.0, 60.0, 2.0));
    }
}

#[cfg(test)]
#[cfg(target_arch = "x86_64")]
mod transform_tests {
    use super::*;

    /// Sent the way an app's compiled code sends them: matrices by value.
    #[test]
    fn matrices_arrive_by_value() {
        let layer = objc_msgSend(init_quartzcore_classes().ca_layer as *mut c_void, intern_sel("layer"), 0, 0, 0, 0);
        type Set3D = extern "C" fn(*mut c_void, *const c_char, CATransform3D);
        type SetAffine = extern "C" fn(*mut c_void, *const c_char, CGAffineTransform);
        let send = obuntu_abi_objc::dispatch::objc_msgSend_x64_trampoline as *const c_void;
        let set3d: Set3D = unsafe { std::mem::transmute(send) };
        let set_affine: SetAffine = unsafe { std::mem::transmute(send) };
        let moved = crate::ca_transform::CATransform3DMakeTranslation(134.0, 306.0, 0.0);
        set3d(layer, intern_sel("setTransform:"), moved);
        assert_eq!(layer_transform(layer, std::ptr::null()), moved);
        set3d(layer, intern_sel("setSublayerTransform:"), moved);
        assert_eq!(layer_sublayer_transform(layer, std::ptr::null()), moved);
        let m = CGAffineTransform { a: 2.0, b: 0.0, c: 0.0, d: 3.0, tx: 4.0, ty: 5.0 };
        set_affine(layer, intern_sel("setAffineTransform:"), m);
        assert_eq!(layer_affine_transform(layer, std::ptr::null()), m);
    }
}
