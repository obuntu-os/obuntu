//! Accelerate vDSP and vForce: the vector, filter, convolution and FFT calls Mac apps import.
//!
//! Strides are element steps, lengths count elements (vDSP.h). Unit-stride calls take AVX2/FMA
//! kernels (runtime-detected) and fall back to scalar code on any other CPU; strided calls use
//! the scalar path. Complex data is split-complex (`DSPSplitComplex`, passed by pointer).
//!
//! FFT conventions (checked against a reference DFT in the tests): the forward transform uses
//! e^{-i...}; real transforms (`zrip`, `zrop`, `zript`, DFT `zrop`) take the signal packed as
//! even samples in `realp` and odd samples in `imagp`, return N/2 packed bins with the DC bin in
//! `realp[0]` and the Nyquist bin in `imagp[0]`, and scale the forward output by 2 and the
//! inverse by 1 (so a forward + inverse round trip multiplies by 2N, as on macOS). Complex
//! transforms (`zip`, `zop`) are unscaled both ways.

#![allow(clippy::too_many_arguments)]

use std::ffi::{c_int, c_void};
use std::ops::{Add, Mul, Neg, Sub};

type Stride = isize;
type Len = usize;

// ---------------------------------------------------------------- split complex

/// DSPSplitComplex (single precision).
#[repr(C)]
#[derive(Clone, Copy)]
pub struct SplitComplex {
    pub realp: *mut f32,
    pub imagp: *mut f32,
}
/// DSPDoubleSplitComplex.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct SplitComplexD {
    pub realp: *mut f64,
    pub imagp: *mut f64,
}

// ---------------------------------------------------------------- CPU features

#[cfg(target_arch = "x86_64")]
fn avx2() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    // OBUNTU_MAC_SCALAR=1 forces the portable path (used to test it on AVX2 machines).
    *ON.get_or_init(|| std::env::var_os("OBUNTU_MAC_SCALAR").is_none() && is_x86_feature_detected!("avx2") && is_x86_feature_detected!("fma"))
}
#[cfg(not(target_arch = "x86_64"))]
fn avx2() -> bool {
    false
}

#[cfg(target_arch = "x86_64")]
mod k {
    //! AVX2/FMA kernels over unit-stride data. Pointers may alias exactly (in-place calls).
    use std::arch::x86_64::*;

    pub const ADD: u8 = 0;
    pub const SUB: u8 = 1;
    pub const MUL: u8 = 2;
    pub const DIV: u8 = 3;

    #[target_feature(enable = "avx2,fma")]
    pub unsafe fn bin<const OP: u8>(a: *const f32, b: *const f32, c: *mut f32, n: usize) {
        let mut i = 0;
        while i + 8 <= n {
            let x = _mm256_loadu_ps(a.add(i));
            let y = _mm256_loadu_ps(b.add(i));
            let r = match OP {
                ADD => _mm256_add_ps(x, y),
                SUB => _mm256_sub_ps(x, y),
                MUL => _mm256_mul_ps(x, y),
                _ => _mm256_div_ps(x, y),
            };
            _mm256_storeu_ps(c.add(i), r);
            i += 8;
        }
        while i < n {
            let (x, y) = (*a.add(i), *b.add(i));
            *c.add(i) = match OP {
                ADD => x + y,
                SUB => x - y,
                MUL => x * y,
                _ => x / y,
            };
            i += 1;
        }
    }

    /// c = a OP scalar (scalar on the right).
    #[target_feature(enable = "avx2,fma")]
    pub unsafe fn bin_s<const OP: u8>(a: *const f32, s: f32, c: *mut f32, n: usize) {
        let sv = _mm256_set1_ps(s);
        let mut i = 0;
        while i + 8 <= n {
            let x = _mm256_loadu_ps(a.add(i));
            let r = match OP {
                ADD => _mm256_add_ps(x, sv),
                SUB => _mm256_sub_ps(x, sv),
                MUL => _mm256_mul_ps(x, sv),
                _ => _mm256_div_ps(x, sv),
            };
            _mm256_storeu_ps(c.add(i), r);
            i += 8;
        }
        while i < n {
            let x = *a.add(i);
            *c.add(i) = match OP {
                ADD => x + s,
                SUB => x - s,
                MUL => x * s,
                _ => x / s,
            };
            i += 1;
        }
    }

    /// d = a*s + c
    #[target_feature(enable = "avx2,fma")]
    pub unsafe fn sma(a: *const f32, s: f32, c: *const f32, d: *mut f32, n: usize) {
        let sv = _mm256_set1_ps(s);
        let mut i = 0;
        while i + 8 <= n {
            let r = _mm256_fmadd_ps(_mm256_loadu_ps(a.add(i)), sv, _mm256_loadu_ps(c.add(i)));
            _mm256_storeu_ps(d.add(i), r);
            i += 8;
        }
        while i < n {
            *d.add(i) = (*a.add(i)).mul_add(s, *c.add(i));
            i += 1;
        }
    }

    /// e = a*s1 + c*s2
    #[target_feature(enable = "avx2,fma")]
    pub unsafe fn smsma(a: *const f32, s1: f32, c: *const f32, s2: f32, e: *mut f32, n: usize) {
        let (v1, v2) = (_mm256_set1_ps(s1), _mm256_set1_ps(s2));
        let mut i = 0;
        while i + 8 <= n {
            let t = _mm256_mul_ps(_mm256_loadu_ps(c.add(i)), v2);
            let r = _mm256_fmadd_ps(_mm256_loadu_ps(a.add(i)), v1, t);
            _mm256_storeu_ps(e.add(i), r);
            i += 8;
        }
        while i < n {
            *e.add(i) = *a.add(i) * s1 + *c.add(i) * s2;
            i += 1;
        }
    }

    #[target_feature(enable = "avx2,fma")]
    pub unsafe fn dot(a: *const f32, b: *const f32, n: usize) -> f32 {
        let mut acc0 = _mm256_setzero_ps();
        let mut acc1 = _mm256_setzero_ps();
        let mut i = 0;
        while i + 16 <= n {
            acc0 = _mm256_fmadd_ps(_mm256_loadu_ps(a.add(i)), _mm256_loadu_ps(b.add(i)), acc0);
            acc1 = _mm256_fmadd_ps(_mm256_loadu_ps(a.add(i + 8)), _mm256_loadu_ps(b.add(i + 8)), acc1);
            i += 16;
        }
        if i + 8 <= n {
            acc0 = _mm256_fmadd_ps(_mm256_loadu_ps(a.add(i)), _mm256_loadu_ps(b.add(i)), acc0);
            i += 8;
        }
        let mut s = hsum(_mm256_add_ps(acc0, acc1));
        while i < n {
            s = (*a.add(i)).mul_add(*b.add(i), s);
            i += 1;
        }
        s
    }

    #[target_feature(enable = "avx2,fma")]
    pub unsafe fn sum(a: *const f32, n: usize) -> f32 {
        let mut acc = _mm256_setzero_ps();
        let mut i = 0;
        while i + 8 <= n {
            acc = _mm256_add_ps(acc, _mm256_loadu_ps(a.add(i)));
            i += 8;
        }
        let mut s = hsum(acc);
        while i < n {
            s += *a.add(i);
            i += 1;
        }
        s
    }

    #[target_feature(enable = "avx2,fma")]
    pub unsafe fn sumsq(a: *const f32, n: usize) -> f32 {
        dot(a, a, n)
    }

    #[target_feature(enable = "avx2,fma")]
    pub unsafe fn maxmag(a: *const f32, n: usize) -> f32 {
        let mask = _mm256_castsi256_ps(_mm256_set1_epi32(0x7fff_ffff));
        let mut m = _mm256_setzero_ps();
        let mut i = 0;
        while i + 8 <= n {
            m = _mm256_max_ps(m, _mm256_and_ps(_mm256_loadu_ps(a.add(i)), mask));
            i += 8;
        }
        let mut lanes = [0f32; 8];
        _mm256_storeu_ps(lanes.as_mut_ptr(), m);
        let mut best = lanes.iter().copied().fold(0.0f32, f32::max);
        while i < n {
            best = best.max((*a.add(i)).abs());
            i += 1;
        }
        best
    }

    #[target_feature(enable = "avx2,fma")]
    pub unsafe fn clip(a: *const f32, lo: f32, hi: f32, c: *mut f32, n: usize) {
        let (l, h) = (_mm256_set1_ps(lo), _mm256_set1_ps(hi));
        let mut i = 0;
        while i + 8 <= n {
            let r = _mm256_min_ps(_mm256_max_ps(_mm256_loadu_ps(a.add(i)), l), h);
            _mm256_storeu_ps(c.add(i), r);
            i += 8;
        }
        while i < n {
            *c.add(i) = (*a.add(i)).max(lo).min(hi);
            i += 1;
        }
    }

    #[target_feature(enable = "avx2,fma")]
    unsafe fn hsum(v: __m256) -> f32 {
        let lo = _mm256_castps256_ps128(v);
        let hi = _mm256_extractf128_ps(v, 1);
        let s = _mm_add_ps(lo, hi);
        let s = _mm_add_ps(s, _mm_movehl_ps(s, s));
        let s = _mm_add_ss(s, _mm_shuffle_ps(s, s, 1));
        _mm_cvtss_f32(s)
    }

    /// c[i] = sum_p a[i+p] * f[p]   (correlation, unit strides)
    #[target_feature(enable = "avx2,fma")]
    pub unsafe fn conv(a: *const f32, f: *const f32, c: *mut f32, n: usize, p: usize) {
        let mut i = 0;
        // Eight outputs at a time: acc += broadcast(f[t]) * a[i+t .. i+t+8].
        while i + 8 <= n {
            let mut acc = _mm256_setzero_ps();
            for t in 0..p {
                acc = _mm256_fmadd_ps(_mm256_set1_ps(*f.add(t)), _mm256_loadu_ps(a.add(i + t)), acc);
            }
            _mm256_storeu_ps(c.add(i), acc);
            i += 8;
        }
        while i < n {
            *c.add(i) = dot(a.add(i), f, p);
            i += 1;
        }
    }

    /// Complex multiply-accumulate on split data: (dr, di) = (ar, ai)*(br, bi) [+ (cr, ci)],
    /// optionally with A conjugated.
    #[target_feature(enable = "avx2,fma")]
    pub unsafe fn zmul<const CONJ: bool, const ACC: bool>(
        ar: *const f32,
        ai: *const f32,
        br: *const f32,
        bi: *const f32,
        cr: *const f32,
        ci: *const f32,
        dr: *mut f32,
        di: *mut f32,
        n: usize,
    ) {
        let mut i = 0;
        while i + 8 <= n {
            let (xr, xi) = (_mm256_loadu_ps(ar.add(i)), _mm256_loadu_ps(ai.add(i)));
            let (yr, yi) = (_mm256_loadu_ps(br.add(i)), _mm256_loadu_ps(bi.add(i)));
            // re = xr*yr -/+ xi*yi ; im = xr*yi +/- xi*yr
            let (mut re, mut im);
            if CONJ {
                re = _mm256_fmadd_ps(xi, yi, _mm256_mul_ps(xr, yr));
                im = _mm256_fnmadd_ps(xi, yr, _mm256_mul_ps(xr, yi));
            } else {
                re = _mm256_fnmadd_ps(xi, yi, _mm256_mul_ps(xr, yr));
                im = _mm256_fmadd_ps(xi, yr, _mm256_mul_ps(xr, yi));
            }
            if ACC {
                re = _mm256_add_ps(re, _mm256_loadu_ps(cr.add(i)));
                im = _mm256_add_ps(im, _mm256_loadu_ps(ci.add(i)));
            }
            _mm256_storeu_ps(dr.add(i), re);
            _mm256_storeu_ps(di.add(i), im);
            i += 8;
        }
        while i < n {
            let (xr, xi) = (*ar.add(i), *ai.add(i));
            let (yr, yi) = (*br.add(i), *bi.add(i));
            let (mut re, mut im) = if CONJ { (xr * yr + xi * yi, xr * yi - xi * yr) } else { (xr * yr - xi * yi, xr * yi + xi * yr) };
            if ACC {
                re += *cr.add(i);
                im += *ci.add(i);
            }
            *dr.add(i) = re;
            *di.add(i) = im;
            i += 1;
        }
    }

    /// One radix-2 butterfly stage over contiguous split data (`h` butterflies per block).
    #[target_feature(enable = "avx2,fma")]
    pub unsafe fn butterflies(re: *mut f32, im: *mut f32, wr: *const f32, wi: *const f32, n: usize, h: usize) {
        let mut base = 0;
        while base < n {
            let mut j = 0;
            while j + 8 <= h {
                let (ar, ai) = (_mm256_loadu_ps(re.add(base + j)), _mm256_loadu_ps(im.add(base + j)));
                let (br0, bi0) = (_mm256_loadu_ps(re.add(base + j + h)), _mm256_loadu_ps(im.add(base + j + h)));
                let (cr, ci) = (_mm256_loadu_ps(wr.add(j)), _mm256_loadu_ps(wi.add(j)));
                let tr = _mm256_fnmadd_ps(bi0, ci, _mm256_mul_ps(br0, cr));
                let ti = _mm256_fmadd_ps(bi0, cr, _mm256_mul_ps(br0, ci));
                _mm256_storeu_ps(re.add(base + j), _mm256_add_ps(ar, tr));
                _mm256_storeu_ps(im.add(base + j), _mm256_add_ps(ai, ti));
                _mm256_storeu_ps(re.add(base + j + h), _mm256_sub_ps(ar, tr));
                _mm256_storeu_ps(im.add(base + j + h), _mm256_sub_ps(ai, ti));
                j += 8;
            }
            while j < h {
                let (ar, ai) = (*re.add(base + j), *im.add(base + j));
                let (br0, bi0) = (*re.add(base + j + h), *im.add(base + j + h));
                let (cr, ci) = (*wr.add(j), *wi.add(j));
                let (tr, ti) = (br0 * cr - bi0 * ci, br0 * ci + bi0 * cr);
                *re.add(base + j) = ar + tr;
                *im.add(base + j) = ai + ti;
                *re.add(base + j + h) = ar - tr;
                *im.add(base + j + h) = ai - ti;
                j += 1;
            }
            base += 2 * h;
        }
    }

