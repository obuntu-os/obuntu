//! vDSP FFT and DFT setups with Apple's packed real format.
//!
//! A real signal of length `N` is passed as `N/2` split-complex values (even samples in
//! `realp`, odd samples in `imagp`). Forward results are twice the mathematical DFT, packed as
//! `realp[0] = 2·X[0]` (DC), `imagp[0] = 2·X[N/2]` (Nyquist) and `2·X[k]` for `0 < k < N/2`.
//! The inverse computes the unnormalised inverse DFT, so a forward/inverse round trip scales the
//! signal by `2N`, exactly as on macOS.

use crate::vdsp::{Length, SplitComplex, Stride};
use std::f64::consts::PI;

pub const FFT_FORWARD: i32 = 1;
pub const FFT_INVERSE: i32 = -1;

#[derive(Clone, Copy, Debug, PartialEq)]
struct C64 {
    re: f64,
    im: f64,
}

impl C64 {
    fn mul(self, o: C64) -> C64 {
        C64 { re: self.re * o.re - self.im * o.im, im: self.re * o.im + self.im * o.re }
    }
    fn add(self, o: C64) -> C64 {
        C64 { re: self.re + o.re, im: self.im + o.im }
    }
}

/// Mixed-radix Cooley–Tukey DFT (`sign = -1` forward, `+1` inverse, unnormalised).
fn dft(x: &[C64], sign: f64) -> Vec<C64> {
    let n = x.len();
    if n <= 1 {
        return x.to_vec();
    }
    let p = [2usize, 3, 5].into_iter().find(|p| n % p == 0).unwrap_or(n);
    if p == n {
        // Prime (or unsupported) length: direct evaluation.
        return (0..n)
            .map(|k| {
                x.iter().enumerate().fold(C64 { re: 0.0, im: 0.0 }, |acc, (j, &v)| {
                    let a = sign * 2.0 * PI * ((j * k) % n) as f64 / n as f64;
                    acc.add(v.mul(C64 { re: a.cos(), im: a.sin() }))
                })
            })
            .collect();
    }
    let m = n / p;
    let subs: Vec<Vec<C64>> = (0..p).map(|r| dft(&x.iter().skip(r).step_by(p).copied().collect::<Vec<_>>(), sign)).collect();
    let mut out = vec![C64 { re: 0.0, im: 0.0 }; n];
    for (k, slot) in out.iter_mut().enumerate() {
        let mut acc = C64 { re: 0.0, im: 0.0 };
        for (r, sub) in subs.iter().enumerate() {
            let a = sign * 2.0 * PI * ((r * k) % n) as f64 / n as f64;
            acc = acc.add(sub[k % m].mul(C64 { re: a.cos(), im: a.sin() }));
        }
        *slot = acc;
    }
    out
}

/// Real forward transform: packed even/odd samples in, packed ×2 spectrum out.
fn real_forward(even: &[f64], odd: &[f64]) -> (Vec<f64>, Vec<f64>) {
    let half = even.len();
    let n = half * 2;
    let x: Vec<C64> = (0..n).map(|i| C64 { re: if i % 2 == 0 { even[i / 2] } else { odd[i / 2] }, im: 0.0 }).collect();
    let spec = dft(&x, -1.0);
    let mut re = vec![0.0; half];
    let mut im = vec![0.0; half];
    re[0] = 2.0 * spec[0].re;
    im[0] = 2.0 * spec[half].re;
    for k in 1..half {
        re[k] = 2.0 * spec[k].re;
        im[k] = 2.0 * spec[k].im;
    }
    (re, im)
}

/// Real inverse transform: packed spectrum in, packed even/odd samples out (unnormalised).
fn real_inverse(re: &[f64], im: &[f64]) -> (Vec<f64>, Vec<f64>) {
    let half = re.len();
    let n = half * 2;
    let mut spec = vec![C64 { re: 0.0, im: 0.0 }; n];
    spec[0] = C64 { re: re[0], im: 0.0 };
    spec[half] = C64 { re: im[0], im: 0.0 };
    for k in 1..half {
        spec[k] = C64 { re: re[k], im: im[k] };
        spec[n - k] = C64 { re: re[k], im: -im[k] };
    }
    let x = dft(&spec, 1.0);
    let even = (0..half).map(|i| x[2 * i].re).collect();
    let odd = (0..half).map(|i| x[2 * i + 1].re).collect();
    (even, odd)
}

