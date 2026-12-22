//! Off-screen compositor. The Vulkan path blends one layer per dispatch into a
//! storage buffer; the CPU path uses the same list when no device is present.

#![allow(dead_code)]

use super::anim;
use super::layer::{self, Kind};
use crate::frameworks::metal::spirv;
use crate::frameworks::metal::vk;

#[repr(C)]
pub struct RenderTarget {
    pub width: u32,
    pub height: u32,
    /// Pixels per point: the window's backing scale. Layer geometry is in points.
    pub scale: f64,
    /// Bytes from one row to the next. Zero means `width * 4`.
    pub stride: u32,
    /// RGBA8, top row first. Null if the caller only wants the Vulkan image filled.
    pub pixels: *mut u8,
    /// Optional VkImage on this process's Metal device. Left in TRANSFER_DST layout.
    pub vk_image: u64,
    /// Current layout of `vk_image`. Zero is UNDEFINED.
    pub vk_old_layout: u32,
}

struct Draw {
    x: i32,
    y: i32,
    w: u32,
    h: u32,
    color: [f32; 4],
    radius: f32,
    tex: Option<Vec<u8>>,
    tw: u32,
    th: u32,
    u0: f32,
    v0: f32,
    u1: f32,
    v1: f32,
    flip_y: bool,
    opacity: f32,
}

pub fn tree_bounds(root: u64) -> (u32, u32) {
    let mut draws = Vec::new();
    collect_bounds(root, 0.0, 0.0, 1.0, 1.0, None, &mut draws, 0);
    let mut max_x = 0i32;
    let mut max_y = 0i32;
    for (x, y, w, h) in draws {
        if w > 0 && h > 0 {
            max_x = max_x.max(x + w as i32);
            max_y = max_y.max(y + h as i32);
        }
    }
    (max_x.max(0) as u32, max_y.max(0) as u32)
}

fn collect_bounds(
    id: u64,
    ox: f64,
    oy: f64,
    sx: f64,
    sy: f64,
    clip: Option<[i32; 4]>,
    out: &mut Vec<(i32, i32, u32, u32)>,
    depth: usize,
) {
    if depth > 64 {
        return;
    }
    let Some(l) = layer::get(id) else { return };
    if l.hidden || l.opacity <= 0.001 {
        return;
    }
    let (x, y, w, h, csx, csy, child_ox, child_oy) = layer_geom(&l, ox, oy, sx, sy);
    let (cx, cy, cw, ch) = clip_rect(x, y, w, h, clip);
    if cw > 0 && ch > 0 && (l.contents != 0 || l.drawable != 0 || l.bg[3] > 0.004 || l.masks) {
        out.push((cx, cy, cw, ch));
    }
    let next_clip = if l.masks && w > 0 && h > 0 {
        Some([cx, cy, cw as i32, ch as i32])
    } else {
        clip
    };
    for &k in &l.kids {
        collect_bounds(k, child_ox, child_oy, csx, csy, next_clip, out, depth + 1);
    }
}

fn transform_scale_xy(t: &layer::CATransform3D) -> (f64, f64) {
    // Uninitialized zero matrix (m44 == 0) defaults to identity scale (1, 1).
    if t.m44.abs() <= 1e-6 {
        return (1.0, 1.0);
    }
    // Preserve sign along axis for flips (e.g. m22 = -1), support 90°/arbitrary
    // rotations (m12/m21 non-zero), and honor true scale(0) (m11=0, m12=0 -> 0.0).
    let sx = if t.m12.abs() > 1e-6 {
        (t.m11 * t.m11 + t.m12 * t.m12).sqrt()
    } else {
        t.m11
    };
    let sy = if t.m21.abs() > 1e-6 {
        (t.m21 * t.m21 + t.m22 * t.m22).sqrt()
    } else {
        t.m22
    };
    (sx, sy)
}

fn layer_geom(l: &layer::Layer, ox: f64, oy: f64, sx: f64, sy: f64) -> (i32, i32, u32, u32, f64, f64, f64, f64) {
    let (lx, ly) = transform_scale_xy(&l.transform);
    let nsx = sx * lx;
    let nsy = sy * ly;
    // Anchor point in parent coordinates (with transform translation).
    let px = ox + (l.position.x + l.transform.m41) * sx;
    let py = oy + (l.position.y + l.transform.m42) * sy;
    let bw = l.bounds.size.width;
    let bh = l.bounds.size.height;
    let x0 = px - l.anchor.x * bw * nsx;
    let y0 = py - l.anchor.y * bh * nsy;
    let x1 = x0 + bw * nsx;
    let y1 = y0 + bh * nsy;
    let min_x = x0.min(x1);
    let min_y = y0.min(y1);
    let w = (x1 - x0).abs().round().max(0.0) as u32;
    let h = (y1 - y0).abs().round().max(0.0) as u32;
    let (sub_sx, sub_sy) = transform_scale_xy(&l.sublayer_transform);
    let csx = nsx * sub_sx;
    let csy = nsy * sub_sy;
    let child_ox = px - (l.bounds.origin.x + l.anchor.x * bw) * csx + l.sublayer_transform.m41 * nsx;
    let child_oy = py - (l.bounds.origin.y + l.anchor.y * bh) * csy + l.sublayer_transform.m42 * nsy;
    (min_x.round() as i32, min_y.round() as i32, w, h, csx, csy, child_ox, child_oy)
}

/// Apply CoreAnimation `contentsGravity` to compute the destination rect and UV
/// coordinates for a texture of pixel dimensions `(tw, th)` placed inside layer
/// rect `(x, y, w, h)` at `contentsScale = scale`.
#[allow(clippy::too_many_arguments)]
fn apply_contents_gravity(
    gravity: &str,
    x: i32,
    y: i32,
    w: u32,
    h: u32,
    tw: u32,
    th: u32,
    scale: f64,
    u0: f32,
    v0: f32,
    u1: f32,
    v1: f32,
) -> (i32, i32, u32, u32, f32, f32, f32, f32) {
    if gravity.is_empty() || gravity == "resize" || tw == 0 || th == 0 || w == 0 || h == 0 {
        return (x, y, w, h, u0, v0, u1, v1);
    }
    let eff_tw = ((tw as f64) * (u1 - u0).abs().max(1e-4) as f64).max(1.0);
    let eff_th = ((th as f64) * (v1 - v0).abs().max(1e-4) as f64).max(1.0);
    let wf = w as f64;
    let hf = h as f64;
    match gravity {
        "resizeAspect" => {
            let s = (wf / eff_tw).min(hf / eff_th);
            let nw = (eff_tw * s).round().max(1.0) as u32;
            let nh = (eff_th * s).round().max(1.0) as u32;
            let nx = x + ((w as i32 - nw as i32) / 2);
            let ny = y + ((h as i32 - nh as i32) / 2);
            (nx, ny, nw, nh, u0, v0, u1, v1)
        }
        "resizeAspectFill" => {
            let s = (wf / eff_tw).max(hf / eff_th);
            let drawn_w = eff_tw * s;
            let drawn_h = eff_th * s;
            let crop_x = ((drawn_w - wf) / (2.0 * drawn_w)).clamp(0.0, 0.499) as f32;
            let crop_y = ((drawn_h - hf) / (2.0 * drawn_h)).clamp(0.0, 0.499) as f32;
            let du = u1 - u0;
            let dv = v1 - v0;
            (x, y, w, h, u0 + du * crop_x, v0 + dv * crop_y, u1 - du * crop_x, v1 - dv * crop_y)
        }
        _ => {
            let s = scale.max(1.0);
            let nw = (eff_tw / s).round().max(1.0) as u32;
            let nh = (eff_th / s).round().max(1.0) as u32;
            let dx_center = (w as i32 - nw as i32) / 2;
            let dy_center = (h as i32 - nh as i32) / 2;
            let dx_right = w as i32 - nw as i32;
            let dy_bottom = h as i32 - nh as i32;
            let (nx, ny) = match gravity {
                "center" => (x + dx_center, y + dy_center),
                "top" => (x + dx_center, y),
                "bottom" => (x + dx_center, y + dy_bottom),
                "left" => (x, y + dy_center),
                "right" => (x + dx_right, y + dy_center),
                "topLeft" => (x, y),
                "topRight" => (x + dx_right, y),
                "bottomLeft" => (x, y + dy_bottom),
                "bottomRight" => (x + dx_right, y + dy_bottom),
                _ => return (x, y, w, h, u0, v0, u1, v1),
            };
            (nx, ny, nw, nh, u0, v0, u1, v1)
        }
    }
}

pub fn render_to(root: u64, target: &RenderTarget) -> bool {
    if target.vk_image == 0 && !target.pixels.is_null() && target.width > 0 && target.height > 0 {
        let stride = if target.stride == 0 { target.width * 4 } else { target.stride } as usize;
        let total = stride.saturating_mul(target.height as usize);
        let dst = unsafe { std::slice::from_raw_parts_mut(target.pixels, total) };
        composite_into(root, target.width, target.height, target.scale, dst, stride);
        return false;
    }
    let (px, gpu) = composite(root, target.width, target.height, target.scale);
    if !target.pixels.is_null() && target.width > 0 && target.height > 0 {
        let stride = if target.stride == 0 { target.width * 4 } else { target.stride };
        for y in 0..target.height as usize {
            let n = (target.width as usize) * 4;
            unsafe {
                std::ptr::copy_nonoverlapping(px.as_ptr().add(y * n), target.pixels.add(y * stride as usize), n);
            }
        }
    }
    if target.vk_image != 0 {
        if let Some(g) = vk::gpu() {
            if let Ok(buf) = g.buffer(px.len(), 0x20) {
                unsafe { std::ptr::copy_nonoverlapping(px.as_ptr(), buf.ptr, px.len()) };
                let _ = g.copy_buffer_to_image(buf.buffer, target.vk_image, target.width, target.height, target.vk_old_layout);
            }
        }
    }
    gpu
}

enum FastTex {
    None,
    RemoteShm { cid: u32, slot: usize },
    IoSurface { cf_obj: *const std::ffi::c_void, ptr: *const u8, len: usize, w: u32, h: u32, bpr: usize, is_bgra: bool },
    IoSurfaceYuv {
        cf_obj: *const std::ffi::c_void,
        ptr: *const u8,
        len: usize,
        w: u32,
        h: u32,
        format: u32,
        y_off: usize,
        y_bpr: usize,
        u_off: usize,
        u_bpr: usize,
        v_off: usize,
        v_bpr: usize,
    },
    Owned { px: Vec<u8>, w: u32, h: u32 },
    Shared { px: std::sync::Arc<Vec<u8>>, w: u32, h: u32 },
}

impl Drop for FastTex {
    fn drop(&mut self) {
        match self {
            FastTex::IoSurface { cf_obj, .. } | FastTex::IoSurfaceYuv { cf_obj, .. } => {
                if !cf_obj.is_null() {
                    crate::frameworks::corefoundation::cf::release(*cf_obj);
                    *cf_obj = std::ptr::null();
                }
            }
            _ => {}
        }
    }
}

#[derive(Clone, PartialEq, Eq)]
struct DrawKey {
    layer_id: u64,
    x: i32,
    y: i32,
    w: u32,
    h: u32,
    color_bits: [u32; 4],
    radius_bits: u32,
    opacity_bits: u32,
    u0_bits: u32,
    v0_bits: u32,
    u1_bits: u32,
    v1_bits: u32,
    flip_y: bool,
    opaque: bool,
    tex_kind: u8,
    tex_id: u64,
    tex_gen: u64,
}

struct FastDraw {
    key: DrawKey,
    x: i32,
    y: i32,
    w: u32,
    h: u32,
    color: [f32; 4],
    radius: f32,
    tex: FastTex,
    tw: u32,
    th: u32,
    u0: f32,
    v0: f32,
    u1: f32,
    v1: f32,
    flip_y: bool,
    opaque: bool,
    opacity: f32,
    remote_dirty: Option<[u32; 4]>,
}

fn hash_baked(l: &layer::Layer) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    let mix = |h: &mut u64, v: u64| {
        *h ^= v;
        *h = h.wrapping_mul(0x100000001b3);
    };
    mix(&mut h, l.kind as u64);
    for &b in l.text.as_bytes() {
        mix(&mut h, b as u64);
    }
    for &c in &l.fg {
        mix(&mut h, c.to_bits());
    }
    for col in &l.colors {
        for &c in col {
            mix(&mut h, c.to_bits());
        }
    }
    for &loc in &l.locations {
        mix(&mut h, loc.to_bits());
    }
    h
}

