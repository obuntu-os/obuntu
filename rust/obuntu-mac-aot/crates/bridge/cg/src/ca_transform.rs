//! QuartzCore 3D homogeneous transformation matrices (`CATransform3D`), matching
//! Apple's 64-bit `QuartzCore/CATransform3D.h` ABI (row-vector convention: `p' = p * M`).

use crate::types::CGAffineTransform;
use std::collections::HashMap;

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CATransform3D {
    pub m11: f64,
    pub m12: f64,
    pub m13: f64,
    pub m14: f64,
    pub m21: f64,
    pub m22: f64,
    pub m23: f64,
    pub m24: f64,
    pub m31: f64,
    pub m32: f64,
    pub m33: f64,
    pub m34: f64,
    pub m41: f64,
    pub m42: f64,
    pub m43: f64,
    pub m44: f64,
}

impl Default for CATransform3D {
    fn default() -> Self {
        Self::IDENTITY
    }
}

impl CATransform3D {
    pub const IDENTITY: Self = Self {
        m11: 1.0, m12: 0.0, m13: 0.0, m14: 0.0,
        m21: 0.0, m22: 1.0, m23: 0.0, m24: 0.0,
        m31: 0.0, m32: 0.0, m33: 1.0, m34: 0.0,
        m41: 0.0, m42: 0.0, m43: 0.0, m44: 1.0,
    };

    #[inline]
    pub const fn to_rows(self) -> [[f64; 4]; 4] {
        [
            [self.m11, self.m12, self.m13, self.m14],
            [self.m21, self.m22, self.m23, self.m24],
            [self.m31, self.m32, self.m33, self.m34],
            [self.m41, self.m42, self.m43, self.m44],
        ]
    }

    #[inline]
    pub const fn from_rows(r: [[f64; 4]; 4]) -> Self {
        Self {
            m11: r[0][0], m12: r[0][1], m13: r[0][2], m14: r[0][3],
            m21: r[1][0], m22: r[1][1], m23: r[1][2], m24: r[1][3],
            m31: r[2][0], m32: r[2][1], m33: r[2][2], m34: r[2][3],
            m41: r[3][0], m42: r[3][1], m43: r[3][2], m44: r[3][3],
        }
    }

    /// Transform a 3D point `(x, y, z, 1)` in row-vector convention with perspective divide.
    pub fn transform_point3(&self, x: f64, y: f64, z: f64) -> (f64, f64, f64) {
        let rx = x * self.m11 + y * self.m21 + z * self.m31 + self.m41;
        let ry = x * self.m12 + y * self.m22 + z * self.m32 + self.m42;
        let rz = x * self.m13 + y * self.m23 + z * self.m33 + self.m43;
        let rw = x * self.m14 + y * self.m24 + z * self.m34 + self.m44;
        if rw.abs() > 1e-15 && (rw - 1.0).abs() > 1e-15 {
            (rx / rw, ry / rw, rz / rw)
        } else {
            (rx, ry, rz)
        }
    }

    /// Component-wise linear interpolation between two 3D transforms.
    pub fn lerp(&self, other: &Self, t: f64) -> Self {
        let a = self.to_rows();
        let b = other.to_rows();
        let mut out = [[0.0; 4]; 4];
        for r in 0..4 {
            for c in 0..4 {
                out[r][c] = a[r][c] + (b[r][c] - a[r][c]) * t;
            }
        }
        Self::from_rows(out)
    }

    pub fn approx_eq(&self, other: &Self, eps: f64) -> bool {
        let a = self.to_rows();
        let b = other.to_rows();
        for r in 0..4 {
            for c in 0..4 {
                if (a[r][c] - b[r][c]).abs() > eps {
                    return false;
                }
            }
        }
        true
    }
}

#[allow(non_upper_case_globals)]
pub static CATransform3DIdentity: CATransform3D = CATransform3D::IDENTITY;

#[allow(non_snake_case)]
pub extern "C" fn CATransform3DIsIdentity(t: CATransform3D) -> bool {
    t == CATransform3D::IDENTITY
}

#[allow(non_snake_case)]
pub extern "C" fn CATransform3DEqualToTransform(a: CATransform3D, b: CATransform3D) -> bool {
    a == b
}

#[allow(non_snake_case)]
pub extern "C" fn CATransform3DMakeTranslation(tx: f64, ty: f64, tz: f64) -> CATransform3D {
    CATransform3D { m41: tx, m42: ty, m43: tz, ..CATransform3D::IDENTITY }
}

#[allow(non_snake_case)]
pub extern "C" fn CATransform3DMakeScale(sx: f64, sy: f64, sz: f64) -> CATransform3D {
    CATransform3D { m11: sx, m22: sy, m33: sz, ..CATransform3D::IDENTITY }
}

#[allow(non_snake_case)]
pub extern "C" fn CATransform3DMakeRotation(angle: f64, x: f64, y: f64, z: f64) -> CATransform3D {
    let len = (x * x + y * y + z * z).sqrt();
    if len < 1e-12 || !len.is_finite() {
        return CATransform3D::IDENTITY;
    }
    let (ux, uy, uz) = (x / len, y / len, z / len);
    let (s, c) = angle.sin_cos();
    let t = 1.0 - c;
    // Row-vector Rodrigues rotation matrix (transpose of column-vector rotation):
    // Matches CGAffineTransformMakeRotation around +Z (0, 0, 1).
    CATransform3D {
        m11: t * ux * ux + c,
        m12: t * ux * uy + s * uz,
        m13: t * ux * uz - s * uy,
        m14: 0.0,
        m21: t * ux * uy - s * uz,
        m22: t * uy * uy + c,
        m23: t * uy * uz + s * ux,
        m24: 0.0,
        m31: t * ux * uz + s * uy,
        m32: t * uy * uz - s * ux,
        m33: t * uz * uz + c,
        m34: 0.0,
        m41: 0.0,
        m42: 0.0,
        m43: 0.0,
        m44: 1.0,
    }
}

