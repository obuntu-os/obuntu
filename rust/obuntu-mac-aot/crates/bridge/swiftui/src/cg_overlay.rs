//! What CoreGraphics is called in Swift where that is more than its C functions: paths that are
//! added to through a transform, and glyphs and fills of a context.

use obuntu_abi_swift::rt::rd64;
use obuntu_abi_swift::swiftcc::SwiftFrame;
use obuntu_abi_swift::tuple_meta::host_enum_metadata;
use obuntu_bridge_cg::{cg_drawing, cg_path, patterns, CGAffineTransform, CGPoint};
use std::ffi::c_void;
use std::sync::OnceLock;

/// A transform is more than fits in registers, and is passed by its address.
fn transform(f: &SwiftFrame, i: usize) -> *const CGAffineTransform {
    f.arg(i) as *const CGAffineTransform
}
fn own(f: &SwiftFrame) -> *mut c_void {
    f.self_ as *mut c_void
}
extern "C" fn move_to(f: &mut SwiftFrame) {
    cg_path::cg_path_move_to_point(own(f), transform(f, 0), f.f64_arg(0), f.f64_arg(1));
}
extern "C" fn line_to(f: &mut SwiftFrame) {
    cg_path::cg_path_add_line_to_point(own(f), transform(f, 0), f.f64_arg(0), f.f64_arg(1));
}
/// `addCurve(to:control1:control2:transform:)`: the end comes first.
extern "C" fn curve_to(f: &mut SwiftFrame) {
    let n = |i| f.f64_arg(i);
    cg_path::cg_path_add_curve_to_point(own(f), transform(f, 0), n(2), n(3), n(4), n(5), n(0), n(1));
}
extern "C" fn quad_to(f: &mut SwiftFrame) {
    let n = |i| f.f64_arg(i);
    cg_path::cg_path_add_quad_curve_to_point(own(f), transform(f, 0), n(2), n(3), n(0), n(1));
}
extern "C" fn arc(f: &mut SwiftFrame) {
    let n = |i| f.f64_arg(i);
    patterns::path_add_arc(own(f), transform(f, 1), n(0), n(1), n(2), n(3), n(4), f.arg(0) & 1 != 0);
}
extern "C" fn lines(f: &mut SwiftFrame) {
    let points = array::<CGPoint>(f.arg(0));
    for (i, p) in points.iter().enumerate() {
        let add = if i == 0 { cg_path::cg_path_move_to_point } else { cg_path::cg_path_add_line_to_point };
        add(own(f), transform(f, 1), p.x, p.y);
    }
}
extern "C" fn path(f: &mut SwiftFrame) {
    cg_drawing::cg_path_add_path(own(f), transform(f, 1), f.arg(0) as *const c_void);
}
/// `copy(strokingWithWidth:lineCap:lineJoin:miterLimit:transform:)`.
extern "C" fn stroked(f: &mut SwiftFrame) {
    let p = cg_drawing::cg_path_create_copy_by_stroking_path(own(f), transform(f, 2), f.f64_arg(0), f.arg(0) as i32, f.arg(1) as i32, f.f64_arg(1));
    f.ret1(p as u64);
}
/// What is in a Swift array: its count, then after its head the elements.
fn array<'a, T>(a: u64) -> &'a [T] {
    // SAFETY: an array of the caller's, of this type.
    unsafe { std::slice::from_raw_parts((a + 32) as *const T, rd64(a + 16) as usize) }
}
extern "C" fn glyphs(f: &mut SwiftFrame) {
    let (glyphs, places) = (array::<u16>(f.arg(0)), array::<CGPoint>(f.arg(1)));
    cg_drawing::cg_context_show_glyphs_at_positions(own(f), glyphs.as_ptr(), places.as_ptr(), glyphs.len().min(places.len()));
}
static WINDING: u32 = 0;
static EVEN_ODD: u32 = 1;
extern "C" fn fill(f: &mut SwiftFrame) {
    // SAFETY: the rule, by its address.
    let rule = unsafe { *(f.arg(0) as *const u8) } as u32;
    if rule == EVEN_ODD { cg_drawing::cg_context_eo_fill_path(own(f)) } else { obuntu_bridge_cg::cg_context_fill_path(own(f)) }
}
fn fill_rule() -> u64 {
    static M: OnceLock<u64> = OnceLock::new();
    *M.get_or_init(|| {
        let desc = obuntu_abi_swift::metadata::alloc_nominal_descriptor(0x52, "CGPathFillRule") as *const c_void;
        host_enum_metadata(desc, &[], &[], 2) as u64
    })
}
extern "C" fn fill_rule_type(f: &mut SwiftFrame) {
    f.ret2(fill_rule(), 0);
}

