//! vDSP cascaded biquad IIR filters (single- and multi-channel).
//!
//! Each section has `{b0, b1, b2, a1, a2}` and computes
//! `y[n] = b0·x[n] + b1·x[n-1] + b2·x[n-2] - a1·y[n-1] - a2·y[n-2]`. The single-channel delay
//! array holds `2·M + 2` values: `[x[n-2], x[n-1]]` for the input, then `[y[n-2], y[n-1]]` per
//! section (each section's output history is the next section's input history).

use crate::vdsp::{Length, Stride};

#[derive(Clone, Copy, Default)]
struct Coeffs {
    b0: f64,
    b1: f64,
    b2: f64,
    a1: f64,
    a2: f64,
}

impl Coeffs {
    fn read(p: *const f64) -> Self {
        let c = unsafe { std::slice::from_raw_parts(p, 5) };
        Coeffs { b0: c[0], b1: c[1], b2: c[2], a1: c[3], a2: c[4] }
    }
}

/// Runs one sample through a cascade; `hist` = `[x2, x1, (y2, y1) per section]`.
fn cascade_sample(sections: &[Coeffs], hist: &mut [f64], x: f64) -> f64 {
    let mut input = x;
    for (s, c) in sections.iter().enumerate() {
        let (x2, x1, y2, y1) = (hist[2 * s], hist[2 * s + 1], hist[2 * s + 2], hist[2 * s + 3]);
        let y = c.b0 * input + c.b1 * x1 + c.b2 * x2 - c.a1 * y1 - c.a2 * y2;
        hist[2 * s] = x1;
        hist[2 * s + 1] = input;
        input = y;
    }
    let last = 2 * sections.len();
    hist[last] = hist[last + 1];
    hist[last + 1] = input;
    input
}

pub struct BiquadSetup {
    sections: Vec<Coeffs>,
}

pub extern "C" fn vdsp_biquad_create_setup(coeffs: *const f64, m: Length) -> *mut BiquadSetup {
    if coeffs.is_null() || m == 0 {
        return std::ptr::null_mut();
    }
    let sections = (0..m).map(|s| Coeffs::read(unsafe { coeffs.add(5 * s) })).collect();
    Box::into_raw(Box::new(BiquadSetup { sections }))
}

pub extern "C" fn vdsp_biquad_destroy_setup(setup: *mut BiquadSetup) {
    if !setup.is_null() {
        drop(unsafe { Box::from_raw(setup) });
    }
}

pub extern "C" fn vdsp_biquad_set_coefficients_double(setup: *mut BiquadSetup, coeffs: *const f64, start: Length, count: Length) {
    let Some(s) = (unsafe { setup.as_mut() }) else { return };
    for i in 0..count {
        if let Some(slot) = s.sections.get_mut(start + i) {
            *slot = Coeffs::read(unsafe { coeffs.add(5 * i) });
        }
    }
}

/// `vDSP_biquad(setup, delay, X, IX, Y, IY, N)`.
#[allow(clippy::too_many_arguments)]
pub extern "C" fn vdsp_biquad(setup: *const BiquadSetup, delay: *mut f32, x: *const f32, ix: Stride, y: *mut f32, iy: Stride, n: Length) {
    let Some(s) = (unsafe { setup.as_ref() }) else { return };
    let len = 2 * s.sections.len() + 2;
    let delay = unsafe { std::slice::from_raw_parts_mut(delay, len) };
    let mut hist: Vec<f64> = delay.iter().map(|&v| v as f64).collect();
    for i in 0..n {
        let input = unsafe { *x.offset(ix * i as isize) } as f64;
        let out = cascade_sample(&s.sections, &mut hist, input);
        unsafe { *y.offset(iy * i as isize) = out as f32 };
    }
    for (d, h) in delay.iter_mut().zip(&hist) {
        *d = *h as f32;
    }
}

/// Multi-channel cascade: coefficients ordered section-major, then channel.
pub struct BiquadmSetup {
    sections: usize,
    channels: usize,
    coeffs: Vec<Coeffs>,
    state: Vec<Vec<f64>>,
}

pub extern "C" fn vdsp_biquadm_create_setup(coeffs: *const f64, m: Length, n: Length) -> *mut BiquadmSetup {
    if coeffs.is_null() || m == 0 || n == 0 {
        return std::ptr::null_mut();
    }
    let coeffs = (0..m * n).map(|i| Coeffs::read(unsafe { coeffs.add(5 * i) })).collect();
    let state = vec![vec![0.0; 2 * m + 2]; n];
    Box::into_raw(Box::new(BiquadmSetup { sections: m, channels: n, coeffs, state }))
}

