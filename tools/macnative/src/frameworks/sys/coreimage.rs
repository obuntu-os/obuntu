//! CoreImage (`CIImage`, `CIFilter`, `CIContext`, `CIColor`, `CIVector`, `CIDetector`,
//! `CIFeature`, `CIKernel`) executed on Vulkan compute (`metal::vk` + SPIR-V) when available
//! (unless `kCIContextUseSoftwareRenderer` is requested) and AVX2/FMA SIMD on the CPU with a
//! portable scalar fallback.

use super::objc_util::{self as ou, States};
use crate::frameworks::corefoundation::cf::{self, bridge, CFTypeRef};
use crate::frameworks::coregraphics::cg::{
    color as cgcolor,
    context as cgctx,
    geom::{CGAffineTransform, CGPoint, CGRect, CGSize, CG_AFFINE_IDENTITY},
    image as cgimg,
};
use crate::frameworks::corevideo as cv;
use crate::frameworks::metal::{spirv, vk};
use crate::frameworks::services::constant_str;
use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::OnceLock;

// CIFormat integer constants (CIImage.h)
pub const CI_FORMAT_ARGB8: i32 = 264;
pub const CI_FORMAT_BGRA8: i32 = 266;
pub const CI_FORMAT_RGBA8: i32 = 267;
pub const CI_FORMAT_ABGR8: i32 = 268;
pub const CI_FORMAT_RGBAF: i32 = 2312;
pub const CI_FORMAT_L8: i32 = 280;

const INF_EXTENT: f64 = 1.0e9;

fn const_i32(v: i32) -> u64 {
    let cell: &'static mut [i32; 2] = Box::leak(Box::new([v, 0]));
    cell.as_mut_ptr() as u64
}

// ------------------------------------------------------------------ Floating-point image buffer
// Coordinates follow CoreImage's bottom-left origin: pixel (ix, iy) covers
// [x0 + ix, x0 + ix + 1] x [y0 + iy, y0 + iy + 1].

#[derive(Clone)]
pub struct PixF {
    pub x0: i32,
    pub y0: i32,
    pub w: u32,
    pub h: u32,
    /// Straight RGBA floats in [0, 1], length = w * h * 4, row 0 = bottom (y0).
    pub data: Vec<f32>,
}

impl PixF {
    pub fn empty() -> Self {
        PixF { x0: 0, y0: 0, w: 0, h: 0, data: Vec::new() }
    }

    pub fn from_top_down_rgba8(w: u32, h: u32, rgba: &[u8]) -> Self {
        let (wu, hu) = (w as usize, h as usize);
        let mut data = vec![0.0f32; wu * hu * 4];
        let inv = 1.0f32 / 255.0;
        for top_y in 0..hu {
            let bot_y = hu - 1 - top_y;
            let src = &rgba[top_y * wu * 4..(top_y + 1) * wu * 4];
            let dst = &mut data[bot_y * wu * 4..(bot_y + 1) * wu * 4];
            for i in 0..wu * 4 {
                dst[i] = src[i] as f32 * inv;
            }
        }
        PixF { x0: 0, y0: 0, w, h, data }
    }