    #[target_feature(enable = "avx2,fma")]
    pub unsafe fn bin_d<const OP: u8>(a: *const f64, b: *const f64, c: *mut f64, n: usize) {
        let mut i = 0;
        while i + 4 <= n {
            let x = _mm256_loadu_pd(a.add(i));
            let y = _mm256_loadu_pd(b.add(i));
            let r = match OP {
                ADD => _mm256_add_pd(x, y),
                SUB => _mm256_sub_pd(x, y),
                MUL => _mm256_mul_pd(x, y),
                _ => _mm256_div_pd(x, y),
            };
            _mm256_storeu_pd(c.add(i), r);
            i += 4;
        }
        while i < n {
            let (x, y) = (*a.add(i), *b.add(i));
            *c.add(i) = match OP {
                ADD => x + y,
                SUB => x - y,
                MUL => x * y,
                _ => x / y,
            };
            i += 1;
        }
    }

    #[target_feature(enable = "avx2,fma")]
    pub unsafe fn bin_sd<const OP: u8>(a: *const f64, s: f64, c: *mut f64, n: usize) {
        let sv = _mm256_set1_pd(s);
        let mut i = 0;
        while i + 4 <= n {
            let x = _mm256_loadu_pd(a.add(i));
            let r = match OP {
                ADD => _mm256_add_pd(x, sv),
                SUB => _mm256_sub_pd(x, sv),
                MUL => _mm256_mul_pd(x, sv),
                _ => _mm256_div_pd(x, sv),
            };
            _mm256_storeu_pd(c.add(i), r);
            i += 4;
        }
        while i < n {
            let x = *a.add(i);
            *c.add(i) = match OP {
                ADD => x + s,
                SUB => x - s,
                MUL => x * s,
                _ => x / s,
            };
            i += 1;
        }
    }

    #[target_feature(enable = "avx2,fma")]
    pub unsafe fn dot_d(a: *const f64, b: *const f64, n: usize) -> f64 {
        let mut acc = _mm256_setzero_pd();
        let mut i = 0;
        while i + 4 <= n {
            acc = _mm256_fmadd_pd(_mm256_loadu_pd(a.add(i)), _mm256_loadu_pd(b.add(i)), acc);
            i += 4;
        }
        let mut lanes = [0.0f64; 4];
        _mm256_storeu_pd(lanes.as_mut_ptr(), acc);
        let mut s = (lanes[0] + lanes[1]) + (lanes[2] + lanes[3]);
        while i < n {
            s = (*a.add(i)).mul_add(*b.add(i), s);
            i += 1;
        }
        s
    }

    #[target_feature(enable = "avx2,fma")]
    pub unsafe fn conv_d(a: *const f64, f: *const f64, c: *mut f64, n: usize, p: usize) {
        let mut i = 0;
        while i + 4 <= n {
            let mut acc = _mm256_setzero_pd();
            for t in 0..p {
                acc = _mm256_fmadd_pd(_mm256_set1_pd(*f.add(t)), _mm256_loadu_pd(a.add(i + t)), acc);
            }
            _mm256_storeu_pd(c.add(i), acc);
            i += 4;
        }
        while i < n {
            *c.add(i) = dot_d(a.add(i), f, p);
            i += 1;
        }
    }

    #[target_feature(enable = "avx2,fma")]
    pub unsafe fn butterflies_d(re: *mut f64, im: *mut f64, wr: *const f64, wi: *const f64, n: usize, h: usize) {
        let mut base = 0;
        while base < n {
            let mut j = 0;
            while j + 4 <= h {
                let (ar, ai) = (_mm256_loadu_pd(re.add(base + j)), _mm256_loadu_pd(im.add(base + j)));
                let (br0, bi0) = (_mm256_loadu_pd(re.add(base + j + h)), _mm256_loadu_pd(im.add(base + j + h)));
                let (cr, ci) = (_mm256_loadu_pd(wr.add(j)), _mm256_loadu_pd(wi.add(j)));
                let tr = _mm256_fnmadd_pd(bi0, ci, _mm256_mul_pd(br0, cr));
                let ti = _mm256_fmadd_pd(bi0, cr, _mm256_mul_pd(br0, ci));
                _mm256_storeu_pd(re.add(base + j), _mm256_add_pd(ar, tr));
                _mm256_storeu_pd(im.add(base + j), _mm256_add_pd(ai, ti));
                _mm256_storeu_pd(re.add(base + j + h), _mm256_sub_pd(ar, tr));
                _mm256_storeu_pd(im.add(base + j + h), _mm256_sub_pd(ai, ti));
                j += 4;
            }
            while j < h {
                let (ar, ai) = (*re.add(base + j), *im.add(base + j));
                let (br0, bi0) = (*re.add(base + j + h), *im.add(base + j + h));
                let (cr, ci) = (*wr.add(j), *wi.add(j));
                let (tr, ti) = (br0 * cr - bi0 * ci, br0 * ci + bi0 * cr);
                *re.add(base + j) = ar + tr;
                *im.add(base + j) = ai + ti;
                *re.add(base + j + h) = ar - tr;
                *im.add(base + j + h) = ai - ti;
                j += 1;
            }
            base += 2 * h;
        }
    }
}

// ---------------------------------------------------------------- strided helpers

unsafe fn ld<T: Copy>(p: *const T, i: usize, s: Stride) -> T {
    unsafe { *p.offset(i as isize * s) }
}
unsafe fn st<T>(p: *mut T, i: usize, s: Stride, v: T) {
    unsafe { *p.offset(i as isize * s) = v };
}

/// Binary vector op `c = op(a, b)` with strides; unit-stride calls use AVX2.
unsafe fn binary(a: *const f32, ia: Stride, b: *const f32, ib: Stride, c: *mut f32, ic: Stride, n: Len, op: u8) {
    #[cfg(target_arch = "x86_64")]
    if ia == 1 && ib == 1 && ic == 1 && avx2() {
        unsafe {
            match op {
                k::ADD => k::bin::<{ k::ADD }>(a, b, c, n),
                k::SUB => k::bin::<{ k::SUB }>(a, b, c, n),
                k::MUL => k::bin::<{ k::MUL }>(a, b, c, n),
                _ => k::bin::<{ k::DIV }>(a, b, c, n),
            }
        }
        return;
    }
    for i in 0..n {
        unsafe {
            let (x, y) = (ld(a, i, ia), ld(b, i, ib));
            st(
                c,
                i,
                ic,
                match op {
                    0 => x + y,
                    1 => x - y,
                    2 => x * y,
                    _ => x / y,
                },
            );
        }
    }
}

unsafe fn binary_s(a: *const f32, ia: Stride, s: f32, c: *mut f32, ic: Stride, n: Len, op: u8) {
    #[cfg(target_arch = "x86_64")]
    if ia == 1 && ic == 1 && avx2() {
        unsafe {
            match op {
                k::ADD => k::bin_s::<{ k::ADD }>(a, s, c, n),
                k::SUB => k::bin_s::<{ k::SUB }>(a, s, c, n),
                k::MUL => k::bin_s::<{ k::MUL }>(a, s, c, n),
                _ => k::bin_s::<{ k::DIV }>(a, s, c, n),
            }
        }
        return;
    }
    for i in 0..n {
        unsafe {
            let x = ld(a, i, ia);
            st(
                c,
                i,
                ic,
                match op {
                    0 => x + s,
                    1 => x - s,
                    2 => x * s,
                    _ => x / s,
                },
            );
        }
    }
}