crate::swift_fns! {
    "_$sSo16CGMutablePathRefa12CoreGraphicsE4move2to9transformySo7CGPointV_So17CGAffineTransformVtF" => obuntu_cgo_move: move_to,
    "_$sSo16CGMutablePathRefa12CoreGraphicsE7addLine2to9transformySo7CGPointV_So17CGAffineTransformVtF" => obuntu_cgo_line: line_to,
    "_$sSo16CGMutablePathRefa12CoreGraphicsE8addCurve2to8control18control29transformySo7CGPointV_A2JSo17CGAffineTransformVtF" => obuntu_cgo_curve: curve_to,
    "_$sSo16CGMutablePathRefa12CoreGraphicsE12addQuadCurve2to7control9transformySo7CGPointV_AISo17CGAffineTransformVtF" => obuntu_cgo_quad: quad_to,
    "_$sSo16CGMutablePathRefa12CoreGraphicsE6addArc6center6radius10startAngle03endK09clockwise9transformySo7CGPointV_AC7CGFloatVA2NSbSo17CGAffineTransformVtF" => obuntu_cgo_arc: arc,
    "_$sSo16CGMutablePathRefa12CoreGraphicsE8addLines7between9transformySaySo7CGPointVG_So17CGAffineTransformVtF" => obuntu_cgo_lines: lines,
    "_$sSo16CGMutablePathRefa12CoreGraphicsE03addB0_9transformySo06CGPathC0a_So17CGAffineTransformVtF" => obuntu_cgo_path: path,
    "_$sSo9CGPathRefa12CoreGraphicsE4copy17strokingWithWidth7lineCap0I4Join10miterLimit9transformAbC7CGFloatV_So06CGLineJ0VSo0pK0VAKSo17CGAffineTransformVtF" => obuntu_cgo_stroked: stroked,
    "_$sSo12CGContextRefa12CoreGraphicsE10showGlyphs_2atySays6UInt16VG_SaySo7CGPointVGtF" => obuntu_cgo_glyphs: glyphs,
    "_$sSo12CGContextRefa12CoreGraphicsE8fillPath5usingyAC14CGPathFillRuleO_tF" => obuntu_cgo_fill: fill,
    "_$s12CoreGraphics14CGPathFillRuleOMa" => obuntu_cgo_fill_rule: fill_rule_type,
}
pub fn register(syms: &mut std::collections::HashMap<&'static str, usize>) {
    register_swift_fns(syms);
    syms.insert("_$s12CoreGraphics14CGPathFillRuleO7windingyA2CmFWC", &raw const WINDING as usize);
    syms.insert("_$s12CoreGraphics14CGPathFillRuleO7evenOddyA2CmFWC", &raw const EVEN_ODD as usize);
}

#[cfg(test)]
mod tests {
    use super::*;
    use obuntu_abi_swift::swiftcc::{swift_call, SwiftCall};

    #[test]
    fn a_path_is_added_to_through_a_transform_and_stroked() {
        let mut syms = std::collections::HashMap::new();
        register(&mut syms);
        let p = cg_path::cg_path_create_mutable();
        let double = CGAffineTransform { a: 2.0, b: 0.0, c: 0.0, d: 2.0, tx: 1.0, ty: 0.0 };
        let call = |name: &str, fps: [f64; 2], ints: [u64; 6]| {
            let mut c = SwiftCall { func: syms[name] as u64, self_: p as u64, ints, ..Default::default() };
            c.fps[..2].copy_from_slice(&fps);
            swift_call(&c).ints[0]
        };
        let m = &double as *const _ as u64;
        call("_$sSo16CGMutablePathRefa12CoreGraphicsE4move2to9transformySo7CGPointV_So17CGAffineTransformVtF", [0.0, 5.0], [m, 0, 0, 0, 0, 0]);
        call("_$sSo16CGMutablePathRefa12CoreGraphicsE7addLine2to9transformySo7CGPointV_So17CGAffineTransformVtF", [10.0, 5.0], [m, 0, 0, 0, 0, 0]);
        let bounds = |p: *const c_void| {
            let b = cg_path::cg_path_get_bounding_box(p);
            (b.origin.x, b.origin.y, b.size.width, b.size.height)
        };
        assert_eq!(bounds(p), (1.0, 10.0, 20.0, 0.0));
        let same = CGAffineTransform::IDENTITY;
        let wide = call("_$sSo9CGPathRefa12CoreGraphicsE4copy17strokingWithWidth7lineCap0I4Join10miterLimit9transformAbC7CGFloatV_So06CGLineJ0VSo0pK0VAKSo17CGAffineTransformVtF", [4.0, 10.0], [0, 0, &same as *const _ as u64, 0, 0, 0]);
        assert_eq!(bounds(wide as *const c_void), (1.0, 8.0, 20.0, 4.0));
    }
}