trait Sample: Copy {
    fn to_f64(self) -> f64;
    fn from_f64(v: f64) -> Self;
}
impl Sample for f32 {
    fn to_f64(self) -> f64 {
        self as f64
    }
    fn from_f64(v: f64) -> Self {
        v as f32
    }
}
impl Sample for f64 {
    fn to_f64(self) -> f64 {
        self
    }
    fn from_f64(v: f64) -> Self {
        v
    }
}

fn load<T: Sample>(z: &SplitComplex<T>, stride: Stride, half: usize) -> (Vec<f64>, Vec<f64>) {
    let get = |p: *mut T, i: usize| unsafe { (*p.offset(stride * i as isize)).to_f64() };
    ((0..half).map(|i| get(z.realp, i)).collect(), (0..half).map(|i| get(z.imagp, i)).collect())
}

fn store<T: Sample>(z: &SplitComplex<T>, stride: Stride, a: &[f64], b: &[f64]) {
    for i in 0..a.len() {
        unsafe {
            *z.realp.offset(stride * i as isize) = T::from_f64(a[i]);
            *z.imagp.offset(stride * i as isize) = T::from_f64(b[i]);
        }
    }
}

fn transform<T: Sample>(src: &SplitComplex<T>, is: Stride, dst: &SplitComplex<T>, os: Stride, half: usize, dir: i32) {
    let (a, b) = load(src, is, half);
    let (x, y) = if dir == FFT_INVERSE { real_inverse(&a, &b) } else { real_forward(&a, &b) };
    store(dst, os, &x, &y);
}

/// `FFTSetup` / `FFTSetupD`: the largest supported `log2(N)`.
pub struct FftSetup {
    max_log2n: usize,
}

pub extern "C" fn vdsp_create_fftsetup(log2n: Length, _radix: i32) -> *mut FftSetup {
    if log2n > 24 {
        return std::ptr::null_mut();
    }
    Box::into_raw(Box::new(FftSetup { max_log2n: log2n }))
}
pub extern "C" fn vdsp_destroy_fftsetup(setup: *mut FftSetup) {
    if !setup.is_null() {
        drop(unsafe { Box::from_raw(setup) });
    }
}

fn half_len(setup: *const FftSetup, log2n: Length) -> Option<usize> {
    let ok = !setup.is_null() && log2n >= 1 && log2n <= unsafe { (*setup).max_log2n };
    ok.then(|| 1usize << (log2n - 1))
}

pub extern "C" fn vdsp_fft_zrip(setup: *const FftSetup, c: *const SplitComplex<f32>, ic: Stride, log2n: Length, dir: i32) {
    if let Some(h) = half_len(setup, log2n) {
        let c = unsafe { &*c };
        transform(c, ic, c, ic, h, dir);
    }
}
pub extern "C" fn vdsp_fft_zript(
    setup: *const FftSetup, c: *const SplitComplex<f32>, ic: Stride, _tmp: *const SplitComplex<f32>, log2n: Length, dir: i32,
) {
    vdsp_fft_zrip(setup, c, ic, log2n, dir);
}
pub extern "C" fn vdsp_fft_zript_d(
    setup: *const FftSetup, c: *const SplitComplex<f64>, ic: Stride, _tmp: *const SplitComplex<f64>, log2n: Length, dir: i32,
) {
    if let Some(h) = half_len(setup, log2n) {
        let c = unsafe { &*c };
        transform(c, ic, c, ic, h, dir);
    }
}
#[allow(clippy::too_many_arguments)]
pub extern "C" fn vdsp_fft_zrop(
    setup: *const FftSetup, a: *const SplitComplex<f32>, ia: Stride, c: *const SplitComplex<f32>, ic: Stride, log2n: Length, dir: i32,
) {
    if let Some(h) = half_len(setup, log2n) {
        transform(unsafe { &*a }, ia, unsafe { &*c }, ic, h, dir);
    }
}

/// `vDSP_DFT_Setup` for real-to-complex (`zrop`) transforms of any even length.
pub struct DftSetup {
    len: usize,
    dir: i32,
}

