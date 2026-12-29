//! Core Image's filters by their names: what each is given, what that is if nobody says, and
//! the steps that do it.
//!
//! `CIPhotoEffectMono`, `Tonal` and `Noir` are made to look like Apple's, whose tables are its
//! own. Not provided: filters that are not in the list, and kernels that an app writes itself.

use crate::qr::Code;
use crate::steps::*;
use std::sync::Arc;

/// What an app gave for one input.
#[derive(Clone)]
pub enum Given {
    Image(Image),
    Number(f64),
    Vector(Vec<f64>),
    /// As people write it, without its cover in it.
    Colour(Rgba),
    Bytes(Vec<u8>),
    Words(String),
    Matrix([f64; 6]),
}
/// What an input is, and what it is if nobody says.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Usual {
    Image,
    Number(f64),
    Point(f64, f64),
    Four([f64; 4]),
    Colour(Rgba),
    Data,
    Words(&'static str),
    Matrix,
    None,
}
use Usual as U;
pub struct Kind {
    pub name: &'static str,
    pub category: &'static str,
    pub inputs: &'static [(&'static str, Usual)],
}
macro_rules! kinds {
    ($($category:literal { $($name:literal $(($key:literal $usual:expr))*;)* })*) => {
        &[$($(Kind { name: $name, category: $category, inputs: &[$(($key, $usual)),*] }),*),*]
    };
}
const BLACK: Rgba = [0.0, 0.0, 0.0, 1.0];
const WHITE: Rgba = [1.0; 4];
pub const KINDS: &[Kind] = kinds! {
    "CICategoryColorAdjustment" {
        "CIColorControls" ("inputImage" U::Image) ("inputSaturation" U::Number(1.0)) ("inputBrightness" U::Number(0.0)) ("inputContrast" U::Number(1.0));
        "CIColorMatrix" ("inputImage" U::Image) ("inputRVector" U::Four([1.0, 0.0, 0.0, 0.0])) ("inputGVector" U::Four([0.0, 1.0, 0.0, 0.0])) ("inputBVector" U::Four([0.0, 0.0, 1.0, 0.0])) ("inputAVector" U::Four([0.0, 0.0, 0.0, 1.0])) ("inputBiasVector" U::Four([0.0; 4]));
        "CIColorClamp" ("inputImage" U::Image) ("inputMinComponents" U::Four([0.0; 4])) ("inputMaxComponents" U::Four([1.0; 4]));
        "CIColorPolynomial" ("inputImage" U::Image) ("inputRedCoefficients" U::Four([0.0, 1.0, 0.0, 0.0])) ("inputGreenCoefficients" U::Four([0.0, 1.0, 0.0, 0.0])) ("inputBlueCoefficients" U::Four([0.0, 1.0, 0.0, 0.0])) ("inputAlphaCoefficients" U::Four([0.0, 1.0, 0.0, 0.0]));
        "CIExposureAdjust" ("inputImage" U::Image) ("inputEV" U::Number(0.0));
        "CIGammaAdjust" ("inputImage" U::Image) ("inputPower" U::Number(1.0));
        "CIHueAdjust" ("inputImage" U::Image) ("inputAngle" U::Number(0.0));
        "CIVibrance" ("inputImage" U::Image) ("inputAmount" U::Number(0.0));
        "CIWhitePointAdjust" ("inputImage" U::Image) ("inputColor" U::Colour(WHITE));
        "CILinearToSRGBToneCurve" ("inputImage" U::Image);
        "CISRGBToneCurveToLinear" ("inputImage" U::Image);
    }
    "CICategoryColorEffect" {
        "CIColorInvert" ("inputImage" U::Image);
        "CIColorMonochrome" ("inputImage" U::Image) ("inputColor" U::Colour([0.6, 0.45, 0.3, 1.0])) ("inputIntensity" U::Number(1.0));
        "CIColorPosterize" ("inputImage" U::Image) ("inputLevels" U::Number(6.0));
        "CIColorCube" ("inputImage" U::Image) ("inputCubeDimension" U::Number(2.0)) ("inputCubeData" U::Data);
        "CIFalseColor" ("inputImage" U::Image) ("inputColor0" U::Colour([0.3, 0.0, 0.0, 1.0])) ("inputColor1" U::Colour([1.0, 0.9, 0.8, 1.0]));
        "CIMaskToAlpha" ("inputImage" U::Image);
        "CIMaximumComponent" ("inputImage" U::Image);
        "CIMinimumComponent" ("inputImage" U::Image);
        "CIPhotoEffectMono" ("inputImage" U::Image);
        "CIPhotoEffectNoir" ("inputImage" U::Image);
        "CIPhotoEffectTonal" ("inputImage" U::Image);
        "CISepiaTone" ("inputImage" U::Image) ("inputIntensity" U::Number(1.0));
        "CIVignette" ("inputImage" U::Image) ("inputIntensity" U::Number(0.0)) ("inputRadius" U::Number(1.0));
    }
    "CICategoryBlur" {
        "CIGaussianBlur" ("inputImage" U::Image) ("inputRadius" U::Number(10.0));
        "CIBoxBlur" ("inputImage" U::Image) ("inputRadius" U::Number(10.0));
        "CIMotionBlur" ("inputImage" U::Image) ("inputRadius" U::Number(20.0)) ("inputAngle" U::Number(0.0));
        "CIMorphologyMaximum" ("inputImage" U::Image) ("inputRadius" U::Number(0.0));
        "CIMorphologyMinimum" ("inputImage" U::Image) ("inputRadius" U::Number(0.0));
        "CIMorphologyGradient" ("inputImage" U::Image) ("inputRadius" U::Number(5.0));
    }
    "CICategorySharpen" {
        "CISharpenLuminance" ("inputImage" U::Image) ("inputSharpness" U::Number(0.4)) ("inputRadius" U::Number(1.69));
        "CIUnsharpMask" ("inputImage" U::Image) ("inputRadius" U::Number(2.5)) ("inputIntensity" U::Number(0.5));
    }
    "CICategoryStylize" {
        "CIBlendWithMask" ("inputImage" U::Image) ("inputBackgroundImage" U::Image) ("inputMaskImage" U::Image);
        "CIBlendWithAlphaMask" ("inputImage" U::Image) ("inputBackgroundImage" U::Image) ("inputMaskImage" U::Image);
        "CIBloom" ("inputImage" U::Image) ("inputRadius" U::Number(10.0)) ("inputIntensity" U::Number(0.5));
        "CIConvolution3X3" ("inputImage" U::Image) ("inputWeights" U::None) ("inputBias" U::Number(0.0));
        "CIConvolution5X5" ("inputImage" U::Image) ("inputWeights" U::None) ("inputBias" U::Number(0.0));
        "CIConvolution7X7" ("inputImage" U::Image) ("inputWeights" U::None) ("inputBias" U::Number(0.0));
        "CIConvolution9Horizontal" ("inputImage" U::Image) ("inputWeights" U::None) ("inputBias" U::Number(0.0));
        "CIConvolution9Vertical" ("inputImage" U::Image) ("inputWeights" U::None) ("inputBias" U::Number(0.0));
        "CIPixellate" ("inputImage" U::Image) ("inputCenter" U::Point(150.0, 150.0)) ("inputScale" U::Number(8.0));
    }
    "CICategoryGeometryAdjustment" {
        "CIAffineTransform" ("inputImage" U::Image) ("inputTransform" U::Matrix);
        "CICrop" ("inputImage" U::Image) ("inputRectangle" U::None);
        "CILanczosScaleTransform" ("inputImage" U::Image) ("inputScale" U::Number(1.0)) ("inputAspectRatio" U::Number(1.0));
        "CIPerspectiveTransform" ("inputImage" U::Image) ("inputTopLeft" U::Point(118.0, 484.0)) ("inputTopRight" U::Point(646.0, 507.0)) ("inputBottomRight" U::Point(548.0, 140.0)) ("inputBottomLeft" U::Point(155.0, 153.0));
        "CIPerspectiveCorrection" ("inputImage" U::Image) ("inputTopLeft" U::Point(118.0, 484.0)) ("inputTopRight" U::Point(646.0, 507.0)) ("inputBottomRight" U::Point(548.0, 140.0)) ("inputBottomLeft" U::Point(155.0, 153.0));
        "CIStraightenFilter" ("inputImage" U::Image) ("inputAngle" U::Number(0.0));
    }
    "CICategoryTileEffect" {
        "CIAffineClamp" ("inputImage" U::Image) ("inputTransform" U::Matrix);
        "CIClamp" ("inputImage" U::Image) ("inputExtent" U::None);
    }
    "CICategoryReduction" {
        "CIAreaAverage" ("inputImage" U::Image) ("inputExtent" U::None);
        "CIAreaMaximum" ("inputImage" U::Image) ("inputExtent" U::None);
        "CIAreaMinimum" ("inputImage" U::Image) ("inputExtent" U::None);
    }
    "CICategoryGenerator" {
        "CIConstantColorGenerator" ("inputColor" U::Colour([1.0, 0.0, 0.0, 1.0]));
        "CICheckerboardGenerator" ("inputCenter" U::Point(150.0, 150.0)) ("inputColor0" U::Colour(WHITE)) ("inputColor1" U::Colour(BLACK)) ("inputWidth" U::Number(80.0)) ("inputSharpness" U::Number(1.0));
        "CIStripesGenerator" ("inputCenter" U::Point(150.0, 150.0)) ("inputColor0" U::Colour(WHITE)) ("inputColor1" U::Colour(BLACK)) ("inputWidth" U::Number(80.0)) ("inputSharpness" U::Number(1.0));
        "CIRoundedRectangleGenerator" ("inputExtent" U::Four([0.0, 0.0, 100.0, 100.0])) ("inputRadius" U::Number(10.0)) ("inputColor" U::Colour(WHITE));
        "CIQRCodeGenerator" ("inputMessage" U::Data) ("inputCorrectionLevel" U::Words("M"));
    }
    "CICategoryGradient" {
        "CILinearGradient" ("inputPoint0" U::Point(0.0, 0.0)) ("inputPoint1" U::Point(200.0, 200.0)) ("inputColor0" U::Colour(WHITE)) ("inputColor1" U::Colour(BLACK));
        "CISmoothLinearGradient" ("inputPoint0" U::Point(0.0, 0.0)) ("inputPoint1" U::Point(200.0, 200.0)) ("inputColor0" U::Colour(WHITE)) ("inputColor1" U::Colour(BLACK));
        "CIRadialGradient" ("inputCenter" U::Point(150.0, 150.0)) ("inputRadius0" U::Number(5.0)) ("inputRadius1" U::Number(100.0)) ("inputColor0" U::Colour(WHITE)) ("inputColor1" U::Colour(BLACK));
        "CIGaussianGradient" ("inputCenter" U::Point(150.0, 150.0)) ("inputColor0" U::Colour(WHITE)) ("inputColor1" U::Colour([0.0; 4])) ("inputRadius" U::Number(300.0));
    }
    "CICategoryCompositeOperation" {
        "CISourceOverCompositing" ("inputImage" U::Image) ("inputBackgroundImage" U::Image);
        "CISourceAtopCompositing" ("inputImage" U::Image) ("inputBackgroundImage" U::Image);
        "CISourceInCompositing" ("inputImage" U::Image) ("inputBackgroundImage" U::Image);
        "CISourceOutCompositing" ("inputImage" U::Image) ("inputBackgroundImage" U::Image);
        "CIAdditionCompositing" ("inputImage" U::Image) ("inputBackgroundImage" U::Image);
        "CIMultiplyCompositing" ("inputImage" U::Image) ("inputBackgroundImage" U::Image);
        "CIMaximumCompositing" ("inputImage" U::Image) ("inputBackgroundImage" U::Image);
        "CIMinimumCompositing" ("inputImage" U::Image) ("inputBackgroundImage" U::Image);
        "CIMultiplyBlendMode" ("inputImage" U::Image) ("inputBackgroundImage" U::Image);
        "CIScreenBlendMode" ("inputImage" U::Image) ("inputBackgroundImage" U::Image);
        "CIOverlayBlendMode" ("inputImage" U::Image) ("inputBackgroundImage" U::Image);
        "CIDarkenBlendMode" ("inputImage" U::Image) ("inputBackgroundImage" U::Image);
        "CILightenBlendMode" ("inputImage" U::Image) ("inputBackgroundImage" U::Image);
        "CIColorDodgeBlendMode" ("inputImage" U::Image) ("inputBackgroundImage" U::Image);
        "CIColorBurnBlendMode" ("inputImage" U::Image) ("inputBackgroundImage" U::Image);
        "CIHardLightBlendMode" ("inputImage" U::Image) ("inputBackgroundImage" U::Image);
        "CISoftLightBlendMode" ("inputImage" U::Image) ("inputBackgroundImage" U::Image);
        "CIDifferenceBlendMode" ("inputImage" U::Image) ("inputBackgroundImage" U::Image);
        "CIExclusionBlendMode" ("inputImage" U::Image) ("inputBackgroundImage" U::Image);
        "CISubtractBlendMode" ("inputImage" U::Image) ("inputBackgroundImage" U::Image);
        "CIDivideBlendMode" ("inputImage" U::Image) ("inputBackgroundImage" U::Image);
        "CIHueBlendMode" ("inputImage" U::Image) ("inputBackgroundImage" U::Image);
        "CISaturationBlendMode" ("inputImage" U::Image) ("inputBackgroundImage" U::Image);
        "CIColorBlendMode" ("inputImage" U::Image) ("inputBackgroundImage" U::Image);
        "CILuminosityBlendMode" ("inputImage" U::Image) ("inputBackgroundImage" U::Image);
    }
};
pub fn kind(name: &str) -> Option<&'static Kind> {
    KINDS.iter().find(|k| k.name == name)
}