#[allow(non_snake_case)]
pub extern "C" fn CATransform3DConcat(a: CATransform3D, b: CATransform3D) -> CATransform3D {
    let ar = a.to_rows();
    let br = b.to_rows();
    let mut out = [[0.0f64; 4]; 4];
    for i in 0..4 {
        for j in 0..4 {
            out[i][j] = ar[i][0] * br[0][j]
                + ar[i][1] * br[1][j]
                + ar[i][2] * br[2][j]
                + ar[i][3] * br[3][j];
        }
    }
    CATransform3D::from_rows(out)
}

#[allow(non_snake_case)]
pub extern "C" fn CATransform3DTranslate(t: CATransform3D, tx: f64, ty: f64, tz: f64) -> CATransform3D {
    CATransform3DConcat(CATransform3DMakeTranslation(tx, ty, tz), t)
}

#[allow(non_snake_case)]
pub extern "C" fn CATransform3DScale(t: CATransform3D, sx: f64, sy: f64, sz: f64) -> CATransform3D {
    CATransform3DConcat(CATransform3DMakeScale(sx, sy, sz), t)
}

#[allow(non_snake_case)]
pub extern "C" fn CATransform3DRotate(
    t: CATransform3D,
    angle: f64,
    x: f64,
    y: f64,
    z: f64,
) -> CATransform3D {
    CATransform3DConcat(CATransform3DMakeRotation(angle, x, y, z), t)
}

#[allow(non_snake_case)]
pub extern "C" fn CATransform3DInvert(t: CATransform3D) -> CATransform3D {
    let src = t.to_rows();
    let mut aug = [[0.0f64; 8]; 4];
    for r in 0..4 {
        for c in 0..4 {
            aug[r][c] = src[r][c];
        }
        aug[r][4 + r] = 1.0;
    }

    for col in 0..4 {
        let mut pivot_row = col;
        let mut max_val = aug[col][col].abs();
        for (r, row) in aug.iter().enumerate().skip(col + 1) {
            let v = row[col].abs();
            if v > max_val {
                max_val = v;
                pivot_row = r;
            }
        }
        if max_val < 1e-15 || !max_val.is_finite() {
            // Apple QuartzCore spec: return original transform when singular.
            return t;
        }
        if pivot_row != col {
            aug.swap(col, pivot_row);
        }
        let inv_pivot = 1.0 / aug[col][col];
        for cell in &mut aug[col] {
            *cell *= inv_pivot;
        }
        for r in 0..4 {
            if r == col {
                continue;
            }
            let factor = aug[r][col];
            if factor != 0.0 {
                for c in 0..8 {
                    aug[r][c] -= factor * aug[col][c];
                }
            }
        }
    }

    let mut inv = [[0.0f64; 4]; 4];
    for r in 0..4 {
        inv[r].copy_from_slice(&aug[r][4..8]);
    }
    CATransform3D::from_rows(inv)
}

#[allow(non_snake_case)]
pub extern "C" fn CATransform3DIsAffine(t: CATransform3D) -> bool {
    t.m13 == 0.0
        && t.m14 == 0.0
        && t.m23 == 0.0
        && t.m24 == 0.0
        && t.m31 == 0.0
        && t.m32 == 0.0
        && t.m33 == 1.0
        && t.m34 == 0.0
        && t.m43 == 0.0
        && t.m44 == 1.0
}

#[allow(non_snake_case)]
pub extern "C" fn CATransform3DMakeAffineTransform(m: CGAffineTransform) -> CATransform3D {
    CATransform3D {
        m11: m.a,
        m12: m.b,
        m21: m.c,
        m22: m.d,
        m41: m.tx,
        m42: m.ty,
        ..CATransform3D::IDENTITY
    }
}

#[allow(non_snake_case)]
pub extern "C" fn CATransform3DGetAffineTransform(t: CATransform3D) -> CGAffineTransform {
    CGAffineTransform {
        a: t.m11,
        b: t.m12,
        c: t.m21,
        d: t.m22,
        tx: t.m41,
        ty: t.m42,
    }
}

pub fn register_symbols(syms: &mut HashMap<&'static str, usize>) {
    let entries: &[(&'static str, usize)] = &[
        ("_CATransform3DIdentity", &CATransform3DIdentity as *const CATransform3D as usize),
        ("_CATransform3DIsIdentity", CATransform3DIsIdentity as *const () as usize),
        ("_CATransform3DEqualToTransform", CATransform3DEqualToTransform as *const () as usize),
        ("_CATransform3DMakeTranslation", CATransform3DMakeTranslation as *const () as usize),
        ("_CATransform3DMakeScale", CATransform3DMakeScale as *const () as usize),
        ("_CATransform3DMakeRotation", CATransform3DMakeRotation as *const () as usize),
        ("_CATransform3DTranslate", CATransform3DTranslate as *const () as usize),
        ("_CATransform3DScale", CATransform3DScale as *const () as usize),
        ("_CATransform3DRotate", CATransform3DRotate as *const () as usize),
        ("_CATransform3DConcat", CATransform3DConcat as *const () as usize),
        ("_CATransform3DInvert", CATransform3DInvert as *const () as usize),
        ("_CATransform3DIsAffine", CATransform3DIsAffine as *const () as usize),
        ("_CATransform3DMakeAffineTransform", CATransform3DMakeAffineTransform as *const () as usize),
        ("_CATransform3DGetAffineTransform", CATransform3DGetAffineTransform as *const () as usize),
    ];
    for &(k, v) in entries {
        syms.insert(k, v);
    }
}