fn collect_fast(
    id: u64,
    ox: f64,
    oy: f64,
    sx: f64,
    sy: f64,
    parent_opacity: f64,
    clip: Option<[i32; 4]>,
    out: &mut Vec<FastDraw>,
    depth: usize,
) {
    if depth > 64 {
        return;
    }
    let Some(l) = layer::get(id) else { return };
    if l.hidden {
        return;
    }
    let now = anim::media_time();
    let opacity = (parent_opacity * anim::presentation(id, "opacity", l.opacity, now)).clamp(0.0, 1.0);
    if opacity <= 0.001 {
        return;
    }
    let (x, y, mut w, mut h, csx, csy, child_ox, child_oy) = layer_geom(&l, ox, oy, sx, sy);
    let radius = (anim::presentation(id, "cornerRadius", l.corner, now).max(0.0) * csx.abs()) as f32;
    let mut color = match l.kind {
        Kind::Shape if l.fill[3] > 0.0 => l.fill,
        Kind::Text => l.bg,
        _ => l.bg,
    };
    color[3] *= opacity;
    let baked = bake(id, &l, w, h, opacity);
    let (tex, tw, th, baked_opacity, tex_kind, tex_id, tex_gen, remote_dirty) = if l.kind == Kind::Host && l.context_id != 0 {
        if let Some(hosted_root) = layer::hosted_layer(l.context_id) {
            let next_clip = if l.masks && w > 0 && h > 0 { Some(clip_rect_arr(clip, x, y, w, h)) } else { clip };
            collect_fast(hosted_root, x as f64, y as f64, csx, csy, opacity, next_clip, out, depth + 1);
            (FastTex::None, 0, 0, false, 0u8, 0u64, 0u64, None)
        } else {
            // Inform the remote GPU process of our current host viewport dimensions
            // so it never composites off-screen scrolled tiles (e.g. 2805x2160) for a 1900x1134 window.
            let vw = if w > 0 { w } else { clip.map(|c| c[2].max(0) as u32).unwrap_or(0) };
            let vh = if h > 0 { h } else { clip.map(|c| c[3].max(0) as u32).unwrap_or(0) };
            if vw > 0 && vh > 0 {
                layer::set_remote_host_size(l.context_id, vw, vh);
            }
            if let Some((rseq, rslot, rw, rh, rdirty)) = layer::with_remote_context_slot(l.context_id, |seq, slot, rw, rh, dirty, _| (seq, slot, rw, rh, dirty)) {
                // CALayerHost renders its remote context 1:1 without stretching/squishing!
                w = rw;
                h = rh;
                (FastTex::RemoteShm { cid: l.context_id, slot: rslot }, rw, rh, false, 2u8, l.context_id as u64, rseq as u64, Some(rdirty))
            } else {
                (FastTex::None, 0, 0, false, 0u8, 0u64, 0u64, None)
            }
        }
    } else if let Some((tw, th, px)) = baked {
        (FastTex::Owned { px, w: tw, h: th }, tw, th, true, 5u8, id, hash_baked(&l), None)
    } else if l.contents != 0 {
        crate::frameworks::metal::obj::ensure_iosurface_synced(l.contents);
        if let Some(s) = crate::frameworks::iokit::bytes_of(l.contents as _) {
            if !s.ptr.is_null() && s.width > 0 && s.height > 0 && s.len > 0 {
                let sw = s.width as u32;
                let sh = s.height as u32;
                let surf_gen = ((sw as u64) << 48) ^ ((sh as u64) << 32) ^ (s.seed as u64);
                if w == 0 { w = sw; }
                if h == 0 { h = sh; }
                if matches!(s.format, 0x34323076 | 0x34323066 | 0x78343230 | 0x78663230 | 0x70343230 | 0x79343230 | 0x66343230) {
                    // Direct zero-alloc NV12 ('420v'/'420f'), 10-bit P010 ('x420'/'xf20'/'p420'),
                    // and I420 ('y420'/'f420') sampling in blit_yuv_fast.
                    let cf_obj = l.contents as *const std::ffi::c_void;
                    crate::frameworks::corefoundation::cf::retain(cf_obj);
                    let is_p010 = matches!(s.format, 0x78343230 | 0x78663230 | 0x70343230);
                    let (y_off, y_bpr, u_off, u_bpr, v_off, v_bpr) = if s.format == 0x79343230 || s.format == 0x66343230 {
                        let y_off = if s.plane_count >= 3 { s.plane_offsets[0] } else { 0 };
                        let y_bpr = if s.plane_count >= 3 && s.plane_bprs[0] > 0 { s.plane_bprs[0] } else { s.bpr.max(s.width) };
                        let cw = (s.width + 1) / 2;
                        let ch = (s.height + 1) / 2;
                        let u_off = if s.plane_count >= 3 { s.plane_offsets[1] } else { y_bpr.saturating_mul(s.height) };
                        let u_bpr = if s.plane_count >= 3 && s.plane_bprs[1] > 0 { s.plane_bprs[1] } else { cw };
                        let v_off = if s.plane_count >= 3 { s.plane_offsets[2] } else { u_off + u_bpr.saturating_mul(ch) };
                        let v_bpr = if s.plane_count >= 3 && s.plane_bprs[2] > 0 { s.plane_bprs[2] } else { cw };
                        (y_off, y_bpr, u_off, u_bpr, v_off, v_bpr)
                    } else if is_p010 {
                        let y_off = if s.plane_count >= 2 { s.plane_offsets[0] } else { 0 };
                        let y_bpr = if s.plane_count >= 2 && s.plane_bprs[0] > 0 { s.plane_bprs[0] } else { s.bpr.max(s.width * 2) };
                        let uv_off = if s.plane_count >= 2 { s.plane_offsets[1] } else { (y_bpr.saturating_mul(s.height) + 63) & !63 };
                        let uv_bpr = if s.plane_count >= 2 && s.plane_bprs[1] > 0 { s.plane_bprs[1] } else { ((s.width + 1) / 2) * 4 };
                        (y_off, y_bpr, uv_off, uv_bpr, 0, 0)
                    } else {
                        let y_off = if s.plane_count >= 2 { s.plane_offsets[0] } else { 0 };
                        let y_bpr = if s.plane_count >= 2 && s.plane_bprs[0] > 0 { s.plane_bprs[0] } else { s.bpr.max(s.width) };
                        let uv_off = if s.plane_count >= 2 { s.plane_offsets[1] } else { y_bpr.saturating_mul(s.height) };
                        let uv_bpr = if s.plane_count >= 2 && s.plane_bprs[1] > 0 { s.plane_bprs[1] } else { (s.width + 1) & !1 };
                        (y_off, y_bpr, uv_off, uv_bpr, 0, 0)
                    };
                    (
                        FastTex::IoSurfaceYuv {
                            cf_obj,
                            ptr: s.ptr,
                            len: s.len,
                            w: sw,
                            h: sh,
                            format: s.format,
                            y_off,
                            y_bpr,
                            u_off,
                            u_bpr,
                            v_off,
                            v_bpr,
                        },
                        sw,
                        sh,
                        false,
                        1u8,
                        l.contents,
                        surf_gen,
                        None,
                    )
                } else if s.format == 0x32767579 || s.format == 0x79757673 {
                    // 4:2:2 packed ('2vuy' = U0 Y0 V0 Y1, 'yuvs' = Y0 U0 Y1 V0) -> RGBA8 cached by seed.
                    use std::sync::{Arc, Mutex, OnceLock};
                    static YUV422_CACHE: OnceLock<Mutex<Vec<(u64, u32, u32, u32, Arc<Vec<u8>>)>>> = OnceLock::new();
                    let cache = YUV422_CACHE.get_or_init(|| Mutex::new(Vec::new()));
                    let cached = cache
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .iter()
                        .find(|(id, seed, cw, ch, _)| *id == l.contents && *seed == s.seed && *cw == sw && *ch == sh)
                        .map(|(_, _, _, _, px)| Arc::clone(px));
                    let rgba_arc = if let Some(px) = cached {
                        px
                    } else {
                        let src = unsafe { std::slice::from_raw_parts(s.ptr, s.len) };
                        let mut rgba = vec![255u8; (s.width * s.height) * 4];
                        let row_bytes = s.width * 4;
                        let is_uyvy = s.format == 0x32767579;
                        let bpr = s.bpr.max(s.width * 2);
                        for py in 0..s.height {
                            let row = py * bpr;
                            if row + s.width * 2 > src.len() { break; }
                            let dst = py * row_bytes;
                            let mut px = 0usize;
                            while px + 1 < s.width {
                                let p = row + px * 2;
                                let (y0, u, y1, v) = if is_uyvy {
                                    (src[p + 1] as i32, src[p] as i32 - 128, src[p + 3] as i32, src[p + 2] as i32 - 128)
                                } else {
                                    (src[p] as i32, src[p + 1] as i32 - 128, src[p + 2] as i32, src[p + 3] as i32 - 128)
                                };
                                let (r_off, g_off, b_off) = (459 * v + 128, -55 * u - 136 * v + 128, 541 * u + 128);
                                for (i, yv) in [(0, y0), (1, y1)] {
                                    let c = (yv - 16).max(0) * 298;
                                    let o = dst + (px + i) * 4;
                                    rgba[o] = ((c + r_off) >> 8).clamp(0, 255) as u8;
                                    rgba[o + 1] = ((c + g_off) >> 8).clamp(0, 255) as u8;
                                    rgba[o + 2] = ((c + b_off) >> 8).clamp(0, 255) as u8;
                                    rgba[o + 3] = 255;
                                }
                                px += 2;
                            }
                        }
                        let arc = Arc::new(rgba);
                        let mut g = cache.lock().unwrap_or_else(|e| e.into_inner());
                        g.retain(|(id, _, _, _, _)| *id != l.contents);
                        if g.len() >= 4 {
                            g.remove(0);
                        }
                        g.push((l.contents, s.seed, sw, sh, Arc::clone(&arc)));
                        arc
                    };
                    (FastTex::Shared { px: rgba_arc, w: sw, h: sh }, sw, sh, false, 1u8, l.contents, surf_gen, None)
                } else {
                    let cf_obj = l.contents as *const std::ffi::c_void;
                    crate::frameworks::corefoundation::cf::retain(cf_obj);
                    (FastTex::IoSurface { cf_obj, ptr: s.ptr, len: s.len, w: sw, h: sh, bpr: s.bpr, is_bgra: s.format == 0x42475241 }, sw, sh, false, 1u8, l.contents, surf_gen, None)
                }
            } else {
                (FastTex::None, 0, 0, false, 0u8, 0u64, 0u64, None)
            }
        } else if let Some((tw, th, px)) = layer::contents_rgba(id) {
            if w == 0 { w = tw; }
            if h == 0 { h = th; }
            (FastTex::Owned { px, w: tw, h: th }, tw, th, false, 4u8, l.contents, ((tw as u64) << 32) | (th as u64), None)
        } else {
            (FastTex::None, 0, 0, false, 0u8, 0u64, 0u64, None)
        }
    } else if l.drawable != 0 {
        if let Some((tw, th, px)) = layer::contents_rgba(id) {
            if w == 0 { w = tw; }
            if h == 0 { h = th; }
            (FastTex::Owned { px, w: tw, h: th }, tw, th, false, 3u8, l.drawable, l.drawable_gen, None)
        } else {
            (FastTex::None, 0, 0, false, 0u8, 0u64, 0u64, None)
        }
    } else {
        (FastTex::None, 0, 0, false, 0u8, 0u64, 0u64, None)
    };
    let has_tex = !matches!(tex, FastTex::None);
    let draw_opacity = if baked_opacity { 1.0 } else { opacity as f32 };
    if w > 0 && h > 0 && (color[3] > 0.004 || has_tex) {
        let cr = l.contents_rect;
        let base_u0 = cr.origin.x as f32;
        let base_v0 = cr.origin.y as f32;
        let base_u1 = (cr.origin.x + cr.size.width) as f32;
        let base_v1 = (cr.origin.y + cr.size.height) as f32;
        let (dx, dy, dw, dh, gu0, gv0, gu1, gv1) = if has_tex && !baked_opacity && !matches!(tex, FastTex::RemoteShm { .. }) {
            let is_iosurface = matches!(tex, FastTex::IoSurface { .. } | FastTex::IoSurfaceYuv { .. } | FastTex::Shared { .. });
            if is_iosurface && !matches!(l.gravity.as_str(), "resizeAspect" | "resizeAspectFill") {
                // Chromium / Metal IOSurface tiles map to the layer's bounds (using contentsRect
                // for sub-tile cropping); prevent kCAGravityTopLeft from expanding padded/oversized
                // IOSurface tiles beyond their layer bounds while keeping non-oversized gravity exact.
                let (gx, gy, gw, gh, u0, v0, u1, v1) =
                    apply_contents_gravity(&l.gravity, x, y, w, h, tw, th, l.scale, base_u0, base_v0, base_u1, base_v1);
                if gw > w || gh > h {
                    (x, y, w, h, base_u0, base_v0, base_u1, base_v1)
                } else {
                    (gx, gy, gw, gh, u0, v0, u1, v1)
                }
            } else {
                apply_contents_gravity(&l.gravity, x, y, w, h, tw, th, l.scale, base_u0, base_v0, base_u1, base_v1)
            }
        } else {
            (x, y, w, h, base_u0, base_v0, base_u1, base_v1)
        };
        let eff_clip = if l.masks { Some(clip_rect_arr(clip, x, y, w, h)) } else { clip };
        let (cx, cy, cw, ch) = clip_rect(dx, dy, dw, dh, eff_clip);
        if cw > 0 && ch > 0 {
            let (_, ly) = transform_scale_xy(&l.transform);
            let flip_y = sy * ly < 0.0;
            let fx0 = (cx - dx) as f32 / dw as f32;
            let fy0 = (cy - dy) as f32 / dh as f32;
            let fx1 = (cx - dx + cw as i32) as f32 / dw as f32;
            let fy1 = (cy - dy + ch as i32) as f32 / dh as f32;
            let u0 = gu0 + (gu1 - gu0) * fx0;
            let u1 = gu0 + (gu1 - gu0) * fx1;
            let (v0, v1) = if flip_y {
                (gv0 + (gv1 - gv0) * (1.0 - fy1), gv0 + (gv1 - gv0) * (1.0 - fy0))
            } else {
                (gv0 + (gv1 - gv0) * fy0, gv0 + (gv1 - gv0) * fy1)
            };
            let col_f = [color[0] as f32, color[1] as f32, color[2] as f32, color[3] as f32];
            let opaque_flag = l.opaque && draw_opacity >= 0.999;
            let key = DrawKey {
                layer_id: id,
                x: cx,
                y: cy,
                w: cw,
                h: ch,
                color_bits: [col_f[0].to_bits(), col_f[1].to_bits(), col_f[2].to_bits(), col_f[3].to_bits()],
                radius_bits: radius.to_bits(),
                opacity_bits: draw_opacity.to_bits(),
                u0_bits: u0.to_bits(),
                v0_bits: v0.to_bits(),
                u1_bits: u1.to_bits(),
                v1_bits: v1.to_bits(),
                flip_y,
                opaque: opaque_flag,
                tex_kind,
                tex_id,
                tex_gen,
            };
            out.push(FastDraw {
                key,
                x: cx, y: cy, w: cw, h: ch,
                color: col_f,
                radius,
                tex, tw, th,
                u0, v0, u1, v1,
                flip_y,
                opaque: opaque_flag,
                opacity: draw_opacity,
                remote_dirty,
            });
        }
    }
    let mut kids = l.kids.clone();
    kids.sort_by(|a, b| {
        let za = layer::get(*a).map(|l| l.z).unwrap_or(0.0);
        let zb = layer::get(*b).map(|l| l.z).unwrap_or(0.0);
        za.partial_cmp(&zb).unwrap_or(std::cmp::Ordering::Equal)
    });
    let next_clip = if l.masks && w > 0 && h > 0 { Some(clip_rect_arr(clip, x, y, w, h)) } else { clip };
    for k in kids {
        collect_fast(k, child_ox, child_oy, csx, csy, opacity, next_clip, out, depth + 1);
    }
}