// ---------------------------------------------------------------- One over another

fn over(s: Rgba, b: Rgba) -> Rgba {
    std::array::from_fn(|i| s[i] + b[i] * (1.0 - s[3]))
}
/// A way to mix two colours, where both have something; elsewhere each is as it is.
fn blended(s: Rgba, b: Rgba, f: impl Fn([f32; 3], [f32; 3]) -> [f32; 3]) -> Rgba {
    let (ps, pb) = (plain(s), plain(b));
    let m = f([ps[0], ps[1], ps[2]], [pb[0], pb[1], pb[2]]);
    let both = s[3] * b[3];
    std::array::from_fn(|i| if i == 3 { s[3] + b[3] - both } else { s[i] * (1.0 - b[3]) + b[i] * (1.0 - s[3]) + m[i] * both })
}
fn each(s: Rgba, b: Rgba, f: fn(f32, f32) -> f32) -> Rgba {
    blended(s, b, |s, b| std::array::from_fn(|i| f(s[i], b[i])))
}
fn hard(s: f32, b: f32) -> f32 {
    if s <= 0.5 { 2.0 * s * b } else { 1.0 - 2.0 * (1.0 - s) * (1.0 - b) }
}
fn soft(s: f32, b: f32) -> f32 {
    if s <= 0.5 {
        return b - (1.0 - 2.0 * s) * b * (1.0 - b);
    }
    let d = if b <= 0.25 { ((16.0 * b - 12.0) * b + 4.0) * b } else { b.sqrt() };
    b + (2.0 * s - 1.0) * (d - b)
}
fn lum(c: [f32; 3]) -> f32 {
    0.3 * c[0] + 0.59 * c[1] + 0.11 * c[2]
}
fn sat(c: [f32; 3]) -> f32 {
    c[0].max(c[1]).max(c[2]) - c[0].min(c[1]).min(c[2])
}
fn with_lum(c: [f32; 3], l: f32) -> [f32; 3] {
    let d = l - lum(c);
    let c = c.map(|v| v + d);
    let (l, n, x) = (lum(c), c[0].min(c[1]).min(c[2]), c[0].max(c[1]).max(c[2]));
    let c = if n < 0.0 { c.map(|v| l + (v - l) * l / (l - n)) } else { c };
    if x > 1.0 { c.map(|v| l + (v - l) * (1.0 - l) / (x - l)) } else { c }
}
fn with_sat(c: [f32; 3], s: f32) -> [f32; 3] {
    let (n, range) = (c[0].min(c[1]).min(c[2]), sat(c));
    if range <= 0.0 { [0.0; 3] } else { c.map(|v| (v - n) * s / range) }
}
fn mixer(name: &str) -> Option<fn(Rgba, Rgba) -> Rgba> {
    Some(match name {
        "CISourceOverCompositing" => over,
        "CISourceAtopCompositing" => |s, b| std::array::from_fn(|i| s[i] * b[3] + b[i] * (1.0 - s[3])),
        "CISourceInCompositing" => |s, b| s.map(|c| c * b[3]),
        "CISourceOutCompositing" => |s, b| s.map(|c| c * (1.0 - b[3])),
        "CIAdditionCompositing" => |s, b| std::array::from_fn(|i| if i == 3 { (s[3] + b[3]).min(1.0) } else { s[i] + b[i] }),
        "CIMultiplyCompositing" => |s, b| std::array::from_fn(|i| s[i] * b[i]),
        "CIMaximumCompositing" => |s, b| std::array::from_fn(|i| s[i].max(b[i])),
        "CIMinimumCompositing" => |s, b| std::array::from_fn(|i| s[i].min(b[i])),
        "CIMultiplyBlendMode" => |s, b| each(s, b, |s, b| s * b),
        "CIScreenBlendMode" => |s, b| each(s, b, |s, b| s + b - s * b),
        "CIOverlayBlendMode" => |s, b| each(s, b, |s, b| hard(b, s)),
        "CIDarkenBlendMode" => |s, b| each(s, b, f32::min),
        "CILightenBlendMode" => |s, b| each(s, b, f32::max),
        "CIColorDodgeBlendMode" => |s, b| each(s, b, |s, b| if b <= 0.0 { 0.0 } else if s >= 1.0 { 1.0 } else { (b / (1.0 - s)).min(1.0) }),
        "CIColorBurnBlendMode" => |s, b| each(s, b, |s, b| if b >= 1.0 { 1.0 } else if s <= 0.0 { 0.0 } else { 1.0 - ((1.0 - b) / s).min(1.0) }),
        "CIHardLightBlendMode" => |s, b| each(s, b, hard),
        "CISoftLightBlendMode" => |s, b| each(s, b, soft),
        "CIDifferenceBlendMode" => |s, b| each(s, b, |s, b| (s - b).abs()),
        "CIExclusionBlendMode" => |s, b| each(s, b, |s, b| s + b - 2.0 * s * b),
        "CISubtractBlendMode" => |s, b| each(s, b, |s, b| (b - s).max(0.0)),
        "CIDivideBlendMode" => |s, b| each(s, b, |s, b| if s <= 0.0 { 1.0 } else { (b / s).min(1.0) }),
        "CIHueBlendMode" => |s, b| blended(s, b, |s, b| with_lum(with_sat(s, sat(b)), lum(b))),
        "CISaturationBlendMode" => |s, b| blended(s, b, |s, b| with_lum(with_sat(b, sat(s)), lum(b))),
        "CIColorBlendMode" => |s, b| blended(s, b, |s, b| with_lum(s, lum(b))),
        "CILuminosityBlendMode" => |s, b| blended(s, b, |s, b| with_lum(b, lum(s))),
        _ => return None,
    })
}
pub fn over_another(top: Image, under: Image) -> Image {
    Arc::new(Step::Two(top, under, over))
}

