//! vDSP vector, split-complex, convolution and difference-equation functions.
//!
//! Conventions follow `<vDSP.h>`: strides are signed element counts, `vDSP_vsub`/`vDSP_vdiv`
//! take the subtrahend/divisor first, and split-complex values are `{realp, imagp}` pairs.

pub type Stride = isize;
pub type Length = usize;

/// `DSPSplitComplex` / `DSPDoubleSplitComplex`.
#[repr(C)]
pub struct SplitComplex<T> {
    pub realp: *mut T,
    pub imagp: *mut T,
}

#[inline]
unsafe fn at<T>(p: *const T, stride: Stride, n: usize) -> *const T {
    unsafe { p.offset(stride * n as isize) }
}
#[inline]
unsafe fn at_mut<T>(p: *mut T, stride: Stride, n: usize) -> *mut T {
    unsafe { p.offset(stride * n as isize) }
}

macro_rules! binary {
    ($name:ident, $t:ty, |$a:ident, $b:ident| $e:expr) => {
        /// `C[n] = f(A[n], B[n])` (argument order as declared in `<vDSP.h>`).
        pub extern "C" fn $name(
            first: *const $t, if_: Stride, second: *const $t, is: Stride, c: *mut $t, ic: Stride, n: Length,
        ) {
            for i in 0..n {
                unsafe {
                    let ($a, $b) = (*at(first, if_, i), *at(second, is, i));
                    *at_mut(c, ic, i) = $e;
                }
            }
        }
    };
}
binary!(vdsp_vadd, f32, |a, b| a + b);
binary!(vdsp_vmul, f32, |a, b| a * b);
// vDSP_vsub(B, IB, A, IA, C, IC, N): C = A - B; vDSP_vdiv(B, IB, A, IA, C, IC, N): C = A / B.
binary!(vdsp_vsub, f32, |b, a| a - b);
binary!(vdsp_vdiv, f32, |b, a| a / b);

macro_rules! scalar {
    ($name:ident, $t:ty, |$a:ident, $s:ident| $e:expr) => {
        /// `C[n] = f(A[n], *B)`.
        pub extern "C" fn $name(a: *const $t, ia: Stride, b: *const $t, c: *mut $t, ic: Stride, n: Length) {
            let $s = unsafe { *b };
            for i in 0..n {
                unsafe {
                    let $a = *at(a, ia, i);
                    *at_mut(c, ic, i) = $e;
                }
            }
        }
    };
}
scalar!(vdsp_vsadd, f32, |a, s| a + s);
scalar!(vdsp_vsmul, f32, |a, s| a * s);
scalar!(vdsp_vsmul_d, f64, |a, s| a * s);
scalar!(vdsp_vsdiv, f32, |a, s| a / s);
scalar!(vdsp_vsdiv_d, f64, |a, s| a / s);

/// `D[n] = A[n] * B + C[n]`.
pub extern "C" fn vdsp_vsma(a: *const f32, ia: Stride, b: *const f32, c: *const f32, ic: Stride, d: *mut f32, id: Stride, n: Length) {
    let s = unsafe { *b };
    for i in 0..n {
        unsafe { *at_mut(d, id, i) = *at(a, ia, i) * s + *at(c, ic, i) };
    }
}

/// `E[n] = A[n] * B + C[n] * D`.
#[allow(clippy::too_many_arguments)]
pub extern "C" fn vdsp_vsmsma(
    a: *const f32, ia: Stride, b: *const f32, c: *const f32, ic: Stride, d: *const f32, e: *mut f32, ie: Stride, n: Length,
) {
    let (sb, sd) = unsafe { (*b, *d) };
    for i in 0..n {
        unsafe { *at_mut(e, ie, i) = *at(a, ia, i) * sb + *at(c, ic, i) * sd };
    }
}

pub extern "C" fn vdsp_vclr(c: *mut f32, ic: Stride, n: Length) {
    for i in 0..n {
        unsafe { *at_mut(c, ic, i) = 0.0 };
    }
}
pub extern "C" fn vdsp_vclr_d(c: *mut f64, ic: Stride, n: Length) {
    for i in 0..n {
        unsafe { *at_mut(c, ic, i) = 0.0 };
    }
}

/// `D[n] = clamp(A[n], *B, *C)`.
pub extern "C" fn vdsp_vclip(a: *const f32, ia: Stride, lo: *const f32, hi: *const f32, d: *mut f32, id: Stride, n: Length) {
    let (lo, hi) = unsafe { (*lo, *hi) };
    for i in 0..n {
        unsafe {
            let v = *at(a, ia, i);
            *at_mut(d, id, i) = if v < lo { lo } else if v > hi { hi } else { v };
        }
    }
}