extern "C" fn vadd(a: *const f32, ia: Stride, b: *const f32, ib: Stride, c: *mut f32, ic: Stride, n: Len) {
    unsafe { binary(a, ia, b, ib, c, ic, n, 0) }
}
/// C = A - B (vDSP takes the subtrahend first: vDSP_vsub(B, IB, A, IA, C, IC, N)).
extern "C" fn vsub(b: *const f32, ib: Stride, a: *const f32, ia: Stride, c: *mut f32, ic: Stride, n: Len) {
    unsafe { binary(a, ia, b, ib, c, ic, n, 1) }
}
extern "C" fn vmul(a: *const f32, ia: Stride, b: *const f32, ib: Stride, c: *mut f32, ic: Stride, n: Len) {
    unsafe { binary(a, ia, b, ib, c, ic, n, 2) }
}
/// C = A / B (divisor first: vDSP_vdiv(B, IB, A, IA, C, IC, N)).
extern "C" fn vdiv(b: *const f32, ib: Stride, a: *const f32, ia: Stride, c: *mut f32, ic: Stride, n: Len) {
    unsafe { binary(a, ia, b, ib, c, ic, n, 3) }
}
extern "C" fn vsmul(a: *const f32, ia: Stride, s: *const f32, c: *mut f32, ic: Stride, n: Len) {
    unsafe { binary_s(a, ia, *s, c, ic, n, 2) }
}
extern "C" fn vsadd(a: *const f32, ia: Stride, s: *const f32, c: *mut f32, ic: Stride, n: Len) {
    unsafe { binary_s(a, ia, *s, c, ic, n, 0) }
}
extern "C" fn vsdiv(a: *const f32, ia: Stride, s: *const f32, c: *mut f32, ic: Stride, n: Len) {
    unsafe { binary_s(a, ia, *s, c, ic, n, 3) }
}
extern "C" fn vsmul_d(a: *const f64, ia: Stride, s: *const f64, c: *mut f64, ic: Stride, n: Len) {
    let s = unsafe { *s };
    #[cfg(target_arch = "x86_64")]
    if ia == 1 && ic == 1 && avx2() {
        return unsafe { k::bin_sd::<{ k::MUL }>(a, s, c, n) };
    }
    for i in 0..n {
        unsafe { st(c, i, ic, ld(a, i, ia) * s) };
    }
}
extern "C" fn vsadd_d(a: *const f64, ia: Stride, s: *const f64, c: *mut f64, ic: Stride, n: Len) {
    let s = unsafe { *s };
    #[cfg(target_arch = "x86_64")]
    if ia == 1 && ic == 1 && avx2() {
        return unsafe { k::bin_sd::<{ k::ADD }>(a, s, c, n) };
    }
    for i in 0..n {
        unsafe { st(c, i, ic, ld(a, i, ia) + s) };
    }
}
extern "C" fn vsdiv_d(a: *const f64, ia: Stride, s: *const f64, c: *mut f64, ic: Stride, n: Len) {
    let s = unsafe { *s };
    #[cfg(target_arch = "x86_64")]
    if ia == 1 && ic == 1 && avx2() {
        return unsafe { k::bin_sd::<{ k::DIV }>(a, s, c, n) };
    }
    for i in 0..n {
        unsafe { st(c, i, ic, ld(a, i, ia) / s) };
    }
}
unsafe fn binary_d(a: *const f64, ia: Stride, b: *const f64, ib: Stride, c: *mut f64, ic: Stride, n: Len, op: u8) {
    #[cfg(target_arch = "x86_64")]
    if ia == 1 && ib == 1 && ic == 1 && avx2() {
        unsafe {
            match op {
                k::ADD => k::bin_d::<{ k::ADD }>(a, b, c, n),
                k::SUB => k::bin_d::<{ k::SUB }>(a, b, c, n),
                k::MUL => k::bin_d::<{ k::MUL }>(a, b, c, n),
                _ => k::bin_d::<{ k::DIV }>(a, b, c, n),
            }
        }
        return;
    }
    for i in 0..n {
        unsafe {
            let (x, y) = (ld(a, i, ia), ld(b, i, ib));
            st(c, i, ic, match op { 0 => x + y, 1 => x - y, 2 => x * y, _ => x / y });
        }
    }
}
extern "C" fn vadd_d(a: *const f64, ia: Stride, b: *const f64, ib: Stride, c: *mut f64, ic: Stride, n: Len) {
    unsafe { binary_d(a, ia, b, ib, c, ic, n, 0) }
}
extern "C" fn vsub_d(b: *const f64, ib: Stride, a: *const f64, ia: Stride, c: *mut f64, ic: Stride, n: Len) {
    unsafe { binary_d(a, ia, b, ib, c, ic, n, 1) }
}
extern "C" fn vmul_d(a: *const f64, ia: Stride, b: *const f64, ib: Stride, c: *mut f64, ic: Stride, n: Len) {
    unsafe { binary_d(a, ia, b, ib, c, ic, n, 2) }
}
extern "C" fn vdiv_d(b: *const f64, ib: Stride, a: *const f64, ia: Stride, c: *mut f64, ic: Stride, n: Len) {
    unsafe { binary_d(a, ia, b, ib, c, ic, n, 3) }
}
extern "C" fn dotpr_d(a: *const f64, ia: Stride, b: *const f64, ib: Stride, r: *mut f64, n: Len) {
    #[cfg(target_arch = "x86_64")]
    if ia == 1 && ib == 1 && avx2() {
        return unsafe { *r = k::dot_d(a, b, n) };
    }
    let mut acc = 0.0f64;
    for i in 0..n {
        unsafe { acc += ld(a, i, ia) * ld(b, i, ib) };
    }
    unsafe { *r = acc };
}
extern "C" fn vabs(a: *const f32, ia: Stride, c: *mut f32, ic: Stride, n: Len) {
    for i in 0..n { unsafe { st(c, i, ic, ld(a, i, ia).abs()) }; }
}
extern "C" fn vneg(a: *const f32, ia: Stride, c: *mut f32, ic: Stride, n: Len) {
    for i in 0..n { unsafe { st(c, i, ic, -ld(a, i, ia)) }; }
}
extern "C" fn vfill(s: *const f32, c: *mut f32, ic: Stride, n: Len) {
    let v = unsafe { *s };
    for i in 0..n { unsafe { st(c, i, ic, v) }; }
}
extern "C" fn vramp(start: *const f32, step: *const f32, c: *mut f32, ic: Stride, n: Len) {
    let (a, b) = unsafe { (*start, *step) };
    for i in 0..n { unsafe { st(c, i, ic, a + (i as f32) * b) }; }
}
extern "C" fn maxv(a: *const f32, ia: Stride, r: *mut f32, n: Len) {
    let mut best = f32::NEG_INFINITY;
    for i in 0..n { best = best.max(unsafe { ld(a, i, ia) }); }
    unsafe { *r = if n == 0 { 0.0 } else { best } };
}
extern "C" fn minv(a: *const f32, ia: Stride, r: *mut f32, n: Len) {
    let mut best = f32::INFINITY;
    for i in 0..n { best = best.min(unsafe { ld(a, i, ia) }); }
    unsafe { *r = if n == 0 { 0.0 } else { best } };
}
extern "C" fn meanv(a: *const f32, ia: Stride, r: *mut f32, n: Len) {
    if n == 0 { unsafe { *r = 0.0 }; return; }
    let mut s = 0.0f32;
    sve(a, ia, &mut s, n);
    unsafe { *r = s / n as f32 };
}
extern "C" fn rmsqv(a: *const f32, ia: Stride, r: *mut f32, n: Len) {
    if n == 0 { unsafe { *r = 0.0 }; return; }
    let mut s = 0.0f32;
    svesq(a, ia, &mut s, n);
    unsafe { *r = (s / n as f32).sqrt() };
}
extern "C" fn hann_window(c: *mut f32, n: Len, flag: c_int) {
    if n == 0 { return; }
    // flag & 2 == vDSP_HALF_WINDOW; flag & 1 == vDSP_HANN_NORM (sqrt(8/3) normalized vs denorm 0.5*(1-cos))
    let len = if flag & 2 != 0 { (n + 1) / 2 } else { n };
    let scale = if flag & 1 != 0 { 0.81649658f32 } else { 0.5f32 };
    for i in 0..len {
        let w = scale * (1.0 - (2.0 * std::f64::consts::PI * i as f64 / n as f64).cos() as f32);
        unsafe { *c.add(i) = w };
    }
}
extern "C" fn vdbcon(a: *const f32, ia: Stride, zero_ref: *const f32, c: *mut f32, ic: Stride, n: Len, flag: u32) {
    let zr = unsafe { *zero_ref };
    let k = if flag == 1 { 20.0f32 } else { 10.0f32 }; // 1 = amplitude, 0 = power
    for i in 0..n {
        let v = unsafe { ld(a, i, ia) };
        unsafe { st(c, i, ic, k * (v / zr).log10()) };
    }
}
extern "C" fn mmul(a: *const f32, ia: Stride, b: *const f32, ib: Stride, c: *mut f32, ic: Stride, m: Len, n: Len, p: Len) {
    for i in 0..m {
        for j in 0..n {
            let mut acc = 0.0f32;
            for t in 0..p {
                unsafe { acc += ld(a, i * p + t, ia) * ld(b, t * n + j, ib) };
            }
            unsafe { st(c, i * n + j, ic, acc) };
        }
    }
}
extern "C" fn mtrans(a: *const f32, ia: Stride, c: *mut f32, ic: Stride, m: Len, n: Len) {
    // A has N rows, M columns; C has M rows, N columns.
    for r in 0..m {
        for col in 0..n {
            unsafe { st(c, r * n + col, ic, ld(a, col * m + r, ia)) };
        }
    }
}
/// D = A * s + C
extern "C" fn vsma(a: *const f32, ia: Stride, s: *const f32, c: *const f32, ic: Stride, d: *mut f32, id: Stride, n: Len) {
    let s = unsafe { *s };
    #[cfg(target_arch = "x86_64")]
    if ia == 1 && ic == 1 && id == 1 && avx2() {
        return unsafe { k::sma(a, s, c, d, n) };
    }
    for i in 0..n {
        unsafe { st(d, i, id, ld(a, i, ia) * s + ld(c, i, ic)) };
    }
}
/// E = A*s1 + C*s2
extern "C" fn vsmsma(a: *const f32, ia: Stride, s1: *const f32, c: *const f32, ic: Stride, s2: *const f32, e: *mut f32, ie: Stride, n: Len) {
    let (s1, s2) = unsafe { (*s1, *s2) };
    #[cfg(target_arch = "x86_64")]
    if ia == 1 && ic == 1 && ie == 1 && avx2() {
        return unsafe { k::smsma(a, s1, c, s2, e, n) };
    }
    for i in 0..n {
        unsafe { st(e, i, ie, ld(a, i, ia) * s1 + ld(c, i, ic) * s2) };
    }
}
/// D = clamp(A, low, high)
extern "C" fn vclip(a: *const f32, ia: Stride, low: *const f32, high: *const f32, c: *mut f32, ic: Stride, n: Len) {
    let (lo, hi) = unsafe { (*low, *high) };
    #[cfg(target_arch = "x86_64")]
    if ia == 1 && ic == 1 && avx2() {
        return unsafe { k::clip(a, lo, hi, c, n) };
    }
    for i in 0..n {
        let v = unsafe { ld(a, i, ia) };
        unsafe { st(c, i, ic, v.max(lo).min(hi)) };
    }
}
extern "C" fn vclr(c: *mut f32, ic: Stride, n: Len) {
    for i in 0..n {
        unsafe { st(c, i, ic, 0.0) };
    }
}
extern "C" fn vclr_d(c: *mut f64, ic: Stride, n: Len) {
    for i in 0..n {
        unsafe { st(c, i, ic, 0.0) };
    }
}
/// C = (double)A
extern "C" fn vspdp(a: *const f32, ia: Stride, c: *mut f64, ic: Stride, n: Len) {
    for i in 0..n {
        unsafe { st(c, i, ic, ld(a, i, ia) as f64) };
    }
}
/// E = sqrt((A-C)^2 + (B-D)^2)
extern "C" fn vpythg(a: *const f32, ia: Stride, b: *const f32, ib: Stride, c: *const f32, ic: Stride, d: *const f32, id: Stride, e: *mut f32, ie: Stride, n: Len) {
    for i in 0..n {
        unsafe {
            let (x, y) = (ld(a, i, ia) - ld(c, i, ic), ld(b, i, ib) - ld(d, i, id));
            st(e, i, ie, (x * x + y * y).sqrt());
        }
    }
}
/// O = I * ramp, ramp = start + step*n; *start is advanced past the block.
extern "C" fn vrampmul(i: *const f32, is: Stride, start: *mut f32, step: *const f32, o: *mut f32, os: Stride, n: Len) {
    let (mut r, s) = unsafe { (*start, *step) };
    for k in 0..n {
        unsafe { st(o, k, os, ld(i, k, is) * r) };
        r += s;
    }
    unsafe { *start = r };
}
/// Two channels with the same ramp.
extern "C" fn vrampmul2(i0: *const f32, i1: *const f32, is: Stride, start: *mut f32, step: *const f32, o0: *mut f32, o1: *mut f32, os: Stride, n: Len) {
    let (mut r, s) = unsafe { (*start, *step) };
    for k in 0..n {
        unsafe {
            st(o0, k, os, ld(i0, k, is) * r);
            st(o1, k, os, ld(i1, k, is) * r);
        }
        r += s;
    }
    unsafe { *start = r };
}

// ---------------------------------------------------------------- reductions

extern "C" fn dotpr(a: *const f32, ia: Stride, b: *const f32, ib: Stride, r: *mut f32, n: Len) {
    #[cfg(target_arch = "x86_64")]
    if ia == 1 && ib == 1 && avx2() {
        return unsafe { *r = k::dot(a, b, n) };
    }
    let mut acc = [0.0f32; 4];
    for i in 0..n {
        unsafe { acc[i & 3] += ld(a, i, ia) * ld(b, i, ib) };
    }
    unsafe { *r = (acc[0] + acc[1]) + (acc[2] + acc[3]) };
}
extern "C" fn sve(a: *const f32, ia: Stride, r: *mut f32, n: Len) {
    #[cfg(target_arch = "x86_64")]
    if ia == 1 && avx2() {
        return unsafe { *r = k::sum(a, n) };
    }
    let mut acc = [0.0f32; 4];
    for i in 0..n {
        unsafe { acc[i & 3] += ld(a, i, ia) };
    }
    unsafe { *r = (acc[0] + acc[1]) + (acc[2] + acc[3]) };
}
extern "C" fn svesq(a: *const f32, ia: Stride, r: *mut f32, n: Len) {
    #[cfg(target_arch = "x86_64")]
    if ia == 1 && avx2() {
        return unsafe { *r = k::sumsq(a, n) };
    }
    let mut acc = [0.0f32; 4];
    for i in 0..n {
        let v = unsafe { ld(a, i, ia) };
        acc[i & 3] += v * v;
    }
    unsafe { *r = (acc[0] + acc[1]) + (acc[2] + acc[3]) };
}
extern "C" fn maxmgv(a: *const f32, ia: Stride, r: *mut f32, n: Len) {
    #[cfg(target_arch = "x86_64")]
    if ia == 1 && avx2() {
        return unsafe { *r = k::maxmag(a, n) };
    }
    let mut best = 0.0f32;
    for i in 0..n {
        best = best.max(unsafe { ld(a, i, ia) }.abs());
    }
    unsafe { *r = best };
}

// ---------------------------------------------------------------- split complex ops

unsafe fn zmul_impl(a: *const SplitComplex, ia: Stride, b: *const SplitComplex, ib: Stride, c: *const SplitComplex, ic: Stride, d: *const SplitComplex, id: Stride, n: Len, conj: bool, acc: bool) {
    let (a, b, d) = unsafe { (*a, *b, *d) };
    let cc = if acc { unsafe { *c } } else { SplitComplex { realp: std::ptr::null_mut(), imagp: std::ptr::null_mut() } };
    #[cfg(target_arch = "x86_64")]
    if ia == 1 && ib == 1 && id == 1 && (!acc || ic == 1) && avx2() {
        unsafe {
            let (ar, ai, br, bi, cr, ci, dr, di) = (a.realp as *const f32, a.imagp as *const f32, b.realp as *const f32, b.imagp as *const f32, cc.realp as *const f32, cc.imagp as *const f32, d.realp, d.imagp);
            match (conj, acc) {
                (false, false) => k::zmul::<false, false>(ar, ai, br, bi, cr, ci, dr, di, n),
                (true, false) => k::zmul::<true, false>(ar, ai, br, bi, cr, ci, dr, di, n),
                (false, true) => k::zmul::<false, true>(ar, ai, br, bi, cr, ci, dr, di, n),
                (true, true) => k::zmul::<true, true>(ar, ai, br, bi, cr, ci, dr, di, n),
            }
        }
        return;
    }
    for i in 0..n {
        unsafe {
            let (xr, xi) = (ld(a.realp, i, ia), ld(a.imagp, i, ia));
            let (yr, yi) = (ld(b.realp, i, ib), ld(b.imagp, i, ib));
            let (mut re, mut im) = if conj { (xr * yr + xi * yi, xr * yi - xi * yr) } else { (xr * yr - xi * yi, xr * yi + xi * yr) };
            if acc {
                re += ld(cc.realp, i, ic);
                im += ld(cc.imagp, i, ic);
            }
            st(d.realp, i, id, re);
            st(d.imagp, i, id, im);
        }
    }
}
/// C = A * B on split-complex vectors. `flag` is +1 for a plain product and -1 to conjugate A first.
extern "C" fn zvmul(a: *const SplitComplex, ia: Stride, b: *const SplitComplex, ib: Stride, c: *const SplitComplex, ic: Stride, n: Len, flag: c_int) {
    unsafe { zmul_impl(a, ia, b, ib, std::ptr::null(), 0, c, ic, n, flag == -1, false) }
}
/// D = A * B + C
extern "C" fn zvma(a: *const SplitComplex, ia: Stride, b: *const SplitComplex, ib: Stride, c: *const SplitComplex, ic: Stride, d: *const SplitComplex, id: Stride, n: Len) {
    unsafe { zmul_impl(a, ia, b, ib, c, ic, d, id, n, false, true) }
}
/// C = re^2 + im^2
extern "C" fn zvmags(a: *const SplitComplex, ia: Stride, c: *mut f32, ic: Stride, n: Len) {
    let a = unsafe { *a };
    for i in 0..n {
        unsafe {
            let (r, m) = (ld(a.realp, i, ia), ld(a.imagp, i, ia));
            st(c, i, ic, r * r + m * m);
        }
    }
}
extern "C" fn zvmags_d(a: *const SplitComplexD, ia: Stride, c: *mut f64, ic: Stride, n: Len) {
    let a = unsafe { *a };
    for i in 0..n {
        unsafe {
            let (r, m) = (ld(a.realp, i, ia), ld(a.imagp, i, ia));
            st(c, i, ic, r * r + m * m);
        }
    }
}
/// Interleaved complex -> split. `ic` is in floats between complex numbers (2 = contiguous).
extern "C" fn ctoz(c: *const f32, ic: Stride, z: *const SplitComplex, iz: Stride, n: Len) {
    let z = unsafe { *z };
    for i in 0..n {
        unsafe {
            st(z.realp, i, iz, ld(c, i, ic));
            st(z.imagp, i, iz, *c.offset(i as isize * ic + 1));
        }
    }
}
extern "C" fn ctoz_d(c: *const f64, ic: Stride, z: *const SplitComplexD, iz: Stride, n: Len) {
    let z = unsafe { *z };
    for i in 0..n {
        unsafe {
            st(z.realp, i, iz, ld(c, i, ic));
            st(z.imagp, i, iz, *c.offset(i as isize * ic + 1));
        }
    }
}
extern "C" fn ztoc(z: *const SplitComplex, iz: Stride, c: *mut f32, ic: Stride, n: Len) {
    let z = unsafe { *z };
    for i in 0..n {
        unsafe {
            st(c, i, ic, ld(z.realp, i, iz));
            *c.offset(i as isize * ic + 1) = ld(z.imagp, i, iz);
        }
    }
}
extern "C" fn ztoc_d(z: *const SplitComplexD, iz: Stride, c: *mut f64, ic: Stride, n: Len) {
    let z = unsafe { *z };
    for i in 0..n {
        unsafe {
            st(c, i, ic, ld(z.realp, i, iz));
            *c.offset(i as isize * ic + 1) = ld(z.imagp, i, iz);
        }
    }
}