// ---------------------------------------------------------------- The steps of each

/// The nine numbers that take the unit square to four corners: lower left, lower right, upper
/// right and upper left.
fn to_corners(p: [(f64, f64); 4]) -> [f64; 9] {
    let [(x0, y0), (x1, y1), (x2, y2), (x3, y3)] = p;
    let (dx1, dx2, sx) = (x1 - x2, x3 - x2, x0 - x1 + x2 - x3);
    let (dy1, dy2, sy) = (y1 - y2, y3 - y2, y0 - y1 + y2 - y3);
    let d = dx1 * dy2 - dx2 * dy1;
    let (g, h) = if d.abs() < 1e-12 { (0.0, 0.0) } else { ((sx * dy2 - dx2 * sy) / d, (dx1 * sy - sx * dy1) / d) };
    [x1 - x0 + g * x1, x3 - x0 + h * x3, x0, y1 - y0 + g * y1, y3 - y0 + h * y3, y0, g, h, 1.0]
}
fn turned(m: [f64; 9]) -> Option<[f64; 9]> {
    let c = |a: usize, b: usize, c: usize, d: usize| m[a] * m[d] - m[b] * m[c];
    let all = [c(4, 5, 7, 8), -c(1, 2, 7, 8), c(1, 2, 4, 5), -c(3, 5, 6, 8), c(0, 2, 6, 8), -c(0, 2, 3, 5), c(3, 4, 6, 7), -c(0, 1, 6, 7), c(0, 1, 3, 4)];
    let d = m[0] * all[0] + m[1] * all[3] + m[2] * all[6];
    (d.abs() > 1e-12).then(|| all.map(|v| v / d))
}
/// One after another: first `b`, then `a`.
fn after(a: [f64; 9], b: [f64; 9]) -> [f64; 9] {
    std::array::from_fn(|i| (0..3).map(|k| a[i / 3 * 3 + k] * b[k * 3 + i % 3]).sum())
}
fn unit(a: Area) -> [f64; 9] {
    [1.0 / a.w, 0.0, -a.x / a.w, 0.0, 1.0 / a.h, -a.y / a.h, 0.0, 0.0, 1.0]
}
fn colours(of: Image, f: impl Fn(Rgba, Work) -> Rgba + Send + Sync + 'static) -> Option<Image> {
    Some(Arc::new(Step::Colours(of, Box::new(f))))
}
/// The same for what looks at colours without their cover.
fn plainly(of: Image, f: impl Fn([f32; 3], Work) -> [f32; 3] + Send + Sync + 'static) -> Option<Image> {
    colours(of, move |c, w| {
        let p = plain(c);
        let [r, g, b] = f([p[0], p[1], p[2]], w);
        covered([r, g, b, p[3]])
    })
}
fn made(a: Area, f: impl Fn(f64, f64, Work) -> Rgba + Send + Sync + 'static) -> Option<Image> {
    Some(Arc::new(Step::Made(a, Box::new(f))))
}
fn grey(c: [f32; 3]) -> f32 {
    light([c[0], c[1], c[2], 1.0])
}