    pub fn to_top_down_rgba8(&self, rect: CGRect) -> (u32, u32, Vec<u8>) {
        let rx0 = rect.origin.x.floor() as i32;
        let ry0 = rect.origin.y.floor() as i32;
        let rw = (rect.size.width.round() as i32).clamp(0, 16384) as u32;
        let rh = (rect.size.height.round() as i32).clamp(0, 16384) as u32;
        if rw == 0 || rh == 0 {
            return (0, 0, Vec::new());
        }
        let mut out = vec![0u8; (rw as usize) * (rh as usize) * 4];
        for ty in 0..rh as i32 {
            let gy = ry0 + (rh as i32 - 1 - ty);
            for tx in 0..rw as i32 {
                let gx = rx0 + tx;
                let c = self.sample_nearest(gx, gy);
                let dst = ((ty as usize) * (rw as usize) + (tx as usize)) * 4;
                out[dst] = (c[0].clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
                out[dst + 1] = (c[1].clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
                out[dst + 2] = (c[2].clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
                out[dst + 3] = (c[3].clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
            }
        }
        (rw, rh, out)
    }

    #[inline]
    pub fn sample_nearest(&self, gx: i32, gy: i32) -> [f32; 4] {
        let lx = gx - self.x0;
        let ly = gy - self.y0;
        if lx < 0 || ly < 0 || lx >= self.w as i32 || ly >= self.h as i32 {
            return [0.0; 4];
        }
        let idx = ((ly as usize) * (self.w as usize) + (lx as usize)) * 4;
        [self.data[idx], self.data[idx + 1], self.data[idx + 2], self.data[idx + 3]]
    }

    #[inline]
    pub fn sample_clamped(&self, gx: i32, gy: i32) -> [f32; 4] {
        if self.w == 0 || self.h == 0 {
            return [0.0; 4];
        }
        let lx = (gx - self.x0).clamp(0, self.w as i32 - 1) as usize;
        let ly = (gy - self.y0).clamp(0, self.h as i32 - 1) as usize;
        let idx = (ly * (self.w as usize) + lx) * 4;
        [self.data[idx], self.data[idx + 1], self.data[idx + 2], self.data[idx + 3]]
    }

    pub fn sample_bilinear(&self, x: f64, y: f64, clamp_edge: bool) -> [f32; 4] {
        let fx = x - 0.5;
        let fy = y - 0.5;
        let ix = fx.floor() as i32;
        let iy = fy.floor() as i32;
        let tx = (fx - ix as f64) as f32;
        let ty = (fy - iy as f64) as f32;
        let get = |gx: i32, gy: i32| if clamp_edge { self.sample_clamped(gx, gy) } else { self.sample_nearest(gx, gy) };
        let c00 = get(ix, iy);
        let c10 = get(ix + 1, iy);
        let c01 = get(ix, iy + 1);
        let c11 = get(ix + 1, iy + 1);
        let mut r = [0.0f32; 4];
        for k in 0..4 {
            let a = c00[k] + (c10[k] - c00[k]) * tx;
            let b = c01[k] + (c11[k] - c01[k]) * tx;
            r[k] = a + (b - a) * ty;
        }
        r
    }
}

// ------------------------------------------------------------------ Vulkan SPIR-V + AVX2 SIMD kernels

/// 4x5 affine color matrix: `out[c] = clamp(sum_{k=0..3} m[c][k]*in[k] + bias[c], 0, 1)`.
#[repr(C)]
#[derive(Clone, Copy)]
struct ColorMatrixPush {
    n_pixels: u32,
    r: [f32; 4],
    g: [f32; 4],
    b: [f32; 4],
    a: [f32; 4],
    bias: [f32; 4],
}

fn color_matrix_spirv() -> &'static [u32] {
    static CODE: OnceLock<Vec<u32>> = OnceLock::new();
    CODE.get_or_init(|| {
        use spirv::*;
        let mut m = Mod::new();
        m.cap(1); // Shader
        m.memory_model();
        let void_t = m.ty(OP_TYPE_VOID, &[]);
        let bool_t = m.ty(OP_TYPE_BOOL, &[]);
        let u32t = m.ty(OP_TYPE_INT, &[32, 0]);
        let f32t = m.ty(OP_TYPE_FLOAT, &[32]);
        let v3u = m.ty(OP_TYPE_VECTOR, &[u32t, 3]);
        let ptr_in_v3 = m.ty(OP_TYPE_POINTER, &[1, v3u]); // SC_INPUT = 1
        let ptr_in_u = m.ty(OP_TYPE_POINTER, &[1, u32t]);
        let fn_void = m.ty(OP_TYPE_FUNCTION, &[void_t]);

        // Storage buffers 0 (src f32[]) and 1 (dst f32[])
        let mk_buf = |m: &mut Mod, binding: u32| -> (u32, u32) {
            let arr = m.ty(OP_TYPE_RUNTIME_ARRAY, &[f32t]);
            m.decorate(arr, 6, &[4]); // ArrayStride = 4
            let st = m.ty(OP_TYPE_STRUCT, &[arr]);
            m.member(st, 0, 35, &[0]); // Offset 0
            m.decorate(st, 3, &[]); // BufferBlock
            let ptr_st = m.ty(OP_TYPE_POINTER, &[2, st]); // SC_UNIFORM = 2
            let ptr_f = m.ty(OP_TYPE_POINTER, &[2, f32t]);
            let var = m.global(ptr_st, 2);
            m.decorate(var, 34, &[0]); // DescriptorSet 0
            m.decorate(var, 33, &[binding]); // Binding
            (ptr_f, var)
        };
        let (src_pf, src_var) = mk_buf(&mut m, 0);
        let (dst_pf, dst_var) = mk_buf(&mut m, 1);

        // Push constant block: 1 u32 + 20 f32 = 84 bytes
        let mut fields = vec![u32t];
        fields.resize(21, f32t);
        let push_st = m.ty(OP_TYPE_STRUCT, &fields);
        for i in 0..21u32 {
            m.member(push_st, i, 35, &[i * 4]);
        }
        m.decorate(push_st, 2, &[]); // Block
        let ptr_push = m.ty(OP_TYPE_POINTER, &[9, push_st]); // SC_PUSH = 9
        let ptr_pu = m.ty(OP_TYPE_POINTER, &[9, u32t]);
        let ptr_pf = m.ty(OP_TYPE_POINTER, &[9, f32t]);
        let pc = m.global(ptr_push, 9);

        let gid = m.global(ptr_in_v3, 1);
        m.decorate(gid, 11, &[28]); // BuiltIn GlobalInvocationId

        let u_consts: Vec<u32> = (0..21u32).map(|v| m.cnst(u32t, &[v])).collect();
        let f0 = m.cnst(f32t, &[0.0f32.to_bits()]);
        let f1 = m.cnst(f32t, &[1.0f32.to_bits()]);

        let main = m.id();
        m.entry(5, main, "main", &[gid]);
        m.local_size(main, 64, 1, 1);
        m.begin_fn(main, void_t, fn_void);
        let _entry = m.f(OP_LABEL, None, &[]);

        let gptr = m.f(OP_ACCESS_CHAIN, Some(ptr_in_u), &[gid, u_consts[0]]);
        let idx = m.f(OP_LOAD, Some(u32t), &[gptr]);
        let nptr = m.f(OP_ACCESS_CHAIN, Some(ptr_pu), &[pc, u_consts[0]]);
        let npix = m.f(OP_LOAD, Some(u32t), &[nptr]);
        let in_bounds = m.f(OP_ULESS, Some(bool_t), &[idx, npix]);

        let bb_body = m.id();
        let bb_end = m.id();
        m.fvoid(OP_SELECTION_MERGE, &[bb_end, 0]);
        m.fvoid(OP_BRANCH_COND, &[in_bounds, bb_body, bb_end]);

        m.label(bb_body);
        let base = m.f(OP_IMUL, Some(u32t), &[idx, u_consts[4]]);
        let mut inp = [0u32; 4];
        for c in 0..4 {
            let off = if c == 0 { base } else { m.f(OP_IADD, Some(u32t), &[base, u_consts[c]]) };
            let p = m.f(OP_ACCESS_CHAIN, Some(src_pf), &[src_var, u_consts[0], off]);
            inp[c] = m.f(OP_LOAD, Some(f32t), &[p]);
        }

        for row in 0..4usize {
            let b_idx = u_consts[17 + row];
            let bp = m.f(OP_ACCESS_CHAIN, Some(ptr_pf), &[pc, b_idx]);
            let mut acc = m.f(OP_LOAD, Some(f32t), &[bp]);
            for col in 0..4usize {
                let m_idx = u_consts[1 + row * 4 + col];
                let mp = m.f(OP_ACCESS_CHAIN, Some(ptr_pf), &[pc, m_idx]);
                let mv = m.f(OP_LOAD, Some(f32t), &[mp]);
                let prod = m.f(OP_FMUL, Some(f32t), &[mv, inp[col]]);
                acc = m.f(OP_FADD, Some(f32t), &[acc, prod]);
            }
            // clamp(acc, 0.0, 1.0)
            let gt0 = m.f(OP_FORD_GREATER, Some(bool_t), &[acc, f0]);
            let cl0 = m.f(OP_SELECT, Some(f32t), &[gt0, acc, f0]);
            let gt1 = m.f(OP_FORD_GREATER, Some(bool_t), &[cl0, f1]);
            let cl1 = m.f(OP_SELECT, Some(f32t), &[gt1, f1, cl0]);

            let off = if row == 0 { base } else { m.f(OP_IADD, Some(u32t), &[base, u_consts[row]]) };
            let dp = m.f(OP_ACCESS_CHAIN, Some(dst_pf), &[dst_var, u_consts[0], off]);
            m.fvoid(OP_STORE, &[dp, cl1]);
        }
        m.fvoid(OP_BRANCH, &[bb_end]);

        m.label(bb_end);
        m.fvoid(OP_RETURN, &[]);
        m.fvoid(OP_FUNCTION_END, &[]);
        m.finish()
    })
}

fn try_vulkan_color_matrix(src: &PixF, mat: &ColorMatrixPush) -> Option<PixF> {
    let n = (src.w as usize) * (src.h as usize);
    if n == 0 {
        return Some(src.clone());
    }
    let gpu = vk::gpu()?;
    let byte_len = n * 16;
    let in_buf = gpu.buffer(byte_len, 0).ok()?;
    let out_buf = gpu.buffer(byte_len, 0).ok()?;
    unsafe {
        std::ptr::copy_nonoverlapping(src.data.as_ptr() as *const u8, in_buf.ptr, byte_len);
    }
    let push_bytes = unsafe {
        std::slice::from_raw_parts(mat as *const ColorMatrixPush as *const u8, std::mem::size_of::<ColorMatrixPush>())
    };
    let groups = ((n as u32) + 63) / 64;
    gpu.dispatch(color_matrix_spirv(), &[in_buf.buffer, out_buf.buffer], push_bytes, [groups, 1, 1]).ok()?;
    let mut out = vec![0.0f32; n * 4];
    unsafe {
        std::ptr::copy_nonoverlapping(out_buf.ptr, out.as_mut_ptr() as *mut u8, byte_len);
    }
    Some(PixF { x0: src.x0, y0: src.y0, w: src.w, h: src.h, data: out })
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,fma")]
unsafe fn avx2_color_matrix(src: &[f32], dst: &mut [f32], mat: &ColorMatrixPush) {
    use std::arch::x86_64::*;
    let rows = [mat.r, mat.g, mat.b, mat.a];
    let z = _mm_setzero_ps();
    let one = _mm_set1_ps(1.0);
    // Load transposed columns of the 4x4 matrix so 1 SIMD FMA computes all 4 output channels per pixel!
    let col0 = _mm_set_ps(rows[3][0], rows[2][0], rows[1][0], rows[0][0]);
    let col1 = _mm_set_ps(rows[3][1], rows[2][1], rows[1][1], rows[0][1]);
    let col2 = _mm_set_ps(rows[3][2], rows[2][2], rows[1][2], rows[0][2]);
    let col3 = _mm_set_ps(rows[3][3], rows[2][3], rows[1][3], rows[0][3]);
    let bias = _mm_set_ps(mat.bias[3], mat.bias[2], mat.bias[1], mat.bias[0]);

    // 2 pixels (8 floats) per 256-bit AVX2 iteration!
    let col0_2 = _mm256_set_m128(col0, col0);
    let col1_2 = _mm256_set_m128(col1, col1);
    let col2_2 = _mm256_set_m128(col2, col2);
    let col3_2 = _mm256_set_m128(col3, col3);
    let bias_2 = _mm256_set_m128(bias, bias);
    let z2 = _mm256_setzero_ps();
    let one2 = _mm256_set1_ps(1.0);

    let n = src.len() / 4;
    let mut i = 0;
    while i + 2 <= n {
        let p = _mm256_loadu_ps(src.as_ptr().add(i * 4));
        let r = _mm256_shuffle_ps(p, p, 0x00);
        let g = _mm256_shuffle_ps(p, p, 0x55);
        let b = _mm256_shuffle_ps(p, p, 0xaa);
        let a = _mm256_shuffle_ps(p, p, 0xff);
        let mut acc = _mm256_fmadd_ps(col0_2, r, bias_2);
        acc = _mm256_fmadd_ps(col1_2, g, acc);
        acc = _mm256_fmadd_ps(col2_2, b, acc);
        acc = _mm256_fmadd_ps(col3_2, a, acc);
        acc = _mm256_min_ps(_mm256_max_ps(acc, z2), one2);
        _mm256_storeu_ps(dst.as_mut_ptr().add(i * 4), acc);
        i += 2;
    }
    if i < n {
        let p = _mm_loadu_ps(src.as_ptr().add(i * 4));
        let r = _mm_shuffle_ps(p, p, 0x00);
        let g = _mm_shuffle_ps(p, p, 0x55);
        let b = _mm_shuffle_ps(p, p, 0xaa);
        let a = _mm_shuffle_ps(p, p, 0xff);
        let mut acc = _mm_fmadd_ps(col0, r, bias);
        acc = _mm_fmadd_ps(col1, g, acc);
        acc = _mm_fmadd_ps(col2, b, acc);
        acc = _mm_fmadd_ps(col3, a, acc);
        acc = _mm_min_ps(_mm_max_ps(acc, z), one);
        _mm_storeu_ps(dst.as_mut_ptr().add(i * 4), acc);
    }
}

fn cpu_color_matrix(src: &PixF, mat: &ColorMatrixPush) -> PixF {
    let mut out = vec![0.0f32; src.data.len()];
    #[cfg(target_arch = "x86_64")]
    if is_x86_feature_detected!("avx2") && is_x86_feature_detected!("fma") {
        unsafe { avx2_color_matrix(&src.data, &mut out, mat) };
        return PixF { x0: src.x0, y0: src.y0, w: src.w, h: src.h, data: out };
    }
    let rows = [mat.r, mat.g, mat.b, mat.a];
    for (sp, dp) in src.data.chunks_exact(4).zip(out.chunks_exact_mut(4)) {
        for r in 0..4 {
            let v = rows[r][0] * sp[0] + rows[r][1] * sp[1] + rows[r][2] * sp[2] + rows[r][3] * sp[3] + mat.bias[r];
            dp[r] = v.clamp(0.0, 1.0);
        }
    }
    PixF { x0: src.x0, y0: src.y0, w: src.w, h: src.h, data: out }
}

fn apply_color_matrix(src: &PixF, mat: &ColorMatrixPush, use_vulkan: bool) -> PixF {
    if use_vulkan {
        if let Some(gpu_res) = try_vulkan_color_matrix(src, mat) {
            return gpu_res;
        }
    }
    cpu_color_matrix(src, mat)
}

fn gaussian_blur(src: &PixF, sigma: f64) -> PixF {
    if sigma <= 0.1 || src.w == 0 || src.h == 0 {
        return src.clone();
    }
    let rad = ((sigma * 3.0).ceil() as i32).clamp(1, 64);
    let mut weights = Vec::with_capacity((2 * rad + 1) as usize);
    let mut sum = 0.0f32;
    let denom = (2.0 * sigma * sigma) as f32;
    for k in -rad..=rad {
        let w = (-((k * k) as f32) / denom).exp();
        weights.push(w);
        sum += w;
    }
    for w in &mut weights {
        *w /= sum;
    }
    let (w, h) = (src.w as i32, src.h as i32);
    let wu = src.w as usize;
    let mut tmp = vec![0.0f32; src.data.len()];
    // Horizontal pass
    for y in 0..h {
        for x in 0..w {
            let mut acc = [0.0f32; 4];
            for k in -rad..=rad {
                let sx = (x + k).clamp(0, w - 1) as usize;
                let off = (y as usize * wu + sx) * 4;
                let wt = weights[(k + rad) as usize];
                for c in 0..4 {
                    acc[c] += src.data[off + c] * wt;
                }
            }
            let doff = (y as usize * wu + x as usize) * 4;
            tmp[doff..doff + 4].copy_from_slice(&acc);
        }
    }
    // Vertical pass
    let mut out = vec![0.0f32; src.data.len()];
    for y in 0..h {
        for x in 0..w {
            let mut acc = [0.0f32; 4];
            for k in -rad..=rad {
                let sy = (y + k).clamp(0, h - 1) as usize;
                let off = (sy * wu + x as usize) * 4;
                let wt = weights[(k + rad) as usize];
                for c in 0..4 {
                    acc[c] += tmp[off + c] * wt;
                }
            }
            let doff = (y as usize * wu + x as usize) * 4;
            out[doff..doff + 4].copy_from_slice(&acc);
        }
    }
    PixF { x0: src.x0, y0: src.y0, w: src.w, h: src.h, data: out }
}

fn box_blur(src: &PixF, radius: f64) -> PixF {
    let rad = ((radius * 0.5).round() as i32).clamp(0, 64);
    if rad == 0 || src.w == 0 || src.h == 0 {
        return src.clone();
    }
    let (w, h, wu) = (src.w as i32, src.h as i32, src.w as usize);
    let inv = 1.0f32 / (2 * rad + 1) as f32;
    let mut tmp = vec![0.0f32; src.data.len()];
    for y in 0..h {
        for x in 0..w {
            let mut acc = [0.0f32; 4];
            for k in -rad..=rad {
                let sx = (x + k).clamp(0, w - 1) as usize;
                let off = (y as usize * wu + sx) * 4;
                for c in 0..4 {
                    acc[c] += src.data[off + c];
                }
            }
            let doff = (y as usize * wu + x as usize) * 4;
            for c in 0..4 {
                tmp[doff + c] = acc[c] * inv;
            }
        }
    }
    let mut out = vec![0.0f32; src.data.len()];
    for y in 0..h {
        for x in 0..w {
            let mut acc = [0.0f32; 4];
            for k in -rad..=rad {
                let sy = (y + k).clamp(0, h - 1) as usize;
                let off = (sy * wu + x as usize) * 4;
                for c in 0..4 {
                    acc[c] += tmp[off + c];
                }
            }
            let doff = (y as usize * wu + x as usize) * 4;
            for c in 0..4 {
                out[doff + c] = acc[c] * inv;
            }
        }
    }
    PixF { x0: src.x0, y0: src.y0, w: src.w, h: src.h, data: out }
}

// ------------------------------------------------------------------ CIColor & CIVector

#[derive(Default, Clone)]
struct ColorState {
    comps: [f64; 4],
}
static COLORS: States<ColorState> = States::new();

fn make_cicolor(r: f64, g: f64, b: f64, a: f64) -> u64 {
    let o = ou::new_inst("CIColor");
    ou::lock(&COLORS.of(o)).comps = [r, g, b, a];
    o
}

fn cicolor_rgba(o: u64) -> [f32; 4] {
    COLORS
        .peek(o)
        .map(|s| {
            let c = ou::lock(&s).comps;
            [c[0] as f32, c[1] as f32, c[2] as f32, c[3] as f32]
        })
        .unwrap_or([0.0, 0.0, 0.0, 1.0])
}

unsafe extern "C" fn col_rgba(_cls: u64, _sel: u64, r: f64, g: f64, b: f64, a: f64) -> u64 {
    make_cicolor(r, g, b, a)
}
unsafe extern "C" fn col_rgb(_cls: u64, _sel: u64, r: f64, g: f64, b: f64) -> u64 {
    make_cicolor(r, g, b, 1.0)
}
unsafe extern "C" fn col_rgba_cs(_cls: u64, _sel: u64, r: f64, g: f64, b: f64, a: f64, _cs: u64) -> u64 {
    make_cicolor(r, g, b, a)
}
unsafe extern "C" fn col_cg(_cls: u64, _sel: u64, cg: u64) -> u64 {
    let c = cgcolor::rgba_of(cg as CFTypeRef);
    make_cicolor(c[0], c[1], c[2], c[3])
}
unsafe extern "C" fn col_str(_cls: u64, _sel: u64, s: u64) -> u64 {
    let nums: Vec<f64> = ou::text(s).split_whitespace().filter_map(|p| p.parse().ok()).collect();
    make_cicolor(
        nums.first().copied().unwrap_or(0.0),
        nums.get(1).copied().unwrap_or(0.0),
        nums.get(2).copied().unwrap_or(0.0),
        nums.get(3).copied().unwrap_or(1.0),
    )
}
unsafe extern "C" fn col_black(_c: u64, _s: u64) -> u64 { make_cicolor(0.0, 0.0, 0.0, 1.0) }
unsafe extern "C" fn col_white(_c: u64, _s: u64) -> u64 { make_cicolor(1.0, 1.0, 1.0, 1.0) }
unsafe extern "C" fn col_gray(_c: u64, _s: u64) -> u64 { make_cicolor(0.5, 0.5, 0.5, 1.0) }
unsafe extern "C" fn col_red(_c: u64, _s: u64) -> u64 { make_cicolor(1.0, 0.0, 0.0, 1.0) }
unsafe extern "C" fn col_green(_c: u64, _s: u64) -> u64 { make_cicolor(0.0, 1.0, 0.0, 1.0) }
unsafe extern "C" fn col_blue(_c: u64, _s: u64) -> u64 { make_cicolor(0.0, 0.0, 1.0, 1.0) }
unsafe extern "C" fn col_clear(_c: u64, _s: u64) -> u64 { make_cicolor(0.0, 0.0, 0.0, 0.0) }

unsafe extern "C" fn col_init_rgba(this: u64, _sel: u64, r: f64, g: f64, b: f64, a: f64) -> u64 {
    ou::lock(&COLORS.of(this)).comps = [r, g, b, a];
    this
}
unsafe extern "C" fn col_init_cg(this: u64, _sel: u64, cg: u64) -> u64 {
    ou::lock(&COLORS.of(this)).comps = cgcolor::rgba_of(cg as CFTypeRef);
    this
}
unsafe extern "C" fn col_get_r(this: u64, _s: u64) -> f64 { ou::lock(&COLORS.of(this)).comps[0] }
unsafe extern "C" fn col_get_g(this: u64, _s: u64) -> f64 { ou::lock(&COLORS.of(this)).comps[1] }
unsafe extern "C" fn col_get_b(this: u64, _s: u64) -> f64 { ou::lock(&COLORS.of(this)).comps[2] }
unsafe extern "C" fn col_get_a(this: u64, _s: u64) -> f64 { ou::lock(&COLORS.of(this)).comps[3] }
unsafe extern "C" fn col_ncomps(_this: u64, _s: u64) -> usize { 4 }
unsafe extern "C" fn col_str_rep(this: u64, _s: u64) -> u64 {
    let c = ou::lock(&COLORS.of(this)).comps;
    ou::ns(&format!("{} {} {} {}", c[0], c[1], c[2], c[3]))
}

#[derive(Default, Clone)]
struct VecState {
    vals: Vec<f64>,
}
static VECTORS: States<VecState> = States::new();

fn make_civector(vals: Vec<f64>) -> u64 {
    let o = ou::new_inst("CIVector");
    ou::lock(&VECTORS.of(o)).vals = vals;
    o
}

fn civector_vals(o: u64, def: [f32; 4]) -> [f32; 4] {
    let Some(st) = VECTORS.peek(o) else { return def };
    let v = &ou::lock(&st).vals;
    [
        v.first().copied().map(|x| x as f32).unwrap_or(def[0]),
        v.get(1).copied().map(|x| x as f32).unwrap_or(def[1]),
        v.get(2).copied().map(|x| x as f32).unwrap_or(def[2]),
        v.get(3).copied().map(|x| x as f32).unwrap_or(def[3]),
    ]
}

unsafe extern "C" fn vec_vals(_cls: u64, _sel: u64, ptr: *const f64, n: usize) -> u64 {
    let v = if ptr.is_null() || n == 0 {
        Vec::new()
    } else {
        unsafe { std::slice::from_raw_parts(ptr, n) }.to_vec()
    };
    make_civector(v)
}
unsafe extern "C" fn vec_x(_c: u64, _s: u64, x: f64) -> u64 { make_civector(vec![x]) }
unsafe extern "C" fn vec_xy(_c: u64, _s: u64, x: f64, y: f64) -> u64 { make_civector(vec![x, y]) }
unsafe extern "C" fn vec_xyz(_c: u64, _s: u64, x: f64, y: f64, z: f64) -> u64 { make_civector(vec![x, y, z]) }
unsafe extern "C" fn vec_xyzw(_c: u64, _s: u64, x: f64, y: f64, z: f64, w: f64) -> u64 { make_civector(vec![x, y, z, w]) }
unsafe extern "C" fn vec_pt(_c: u64, _s: u64, p: CGPoint) -> u64 { make_civector(vec![p.x, p.y]) }
unsafe extern "C" fn vec_sz(_c: u64, _s: u64, s: CGSize) -> u64 { make_civector(vec![s.width, s.height]) }
unsafe extern "C" fn vec_rect(_c: u64, _s: u64, r: CGRect) -> u64 {
    make_civector(vec![r.origin.x, r.origin.y, r.size.width, r.size.height])
}
unsafe extern "C" fn vec_aff(_c: u64, _s: u64, t: CGAffineTransform) -> u64 {
    make_civector(vec![t.a, t.b, t.c, t.d, t.tx, t.ty])
}
unsafe extern "C" fn vec_str(_c: u64, _s: u64, s: u64) -> u64 {
    let vals: Vec<f64> = ou::text(s)
        .trim_matches(['[', ']'])
        .split(|c: char| c.is_whitespace() || c == ',')
        .filter(|p| !p.is_empty())
        .filter_map(|p| p.parse().ok())
        .collect();
    make_civector(vals)
}
unsafe extern "C" fn vec_init_vals(this: u64, _sel: u64, ptr: *const f64, n: usize) -> u64 {
    let v = if ptr.is_null() || n == 0 {
        Vec::new()
    } else {
        unsafe { std::slice::from_raw_parts(ptr, n) }.to_vec()
    };
    ou::lock(&VECTORS.of(this)).vals = v;
    this
}
unsafe extern "C" fn vec_count(this: u64, _s: u64) -> usize { ou::lock(&VECTORS.of(this)).vals.len() }
unsafe extern "C" fn vec_at(this: u64, _s: u64, i: usize) -> f64 {
    ou::lock(&VECTORS.of(this)).vals.get(i).copied().unwrap_or(0.0)
}
unsafe extern "C" fn vec_gx(this: u64, _s: u64) -> f64 { unsafe { vec_at(this, 0, 0) } }
unsafe extern "C" fn vec_gy(this: u64, _s: u64) -> f64 { unsafe { vec_at(this, 0, 1) } }
unsafe extern "C" fn vec_gz(this: u64, _s: u64) -> f64 { unsafe { vec_at(this, 0, 2) } }
unsafe extern "C" fn vec_gw(this: u64, _s: u64) -> f64 { unsafe { vec_at(this, 0, 3) } }
unsafe extern "C" fn vec_cgpoint(this: u64, _s: u64) -> CGPoint {
    CGPoint { x: unsafe { vec_at(this, 0, 0) }, y: unsafe { vec_at(this, 0, 1) } }
}
unsafe extern "C" fn vec_cgsize(this: u64, _s: u64) -> CGSize {
    CGSize { width: unsafe { vec_at(this, 0, 0) }, height: unsafe { vec_at(this, 0, 1) } }
}
unsafe extern "C" fn vec_cgrect(this: u64, _s: u64) -> CGRect {
    CGRect {
        origin: CGPoint { x: unsafe { vec_at(this, 0, 0) }, y: unsafe { vec_at(this, 0, 1) } },
        size: CGSize { width: unsafe { vec_at(this, 0, 2) }, height: unsafe { vec_at(this, 0, 3) } },
    }
}

// ------------------------------------------------------------------ CIImage recipe DAG

#[derive(Clone)]
enum Recipe {
    Empty,
    Pixels(PixF),
    Constant([f32; 4]),
    Crop(Box<Recipe>, CGRect),
    Clamp(Box<Recipe>, CGRect),
    Transform(Box<Recipe>, CGAffineTransform),
    ColorMat(Box<Recipe>, ColorMatrixPush),
    Gamma(Box<Recipe>, f32),
    Gaussian(Box<Recipe>, f64),
    BoxBlur(Box<Recipe>, f64),
    Sharpen(Box<Recipe>, f32, f64),
    Composite { mode: u8, fg: Box<Recipe>, bg: Box<Recipe> }, // 0=SrcOver, 1=Add, 2=Mul, 3=Screen
    LinearGrad { p0: [f64; 2], p1: [f64; 2], c0: [f32; 4], c1: [f32; 4] },
    RadialGrad { center: [f64; 2], r0: f64, r1: f64, c0: [f32; 4], c1: [f32; 4] },
    Checker { center: [f64; 2], c0: [f32; 4], c1: [f32; 4], width: f64 },
}

impl Default for Recipe {
    fn default() -> Self {
        Recipe::Empty
    }
}

fn invert_affine(t: CGAffineTransform) -> Option<CGAffineTransform> {
    let det = t.a * t.d - t.b * t.c;
    if det.abs() < 1e-12 {
        return None;
    }
    let inv = 1.0 / det;
    let a = t.d * inv;
    let b = -t.b * inv;
    let c = -t.c * inv;
    let d = t.a * inv;
    let tx = -(a * t.tx + c * t.ty);
    let ty = -(b * t.tx + d * t.ty);
    Some(CGAffineTransform { a, b, c, d, tx, ty })
}

fn transform_rect(r: CGRect, t: CGAffineTransform) -> CGRect {
    if r.size.width >= INF_EXTENT * 0.5 || r.size.height >= INF_EXTENT * 0.5 {
        return r;
    }
    let corners = [
        (r.origin.x, r.origin.y),
        (r.origin.x + r.size.width, r.origin.y),
        (r.origin.x, r.origin.y + r.size.height),
        (r.origin.x + r.size.width, r.origin.y + r.size.height),
    ];
    let (mut min_x, mut min_y, mut max_x, mut max_y) = (f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY);
    for (x, y) in corners {
        let nx = t.a * x + t.c * y + t.tx;
        let ny = t.b * x + t.d * y + t.ty;
        min_x = min_x.min(nx);
        min_y = min_y.min(ny);
        max_x = max_x.max(nx);
        max_y = max_y.max(ny);
    }
    CGRect {
        origin: CGPoint { x: min_x, y: min_y },
        size: CGSize { width: (max_x - min_x).max(0.0), height: (max_y - min_y).max(0.0) },
    }
}

fn union_rect(a: CGRect, b: CGRect) -> CGRect {
    if a.size.width <= 0.0 || a.size.height <= 0.0 {
        return b;
    }
    if b.size.width <= 0.0 || b.size.height <= 0.0 {
        return a;
    }
    let x0 = a.origin.x.min(b.origin.x);
    let y0 = a.origin.y.min(b.origin.y);
    let x1 = (a.origin.x + a.size.width).max(b.origin.x + b.size.width);
    let y1 = (a.origin.y + a.size.height).max(b.origin.y + b.size.height);
    CGRect { origin: CGPoint { x: x0, y: y0 }, size: CGSize { width: x1 - x0, height: y1 - y0 } }
}

fn intersect_rect(a: CGRect, b: CGRect) -> CGRect {
    let x0 = a.origin.x.max(b.origin.x);
    let y0 = a.origin.y.max(b.origin.y);
    let x1 = (a.origin.x + a.size.width).min(b.origin.x + b.size.width);
    let y1 = (a.origin.y + a.size.height).min(b.origin.y + b.size.height);
    if x1 <= x0 || y1 <= y0 {
        CGRect { origin: CGPoint { x: 0.0, y: 0.0 }, size: CGSize { width: 0.0, height: 0.0 } }
    } else {
        CGRect { origin: CGPoint { x: x0, y: y0 }, size: CGSize { width: x1 - x0, height: y1 - y0 } }
    }
}

fn inf_rect() -> CGRect {
    CGRect {
        origin: CGPoint { x: -INF_EXTENT * 0.5, y: -INF_EXTENT * 0.5 },
        size: CGSize { width: INF_EXTENT, height: INF_EXTENT },
    }
}

impl Recipe {
    fn extent(&self) -> CGRect {
        match self {
            Recipe::Empty => CGRect { origin: CGPoint { x: 0.0, y: 0.0 }, size: CGSize { width: 0.0, height: 0.0 } },
            Recipe::Pixels(p) => CGRect {
                origin: CGPoint { x: p.x0 as f64, y: p.y0 as f64 },
                size: CGSize { width: p.w as f64, height: p.h as f64 },
            },
            Recipe::Constant(_) | Recipe::Clamp(_, _) | Recipe::LinearGrad { .. } | Recipe::RadialGrad { .. } | Recipe::Checker { .. } => {
                inf_rect()
            }
            Recipe::Crop(inner, r) => intersect_rect(inner.extent(), *r),
            Recipe::Transform(inner, t) => transform_rect(inner.extent(), *t),
            Recipe::ColorMat(inner, _) | Recipe::Gamma(inner, _) | Recipe::Sharpen(inner, _, _) => inner.extent(),
            Recipe::Gaussian(inner, _) | Recipe::BoxBlur(inner, _) => inner.extent(),
            Recipe::Composite { fg, bg, .. } => union_rect(fg.extent(), bg.extent()),
        }
    }

    fn eval(&self, roi: CGRect, use_vulkan: bool) -> PixF {
        let rx0 = roi.origin.x.floor() as i32;
        let ry0 = roi.origin.y.floor() as i32;
        let rw = (roi.size.width.round() as i32).clamp(0, 8192) as u32;
        let rh = (roi.size.height.round() as i32).clamp(0, 8192) as u32;
        if rw == 0 || rh == 0 {
            return PixF::empty();
        }
        match self {
            Recipe::Empty => PixF { x0: rx0, y0: ry0, w: rw, h: rh, data: vec![0.0; (rw * rh * 4) as usize] },
            Recipe::Pixels(p) => {
                if p.x0 == rx0 && p.y0 == ry0 && p.w == rw && p.h == rh {
                    return p.clone();
                }
                let mut data = vec![0.0f32; (rw as usize) * (rh as usize) * 4];
                for iy in 0..rh as i32 {
                    for ix in 0..rw as i32 {
                        let c = p.sample_nearest(rx0 + ix, ry0 + iy);
                        let off = ((iy as usize) * (rw as usize) + (ix as usize)) * 4;
                        data[off..off + 4].copy_from_slice(&c);
                    }
                }
                PixF { x0: rx0, y0: ry0, w: rw, h: rh, data }
            }
            Recipe::Constant(c) => {
                let mut data = Vec::with_capacity((rw * rh * 4) as usize);
                for _ in 0..(rw * rh) {
                    data.extend_from_slice(c);
                }
                PixF { x0: rx0, y0: ry0, w: rw, h: rh, data }
            }
            Recipe::Crop(inner, crop_r) => {
                let sub = intersect_rect(roi, *crop_r);
                let sub_pix = inner.eval(sub, use_vulkan);
                Recipe::Pixels(sub_pix).eval(roi, use_vulkan)
            }
            Recipe::Clamp(inner, clamp_r) => {
                let src = inner.eval(*clamp_r, use_vulkan);
                let mut data = vec![0.0f32; (rw as usize) * (rh as usize) * 4];
                for iy in 0..rh as i32 {
                    for ix in 0..rw as i32 {
                        let c = src.sample_clamped(rx0 + ix, ry0 + iy);
                        let off = ((iy as usize) * (rw as usize) + (ix as usize)) * 4;
                        data[off..off + 4].copy_from_slice(&c);
                    }
                }
                PixF { x0: rx0, y0: ry0, w: rw, h: rh, data }
            }
            Recipe::Transform(inner, t) => {
                let Some(inv) = invert_affine(*t) else {
                    return PixF::empty();
                };
                let src_roi = intersect_rect(transform_rect(roi, inv), inner.extent());
                let src = inner.eval(src_roi, use_vulkan);
                let mut data = vec![0.0f32; (rw as usize) * (rh as usize) * 4];
                for iy in 0..rh as i32 {
                    let dy = (ry0 + iy) as f64 + 0.5;
                    for ix in 0..rw as i32 {
                        let dx = (rx0 + ix) as f64 + 0.5;
                        let sx = inv.a * dx + inv.c * dy + inv.tx;
                        let sy = inv.b * dx + inv.d * dy + inv.ty;
                        let c = src.sample_bilinear(sx, sy, false);
                        let off = ((iy as usize) * (rw as usize) + (ix as usize)) * 4;
                        data[off..off + 4].copy_from_slice(&c);
                    }
                }
                PixF { x0: rx0, y0: ry0, w: rw, h: rh, data }
            }
            Recipe::ColorMat(inner, mat) => {
                let src = inner.eval(roi, use_vulkan);
                let mut m = *mat;
                m.n_pixels = src.w * src.h;
                apply_color_matrix(&src, &m, use_vulkan)
            }
            Recipe::Gamma(inner, power) => {
                let mut src = inner.eval(roi, use_vulkan);
                let p = *power;
                for px in src.data.chunks_exact_mut(4) {
                    px[0] = px[0].max(0.0).powf(p).min(1.0);
                    px[1] = px[1].max(0.0).powf(p).min(1.0);
                    px[2] = px[2].max(0.0).powf(p).min(1.0);
                }
                src
            }
            Recipe::Gaussian(inner, sigma) => {
                let src = inner.eval(roi, use_vulkan);
                gaussian_blur(&src, *sigma)
            }
            Recipe::BoxBlur(inner, rad) => {
                let src = inner.eval(roi, use_vulkan);
                box_blur(&src, *rad)
            }
            Recipe::Sharpen(inner, amount, rad) => {
                let src = inner.eval(roi, use_vulkan);
                let blurred = gaussian_blur(&src, (*rad).max(1.0));
                let mut out = src.data.clone();
                let k = *amount;
                for (o, b) in out.chunks_exact_mut(4).zip(blurred.data.chunks_exact(4)) {
                    for c in 0..3 {
                        o[c] = (o[c] + k * (o[c] - b[c])).clamp(0.0, 1.0);
                    }
                }
                PixF { x0: src.x0, y0: src.y0, w: src.w, h: src.h, data: out }
            }
            Recipe::Composite { mode, fg, bg } => {
                let f = fg.eval(roi, use_vulkan);
                let mut b = bg.eval(roi, use_vulkan);
                for (fp, bp) in f.data.chunks_exact(4).zip(b.data.chunks_exact_mut(4)) {
                    let fa = fp[3].clamp(0.0, 1.0);
                    let ba = bp[3].clamp(0.0, 1.0);
                    let oa = fa + ba * (1.0 - fa);
                    if oa <= 1e-6 {
                        bp.copy_from_slice(&[0.0; 4]);
                        continue;
                    }
                    for c in 0..3 {
                        let blended = match mode {
                            1 => (fp[c] * fa + bp[c] * ba).min(1.0), // Addition
                            2 => fp[c] * bp[c] * fa + bp[c] * ba * (1.0 - fa) + fp[c] * fa * (1.0 - ba), // Multiply
                            3 => 1.0 - (1.0 - fp[c] * fa) * (1.0 - bp[c] * ba), // Screen
                            _ => fp[c] * fa + bp[c] * ba * (1.0 - fa), // SourceOver
                        };
                        bp[c] = (blended / oa).clamp(0.0, 1.0);
                    }
                    bp[3] = oa.clamp(0.0, 1.0);
                }
                b
            }
            Recipe::LinearGrad { p0, p1, c0, c1 } => {
                let dx = p1[0] - p0[0];
                let dy = p1[1] - p0[1];
                let len2 = (dx * dx + dy * dy).max(1e-9);
                let mut data = vec![0.0f32; (rw as usize) * (rh as usize) * 4];
                for iy in 0..rh as i32 {
                    let y = (ry0 + iy) as f64 + 0.5;
                    for ix in 0..rw as i32 {
                        let x = (rx0 + ix) as f64 + 0.5;
                        let t = (((x - p0[0]) * dx + (y - p0[1]) * dy) / len2).clamp(0.0, 1.0) as f32;
                        let off = ((iy as usize) * (rw as usize) + (ix as usize)) * 4;
                        for k in 0..4 {
                            data[off + k] = c0[k] + (c1[k] - c0[k]) * t;
                        }
                    }
                }
                PixF { x0: rx0, y0: ry0, w: rw, h: rh, data }
            }
            Recipe::RadialGrad { center, r0, r1, c0, c1 } => {
                let span = (r1 - r0).abs().max(1e-6);
                let mut data = vec![0.0f32; (rw as usize) * (rh as usize) * 4];
                for iy in 0..rh as i32 {
                    let dy = (ry0 + iy) as f64 + 0.5 - center[1];
                    for ix in 0..rw as i32 {
                        let dx = (rx0 + ix) as f64 + 0.5 - center[0];
                        let d = (dx * dx + dy * dy).sqrt();
                        let t = ((d - r0) / span).clamp(0.0, 1.0) as f32;
                        let off = ((iy as usize) * (rw as usize) + (ix as usize)) * 4;
                        for k in 0..4 {
                            data[off + k] = c0[k] + (c1[k] - c0[k]) * t;
                        }
                    }
                }
                PixF { x0: rx0, y0: ry0, w: rw, h: rh, data }
            }
            Recipe::Checker { center, c0, c1, width } => {
                let w = width.max(1.0);
                let mut data = vec![0.0f32; (rw as usize) * (rh as usize) * 4];
                for iy in 0..rh as i32 {
                    let cy = (((ry0 + iy) as f64 - center[1]) / w).floor() as i64;
                    for ix in 0..rw as i32 {
                        let cx = (((rx0 + ix) as f64 - center[0]) / w).floor() as i64;
                        let c = if (cx + cy).rem_euclid(2) == 0 { c0 } else { c1 };
                        let off = ((iy as usize) * (rw as usize) + (ix as usize)) * 4;
                        data[off..off + 4].copy_from_slice(c);
                    }
                }
                PixF { x0: rx0, y0: ry0, w: rw, h: rh, data }
            }
        }
    }
}

// ------------------------------------------------------------------ CIImage

#[derive(Default)]
struct ImageState {
    recipe: Recipe,
    cg_image: CFTypeRef,
    cv_buf: usize,
}
unsafe impl Send for ImageState {}
static IMAGES: States<ImageState> = States::new();

fn make_ciimage(recipe: Recipe) -> u64 {
    let o = ou::new_inst("CIImage");
    ou::lock(&IMAGES.of(o)).recipe = recipe;
    o
}

fn recipe_of(img: u64) -> Recipe {
    IMAGES.peek(img).map(|s| ou::lock(&s).recipe.clone()).unwrap_or(Recipe::Empty)
}

/// Public helper for `sys::vision`: evaluate a `CIImage` to top-down RGBA8 `(width, height, rgba)`.
pub fn render_ciimage_to_rgba(ci_img: u64) -> Option<(u32, u32, Vec<u8>)> {
    let st = IMAGES.peek(ci_img)?;
    let r = ou::lock(&st).recipe.clone();
    let ext = r.extent();
    if ext.size.width <= 0.0 || ext.size.height <= 0.0 || ext.size.width >= INF_EXTENT * 0.5 {
        return None;
    }
    let pix = r.eval(ext, vk::gpu().is_some());
    let (w, h, rgba) = pix.to_top_down_rgba8(ext);
    (w > 0 && h > 0).then_some((w, h, rgba))
}

pub fn cv_pixel_buffer_to_rgba(cv_buf: usize) -> Option<(u32, u32, Vec<u8>)> {
    if cv_buf == 0 {
        return None;
    }
    let lock_fn: extern "C" fn(usize, u64) -> i32 = unsafe { std::mem::transmute(cv::resolve("_CVPixelBufferLockBaseAddress")?) };
    let unlock_fn: extern "C" fn(usize, u64) -> i32 = unsafe { std::mem::transmute(cv::resolve("_CVPixelBufferUnlockBaseAddress")?) };
    let w_fn: extern "C" fn(usize) -> usize = unsafe { std::mem::transmute(cv::resolve("_CVPixelBufferGetWidth")?) };
    let h_fn: extern "C" fn(usize) -> usize = unsafe { std::mem::transmute(cv::resolve("_CVPixelBufferGetHeight")?) };
    let fmt_fn: extern "C" fn(usize) -> u32 = unsafe { std::mem::transmute(cv::resolve("_CVPixelBufferGetPixelFormatType")?) };
    let plane_cnt_fn: extern "C" fn(usize) -> usize = unsafe { std::mem::transmute(cv::resolve("_CVPixelBufferGetPlaneCount")?) };
    let base_fn: extern "C" fn(usize) -> *mut u8 = unsafe { std::mem::transmute(cv::resolve("_CVPixelBufferGetBaseAddress")?) };
    let bpr_fn: extern "C" fn(usize) -> usize = unsafe { std::mem::transmute(cv::resolve("_CVPixelBufferGetBytesPerRow")?) };

    lock_fn(cv_buf, 1);
    let (w, h, fmt) = (w_fn(cv_buf), h_fn(cv_buf), fmt_fn(cv_buf));
    if w == 0 || h == 0 {
        unlock_fn(cv_buf, 1);
        return None;
    }
    let mut rgba = vec![255u8; w * h * 4];
    if plane_cnt_fn(cv_buf) >= 2 {
        let pbase_fn: extern "C" fn(usize, usize) -> *mut u8 =
            unsafe { std::mem::transmute(cv::resolve("_CVPixelBufferGetBaseAddressOfPlane")?) };
        let pbpr_fn: extern "C" fn(usize, usize) -> usize =
            unsafe { std::mem::transmute(cv::resolve("_CVPixelBufferGetBytesPerRowOfPlane")?) };
        let y_ptr = pbase_fn(cv_buf, 0);
        let uv_ptr = pbase_fn(cv_buf, 1);
        let y_bpr = pbpr_fn(cv_buf, 0);
        let uv_bpr = pbpr_fn(cv_buf, 1);
        if !y_ptr.is_null() && !uv_ptr.is_null() {
            for y in 0..h {
                for x in 0..w {
                    let yv = unsafe { *y_ptr.add(y * y_bpr + x) } as f32;
                    let u = unsafe { *uv_ptr.add((y / 2) * uv_bpr + (x & !1)) } as f32 - 128.0;
                    let v = unsafe { *uv_ptr.add((y / 2) * uv_bpr + (x & !1) + 1) } as f32 - 128.0;
                    let dst = (y * w + x) * 4;
                    rgba[dst] = (yv + 1.402 * v).round().clamp(0.0, 255.0) as u8;
                    rgba[dst + 1] = (yv - 0.344136 * u - 0.714136 * v).round().clamp(0.0, 255.0) as u8;
                    rgba[dst + 2] = (yv + 1.772 * u).round().clamp(0.0, 255.0) as u8;
                    rgba[dst + 3] = 255;
                }
            }
        }
    } else {
        let ptr = base_fn(cv_buf);
        let bpr = bpr_fn(cv_buf);
        if !ptr.is_null() {
            // 'BGRA' = 0x42475241, 'ARGB' = 32
            let is_bgra = fmt == 0x4247_5241;
            let is_argb = fmt == 32;
            for y in 0..h {
                for x in 0..w {
                    let s = unsafe { std::slice::from_raw_parts(ptr.add(y * bpr + x * 4), 4) };
                    let dst = (y * w + x) * 4;
                    if is_bgra {
                        rgba[dst..dst + 4].copy_from_slice(&[s[2], s[1], s[0], s[3]]);
                    } else if is_argb {
                        rgba[dst..dst + 4].copy_from_slice(&[s[1], s[2], s[3], s[0]]);
                    } else {
                        rgba[dst..dst + 4].copy_from_slice(s);
                    }
                }
            }
        }
    }
    unlock_fn(cv_buf, 1);
    Some((w as u32, h as u32, rgba))
}

unsafe extern "C" fn img_empty(_c: u64, _s: u64) -> u64 { make_ciimage(Recipe::Empty) }
unsafe extern "C" fn img_with_cg(cls: u64, _s: u64, cg: u64) -> u64 {
    ou::autorelease(ou::send(ou::send(cls, "alloc", &[]), "initWithCGImage:", &[cg]))
}
unsafe extern "C" fn img_with_cg_opts(cls: u64, _s: u64, cg: u64, opts: u64) -> u64 {
    ou::autorelease(ou::send(ou::send(cls, "alloc", &[]), "initWithCGImage:options:", &[cg, opts]))
}
unsafe extern "C" fn img_init_cg(this: u64, _s: u64, cg: u64) -> u64 {
    unsafe { img_init_cg_opts(this, 0, cg, 0) }
}
unsafe extern "C" fn img_init_cg_opts(this: u64, _s: u64, cg: u64, _opts: u64) -> u64 {
    let Some(im) = cgimg::image_body(cg as CFTypeRef) else {
        ou::release(this);
        return 0;
    };
    let pix = PixF::from_top_down_rgba8(im.w, im.h, &im.rgba);
    let st = IMAGES.of(this);
    let mut g = ou::lock(&st);
    g.recipe = Recipe::Pixels(pix);
    g.cg_image = cf::retain(cg as CFTypeRef);
    this
}

unsafe extern "C" fn img_with_cv(cls: u64, _s: u64, cvb: u64) -> u64 {
    ou::autorelease(ou::send(ou::send(cls, "alloc", &[]), "initWithCVPixelBuffer:", &[cvb]))
}
unsafe extern "C" fn img_with_cv_opts(cls: u64, _s: u64, cvb: u64, opts: u64) -> u64 {
    ou::autorelease(ou::send(ou::send(cls, "alloc", &[]), "initWithCVPixelBuffer:options:", &[cvb, opts]))
}
unsafe extern "C" fn img_init_cv(this: u64, _s: u64, cvb: u64) -> u64 {
    unsafe { img_init_cv_opts(this, 0, cvb, 0) }
}
unsafe extern "C" fn img_init_cv_opts(this: u64, _s: u64, cvb: u64, _opts: u64) -> u64 {
    let Some((w, h, rgba)) = cv_pixel_buffer_to_rgba(cvb as usize) else {
        ou::release(this);
        return 0;
    };
    let st = IMAGES.of(this);
    let mut g = ou::lock(&st);
    g.recipe = Recipe::Pixels(PixF::from_top_down_rgba8(w, h, &rgba));
    g.cv_buf = cvb as usize;
    this
}

unsafe extern "C" fn img_with_data(cls: u64, _s: u64, d: u64) -> u64 {
    ou::autorelease(ou::send(ou::send(cls, "alloc", &[]), "initWithData:", &[d]))
}
unsafe extern "C" fn img_with_data_opts(cls: u64, _s: u64, d: u64, opts: u64) -> u64 {
    ou::autorelease(ou::send(ou::send(cls, "alloc", &[]), "initWithData:options:", &[d, opts]))
}
unsafe extern "C" fn img_init_data(this: u64, _s: u64, d: u64) -> u64 {
    unsafe { img_init_data_opts(this, 0, d, 0) }
}
unsafe extern "C" fn img_init_data_opts(this: u64, _s: u64, d: u64, _opts: u64) -> u64 {
    let Some(bytes) = ou::data_bytes(d) else {
        ou::release(this);
        return 0;
    };
    let Some((w, h, rgba, _)) = cgimg::decode_encoded(&bytes) else {
        ou::release(this);
        return 0;
    };
    ou::lock(&IMAGES.of(this)).recipe = Recipe::Pixels(PixF::from_top_down_rgba8(w, h, &rgba));
    this
}

unsafe extern "C" fn img_with_url(cls: u64, _s: u64, u: u64) -> u64 {
    ou::autorelease(ou::send(ou::send(cls, "alloc", &[]), "initWithContentsOfURL:", &[u]))
}
unsafe extern "C" fn img_init_url(this: u64, _s: u64, u: u64) -> u64 {
    let Some(path) = bridge::url_fs_path(u as CFTypeRef) else {
        ou::release(this);
        return 0;
    };
    let Ok(bytes) = std::fs::read(path) else {
        ou::release(this);
        return 0;
    };
    let Some((w, h, rgba, _)) = cgimg::decode_encoded(&bytes) else {
        ou::release(this);
        return 0;
    };
    ou::lock(&IMAGES.of(this)).recipe = Recipe::Pixels(PixF::from_top_down_rgba8(w, h, &rgba));
    this
}

unsafe extern "C" fn img_with_color(_cls: u64, _s: u64, col: u64) -> u64 {
    make_ciimage(Recipe::Constant(cicolor_rgba(col)))
}
unsafe extern "C" fn img_init_color(this: u64, _s: u64, col: u64) -> u64 {
    ou::lock(&IMAGES.of(this)).recipe = Recipe::Constant(cicolor_rgba(col));
    this
}

unsafe extern "C" fn img_with_bitmap(_cls: u64, _s: u64, data: u64, bpr: usize, size: CGSize, fmt: i32, cs: u64) -> u64 {
    let a = ou::send(ou::cls("CIImage"), "alloc", &[]);
    ou::autorelease(unsafe { img_init_bitmap(a, 0, data, bpr, size, fmt, cs) })
}
unsafe extern "C" fn img_init_bitmap(this: u64, _s: u64, data: u64, bpr: usize, size: CGSize, fmt: i32, _cs: u64) -> u64 {
    let Some(bytes) = ou::data_bytes(data) else {
        ou::release(this);
        return 0;
    };
    let (w, h) = (size.width.max(0.0) as usize, size.height.max(0.0) as usize);
    if w == 0 || h == 0 {
        ou::lock(&IMAGES.of(this)).recipe = Recipe::Empty;
        return this;
    }
    let mut rgba = vec![255u8; w * h * 4];
    for y in 0..h {
        for x in 0..w {
            let dst = (y * w + x) * 4;
            match fmt {
                CI_FORMAT_L8 => {
                    if let Some(&l) = bytes.get(y * bpr + x) {
                        rgba[dst..dst + 4].copy_from_slice(&[l, l, l, 255]);
                    }
                }
                CI_FORMAT_BGRA8 => {
                    if let Some(s) = bytes.get(y * bpr + x * 4..y * bpr + x * 4 + 4) {
                        rgba[dst..dst + 4].copy_from_slice(&[s[2], s[1], s[0], s[3]]);
                    }
                }
                CI_FORMAT_ARGB8 => {
                    if let Some(s) = bytes.get(y * bpr + x * 4..y * bpr + x * 4 + 4) {
                        rgba[dst..dst + 4].copy_from_slice(&[s[1], s[2], s[3], s[0]]);
                    }
                }
                CI_FORMAT_ABGR8 => {
                    if let Some(s) = bytes.get(y * bpr + x * 4..y * bpr + x * 4 + 4) {
                        rgba[dst..dst + 4].copy_from_slice(&[s[3], s[2], s[1], s[0]]);
                    }
                }
                _ => {
                    if let Some(s) = bytes.get(y * bpr + x * 4..y * bpr + x * 4 + 4) {
                        rgba[dst..dst + 4].copy_from_slice(s);
                    }
                }
            }
        }
    }
    ou::lock(&IMAGES.of(this)).recipe = Recipe::Pixels(PixF::from_top_down_rgba8(w as u32, h as u32, &rgba));
    this
}

unsafe extern "C" fn img_extent(this: u64, _s: u64) -> CGRect {
    recipe_of(this).extent()
}
unsafe extern "C" fn img_props(_this: u64, _s: u64) -> u64 {
    ou::ns_dict(&[])
}
unsafe extern "C" fn img_cgimage(this: u64, _s: u64) -> u64 {
    IMAGES.peek(this).map(|s| ou::lock(&s).cg_image as u64).unwrap_or(0)
}
unsafe extern "C" fn img_pixel_buf(this: u64, _s: u64) -> u64 {
    IMAGES.peek(this).map(|s| ou::lock(&s).cv_buf as u64).unwrap_or(0)
}
unsafe extern "C" fn img_by_cropping(this: u64, _s: u64, r: CGRect) -> u64 {
    make_ciimage(Recipe::Crop(Box::new(recipe_of(this)), r))
}
unsafe extern "C" fn img_by_clamping(this: u64, _s: u64) -> u64 {
    let rec = recipe_of(this);
    let ext = rec.extent();
    make_ciimage(Recipe::Clamp(Box::new(rec), ext))
}
unsafe extern "C" fn img_by_clamping_rect(this: u64, _s: u64, r: CGRect) -> u64 {
    make_ciimage(Recipe::Clamp(Box::new(recipe_of(this)), r))
}
unsafe extern "C" fn img_by_transform(this: u64, _s: u64, t: CGAffineTransform) -> u64 {
    make_ciimage(Recipe::Transform(Box::new(recipe_of(this)), t))
}
unsafe extern "C" fn img_by_compositing(this: u64, _s: u64, bg: u64) -> u64 {
    make_ciimage(Recipe::Composite { mode: 0, fg: Box::new(recipe_of(this)), bg: Box::new(recipe_of(bg)) })
}
unsafe extern "C" fn img_by_blur(this: u64, _s: u64, sigma: f64) -> u64 {
    make_ciimage(Recipe::Gaussian(Box::new(recipe_of(this)), sigma))
}
unsafe extern "C" fn img_by_filter_params(this: u64, _s: u64, name: u64, params: u64) -> u64 {
    let f = unsafe { flt_with_name_params(ou::cls("CIFilter"), 0, name, params) };
    if f == 0 {
        return this;
    }
    ou::send(f, "setValue:forKey:", &[this, ou::ns("inputImage")]);
    ou::send(f, "outputImage", &[])
}
unsafe extern "C" fn img_by_filter(this: u64, _s: u64, name: u64) -> u64 {
    unsafe { img_by_filter_params(this, 0, name, 0) }
}
unsafe extern "C" fn img_dealloc(this: u64, _s: u64) {
    if let Some(st) = IMAGES.remove(this) {
        let g = ou::lock(&st);
        cf::release(g.cg_image);
    }
}

// ------------------------------------------------------------------ CIFilter

#[derive(Default)]
struct FilterState {
    name: String,
    inputs: HashMap<String, u64>,
}
static FILTERS: States<FilterState> = States::new();

const SUPPORTED_FILTERS: &[&str] = &[
    "CIColorControls",
    "CIExposureAdjust",
    "CIGammaAdjust",
    "CIColorInvert",
    "CIColorMatrix",
    "CIColorMonochrome",
    "CISepiaTone",
    "CIHueAdjust",
    "CIVibrance",
    "CIGaussianBlur",
    "CIBoxBlur",
    "CISharpenLuminance",
    "CIUnsharpMask",
    "CIAffineTransform",
    "CIAffineClamp",
    "CICrop",
    "CISourceOverCompositing",
    "CIAdditionCompositing",
    "CIMultiplyCompositing",
    "CIScreenBlendMode",
    "CIConstantColorGenerator",
    "CILinearGradient",
    "CIRadialGradient",
    "CICheckerboardGenerator",
];

fn set_filter_defaults(g: &mut FilterState) {
    let mut put = |k: &str, v: u64| {
        if let Some(old) = g.inputs.insert(k.to_string(), ou::retain(v)) {
            ou::release(old);
        }
    };
    match g.name.as_str() {
        "CIColorControls" => {
            put("inputSaturation", ou::ns_num_f(1.0));
            put("inputBrightness", ou::ns_num_f(0.0));
            put("inputContrast", ou::ns_num_f(1.0));
        }
        "CIExposureAdjust" => put("inputEV", ou::ns_num_f(0.0)),
        "CIGammaAdjust" => put("inputPower", ou::ns_num_f(0.75)),
        "CIColorMatrix" => {
            put("inputRVector", make_civector(vec![1.0, 0.0, 0.0, 0.0]));
            put("inputGVector", make_civector(vec![0.0, 1.0, 0.0, 0.0]));
            put("inputBVector", make_civector(vec![0.0, 0.0, 1.0, 0.0]));
            put("inputAVector", make_civector(vec![0.0, 0.0, 0.0, 1.0]));
            put("inputBiasVector", make_civector(vec![0.0, 0.0, 0.0, 0.0]));
        }
        "CIColorMonochrome" => {
            put("inputColor", make_cicolor(0.6, 0.45, 0.3, 1.0));
            put("inputIntensity", ou::ns_num_f(1.0));
        }
        "CISepiaTone" => put("inputIntensity", ou::ns_num_f(1.0)),
        "CIHueAdjust" => put("inputAngle", ou::ns_num_f(0.0)),
        "CIVibrance" => put("inputAmount", ou::ns_num_f(0.0)),
        "CIGaussianBlur" | "CIBoxBlur" => put("inputRadius", ou::ns_num_f(10.0)),
        "CISharpenLuminance" => {
            put("inputSharpness", ou::ns_num_f(0.4));
            put("inputRadius", ou::ns_num_f(1.69));
        }
        "CIUnsharpMask" => {
            put("inputIntensity", ou::ns_num_f(0.5));
            put("inputRadius", ou::ns_num_f(2.5));
        }
        "CIConstantColorGenerator" => put("inputColor", make_cicolor(1.0, 0.0, 0.0, 1.0)),
        "CILinearGradient" => {
            put("inputPoint0", make_civector(vec![0.0, 0.0]));
            put("inputPoint1", make_civector(vec![200.0, 200.0]));
            put("inputColor0", make_cicolor(1.0, 1.0, 1.0, 1.0));
            put("inputColor1", make_cicolor(0.0, 0.0, 0.0, 1.0));
        }
        "CIRadialGradient" => {
            put("inputCenter", make_civector(vec![150.0, 150.0]));
            put("inputRadius0", ou::ns_num_f(5.0));
            put("inputRadius1", ou::ns_num_f(100.0));
            put("inputColor0", make_cicolor(1.0, 1.0, 1.0, 1.0));
            put("inputColor1", make_cicolor(0.0, 0.0, 0.0, 1.0));
        }
        "CICheckerboardGenerator" => {
            put("inputCenter", make_civector(vec![0.0, 0.0]));
            put("inputColor0", make_cicolor(1.0, 1.0, 1.0, 1.0));
            put("inputColor1", make_cicolor(0.0, 0.0, 0.0, 1.0));
            put("inputWidth", ou::ns_num_f(80.0));
        }
        _ => {}
    }
}

unsafe extern "C" fn flt_with_name(_cls: u64, _s: u64, name: u64) -> u64 {
    let n = ou::text(name);
    if !SUPPORTED_FILTERS.contains(&n.as_str()) {
        return 0;
    }
    let f = ou::new_inst("CIFilter");
    let st = FILTERS.of(f);
    let mut g = ou::lock(&st);
    g.name = n;
    set_filter_defaults(&mut g);
    f
}

unsafe extern "C" fn flt_with_name_params(cls: u64, _s: u64, name: u64, params: u64) -> u64 {
    let f = unsafe { flt_with_name(cls, 0, name) };
    if f != 0 && params != 0 {
        for (k, v) in bridge::dict_pairs(params as CFTypeRef) {
            if let Some(ks) = bridge::str_text(k) {
                unsafe { flt_set_val(f, 0, v as u64, ou::ns(&ks)) };
            }
        }
    }
    f
}

unsafe extern "C" fn flt_names_cat(_cls: u64, _s: u64, _cat: u64) -> u64 {
    let v: Vec<u64> = SUPPORTED_FILTERS.iter().map(|s| ou::ns(s)).collect();
    ou::ns_array(&v)
}

unsafe extern "C" fn flt_name(this: u64, _s: u64) -> u64 {
    ou::ns(&ou::lock(&FILTERS.of(this)).name)
}
unsafe extern "C" fn flt_set_defaults(this: u64, _s: u64) {
    set_filter_defaults(&mut ou::lock(&FILTERS.of(this)));
}
unsafe extern "C" fn flt_set_val(this: u64, _s: u64, val: u64, key: u64) {
    let k = ou::text(key);
    if k.is_empty() {
        return;
    }
    let st = FILTERS.of(this);
    let mut g = ou::lock(&st);
    if let Some(old) = g.inputs.remove(&k) {
        ou::release(old);
    }
    if val != 0 {
        g.inputs.insert(k, ou::retain(val));
    }
}
unsafe extern "C" fn flt_get_val(this: u64, _s: u64, key: u64) -> u64 {
    let k = ou::text(key);
    if k == "outputImage" {
        return unsafe { flt_output_image(this, 0) };
    }
    ou::lock(&FILTERS.of(this)).inputs.get(&k).copied().unwrap_or(0)
}
unsafe extern "C" fn flt_input_keys(this: u64, _s: u64) -> u64 {
    let mut keys: Vec<String> = ou::lock(&FILTERS.of(this)).inputs.keys().cloned().collect();
    if !keys.contains(&"inputImage".to_string()) {
        keys.insert(0, "inputImage".into());
    }
    let v: Vec<u64> = keys.iter().map(|k| ou::ns(k)).collect();
    ou::ns_array(&v)
}
unsafe extern "C" fn flt_output_keys(_this: u64, _s: u64) -> u64 {
    ou::ns_array(&[ou::ns("outputImage")])
}
unsafe extern "C" fn flt_attributes(this: u64, _s: u64) -> u64 {
    let n = ou::lock(&FILTERS.of(this)).name.clone();
    ou::ns_dict(&[("CIAttributeFilterName", ou::ns(&n))])
}

fn build_filter_recipe(g: &FilterState) -> Recipe {
    let get_num = |k: &str, def: f64| g.inputs.get(k).and_then(|o| ou::num_f64(*o)).unwrap_or(def);
    let get_img = |k: &str| g.inputs.get(k).map(|o| recipe_of(*o)).unwrap_or(Recipe::Empty);
    let get_col = |k: &str, def: [f32; 4]| g.inputs.get(k).map(|o| cicolor_rgba(*o)).unwrap_or(def);
    let get_vec = |k: &str, def: [f32; 4]| g.inputs.get(k).map(|o| civector_vals(*o, def)).unwrap_or(def);

    match g.name.as_str() {
        "CIColorControls" => {
            let sat = get_num("inputSaturation", 1.0) as f32;
            let bri = get_num("inputBrightness", 0.0) as f32;
            let con = get_num("inputContrast", 1.0) as f32;
            let (lr, lg, lb) = (0.2126f32, 0.7152f32, 0.0722f32);
            let sr = [((1.0 - sat) * lr + sat) * con, ((1.0 - sat) * lg) * con, ((1.0 - sat) * lb) * con, 0.0];
            let sg = [((1.0 - sat) * lr) * con, ((1.0 - sat) * lg + sat) * con, ((1.0 - sat) * lb) * con, 0.0];
            let sb = [((1.0 - sat) * lr) * con, ((1.0 - sat) * lg) * con, ((1.0 - sat) * lb + sat) * con, 0.0];
            let off = 0.5 * (1.0 - con) + bri;
            Recipe::ColorMat(
                Box::new(get_img("inputImage")),
                ColorMatrixPush { n_pixels: 0, r: sr, g: sg, b: sb, a: [0.0, 0.0, 0.0, 1.0], bias: [off, off, off, 0.0] },
            )
        }
        "CIExposureAdjust" => {
            let m = 2.0f32.powf(get_num("inputEV", 0.0) as f32);
            Recipe::ColorMat(
                Box::new(get_img("inputImage")),
                ColorMatrixPush {
                    n_pixels: 0,
                    r: [m, 0.0, 0.0, 0.0],
                    g: [0.0, m, 0.0, 0.0],
                    b: [0.0, 0.0, m, 0.0],
                    a: [0.0, 0.0, 0.0, 1.0],
                    bias: [0.0; 4],
                },
            )
        }
        "CIColorInvert" => Recipe::ColorMat(
            Box::new(get_img("inputImage")),
            ColorMatrixPush {
                n_pixels: 0,
                r: [-1.0, 0.0, 0.0, 0.0],
                g: [0.0, -1.0, 0.0, 0.0],
                b: [0.0, 0.0, -1.0, 0.0],
                a: [0.0, 0.0, 0.0, 1.0],
                bias: [1.0, 1.0, 1.0, 0.0],
            },
        ),
        "CIColorMatrix" => Recipe::ColorMat(
            Box::new(get_img("inputImage")),
            ColorMatrixPush {
                n_pixels: 0,
                r: get_vec("inputRVector", [1.0, 0.0, 0.0, 0.0]),
                g: get_vec("inputGVector", [0.0, 1.0, 0.0, 0.0]),
                b: get_vec("inputBVector", [0.0, 0.0, 1.0, 0.0]),
                a: get_vec("inputAVector", [0.0, 0.0, 0.0, 1.0]),
                bias: get_vec("inputBiasVector", [0.0, 0.0, 0.0, 0.0]),
            },
        ),
        "CISepiaTone" => {
            let t = get_num("inputIntensity", 1.0).clamp(0.0, 1.0) as f32;
            let u = 1.0 - t;
            Recipe::ColorMat(
                Box::new(get_img("inputImage")),
                ColorMatrixPush {
                    n_pixels: 0,
                    r: [u + t * 0.393, t * 0.769, t * 0.189, 0.0],
                    g: [t * 0.349, u + t * 0.686, t * 0.168, 0.0],
                    b: [t * 0.272, t * 0.534, u + t * 0.131, 0.0],
                    a: [0.0, 0.0, 0.0, 1.0],
                    bias: [0.0; 4],
                },
            )
        }
        "CIColorMonochrome" => {
            let col = get_col("inputColor", [0.6, 0.45, 0.3, 1.0]);
            let t = get_num("inputIntensity", 1.0).clamp(0.0, 1.0) as f32;
            let u = 1.0 - t;
            let (lr, lg, lb) = (0.2126f32, 0.7152f32, 0.0722f32);
            Recipe::ColorMat(
                Box::new(get_img("inputImage")),
                ColorMatrixPush {
                    n_pixels: 0,
                    r: [u + t * lr * col[0], t * lg * col[0], t * lb * col[0], 0.0],
                    g: [t * lr * col[1], u + t * lg * col[1], t * lb * col[1], 0.0],
                    b: [t * lr * col[2], t * lg * col[2], u + t * lb * col[2], 0.0],
                    a: [0.0, 0.0, 0.0, 1.0],
                    bias: [0.0; 4],
                },
            )
        }
        "CIHueAdjust" => {
            let ang = get_num("inputAngle", 0.0) as f32;
            let (c, s) = (ang.cos(), ang.sin());
            Recipe::ColorMat(
                Box::new(get_img("inputImage")),
                ColorMatrixPush {
                    n_pixels: 0,
                    r: [0.213 + 0.787 * c - 0.213 * s, 0.715 - 0.715 * c - 0.715 * s, 0.072 - 0.072 * c + 0.928 * s, 0.0],
                    g: [0.213 - 0.213 * c + 0.143 * s, 0.715 + 0.285 * c + 0.140 * s, 0.072 - 0.072 * c - 0.283 * s, 0.0],
                    b: [0.213 - 0.213 * c - 0.787 * s, 0.715 - 0.715 * c + 0.715 * s, 0.072 + 0.928 * c + 0.072 * s, 0.0],
                    a: [0.0, 0.0, 0.0, 1.0],
                    bias: [0.0; 4],
                },
            )
        }
        "CIVibrance" => {
            let sat = (1.0 + get_num("inputAmount", 0.0) * 0.5).max(0.0) as f32;
            let (lr, lg, lb) = (0.2126f32, 0.7152f32, 0.0722f32);
            Recipe::ColorMat(
                Box::new(get_img("inputImage")),
                ColorMatrixPush {
                    n_pixels: 0,
                    r: [(1.0 - sat) * lr + sat, (1.0 - sat) * lg, (1.0 - sat) * lb, 0.0],
                    g: [(1.0 - sat) * lr, (1.0 - sat) * lg + sat, (1.0 - sat) * lb, 0.0],
                    b: [(1.0 - sat) * lr, (1.0 - sat) * lg, (1.0 - sat) * lb + sat, 0.0],
                    a: [0.0, 0.0, 0.0, 1.0],
                    bias: [0.0; 4],
                },
            )
        }
        "CIGammaAdjust" => Recipe::Gamma(Box::new(get_img("inputImage")), get_num("inputPower", 0.75) as f32),
        "CIGaussianBlur" => Recipe::Gaussian(Box::new(get_img("inputImage")), get_num("inputRadius", 10.0)),
        "CIBoxBlur" => Recipe::BoxBlur(Box::new(get_img("inputImage")), get_num("inputRadius", 10.0)),
        "CISharpenLuminance" => Recipe::Sharpen(
            Box::new(get_img("inputImage")),
            get_num("inputSharpness", 0.4) as f32,
            get_num("inputRadius", 1.69),
        ),
        "CIUnsharpMask" => Recipe::Sharpen(
            Box::new(get_img("inputImage")),
            get_num("inputIntensity", 0.5) as f32,
            get_num("inputRadius", 2.5),
        ),
        "CICrop" => {
            let v = get_vec("inputRectangle", [0.0, 0.0, 100.0, 100.0]);
            Recipe::Crop(
                Box::new(get_img("inputImage")),
                CGRect {
                    origin: CGPoint { x: v[0] as f64, y: v[1] as f64 },
                    size: CGSize { width: v[2] as f64, height: v[3] as f64 },
                },
            )
        }
        "CIAffineTransform" | "CIAffineClamp" => {
            let mut t = CG_AFFINE_IDENTITY;
            if let Some(&tv) = g.inputs.get("inputTransform") {
                if let Some(vs) = VECTORS.peek(tv) {
                    let v = &ou::lock(&vs).vals;
                    if v.len() >= 6 {
                        t = CGAffineTransform { a: v[0], b: v[1], c: v[2], d: v[3], tx: v[4], ty: v[5] };
                    }
                } else if ou::responds(tv, "getValue:") {
                    let mut buf = [0.0f64; 6];
                    ou::send(tv, "getValue:", &[buf.as_mut_ptr() as u64]);
                    t = CGAffineTransform { a: buf[0], b: buf[1], c: buf[2], d: buf[3], tx: buf[4], ty: buf[5] };
                }
            }
            let base = get_img("inputImage");
            let ext = base.extent();
            let tr = Recipe::Transform(Box::new(base), t);
            if g.name == "CIAffineClamp" {
                Recipe::Clamp(Box::new(tr), transform_rect(ext, t))
            } else {
                tr
            }
        }
        "CISourceOverCompositing" | "CIAdditionCompositing" | "CIMultiplyCompositing" | "CIScreenBlendMode" => {
            let mode = match g.name.as_str() {
                "CIAdditionCompositing" => 1,
                "CIMultiplyCompositing" => 2,
                "CIScreenBlendMode" => 3,
                _ => 0,
            };
            Recipe::Composite {
                mode,
                fg: Box::new(get_img("inputImage")),
                bg: Box::new(get_img("inputBackgroundImage")),
            }
        }
        "CIConstantColorGenerator" => Recipe::Constant(get_col("inputColor", [1.0, 0.0, 0.0, 1.0])),
        "CILinearGradient" => {
            let p0 = get_vec("inputPoint0", [0.0, 0.0, 0.0, 0.0]);
            let p1 = get_vec("inputPoint1", [200.0, 200.0, 0.0, 0.0]);
            Recipe::LinearGrad {
                p0: [p0[0] as f64, p0[1] as f64],
                p1: [p1[0] as f64, p1[1] as f64],
                c0: get_col("inputColor0", [1.0, 1.0, 1.0, 1.0]),
                c1: get_col("inputColor1", [0.0, 0.0, 0.0, 1.0]),
            }
        }
        "CIRadialGradient" => {
            let c = get_vec("inputCenter", [150.0, 150.0, 0.0, 0.0]);
            Recipe::RadialGrad {
                center: [c[0] as f64, c[1] as f64],
                r0: get_num("inputRadius0", 5.0),
                r1: get_num("inputRadius1", 100.0),
                c0: get_col("inputColor0", [1.0, 1.0, 1.0, 1.0]),
                c1: get_col("inputColor1", [0.0, 0.0, 0.0, 1.0]),
            }
        }
        "CICheckerboardGenerator" => {
            let c = get_vec("inputCenter", [0.0, 0.0, 0.0, 0.0]);
            Recipe::Checker {
                center: [c[0] as f64, c[1] as f64],
                c0: get_col("inputColor0", [1.0, 1.0, 1.0, 1.0]),
                c1: get_col("inputColor1", [0.0, 0.0, 0.0, 1.0]),
                width: get_num("inputWidth", 80.0),
            }
        }
        _ => get_img("inputImage"),
    }
}

unsafe extern "C" fn flt_output_image(this: u64, _s: u64) -> u64 {
    let rec = build_filter_recipe(&ou::lock(&FILTERS.of(this)));
    make_ciimage(rec)
}
unsafe extern "C" fn flt_dealloc(this: u64, _s: u64) {
    if let Some(st) = FILTERS.remove(this) {
        for (_, v) in ou::lock(&st).inputs.drain() {
            ou::release(v);
        }
    }
}

// ------------------------------------------------------------------ CIContext

#[derive(Default)]
struct ContextState {
    use_vulkan: bool,
    cg_ctx: CFTypeRef,
}
unsafe impl Send for ContextState {}
static CONTEXTS: States<ContextState> = States::new();

fn new_cicontext(opts: u64, cg_ctx: CFTypeRef) -> u64 {
    let force_sw = ou::num_i64(ou::dict_get(opts, "kCIContextUseSoftwareRenderer")).unwrap_or(0) != 0;
    let o = ou::new_inst("CIContext");
    let st = CONTEXTS.of(o);
    let mut g = ou::lock(&st);
    g.use_vulkan = !force_sw && vk::gpu().is_some();
    g.cg_ctx = if cg_ctx.is_null() { std::ptr::null() } else { cf::retain(cg_ctx) };
    o
}

unsafe extern "C" fn ctx_default(_c: u64, _s: u64) -> u64 { new_cicontext(0, std::ptr::null()) }
unsafe extern "C" fn ctx_with_opts(_c: u64, _s: u64, opts: u64) -> u64 { new_cicontext(opts, std::ptr::null()) }
unsafe extern "C" fn ctx_with_cg(_c: u64, _s: u64, cg: u64, opts: u64) -> u64 { new_cicontext(opts, cg as CFTypeRef) }
unsafe extern "C" fn ctx_with_mtl(_c: u64, _s: u64, _dev: u64) -> u64 { new_cicontext(0, std::ptr::null()) }
unsafe extern "C" fn ctx_with_mtl_opts(_c: u64, _s: u64, _dev: u64, opts: u64) -> u64 { new_cicontext(opts, std::ptr::null()) }

fn create_cgimage_impl(this: u64, img: u64, from_rect: CGRect, cs: CFTypeRef) -> CFTypeRef {
    let use_vk = CONTEXTS.peek(this).map(|s| ou::lock(&s).use_vulkan).unwrap_or(false);
    let rec = recipe_of(img);
    let pix = rec.eval(from_rect, use_vk);
    let (w, h, rgba) = pix.to_top_down_rgba8(from_rect);
    if w == 0 || h == 0 {
        return std::ptr::null();
    }
    let prov = unsafe { cgimg::CGDataProviderCreateWithData(std::ptr::null_mut(), rgba.as_ptr(), rgba.len(), None) };
    let owned_cs = if cs.is_null() { unsafe { cgcolor::CGColorSpaceCreateDeviceRGB() } } else { cf::retain(cs) };
    let cg = unsafe {
        cgimg::CGImageCreate(
            w as usize,
            h as usize,
            8,
            32,
            (w as usize) * 4,
            owned_cs,
            cgimg::ALPHA_LAST,
            prov,
            std::ptr::null(),
            true,
            0,
        )
    };
    cf::release(owned_cs);
    cf::release(prov);
    cg
}

unsafe extern "C" fn ctx_create_cgimage(this: u64, _s: u64, img: u64, rect: CGRect) -> u64 {
    create_cgimage_impl(this, img, rect, std::ptr::null()) as u64
}
unsafe extern "C" fn ctx_create_cgimage_fmt(this: u64, _s: u64, img: u64, rect: CGRect, _fmt: i32, cs: u64) -> u64 {
    create_cgimage_impl(this, img, rect, cs as CFTypeRef) as u64
}

unsafe extern "C" fn ctx_render_bitmap(
    this: u64,
    _s: u64,
    img: u64,
    dst_ptr: *mut u8,
    row_bytes: isize,
    bounds: CGRect,
    fmt: i32,
    _cs: u64,
) {
    if dst_ptr.is_null() || row_bytes <= 0 {
        return;
    }
    let use_vk = CONTEXTS.peek(this).map(|s| ou::lock(&s).use_vulkan).unwrap_or(false);
    let rec = recipe_of(img);
    let pix = rec.eval(bounds, use_vk);
    let (w, h, rgba) = pix.to_top_down_rgba8(bounds);
    let bpr = row_bytes as usize;
    for y in 0..h as usize {
        for x in 0..w as usize {
            let s = &rgba[(y * w as usize + x) * 4..(y * w as usize + x) * 4 + 4];
            unsafe {
                let row = dst_ptr.add(y * bpr);
                match fmt {
                    CI_FORMAT_L8 => {
                        let l = ((0.2126 * s[0] as f32 + 0.7152 * s[1] as f32 + 0.0722 * s[2] as f32) + 0.5) as u8;
                        *row.add(x) = l;
                    }
                    CI_FORMAT_BGRA8 => {
                        std::ptr::copy_nonoverlapping([s[2], s[1], s[0], s[3]].as_ptr(), row.add(x * 4), 4);
                    }
                    CI_FORMAT_ARGB8 => {
                        std::ptr::copy_nonoverlapping([s[3], s[0], s[1], s[2]].as_ptr(), row.add(x * 4), 4);
                    }
                    CI_FORMAT_ABGR8 => {
                        std::ptr::copy_nonoverlapping([s[3], s[2], s[1], s[0]].as_ptr(), row.add(x * 4), 4);
                    }
                    CI_FORMAT_RGBAF => {
                        let f = [s[0] as f32 / 255.0, s[1] as f32 / 255.0, s[2] as f32 / 255.0, s[3] as f32 / 255.0];
                        std::ptr::copy_nonoverlapping(f.as_ptr() as *const u8, row.add(x * 16), 16);
                    }
                    _ => {
                        std::ptr::copy_nonoverlapping(s.as_ptr(), row.add(x * 4), 4);
                    }
                }
            }
        }
    }
}

unsafe extern "C" fn ctx_render_cv(this: u64, _s: u64, img: u64, cvb: usize) {
    let ext = recipe_of(img).extent();
    unsafe { ctx_render_cv_bounds(this, 0, img, cvb, ext, 0) };
}

unsafe extern "C" fn ctx_render_cv_bounds(this: u64, _s: u64, img: u64, cvb: usize, bounds: CGRect, cs: u64) {
    if cvb == 0 {
        return;
    }
    let Some(lock_p) = cv::resolve("_CVPixelBufferLockBaseAddress") else { return };
    let Some(unlock_p) = cv::resolve("_CVPixelBufferUnlockBaseAddress") else { return };
    let Some(base_p) = cv::resolve("_CVPixelBufferGetBaseAddress") else { return };
    let Some(bpr_p) = cv::resolve("_CVPixelBufferGetBytesPerRow") else { return };
    let Some(fmt_p) = cv::resolve("_CVPixelBufferGetPixelFormatType") else { return };
    let lock_fn: extern "C" fn(usize, u64) -> i32 = unsafe { std::mem::transmute(lock_p) };
    let unlock_fn: extern "C" fn(usize, u64) -> i32 = unsafe { std::mem::transmute(unlock_p) };
    let base_fn: extern "C" fn(usize) -> *mut u8 = unsafe { std::mem::transmute(base_p) };
    let bpr_fn: extern "C" fn(usize) -> usize = unsafe { std::mem::transmute(bpr_p) };
    let fmt_fn: extern "C" fn(usize) -> u32 = unsafe { std::mem::transmute(fmt_p) };

    lock_fn(cvb, 0);
    let ptr = base_fn(cvb);
    let bpr = bpr_fn(cvb);
    let ci_fmt = match fmt_fn(cvb) {
        0x4247_5241 => CI_FORMAT_BGRA8,
        32 => CI_FORMAT_ARGB8,
        _ => CI_FORMAT_RGBA8,
    };
    if !ptr.is_null() && bpr > 0 {
        unsafe { ctx_render_bitmap(this, 0, img, ptr, bpr as isize, bounds, ci_fmt, cs) };
    }
    unlock_fn(cvb, 0);
}

unsafe extern "C" fn ctx_draw_image(this: u64, _s: u64, img: u64, in_rect: CGRect, from_rect: CGRect) {
    let cg_ctx = CONTEXTS.peek(this).map(|s| ou::lock(&s).cg_ctx).unwrap_or(std::ptr::null());
    if cg_ctx.is_null() {
        return;
    }
    let cg_im = create_cgimage_impl(this, img, from_rect, std::ptr::null());
    if !cg_im.is_null() {
        unsafe { cgctx::CGContextDrawImage(cg_ctx as *mut c_void, in_rect, cg_im) };
        cf::release(cg_im);
    }
}

unsafe extern "C" fn ctx_dealloc(this: u64, _s: u64) {
    if let Some(st) = CONTEXTS.remove(this) {
        cf::release(ou::lock(&st).cg_ctx);
    }
}

// ------------------------------------------------------------------ CIDetector & CIKernel

#[derive(Default)]
struct DetectorState {
    kind: String,
}
static DETECTORS: States<DetectorState> = States::new();

struct FeatureState {
    kind: String,
    bounds: CGRect,
    message: String,
}
impl Default for FeatureState {
    fn default() -> Self {
        FeatureState {
            kind: String::new(),
            bounds: CGRect { origin: CGPoint { x: 0.0, y: 0.0 }, size: CGSize { width: 0.0, height: 0.0 } },
            message: String::new(),
        }
    }
}
static FEATURES: States<FeatureState> = States::new();

unsafe extern "C" fn det_of_type(_cls: u64, _s: u64, kind: u64, _ctx: u64, _opts: u64) -> u64 {
    let d = ou::new_inst("CIDetector");
    ou::lock(&DETECTORS.of(d)).kind = ou::text(kind);
    d
}
unsafe extern "C" fn det_features_opts(this: u64, _s: u64, ci_img: u64, _opts: u64) -> u64 {
    let kind = ou::lock(&DETECTORS.of(this)).kind.clone();
    let Some((w, h, rgba)) = render_ciimage_to_rgba(ci_img) else {
        return ou::ns_array(&[]);
    };
    let mut out = Vec::new();
    if kind == "CIDetectorTypeQRCode" {
        for hit in super::vision::scan_zbar_rgba(w, h, &rgba) {
            let f = ou::new_inst("CIQRCodeFeature");
            let fst = FEATURES.of(f);
            let mut g = ou::lock(&fst);
            g.kind = "CIQRCodeFeature".into();
            g.bounds = CGRect {
                origin: CGPoint { x: hit.norm_bbox.origin.x * w as f64, y: hit.norm_bbox.origin.y * h as f64 },
                size: CGSize { width: hit.norm_bbox.size.width * w as f64, height: hit.norm_bbox.size.height * h as f64 },
            };
            g.message = hit.payload;
            out.push(f);
        }
    } else if kind == "CIDetectorTypeText" {
        for hit in super::vision::scan_tesseract_rgba(w, h, &rgba, "eng") {
            let f = ou::new_inst("CITextFeature");
            let fst = FEATURES.of(f);
            let mut g = ou::lock(&fst);
            g.kind = "CITextFeature".into();
            g.bounds = CGRect {
                origin: CGPoint { x: hit.norm_bbox.origin.x * w as f64, y: hit.norm_bbox.origin.y * h as f64 },
                size: CGSize { width: hit.norm_bbox.size.width * w as f64, height: hit.norm_bbox.size.height * h as f64 },
            };
            g.message = hit.text;
            out.push(f);
        }
    }
    ou::ns_array(&out)
}
unsafe extern "C" fn det_features(this: u64, _s: u64, ci_img: u64) -> u64 {
    unsafe { det_features_opts(this, 0, ci_img, 0) }
}
unsafe extern "C" fn feat_type(this: u64, _s: u64) -> u64 {
    ou::ns(&ou::lock(&FEATURES.of(this)).kind)
}
unsafe extern "C" fn feat_bounds(this: u64, _s: u64) -> CGRect {
    ou::lock(&FEATURES.of(this)).bounds
}
unsafe extern "C" fn feat_msg(this: u64, _s: u64) -> u64 {
    ou::ns(&ou::lock(&FEATURES.of(this)).message)
}

unsafe extern "C" fn krn_with_str(cls: u64, _s: u64, _src: u64) -> u64 {
    ou::autorelease(ou::send(ou::send(cls, "alloc", &[]), "init", &[]))
}

// ------------------------------------------------------------------ Registration & symbols

pub fn register() {
    ou::def_class(
        "CIColor",
        "NSObject",
        &[
            ("colorWithRed:green:blue:alpha:", col_rgba as *const (), "@@:dddd", true),
            ("colorWithRed:green:blue:", col_rgb as *const (), "@@:ddd", true),
            ("colorWithRed:green:blue:alpha:colorSpace:", col_rgba_cs as *const (), "@@:dddd^v", true),
            ("colorWithCGColor:", col_cg as *const (), "@@:^v", true),
            ("colorWithString:", col_str as *const (), "@@:@", true),
            ("blackColor", col_black as *const (), "@@:", true),
            ("whiteColor", col_white as *const (), "@@:", true),
            ("grayColor", col_gray as *const (), "@@:", true),
            ("redColor", col_red as *const (), "@@:", true),
            ("greenColor", col_green as *const (), "@@:", true),
            ("blueColor", col_blue as *const (), "@@:", true),
            ("clearColor", col_clear as *const (), "@@:", true),
            ("initWithRed:green:blue:alpha:", col_init_rgba as *const (), "@@:dddd", false),
            ("initWithCGColor:", col_init_cg as *const (), "@@:^v", false),
            ("red", col_get_r as *const (), "d@:", false),
            ("green", col_get_g as *const (), "d@:", false),
            ("blue", col_get_b as *const (), "d@:", false),
            ("alpha", col_get_a as *const (), "d@:", false),
            ("numberOfComponents", col_ncomps as *const (), "Q@:", false),
            ("stringRepresentation", col_str_rep as *const (), "@@:", false),
        ],
    );

    ou::def_class(
        "CIVector",
        "NSObject",
        &[
            ("vectorWithValues:count:", vec_vals as *const (), "@@:r^dQ", true),
            ("vectorWithX:", vec_x as *const (), "@@:d", true),
            ("vectorWithX:Y:", vec_xy as *const (), "@@:dd", true),
            ("vectorWithX:Y:Z:", vec_xyz as *const (), "@@:ddd", true),
            ("vectorWithX:Y:Z:W:", vec_xyzw as *const (), "@@:dddd", true),
            ("vectorWithCGPoint:", vec_pt as *const (), "@@:{CGPoint=dd}", true),
            ("vectorWithCGSize:", vec_sz as *const (), "@@:{CGSize=dd}", true),
            ("vectorWithCGRect:", vec_rect as *const (), "@@:{CGRect=dddd}", true),
            ("vectorWithCGAffineTransform:", vec_aff as *const (), "@@:{CGAffineTransform=dddddd}", true),
            ("vectorWithString:", vec_str as *const (), "@@:@", true),
            ("initWithValues:count:", vec_init_vals as *const (), "@@:r^dQ", false),
            ("count", vec_count as *const (), "Q@:", false),
            ("valueAtIndex:", vec_at as *const (), "d@:Q", false),
            ("X", vec_gx as *const (), "d@:", false),
            ("Y", vec_gy as *const (), "d@:", false),
            ("Z", vec_gz as *const (), "d@:", false),
            ("W", vec_gw as *const (), "d@:", false),
            ("CGPointValue", vec_cgpoint as *const (), "{CGPoint=dd}@:", false),
            ("CGSizeValue", vec_cgsize as *const (), "{CGSize=dd}@:", false),
            ("CGRectValue", vec_cgrect as *const (), "{CGRect=dddd}@:", false),
        ],
    );

    ou::def_class(
        "CIImage",
        "NSObject",
        &[
            ("emptyImage", img_empty as *const (), "@@:", true),
            ("imageWithCGImage:", img_with_cg as *const (), "@@:^v", true),
            ("imageWithCGImage:options:", img_with_cg_opts as *const (), "@@:^v@", true),
            ("imageWithCVPixelBuffer:", img_with_cv as *const (), "@@:^v", true),
            ("imageWithCVPixelBuffer:options:", img_with_cv_opts as *const (), "@@:^v@", true),
            ("imageWithData:", img_with_data as *const (), "@@:@", true),
            ("imageWithData:options:", img_with_data_opts as *const (), "@@:@@", true),
            ("imageWithContentsOfURL:", img_with_url as *const (), "@@:@", true),
            ("imageWithColor:", img_with_color as *const (), "@@:@", true),
            ("imageWithBitmapData:bytesPerRow:size:format:colorSpace:", img_with_bitmap as *const (), "@@:@Q{CGSize=dd}i^v", true),
            ("initWithCGImage:", img_init_cg as *const (), "@@:^v", false),
            ("initWithCGImage:options:", img_init_cg_opts as *const (), "@@:^v@", false),
            ("initWithCVPixelBuffer:", img_init_cv as *const (), "@@:^v", false),
            ("initWithCVPixelBuffer:options:", img_init_cv_opts as *const (), "@@:^v@", false),
            ("initWithData:", img_init_data as *const (), "@@:@", false),
            ("initWithData:options:", img_init_data_opts as *const (), "@@:@@", false),
            ("initWithContentsOfURL:", img_init_url as *const (), "@@:@", false),
            ("initWithColor:", img_init_color as *const (), "@@:@", false),
            ("initWithBitmapData:bytesPerRow:size:format:colorSpace:", img_init_bitmap as *const (), "@@:@Q{CGSize=dd}i^v", false),
            ("extent", img_extent as *const (), "{CGRect=dddd}@:", false),
            ("properties", img_props as *const (), "@@:", false),
            ("CGImage", img_cgimage as *const (), "^v@:", false),
            ("pixelBuffer", img_pixel_buf as *const (), "^v@:", false),
            ("imageByCroppingToRect:", img_by_cropping as *const (), "@@:{CGRect=dddd}", false),
            ("imageByClampingToExtent", img_by_clamping as *const (), "@@:", false),
            ("imageByClampingToRect:", img_by_clamping_rect as *const (), "@@:{CGRect=dddd}", false),
            ("imageByApplyingTransform:", img_by_transform as *const (), "@@:{CGAffineTransform=dddddd}", false),
            ("imageByCompositingOverImage:", img_by_compositing as *const (), "@@:@", false),
            ("imageByApplyingGaussianBlurWithSigma:", img_by_blur as *const (), "@@:d", false),
            ("imageByApplyingFilter:", img_by_filter as *const (), "@@:@", false),
            ("imageByApplyingFilter:withInputParameters:", img_by_filter_params as *const (), "@@:@@", false),
            ("dealloc", img_dealloc as *const (), "v@:", false),
        ],
    );

    ou::def_class(
        "CIFilter",
        "NSObject",
        &[
            ("filterWithName:", flt_with_name as *const (), "@@:@", true),
            ("filterWithName:withInputParameters:", flt_with_name_params as *const (), "@@:@@", true),
            ("filterNamesInCategory:", flt_names_cat as *const (), "@@:@", true),
            ("filterNamesInCategories:", flt_names_cat as *const (), "@@:@", true),
            ("name", flt_name as *const (), "@@:", false),
            ("setDefaults", flt_set_defaults as *const (), "v@:", false),
            ("setValue:forKey:", flt_set_val as *const (), "v@:@@", false),
            ("valueForKey:", flt_get_val as *const (), "@@:@", false),
            ("inputKeys", flt_input_keys as *const (), "@@:", false),
            ("outputKeys", flt_output_keys as *const (), "@@:", false),
            ("attributes", flt_attributes as *const (), "@@:", false),
            ("outputImage", flt_output_image as *const (), "@@:", false),
            ("dealloc", flt_dealloc as *const (), "v@:", false),
        ],
    );

    ou::def_class(
        "CIContext",
        "NSObject",
        &[
            ("context", ctx_default as *const (), "@@:", true),
            ("contextWithOptions:", ctx_with_opts as *const (), "@@:@", true),
            ("contextWithCGContext:options:", ctx_with_cg as *const (), "@@:^v@", true),
            ("contextWithMTLDevice:", ctx_with_mtl as *const (), "@@:@", true),
            ("contextWithMTLDevice:options:", ctx_with_mtl_opts as *const (), "@@:@@", true),
            ("createCGImage:fromRect:", ctx_create_cgimage as *const (), "^v@:@{CGRect=dddd}", false),
            ("createCGImage:fromRect:format:colorSpace:", ctx_create_cgimage_fmt as *const (), "^v@:@{CGRect=dddd}i^v", false),
            ("render:toBitmap:rowBytes:bounds:format:colorSpace:", ctx_render_bitmap as *const (), "v@:@^vq{CGRect=dddd}i^v", false),
            ("render:toCVPixelBuffer:", ctx_render_cv as *const (), "v@:@^v", false),
            ("render:toCVPixelBuffer:bounds:colorSpace:", ctx_render_cv_bounds as *const (), "v@:@^v{CGRect=dddd}^v", false),
            ("drawImage:inRect:fromRect:", ctx_draw_image as *const (), "v@:@{CGRect=dddd}{CGRect=dddd}", false),
            ("dealloc", ctx_dealloc as *const (), "v@:", false),
        ],
    );

    ou::def_class(
        "CIDetector",
        "NSObject",
        &[
            ("detectorOfType:context:options:", det_of_type as *const (), "@@:@@@", true),
            ("featuresInImage:", det_features as *const (), "@@:@", false),
            ("featuresInImage:options:", det_features_opts as *const (), "@@:@@", false),
        ],
    );
    ou::def_class(
        "CIFeature",
        "NSObject",
        &[
            ("type", feat_type as *const (), "@@:", false),
            ("bounds", feat_bounds as *const (), "{CGRect=dddd}@:", false),
        ],
    );
    ou::def_class("CITextFeature", "CIFeature", &[]);
    ou::def_class("CIFaceFeature", "CIFeature", &[]);
    ou::def_class(
        "CIQRCodeFeature",
        "CIFeature",
        &[("messageString", feat_msg as *const (), "@@:", false)],
    );

    ou::def_class(
        "CIKernel",
        "NSObject",
        &[("kernelWithString:", krn_with_str as *const (), "@@:@", true)],
    );
    ou::def_class("CIColorKernel", "CIKernel", &[]);
    ou::def_class("CIWarpKernel", "CIKernel", &[]);
    ou::def_class("CIBlendKernel", "CIColorKernel", &[]);
}

pub fn resolve(name: &str) -> Option<u64> {
    let n = name.strip_prefix('_').unwrap_or(name);
    match n {
        "kCIFormatARGB8" => {
            static C: OnceLock<u64> = OnceLock::new();
            return Some(*C.get_or_init(|| const_i32(CI_FORMAT_ARGB8)));
        }
        "kCIFormatBGRA8" => {
            static C: OnceLock<u64> = OnceLock::new();
            return Some(*C.get_or_init(|| const_i32(CI_FORMAT_BGRA8)));
        }
        "kCIFormatRGBA8" => {
            static C: OnceLock<u64> = OnceLock::new();
            return Some(*C.get_or_init(|| const_i32(CI_FORMAT_RGBA8)));
        }
        "kCIFormatABGR8" => {
            static C: OnceLock<u64> = OnceLock::new();
            return Some(*C.get_or_init(|| const_i32(CI_FORMAT_ABGR8)));
        }
        "kCIFormatRGBAf" => {
            static C: OnceLock<u64> = OnceLock::new();
            return Some(*C.get_or_init(|| const_i32(CI_FORMAT_RGBAF)));
        }
        "kCIFormatL8" => {
            static C: OnceLock<u64> = OnceLock::new();
            return Some(*C.get_or_init(|| const_i32(CI_FORMAT_L8)));
        }
        _ => {}
    }
    let s = match n {
        "kCIContextName"
        | "kCIContextOutputColorSpace"
        | "kCIContextWorkingColorSpace"
        | "kCIContextWorkingFormat"
        | "kCIContextUseSoftwareRenderer"
        | "kCIContextHighQualityDownsample"
        | "kCIImageColorSpace"
        | "kCIImageProperties"
        | "kCIImageApplyOrientationProperty" => n,
        "kCIInputImageKey" => "inputImage",
        "kCIInputBackgroundImageKey" => "inputBackgroundImage",
        "kCIInputBrightnessKey" => "inputBrightness",
        "kCIInputContrastKey" => "inputContrast",
        "kCIInputSaturationKey" => "inputSaturation",
        "kCIInputColorKey" => "inputColor",
        "kCIInputIntensityKey" => "inputIntensity",
        "kCIInputAngleKey" => "inputAngle",
        "kCIInputRadiusKey" => "inputRadius",
        "kCIInputSharpnessKey" => "inputSharpness",
        "kCIInputEVKey" => "inputEV",
        "kCIInputExtentKey" => "inputExtent",
        "kCIInputTransformKey" => "inputTransform",
        "kCIInputCenterKey" => "inputCenter",
        "kCIInputWidthKey" => "inputWidth",
        "kCIOutputImageKey" => "outputImage",
        "CIDetectorTypeFace"
        | "CIDetectorTypeText"
        | "CIDetectorTypeQRCode"
        | "CIDetectorTypeRectangle"
        | "CIDetectorAccuracy"
        | "CIDetectorAccuracyLow"
        | "CIDetectorAccuracyHigh" => n,
        _ => return None,
    };
    Some(constant_str(s))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frameworks::objc;

    #[test]
    fn vulkan_gpu_and_avx2_cpu_color_controls_and_gaussian_blur_render_accurately() {
        crate::frameworks::foundation::ensure();
        register();

        // Build a 16x16 RGBA8 test image: top-left quadrant pure red (200, 40, 20, 255), rest (40, 120, 220, 255).
        let (w, h) = (16usize, 16usize);
        let mut src_rgba = vec![0u8; w * h * 4];
        for y in 0..h {
            for x in 0..w {
                let off = (y * w + x) * 4;
                let px = if x < 8 && y < 8 { [200, 40, 20, 255] } else { [40, 120, 220, 255] };
                src_rgba[off..off + 4].copy_from_slice(&px);
            }
        }
        let prov = unsafe { cgimg::CGDataProviderCreateWithData(std::ptr::null_mut(), src_rgba.as_ptr(), src_rgba.len(), None) };
        let cs = unsafe { cgcolor::CGColorSpaceCreateDeviceRGB() };
        let cg = unsafe { cgimg::CGImageCreate(w, h, 8, 32, w * 4, cs, cgimg::ALPHA_LAST, prov, std::ptr::null(), false, 0) };
        cf::release(cs);
        cf::release(prov);

        let ci = ou::send(ou::cls("CIImage"), "imageWithCGImage:", &[cg as u64]);
        assert_ne!(ci, 0);

        // Apply CIColorInvert -> CIColorControls(brightness +0.1) -> CIGaussianBlur(radius 1.5).
        let inv = ou::send(ou::cls("CIFilter"), "filterWithName:", &[ou::ns("CIColorInvert")]);
        assert_ne!(inv, 0);
        ou::send(inv, "setValue:forKey:", &[ci, ou::ns("inputImage")]);
        let inv_out = ou::send(inv, "outputImage", &[]);
        assert_ne!(inv_out, 0);

        let cc = ou::send(ou::cls("CIFilter"), "filterWithName:", &[ou::ns("CIColorControls")]);
        ou::send(cc, "setValue:forKey:", &[inv_out, ou::ns("inputImage")]);
        ou::send(cc, "setValue:forKey:", &[ou::ns_num_f(0.1), ou::ns("inputBrightness")]);
        let cc_out = ou::send(cc, "outputImage", &[]);

        let rect = CGRect {
            origin: CGPoint { x: 0.0, y: 0.0 },
            size: CGSize { width: 16.0, height: 16.0 },
        };

        // Render through default (Vulkan GPU when available) context AND forced software (AVX2 SIMD) context.
        let gpu_ctx = ou::send(ou::cls("CIContext"), "context", &[]);
        let sw_opts = ou::ns_dict(&[("kCIContextUseSoftwareRenderer", ou::ns_bool(true))]);
        let sw_ctx = ou::send(ou::cls("CIContext"), "contextWithOptions:", &[sw_opts]);

        let msg_send = objc::resolve("_objc_msgSend").expect("objc_msgSend");
        type RenderFn = unsafe extern "C" fn(u64, u64, u64, *mut u8, isize, CGRect, i32, u64);
        let render_msg: RenderFn = unsafe { std::mem::transmute(msg_send) };
        let sel = objc::selector("render:toBitmap:rowBytes:bounds:format:colorSpace:");

        let mut gpu_buf = vec![0u8; w * h * 4];
        let mut sw_buf = vec![0u8; w * h * 4];
        unsafe {
            render_msg(gpu_ctx, sel, cc_out, gpu_buf.as_mut_ptr(), (w * 4) as isize, rect, CI_FORMAT_RGBA8, 0);
            render_msg(sw_ctx, sel, cc_out, sw_buf.as_mut_ptr(), (w * 4) as isize, rect, CI_FORMAT_RGBA8, 0);
        }

        // Inverted (200, 40, 20)/255 + 0.1 = (55/255 + 0.1, 215/255 + 0.1, 235/255 + 0.1) = ~(81, 241, 255, 255).
        assert!((sw_buf[0] as i32 - 81).abs() <= 2, "got {:?}", &sw_buf[0..4]);
        assert!((sw_buf[1] as i32 - 241).abs() <= 2, "got {:?}", &sw_buf[0..4]);
        assert_eq!(sw_buf[2], 255);
        assert_eq!(sw_buf[3], 255);

        // GPU (Vulkan SPIR-V) and CPU (AVX2 SIMD) paths must agree within +/- 1 LSB everywhere!
        for (a, b) in gpu_buf.iter().zip(sw_buf.iter()) {
            assert!((*a as i32 - *b as i32).abs() <= 1, "gpu={a} vs sw={b}");
        }

        // Gaussian blur softens the quadrant boundary at (7, 7) -> (8, 8).
        let blur = ou::send(ou::cls("CIFilter"), "filterWithName:", &[ou::ns("CIGaussianBlur")]);
        ou::send(blur, "setValue:forKey:", &[ci, ou::ns("inputImage")]);
        ou::send(blur, "setValue:forKey:", &[ou::ns_num_f(2.0), ou::ns("inputRadius")]);
        let blur_out = ou::send(blur, "outputImage", &[]);
        type CreateCgFn = unsafe extern "C" fn(u64, u64, u64, CGRect) -> CFTypeRef;
        let create_cg: CreateCgFn = unsafe { std::mem::transmute(msg_send) };
        let out_cg = unsafe { create_cg(sw_ctx, objc::selector("createCGImage:fromRect:"), blur_out, rect) };
        assert!(!out_cg.is_null());
        let out_im = cgimg::image_body(out_cg).expect("CGImage body");
        let edge_r = out_im.rgba[(7 * w + 7) * 4];
        assert!(edge_r > 60 && edge_r < 190, "blurred boundary r={edge_r}");

        cf::release(out_cg);
        cf::release(cg);
    }
}