// ---------------------------------------------------------------- convolution and difference equation

/// vDSP_conv: C[n] = sum_p A[(n+p)*IA] * F[p*IF]. A negative IF with F at the filter's last
/// element gives a true convolution (vDSP.h); a positive IF is correlation.
extern "C" fn conv(a: *const f32, ia: Stride, f: *const f32, iflt: Stride, c: *mut f32, ic: Stride, n: Len, p: Len) {
    #[cfg(target_arch = "x86_64")]
    if ia == 1 && ic == 1 && (iflt == 1 || iflt == -1) && avx2() && p > 0 {
        unsafe {
            if iflt == 1 {
                k::conv(a, f, c, n, p);
            } else {
                // Walk the filter backwards: copy it into forward order once.
                let mut tmp: Vec<f32> = Vec::with_capacity(p);
                for t in 0..p {
                    tmp.push(*f.offset(-(t as isize)));
                }
                k::conv(a, tmp.as_ptr(), c, n, p);
            }
        }
        return;
    }
    for i in 0..n {
        let mut acc = 0.0f32;
        for t in 0..p {
            unsafe { acc += ld(a, i + t, ia) * ld(f, t, iflt) };
        }
        unsafe { st(c, i, ic, acc) };
    }
}

extern "C" fn deq22(a: *const f32, ia: Stride, b: *const f32, ib: Stride, c: *mut f32, ic: Stride, n: Len) {
    unsafe {
        let co = [ld(b, 0, ib), ld(b, 1, ib), ld(b, 2, ib), ld(b, 3, ib), ld(b, 4, ib)];
        for i in 0..n {
            let v = ld(a, i + 2, ia) * co[0] + ld(a, i + 1, ia) * co[1] + ld(a, i, ia) * co[2] - ld(c, i + 1, ic) * co[3] - ld(c, i, ic) * co[4];
            st(c, i + 2, ic, v);
        }
    }
}

extern "C" fn conv_d(a: *const f64, ia: Stride, f: *const f64, iflt: Stride, c: *mut f64, ic: Stride, n: Len, p: Len) {
    #[cfg(target_arch = "x86_64")]
    if ia == 1 && ic == 1 && (iflt == 1 || iflt == -1) && avx2() && p > 0 {
        unsafe {
            if iflt == 1 {
                k::conv_d(a, f, c, n, p);
            } else {
                let mut tmp: Vec<f64> = Vec::with_capacity(p);
                for t in 0..p {
                    tmp.push(*f.offset(-(t as isize)));
                }
                k::conv_d(a, tmp.as_ptr(), c, n, p);
            }
        }
        return;
    }
    for i in 0..n {
        let mut acc = 0.0f64;
        for t in 0..p {
            unsafe { acc += ld(a, i + t, ia) * ld(f, t, iflt) };
        }
        unsafe { st(c, i, ic, acc) };
    }
}

/// vDSP_deq22D: two-pole two-zero recursive filter on doubles. A and C each hold N+2 elements;
/// C[0], C[1] are the caller's initial output state and A[0], A[1] the previous inputs:
/// C[n+2] = A[n+2]*B0 + A[n+1]*B1 + A[n]*B2 - C[n+1]*B3 - C[n]*B4.
extern "C" fn deq22_d(a: *const f64, ia: Stride, b: *const f64, ib: Stride, c: *mut f64, ic: Stride, n: Len) {
    unsafe {
        let co = [ld(b, 0, ib), ld(b, 1, ib), ld(b, 2, ib), ld(b, 3, ib), ld(b, 4, ib)];
        for i in 0..n {
            let v = ld(a, i + 2, ia) * co[0] + ld(a, i + 1, ia) * co[1] + ld(a, i, ia) * co[2] - ld(c, i + 1, ic) * co[3] - ld(c, i, ic) * co[4];
            st(c, i + 2, ic, v);
        }
    }
}

// ---------------------------------------------------------------- biquads

struct Biquad {
    sections: usize,
    coef: Vec<[f64; 5]>,
}

extern "C" fn biquad_create(coeffs: *const f64, sections: Len) -> *mut Biquad {
    let mut coef = Vec::with_capacity(sections);
    for s in 0..sections {
        let mut c = [0.0; 5];
        for (j, v) in c.iter_mut().enumerate() {
            *v = unsafe { *coeffs.add(s * 5 + j) };
        }
        coef.push(c);
    }
    Box::into_raw(Box::new(Biquad { sections, coef }))
}
extern "C" fn biquad_destroy(p: *mut Biquad) {
    if !p.is_null() {
        drop(unsafe { Box::from_raw(p) });
    }
}
extern "C" fn biquad_set_coef_d(p: *mut Biquad, coeffs: *const f64, start: Len, count: Len) {
    let bq = unsafe { &mut *p };
    for s in 0..count {
        if start + s >= bq.sections {
            break;
        }
        for j in 0..5 {
            bq.coef[start + s][j] = unsafe { *coeffs.add(s * 5 + j) };
        }
    }
}
/// Cascaded direct-form-I sections sharing one delay line of 2*sections+2 floats:
/// pair 0 holds the last two inputs, pair s the last two outputs of section s.
extern "C" fn biquad(setup: *mut Biquad, delay: *mut f32, x: *const f32, ix: Stride, y: *mut f32, iy: Stride, n: Len) {
    let bq = unsafe { &*setup };
    let m = bq.sections;
    for i in 0..n {
        let mut v = unsafe { ld(x, i, ix) } as f64;
        let mut hist = [0.0f64; 2];
        let mut next = Vec::with_capacity(m + 1);
        next.push(v);
        unsafe {
            for s in 0..m {
                let [b0, b1, b2, a1, a2] = bq.coef[s];
                hist[0] = *delay.add(2 * s) as f64;
                hist[1] = *delay.add(2 * s + 1) as f64;
                let (o1, o2) = (*delay.add(2 * (s + 1)) as f64, *delay.add(2 * (s + 1) + 1) as f64);
                v = b0 * v + b1 * hist[0] + b2 * hist[1] - a1 * o1 - a2 * o2;
                next.push(v);
            }
            for (k, val) in next.iter().enumerate() {
                *delay.add(2 * k + 1) = *delay.add(2 * k);
                *delay.add(2 * k) = *val as f32;
            }
            st(y, i, iy, v as f32);
        }
    }
}

struct BiquadM {
    sections: usize,
    channels: usize,
    coef: Vec<[f64; 5]>,
    /// Direct form II transposed state, two per channel per section.
    state: Vec<[f64; 2]>,
}
extern "C" fn biquadm_create(coeffs: *const f64, sections: Len, channels: Len) -> *mut BiquadM {
    let mut coef = Vec::with_capacity(sections * channels);
    for i in 0..sections * channels {
        let mut c = [0.0; 5];
        for (j, v) in c.iter_mut().enumerate() {
            *v = unsafe { *coeffs.add(i * 5 + j) };
        }
        coef.push(c);
    }
    Box::into_raw(Box::new(BiquadM { sections, channels, coef, state: vec![[0.0; 2]; sections * channels] }))
}
extern "C" fn biquadm_destroy(p: *mut BiquadM) {
    if !p.is_null() {
        drop(unsafe { Box::from_raw(p) });
    }
}
extern "C" fn biquadm_reset(p: *mut BiquadM) {
    let b = unsafe { &mut *p };
    for s in b.state.iter_mut() {
        *s = [0.0; 2];
    }
}
extern "C" fn biquadm_set_coef_d(p: *mut BiquadM, coeffs: *const f64, start_section: Len, start_channel: Len, sections: Len, channels: Len) {
    let b = unsafe { &mut *p };
    for ch in 0..channels {
        for s in 0..sections {
            let (cs, ss) = (start_channel + ch, start_section + s);
            if cs >= b.channels || ss >= b.sections {
                continue;
            }
            for j in 0..5 {
                b.coef[cs * b.sections + ss][j] = unsafe { *coeffs.add((ch * sections + s) * 5 + j) };
            }
        }
    }
}
extern "C" fn biquadm(p: *mut BiquadM, x: *const *const f32, ix: Stride, y: *const *mut f32, iy: Stride, n: Len) {
    let b = unsafe { &mut *p };
    for ch in 0..b.channels {
        let (xp, yp) = unsafe { (*x.add(ch), *y.add(ch)) };
        for i in 0..n {
            let mut v = unsafe { ld(xp, i, ix) } as f64;
            for s in 0..b.sections {
                let [b0, b1, b2, a1, a2] = b.coef[ch * b.sections + s];
                let z = &mut b.state[ch * b.sections + s];
                let out = b0 * v + z[0];
                z[0] = b1 * v - a1 * out + z[1];
                z[1] = b2 * v - a2 * out;
                v = out;
            }
            unsafe { st(yp, i, iy, v as f32) };
        }
    }
}

// ---------------------------------------------------------------- FFT core

trait Fl: Copy + Add<Output = Self> + Sub<Output = Self> + Mul<Output = Self> + Neg<Output = Self> {
    const ZERO: Self;
    fn of(x: f64) -> Self;
}
impl Fl for f32 {
    const ZERO: f32 = 0.0;
    fn of(x: f64) -> f32 {
        x as f32
    }
}
impl Fl for f64 {
    const ZERO: f64 = 0.0;
    fn of(x: f64) -> f64 {
        x
    }
}

/// Twiddles for a power-of-two transform: for stage half-size h, entries [h, 2h) hold
/// e^{-i*pi*j/h}, j in 0..h (contiguous per stage so butterflies vectorise).
struct Twiddles<T> {
    n: usize,
    wr: Vec<T>,
    wi: Vec<T>,
    rev: Vec<u32>,
}

impl<T: Fl> Twiddles<T> {
    fn new(n: usize) -> Self {
        let mut wr = vec![T::ZERO; n.max(2)];
        let mut wi = vec![T::ZERO; n.max(2)];
        let mut h = 1;
        while h < n {
            for j in 0..h {
                let a = std::f64::consts::PI * j as f64 / h as f64;
                wr[h + j] = T::of(a.cos());
                wi[h + j] = T::of(-a.sin());
            }
            h *= 2;
        }
        let bits = n.trailing_zeros();
        let rev = (0..n as u32).map(|i| if bits == 0 { 0 } else { i.reverse_bits() >> (32 - bits) }).collect();
        Twiddles { n, wr, wi, rev }
    }
}

fn butterflies_generic<T: Fl>(re: &mut [T], im: &mut [T], tw: &Twiddles<T>, h: usize) {
    let n = tw.n;
    let mut base = 0;
    while base < n {
        for j in 0..h {
            let (cr, ci) = (tw.wr[h + j], tw.wi[h + j]);
            let (ar, ai) = (re[base + j], im[base + j]);
            let (br, bi) = (re[base + j + h], im[base + j + h]);
            let (tr, ti) = (br * cr - bi * ci, br * ci + bi * cr);
            re[base + j] = ar + tr;
            im[base + j] = ai + ti;
            re[base + j + h] = ar - tr;
            im[base + j + h] = ai - ti;
        }
        base += 2 * h;
    }
}

/// In-place forward complex FFT, n = tw.n (power of two), contiguous split data.
fn fft_pow2<T: Fl + 'static>(re: &mut [T], im: &mut [T], tw: &Twiddles<T>) {
    let n = tw.n;
    if n < 2 {
        return;
    }
    for i in 0..n {
        let j = tw.rev[i] as usize;
        if j > i {
            re.swap(i, j);
            im.swap(i, j);
        }
    }
    let mut h = 1;
    while h < n {
        #[cfg(target_arch = "x86_64")]
        if std::any::TypeId::of::<T>() == std::any::TypeId::of::<f32>() && h >= 8 && avx2() {
            unsafe {
                k::butterflies(re.as_mut_ptr() as *mut f32, im.as_mut_ptr() as *mut f32, tw.wr.as_ptr().add(h) as *const f32, tw.wi.as_ptr().add(h) as *const f32, n, h);
            }
            h *= 2;
            continue;
        }
        #[cfg(target_arch = "x86_64")]
        if std::any::TypeId::of::<T>() == std::any::TypeId::of::<f64>() && h >= 4 && avx2() {
            unsafe {
                k::butterflies_d(re.as_mut_ptr() as *mut f64, im.as_mut_ptr() as *mut f64, tw.wr.as_ptr().add(h) as *const f64, tw.wi.as_ptr().add(h) as *const f64, n, h);
            }
            h *= 2;
            continue;
        }
        butterflies_generic(re, im, tw, h);
        h *= 2;
    }
}