#[inline]
fn blend_pixel_u8(dst: &mut [u8], sr: u8, sg: u8, sb: u8, sa: u8) {
    if sa == 0 {
        return;
    }
    if sa == 255 {
        dst[0] = sr;
        dst[1] = sg;
        dst[2] = sb;
        dst[3] = 255;
        return;
    }
    let a = sa as u32;
    let inv = 255 - a;
    let da = dst[3] as u32;
    if da == 255 {
        dst[0] = ((sr as u32 * a + dst[0] as u32 * inv + 127) / 255) as u8;
        dst[1] = ((sg as u32 * a + dst[1] as u32 * inv + 127) / 255) as u8;
        dst[2] = ((sb as u32 * a + dst[2] as u32 * inv + 127) / 255) as u8;
        dst[3] = 255;
    } else if da == 0 {
        dst[0] = sr;
        dst[1] = sg;
        dst[2] = sb;
        dst[3] = sa;
    } else {
        let oa = a * 255 + da * inv;
        let half = oa / 2;
        dst[0] = ((sr as u32 * a * 255 + dst[0] as u32 * da * inv + half) / oa) as u8;
        dst[1] = ((sg as u32 * a * 255 + dst[1] as u32 * da * inv + half) / oa) as u8;
        dst[2] = ((sb as u32 * a * 255 + dst[2] as u32 * da * inv + half) / oa) as u8;
        dst[3] = ((oa + 127) / 255) as u8;
    }
}

#[inline(always)]
fn blend_premul_u8(dst: &mut [u8], sr: u8, sg: u8, sb: u8, sa: u8) {
    if sa == 0 && sr == 0 && sg == 0 && sb == 0 {
        return;
    }
    if sa == 255 {
        dst[0] = sr;
        dst[1] = sg;
        dst[2] = sb;
        dst[3] = 255;
        return;
    }
    let a = sa as u32;
    let inv = 255 - a;
    let da = dst[3] as u32;
    if da == 0 {
        dst[0] = sr;
        dst[1] = sg;
        dst[2] = sb;
        dst[3] = sa;
    } else {
        dst[0] = (sr as u32 + (dst[0] as u32 * inv + 127) / 255).min(255) as u8;
        dst[1] = (sg as u32 + (dst[1] as u32 * inv + 127) / 255).min(255) as u8;
        dst[2] = (sb as u32 + (dst[2] as u32 * inv + 127) / 255).min(255) as u8;
        dst[3] = (a + (da * inv + 127) / 255).min(255) as u8;
    }
}

#[cfg(target_arch = "x86_64")]
#[inline(always)]
unsafe fn sse2_bilerp_rgba(srow0: &[u8], srow1: &[u8], x0o: usize, x1o: usize, wx: u32, wy: u32) -> u32 {
    use std::arch::x86_64::*;
    let zero = _mm_setzero_si128();
    let p00 = _mm_unpacklo_epi8(_mm_cvtsi32_si128((srow0.as_ptr().add(x0o) as *const i32).read_unaligned()), zero);
    let p10 = _mm_unpacklo_epi8(_mm_cvtsi32_si128((srow0.as_ptr().add(x1o) as *const i32).read_unaligned()), zero);
    let p01 = _mm_unpacklo_epi8(_mm_cvtsi32_si128((srow1.as_ptr().add(x0o) as *const i32).read_unaligned()), zero);
    let p11 = _mm_unpacklo_epi8(_mm_cvtsi32_si128((srow1.as_ptr().add(x1o) as *const i32).read_unaligned()), zero);
    // 7-bit weights (0..=128) keep 16-bit products <= 255*128 = 32640 (no i16/u16 overflow!).
    let wx7 = ((wx + 1) >> 1) as i16;
    let wy7 = ((wy + 1) >> 1) as i16;
    let vwx = _mm_set1_epi16(wx7);
    let vwxi = _mm_set1_epi16(128 - wx7);
    let vwy = _mm_set1_epi16(wy7);
    let vwyi = _mm_set1_epi16(128 - wy7);
    let half = _mm_set1_epi16(64);
    let h0 = _mm_srli_epi16(_mm_add_epi16(_mm_add_epi16(_mm_mullo_epi16(p00, vwxi), _mm_mullo_epi16(p10, vwx)), half), 7);
    let h1 = _mm_srli_epi16(_mm_add_epi16(_mm_add_epi16(_mm_mullo_epi16(p01, vwxi), _mm_mullo_epi16(p11, vwx)), half), 7);
    let res = _mm_srli_epi16(_mm_add_epi16(_mm_add_epi16(_mm_mullo_epi16(h0, vwyi), _mm_mullo_epi16(h1, vwy)), half), 7);
    _mm_cvtsi128_si32(_mm_packus_epi16(res, zero)) as u32
}

#[cfg(target_arch = "x86_64")]
#[inline(always)]
fn swap_rb_u32(p: u32) -> u32 {
    (p & 0xff00_ff00) | ((p & 0x00ff_0000) >> 16) | ((p & 0x0000_00ff) << 16)
}