/// Converts 16-bit integers to floats.
pub extern "C" fn vdsp_vflt16(a: *const i16, ia: Stride, c: *mut f32, ic: Stride, n: Length) {
    for i in 0..n {
        unsafe { *at_mut(c, ic, i) = *at(a, ia, i) as f32 };
    }
}

/// Converts single to double precision.
pub extern "C" fn vdsp_vspdp(a: *const f32, ia: Stride, c: *mut f64, ic: Stride, n: Length) {
    for i in 0..n {
        unsafe { *at_mut(c, ic, i) = *at(a, ia, i) as f64 };
    }
}

/// `E[n] = sqrt((A[n] - C[n])² + (B[n] - D[n])²)`.
#[allow(clippy::too_many_arguments)]
pub extern "C" fn vdsp_vpythg(
    a: *const f32, ia: Stride, b: *const f32, ib: Stride, c: *const f32, ic: Stride, d: *const f32, id: Stride,
    e: *mut f32, ie: Stride, n: Length,
) {
    for i in 0..n {
        unsafe {
            let dx = *at(a, ia, i) - *at(c, ic, i);
            let dy = *at(b, ib, i) - *at(d, id, i);
            *at_mut(e, ie, i) = (dx * dx + dy * dy).sqrt();
        }
    }
}

/// `O[n] = *Start * I[n]`, with `*Start += *Step` after each element.
pub extern "C" fn vdsp_vrampmul(i_: *const f32, is: Stride, start: *mut f32, step: *const f32, o: *mut f32, os: Stride, n: Length) {
    let (mut g, dg) = unsafe { (*start, *step) };
    for k in 0..n {
        unsafe { *at_mut(o, os, k) = g * *at(i_, is, k) };
        g += dg;
    }
    unsafe { *start = g };
}

/// Stereo `vDSP_vrampmul`.
#[allow(clippy::too_many_arguments)]
pub extern "C" fn vdsp_vrampmul2(
    i0: *const f32, i1: *const f32, is: Stride, start: *mut f32, step: *const f32, o0: *mut f32, o1: *mut f32, os: Stride, n: Length,
) {
    let (mut g, dg) = unsafe { (*start, *step) };
    for k in 0..n {
        unsafe {
            *at_mut(o0, os, k) = g * *at(i0, is, k);
            *at_mut(o1, os, k) = g * *at(i1, is, k);
        }
        g += dg;
    }
    unsafe { *start = g };
}

fn reduce(a: *const f32, ia: Stride, n: Length, f: impl Fn(f32) -> f32) -> f32 {
    (0..n).map(|i| f(unsafe { *at(a, ia, i) })).sum()
}

pub extern "C" fn vdsp_sve(a: *const f32, ia: Stride, c: *mut f32, n: Length) {
    unsafe { *c = reduce(a, ia, n, |v| v) };
}
pub extern "C" fn vdsp_svesq(a: *const f32, ia: Stride, c: *mut f32, n: Length) {
    unsafe { *c = reduce(a, ia, n, |v| v * v) };
}
pub extern "C" fn vdsp_rmsqv(a: *const f32, ia: Stride, c: *mut f32, n: Length) {
    let r = if n == 0 { 0.0 } else { (reduce(a, ia, n, |v| v * v) / n as f32).sqrt() };
    unsafe { *c = r };
}
pub extern "C" fn vdsp_maxmgv(a: *const f32, ia: Stride, c: *mut f32, n: Length) {
    let m = (0..n).map(|i| unsafe { *at(a, ia, i) }.abs()).fold(0.0f32, f32::max);
    unsafe { *c = m };
}
pub extern "C" fn vdsp_dotpr(a: *const f32, ia: Stride, b: *const f32, ib: Stride, c: *mut f32, n: Length) {
    let s: f32 = (0..n).map(|i| unsafe { *at(a, ia, i) * *at(b, ib, i) }).sum();
    unsafe { *c = s };
}

/// `C[n] = Σ_p A[(n + p) * IA] * F[p * IF]`: correlation for `IF > 0`, convolution for `IF < 0`
/// (then `F` points at the filter's last element).
#[allow(clippy::too_many_arguments)]
pub extern "C" fn vdsp_conv(a: *const f32, ia: Stride, f: *const f32, if_: Stride, c: *mut f32, ic: Stride, n: Length, p: Length) {
    for k in 0..n {
        let mut acc = 0.0f32;
        for j in 0..p {
            acc += unsafe { *at(a, ia, k + j) * *at(f, if_, j) };
        }
        unsafe { *at_mut(c, ic, k) = acc };
    }
}