fn smallest_factor(n: usize) -> usize {
    if n % 2 == 0 {
        return 2;
    }
    let mut p = 3;
    while p * p <= n {
        if n % p == 0 {
            return p;
        }
        p += 2;
    }
    n
}

/// Forward DFT of any length (mixed radix; power-of-two lengths use the radix-2 kernel).
fn dft_any<T: Fl + 'static>(re: &mut [T], im: &mut [T]) {
    let n = re.len();
    if n <= 1 {
        return;
    }
    if n.is_power_of_two() {
        let tw = Twiddles::<T>::new(n);
        return fft_pow2(re, im, &tw);
    }
    let p = smallest_factor(n);
    let m = n / p;
    // Split into p interleaved sub-sequences and transform each.
    let mut sr: Vec<Vec<T>> = (0..p).map(|r| (0..m).map(|j| re[r + j * p]).collect()).collect();
    let mut si: Vec<Vec<T>> = (0..p).map(|r| (0..m).map(|j| im[r + j * p]).collect()).collect();
    for r in 0..p {
        dft_any(&mut sr[r], &mut si[r]);
    }
    // X[k + q*m] = sum_r W_n^{r(k+qm)} Y_r[k]
    let w: Vec<(f64, f64)> = (0..n)
        .map(|t| {
            let a = -2.0 * std::f64::consts::PI * t as f64 / n as f64;
            (a.cos(), a.sin())
        })
        .collect();
    for k in 0..m {
        for q in 0..p {
            let kk = k + q * m;
            let (mut accr, mut acci) = (T::ZERO, T::ZERO);
            for r in 0..p {
                let (c, s) = w[(r * kk) % n];
                let (c, s) = (T::of(c), T::of(s));
                let (yr, yi) = (sr[r][k], si[r][k]);
                accr = accr + (yr * c - yi * s);
                acci = acci + (yr * s + yi * c);
            }
            re[kk] = accr;
            im[kk] = acci;
        }
    }
}

/// Inverse (unscaled) through the forward transform: IFFT(x) = swap(FFT(swap(x))).
fn idft_any<T: Fl + 'static>(re: &mut [T], im: &mut [T]) {
    dft_any(im, re);
}

/// Real forward transform of `n` points given as `n/2` split pairs. Output packed, scaled by 2.
fn real_forward<T: Fl + 'static>(re: &mut [T], im: &mut [T]) {
    let h = re.len(); // n/2 complex points
    if h == 0 {
        return;
    }
    let n = 2 * h;
    dft_any(re, im);
    let (z0r, z0i) = (re[0], im[0]);
    let two = T::of(2.0);
    // DC and Nyquist (x2 scaling: (a+b), (a-b) of Z[0]).
    let mut out_r = vec![T::ZERO; h];
    let mut out_i = vec![T::ZERO; h];
    out_r[0] = (z0r + z0i) * two;
    out_i[0] = (z0r - z0i) * two;
    for k in 1..h {
        let (ar, ai) = (re[k], im[k]);
        let (br, bi) = (re[h - k], -im[h - k]); // conj(Z[h-k])
        let (sr, si) = (ar + br, ai + bi); // Z[k] + conj(Z[h-k])
        let (dr, di) = (ar - br, ai - bi); // Z[k] - conj(Z[h-k])
        // e^{-2 pi i k/n}
        let a = -2.0 * std::f64::consts::PI * k as f64 / n as f64;
        let (c, s) = (T::of(a.cos()), T::of(a.sin()));
        // (D / i) * W = (di - i*dr) * (c + i s) -> real: di*c + dr*s ; imag: di*s - dr*c
        let (tr, ti) = (di * c + dr * s, di * s - dr * c);
        // X[k] = (S + W*D/i)/2 ; times the vDSP scale 2 -> S + W*D/i
        out_r[k] = sr + tr;
        out_i[k] = si + ti;
    }
    re.copy_from_slice(&out_r);
    im.copy_from_slice(&out_i);
}

/// Real inverse (packed spectrum -> packed signal), unnormalised: forward then inverse = 2n.
fn real_inverse<T: Fl + 'static>(re: &mut [T], im: &mut [T]) {
    let h = re.len();
    if h == 0 {
        return;
    }
    let n = 2 * h;
    let (dc, nyq) = (re[0], im[0]);
    let mut zr = vec![T::ZERO; h];
    let mut zi = vec![T::ZERO; h];
    // k = 0: E = S0 + S_{n/2}, O = S0 - S_{n/2}, Z = E + iO
    zr[0] = dc + nyq;
    zi[0] = dc - nyq;
    for k in 1..h {
        let (ar, ai) = (re[k], im[k]);
        let (br, bi) = (re[h - k], -im[h - k]);
        let (er, ei) = (ar + br, ai + bi);
        let (dr, di) = (ar - br, ai - bi);
        // O = D * e^{+2 pi i k/n}
        let a = 2.0 * std::f64::consts::PI * k as f64 / n as f64;
        let (c, s) = (T::of(a.cos()), T::of(a.sin()));
        let (or_, oi) = (dr * c - di * s, dr * s + di * c);
        // Z = E + i*O
        zr[k] = er - oi;
        zi[k] = ei + or_;
    }
    idft_any(&mut zr, &mut zi);
    re.copy_from_slice(&zr);
    im.copy_from_slice(&zi);
}

// ---------------------------------------------------------------- FFT entry points

struct FftSetup {
    log2n: usize,
}
extern "C" fn create_fftsetup(log2n: Len, _radix: c_int) -> *mut FftSetup {
    if log2n > 30 {
        return std::ptr::null_mut();
    }
    Box::into_raw(Box::new(FftSetup { log2n }))
}
extern "C" fn destroy_fftsetup(p: *mut FftSetup) {
    if !p.is_null() {
        drop(unsafe { Box::from_raw(p) });
    }
}

unsafe fn gather<T: Fl>(p: *const T, stride: Stride, n: usize) -> Vec<T> {
    (0..n).map(|i| unsafe { ld(p, i, stride) }).collect()
}
unsafe fn scatter<T: Fl>(p: *mut T, stride: Stride, v: &[T]) {
    for (i, x) in v.iter().enumerate() {
        unsafe { st(p, i, stride, *x) };
    }
}

fn setup_ok(setup: *const FftSetup, log2n: usize) -> bool {
    !setup.is_null() && unsafe { (*setup).log2n } >= log2n
}

unsafe fn zrip_impl<T: Fl + 'static>(setup: *const FftSetup, inr: *mut T, ini: *mut T, in_stride: Stride, outr: *mut T, outi: *mut T, out_stride: Stride, log2n: usize, dir: c_int) {
    if !setup_ok(setup, log2n) || log2n == 0 || log2n > 30 {
        return;
    }
    let h = (1usize << log2n) / 2;
    let mut re = unsafe { gather(inr as *const T, in_stride, h) };
    let mut im = unsafe { gather(ini as *const T, in_stride, h) };
    if dir >= 0 {
        real_forward(&mut re, &mut im);
    } else {
        real_inverse(&mut re, &mut im);
    }
    unsafe {
        scatter(outr, out_stride, &re);
        scatter(outi, out_stride, &im);
    }
}

extern "C" fn fft_zrip(setup: *const FftSetup, c: *const SplitComplex, stride: Stride, log2n: Len, dir: c_int) {
    let c = unsafe { *c };
    unsafe { zrip_impl::<f32>(setup, c.realp, c.imagp, stride, c.realp, c.imagp, stride, log2n, dir) }
}
extern "C" fn fft_zript(setup: *const FftSetup, c: *const SplitComplex, stride: Stride, _tmp: *const SplitComplex, log2n: Len, dir: c_int) {
    fft_zrip(setup, c, stride, log2n, dir)
}
extern "C" fn fft_zript_d(setup: *const FftSetup, c: *const SplitComplexD, stride: Stride, _tmp: *const SplitComplexD, log2n: Len, dir: c_int) {
    let c = unsafe { *c };
    unsafe { zrip_impl::<f64>(setup, c.realp, c.imagp, stride, c.realp, c.imagp, stride, log2n, dir) }
}
extern "C" fn fft_zrip_d(setup: *const FftSetup, c: *const SplitComplexD, stride: Stride, log2n: Len, dir: c_int) {
    fft_zript_d(setup, c, stride, std::ptr::null(), log2n, dir)
}
extern "C" fn fft_zrop(setup: *const FftSetup, a: *const SplitComplex, ia: Stride, c: *const SplitComplex, ic: Stride, log2n: Len, dir: c_int) {
    let (a, c) = unsafe { (*a, *c) };
    unsafe { zrip_impl::<f32>(setup, a.realp, a.imagp, ia, c.realp, c.imagp, ic, log2n, dir) }
}
extern "C" fn fft_zrop_d(setup: *const FftSetup, a: *const SplitComplexD, ia: Stride, c: *const SplitComplexD, ic: Stride, log2n: Len, dir: c_int) {
    let (a, c) = unsafe { (*a, *c) };
    unsafe { zrip_impl::<f64>(setup, a.realp, a.imagp, ia, c.realp, c.imagp, ic, log2n, dir) }
}

unsafe fn zip_impl<T: Fl + 'static>(setup: *const FftSetup, inr: *mut T, ini: *mut T, in_stride: Stride, outr: *mut T, outi: *mut T, out_stride: Stride, log2n: usize, dir: c_int) {
    if !setup_ok(setup, log2n) || log2n > 30 {
        return;
    }
    let n = 1usize << log2n;
    let mut re = unsafe { gather(inr as *const T, in_stride, n) };
    let mut im = unsafe { gather(ini as *const T, in_stride, n) };
    if dir >= 0 {
        dft_any(&mut re, &mut im);
    } else {
        idft_any(&mut re, &mut im);
    }
    unsafe {
        scatter(outr, out_stride, &re);
        scatter(outi, out_stride, &im);
    }
}
extern "C" fn fft_zip(setup: *const FftSetup, c: *const SplitComplex, stride: Stride, log2n: Len, dir: c_int) {
    let c = unsafe { *c };
    unsafe { zip_impl::<f32>(setup, c.realp, c.imagp, stride, c.realp, c.imagp, stride, log2n, dir) }
}
extern "C" fn fft_zip_d(setup: *const FftSetup, c: *const SplitComplexD, stride: Stride, log2n: Len, dir: c_int) {
    let c = unsafe { *c };
    unsafe { zip_impl::<f64>(setup, c.realp, c.imagp, stride, c.realp, c.imagp, stride, log2n, dir) }
}
extern "C" fn fft_zop(setup: *const FftSetup, a: *const SplitComplex, ia: Stride, c: *const SplitComplex, ic: Stride, log2n: Len, dir: c_int) {
    let (a, c) = unsafe { (*a, *c) };
    unsafe { zip_impl::<f32>(setup, a.realp, a.imagp, ia, c.realp, c.imagp, ic, log2n, dir) }
}
extern "C" fn fft_zop_d(setup: *const FftSetup, a: *const SplitComplexD, ia: Stride, c: *const SplitComplexD, ic: Stride, log2n: Len, dir: c_int) {
    let (a, c) = unsafe { (*a, *c) };
    unsafe { zip_impl::<f64>(setup, a.realp, a.imagp, ia, c.realp, c.imagp, ic, log2n, dir) }
}

// ---------------------------------------------------------------- DFT setups (any length)

struct DftSetup {
    length: usize,
    forward: bool,
    real: bool,
}
/// vDSP_DFT_zrop_CreateSetup(previous, length, direction): real DFT of `length` points (even).
extern "C" fn dft_zrop_create(prev: *mut DftSetup, length: Len, dir: c_int) -> *mut DftSetup {
    if length < 2 || length % 2 != 0 {
        return std::ptr::null_mut();
    }
    let _ = prev;
    Box::into_raw(Box::new(DftSetup { length, forward: dir >= 0, real: true }))
}
extern "C" fn dft_zop_create(prev: *mut DftSetup, length: Len, dir: c_int) -> *mut DftSetup {
    if length < 1 {
        return std::ptr::null_mut();
    }
    let _ = prev;
    Box::into_raw(Box::new(DftSetup { length, forward: dir >= 0, real: false }))
}
extern "C" fn dft_destroy(p: *mut DftSetup) {
    if !p.is_null() {
        drop(unsafe { Box::from_raw(p) });
    }
}
/// vDSP_DFT_Execute(setup, Ir, Ii, Or, Oi), contiguous arrays.
extern "C" fn dft_execute(p: *const DftSetup, ir: *const f32, ii: *const f32, or_: *mut f32, oi: *mut f32) {
    if p.is_null() {
        return;
    }
    let s = unsafe { &*p };
    let count = if s.real { s.length / 2 } else { s.length };
    let mut re: Vec<f32> = (0..count).map(|i| unsafe { *ir.add(i) }).collect();
    let mut im: Vec<f32> = (0..count).map(|i| unsafe { *ii.add(i) }).collect();
    match (s.real, s.forward) {
        (true, true) => real_forward(&mut re, &mut im),
        (true, false) => real_inverse(&mut re, &mut im),
        (false, true) => dft_any(&mut re, &mut im),
        (false, false) => idft_any(&mut re, &mut im),
    }
    for i in 0..count {
        unsafe {
            *or_.add(i) = re[i];
            *oi.add(i) = im[i];
        }
    }
}