pub extern "C" fn vdsp_biquadm_destroy_setup(setup: *mut BiquadmSetup) {
    if !setup.is_null() {
        drop(unsafe { Box::from_raw(setup) });
    }
}

pub extern "C" fn vdsp_biquadm_reset_state(setup: *mut BiquadmSetup) {
    if let Some(s) = unsafe { setup.as_mut() } {
        s.state.iter_mut().for_each(|h| h.iter_mut().for_each(|v| *v = 0.0));
    }
}

/// Replaces the coefficients of sections `[start_sec, start_sec + nsec)` for channels
/// `[start_chn, start_chn + nchn)`; `coeffs` is laid out the same way over that block.
pub extern "C" fn vdsp_biquadm_set_coefficients_double(
    setup: *mut BiquadmSetup, coeffs: *const f64, start_sec: Length, start_chn: Length, nsec: Length, nchn: Length,
) {
    let Some(s) = (unsafe { setup.as_mut() }) else { return };
    for sec in 0..nsec {
        for ch in 0..nchn {
            let (gs, gc) = (start_sec + sec, start_chn + ch);
            if gs < s.sections && gc < s.channels {
                s.coeffs[gs * s.channels + gc] = Coeffs::read(unsafe { coeffs.add(5 * (sec * nchn + ch)) });
            }
        }
    }
}

/// `vDSP_biquadm(setup, X[], IX, Y[], IY, N)`: per-channel input and output pointers.
pub extern "C" fn vdsp_biquadm(setup: *mut BiquadmSetup, x: *const *const f32, ix: Stride, y: *const *mut f32, iy: Stride, n: Length) {
    let Some(s) = (unsafe { setup.as_mut() }) else { return };
    for ch in 0..s.channels {
        let sections: Vec<Coeffs> = (0..s.sections).map(|sec| s.coeffs[sec * s.channels + ch]).collect();
        let (xin, yout) = unsafe { (*x.add(ch), *y.add(ch)) };
        for i in 0..n {
            let input = unsafe { *xin.offset(ix * i as isize) } as f64;
            let out = cascade_sample(&sections, &mut s.state[ch], input);
            unsafe { *yout.offset(iy * i as isize) = out as f32 };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn single_and_multichannel_cascades_filter_and_keep_state() {
        // One-pole low-pass y = 0.5x + 0.5y[n-1], cascaded twice.
        let c = [0.5, 0.0, 0.0, -0.5, 0.0, 0.5, 0.0, 0.0, -0.5, 0.0];
        let setup = vdsp_biquad_create_setup(c.as_ptr(), 2);
        let mut delay = [0.0f32; 6];
        let x = [1.0f32; 4];
        let mut y = [0.0f32; 4];
        vdsp_biquad(setup, delay.as_mut_ptr(), x.as_ptr(), 1, y.as_mut_ptr(), 1, 4);
        // First stage: 0.5, 0.75, 0.875, 0.9375; second stage filters that again.
        let expect = [0.25f32, 0.5, 0.6875, 0.8125];
        for (a, b) in y.iter().zip(expect) {
            assert!((a - b).abs() < 1e-6);
        }
        // State carries over: the next block continues the step response.
        vdsp_biquad(setup, delay.as_mut_ptr(), x.as_ptr(), 1, y.as_mut_ptr(), 1, 1);
        assert!(y[0] > 0.8125 && y[0] < 1.0);
        vdsp_biquad_destroy_setup(setup);

        let m = vdsp_biquadm_create_setup([1.0, 0.0, 0.0, 0.0, 0.0, 2.0, 0.0, 0.0, 0.0, 0.0].as_ptr(), 1, 2);
        let (l, r) = ([1.0f32, 2.0], [3.0f32, 4.0]);
        let (mut lo, mut ro) = ([0.0f32; 2], [0.0f32; 2]);
        let ins = [l.as_ptr(), r.as_ptr()];
        let outs = [lo.as_mut_ptr(), ro.as_mut_ptr()];
        vdsp_biquadm(m, ins.as_ptr(), 1, outs.as_ptr(), 1, 2);
        assert_eq!((lo, ro), ([1.0, 2.0], [6.0, 8.0]));
        vdsp_biquadm_destroy_setup(m);
    }
}
