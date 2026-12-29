//! vForce element-wise math (`vv*`). The element count is passed by pointer (`const int *n`).

fn count(n: *const i32) -> usize {
    if n.is_null() { 0 } else { unsafe { *n }.max(0) as usize }
}

macro_rules! unary {
    ($name:ident, $t:ty, $f:expr) => {
        /// `y[i] = f(x[i])`.
        pub extern "C" fn $name(y: *mut $t, x: *const $t, n: *const i32) {
            for i in 0..count(n) {
                unsafe { *y.add(i) = $f(*x.add(i)) };
            }
        }
    };
}
unary!(vv_sqrt, f64, f64::sqrt);
unary!(vv_sqrtf, f32, f32::sqrt);
unary!(vv_cbrt, f64, f64::cbrt);
unary!(vv_log, f64, f64::ln);
unary!(vv_logf, f32, f32::ln);
unary!(vv_expf, f32, f32::exp);

/// `z[i] = atan2(y[i], x[i])`.
pub extern "C" fn vv_atan2(z: *mut f64, y: *const f64, x: *const f64, n: *const i32) {
    for i in 0..count(n) {
        unsafe { *z.add(i) = (*y.add(i)).atan2(*x.add(i)) };
    }
}
pub extern "C" fn vv_atan2f(z: *mut f32, y: *const f32, x: *const f32, n: *const i32) {
    for i in 0..count(n) {
        unsafe { *z.add(i) = (*y.add(i)).atan2(*x.add(i)) };
    }
}

/// `z[i] = sin(x[i])`, `y[i] = cos(x[i])`.
pub extern "C" fn vv_sincos(z: *mut f64, y: *mut f64, x: *const f64, n: *const i32) {
    for i in 0..count(n) {
        let (s, c) = unsafe { *x.add(i) }.sin_cos();
        unsafe {
            *z.add(i) = s;
            *y.add(i) = c;
        }
    }
}
pub extern "C" fn vv_sincosf(z: *mut f32, y: *mut f32, x: *const f32, n: *const i32) {
    for i in 0..count(n) {
        let (s, c) = unsafe { *x.add(i) }.sin_cos();
        unsafe {
            *z.add(i) = s;
            *y.add(i) = c;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn element_wise_functions() {
        let x = [4.0f64, 9.0];
        let mut y = [0.0f64; 2];
        vv_sqrt(y.as_mut_ptr(), x.as_ptr(), &2);
        assert_eq!(y, [2.0, 3.0]);
        let (mut s, mut c) = ([0.0f64; 1], [0.0f64; 1]);
        vv_sincos(s.as_mut_ptr(), c.as_mut_ptr(), [0.0f64].as_ptr(), &1);
        assert_eq!((s[0], c[0]), (0.0, 1.0));
        let mut z = [0.0f32; 1];
        vv_atan2f(z.as_mut_ptr(), [1.0f32].as_ptr(), [1.0f32].as_ptr(), &1);
        assert!((z[0] - std::f32::consts::FRAC_PI_4).abs() < 1e-6);
        vv_sqrt(y.as_mut_ptr(), x.as_ptr(), &-3); // negative count: no work
        assert_eq!(y, [2.0, 3.0]);
    }
}