// ---------------------------------------------------------------- vForce

macro_rules! vv1 {
    ($name:ident, $t:ty, $f:expr) => {
        extern "C" fn $name(y: *mut $t, x: *const $t, n: *const c_int) {
            let n = unsafe { *n }.max(0) as usize;
            for i in 0..n {
                unsafe { *y.add(i) = ($f)(*x.add(i)) };
            }
        }
    };
}
vv1!(vvsqrtf, f32, |v: f32| v.sqrt());
vv1!(vvsqrt, f64, |v: f64| v.sqrt());
vv1!(vvexpf, f32, |v: f32| v.exp());
vv1!(vvexp, f64, |v: f64| v.exp());
vv1!(vvlogf, f32, |v: f32| v.ln());
vv1!(vvlog, f64, |v: f64| v.ln());
vv1!(vvlog10f, f32, |v: f32| v.log10());
vv1!(vvlog10, f64, |v: f64| v.log10());
vv1!(vvsinf, f32, |v: f32| v.sin());
vv1!(vvsin, f64, |v: f64| v.sin());
vv1!(vvcosf, f32, |v: f32| v.cos());
vv1!(vvcos, f64, |v: f64| v.cos());
vv1!(vvfabsf, f32, |v: f32| v.abs());
vv1!(vvcbrt, f64, |v: f64| v.cbrt());

extern "C" fn vvatan2f(z: *mut f32, y: *const f32, x: *const f32, n: *const c_int) {
    let n = unsafe { *n }.max(0) as usize;
    for i in 0..n {
        unsafe { *z.add(i) = (*y.add(i)).atan2(*x.add(i)) };
    }
}
extern "C" fn vvatan2(z: *mut f64, y: *const f64, x: *const f64, n: *const c_int) {
    let n = unsafe { *n }.max(0) as usize;
    for i in 0..n {
        unsafe { *z.add(i) = (*y.add(i)).atan2(*x.add(i)) };
    }
}
extern "C" fn vvsincosf(s: *mut f32, c: *mut f32, x: *const f32, n: *const c_int) {
    let n = unsafe { *n }.max(0) as usize;
    for i in 0..n {
        let (a, b) = unsafe { *x.add(i) }.sin_cos();
        unsafe {
            *s.add(i) = a;
            *c.add(i) = b;
        }
    }
}
extern "C" fn vvsincos(s: *mut f64, c: *mut f64, x: *const f64, n: *const c_int) {
    let n = unsafe { *n }.max(0) as usize;
    for i in 0..n {
        let (a, b) = unsafe { *x.add(i) }.sin_cos();
        unsafe {
            *s.add(i) = a;
            *c.add(i) = b;
        }
    }
}

pub fn resolve(name: &str) -> Option<u64> {
    let n = name.strip_prefix('_').unwrap_or(name);
    let p: *const () = match n {
        "vDSP_vadd" => vadd as *const (),
        "vDSP_vaddD" => vadd_d as *const (),
        "vDSP_vsub" => vsub as *const (),
        "vDSP_vsubD" => vsub_d as *const (),
        "vDSP_vmul" => vmul as *const (),
        "vDSP_vmulD" => vmul_d as *const (),
        "vDSP_vdiv" => vdiv as *const (),
        "vDSP_vdivD" => vdiv_d as *const (),
        "vDSP_vsmul" => vsmul as *const (),
        "vDSP_vsmulD" => vsmul_d as *const (),
        "vDSP_vsadd" => vsadd as *const (),
        "vDSP_vsaddD" => vsadd_d as *const (),
        "vDSP_vsdiv" => vsdiv as *const (),
        "vDSP_vsdivD" => vsdiv_d as *const (),
        "vDSP_vabs" => vabs as *const (),
        "vDSP_vneg" => vneg as *const (),
        "vDSP_vfill" => vfill as *const (),
        "vDSP_vramp" => vramp as *const (),
        "vDSP_maxv" => maxv as *const (),
        "vDSP_minv" => minv as *const (),
        "vDSP_meanv" => meanv as *const (),
        "vDSP_rmsqv" => rmsqv as *const (),
        "vDSP_hann_window" => hann_window as *const (),
        "vDSP_vdbcon" => vdbcon as *const (),
        "vDSP_mmul" => mmul as *const (),
        "vDSP_mtrans" => mtrans as *const (),
        "vDSP_dotprD" => dotpr_d as *const (),
        "vDSP_vsma" => vsma as *const (),
        "vDSP_vsmsma" => vsmsma as *const (),
        "vDSP_vclip" => vclip as *const (),
        "vDSP_vclr" => vclr as *const (),
        "vDSP_vclrD" => vclr_d as *const (),
        "vDSP_vspdp" => vspdp as *const (),
        "vDSP_vpythg" => vpythg as *const (),
        "vDSP_vrampmul" => vrampmul as *const (),
        "vDSP_vrampmul2" => vrampmul2 as *const (),
        "vDSP_dotpr" => dotpr as *const (),
        "vDSP_sve" => sve as *const (),
        "vDSP_svesq" => svesq as *const (),
        "vDSP_maxmgv" => maxmgv as *const (),
        "vDSP_zvmul" => zvmul as *const (),
        "vDSP_zvma" => zvma as *const (),
        "vDSP_zvmags" => zvmags as *const (),
        "vDSP_zvmagsD" => zvmags_d as *const (),
        "vDSP_ctoz" => ctoz as *const (),
        "vDSP_ctozD" => ctoz_d as *const (),
        "vDSP_ztoc" => ztoc as *const (),
        "vDSP_ztocD" => ztoc_d as *const (),
        "vDSP_conv" => conv as *const (),
        "vDSP_convD" => conv_d as *const (),
        "vDSP_deq22" => deq22 as *const (),
        "vDSP_deq22D" => deq22_d as *const (),
        "vDSP_biquad_CreateSetup" => biquad_create as *const (),
        "vDSP_biquad_DestroySetup" => biquad_destroy as *const (),
        "vDSP_biquad_SetCoefficientsDouble" => biquad_set_coef_d as *const (),
        "vDSP_biquad" => biquad as *const (),
        "vDSP_biquadm_CreateSetup" => biquadm_create as *const (),
        "vDSP_biquadm_DestroySetup" => biquadm_destroy as *const (),
        "vDSP_biquadm_ResetState" => biquadm_reset as *const (),
        "vDSP_biquadm_SetCoefficientsDouble" => biquadm_set_coef_d as *const (),
        "vDSP_biquadm" => biquadm as *const (),
        "vDSP_create_fftsetup" | "vDSP_create_fftsetupD" => create_fftsetup as *const (),
        "vDSP_destroy_fftsetup" | "vDSP_destroy_fftsetupD" => destroy_fftsetup as *const (),
        "vDSP_fft_zrip" => fft_zrip as *const (),
        "vDSP_fft_zript" => fft_zript as *const (),
        "vDSP_fft_zripD" => fft_zrip_d as *const (),
        "vDSP_fft_zriptD" => fft_zript_d as *const (),
        "vDSP_fft_zrop" => fft_zrop as *const (),
        "vDSP_fft_zropD" => fft_zrop_d as *const (),
        "vDSP_fft_zip" => fft_zip as *const (),
        "vDSP_fft_zipD" => fft_zip_d as *const (),
        "vDSP_fft_zop" => fft_zop as *const (),
        "vDSP_fft_zopD" => fft_zop_d as *const (),
        "vDSP_DFT_zrop_CreateSetup" => dft_zrop_create as *const (),
        "vDSP_DFT_zop_CreateSetup" => dft_zop_create as *const (),
        "vDSP_DFT_DestroySetup" => dft_destroy as *const (),
        "vDSP_DFT_Execute" => dft_execute as *const (),
        "vvsqrtf" => vvsqrtf as *const (),
        "vvsqrt" => vvsqrt as *const (),
        "vvexpf" => vvexpf as *const (),
        "vvexp" => vvexp as *const (),
        "vvlogf" => vvlogf as *const (),
        "vvlog" => vvlog as *const (),
        "vvlog10f" => vvlog10f as *const (),
        "vvlog10" => vvlog10 as *const (),
        "vvsinf" => vvsinf as *const (),
        "vvsin" => vvsin as *const (),
        "vvcosf" => vvcosf as *const (),
        "vvcos" => vvcos as *const (),
        "vvfabsf" => vvfabsf as *const (),
        "vvcbrt" => vvcbrt as *const (),
        "vvatan2f" => vvatan2f as *const (),
        "vvatan2" => vvatan2 as *const (),
        "vvsincosf" => vvsincosf as *const (),
        "vvsincos" => vvsincos as *const (),
        "vDSP_vflt16" => vdsp_vflt16 as *const (),
        "_simd_sin_f4" => simd_sin_f4 as *const (),
        "_simd_orient_pd2" => simd_orient_pd2 as *const (),
        "matrix_identity_float4x4" => return Some(&raw const MATRIX_IDENTITY_F4X4 as u64),
        "vImageBuffer_Init" => vimage_buffer_init as *const (),
        "vImageBuffer_InitWithCGImage" => vimage_buffer_init_with_cgimage as *const (),
        "vImageCreateCGImageFromBuffer" => vimage_create_cgimage_from_buffer as *const (),
        "vImageBufferFill_ARGB8888" => vimage_buffer_fill_argb8888 as *const (),
        "vImageBoxConvolve_ARGB8888" => vimage_box_convolve_argb8888 as *const (),
        "vImageHistogramCalculation_ARGB8888" => vimage_histogram_argb8888 as *const (),
        _ => return None,
    };
    Some(p as u64)
}

static MATRIX_IDENTITY_F4X4: [f32; 16] = [
    1.0, 0.0, 0.0, 0.0,
    0.0, 1.0, 0.0, 0.0,
    0.0, 0.0, 1.0, 0.0,
    0.0, 0.0, 0.0, 1.0,
];

unsafe extern "C" fn vdsp_vflt16(a: *const i16, ia: isize, c: *mut f32, ic: isize, n: usize) {
    if a.is_null() || c.is_null() { return; }
    for i in 0..n as isize {
        *c.offset(i * ic) = *a.offset(i * ia) as f32;
    }
}

#[repr(C, align(16))]
struct SimdF4([f32; 4]);
#[repr(C, align(16))]
struct SimdD2([f64; 2]);

extern "C" fn simd_sin_f4(v: SimdF4) -> SimdF4 {
    SimdF4([v.0[0].sin(), v.0[1].sin(), v.0[2].sin(), v.0[3].sin()])
}
extern "C" fn simd_orient_pd2(a: SimdD2, b: SimdD2, c: SimdD2) -> f64 {
    (a.0[0] - c.0[0]) * (b.0[1] - c.0[1]) - (a.0[1] - c.0[1]) * (b.0[0] - c.0[0])
}

#[repr(C)]
struct VImageBuffer {
    data: *mut u8,
    height: usize,
    width: usize,
    row_bytes: usize,
}

unsafe extern "C" fn vimage_buffer_init(buf: *mut VImageBuffer, height: usize, width: usize, pixel_bits: u32, flags: u32) -> isize {
    if buf.is_null() { return -21776; }
    let bpp = ((pixel_bits as usize).max(8) + 7) / 8;
    let row_bytes = (width.saturating_mul(bpp).saturating_add(15)) & !15;
    let total = row_bytes.saturating_mul(height).max(16);
    if (flags & 0x200) != 0 {
        // kvImageNoAllocate: return required alignment/size info only
        (*buf).width = width;
        (*buf).height = height;
        (*buf).row_bytes = row_bytes;
        return 16;
    }
    extern "C" { fn calloc(n: usize, s: usize) -> *mut u8; }
    let ptr = calloc(1, total);
    if ptr.is_null() { return -21777; }
    (*buf).data = ptr;
    (*buf).height = height;
    (*buf).width = width;
    (*buf).row_bytes = row_bytes;
    0
}

unsafe extern "C" fn vimage_buffer_init_with_cgimage(buf: *mut VImageBuffer, _fmt: *const c_void, _bg: *const f32, img: crate::frameworks::corefoundation::cf::CFTypeRef, flags: u32) -> isize {
    if buf.is_null() { return -21776; }
    let Some(body) = crate::frameworks::coregraphics::cg::image::image_body(img) else { return -21776 };
    let r = vimage_buffer_init(buf, body.h as usize, body.w as usize, 32, flags);
    if r != 0 { return r; }
    let w = body.w as usize;
    let h = body.h as usize;
    if !(*buf).data.is_null() {
        for y in 0..h {
            let src_row = &body.rgba[y * w * 4..(y + 1) * w * 4];
            let dst_row = std::slice::from_raw_parts_mut((*buf).data.add(y * (*buf).row_bytes), w * 4);
            dst_row.copy_from_slice(src_row);
        }
    }
    0
}

unsafe extern "C" fn vimage_create_cgimage_from_buffer(buf: *const VImageBuffer, _fmt: *const c_void, _cb: *const c_void, _user: *mut c_void, _flags: u32, err: *mut isize) -> crate::frameworks::corefoundation::cf::CFTypeRef {
    if buf.is_null() || (*buf).data.is_null() || (*buf).width == 0 || (*buf).height == 0 {
        if !err.is_null() { *err = -21776; }
        return std::ptr::null();
    }
    let w = (*buf).width;
    let h = (*buf).height;
    let mut rgba = vec![0u8; w * h * 4];
    for y in 0..h {
        let src_row = std::slice::from_raw_parts((*buf).data.add(y * (*buf).row_bytes), (w * 4).min((*buf).row_bytes));
        rgba[y * w * 4..y * w * 4 + src_row.len()].copy_from_slice(src_row);
    }
    if !err.is_null() { *err = 0; }
    crate::frameworks::coregraphics::cg::image::make_rgba_image(w as u32, h as u32, rgba)
}

