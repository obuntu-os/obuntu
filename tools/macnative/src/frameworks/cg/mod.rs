//! CoreGraphics. `resolve` takes the Mach-O symbol name, leading underscore included.
#![allow(non_snake_case, unused_imports, dead_code)]

pub(crate) mod color;
pub(crate) mod context;
pub(crate) mod display;
pub(crate) mod font;
pub(crate) mod geom;
pub(crate) mod image;
pub(crate) mod native;
pub(crate) mod obj;
pub(crate) mod path;
pub(crate) mod raster;

pub fn resolve(name: &str) -> Option<u64> {
    let n = name.strip_prefix('_').unwrap_or(name);
    geom::lookup(n)
        .or_else(|| color::lookup(n))
        .or_else(|| path::lookup(n))
        .or_else(|| image::lookup(n))
        .or_else(|| font::lookup(n))
        .or_else(|| context::lookup(n))
        .or_else(|| display::lookup(n))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frameworks::corefoundation::cf::{self, string};

    fn rgba_ctx(w: usize, h: usize) -> *mut std::ffi::c_void {
        let cs = unsafe { color::CGColorSpaceCreateDeviceRGB() };
        let ctx = unsafe { context::CGBitmapContextCreate(std::ptr::null_mut(), w, h, 8, w * 4, cs, 1) };
        cf::release(cs);
        ctx as *mut std::ffi::c_void
    }

    #[test]
    fn fill_rect_covers_bottom_origin() {
        let ctx = rgba_ctx(16, 16);
        unsafe { context::CGContextSetRGBFillColor(ctx, 1.0, 0.0, 0.0, 1.0) };
        unsafe {
            context::CGContextFillRect(
                ctx,
                geom::CGRect {
                    origin: geom::CGPoint { x: 0.0, y: 0.0 },
                    size: geom::CGSize { width: 16.0, height: 16.0 },
                },
            )
        };
        let px = context::pixel(ctx, 8, 8);
        assert!(px[0] > 250 && px[1] < 5 && px[2] < 5 && px[3] > 250, "{px:?}");
        // bottom-left user origin: a 4px square at (0,0) lands on the bottom rows
        unsafe { context::CGContextSetRGBFillColor(ctx, 0.0, 0.0, 1.0, 1.0) };
        unsafe {
            context::CGContextFillRect(
                ctx,
                geom::CGRect {
                    origin: geom::CGPoint { x: 0.0, y: 0.0 },
                    size: geom::CGSize { width: 4.0, height: 4.0 },
                },
            )
        };
        let bottom = context::pixel(ctx, 1, 15);
        let top = context::pixel(ctx, 1, 1);
        assert!(bottom[2] > 250, "bottom {bottom:?}");
        assert!(top[0] > 250 && top[2] < 5, "top stayed red {top:?}");
        cf::release(ctx);
    }

    #[test]
    fn even_odd_hole_and_antialias() {
        let ctx = rgba_ctx(32, 32);
        unsafe { context::CGContextSetRGBFillColor(ctx, 0.0, 0.8, 0.0, 1.0) };
        unsafe { context::CGContextAddRect(ctx, geom::CGRect { origin: geom::CGPoint { x: 2.0, y: 2.0 }, size: geom::CGSize { width: 28.0, height: 28.0 } }) };
        unsafe { context::CGContextAddRect(ctx, geom::CGRect { origin: geom::CGPoint { x: 10.0, y: 10.0 }, size: geom::CGSize { width: 12.0, height: 12.0 } }) };
        unsafe { context::CGContextEOFillPath(ctx) };
        let edge = context::pixel(ctx, 4, 16);
        let hole = context::pixel(ctx, 16, 16);
        assert!(edge[1] > 200, "ring {edge:?}");
        assert!(hole[3] < 10, "hole {hole:?}");

        let ctx2 = rgba_ctx(20, 20);
        unsafe { context::CGContextSetRGBFillColor(ctx2, 0.0, 0.0, 0.0, 1.0) };
        unsafe {
            context::CGContextFillRect(
                ctx2,
                geom::CGRect { origin: geom::CGPoint { x: 0.5, y: 0.5 }, size: geom::CGSize { width: 10.0, height: 10.0 } },
            )
        };
        let mut partial = false;
        for y in 0..20 {
            for x in 0..20 {
                let a = context::pixel(ctx2, x, y)[3];
                if a > 10 && a < 245 {
                    partial = true;
                }
            }
        }
        assert!(partial, "expected an antialiased edge");
        cf::release(ctx);
        cf::release(ctx2);
    }

    #[test]
    fn clip_and_gradient_and_png() {
        let ctx = rgba_ctx(16, 16);
        unsafe {
            context::CGContextClipToRect(
                ctx,
                geom::CGRect { origin: geom::CGPoint { x: 0.0, y: 0.0 }, size: geom::CGSize { width: 8.0, height: 16.0 } },
            )
        };
        unsafe { context::CGContextSetRGBFillColor(ctx, 1.0, 0.0, 0.0, 1.0) };
        unsafe {
            context::CGContextFillRect(
                ctx,
                geom::CGRect { origin: geom::CGPoint { x: 0.0, y: 0.0 }, size: geom::CGSize { width: 16.0, height: 16.0 } },
            )
        };
        assert!(context::pixel(ctx, 2, 8)[0] > 200);
        assert!(context::pixel(ctx, 12, 8)[3] < 10);
        cf::release(ctx);

        let cs = unsafe { color::CGColorSpaceCreateDeviceRGB() };
        let comps = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0, 1.0, 1.0];
        let locs = [0.0, 1.0];
        let g = unsafe { context::CGGradientCreateWithColorComponents(cs, comps.as_ptr(), locs.as_ptr(), 2) };
        let ctx = unsafe { context::CGBitmapContextCreate(std::ptr::null_mut(), 8, 8, 8, 32, cs, 1) };
        unsafe {
            context::CGContextDrawLinearGradient(
                ctx,
                g,
                geom::CGPoint { x: 0.0, y: 4.0 },
                geom::CGPoint { x: 8.0, y: 4.0 },
                3,
            )
        };
        let left = context::pixel(ctx, 0, 4);
        let right = context::pixel(ctx, 7, 4);
        assert!(left[0] > right[0], "left {left:?} right {right:?}");
        assert!(right[2] > left[2], "left {left:?} right {right:?}");
        cf::release(g);
        cf::release(ctx);

        let mut rgba = vec![0u8; 4 * 4];
        for px in rgba.chunks_exact_mut(4) {
            px.copy_from_slice(&[255, 0, 0, 255]);
        }
        let png = image::encode_png(2, 2, &rgba).expect("png encode");
        assert!(png.starts_with(&[0x89, b'P', b'N', b'G']));
        let data = cf::data::create_bytes(&png);
        let src = unsafe { image::CGImageSourceCreateWithData(data, std::ptr::null()) };
        assert_eq!(unsafe { image::CGImageSourceGetCount(src) }, 1);
        let img = unsafe { image::CGImageSourceCreateImageAtIndex(src, 0, std::ptr::null()) };
        assert_eq!(unsafe { image::CGImageGetWidth(img) }, 2);
        let px = image::image_body(img).unwrap().rgba[0];
        assert_eq!(px, 255);
        cf::release(img);
        cf::release(src);
        cf::release(data);
        cf::release(cs);
    }

    #[test]
    fn path_contains_and_display_privacy() {
        let p = unsafe {
            path::CGPathCreateWithEllipseInRect(
                geom::CGRect { origin: geom::CGPoint { x: 0.0, y: 0.0 }, size: geom::CGSize { width: 10.0, height: 10.0 } },
                std::ptr::null(),
            )
        };
        assert!(unsafe { path::CGPathContainsPoint(p, std::ptr::null(), geom::CGPoint { x: 5.0, y: 5.0 }, false) });
        assert!(!unsafe { path::CGPathContainsPoint(p, std::ptr::null(), geom::CGPoint { x: 20.0, y: 20.0 }, false) });
        let b = unsafe { path::CGPathGetPathBoundingBox(p) };
        assert!(b.size.width > 9.0 && b.size.width < 11.0);
        cf::release(p);
        let expected_screen = {
            use crate::frameworks::avfoundation::privacy::{self, Kind};
            privacy::status(Kind::Screen) == privacy::AUTHORIZED
        };
        assert_eq!(unsafe { display::CGPreflightScreenCaptureAccess() }, expected_screen);
        assert_eq!(unsafe { display::CGRequestScreenCaptureAccess() }, expected_screen);
        assert!(unsafe { display::CGDisplayPixelsWide(display::CGMainDisplayID()) } >= 640);
        let info = unsafe { display::CGWindowListCopyWindowInfo(0, 0) };
        assert!(cf::array::values(info).unwrap().is_empty());
        cf::release(info);
        assert!(resolve("_CGRectZero").is_some());
        assert!(resolve("_kCTFontAttributeName").is_none());
        assert!(crate::frameworks::resolve("_kCTFontAttributeName").is_some());
        let _ = string::from_str;
    }

    #[test]
    fn symbols_cover_imported_set() {
        let need = [
            "_CGBitmapContextCreate",
            "_CGContextFillRect",
            "_CGContextDrawImage",
            "_CGColorCreate",
            "_CGColorSpaceCreateWithName",
            "_CGPathAddEllipseInRect",
            "_CGImageSourceCreateWithData",
            "_CGImageDestinationFinalize",
            "_CGMainDisplayID",
            "_CGDisplayModeGetRefreshRate",
            "_CGEventGetLocation",
            "_CGWindowListCopyWindowInfo",
            "_CGPreflightScreenCaptureAccess",
            "_CTFontCreateWithName",
            "_CTFontGetGlyphsForCharacters",
            "_CTLineDraw",
            "_CTFramesetterCreateWithAttributedString",
            "_CFAttributedStringCreate",
            "_kCGColorSpaceSRGB",
            "_kCGColorSpaceDisplayP3",
            "_kCTForegroundColorAttributeName",
            "_UTTypePNG",
        ];
        for s in need {
            assert!(crate::frameworks::resolve(s).is_some(), "missing {s}");
        }
    }
}