#[allow(clippy::too_many_arguments)]
fn blit_slice_fast(
    dst: &mut [u8], dw: u32, dh: u32, stride: usize, clip_bounds: [i32; 4],
    d: &FastDraw, src: &[u8], sbpr: usize, sw: u32, sh: u32, is_bgra: bool, premul: bool,
) {
    let cx0 = clip_bounds[0].max(0);
    let cy0 = clip_bounds[1].max(0);
    let cx1 = clip_bounds[2].min(dw as i32);
    let cy1 = clip_bounds[3].min(dh as i32);
    if cx1 <= cx0 || cy1 <= cy0 {
        return;
    }
    let has_round = d.radius > 0.5;
    let has_bg = d.color[3] > 0.004;
    let op_u8 = (d.opacity.clamp(0.0, 1.0) * 255.0).round() as u32;
    let has_opacity = op_u8 < 255;
    let is_identity = !has_round
        && !has_bg
        && !has_opacity
        && d.w == sw
        && d.h == sh
        && (d.u0).abs() < 1e-4
        && (d.v0).abs() < 1e-4
        && (d.u1 - 1.0).abs() < 1e-4
        && (d.v1 - 1.0).abs() < 1e-4;

    if is_identity {
        let x0 = d.x.max(cx0) as u32;
        let y0 = d.y.max(cy0) as u32;
        let sx0 = (x0 as i32 - d.x) as usize;
        let sy0 = (y0 as i32 - d.y) as usize;
        let x1 = (d.x + d.w as i32).min(cx1).max(0) as u32;
        let y1 = (d.y + d.h as i32).min(cy1).max(0) as u32;
        if x1 <= x0 || y1 <= y0 {
            return;
        }
        let cw = (x1 - x0) as usize;
        let ch = (y1 - y0) as usize;
        for ry in 0..ch {
            let sry = if d.flip_y { sh as usize - 1 - (sy0 + ry) } else { sy0 + ry };
            let so = sry * sbpr + sx0 * 4;
            let do_ = (y0 as usize + ry) * stride + (x0 as usize) * 4;
            if so + cw * 4 > src.len() || do_ + cw * 4 > dst.len() {
                continue;
            }
            let srow = &src[so..so + cw * 4];
            let drow = &mut dst[do_..do_ + cw * 4];
            if d.opaque {
                if !is_bgra {
                    drow.copy_from_slice(srow);
                } else {
                    let su = unsafe { std::slice::from_raw_parts(srow.as_ptr() as *const u32, cw) };
                    let du = unsafe { std::slice::from_raw_parts_mut(drow.as_mut_ptr() as *mut u32, cw) };
                    for (d, &p) in du.iter_mut().zip(su.iter()) {
                        *d = (p & 0x0000_ff00) | 0xff00_0000 | ((p & 0xff) << 16) | ((p >> 16) & 0xff);
                    }
                }
            } else if !is_bgra {
                let mut i = 0usize;
                while i < cw {
                    let a = srow[i * 4 + 3];
                    if a == 255 {
                        let start = i;
                        i += 1;
                        while i < cw && srow[i * 4 + 3] == 255 {
                            i += 1;
                        }
                        drow[start * 4..i * 4].copy_from_slice(&srow[start * 4..i * 4]);
                    } else if a == 0 && !premul {
                        i += 1;
                    } else {
                        if premul {
                            blend_premul_u8(&mut drow[i * 4..i * 4 + 4], srow[i * 4], srow[i * 4 + 1], srow[i * 4 + 2], a);
                        } else {
                            blend_pixel_u8(&mut drow[i * 4..i * 4 + 4], srow[i * 4], srow[i * 4 + 1], srow[i * 4 + 2], a);
                        }
                        i += 1;
                    }
                }
            } else {
                let su = unsafe { std::slice::from_raw_parts(srow.as_ptr() as *const u32, cw) };
                let du = unsafe { std::slice::from_raw_parts_mut(drow.as_mut_ptr() as *mut u32, cw) };
                for i in 0..cw {
                    let p = su[i];
                    let a = (p >> 24) as u8;
                    if a == 255 {
                        du[i] = (p & 0x0000_ff00) | 0xff00_0000 | ((p & 0xff) << 16) | ((p >> 16) & 0xff);
                    } else if a == 0 && (!premul || p == 0) {
                        continue;
                    } else if premul {
                        let o = i * 4;
                        blend_premul_u8(&mut drow[o..o + 4], (p >> 16) as u8, (p >> 8) as u8, p as u8, a);
                    } else {
                        let o = i * 4;
                        blend_pixel_u8(&mut drow[o..o + 4], (p >> 16) as u8, (p >> 8) as u8, p as u8, a);
                    }
                }
            }
        }
        return;
    }

    // Fast fixed-point bilinear sampler for scaled/cropped/flipped layers (smooth, never pixelated).
    let bg_r = (d.color[0] * 255.0).round().clamp(0.0, 255.0) as u8;
    let bg_g = (d.color[1] * 255.0).round().clamp(0.0, 255.0) as u8;
    let bg_b = (d.color[2] * 255.0).round().clamp(0.0, 255.0) as u8;
    let bg_a = (d.color[3] * 255.0).round().clamp(0.0, 255.0) as u8;
    let sw_i = sw as i32;
    let sh_i = sh as i32;
    if sw_i <= 0 || sh_i <= 0 || d.w == 0 || d.h == 0 {
        return;
    }
    let du = (d.u1 - d.u0) * sw as f32 / d.w as f32;
    let dv = (d.v1 - d.v0) * sh as f32 / d.h as f32;
    let max_x = (sw_i - 1) as usize;
    let max_y = (sh_i - 1) as usize;
    let fast_opaque = d.opaque && !has_bg && !has_round && !has_opacity;
    let fast_premul = !d.opaque && !has_bg && !has_round && !has_opacity && premul;
    let x_start = (cx0 - d.x).max(0) as u32;
    let x_end = d.w.min((cx1 - d.x).max(0) as u32);
    let y_start = (cy0 - d.y).max(0) as u32;
    let y_end = d.h.min((cy1 - d.y).max(0) as u32);
    if x_start >= x_end || y_start >= y_end {
        return;
    }
    let span_w = (x_end - x_start) as usize;
    let mut xtab: Vec<(usize, usize, u32)> = Vec::with_capacity(span_w);
    let u_base = d.u0 * sw as f32;
    for lx in x_start..x_end {
        let sx_f = (u_base + (lx as f32 + 0.5) * du - 0.5).clamp(0.0, max_x as f32);
        let x0 = sx_f as usize;
        let x1 = (x0 + 1).min(max_x);
        let wx = ((sx_f - x0 as f32) * 256.0) as u32;
        xtab.push((x0 * 4, x1 * 4, wx));
    }
    let v_base = d.v0 * sh as f32;
    for ly in y_start..y_end {
        let y = (d.y + ly as i32) as usize;
        let sy_raw = if d.flip_y {
            v_base + ((d.h - 1 - ly) as f32 + 0.5) * dv - 0.5
        } else {
            v_base + (ly as f32 + 0.5) * dv - 0.5
        };
        let sy_f = sy_raw.clamp(0.0, max_y as f32);
        let y0 = sy_f as usize;
        let y1 = (y0 + 1).min(max_y);
        let wy = ((sy_f - y0 as f32) * 256.0) as u32;
        let wy_inv = 256 - wy;
        let row0 = y0 * sbpr;
        let row1 = y1 * sbpr;
        if row0 + sw as usize * 4 > src.len() || row1 + sw as usize * 4 > src.len() {
            continue;
        }
        let srow0 = &src[row0..row0 + sw as usize * 4];
        let srow1 = &src[row1..row1 + sw as usize * 4];
        let drow_off = y * stride + (d.x + x_start as i32) as usize * 4;
        if drow_off + span_w * 4 > dst.len() {
            continue;
        }
        let drow = &mut dst[drow_off..drow_off + span_w * 4];
        if fast_opaque {
            #[cfg(target_arch = "x86_64")]
            {
                let du = unsafe { std::slice::from_raw_parts_mut(drow.as_mut_ptr() as *mut u32, span_w) };
                if is_bgra {
                    for (i, &(x0o, x1o, wx)) in xtab.iter().enumerate() {
                        unsafe {
                            let p = sse2_bilerp_rgba(srow0, srow1, x0o, x1o, wx, wy);
                            *du.get_unchecked_mut(i) = swap_rb_u32(p) | 0xff00_0000;
                        }
                    }
                } else {
                    for (i, &(x0o, x1o, wx)) in xtab.iter().enumerate() {
                        unsafe {
                            let p = sse2_bilerp_rgba(srow0, srow1, x0o, x1o, wx, wy);
                            *du.get_unchecked_mut(i) = p | 0xff00_0000;
                        }
                    }
                }
                continue;
            }
            #[cfg(not(target_arch = "x86_64"))]
            {
                for (i, &(x0o, x1o, wx)) in xtab.iter().enumerate() {
                    let wx_inv = 256 - wx;
                    let w00 = wx_inv * wy_inv;
                    let w10 = wx * wy_inv;
                    let w01 = wx_inv * wy;
                    let w11 = wx * wy;
                    let di = i * 4;
                    unsafe {
                        let c0 = (*srow0.get_unchecked(x0o) as u32 * w00 + *srow0.get_unchecked(x1o) as u32 * w10 + *srow1.get_unchecked(x0o) as u32 * w01 + *srow1.get_unchecked(x1o) as u32 * w11 + 32768) >> 16;
                        let c1 = (*srow0.get_unchecked(x0o + 1) as u32 * w00 + *srow0.get_unchecked(x1o + 1) as u32 * w10 + *srow1.get_unchecked(x0o + 1) as u32 * w01 + *srow1.get_unchecked(x1o + 1) as u32 * w11 + 32768) >> 16;
                        let c2 = (*srow0.get_unchecked(x0o + 2) as u32 * w00 + *srow0.get_unchecked(x1o + 2) as u32 * w10 + *srow1.get_unchecked(x0o + 2) as u32 * w01 + *srow1.get_unchecked(x1o + 2) as u32 * w11 + 32768) >> 16;
                        let (r, g, b) = if is_bgra { (c2, c1, c0) } else { (c0, c1, c2) };
                        *drow.get_unchecked_mut(di) = r as u8;
                        *drow.get_unchecked_mut(di + 1) = g as u8;
                        *drow.get_unchecked_mut(di + 2) = b as u8;
                        *drow.get_unchecked_mut(di + 3) = 255;
                    }
                }
                continue;
            }
        }
        if fast_premul {
            #[cfg(target_arch = "x86_64")]
            {
                let du = unsafe { std::slice::from_raw_parts_mut(drow.as_mut_ptr() as *mut u32, span_w) };
                if is_bgra {
                    for (i, &(x0o, x1o, wx)) in xtab.iter().enumerate() {
                        unsafe {
                            let p = sse2_bilerp_rgba(srow0, srow1, x0o, x1o, wx, wy);
                            let a = (p >> 24) as u8;
                            if a == 0 {
                                continue;
                            }
                            if a == 255 {
                                *du.get_unchecked_mut(i) = swap_rb_u32(p) | 0xff00_0000;
                            } else {
                                let di = i * 4;
                                blend_premul_u8(drow.get_unchecked_mut(di..di + 4), (p >> 16) as u8, (p >> 8) as u8, p as u8, a);
                            }
                        }
                    }
                } else {
                    for (i, &(x0o, x1o, wx)) in xtab.iter().enumerate() {
                        unsafe {
                            let p = sse2_bilerp_rgba(srow0, srow1, x0o, x1o, wx, wy);
                            let a = (p >> 24) as u8;
                            if a == 0 {
                                continue;
                            }
                            if a == 255 {
                                *du.get_unchecked_mut(i) = p;
                            } else {
                                let di = i * 4;
                                blend_premul_u8(drow.get_unchecked_mut(di..di + 4), p as u8, (p >> 8) as u8, (p >> 16) as u8, a);
                            }
                        }
                    }
                }
                continue;
            }
            #[cfg(not(target_arch = "x86_64"))]
            {
                for (i, &(x0o, x1o, wx)) in xtab.iter().enumerate() {
                    let wx_inv = 256 - wx;
                    let w00 = wx_inv * wy_inv;
                    let w10 = wx * wy_inv;
                    let w01 = wx_inv * wy;
                    let w11 = wx * wy;
                    let di = i * 4;
                    unsafe {
                        let ca = (*srow0.get_unchecked(x0o + 3) as u32 * w00 + *srow0.get_unchecked(x1o + 3) as u32 * w10 + *srow1.get_unchecked(x0o + 3) as u32 * w01 + *srow1.get_unchecked(x1o + 3) as u32 * w11 + 32768) >> 16;
                        if ca == 0 { continue; }
                        let c0 = (*srow0.get_unchecked(x0o) as u32 * w00 + *srow0.get_unchecked(x1o) as u32 * w10 + *srow1.get_unchecked(x0o) as u32 * w01 + *srow1.get_unchecked(x1o) as u32 * w11 + 32768) >> 16;
                        let c1 = (*srow0.get_unchecked(x0o + 1) as u32 * w00 + *srow0.get_unchecked(x1o + 1) as u32 * w10 + *srow1.get_unchecked(x0o + 1) as u32 * w01 + *srow1.get_unchecked(x1o + 1) as u32 * w11 + 32768) >> 16;
                        let c2 = (*srow0.get_unchecked(x0o + 2) as u32 * w00 + *srow0.get_unchecked(x1o + 2) as u32 * w10 + *srow1.get_unchecked(x0o + 2) as u32 * w01 + *srow1.get_unchecked(x1o + 2) as u32 * w11 + 32768) >> 16;
                        let (sr, sg, sb) = if is_bgra { (c2 as u8, c1 as u8, c0 as u8) } else { (c0 as u8, c1 as u8, c2 as u8) };
                        if ca >= 255 {
                            *drow.get_unchecked_mut(di) = sr;
                            *drow.get_unchecked_mut(di + 1) = sg;
                            *drow.get_unchecked_mut(di + 2) = sb;
                            *drow.get_unchecked_mut(di + 3) = 255;
                        } else {
                            blend_premul_u8(drow.get_unchecked_mut(di..di + 4), sr, sg, sb, ca as u8);
                        }
                    }
                }
                continue;
            }
        }
        for (i, &(x0o, x1o, wx)) in xtab.iter().enumerate() {
            if has_round && !inside_round((x_start + i as u32) as f32, ly as f32, d.w as f32, d.h as f32, d.radius) {
                continue;
            }
            let wx_inv = 256 - wx;
            let w00 = wx_inv * wy_inv;
            let w10 = wx * wy_inv;
            let w01 = wx_inv * wy;
            let w11 = wx * wy;
            let c0 = (srow0[x0o] as u32 * w00 + srow0[x1o] as u32 * w10 + srow1[x0o] as u32 * w01 + srow1[x1o] as u32 * w11 + 32768) >> 16;
            let c1 = (srow0[x0o + 1] as u32 * w00 + srow0[x1o + 1] as u32 * w10 + srow1[x0o + 1] as u32 * w01 + srow1[x1o + 1] as u32 * w11 + 32768) >> 16;
            let c2 = (srow0[x0o + 2] as u32 * w00 + srow0[x1o + 2] as u32 * w10 + srow1[x0o + 2] as u32 * w01 + srow1[x1o + 2] as u32 * w11 + 32768) >> 16;
            let ca = (srow0[x0o + 3] as u32 * w00 + srow0[x1o + 3] as u32 * w10 + srow1[x0o + 3] as u32 * w01 + srow1[x1o + 3] as u32 * w11 + 32768) >> 16;
            let (sr, sg, sb, sa) = if is_bgra {
                (c2 as u8, c1 as u8, c0 as u8, ca as u8)
            } else {
                (c0 as u8, c1 as u8, c2 as u8, ca as u8)
            };
            let di = i * 4;
            if has_bg {
                blend_pixel_u8(&mut drow[di..di + 4], bg_r, bg_g, bg_b, bg_a);
            }
            let eff_a = if d.opaque { 255 } else { sa };
            if has_opacity {
                let scaled_a = ((eff_a as u32 * op_u8 + 127) / 255) as u8;
                if premul {
                    let pr = ((sr as u32 * op_u8 + 127) / 255) as u8;
                    let pg = ((sg as u32 * op_u8 + 127) / 255) as u8;
                    let pb = ((sb as u32 * op_u8 + 127) / 255) as u8;
                    blend_premul_u8(&mut drow[di..di + 4], pr, pg, pb, scaled_a);
                } else {
                    blend_pixel_u8(&mut drow[di..di + 4], sr, sg, sb, scaled_a);
                }
            } else if premul {
                blend_premul_u8(&mut drow[di..di + 4], sr, sg, sb, eff_a);
            } else {
                blend_pixel_u8(&mut drow[di..di + 4], sr, sg, sb, eff_a);
            }
        }
    }
}