unsafe extern "C" fn vimage_buffer_fill_argb8888(dest: *const VImageBuffer, color: *const u8, _flags: u32) -> isize {
    if dest.is_null() || (*dest).data.is_null() || color.is_null() { return -21776; }
    let px = [*color, *color.add(1), *color.add(2), *color.add(3)];
    let w = (*dest).width;
    let h = (*dest).height;
    for y in 0..h {
        let row = std::slice::from_raw_parts_mut((*dest).data.add(y * (*dest).row_bytes), w * 4);
        for chunk in row.chunks_exact_mut(4) {
            chunk.copy_from_slice(&px);
        }
    }
    0
}

unsafe extern "C" fn vimage_box_convolve_argb8888(
    src: *const VImageBuffer,
    dest: *const VImageBuffer,
    _temp: *mut c_void,
    src_off_x: usize,
    src_off_y: usize,
    kh: u32,
    kw: u32,
    _bg: *const u8,
    flags: u32,
) -> isize {
    if (flags & 0x200) != 0 { return 0; } // kvImageGetTempBufferSize
    if src.is_null() || dest.is_null() || (*src).data.is_null() || (*dest).data.is_null() { return -21776; }
    let sw = (*src).width;
    let sh = (*src).height;
    let dw = (*dest).width;
    let dh = (*dest).height;
    let rx = (kw as isize / 2).max(0);
    let ry = (kh as isize / 2).max(0);
    // Copy source snapshot so in-place convolve works safely.
    let mut tmp = vec![0u8; sw * sh * 4];
    for y in 0..sh {
        let row = std::slice::from_raw_parts((*src).data.add(y * (*src).row_bytes), sw * 4);
        tmp[y * sw * 4..(y + 1) * sw * 4].copy_from_slice(row);
    }
    let area = ((2 * rx + 1) * (2 * ry + 1)).max(1) as u32;
    for y in 0..dh {
        let sy_c = (y + src_off_y) as isize;
        let drow = std::slice::from_raw_parts_mut((*dest).data.add(y * (*dest).row_bytes), dw * 4);
        for x in 0..dw {
            let sx_c = (x + src_off_x) as isize;
            let mut acc = [0u32; 4];
            for ky in -ry..=ry {
                let sy = (sy_c + ky).clamp(0, sh as isize - 1) as usize;
                for kx in -rx..=rx {
                    let sx = (sx_c + kx).clamp(0, sw as isize - 1) as usize;
                    let o = (sy * sw + sx) * 4;
                    acc[0] += tmp[o] as u32;
                    acc[1] += tmp[o + 1] as u32;
                    acc[2] += tmp[o + 2] as u32;
                    acc[3] += tmp[o + 3] as u32;
                }
            }
            drow[x * 4] = (acc[0] / area) as u8;
            drow[x * 4 + 1] = (acc[1] / area) as u8;
            drow[x * 4 + 2] = (acc[2] / area) as u8;
            drow[x * 4 + 3] = (acc[3] / area) as u8;
        }
    }
    0
}

unsafe extern "C" fn vimage_histogram_argb8888(src: *const VImageBuffer, hist: *const *mut u64, _flags: u32) -> isize {
    if src.is_null() || (*src).data.is_null() || hist.is_null() { return -21776; }
    let h0 = *hist;
    let h1 = *hist.add(1);
    let h2 = *hist.add(2);
    let h3 = *hist.add(3);
    for hp in [h0, h1, h2, h3] {
        if !hp.is_null() {
            std::ptr::write_bytes(hp, 0, 256);
        }
    }
    let w = (*src).width;
    let h = (*src).height;
    for y in 0..h {
        let row = std::slice::from_raw_parts((*src).data.add(y * (*src).row_bytes), w * 4);
        for px in row.chunks_exact(4) {
            if !h0.is_null() { *h0.add(px[0] as usize) += 1; }
            if !h1.is_null() { *h1.add(px[1] as usize) += 1; }
            if !h2.is_null() { *h2.add(px[2] as usize) += 1; }
            if !h3.is_null() { *h3.add(px[3] as usize) += 1; }
        }
    }
    0
}

#[allow(dead_code)]
fn _keep(_: *const c_void) {}

#[cfg(test)]
mod tests {
    use super::*;

    /// Deterministic pseudo-random data in [-1, 1).
    fn data(n: usize, seed: u32) -> Vec<f32> {
        let mut s = seed.wrapping_mul(2654435761).wrapping_add(12345);
        (0..n)
            .map(|_| {
                s ^= s << 13;
                s ^= s >> 17;
                s ^= s << 5;
                (s as f32 / u32::MAX as f32) * 2.0 - 1.0
            })
            .collect()
    }

    fn close(a: f32, b: f32, tol: f32) -> bool {
        (a - b).abs() <= tol * (1.0 + b.abs())
    }

    #[test]
    fn elementwise_ops_match_scalar_reference_with_and_without_unit_stride() {
        for n in [0usize, 1, 7, 8, 9, 31, 64, 101] {
            let a = data(n.max(1), 1);
            let b = data(n.max(1), 2);
            let mut c = vec![0.0f32; n.max(1)];
            vadd(a.as_ptr(), 1, b.as_ptr(), 1, c.as_mut_ptr(), 1, n);
            for i in 0..n {
                assert_eq!(c[i], a[i] + b[i]);
            }
            vmul(a.as_ptr(), 1, b.as_ptr(), 1, c.as_mut_ptr(), 1, n);
            for i in 0..n {
                assert_eq!(c[i], a[i] * b[i]);
            }
            vdiv(b.as_ptr(), 1, a.as_ptr(), 1, c.as_mut_ptr(), 1, n);
            for i in 0..n {
                assert_eq!(c[i], a[i] / b[i]);
            }
            vsub(b.as_ptr(), 1, a.as_ptr(), 1, c.as_mut_ptr(), 1, n);
            for i in 0..n {
                assert_eq!(c[i], a[i] - b[i]);
            }
            let s = 0.75f32;
            let mut d = vec![0.0f32; n.max(1)];
            vsma(a.as_ptr(), 1, &s, b.as_ptr(), 1, d.as_mut_ptr(), 1, n);
            for i in 0..n {
                assert!(close(d[i], a[i] * s + b[i], 1e-6));
            }
        }
        // Strided: every second element.
        let a = [1.0f32, 9.0, 2.0, 9.0, 3.0];
        let b = [10.0f32, 20.0, 30.0];
        let mut c = [0.0f32; 3];
        vadd(a.as_ptr(), 2, b.as_ptr(), 1, c.as_mut_ptr(), 1, 3);
        assert_eq!(c, [11.0, 22.0, 33.0]);
    }

    #[test]
    fn division_and_subtraction_take_their_operands_in_header_order() {
        let (b, a) = ([2.0f32, 4.0], [10.0f32, 20.0]);
        let mut c = [0.0f32; 2];
        vdiv(b.as_ptr(), 1, a.as_ptr(), 1, c.as_mut_ptr(), 1, 2);
        assert_eq!(c, [5.0, 5.0]);
        vsub(b.as_ptr(), 1, a.as_ptr(), 1, c.as_mut_ptr(), 1, 2);
        assert_eq!(c, [8.0, 16.0]);
    }

    #[test]
    fn reductions_match_reference() {
        for n in [1usize, 5, 8, 17, 100, 1000] {
            let a = data(n, 3);
            let b = data(n, 4);
            let mut r = 0.0f32;
            dotpr(a.as_ptr(), 1, b.as_ptr(), 1, &mut r, n);
            let want: f64 = a.iter().zip(&b).map(|(x, y)| *x as f64 * *y as f64).sum();
            assert!((r as f64 - want).abs() < 1e-3, "dot {r} vs {want}");
            sve(a.as_ptr(), 1, &mut r, n);
            let want: f64 = a.iter().map(|x| *x as f64).sum();
            assert!((r as f64 - want).abs() < 1e-3);
            svesq(a.as_ptr(), 1, &mut r, n);
            let want: f64 = a.iter().map(|x| (*x as f64).powi(2)).sum();
            assert!((r as f64 - want).abs() < 1e-3);
            maxmgv(a.as_ptr(), 1, &mut r, n);
            let want = a.iter().fold(0.0f32, |m, x| m.max(x.abs()));
            assert_eq!(r, want);
        }
        let a = [3.0f32, -4.0, 1.0];
        let (lo, hi) = (0.0f32, 2.0f32);
        let mut c = [0.0f32; 3];
        vclip(a.as_ptr(), 1, &lo, &hi, c.as_mut_ptr(), 1, 3);
        assert_eq!(c, [2.0, 0.0, 1.0]);
    }

    #[test]
    fn complex_multiply_conjugate_flag_follows_vdsp() {
        // (1+2i)*(3+4i) = -5+10i ; conj(1+2i)*(3+4i) = (1-2i)(3+4i) = 11-2i
        for n in [1usize, 9] {
            let (mut ar, mut ai) = (vec![1.0f32; n], vec![2.0f32; n]);
            let (mut br, mut bi) = (vec![3.0f32; n], vec![4.0f32; n]);
            let (mut cr, mut ci) = (vec![0.0f32; n], vec![0.0f32; n]);
            let a = SplitComplex { realp: ar.as_mut_ptr(), imagp: ai.as_mut_ptr() };
            let b = SplitComplex { realp: br.as_mut_ptr(), imagp: bi.as_mut_ptr() };
            let c = SplitComplex { realp: cr.as_mut_ptr(), imagp: ci.as_mut_ptr() };
            zvmul(&a, 1, &b, 1, &c, 1, n, 1);
            assert_eq!((cr[n - 1], ci[n - 1]), (-5.0, 10.0));
            zvmul(&a, 1, &b, 1, &c, 1, n, -1);
            assert_eq!((cr[n - 1], ci[n - 1]), (11.0, -2.0));
            // D = A*B + C
            let mut dr = vec![0.0f32; n];
            let mut di = vec![0.0f32; n];
            let d = SplitComplex { realp: dr.as_mut_ptr(), imagp: di.as_mut_ptr() };
            zvma(&a, 1, &b, 1, &c, 1, &d, 1, n);
            assert_eq!((dr[n - 1], di[n - 1]), (6.0, 8.0));
        }
    }

    #[test]
    fn conv_is_correlation_and_with_negative_stride_a_true_convolution() {
        let signal = [1.0f32, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0, 9.0, 10.0, 11.0, 12.0];
        let filter = [1.0f32, 2.0, 3.0];
        let n = 10;
        let mut c = vec![0.0f32; n];
        conv(signal.as_ptr(), 1, filter.as_ptr(), 1, c.as_mut_ptr(), 1, n, 3);
        for i in 0..n {
            let want = signal[i] * 1.0 + signal[i + 1] * 2.0 + signal[i + 2] * 3.0;
            assert_eq!(c[i], want);
        }
        let mut c2 = vec![0.0f32; n];
        unsafe { conv(signal.as_ptr(), 1, filter.as_ptr().add(2), -1, c2.as_mut_ptr(), 1, n, 3) };
        for i in 0..n {
            let want = signal[i] * 3.0 + signal[i + 1] * 2.0 + signal[i + 2] * 1.0;
            assert_eq!(c2[i], want);
        }
        // Long input exercises the 8-wide kernel and the strided scalar path alike.
        let sig = data(300, 9);
        let flt = data(17, 10);
        let mut fast = vec![0.0f32; 284];
        conv(sig.as_ptr(), 1, flt.as_ptr(), 1, fast.as_mut_ptr(), 1, 284, 17);
        let mut slow = vec![0.0f32; 284];
        let strided: Vec<f32> = sig.iter().flat_map(|x| [*x, 0.0]).collect();
        conv(strided.as_ptr(), 2, flt.as_ptr(), 1, slow.as_mut_ptr(), 1, 284, 17);
        for i in 0..284 {
            assert!(close(fast[i], slow[i], 1e-5), "{} {}", fast[i], slow[i]);
        }
    }

    #[test]
    fn deq22_matches_the_difference_equation() {
        let n = 20;
        let a: Vec<f64> = data(n + 2, 5).iter().map(|x| *x as f64).collect();
        let b = [0.3, -0.2, 0.1, -0.5, 0.25];
        let mut c = vec![0.0f64; n + 2];
        c[0] = 0.5;
        c[1] = -0.25;
        deq22_d(a.as_ptr(), 1, b.as_ptr(), 1, c.as_mut_ptr(), 1, n);
        let mut want = vec![0.0f64; n + 2];
        want[0] = 0.5;
        want[1] = -0.25;
        for i in 2..n + 2 {
            want[i] = a[i] * b[0] + a[i - 1] * b[1] + a[i - 2] * b[2] - want[i - 1] * b[3] - want[i - 2] * b[4];
        }
        for i in 0..n + 2 {
            assert!((c[i] - want[i]).abs() < 1e-12);
        }
    }