pub fn build(name: &str, get: &dyn Fn(&str) -> Option<Given>) -> Option<Image> {
    let k = kind(name)?;
    let usual = |key: &str| k.inputs.iter().find(|i| i.0 == key).map(|i| i.1);
    let image = |key: &str| match get(key) {
        Some(Given::Image(i)) => Some(i),
        _ => None,
    };
    let n = |key: &str| match (get(key), usual(key)) {
        (Some(Given::Number(n)), _) | (_, Some(U::Number(n))) => n,
        _ => 0.0,
    };
    let v = |key: &str| match (get(key), usual(key)) {
        (Some(Given::Vector(v)), _) => v,
        (_, Some(U::Four(v))) => v.to_vec(),
        (_, Some(U::Point(x, y))) => vec![x, y],
        _ => Vec::new(),
    };
    let four = |key: &str| {
        let v = v(key);
        std::array::from_fn::<f32, 4, _>(|i| v.get(i).copied().unwrap_or(0.0) as f32)
    };
    let point = |key: &str| {
        let v = v(key);
        (v.first().copied().unwrap_or(0.0), v.get(1).copied().unwrap_or(0.0))
    };
    let colour = |key: &str| match (get(key), usual(key)) {
        (Some(Given::Colour(c)), _) | (_, Some(U::Colour(c))) => c,
        _ => BLACK,
    };
    let area = |key: &str| (v(key).len() >= 4).then(|| Area::new(v(key)[0], v(key)[1], v(key)[2], v(key)[3]));
    let matrix = |key: &str| match get(key) {
        Some(Given::Matrix(m)) => m,
        _ => [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
    };

    if let Some(f) = mixer(name) {
        let (top, under) = (image("inputImage"), image("inputBackgroundImage"));
        // Without one of them there is the other.
        return match (top, under) {
            (Some(t), Some(u)) => Some(Arc::new(Step::Two(t, u, f))),
            (t, u) => t.or(u),
        };
    }
    let needs = k.inputs.first().is_some_and(|i| i.1 == U::Image);
    let i = if needs { image("inputImage")? } else { Arc::new(Step::Nothing) };
    let a = i.area();
    match name {
        "CIColorControls" => {
            let (s, b, c) = (n("inputSaturation") as f32, n("inputBrightness") as f32, n("inputContrast") as f32);
            plainly(i, move |p, _| {
                let l = grey(p);
                p.map(|v| (l + (v - l) * s + b - 0.5) * c + 0.5)
            })
        }
        "CIColorMatrix" => {
            let (r, g, b, a, bias) = (four("inputRVector"), four("inputGVector"), four("inputBVector"), four("inputAVector"), four("inputBiasVector"));
            colours(i, move |c, _| {
                let p = plain(c);
                let by = |m: [f32; 4]| (0..4).map(|k| p[k] * m[k]).sum::<f32>();
                covered([by(r) + bias[0], by(g) + bias[1], by(b) + bias[2], by(a) + bias[3]])
            })
        }
        "CIColorClamp" => {
            let (lo, hi) = (four("inputMinComponents"), four("inputMaxComponents"));
            colours(i, move |c, _| {
                let p = plain(c);
                covered(std::array::from_fn(|k| p[k].max(lo[k]).min(hi[k])))
            })
        }
        "CIColorPolynomial" => {
            let m = [four("inputRedCoefficients"), four("inputGreenCoefficients"), four("inputBlueCoefficients"), four("inputAlphaCoefficients")];
            colours(i, move |c, _| {
                let p = plain(c);
                covered(std::array::from_fn(|k| m[k][0] + p[k] * (m[k][1] + p[k] * (m[k][2] + p[k] * m[k][3]))))
            })
        }
        "CIExposureAdjust" => {
            let by = 2f32.powf(n("inputEV") as f32);
            plainly(i, move |p, _| p.map(|v| v * by))
        }
        "CIGammaAdjust" => {
            let e = n("inputPower") as f32;
            plainly(i, move |p, _| p.map(|v| v.max(0.0).powf(e)))
        }
        "CIHueAdjust" => {
            // Around the grey line, with the light of each kept.
            let (s, c) = (n("inputAngle") as f32).sin_cos();
            const W: [f32; 3] = [0.213, 0.715, 0.072];
            let m = [
                [W[0] + c * (1.0 - W[0]) - s * W[0], W[1] - c * W[1] - s * W[1], W[2] - c * W[2] + s * (1.0 - W[2])],
                [W[0] - c * W[0] + s * 0.143, W[1] + c * (1.0 - W[1]) + s * 0.140, W[2] - c * W[2] - s * 0.283],
                [W[0] - c * W[0] - s * (1.0 - W[0]), W[1] - c * W[1] + s * W[1], W[2] + c * (1.0 - W[2]) + s * W[2]],
            ];
            plainly(i, move |p, _| m.map(|r| r[0] * p[0] + r[1] * p[1] + r[2] * p[2]))
        }
        "CIVibrance" => {
            let by = n("inputAmount") as f32;
            // What has little colour gets more of it than what has much.
            plainly(i, move |p, _| {
                let (l, few) = (grey(p), 1.0 - sat(p).clamp(0.0, 1.0));
                p.map(|v| l + (v - l) * (1.0 + by * few))
            })
        }
        "CIWhitePointAdjust" => {
            let w = colour("inputColor");
            plainly(i, move |p, work| {
                let w = work.colour(w);
                [p[0] * w[0], p[1] * w[1], p[2] * w[2]]
            })
        }
        "CILinearToSRGBToneCurve" => plainly(i, |p, _| p.map(from_linear)),
        "CISRGBToneCurveToLinear" => plainly(i, |p, _| p.map(to_linear)),
        "CIColorInvert" => plainly(i, |p, _| p.map(|v| 1.0 - v)),
        "CIColorMonochrome" => {
            let (to, by) = (colour("inputColor"), n("inputIntensity") as f32);
            plainly(i, move |p, work| {
                let (l, to) = (grey(p), work.colour(to));
                std::array::from_fn(|k| p[k] + (l * to[k] - p[k]) * by)
            })
        }
        "CIColorPosterize" => {
            let most = (n("inputLevels") as f32).max(2.0) - 1.0;
            plainly(i, move |p, _| p.map(|v| (v * most).round() / most))
        }
        "CIColorCube" => {
            let Some(Given::Bytes(b)) = get("inputCubeData") else { return Some(i) };
            let side = n("inputCubeDimension") as usize;
            let all: Vec<Rgba> = b.chunks_exact(16).map(|c| std::array::from_fn(|k| f32::from_le_bytes([c[k * 4], c[k * 4 + 1], c[k * 4 + 2], c[k * 4 + 3]]))).collect();
            if side < 2 || all.len() < side * side * side {
                return None;
            }
            colours(i, move |c, _| {
                let p = plain(c);
                let at = |k: usize| {
                    let v = p[k].clamp(0.0, 1.0) * (side - 1) as f32;
                    ((v as usize).min(side - 2), v.fract() + if v as usize == side - 1 { 1.0 } else { 0.0 })
                };
                let ((r, fr), (g, fg), (b, fb)) = (at(0), at(1), at(2));
                let one = |r: usize, g: usize, b: usize| all[(b * side + g) * side + r];
                let line = |g, b| mix(one(r, g, b), one(r + 1, g, b), fr);
                let m = mix(mix(line(g, b), line(g + 1, b), fg), mix(line(g, b + 1), line(g + 1, b + 1), fg), fb);
                m.map(|v| v * p[3])
            })
        }
        "CIFalseColor" => {
            let (from, to) = (colour("inputColor0"), colour("inputColor1"));
            colours(i, move |c, work| {
                let l = light(plain(c));
                mix(work.colour(from), work.colour(to), l).map(|v| v * c[3])
            })
        }
        "CIMaskToAlpha" => colours(i, |c, _| [light(c); 4]),
        "CIMaximumComponent" => plainly(i, |p, _| [p[0].max(p[1]).max(p[2]); 3]),
        "CIMinimumComponent" => plainly(i, |p, _| [p[0].min(p[1]).min(p[2]); 3]),
        "CIPhotoEffectMono" | "CIPhotoEffectTonal" => plainly(i, |p, _| [grey(p); 3]),
        "CIPhotoEffectNoir" => plainly(i, |p, work| {
            // Darks darker and lights lighter, as the eye sees them.
            let l = if work.linear { from_linear(grey(p)) } else { grey(p) }.clamp(0.0, 1.0);
            let l = l + (l * l * (3.0 - 2.0 * l) - l) * 0.9;
            [if work.linear { to_linear(l) } else { l }; 3]
        }),
        "CISepiaTone" => {
            let by = n("inputIntensity") as f32;
            const M: [[f32; 3]; 3] = [[0.393, 0.769, 0.189], [0.349, 0.686, 0.168], [0.272, 0.534, 0.131]];
            plainly(i, move |p, _| std::array::from_fn(|k| p[k] + (M[k][0] * p[0] + M[k][1] * p[1] + M[k][2] * p[2] - p[k]) * by))
        }
        "CIVignette" => {
            let (by, r) = (n("inputIntensity"), n("inputRadius").max(0.01));
            let (cx, cy, far) = (a.x + a.w / 2.0, a.y + a.h / 2.0, a.w.hypot(a.h) / 2.0);
            let dark = made(a, move |x, y, _| {
                let d = (x - cx).hypot(y - cy) / far;
                [0.0, 0.0, 0.0, ((d / (r * 0.5 + 0.5)).powi(2) * by * 0.5).clamp(0.0, 1.0) as f32]
            })?;
            Some(Arc::new(Step::Cut(Arc::new(Step::Two(dark, i, |s, b| std::array::from_fn(|k| if k == 3 { b[3] } else { b[k] * (1.0 - s[3]) }))), a)))
        }
        "CIGaussianBlur" => {
            let s = n("inputRadius").max(0.0);
            Some(if s == 0.0 { i } else { Arc::new(Step::Blurred(i, s, s)) })
        }
        "CIBoxBlur" => Some(Arc::new(Step::Boxed(i, (n("inputRadius") / 2.0).round().max(0.0) as i32))),
        "CIMotionBlur" => {
            let (s, angle) = (n("inputRadius").max(0.0), n("inputAngle"));
            let (sin, cos) = angle.sin_cos();
            // Turned so that it goes along x, blurred, and turned back.
            let there = moved(i, [cos, -sin, sin, cos, 0.0, 0.0], false);
            Some(moved(Arc::new(Step::Blurred(there, s, 0.0)), [cos, sin, -sin, cos, 0.0, 0.0], false))
        }
        "CIMorphologyMaximum" => Some(Arc::new(Step::Spread(i, n("inputRadius").round().clamp(0.0, 100.0) as i32, true))),
        "CIMorphologyMinimum" => Some(Arc::new(Step::Spread(i, n("inputRadius").round().clamp(0.0, 100.0) as i32, false))),
        "CIMorphologyGradient" => {
            let r = n("inputRadius").round().clamp(0.0, 100.0) as i32;
            let (most, least) = (Arc::new(Step::Spread(i.clone(), r, true)), Arc::new(Step::Spread(i, r, false)));
            Some(Arc::new(Step::Two(most, least, |a, b| [a[0] - b[0], a[1] - b[1], a[2] - b[2], a[3]])))
        }
        "CISharpenLuminance" | "CIUnsharpMask" => {
            let only_light = name == "CISharpenLuminance";
            let amount = n(if only_light { "inputSharpness" } else { "inputIntensity" }) as f32;
            let r = n("inputRadius").max(0.0);
            // At the edges it is as if they went on.
            let blurred = Arc::new(Step::Blurred(Arc::new(Step::Held(i.clone(), a)), r, r));
            Some(Arc::new(Step::Sharper { of: i, blurred, amount, only_light }))
        }
        "CIBlendWithMask" | "CIBlendWithAlphaMask" => {
            let of: fn(Rgba) -> f32 = if name == "CIBlendWithMask" { light } else { |m| m[3] };
            let under = image("inputBackgroundImage").unwrap_or_else(|| Arc::new(Step::Nothing));
            Some(Arc::new(Step::Masked { over: i, under, mask: image("inputMaskImage")?, of }))
        }
        "CIBloom" => {
            let (r, by) = (n("inputRadius").max(0.0), n("inputIntensity") as f32);
            let soft = colours(Arc::new(Step::Blurred(i.clone(), r, r)), move |c, _| c.map(|v| v * by))?;
            Some(Arc::new(Step::Two(soft, i, |s, b| std::array::from_fn(|k| s[k] + b[k] - (s[k] * b[k]).max(0.0)))))
        }
        "CIConvolution3X3" | "CIConvolution5X5" | "CIConvolution7X7" | "CIConvolution9Horizontal" | "CIConvolution9Vertical" => {
            let (w, h) = match name {
                "CIConvolution3X3" => (3, 3),
                "CIConvolution5X5" => (5, 5),
                "CIConvolution7X7" => (7, 7),
                "CIConvolution9Horizontal" => (9, 1),
                _ => (1, 9),
            };
            let by: Vec<f32> = v("inputWeights").iter().map(|v| *v as f32).collect();
            if by.len() != (w * h) as usize {
                return Some(i);
            }
            Some(Arc::new(Step::Woven { of: i, w, h, by, bias: n("inputBias") as f32 }))
        }
        "CIPixellate" => Some(Arc::new(Step::Blocks { of: i, size: n("inputScale"), centre: point("inputCenter") })),
        "CIAffineTransform" => Some(moved(i, matrix("inputTransform"), false)),
        "CICrop" => Some(area("inputRectangle").map_or(i.clone(), |r| cut(i, r))),
        "CILanczosScaleTransform" => {
            let s = n("inputScale");
            Some(moved(i, [s * n("inputAspectRatio"), 0.0, 0.0, s, 0.0, 0.0], false))
        }
        "CIPerspectiveTransform" | "CIPerspectiveCorrection" => {
            let p = [point("inputBottomLeft"), point("inputBottomRight"), point("inputTopRight"), point("inputTopLeft")];
            if name == "CIPerspectiveTransform" {
                let back = turned(after(to_corners(p), unit(a)))?;
                let least = |f: fn(&(f64, f64)) -> f64| p.iter().map(f).fold(f64::INFINITY, f64::min);
                let most = |f: fn(&(f64, f64)) -> f64| p.iter().map(f).fold(f64::NEG_INFINITY, f64::max);
                let (x, y) = (least(|p| p.0), least(|p| p.1));
                return Some(Arc::new(Step::Tilted { of: i, back, area: Area::new(x, y, most(|p| p.0) - x, most(|p| p.1) - y) }));
            }
            let long = |a: (f64, f64), b: (f64, f64)| (a.0 - b.0).hypot(a.1 - b.1);
            let flat = Area::new(0.0, 0.0, long(p[0], p[1]).max(long(p[3], p[2])).round(), long(p[0], p[3]).max(long(p[1], p[2])).round());
            Some(Arc::new(Step::Tilted { of: i, back: after(to_corners(p), unit(flat)), area: flat }))
        }
        "CIStraightenFilter" => {
            // Turned around its middle, and as large as leaves no empty corner.
            let (s, c) = n("inputAngle").sin_cos();
            let (cx, cy) = (a.x + a.w / 2.0, a.y + a.h / 2.0);
            let grow = c.abs() + s.abs() * (a.h / a.w).max(a.w / a.h);
            let (s, c) = (s * grow, c * grow);
            Some(cut(moved(i, [c, s, -s, c, cx - c * cx + s * cy, cy - s * cx - c * cy], false), a))
        }
        "CIAffineClamp" => Some(moved(Arc::new(Step::Held(i, a)), matrix("inputTransform"), false)),
        "CIClamp" => Some(Arc::new(Step::Held(i, area("inputExtent").unwrap_or(a)))),
        "CIAreaAverage" => Some(Arc::new(Step::Summed(i, area("inputExtent").unwrap_or(a), Sum::Mean))),
        "CIAreaMaximum" => Some(Arc::new(Step::Summed(i, area("inputExtent").unwrap_or(a), Sum::Most))),
        "CIAreaMinimum" => Some(Arc::new(Step::Summed(i, area("inputExtent").unwrap_or(a), Sum::Least))),
        "CIConstantColorGenerator" => {
            let c = colour("inputColor");
            made(Area::EVERYWHERE, move |_, _, w| w.colour(c))
        }
        "CICheckerboardGenerator" | "CIStripesGenerator" => {
            let ((x0, y0), a, b, size) = (point("inputCenter"), colour("inputColor0"), colour("inputColor1"), n("inputWidth").max(1e-3));
            let stripes = name == "CIStripesGenerator";
            made(Area::EVERYWHERE, move |x, y, w| {
                let (i, j) = (((x - x0) / size).floor() as i64, if stripes { 0 } else { ((y - y0) / size).floor() as i64 });
                w.colour(if (i + j).rem_euclid(2) == 0 { a } else { b })
            })
        }
        "CIRoundedRectangleGenerator" => {
            let (a, r, c) = (area("inputExtent")?, n("inputRadius"), colour("inputColor"));
            let r = r.clamp(0.0, a.w.min(a.h) / 2.0);
            made(a, move |x, y, w| {
                let (dx, dy) = (((x - a.x - a.w / 2.0).abs() - a.w / 2.0 + r).max(0.0), ((y - a.y - a.h / 2.0).abs() - a.h / 2.0 + r).max(0.0));
                let in_it = (r - dx.hypot(dy) + 0.5).clamp(0.0, 1.0) as f32;
                w.colour(c).map(|v| v * if r > 0.0 { in_it } else { 1.0 })
            })
        }
        "CIQRCodeGenerator" => {
            let Some(Given::Bytes(b)) = get("inputMessage") else { return None };
            let level = match get("inputCorrectionLevel") {
                Some(Given::Words(w)) => ["L", "M", "Q", "H"].iter().position(|l| *l == w)?,
                _ => 1,
            };
            let c = Code::new(&b, level)?;
            // One light pixel on each side, as Apple's has.
            let n = c.size + 2;
            let rgba = (0..n * n).flat_map(|i| {
                let (x, y) = (i % n, i / n);
                let dark = x > 0 && y > 0 && x < n - 1 && y < n - 1 && c.dark[(y - 1) * c.size + x - 1];
                if dark { [0, 0, 0, 255] } else { [255; 4] }
            });
            Some(Arc::new(Step::Picture(Source { w: n as u32, h: n as u32, rgba: rgba.collect(), is_colour: true })))
        }
        "CILinearGradient" | "CISmoothLinearGradient" => {
            let (p, q, a, b) = (point("inputPoint0"), point("inputPoint1"), colour("inputColor0"), colour("inputColor1"));
            let (dx, dy) = (q.0 - p.0, q.1 - p.1);
            let (long, smooth) = ((dx * dx + dy * dy).max(1e-12), name == "CISmoothLinearGradient");
            made(Area::EVERYWHERE, move |x, y, w| {
                let t = (((x - p.0) * dx + (y - p.1) * dy) / long).clamp(0.0, 1.0) as f32;
                mix(w.colour(a), w.colour(b), if smooth { t * t * (3.0 - 2.0 * t) } else { t })
            })
        }
        "CIRadialGradient" => {
            let (p, r0, r1, a, b) = (point("inputCenter"), n("inputRadius0"), n("inputRadius1"), colour("inputColor0"), colour("inputColor1"));
            made(Area::EVERYWHERE, move |x, y, w| {
                let d = (x - p.0).hypot(y - p.1);
                let t = if r1 == r0 { (d > r0) as u8 as f64 } else { (d - r0) / (r1 - r0) };
                mix(w.colour(a), w.colour(b), t.clamp(0.0, 1.0) as f32)
            })
        }
        "CIGaussianGradient" => {
            let (p, r, a, b) = (point("inputCenter"), n("inputRadius").max(1e-6), colour("inputColor0"), colour("inputColor1"));
            made(Area::new(p.0 - r, p.1 - r, 2.0 * r, 2.0 * r), move |x, y, w| {
                let d = ((x - p.0).hypot(y - p.1) / r).min(1.0);
                // A bell that ends where the circle does.
                let t = ((-d * d * 4.5).exp() - (-4.5f64).exp()) / (1.0 - (-4.5f64).exp());
                mix(w.colour(b), w.colour(a), t as f32)
            })
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PLAIN: Work = Work { linear: false };
    fn flat(c: Rgba) -> Image {
        Arc::new(Step::Made(Area::new(0.0, 0.0, 8.0, 8.0), Box::new(move |_, _, w| w.colour(c))))
    }
    fn at(i: &Image, x: i32, y: i32) -> Rgba {
        i.draw(Part::new(x, y, 1, 1), PLAIN).all[0]
    }
    fn near(a: Rgba, b: Rgba) -> bool {
        a.iter().zip(b).all(|(a, b)| (a - b).abs() < 0.01)
    }
    fn run(name: &str, all: &[(&str, Given)]) -> Option<Image> {
        build(name, &|k| all.iter().find(|a| a.0 == k).map(|a| a.1.clone()))
    }
    #[test]
    fn every_filter_makes_a_picture_and_most_leave_it_as_it_is_unless_told() {
        let c = [0.2, 0.5, 0.7, 1.0];
        for k in KINDS {
            let all: Vec<(&str, Given)> = k.inputs.iter().filter_map(|i| match i.1 {
                U::Image => Some((i.0, Given::Image(flat(c)))),
                U::Data => Some((i.0, Given::Bytes(b"hello".to_vec()))),
                _ => None,
            }).collect();
            if k.name == "CIColorCube" {
                continue;
            }
            let i = run(k.name, &all).unwrap_or_else(|| panic!("{}", k.name));
            let p = at(&i, 4, 4);
            assert!(p.iter().all(|v| v.is_finite()), "{}: {p:?}", k.name);
            if ["CIColorControls", "CIColorMatrix", "CIColorClamp", "CIColorPolynomial", "CIExposureAdjust", "CIGammaAdjust", "CIHueAdjust", "CIVibrance", "CIWhitePointAdjust", "CIVignette", "CIAffineTransform", "CICrop", "CIStraightenFilter", "CIAreaAverage", "CISourceOverCompositing", "CIDarkenBlendMode", "CIHueBlendMode"].contains(&k.name) {
                let p = if k.name == "CIAreaAverage" { at(&i, 0, 0) } else { p };
                assert!(near(p, c), "{}: {p:?}", k.name);
            }
        }
        assert!(run("CINoSuch", &[]).is_none() && run("CIGaussianBlur", &[]).is_none());
    }
    #[test]
    fn colours_are_changed_as_asked() {
        let i = |c| ("inputImage", Given::Image(flat(c)));
        let c = [0.2, 0.4, 0.8, 1.0];
        let one = |name: &str, k: &'static str, v: f64| at(&run(name, &[i(c), (k, Given::Number(v))]).unwrap(), 1, 1);
        assert!(near(one("CIExposureAdjust", "inputEV", 1.0), [0.4, 0.8, 1.6, 1.0]));
        let g = one("CIColorControls", "inputSaturation", 0.0);
        assert!((g[0] - g[2]).abs() < 1e-4 && (g[0] - light(c)).abs() < 1e-4);
        assert!(near(one("CIHueAdjust", "inputAngle", std::f64::consts::TAU), c));
        assert!((light(one("CIHueAdjust", "inputAngle", 1.0)) - light(c)).abs() < 0.03);
        assert!(near(at(&run("CIColorInvert", &[i(c)]).unwrap(), 1, 1), [0.8, 0.6, 0.2, 1.0]));
        let half = [0.5, 0.0, 0.0, 0.5];
        let two = |name| at(&run(name, &[i(half), ("inputBackgroundImage", Given::Image(flat([0.0, 0.0, 1.0, 1.0])))]).unwrap(), 1, 1);
        assert!(near(two("CISourceOverCompositing"), [0.25, 0.0, 0.5, 1.0]) && near(two("CISourceOutCompositing"), [0.0; 4]));
        assert!(near(two("CIMultiplyBlendMode"), [0.0, 0.0, 0.5, 1.0]));
        // A cube that turns red and blue around.
        let cube: Vec<u8> = (0..8).flat_map(|n| [(n >> 2 & 1) as f32, (n >> 1 & 1) as f32, (n & 1) as f32, 1.0]).flat_map(f32::to_le_bytes).collect();
        let t = at(&run("CIColorCube", &[i(c), ("inputCubeDimension", Given::Number(2.0)), ("inputCubeData", Given::Bytes(cube))]).unwrap(), 1, 1);
        assert!(near(t, [0.8, 0.4, 0.2, 1.0]), "{t:?}");
    }
    #[test]
    fn a_picture_is_put_into_four_corners_and_taken_out_again() {
        let i: Image = Arc::new(Step::Made(Area::new(0.0, 0.0, 40.0, 20.0), Box::new(|x, y, _| [(x / 40.0) as f32, (y / 20.0) as f32, 0.0, 1.0])));
        let corners = [("inputBottomLeft", (10.0, 10.0)), ("inputBottomRight", (90.0, 20.0)), ("inputTopRight", (70.0, 60.0)), ("inputTopLeft", (20.0, 50.0))].map(|(k, p)| (k, Given::Vector(vec![p.0, p.1])));
        let with = |i: Image| [&[("inputImage", Given::Image(i))][..], &corners].concat();
        let t = run("CIPerspectiveTransform", &with(i)).unwrap();
        assert_eq!(t.area(), Area::new(10.0, 10.0, 80.0, 50.0));
        assert!(at(&t, 11, 58)[3] < 0.01 && at(&t, 45, 35)[3] > 0.99);
        let (low, high) = (at(&t, 12, 12), at(&t, 67, 57));
        assert!(low[0] < 0.1 && low[1] < 0.1 && high[0] > 0.8 && high[1] > 0.8, "{low:?} {high:?}");
        let back = run("CIPerspectiveCorrection", &with(t)).unwrap();
        let a = back.area();
        let m = at(&back, (a.w / 2.0) as i32, (a.h / 2.0) as i32);
        assert!((m[0] - 0.5).abs() < 0.03 && (m[1] - 0.5).abs() < 0.03, "{m:?} in {a:?}");
    }
}