/// Zero-allocation direct YUV (NV12 '420v'/'420f' or I420 'y420') -> destination RGBA8
/// bilinear sampler. Converts only the visible destination pixels with true bilinear luma
/// and chroma interpolation (eliminating 8MB/frame RGBA allocations and 2x2 chroma blockiness).
#[allow(clippy::too_many_arguments)]
fn blit_yuv_fast(
    dst: &mut [u8], dw: u32, dh: u32, stride: usize, clip_bounds: [i32; 4],
    d: &FastDraw, src: &[u8], sw: u32, sh: u32, format: u32,
    y_off: usize, y_bpr: usize, u_off: usize, u_bpr: usize, v_off: usize, v_bpr: usize,
) {
    if sw == 0 || sh == 0 || d.w == 0 || d.h == 0 {
        return;
    }
    let cx0 = clip_bounds[0].max(0);
    let cy0 = clip_bounds[1].max(0);
    let cx1 = clip_bounds[2].min(dw as i32);
    let cy1 = clip_bounds[3].min(dh as i32);
    if cx1 <= cx0 || cy1 <= cy0 {
        return;
    }
    let x_start = (cx0 - d.x).max(0) as u32;
    let x_end = d.w.min((cx1 - d.x).max(0) as u32);
    let y_start = (cy0 - d.y).max(0) as u32;
    let y_end = d.h.min((cy1 - d.y).max(0) as u32);
    if x_start >= x_end || y_start >= y_end {
        return;
    }
    let span_w = (x_end - x_start) as usize;
    let max_x = (sw - 1) as usize;
    let max_y = (sh - 1) as usize;
    let cw = ((sw as usize) + 1) / 2;
    let ch = ((sh as usize) + 1) / 2;
    let max_cx = cw.saturating_sub(1);
    let max_cy = ch.saturating_sub(1);
    let du = (d.u1 - d.u0) * sw as f32 / d.w as f32;
    let dv = (d.v1 - d.v0) * sh as f32 / d.h as f32;
    let u_base = d.u0 * sw as f32;
    let v_base = d.v0 * sh as f32;
    let full_range = format == 0x34323066 || format == 0x66343230 || format == 0x78663230;
    let is_i420 = format == 0x79343230 || format == 0x66343230;
    let is_p010 = matches!(format, 0x78343230 | 0x78663230 | 0x70343230);
    let has_round = d.radius > 0.5;
    let op_u8 = (d.opacity.clamp(0.0, 1.0) * 255.0).round() as u8;
    // BT.709 coefficients (HD / full-range) vs BT.601 (SD limited-range), 8-bit fixed-point.
    let (cr_v, cg_u, cg_v, cb_u, y_mul, y_sub) = if full_range {
        (403i32, -48i32, -120i32, 475i32, 256i32, 0i32)
    } else if sh >= 720 {
        (459i32, -55i32, -136i32, 541i32, 298i32, 16i32)
    } else {
        (409i32, -100i32, -208i32, 516i32, 298i32, 16i32)
    };
    let mut xtab: Vec<(usize, usize, u32, usize, usize, u32)> = Vec::with_capacity(span_w);
    for lx in x_start..x_end {
        let sx_f = (u_base + (lx as f32 + 0.5) * du - 0.5).clamp(0.0, max_x as f32);
        let x0 = sx_f as usize;
        let x1 = (x0 + 1).min(max_x);
        let wx = ((sx_f - x0 as f32) * 256.0) as u32;
        let cx_f = ((sx_f + 0.5) * 0.5 - 0.5).clamp(0.0, max_cx as f32);
        let cx0 = cx_f as usize;
        let cx1 = (cx0 + 1).min(max_cx);
        let cwx = ((cx_f - cx0 as f32) * 256.0) as u32;
        xtab.push((x0, x1, wx, cx0, cx1, cwx));
    }
    for ly in y_start..y_end {
        let y = (d.y + ly as i32) as usize;
        let sy_raw = if d.flip_y {
            v_base + ((d.h - 1 - ly) as f32 + 0.5) * dv - 0.5
        } else {
            v_base + (ly as f32 + 0.5) * dv - 0.5
        };
        let sy_f = sy_raw.clamp(0.0, max_y as f32);
        let y0 = sy_f as usize;
        let y1 = (y0 + 1).min(max_y);
        let wy = ((sy_f - y0 as f32) * 256.0) as u32;
        let wy_inv = 256 - wy;
        let cy_f = ((sy_f + 0.5) * 0.5 - 0.5).clamp(0.0, max_cy as f32);
        let cy0 = cy_f as usize;
        let cy1 = (cy0 + 1).min(max_cy);
        let cwy = ((cy_f - cy0 as f32) * 256.0) as u32;
        let cwy_inv = 256 - cwy;
        let yrow0_off = y_off + y0 * y_bpr;
        let yrow1_off = y_off + y1 * y_bpr;
        let y_row_need = if is_p010 { sw as usize * 2 } else { sw as usize };
        if yrow0_off + y_row_need > src.len() || yrow1_off + y_row_need > src.len() {
            continue;
        }
        let drow_off = y * stride + (d.x + x_start as i32) as usize * 4;
        if drow_off + span_w * 4 > dst.len() {
            continue;
        }
        let yrow0 = &src[yrow0_off..yrow0_off + y_row_need];
        let yrow1 = &src[yrow1_off..yrow1_off + y_row_need];
        let drow = &mut dst[drow_off..drow_off + span_w * 4];
        if is_p010 {
            // 10-bit P010LE ('x420'/'xf20'/'p420'): MSB-aligned 16-bit little-endian samples;
            // high byte at +1 carries the exact 8-bit quantized luma / chroma value.
            let uv0_off = u_off + cy0 * u_bpr;
            let uv1_off = u_off + cy1 * u_bpr;
            let uv_need = cw * 4;
            let has_uv = uv0_off + uv_need <= src.len() && uv1_off + uv_need <= src.len();
            if has_uv {
                let uv0 = &src[uv0_off..uv0_off + uv_need];
                let uv1 = &src[uv1_off..uv1_off + uv_need];
                for (i, &(x0, x1, wx, cx0, cx1, cwx)) in xtab.iter().enumerate() {
                    if has_round && !inside_round((x_start + i as u32) as f32, ly as f32, d.w as f32, d.h as f32, d.radius) {
                        continue;
                    }
                    let wx_inv = 256 - wx;
                    let cwx_inv = 256 - cwx;
                    unsafe {
                        let yv = ((*yrow0.get_unchecked(x0 * 2 + 1) as u32 * (wx_inv * wy_inv)
                            + *yrow0.get_unchecked(x1 * 2 + 1) as u32 * (wx * wy_inv)
                            + *yrow1.get_unchecked(x0 * 2 + 1) as u32 * (wx_inv * wy)
                            + *yrow1.get_unchecked(x1 * 2 + 1) as u32 * (wx * wy)
                            + 32768) >> 16) as i32;
                        let cw00 = cwx_inv * cwy_inv;
                        let cw10 = cwx * cwy_inv;
                        let cw01 = cwx_inv * cwy;
                        let cw11 = cwx * cwy;
                        let c0 = cx0 * 4;
                        let c1 = cx1 * 4;
                        let u = ((*uv0.get_unchecked(c0 + 1) as u32 * cw00
                            + *uv0.get_unchecked(c1 + 1) as u32 * cw10
                            + *uv1.get_unchecked(c0 + 1) as u32 * cw01
                            + *uv1.get_unchecked(c1 + 1) as u32 * cw11
                            + 32768) >> 16) as i32 - 128;
                        let v = ((*uv0.get_unchecked(c0 + 3) as u32 * cw00
                            + *uv0.get_unchecked(c1 + 3) as u32 * cw10
                            + *uv1.get_unchecked(c0 + 3) as u32 * cw01
                            + *uv1.get_unchecked(c1 + 3) as u32 * cw11
                            + 32768) >> 16) as i32 - 128;
                        let c = (yv - y_sub).max(0) * y_mul;
                        let di = i * 4;
                        let r = ((c + cr_v * v + 128) >> 8).clamp(0, 255) as u8;
                        let g = ((c + cg_u * u + cg_v * v + 128) >> 8).clamp(0, 255) as u8;
                        let b = ((c + cb_u * u + 128) >> 8).clamp(0, 255) as u8;
                        if op_u8 == 255 {
                            *drow.get_unchecked_mut(di) = r;
                            *drow.get_unchecked_mut(di + 1) = g;
                            *drow.get_unchecked_mut(di + 2) = b;
                            *drow.get_unchecked_mut(di + 3) = 255;
                        } else {
                            blend_pixel_u8(drow.get_unchecked_mut(di..di + 4), r, g, b, op_u8);
                        }
                    }
                }
            }
        } else if !is_i420 {
            let uv0_off = u_off + cy0 * u_bpr;
            let uv1_off = u_off + cy1 * u_bpr;
            let uv_need = cw * 2;
            let has_uv = uv0_off + uv_need <= src.len() && uv1_off + uv_need <= src.len();
            if has_uv {
                let uv0 = &src[uv0_off..uv0_off + uv_need];
                let uv1 = &src[uv1_off..uv1_off + uv_need];
                for (i, &(x0, x1, wx, cx0, cx1, cwx)) in xtab.iter().enumerate() {
                    if has_round && !inside_round((x_start + i as u32) as f32, ly as f32, d.w as f32, d.h as f32, d.radius) {
                        continue;
                    }
                    let wx_inv = 256 - wx;
                    let cwx_inv = 256 - cwx;
                    unsafe {
                        let yv = ((*yrow0.get_unchecked(x0) as u32 * (wx_inv * wy_inv)
                            + *yrow0.get_unchecked(x1) as u32 * (wx * wy_inv)
                            + *yrow1.get_unchecked(x0) as u32 * (wx_inv * wy)
                            + *yrow1.get_unchecked(x1) as u32 * (wx * wy)
                            + 32768) >> 16) as i32;
                        let cw00 = cwx_inv * cwy_inv;
                        let cw10 = cwx * cwy_inv;
                        let cw01 = cwx_inv * cwy;
                        let cw11 = cwx * cwy;
                        let c0 = cx0 * 2;
                        let c1 = cx1 * 2;
                        let u = ((*uv0.get_unchecked(c0) as u32 * cw00
                            + *uv0.get_unchecked(c1) as u32 * cw10
                            + *uv1.get_unchecked(c0) as u32 * cw01
                            + *uv1.get_unchecked(c1) as u32 * cw11
                            + 32768) >> 16) as i32 - 128;
                        let v = ((*uv0.get_unchecked(c0 + 1) as u32 * cw00
                            + *uv0.get_unchecked(c1 + 1) as u32 * cw10
                            + *uv1.get_unchecked(c0 + 1) as u32 * cw01
                            + *uv1.get_unchecked(c1 + 1) as u32 * cw11
                            + 32768) >> 16) as i32 - 128;
                        let c = (yv - y_sub).max(0) * y_mul;
                        let di = i * 4;
                        let r = ((c + cr_v * v + 128) >> 8).clamp(0, 255) as u8;
                        let g = ((c + cg_u * u + cg_v * v + 128) >> 8).clamp(0, 255) as u8;
                        let b = ((c + cb_u * u + 128) >> 8).clamp(0, 255) as u8;
                        if op_u8 == 255 {
                            *drow.get_unchecked_mut(di) = r;
                            *drow.get_unchecked_mut(di + 1) = g;
                            *drow.get_unchecked_mut(di + 2) = b;
                            *drow.get_unchecked_mut(di + 3) = 255;
                        } else {
                            blend_pixel_u8(drow.get_unchecked_mut(di..di + 4), r, g, b, op_u8);
                        }
                    }
                }
            }
        } else {
            let u0_off = u_off + cy0 * u_bpr;
            let u1_off = u_off + cy1 * u_bpr;
            let v0_off = v_off + cy0 * v_bpr;
            let v1_off = v_off + cy1 * v_bpr;
            let has_uv = u0_off + cw <= src.len() && u1_off + cw <= src.len()
                && v0_off + cw <= src.len() && v1_off + cw <= src.len();
            if has_uv {
                let ur0 = &src[u0_off..u0_off + cw];
                let ur1 = &src[u1_off..u1_off + cw];
                let vr0 = &src[v0_off..v0_off + cw];
                let vr1 = &src[v1_off..v1_off + cw];
                for (i, &(x0, x1, wx, cx0, cx1, cwx)) in xtab.iter().enumerate() {
                    if has_round && !inside_round((x_start + i as u32) as f32, ly as f32, d.w as f32, d.h as f32, d.radius) {
                        continue;
                    }
                    let wx_inv = 256 - wx;
                    let cwx_inv = 256 - cwx;
                    unsafe {
                        let yv = ((*yrow0.get_unchecked(x0) as u32 * (wx_inv * wy_inv)
                            + *yrow0.get_unchecked(x1) as u32 * (wx * wy_inv)
                            + *yrow1.get_unchecked(x0) as u32 * (wx_inv * wy)
                            + *yrow1.get_unchecked(x1) as u32 * (wx * wy)
                            + 32768) >> 16) as i32;
                        let cw00 = cwx_inv * cwy_inv;
                        let cw10 = cwx * cwy_inv;
                        let cw01 = cwx_inv * cwy;
                        let cw11 = cwx * cwy;
                        let u = ((*ur0.get_unchecked(cx0) as u32 * cw00
                            + *ur0.get_unchecked(cx1) as u32 * cw10
                            + *ur1.get_unchecked(cx0) as u32 * cw01
                            + *ur1.get_unchecked(cx1) as u32 * cw11
                            + 32768) >> 16) as i32 - 128;
                        let v = ((*vr0.get_unchecked(cx0) as u32 * cw00
                            + *vr0.get_unchecked(cx1) as u32 * cw10
                            + *vr1.get_unchecked(cx0) as u32 * cw01
                            + *vr1.get_unchecked(cx1) as u32 * cw11
                            + 32768) >> 16) as i32 - 128;
                        let c = (yv - y_sub).max(0) * y_mul;
                        let di = i * 4;
                        let r = ((c + cr_v * v + 128) >> 8).clamp(0, 255) as u8;
                        let g = ((c + cg_u * u + cg_v * v + 128) >> 8).clamp(0, 255) as u8;
                        let b = ((c + cb_u * u + 128) >> 8).clamp(0, 255) as u8;
                        if op_u8 == 255 {
                            *drow.get_unchecked_mut(di) = r;
                            *drow.get_unchecked_mut(di + 1) = g;
                            *drow.get_unchecked_mut(di + 2) = b;
                            *drow.get_unchecked_mut(di + 3) = 255;
                        } else {
                            blend_pixel_u8(drow.get_unchecked_mut(di..di + 4), r, g, b, op_u8);
                        }
                    }
                }
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CompositeOutcome {
    Unchanged,
    /// Dirty rectangle in destination pixel coordinates `[x, y, w, h]`.
    Updated([u32; 4]),
}

struct CachedComposite {
    w: u32,
    h: u32,
    keys: Vec<DrawKey>,
}

static COMPOSITE_CACHE: std::sync::LazyLock<std::sync::Mutex<std::collections::HashMap<u64, CachedComposite>>> =
    std::sync::LazyLock::new(|| std::sync::Mutex::new(std::collections::HashMap::new()));

pub fn invalidate_composite_cache(cache_key: u64) {
    if let Ok(mut g) = COMPOSITE_CACHE.lock() {
        g.remove(&cache_key);
    }
}

fn union_xyxy(acc: Option<[i32; 4]>, r: [i32; 4]) -> Option<[i32; 4]> {
    if r[2] <= r[0] || r[3] <= r[1] {
        return acc;
    }
    Some(match acc {
        Some(a) => [a[0].min(r[0]), a[1].min(r[1]), a[2].max(r[2]), a[3].max(r[3])],
        None => r,
    })
}

fn clamp_xyxy(r: [i32; 4], w: u32, h: u32) -> Option<[i32; 4]> {
    let x0 = r[0].max(0);
    let y0 = r[1].max(0);
    let x1 = r[2].min(w as i32);
    let y1 = r[3].min(h as i32);
    if x1 <= x0 || y1 <= y0 { None } else { Some([x0, y0, x1, y1]) }
}

/// Diff previous and current `DrawKey` lists using longest common prefix/suffix
/// matching so untouched layers outside the changed bounding box are never re-blended.
fn compute_dirty_region(prev: &[DrawKey], cur: &[FastDraw], w: u32, h: u32) -> Option<[i32; 4]> {
    let plen = prev.len();
    let clen = cur.len();
    let mut prefix = 0usize;
    while prefix < plen && prefix < clen && prev[prefix] == cur[prefix].key {
        prefix += 1;
    }
    if prefix == plen && prefix == clen {
        return None;
    }
    let mut suffix = 0usize;
    while suffix < (plen - prefix)
        && suffix < (clen - prefix)
        && prev[plen - 1 - suffix] == cur[clen - 1 - suffix].key
    {
        suffix += 1;
    }
    let p_end = plen - suffix;
    let c_end = clen - suffix;
    // Fast path: single RemoteShm draw whose remote seq advanced by exactly 1 -> propagate
    // the remote GPU compositor's exact dirty rectangle into window coordinates!
    if p_end - prefix == 1 && c_end - prefix == 1 {
        let pk = &prev[prefix];
        let cd = &cur[prefix];
        let ck = &cd.key;
        if pk.tex_kind == 2
            && ck.tex_kind == 2
            && pk.tex_id == ck.tex_id
            && ck.tex_gen == pk.tex_gen.wrapping_add(1)
            && pk.x == ck.x
            && pk.y == ck.y
            && pk.w == ck.w
            && pk.h == ck.h
            && pk.opacity_bits == ck.opacity_bits
            && pk.radius_bits == ck.radius_bits
            && pk.u0_bits == ck.u0_bits
            && pk.v0_bits == ck.v0_bits
            && pk.u1_bits == ck.u1_bits
            && pk.v1_bits == ck.v1_bits
            && pk.flip_y == ck.flip_y
        {
            if let Some([rx, ry, rw, rh]) = cd.remote_dirty {
                if rw > 0 && rh > 0 {
                    let r = [
                        cd.x + rx as i32,
                        cd.y + ry as i32,
                        cd.x + (rx + rw) as i32,
                        cd.y + (ry + rh) as i32,
                    ];
                    if let Some(clamped) = clamp_xyxy(r, w, h) {
                        return Some(clamped);
                    }
                }
            }
        }
    }
    let mut dirty: Option<[i32; 4]> = None;
    for pk in &prev[prefix..p_end] {
        dirty = union_xyxy(dirty, [pk.x, pk.y, pk.x + pk.w as i32, pk.y + pk.h as i32]);
    }
    for cd in &cur[prefix..c_end] {
        dirty = union_xyxy(dirty, [cd.x, cd.y, cd.x + cd.w as i32, cd.y + cd.h as i32]);
    }
    dirty.and_then(|r| clamp_xyxy(r, w, h))
}

fn composite_draws_in_rect(draws: &[FastDraw], width: u32, height: u32, dst: &mut [u8], stride: usize, clip_bounds: [i32; 4]) {
    let cx0 = clip_bounds[0].max(0);
    let cy0 = clip_bounds[1].max(0);
    let cx1 = clip_bounds[2].min(width as i32);
    let cy1 = clip_bounds[3].min(height as i32);
    if cx1 <= cx0 || cy1 <= cy0 {
        return;
    }
    // Skip zero-clearing dst in clip_bounds if the very first draw intersecting clip_bounds
    // is an opaque unrounded layer that completely covers clip_bounds.
    let first_covers = draws.iter().find(|d| {
        d.x < cx1 && d.x + d.w as i32 > cx0 && d.y < cy1 && d.y + d.h as i32 > cy0
    }).map(|d| {
        d.x <= cx0 && d.y <= cy0 && d.x + d.w as i32 >= cx1 && d.y + d.h as i32 >= cy1 && d.radius <= 0.5
            && (d.opaque || (matches!(d.tex, FastTex::None) && d.color[3] >= 0.996))
    }).unwrap_or(false);
    if !first_covers {
        let row_bytes = ((cx1 - cx0) as usize) * 4;
        if cx0 == 0 && cx1 == width as i32 && cy0 == 0 && cy1 == height as i32 && stride == row_bytes && dst.len() >= row_bytes * (height as usize) {
            dst[..row_bytes * (height as usize)].fill(0);
        } else {
            for y in cy0 as usize..cy1 as usize {
                let off = y * stride + (cx0 as usize) * 4;
                if off + row_bytes <= dst.len() {
                    dst[off..off + row_bytes].fill(0);
                }
            }
        }
    }
    for d in draws {
        if d.x >= cx1 || d.x + d.w as i32 <= cx0 || d.y >= cy1 || d.y + d.h as i32 <= cy0 {
            continue;
        }
        match &d.tex {
            FastTex::RemoteShm { cid, slot } => {
                let _ = layer::with_remote_context_exact_slot(*cid, *slot, |rw, rh, px| {
                    blit_slice_fast(dst, width, height, stride, clip_bounds, d, px, (rw as usize) * 4, rw, rh, false, true);
                });
            }
            FastTex::IoSurface { ptr, len, w, h, bpr, is_bgra, .. } => {
                let avail = (*len).min((*bpr).saturating_mul(*h as usize));
                let slice = unsafe { std::slice::from_raw_parts(*ptr, avail) };
                blit_slice_fast(dst, width, height, stride, clip_bounds, d, slice, *bpr, *w, *h, *is_bgra, true);
            }
            FastTex::IoSurfaceYuv { ptr, len, w, h, format, y_off, y_bpr, u_off, u_bpr, v_off, v_bpr, .. } => {
                let slice = unsafe { std::slice::from_raw_parts(*ptr, *len) };
                blit_yuv_fast(dst, width, height, stride, clip_bounds, d, slice, *w, *h, *format, *y_off, *y_bpr, *u_off, *u_bpr, *v_off, *v_bpr);
            }
            FastTex::Owned { px, w, h } => {
                blit_slice_fast(dst, width, height, stride, clip_bounds, d, px, (*w as usize) * 4, *w, *h, false, false);
            }
            FastTex::Shared { px, w, h } => {
                blit_slice_fast(dst, width, height, stride, clip_bounds, d, px, (*w as usize) * 4, *w, *h, false, false);
            }
            FastTex::None => {
                if d.color[3] <= 0.004 {
                    continue;
                }
                let r = (d.color[0] * 255.0).round().clamp(0.0, 255.0) as u8;
                let g = (d.color[1] * 255.0).round().clamp(0.0, 255.0) as u8;
                let b = (d.color[2] * 255.0).round().clamp(0.0, 255.0) as u8;
                let a = (d.color[3] * 255.0).round().clamp(0.0, 255.0) as u8;
                let has_round = d.radius > 0.5;
                let x0 = d.x.max(cx0) as u32;
                let y0 = d.y.max(cy0) as u32;
                let x1 = (d.x + d.w as i32).min(cx1).max(0) as u32;
                let y1 = (d.y + d.h as i32).min(cy1).max(0) as u32;
                if x1 <= x0 || y1 <= y0 {
                    continue;
                }
                if !has_round && a == 255 {
                    let word = u32::from_le_bytes([r, g, b, 255]);
                    let cw = (x1 - x0) as usize;
                    for y in y0..y1 {
                        let off = (y as usize) * stride + (x0 as usize) * 4;
                        if off + cw * 4 <= dst.len() {
                            let du = unsafe { std::slice::from_raw_parts_mut(dst.as_mut_ptr().add(off) as *mut u32, cw) };
                            du.fill(word);
                        }
                    }
                } else {
                    for y in y0..y1 {
                        let ly = (y as i32 - d.y) as u32;
                        let row = (y as usize) * stride;
                        for x in x0..x1 {
                            let lx = (x as i32 - d.x) as u32;
                            if has_round && !inside_round(lx as f32, ly as f32, d.w as f32, d.h as f32, d.radius) {
                                continue;
                            }
                            let di = row + (x as usize) * 4;
                            if di + 4 <= dst.len() {
                                blend_pixel_u8(&mut dst[di..di + 4], r, g, b, a);
                            }
                        }
                    }
                }
            }
        }
    }
}

/// Incremental compositor: skips all pixel work when no visible layer changed,
/// and when only a sub-rectangle changed, re-blends only layers intersecting that
/// dirty rectangle (preserving untouched pixels from `prev_px` or in-place in `dst`).
#[allow(clippy::too_many_arguments)]
/// Composite a layer tree whose geometry is in points into a `width`x`height` pixel
/// buffer at `scale` pixels per point (the host window's backing scale), so a
/// remote (CAContext) tree fills a 2x host exactly like it does on a Retina Mac.
pub fn composite_incremental_scaled(
    cache_key: u64,
    root: u64,
    width: u32,
    height: u32,
    scale: f64,
    prev_px: Option<&[u8]>,
    dst: &mut [u8],
    stride: usize,
    force_full: bool,
) -> CompositeOutcome {
    let scale = if scale.is_finite() && scale > 0.0 { scale } else { 1.0 };
    let mut draws = Vec::new();
    collect_fast(root, 0.0, 0.0, scale, scale, 1.0, Some([0, 0, width as i32, height as i32]), &mut draws, 0);
    if std::env::var_os("OBUNTU_MAC_CA_TREE").is_some() && draws.len() >= 2 {
        static DUMP_COUNT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let n = DUMP_COUNT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        if n < 8 || n % 60 == 0 {
            eprintln!("obuntu-mac[ca-tree] pid={} cache_key={cache_key:#x} {width}x{height} draws={}", std::process::id(), draws.len());
            for (i, d) in draws.iter().enumerate() {
                if let Some(l) = layer::get(d.key.layer_id) {
                    eprintln!(
                        "  [{i}] id={:#x} rect=({},{},{}x{}) tex=({}x{} k={}) uv=({:.3},{:.3}..{:.3},{:.3}) grav={:?} sc={:.2} gflip={} flip_y={} pos=({:.1},{:.1}) bnd=({:.1},{:.1},{:.1}x{:.1}) cr=({:.3},{:.3},{:.3}x{:.3})",
                        d.key.layer_id, d.x, d.y, d.w, d.h, d.tw, d.th, d.key.tex_kind, d.u0, d.v0, d.u1, d.v1, l.gravity, l.scale, l.geometry_flipped, d.flip_y, l.position.x, l.position.y, l.bounds.origin.x, l.bounds.origin.y, l.bounds.size.width, l.bounds.size.height, l.contents_rect.origin.x, l.contents_rect.origin.y, l.contents_rect.size.width, l.contents_rect.size.height
                    );
                }
            }
        }
    }
    let full = [0i32, 0, width as i32, height as i32];
    let dirty_opt: Option<Option<[i32; 4]>> = if force_full {
        Some(Some(full))
    } else {
        let cache = COMPOSITE_CACHE.lock().unwrap_or_else(|e| e.into_inner());
        match cache.get(&cache_key) {
            Some(prev) if prev.w == width && prev.h == height => {
                match compute_dirty_region(&prev.keys, &draws, width, height) {
                    None => Some(None),
                    Some(r) => Some(Some(r)),
                }
            }
            _ => Some(Some(full)),
        }
    };
    let dirty = match dirty_opt {
        Some(None) => return CompositeOutcome::Unchanged,
        Some(Some(r)) => r,
        None => full,
    };
    let dirty_area = ((dirty[2] - dirty[0]).max(0) as u64) * ((dirty[3] - dirty[1]).max(0) as u64);
    let full_area = (width as u64) * (height as u64);
    let is_partial = dirty != full && full_area > 0 && dirty_area * 100 < full_area * 70;
    let effective_clip = if is_partial {
        if let Some(prev) = prev_px {
            let need = (height as usize).saturating_mul(stride).min(dst.len()).min(prev.len());
            dst[..need].copy_from_slice(&prev[..need]);
        }
        dirty
    } else {
        full
    };
    composite_draws_in_rect(&draws, width, height, dst, stride, effective_clip);
    let keys: Vec<DrawKey> = draws.iter().map(|d| d.key.clone()).collect();
    if let Ok(mut cache) = COMPOSITE_CACHE.lock() {
        if cache.len() >= 64 && !cache.contains_key(&cache_key) {
            cache.clear();
        }
        cache.insert(cache_key, CachedComposite { w: width, h: height, keys });
    }
    CompositeOutcome::Updated([
        effective_clip[0].max(0) as u32,
        effective_clip[1].max(0) as u32,
        (effective_clip[2] - effective_clip[0]).max(0) as u32,
        (effective_clip[3] - effective_clip[1]).max(0) as u32,
    ])
}

pub fn composite_into(root: u64, width: u32, height: u32, scale: f64, dst: &mut [u8], stride: usize) {
    let mut draws = Vec::new();
    collect_fast(root, 0.0, 0.0, scale, scale, 1.0, Some([0, 0, width as i32, height as i32]), &mut draws, 0);
    composite_draws_in_rect(&draws, width, height, dst, stride, [0, 0, width as i32, height as i32]);
}

pub fn composite(root: u64, width: u32, height: u32, scale: f64) -> (Vec<u8>, bool) {
    let mut draws = Vec::new();
    collect(root, 0.0, 0.0, scale, scale, 1.0, Some([0, 0, width as i32, height as i32]), &mut draws, 0);
    let can_gpu = !draws.iter().any(|d| {
        d.x < 0
            || d.y < 0
            || d.flip_y
            || (d.tex.is_some() && d.opacity < 0.999)
            || d.tex.is_some() && ((d.u0 - 0.0).abs() > 1e-4 || (d.v0 - 0.0).abs() > 1e-4 || (d.u1 - 1.0).abs() > 1e-4 || (d.v1 - 1.0).abs() > 1e-4)
    });
    if can_gpu {
        if let Some(g) = vk::gpu() {
            match paint_gpu(g, width, height, &draws) {
                Ok(px) => return (px, true),
                Err(e) => {
                    eprintln!("obuntu-mac composite fell back to CPU: {e}");
                }
            }
        }
    }
    let mut cpu = vec![0u8; (width as usize) * (height as usize) * 4];
    paint_cpu(&mut cpu, width, height, &draws);
    (cpu, false)
}

fn collect(
    id: u64,
    ox: f64,
    oy: f64,
    sx: f64,
    sy: f64,
    parent_opacity: f64,
    clip: Option<[i32; 4]>,
    out: &mut Vec<Draw>,
    depth: usize,
) {
    if depth > 64 {
        return;
    }
    let Some(l) = layer::get(id) else { return };
    if l.hidden {
        return;
    }
    let now = anim::media_time();
    let opacity = (parent_opacity * anim::presentation(id, "opacity", l.opacity, now)).clamp(0.0, 1.0);
    if opacity <= 0.001 {
        return;
    }
    let (x, y, mut w, mut h, csx, csy, child_ox, child_oy) = layer_geom(&l, ox, oy, sx, sy);
    let radius = (anim::presentation(id, "cornerRadius", l.corner, now).max(0.0) * csx.abs()) as f32;
    let mut color = match l.kind {
        Kind::Shape if l.fill[3] > 0.0 => l.fill,
        Kind::Text => l.bg,
        _ => l.bg,
    };
    color[3] *= opacity;
    let baked = bake(id, &l, w, h, opacity);
    let (tex, tw, th, baked_opacity) = if l.kind == Kind::Host && l.context_id != 0 {
        if let Some(hosted_root) = layer::hosted_layer(l.context_id) {
            let next_clip = if l.masks && w > 0 && h > 0 { Some(clip_rect_arr(clip, x, y, w, h)) } else { clip };
            collect(hosted_root, x as f64, y as f64, csx, csy, opacity, next_clip, out, depth + 1);
            (None, 0, 0, false)
        } else if let Some((_, rw, rh, px)) = layer::read_remote_context(l.context_id) {
            if w == 0 { w = rw; }
            if h == 0 { h = rh; }
            (Some(px), rw, rh, false)
        } else {
            (None, 0, 0, false)
        }
    } else if let Some((tw, th, px)) = baked {
        (Some(px), tw, th, true)
    } else if let Some((tw, th, px)) = layer::contents_rgba(id) {
        if w == 0 { w = tw; }
        if h == 0 { h = th; }
        (Some(px), tw, th, false)
    } else {
        (None, 0, 0, false)
    };
    let draw_opacity = if baked_opacity { 1.0 } else { opacity as f32 };
    if w > 0 && h > 0 && (color[3] > 0.004 || tex.is_some()) {
        let cr = l.contents_rect;
        let base_u0 = cr.origin.x as f32;
        let base_v0 = cr.origin.y as f32;
        let base_u1 = (cr.origin.x + cr.size.width) as f32;
        let base_v1 = (cr.origin.y + cr.size.height) as f32;
        let (cx, cy, cw, ch) = clip_rect(x, y, w, h, clip);
        if cw > 0 && ch > 0 {
            let (_, ly) = transform_scale_xy(&l.transform);
            let flip_y = sy * ly < 0.0;
            let fx0 = (cx - x) as f32 / w as f32;
            let fy0 = (cy - y) as f32 / h as f32;
            let fx1 = (cx - x + cw as i32) as f32 / w as f32;
            let fy1 = (cy - y + ch as i32) as f32 / h as f32;
            let u0 = base_u0 + (base_u1 - base_u0) * fx0;
            let u1 = base_u0 + (base_u1 - base_u0) * fx1;
            let (v0, v1) = if flip_y {
                (base_v0 + (base_v1 - base_v0) * (1.0 - fy1), base_v0 + (base_v1 - base_v0) * (1.0 - fy0))
            } else {
                (base_v0 + (base_v1 - base_v0) * fy0, base_v0 + (base_v1 - base_v0) * fy1)
            };
            out.push(Draw {
                x: cx, y: cy, w: cw, h: ch,
                color: [color[0] as f32, color[1] as f32, color[2] as f32, color[3] as f32],
                radius,
                tex, tw, th,
                u0, v0, u1, v1,
                flip_y,
                opacity: draw_opacity,
            });
        }
    }
    let mut kids = l.kids.clone();
    kids.sort_by(|a, b| {
        let za = layer::get(*a).map(|l| l.z).unwrap_or(0.0);
        let zb = layer::get(*b).map(|l| l.z).unwrap_or(0.0);
        za.partial_cmp(&zb).unwrap_or(std::cmp::Ordering::Equal)
    });
    let next_clip = if l.masks && w > 0 && h > 0 { Some(clip_rect_arr(clip, x, y, w, h)) } else { clip };
    for k in kids {
        collect(k, child_ox, child_oy, csx, csy, opacity, next_clip, out, depth + 1);
    }
}

fn clip_rect(x: i32, y: i32, w: u32, h: u32, clip: Option<[i32; 4]>) -> (i32, i32, u32, u32) {
    let Some([cx, cy, cw, ch]) = clip else { return (x, y, w, h) };
    let x2 = x.max(cx);
    let y2 = y.max(cy);
    let r = (x + w as i32).min(cx + cw);
    let b = (y + h as i32).min(cy + ch);
    if r <= x2 || b <= y2 { (x2, y2, 0, 0) } else { (x2, y2, (r - x2) as u32, (b - y2) as u32) }
}
fn clip_rect_arr(clip: Option<[i32; 4]>, x: i32, y: i32, w: u32, h: u32) -> [i32; 4] {
    let (x, y, w, h) = clip_rect(x, y, w, h, clip);
    [x, y, w as i32, h as i32]
}

fn sample_gradient(colors: &[[f64; 4]], locs: &[f64], t: f64) -> [f64; 4] {
    let n = colors.len();
    if n == 0 { return [0.0; 4]; }
    if n == 1 { return colors[0]; }
    let t = t.clamp(0.0, 1.0);
    let stop = |i: usize| -> f64 {
        if locs.len() == n { locs[i] } else { i as f64 / (n - 1) as f64 }
    };
    if t <= stop(0) { return colors[0]; }
    if t >= stop(n - 1) { return colors[n - 1]; }
    for i in 0..(n - 1) {
        let a = stop(i);
        let b = stop(i + 1);
        if t <= b {
            let f = if (b - a).abs() < 1e-9 { 0.0 } else { (t - a) / (b - a) };
            return mix(colors[i], colors[i + 1], f);
        }
    }
    colors[n - 1]
}

fn bake(id: u64, l: &layer::Layer, w: u32, h: u32, opacity: f64) -> Option<(u32, u32, Vec<u8>)> {
    if w == 0 || h == 0 {
        return None;
    }
    match l.kind {
        Kind::Gradient if l.colors.len() >= 2 => {
            let mut px = vec![0u8; (w * h) as usize * 4];
            let (sp, ep) = layer::gradient_points(id);
            let dx = ep.x - sp.x;
            let dy = ep.y - sp.y;
            let len2 = dx * dx + dy * dy;
            for y in 0..h {
                let ny = if h <= 1 { 0.0 } else { y as f64 / (h - 1) as f64 };
                for x in 0..w {
                    let nx = if w <= 1 { 0.0 } else { x as f64 / (w - 1) as f64 };
                    let t = if len2 < 1e-9 {
                        0.0
                    } else {
                        ((nx - sp.x) * dx + (ny - sp.y) * dy) / len2
                    };
                    let c = sample_gradient(&l.colors, &l.locations, t);
                    put(&mut px, w, x, y, c, opacity);
                }
            }
            Some((w, h, px))
        }
        Kind::Text if !l.text.is_empty() => {
            let mut px = vec![0u8; (w * h) as usize * 4];
            blit_text(&mut px, w, h, &l.text, l.fg, opacity);
            Some((w, h, px))
        }
        _ => None,
    }
}

fn mix(a: [f64; 4], b: [f64; 4], t: f64) -> [f64; 4] {
    let t = t.clamp(0.0, 1.0);
    [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t, a[2] + (b[2] - a[2]) * t, a[3] + (b[3] - a[3]) * t]
}
fn put(px: &mut [u8], w: u32, x: u32, y: u32, c: [f64; 4], opacity: f64) {
    let i = ((y * w + x) * 4) as usize;
    if i + 3 >= px.len() { return; }
    px[i] = (c[0] * 255.0).round().clamp(0.0, 255.0) as u8;
    px[i + 1] = (c[1] * 255.0).round().clamp(0.0, 255.0) as u8;
    px[i + 2] = (c[2] * 255.0).round().clamp(0.0, 255.0) as u8;
    px[i + 3] = (c[3] * opacity * 255.0).round().clamp(0.0, 255.0) as u8;
}

fn blit_text(px: &mut [u8], w: u32, h: u32, text: &str, fg: [f64; 4], opacity: f64) {
    let mut x = 1u32;
    for ch in text.chars() {
        let glyph = glyph(ch);
        for gy in 0..7u32 {
            if gy >= h { break; }
            for gx in 0..5u32 {
                if x + gx >= w { break; }
                if glyph[gy as usize] & (1 << (4 - gx)) != 0 {
                    put(px, w, x + gx, gy + 1, fg, opacity);
                }
            }
        }
        x += 6;
        if x >= w { break; }
    }
}

fn glyph(ch: char) -> [u8; 7] {
    match ch.to_ascii_uppercase() {
        'A' => [0b01110, 0b10001, 0b10001, 0b11111, 0b10001, 0b10001, 0b10001],
        'B' => [0b11110, 0b10001, 0b11110, 0b10001, 0b10001, 0b10001, 0b11110],
        'C' => [0b01110, 0b10001, 0b10000, 0b10000, 0b10000, 0b10001, 0b01110],
        'E' => [0b11111, 0b10000, 0b11110, 0b10000, 0b10000, 0b10000, 0b11111],
        'L' => [0b10000, 0b10000, 0b10000, 0b10000, 0b10000, 0b10000, 0b11111],
        'M' => [0b10001, 0b11011, 0b10101, 0b10001, 0b10001, 0b10001, 0b10001],
        'O' => [0b01110, 0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b01110],
        'T' => [0b11111, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100],
        '0' => [0b01110, 0b10001, 0b10011, 0b10101, 0b11001, 0b10001, 0b01110],
        '1' => [0b00100, 0b01100, 0b00100, 0b00100, 0b00100, 0b00100, 0b01110],
        ' ' => [0, 0, 0, 0, 0, 0, 0],
        _ => [0b11111, 0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b11111],
    }
}

fn inside_round(lx: f32, ly: f32, w: f32, h: f32, radius: f32) -> bool {
    if radius <= 0.5 { return true; }
    let px = lx + 0.5;
    let py = ly + 0.5;
    let cx = px.clamp(radius, (w - radius).max(radius));
    let cy = py.clamp(radius, (h - radius).max(radius));
    let dx = px - cx;
    let dy = py - cy;
    dx * dx + dy * dy <= radius * radius
}

fn paint_cpu(dst: &mut [u8], dw: u32, dh: u32, draws: &[Draw]) {
    for d in draws {
        let has_round = d.radius > 0.5;
        let has_bg = d.color[3] > 0.004;
        for ly in 0..d.h {
            let y = d.y + ly as i32;
            if y < 0 || y as u32 >= dh {
                continue;
            }
            let ty = if d.th > 0 {
                let fy = (ly as f32 + 0.5) / d.h as f32;
                let fy = if d.flip_y { 1.0 - fy } else { fy };
                let v = d.v0 + (d.v1 - d.v0) * fy;
                ((v * d.th as f32).floor() as i32).clamp(0, d.th as i32 - 1) as u32
            } else {
                0
            };
            for lx in 0..d.w {
                if has_round && !inside_round(lx as f32, ly as f32, d.w as f32, d.h as f32, d.radius) {
                    continue;
                }
                let x = d.x + lx as i32;
                if x < 0 || x as u32 >= dw {
                    continue;
                }
                let di = ((y as u32 * dw + x as u32) * 4) as usize;
                if let Some(tex) = &d.tex {
                    if d.tw > 0 && d.th > 0 {
                        let fx = (lx as f32 + 0.5) / d.w as f32;
                        let u = d.u0 + (d.u1 - d.u0) * fx;
                        let tx = ((u * d.tw as f32).floor() as i32).clamp(0, d.tw as i32 - 1) as u32;
                        let i = ((ty * d.tw + tx) * 4) as usize;
                        if i + 3 < tex.len() {
                            let ta_u8 = tex[i + 3];
                            if ta_u8 == 255 && !has_bg && d.opacity >= 0.999 {
                                dst[di] = tex[i];
                                dst[di + 1] = tex[i + 1];
                                dst[di + 2] = tex[i + 2];
                                dst[di + 3] = 255;
                                continue;
                            }
                            let tr = tex[i] as f32 / 255.0;
                            let tg = tex[i + 1] as f32 / 255.0;
                            let tb = tex[i + 2] as f32 / 255.0;
                            let ta = (ta_u8 as f32 / 255.0) * d.opacity;
                            let src = if has_bg {
                                let (r, g, b, a) = over(tr, tg, tb, ta, d.color[0], d.color[1], d.color[2], d.color[3]);
                                [r, g, b, a]
                            } else {
                                [tr, tg, tb, ta]
                            };
                            let dr = dst[di] as f32 / 255.0;
                            let dg = dst[di + 1] as f32 / 255.0;
                            let db = dst[di + 2] as f32 / 255.0;
                            let da = dst[di + 3] as f32 / 255.0;
                            let (r, g, b, a) = over(src[0], src[1], src[2], src[3], dr, dg, db, da);
                            dst[di] = (r * 255.0).round().clamp(0.0, 255.0) as u8;
                            dst[di + 1] = (g * 255.0).round().clamp(0.0, 255.0) as u8;
                            dst[di + 2] = (b * 255.0).round().clamp(0.0, 255.0) as u8;
                            dst[di + 3] = (a * 255.0).round().clamp(0.0, 255.0) as u8;
                            continue;
                        }
                    }
                }
                if !has_bg {
                    continue;
                }
                let src = d.color;
                let dr = dst[di] as f32 / 255.0;
                let dg = dst[di + 1] as f32 / 255.0;
                let db = dst[di + 2] as f32 / 255.0;
                let da = dst[di + 3] as f32 / 255.0;
                let (r, g, b, a) = over(src[0], src[1], src[2], src[3], dr, dg, db, da);
                dst[di] = (r * 255.0).round().clamp(0.0, 255.0) as u8;
                dst[di + 1] = (g * 255.0).round().clamp(0.0, 255.0) as u8;
                dst[di + 2] = (b * 255.0).round().clamp(0.0, 255.0) as u8;
                dst[di + 3] = (a * 255.0).round().clamp(0.0, 255.0) as u8;
            }
        }
    }
}

fn over(sr: f32, sg: f32, sb: f32, sa: f32, dr: f32, dg: f32, db: f32, da: f32) -> (f32, f32, f32, f32) {
    let inv = 1.0 - sa;
    let oa = sa + da * inv;
    let chan = |s: f32, d: f32| if oa > 0.0 { (s * sa + d * da * inv) / oa } else { 0.0 };
    (chan(sr, dr), chan(sg, dg), chan(sb, db), oa)
}

fn paint_gpu(g: &'static vk::Gpu, dw: u32, dh: u32, draws: &[Draw]) -> Result<Vec<u8>, String> {
    let spirv = spirv::composite_shader();
    let dst = g.buffer((dw as usize) * (dh as usize) * 4, 0x20)?;
    let dummy = g.buffer(4, 0x20)?;
    for d in draws {
        if d.x < 0 || d.y < 0 || d.w == 0 || d.h == 0 {
            continue;
        }
        let mut push = [0u8; 60];
        write_u32(&mut push, 0, dw);
        write_u32(&mut push, 4, dh);
        write_u32(&mut push, 8, d.x as u32);
        write_u32(&mut push, 12, d.y as u32);
        write_u32(&mut push, 16, d.w);
        write_u32(&mut push, 20, d.h);
        write_f32(&mut push, 24, d.color[0]);
        write_f32(&mut push, 28, d.color[1]);
        write_f32(&mut push, 32, d.color[2]);
        write_f32(&mut push, 36, d.color[3]);
        write_f32(&mut push, 40, d.radius);
        let owned = if let Some(tex) = &d.tex {
            let b = g.buffer(tex.len().max(4), 0x20)?;
            unsafe { std::ptr::copy_nonoverlapping(tex.as_ptr(), b.ptr, tex.len()) };
            Some(b)
        } else {
            None
        };
        let handle = owned.as_ref().map(|b| b.buffer).unwrap_or(dummy.buffer);
        write_u32(&mut push, 44, u32::from(owned.is_some()));
        write_u32(&mut push, 48, d.tw.max(1));
        write_u32(&mut push, 52, d.th.max(1));
        write_u32(&mut push, 56, d.tw.max(1));
        let groups = [(d.w + 7) / 8, (d.h + 7) / 8, 1];
        g.dispatch(&spirv, &[dst.buffer, handle], &push, groups)?;
    }
    let n = (dw as usize) * (dh as usize) * 4;
    let mut out = vec![0u8; n.min(dst.size)];
    unsafe { std::ptr::copy_nonoverlapping(dst.ptr, out.as_mut_ptr(), out.len()) };
    Ok(out)
}

fn write_u32(b: &mut [u8], at: usize, v: u32) { b[at..at + 4].copy_from_slice(&v.to_le_bytes()); }
fn write_f32(b: &mut [u8], at: usize, v: f32) { b[at..at + 4].copy_from_slice(&v.to_le_bytes()); }

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn textured_layer_respects_opacity_in_paint_cpu() {
        // White 4x4 RGBA texture composited at 50% opacity onto a black canvas must yield ~128 grey, not 255 white.
        let mut dst = vec![0u8; 4 * 4 * 4];
        for px in dst.chunks_exact_mut(4) {
            px[3] = 255;
        }
        let tex = vec![255u8; 4 * 4 * 4];
        let d = Draw {
            x: 0,
            y: 0,
            w: 4,
            h: 4,
            color: [0.0; 4],
            radius: 0.0,
            opacity: 0.5,
            tex: Some(tex),
            tw: 4,
            th: 4,
            u0: 0.0,
            v0: 0.0,
            u1: 1.0,
            v1: 1.0,
            flip_y: false,
        };
        paint_cpu(&mut dst, 4, 4, &[d]);
        assert!((dst[0] as i32 - 128).abs() <= 2, "expected ~128 after 0.5 opacity blend, got {}", dst[0]);
    }

    #[test]
    fn scale_zero_transform_hides_layer() {
        let mut t = layer::CATransform3D::identity();
        t.m11 = 0.0;
        t.m22 = 0.0;
        let (sx, sy) = transform_scale_xy(&t);
        assert_eq!(sx, 0.0);
        assert_eq!(sy, 0.0);
        // Uninitialized all-zero struct still defaults to (1, 1).
        let zero = layer::CATransform3D {
            m11: 0.0, m12: 0.0, m13: 0.0, m14: 0.0,
            m21: 0.0, m22: 0.0, m23: 0.0, m24: 0.0,
            m31: 0.0, m32: 0.0, m33: 0.0, m34: 0.0,
            m41: 0.0, m42: 0.0, m43: 0.0, m44: 0.0,
        };
        assert_eq!(transform_scale_xy(&zero), (1.0, 1.0));
    }

    #[test]
    fn contents_gravity_center_and_aspect() {
        let (nx, ny, nw, nh, ..) = apply_contents_gravity("center", 0, 0, 200, 100, 32, 32, 1.0, 0.0, 0.0, 1.0, 1.0);
        assert_eq!((nx, ny, nw, nh), (84, 34, 32, 32));
        let (ax, ay, aw, ah, ..) = apply_contents_gravity("resizeAspect", 0, 0, 200, 100, 400, 400, 1.0, 0.0, 0.0, 1.0, 1.0);
        assert_eq!((ax, ay, aw, ah), (50, 0, 100, 100));
    }

    #[test]
    fn incremental_composite_skips_unchanged_and_matches_full_on_partial_change() {
        use crate::frameworks::coregraphics::cg::geom::{CGPoint, CGRect, CGSize};
        use crate::frameworks::objc;
        super::super::ensure();
        let root = unsafe { objc::msg_send(objc::class_by_name("CALayer"), "layer", &[]) };
        let child = unsafe { objc::msg_send(objc::class_by_name("CALayer"), "layer", &[]) };
        layer::with_mut(root, |l| {
            l.bounds = CGRect { origin: CGPoint { x: 0.0, y: 0.0 }, size: CGSize { width: 64.0, height: 64.0 } };
            l.position = CGPoint { x: 32.0, y: 32.0 };
            l.bg = [0.1, 0.2, 0.3, 1.0];
            l.opaque = true;
            l.kids.push(child);
        });
        layer::with_mut(child, |l| {
            l.parent = root;
            l.bounds = CGRect { origin: CGPoint { x: 0.0, y: 0.0 }, size: CGSize { width: 10.0, height: 10.0 } };
            l.position = CGPoint { x: 15.0, y: 15.0 };
            l.bg = [1.0, 0.0, 0.0, 1.0];
            l.opaque = true;
        });
        let key = 0xfeed_cafe_0001u64;
        invalidate_composite_cache(key);
        let mut buf = vec![0u8; 64 * 64 * 4];
        let r1 = composite_incremental_scaled(key, root, 64, 64, 1.0, None, &mut buf, 64 * 4, false);
        assert_eq!(r1, CompositeOutcome::Updated([0, 0, 64, 64]));
        // Second call with zero changes MUST skip completely.
        let r2 = composite_incremental_scaled(key, root, 64, 64, 1.0, None, &mut buf, 64 * 4, false);
        assert_eq!(r2, CompositeOutcome::Unchanged);
        // Move only the 10x10 child slightly and change its color -> partial dirty rect,
        // and output MUST be bit-for-bit identical to a fresh full composite!
        layer::with_mut(child, |l| {
            l.position = CGPoint { x: 20.0, y: 15.0 };
            l.bg = [0.0, 1.0, 0.0, 1.0];
        });
        let r3 = composite_incremental_scaled(key, root, 64, 64, 1.0, None, &mut buf, 64 * 4, false);
        assert_eq!(r3, CompositeOutcome::Updated([10, 10, 15, 10]));
        let mut full_buf = vec![0u8; 64 * 64 * 4];
        composite_into(root, 64, 64, 1.0, &mut full_buf, 64 * 4);
        assert_eq!(buf, full_buf);
        invalidate_composite_cache(key);
    }

    #[test]
    fn p010_x420_iosurface_renders_correctly() {
        use crate::frameworks::corefoundation::cf;
        use crate::frameworks::coregraphics::cg::geom::{CGPoint, CGRect, CGSize};
        use crate::frameworks::iokit;
        use crate::frameworks::objc;
        super::super::ensure();
        let surf = iokit::create_surface(4, 4, 0, 0, 0x78343230); // 'x420' (10-bit P010)
        assert!(!surf.is_null());
        let sb = iokit::bytes_of(surf).unwrap();
        assert_eq!(sb.plane_count, 2);
        // Fill Y with ~235 (bright white luma in MSB of u16: 235 << 8 = 0xeb00) and neutral UV (128 << 8 = 0x8000).
        unsafe {
            let y_ptr = sb.ptr.add(sb.plane_offsets[0]);
            for row in 0..4 {
                for x in 0..4 {
                    (y_ptr.add(row * sb.plane_bprs[0] + x * 2) as *mut u16).write_unaligned(235u16 << 8);
                }
            }
            let uv_ptr = sb.ptr.add(sb.plane_offsets[1]);
            for row in 0..2 {
                for cx in 0..2 {
                    let p = uv_ptr.add(row * sb.plane_bprs[1] + cx * 4) as *mut u16;
                    p.write_unaligned(128u16 << 8);
                    p.add(1).write_unaligned(128u16 << 8);
                }
            }
        }
        let layer = unsafe { objc::msg_send(objc::class_by_name("CALayer"), "layer", &[]) };
        layer::with_mut(layer, |l| {
            l.bounds = CGRect { origin: CGPoint { x: 0.0, y: 0.0 }, size: CGSize { width: 4.0, height: 4.0 } };
            l.position = CGPoint { x: 2.0, y: 2.0 };
            l.contents = surf as u64;
        });
        let mut out = vec![0u8; 4 * 4 * 4];
        composite_into(layer, 4, 4, 1.0, &mut out, 16);
        assert!(out[0] >= 245 && out[1] >= 245 && out[2] >= 245 && out[3] == 255, "expected bright white P010 pixel, got {:?}", &out[0..4]);
        cf::release(surf);
    }

    #[test]
    fn clipped_flipped_layer_samples_correct_uv_band() {
        use crate::frameworks::corefoundation::cf;
        use crate::frameworks::coregraphics::cg::geom::{CGPoint, CGRect, CGSize};
        use crate::frameworks::iokit;
        use crate::frameworks::objc;
        super::super::ensure();
        // 4x4 BGRA IOSurface with distinct solid rows in buffer order:
        // row 0 = blue (0,0,255), row 1 = green (0,255,0), row 2 = yellow (255,255,0), row 3 = red (255,0,0).
        // When flipped vertically (m22 = -1), unclipped screen rows are:
        // y=0: red, y=1: yellow, y=2: green, y=3: blue.
        let surf = iokit::create_surface(4, 4, 4, 16, 0x42475241); // 'BGRA'
        let sb = iokit::bytes_of(surf).unwrap();
        let rows_bgra: [[u8; 4]; 4] = [
            [255, 0, 0, 255],   // row 0: blue
            [0, 255, 0, 255],   // row 1: green
            [0, 255, 255, 255], // row 2: yellow
            [0, 0, 255, 255],   // row 3: red
        ];
        unsafe {
            for (r, bgra) in rows_bgra.iter().enumerate() {
                for c in 0..4 {
                    std::ptr::copy_nonoverlapping(bgra.as_ptr(), sb.ptr.add(r * sb.bpr + c * 4), 4);
                }
            }
        }
        // Clip parent masks to y=1..4 (clipping off the top 1px row y=0).
        let root = unsafe { objc::msg_send(objc::class_by_name("CALayer"), "layer", &[]) };
        let clip_parent = unsafe { objc::msg_send(objc::class_by_name("CALayer"), "layer", &[]) };
        let flipped_child = unsafe { objc::msg_send(objc::class_by_name("CALayer"), "layer", &[]) };
        layer::with_mut(root, |l| {
            l.bounds = CGRect { origin: CGPoint { x: 0.0, y: 0.0 }, size: CGSize { width: 4.0, height: 4.0 } };
            l.position = CGPoint { x: 2.0, y: 2.0 };
            l.kids.push(clip_parent);
        });
        layer::with_mut(clip_parent, |l| {
            l.parent = root;
            l.anchor = CGPoint { x: 0.0, y: 0.0 };
            l.position = CGPoint { x: 0.0, y: 1.0 };
            l.bounds = CGRect { origin: CGPoint { x: 0.0, y: 1.0 }, size: CGSize { width: 4.0, height: 3.0 } };
            l.masks = true;
            l.kids.push(flipped_child);
        });
        layer::with_mut(flipped_child, |l| {
            l.parent = clip_parent;
            l.anchor = CGPoint { x: 0.5, y: 0.5 };
            l.position = CGPoint { x: 2.0, y: 2.0 };
            l.bounds = CGRect { origin: CGPoint { x: 0.0, y: 0.0 }, size: CGSize { width: 4.0, height: 4.0 } };
            l.transform.m22 = -1.0;
            l.contents = surf as u64;
        });
        let mut out = vec![0u8; 4 * 4 * 4];
        composite_into(root, 4, 4, 1.0, &mut out, 16);
        // y=0 is clipped out (transparent); y=1 must be yellow (255,255,0), y=2 green (0,255,0), y=3 blue (0,0,255).
        assert_eq!(&out[0..4], &[0, 0, 0, 0]);
        assert_eq!(&out[16..20], &[255, 255, 0, 255], "y=1 must be yellow, not shifted red");
        assert_eq!(&out[32..36], &[0, 255, 0, 255], "y=2 must be green");
        assert_eq!(&out[48..52], &[0, 0, 255, 255], "y=3 must be blue");
        cf::release(surf);
    }

    /// Layer geometry is in points: on a 2x window a 4x4 layer covers 8x8 pixels.
    #[test]
    fn layer_tree_fills_a_scaled_window() {
        use crate::frameworks::coregraphics::cg::geom::{CGPoint, CGRect, CGSize};
        use crate::frameworks::objc;
        super::super::ensure();
        let layer = unsafe { objc::msg_send(objc::class_by_name("CALayer"), "layer", &[]) };
        layer::with_mut(layer, |l| {
            l.bounds = CGRect { origin: CGPoint { x: 0.0, y: 0.0 }, size: CGSize { width: 4.0, height: 4.0 } };
            l.position = CGPoint { x: 2.0, y: 2.0 };
            l.bg = [1.0, 0.0, 0.0, 1.0];
        });
        for (scale, covered) in [(1.0, 4), (2.0, 8)] {
            let mut out = vec![0u8; 8 * 8 * 4];
            composite_into(layer, 8, 8, scale, &mut out, 32);
            let red = out.chunks_exact(4).filter(|p| p[0] == 255 && p[3] == 255).count();
            assert_eq!(red, covered * covered, "at scale {scale}");
        }
    }
}