/// Two-pole two-zero difference equation; `A` and `C` hold `N + 2` elements and `C[0..2]`
/// are the initial outputs: `C[n] = A[n]B0 + A[n-1]B1 + A[n-2]B2 - C[n-1]B3 - C[n-2]B4`.
pub extern "C" fn vdsp_deq22_d(a: *const f64, ia: Stride, b: *const f64, c: *mut f64, ic: Stride, n: Length) {
    let k = unsafe { std::slice::from_raw_parts(b, 5) };
    for i in 2..n + 2 {
        unsafe {
            let x = |d: usize| *at(a, ia, i - d);
            let y = |d: usize| *at(c as *const f64, ic, i - d);
            *at_mut(c, ic, i) = x(0) * k[0] + x(1) * k[1] + x(2) * k[2] - y(1) * k[3] - y(2) * k[4];
        }
    }
}

// --- Split complex ---

/// Interleaved complex (stride `IC` counts reals, normally 2) to split complex.
pub extern "C" fn vdsp_ctoz(c: *const f32, ic: Stride, z: *const SplitComplex<f32>, iz: Stride, n: Length) {
    let z = unsafe { &*z };
    for i in 0..n {
        unsafe {
            let src = at(c, ic, i);
            *at_mut(z.realp, iz, i) = *src;
            *at_mut(z.imagp, iz, i) = *src.add(1);
        }
    }
}
pub extern "C" fn vdsp_ctoz_d(c: *const f64, ic: Stride, z: *const SplitComplex<f64>, iz: Stride, n: Length) {
    let z = unsafe { &*z };
    for i in 0..n {
        unsafe {
            let src = at(c, ic, i);
            *at_mut(z.realp, iz, i) = *src;
            *at_mut(z.imagp, iz, i) = *src.add(1);
        }
    }
}
pub extern "C" fn vdsp_ztoc(z: *const SplitComplex<f32>, iz: Stride, c: *mut f32, ic: Stride, n: Length) {
    let z = unsafe { &*z };
    for i in 0..n {
        unsafe {
            let dst = at_mut(c, ic, i);
            *dst = *at(z.realp, iz, i);
            *dst.add(1) = *at(z.imagp, iz, i);
        }
    }
}
pub extern "C" fn vdsp_ztoc_d(z: *const SplitComplex<f64>, iz: Stride, c: *mut f64, ic: Stride, n: Length) {
    let z = unsafe { &*z };
    for i in 0..n {
        unsafe {
            let dst = at_mut(c, ic, i);
            *dst = *at(z.realp, iz, i);
            *dst.add(1) = *at(z.imagp, iz, i);
        }
    }
}

/// `C[n] = |A[n]|²`.
pub extern "C" fn vdsp_zvmags(a: *const SplitComplex<f32>, ia: Stride, c: *mut f32, ic: Stride, n: Length) {
    let a = unsafe { &*a };
    for i in 0..n {
        unsafe {
            let (r, im) = (*at(a.realp, ia, i), *at(a.imagp, ia, i));
            *at_mut(c, ic, i) = r * r + im * im;
        }
    }
}
pub extern "C" fn vdsp_zvmags_d(a: *const SplitComplex<f64>, ia: Stride, c: *mut f64, ic: Stride, n: Length) {
    let a = unsafe { &*a };
    for i in 0..n {
        unsafe {
            let (r, im) = (*at(a.realp, ia, i), *at(a.imagp, ia, i));
            *at_mut(c, ic, i) = r * r + im * im;
        }
    }
}

/// `C = A * B`, or `conj(A) * B` when `conjugate == -1`.
#[allow(clippy::too_many_arguments)]
pub extern "C" fn vdsp_zvmul(
    a: *const SplitComplex<f32>, ia: Stride, b: *const SplitComplex<f32>, ib: Stride,
    c: *const SplitComplex<f32>, ic: Stride, n: Length, conjugate: i32,
) {
    let (a, b, c) = unsafe { (&*a, &*b, &*c) };
    let sign = if conjugate == -1 { -1.0 } else { 1.0 };
    for i in 0..n {
        unsafe {
            let (ar, ai) = (*at(a.realp, ia, i), sign * *at(a.imagp, ia, i));
            let (br, bi) = (*at(b.realp, ib, i), *at(b.imagp, ib, i));
            *at_mut(c.realp, ic, i) = ar * br - ai * bi;
            *at_mut(c.imagp, ic, i) = ar * bi + ai * br;
        }
    }
}