pub extern "C" fn vdsp_dft_zrop_create_setup(_previous: *mut DftSetup, len: Length, dir: i32) -> *mut DftSetup {
    if len < 2 || len % 2 != 0 || (dir != FFT_FORWARD && dir != FFT_INVERSE) {
        return std::ptr::null_mut();
    }
    Box::into_raw(Box::new(DftSetup { len, dir }))
}
pub extern "C" fn vdsp_dft_destroy_setup(setup: *mut DftSetup) {
    if !setup.is_null() {
        drop(unsafe { Box::from_raw(setup) });
    }
}
pub extern "C" fn vdsp_dft_execute(setup: *const DftSetup, ir: *const f32, ii: *const f32, or: *mut f32, oi: *mut f32) {
    if setup.is_null() {
        return;
    }
    let s = unsafe { &*setup };
    let src = SplitComplex { realp: ir as *mut f32, imagp: ii as *mut f32 };
    let dst = SplitComplex { realp: or, imagp: oi };
    transform(&src, 1, &dst, 1, s.len / 2, s.dir);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn naive(x: &[f64]) -> Vec<(f64, f64)> {
        let n = x.len();
        (0..n)
            .map(|k| {
                x.iter().enumerate().fold((0.0, 0.0), |(r, i), (j, &v)| {
                    let a = -2.0 * PI * (j * k) as f64 / n as f64;
                    (r + v * a.cos(), i + v * a.sin())
                })
            })
            .collect()
    }

    #[test]
    fn zrip_packing_scaling_and_round_trip_match_apple() {
        let n = 16usize;
        let signal: Vec<f32> = (0..n).map(|i| ((i * 7 % 5) as f32) - 1.5 + (i as f32 * 0.3).sin()).collect();
        let (mut re, mut im): (Vec<f32>, Vec<f32>) = (0..n / 2).map(|k| (signal[2 * k], signal[2 * k + 1])).unzip();
        let z = SplitComplex { realp: re.as_mut_ptr(), imagp: im.as_mut_ptr() };
        let setup = vdsp_create_fftsetup(4, 0);
        vdsp_fft_zrip(setup, &z, 1, 4, FFT_FORWARD);
        let want = naive(&signal.iter().map(|&v| v as f64).collect::<Vec<_>>());
        assert!((re[0] as f64 - 2.0 * want[0].0).abs() < 1e-3);
        assert!((im[0] as f64 - 2.0 * want[n / 2].0).abs() < 1e-3);
        for k in 1..n / 2 {
            assert!((re[k] as f64 - 2.0 * want[k].0).abs() < 1e-3, "re[{k}]");
            assert!((im[k] as f64 - 2.0 * want[k].1).abs() < 1e-3, "im[{k}]");
        }
        vdsp_fft_zrip(setup, &z, 1, 4, FFT_INVERSE);
        for k in 0..n / 2 {
            assert!((re[k] / (2.0 * n as f32) - signal[2 * k]).abs() < 1e-4);
            assert!((im[k] / (2.0 * n as f32) - signal[2 * k + 1]).abs() < 1e-4);
        }
        vdsp_destroy_fftsetup(setup);
    }

    #[test]
    fn dft_supports_non_power_of_two_lengths_like_the_fft() {
        let n = 24usize; // 3 · 2³
        let signal: Vec<f32> = (0..n).map(|i| (i as f32 * 0.7).cos() + (i % 3) as f32).collect();
        let (ir, ii): (Vec<f32>, Vec<f32>) = (0..n / 2).map(|k| (signal[2 * k], signal[2 * k + 1])).unzip();
        let (mut or, mut oi) = (vec![0.0f32; n / 2], vec![0.0f32; n / 2]);
        let s = vdsp_dft_zrop_create_setup(std::ptr::null_mut(), n, FFT_FORWARD);
        vdsp_dft_execute(s, ir.as_ptr(), ii.as_ptr(), or.as_mut_ptr(), oi.as_mut_ptr());
        let want = naive(&signal.iter().map(|&v| v as f64).collect::<Vec<_>>());
        assert!((or[0] as f64 - 2.0 * want[0].0).abs() < 1e-3);
        assert!((oi[3] as f64 - 2.0 * want[3].1).abs() < 1e-3);
        vdsp_dft_destroy_setup(s);
        assert!(vdsp_dft_zrop_create_setup(std::ptr::null_mut(), 7, FFT_FORWARD).is_null());
    }
}