    #[test]
    fn biquad_single_and_multi_channel_agree_with_the_difference_equation() {
        let coef = [0.2f64, 0.4, 0.2, -0.3, 0.1, 0.5, -0.2, 0.1, 0.05, 0.02];
        let n = 64;
        let x = data(n, 7);
        let setup = biquad_create(coef.as_ptr(), 2);
        let mut delay = vec![0.0f32; 2 * 2 + 2];
        let mut y = vec![0.0f32; n];
        biquad(setup, delay.as_mut_ptr(), x.as_ptr(), 1, y.as_mut_ptr(), 1, n);
        // Reference: two cascaded direct-form-I sections in f64.
        let mut cur: Vec<f64> = x.iter().map(|v| *v as f64).collect();
        for s in 0..2 {
            let [b0, b1, b2, a1, a2] = [coef[s * 5], coef[s * 5 + 1], coef[s * 5 + 2], coef[s * 5 + 3], coef[s * 5 + 4]];
            let mut out = vec![0.0f64; n];
            for i in 0..n {
                let x1 = if i >= 1 { cur[i - 1] } else { 0.0 };
                let x2 = if i >= 2 { cur[i - 2] } else { 0.0 };
                let y1 = if i >= 1 { out[i - 1] } else { 0.0 };
                let y2 = if i >= 2 { out[i - 2] } else { 0.0 };
                out[i] = b0 * cur[i] + b1 * x1 + b2 * x2 - a1 * y1 - a2 * y2;
            }
            cur = out;
        }
        for i in 0..n {
            assert!((y[i] as f64 - cur[i]).abs() < 1e-4, "{i}: {} vs {}", y[i], cur[i]);
        }
        // Multi-channel setup, two identical channels, must give the same answer.
        let mut both = coef.to_vec();
        both.extend_from_slice(&coef);
        let m = biquadm_create(both.as_ptr(), 2, 2);
        let xs = [x.as_ptr(), x.as_ptr()];
        let mut y0 = vec![0.0f32; n];
        let mut y1 = vec![0.0f32; n];
        let ys = [y0.as_mut_ptr(), y1.as_mut_ptr()];
        biquadm(m, xs.as_ptr(), 1, ys.as_ptr(), 1, n);
        for i in 0..n {
            assert!((y0[i] as f64 - cur[i]).abs() < 1e-4);
            assert_eq!(y0[i], y1[i]);
        }
        biquad_destroy(setup);
        biquadm_destroy(m);
    }

    fn naive_dft(x: &[(f64, f64)]) -> Vec<(f64, f64)> {
        let n = x.len();
        (0..n)
            .map(|k| {
                let (mut r, mut i) = (0.0, 0.0);
                for (t, (xr, xi)) in x.iter().enumerate() {
                    let a = -2.0 * std::f64::consts::PI * (k * t) as f64 / n as f64;
                    r += xr * a.cos() - xi * a.sin();
                    i += xr * a.sin() + xi * a.cos();
                }
                (r, i)
            })
            .collect()
    }

    #[test]
    fn real_fft_matches_reference_dft_and_round_trips_with_scale_2n() {
        for log2n in [2usize, 3, 5, 8, 10] {
            let n = 1usize << log2n;
            let x = data(n, 11 + log2n as u32);
            let mut re: Vec<f32> = (0..n / 2).map(|i| x[2 * i]).collect();
            let mut im: Vec<f32> = (0..n / 2).map(|i| x[2 * i + 1]).collect();
            let setup = create_fftsetup(log2n, 2);
            let split = SplitComplex { realp: re.as_mut_ptr(), imagp: im.as_mut_ptr() };
            fft_zrip(setup, &split, 1, log2n, 1);
            let reference = naive_dft(&x.iter().map(|v| (*v as f64, 0.0)).collect::<Vec<_>>());
            let tol = 2e-4 * n as f32;
            assert!(close(re[0], 2.0 * reference[0].0 as f32, 2e-4), "dc");
            assert!(close(im[0], 2.0 * reference[n / 2].0 as f32, 2e-4), "nyquist");
            for k in 1..n / 2 {
                assert!((re[k] - 2.0 * reference[k].0 as f32).abs() < tol, "re[{k}] n={n}");
                assert!((im[k] - 2.0 * reference[k].1 as f32).abs() < tol, "im[{k}] n={n}");
            }
            fft_zrip(setup, &split, 1, log2n, -1);
            for i in 0..n / 2 {
                assert!((re[i] / (2.0 * n as f32) - x[2 * i]).abs() < 1e-4, "round trip even {i} n={n}");
                assert!((im[i] / (2.0 * n as f32) - x[2 * i + 1]).abs() < 1e-4, "round trip odd {i} n={n}");
            }
            destroy_fftsetup(setup);
        }
    }

    #[test]
    fn complex_fft_and_double_precision_match_reference() {
        let n = 64usize;
        let x = data(2 * n, 21);
        let mut re: Vec<f64> = (0..n).map(|i| x[2 * i] as f64).collect();
        let mut im: Vec<f64> = (0..n).map(|i| x[2 * i + 1] as f64).collect();
        let want = naive_dft(&(0..n).map(|i| (re[i], im[i])).collect::<Vec<_>>());
        let setup = create_fftsetup(6, 2);
        let split = SplitComplexD { realp: re.as_mut_ptr(), imagp: im.as_mut_ptr() };
        fft_zip_d(setup, &split, 1, 6, 1);
        for k in 0..n {
            assert!((re[k] - want[k].0).abs() < 1e-9 && (im[k] - want[k].1).abs() < 1e-9);
        }
        fft_zip_d(setup, &split, 1, 6, -1);
        let tmp = SplitComplexD { realp: re.as_mut_ptr(), imagp: im.as_mut_ptr() };
        let back: Vec<f64> = (0..n).map(|i| re[i] / n as f64 - x[2 * i] as f64).collect();
        assert!(back.iter().all(|e| e.abs() < 1e-9));
        let _ = tmp;
        // Double real FFT via zript.
        let m = 128usize;
        let xs: Vec<f64> = data(m, 31).iter().map(|v| *v as f64).collect();
        let mut rr: Vec<f64> = (0..m / 2).map(|i| xs[2 * i]).collect();
        let mut ri: Vec<f64> = (0..m / 2).map(|i| xs[2 * i + 1]).collect();
        let s7 = create_fftsetup(7, 2);
        let sp = SplitComplexD { realp: rr.as_mut_ptr(), imagp: ri.as_mut_ptr() };
        fft_zript_d(s7, &sp, 1, std::ptr::null(), 7, 1);
        let reference = naive_dft(&xs.iter().map(|v| (*v, 0.0)).collect::<Vec<_>>());
        for k in 1..m / 2 {
            assert!((rr[k] - 2.0 * reference[k].0).abs() < 1e-9);
            assert!((ri[k] - 2.0 * reference[k].1).abs() < 1e-9);
        }
    }

    #[test]
    fn dft_setup_handles_non_power_of_two_lengths() {
        for length in [12usize, 30, 48, 60, 90] {
            let x = data(length, 41);
            let half = length / 2;
            let ir: Vec<f32> = (0..half).map(|i| x[2 * i]).collect();
            let ii: Vec<f32> = (0..half).map(|i| x[2 * i + 1]).collect();
            let mut or_ = vec![0.0f32; half];
            let mut oi = vec![0.0f32; half];
            let fwd = dft_zrop_create(std::ptr::null_mut(), length, 1);
            assert!(!fwd.is_null());
            dft_execute(fwd, ir.as_ptr(), ii.as_ptr(), or_.as_mut_ptr(), oi.as_mut_ptr());
            let reference = naive_dft(&x.iter().map(|v| (*v as f64, 0.0)).collect::<Vec<_>>());
            for k in 1..half {
                assert!((or_[k] - 2.0 * reference[k].0 as f32).abs() < 1e-3, "len {length} bin {k}");
                assert!((oi[k] - 2.0 * reference[k].1 as f32).abs() < 1e-3);
            }
            dft_destroy(fwd);
        }
    }

    #[test]
    fn ctoz_and_ztoc_round_trip_and_ramps() {
        let c = [1.0f32, 2.0, 3.0, 4.0, 5.0, 6.0];
        let (mut re, mut im) = ([0.0f32; 3], [0.0f32; 3]);
        let z = SplitComplex { realp: re.as_mut_ptr(), imagp: im.as_mut_ptr() };
        ctoz(c.as_ptr(), 2, &z, 1, 3);
        assert_eq!((re, im), ([1.0, 3.0, 5.0], [2.0, 4.0, 6.0]));
        let mut back = [0.0f32; 6];
        ztoc(&z, 1, back.as_mut_ptr(), 2, 3);
        assert_eq!(back, c);
        let input = [1.0f32; 4];
        let mut start = 0.5f32;
        let step = 0.25f32;
        let mut out = [0.0f32; 4];
        vrampmul(input.as_ptr(), 1, &mut start, &step, out.as_mut_ptr(), 1, 4);
        assert_eq!(out, [0.5, 0.75, 1.0, 1.25]);
        assert_eq!(start, 1.5);
    }

    #[test]
    fn vforce_matches_libm() {
        let x = [0.5f32, 1.0, 2.0];
        let mut y = [0.0f32; 3];
        let n: c_int = 3;
        vvexpf(y.as_mut_ptr(), x.as_ptr(), &n);
        for i in 0..3 {
            assert!(close(y[i], x[i].exp(), 1e-6));
        }
        let (mut s, mut c) = ([0.0f32; 3], [0.0f32; 3]);
        vvsincosf(s.as_mut_ptr(), c.as_mut_ptr(), x.as_ptr(), &n);
        assert!(close(s[1], 1.0f32.sin(), 1e-6) && close(c[1], 1.0f32.cos(), 1e-6));
    }

    #[test]
    fn avx2_and_strided_scalar_paths_agree_across_sizes() {
        for n in [1usize, 3, 7, 8, 9, 15, 16, 17, 63, 64, 129] {
            let a = data(n + 16, 101);
            let b = data(n + 16, 202);
            // Interleave with stride 2 to force the scalar fallback on the exact same values.
            let a2: Vec<f32> = a.iter().flat_map(|x| [*x, 99.0]).collect();
            let b2: Vec<f32> = b.iter().flat_map(|x| [*x, -99.0]).collect();
            let (mut fast, mut slow) = (vec![0.0f32; n], vec![0.0f32; n]);
            let s1 = 1.25f32;
            let s2 = -0.5f32;
            vsmsma(a.as_ptr(), 1, &s1, b.as_ptr(), 1, &s2, fast.as_mut_ptr(), 1, n);
            vsmsma(a2.as_ptr(), 2, &s1, b2.as_ptr(), 2, &s2, slow.as_mut_ptr(), 1, n);
            for i in 0..n {
                assert!(close(fast[i], slow[i], 1e-6), "vsmsma n={n} i={i}: {} vs {}", fast[i], slow[i]);
            }
            let (mut df, mut ds) = (0.0f32, 0.0f32);
            dotpr(a.as_ptr(), 1, b.as_ptr(), 1, &mut df, n);
            dotpr(a2.as_ptr(), 2, b2.as_ptr(), 2, &mut ds, n);
            assert!(close(df, ds, 1e-4), "dotpr n={n}: {df} vs {ds}");
            // Double-precision AVX2 vs scalar strided convD + dotprD
            let ad: Vec<f64> = a.iter().map(|x| *x as f64).collect();
            let bd: Vec<f64> = b.iter().map(|x| *x as f64).collect();
            let ad2: Vec<f64> = ad.iter().flat_map(|x| [*x, 77.0]).collect();
            let (mut cf, mut cs) = (vec![0.0f64; n], vec![0.0f64; n]);
            conv_d(ad.as_ptr(), 1, bd.as_ptr(), 1, cf.as_mut_ptr(), 1, n, 9);
            conv_d(ad2.as_ptr(), 2, bd.as_ptr(), 1, cs.as_mut_ptr(), 1, n, 9);
            for i in 0..n {
                assert!((cf[i] - cs[i]).abs() < 1e-11, "conv_d n={n} i={i}");
            }
        }
    }

    #[test]
    fn every_import_resolves() {
        for name in [
            "_vDSP_biquad", "_vDSP_biquad_CreateSetup", "_vDSP_biquad_DestroySetup", "_vDSP_biquadm", "_vDSP_biquadm_CreateSetup",
            "_vDSP_biquadm_DestroySetup", "_vDSP_biquadm_ResetState", "_vDSP_biquadm_SetCoefficientsDouble",
            "_vDSP_biquad_SetCoefficientsDouble", "_vDSP_conv", "_vDSP_create_fftsetup", "_vDSP_create_fftsetupD", "_vDSP_ctoz",
            "_vDSP_ctozD", "_vDSP_deq22D", "_vDSP_destroy_fftsetup", "_vDSP_destroy_fftsetupD", "_vDSP_DFT_DestroySetup",
            "_vDSP_DFT_Execute", "_vDSP_DFT_zrop_CreateSetup", "_vDSP_dotpr", "_vDSP_fft_zrip", "_vDSP_fft_zript", "_vDSP_fft_zriptD",
            "_vDSP_fft_zrop", "_vDSP_maxmgv", "_vDSP_sve", "_vDSP_svesq", "_vDSP_vadd", "_vDSP_vclip", "_vDSP_vclr", "_vDSP_vclrD",
            "_vDSP_vdiv", "_vDSP_vmul", "_vDSP_vpythg", "_vDSP_vrampmul", "_vDSP_vrampmul2", "_vDSP_vsadd", "_vDSP_vsdiv",
            "_vDSP_vsdivD", "_vDSP_vsma", "_vDSP_vsmsma", "_vDSP_vsmul", "_vDSP_vsmulD", "_vDSP_vspdp", "_vDSP_vsub", "_vDSP_ztoc",
            "_vDSP_ztocD", "_vDSP_zvma", "_vDSP_zvmags", "_vDSP_zvmagsD", "_vDSP_zvmul", "_vvatan2", "_vvatan2f", "_vvcbrt", "_vvexpf",
            "_vvlog", "_vvlogf", "_vvsincos", "_vvsincosf", "_vvsqrt", "_vvsqrtf",
        ] {
            assert!(resolve(name).is_some(), "{name}");
        }
    }
}