/// `D = A * B + C`.
#[allow(clippy::too_many_arguments)]
pub extern "C" fn vdsp_zvma(
    a: *const SplitComplex<f32>, ia: Stride, b: *const SplitComplex<f32>, ib: Stride,
    c: *const SplitComplex<f32>, ic: Stride, d: *const SplitComplex<f32>, id: Stride, n: Length,
) {
    let (a, b, c, d) = unsafe { (&*a, &*b, &*c, &*d) };
    for i in 0..n {
        unsafe {
            let (ar, ai) = (*at(a.realp, ia, i), *at(a.imagp, ia, i));
            let (br, bi) = (*at(b.realp, ib, i), *at(b.imagp, ib, i));
            *at_mut(d.realp, id, i) = ar * br - ai * bi + *at(c.realp, ic, i);
            *at_mut(d.imagp, id, i) = ar * bi + ai * br + *at(c.imagp, ic, i);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn argument_order_strides_and_reductions_match_vdsp() {
        let a = [10.0f32, 20.0, 30.0];
        let b = [1.0f32, 2.0, 3.0];
        let mut c = [0.0f32; 3];
        vdsp_vsub(b.as_ptr(), 1, a.as_ptr(), 1, c.as_mut_ptr(), 1, 3);
        assert_eq!(c, [9.0, 18.0, 27.0]);
        vdsp_vdiv(b.as_ptr(), 1, a.as_ptr(), 1, c.as_mut_ptr(), 1, 3);
        assert_eq!(c, [10.0, 10.0, 10.0]);
        // Negative stride walks backwards from the given element.
        vdsp_vadd(unsafe { a.as_ptr().add(2) }, -1, b.as_ptr(), 1, c.as_mut_ptr(), 1, 3);
        assert_eq!(c, [31.0, 22.0, 13.0]);
        let mut r = 0.0f32;
        vdsp_rmsqv([3.0f32, 4.0].as_ptr(), 1, &mut r, 2);
        assert!((r - (12.5f32).sqrt()).abs() < 1e-6);
        vdsp_maxmgv([-7.0f32, 2.0].as_ptr(), 1, &mut r, 2);
        assert_eq!(r, 7.0);
        let mut gain = 1.0f32;
        let mut out = [0.0f32; 3];
        vdsp_vrampmul([2.0f32; 3].as_ptr(), 1, &mut gain, &0.5, out.as_mut_ptr(), 1, 3);
        assert_eq!((out, gain), ([2.0, 3.0, 4.0], 2.5));
    }

    #[test]
    fn convolution_correlation_and_difference_equation() {
        let signal = [1.0f32, 2.0, 3.0, 4.0];
        let filter = [1.0f32, 10.0];
        let mut out = [0.0f32; 3];
        vdsp_conv(signal.as_ptr(), 1, filter.as_ptr(), 1, out.as_mut_ptr(), 1, 3, 2);
        assert_eq!(out, [21.0, 32.0, 43.0]); // correlation
        vdsp_conv(signal.as_ptr(), 1, unsafe { filter.as_ptr().add(1) }, -1, out.as_mut_ptr(), 1, 3, 2);
        assert_eq!(out, [12.0, 23.0, 34.0]); // convolution
        // Pass-through coefficients: C[n] = A[n].
        let a = [0.0f64, 0.0, 1.0, 2.0, 3.0];
        let mut c = [0.0f64; 5];
        vdsp_deq22_d(a.as_ptr(), 1, [1.0, 0.0, 0.0, 0.0, 0.0].as_ptr(), c.as_mut_ptr(), 1, 3);
        assert_eq!(&c[2..], &[1.0, 2.0, 3.0]);
    }

    #[test]
    fn split_complex_round_trip_and_multiply() {
        let inter = [1.0f32, 2.0, 3.0, 4.0];
        let (mut re, mut im) = ([0.0f32; 2], [0.0f32; 2]);
        let z = SplitComplex { realp: re.as_mut_ptr(), imagp: im.as_mut_ptr() };
        vdsp_ctoz(inter.as_ptr(), 2, &z, 1, 2);
        assert_eq!((re, im), ([1.0, 3.0], [2.0, 4.0]));
        let mut mags = [0.0f32; 2];
        vdsp_zvmags(&z, 1, mags.as_mut_ptr(), 1, 2);
        assert_eq!(mags, [5.0, 25.0]);
        let (mut pr, mut pi) = ([0.0f32; 2], [0.0f32; 2]);
        let p = SplitComplex { realp: pr.as_mut_ptr(), imagp: pi.as_mut_ptr() };
        vdsp_zvmul(&z, 1, &z, 1, &p, 1, 2, -1);
        assert_eq!((pr, pi), ([5.0, 25.0], [0.0, 0.0])); // conj(z) * z = |z|²
        let mut back = [0.0f32; 4];
        vdsp_ztoc(&z, 1, back.as_mut_ptr(), 2, 2);
        assert_eq!(back, inter);
    }
}
