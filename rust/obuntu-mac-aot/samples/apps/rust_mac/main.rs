// ObuntuRustApp — Real Universal (aarch64-apple-darwin + x86_64-apple-darwin) Rust macOS .app
// Compiled with full Rust `std`, `-C opt-level=3 -C lto=thin`, native CPU tuning,
// linked via pure-Rust `__darwin-ld` + ObuntuMacOSX.sdk, Fat-merged & ad-hoc signed!

use std::ffi::{c_char, c_double, c_void, CString};
use std::sync::atomic::{AtomicI64, Ordering};

type Id = *mut c_void;
type Class = *mut c_void;
type Sel = *mut c_void;

#[repr(C)]
#[derive(Clone, Copy)]
struct CGPoint {
    x: c_double,
    y: c_double,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct CGSize {
    width: c_double,
    height: c_double,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct CGRect {
    origin: CGPoint,
    size: CGSize,
}

extern "C" {
    fn objc_getClass(name: *const c_char) -> Class;
    fn objc_allocateClassPair(superclass: Class, name: *const c_char, extra: usize) -> Class;
    fn objc_registerClassPair(cls: Class);
    fn class_addMethod(cls: Class, name: Sel, imp: *const c_void, types: *const c_char) -> i8;
    fn sel_registerName(name: *const c_char) -> Sel;
    fn objc_msgSend();

    fn CGContextSetRGBFillColor(c: *mut c_void, r: c_double, g: c_double, b: c_double, a: c_double);
    fn CGContextSetRGBStrokeColor(c: *mut c_void, r: c_double, g: c_double, b: c_double, a: c_double);
    fn CGContextSetLineWidth(c: *mut c_void, w: c_double);
    fn CGContextFillRect(c: *mut c_void, rect: CGRect);
    fn CGContextFillEllipseInRect(c: *mut c_void, rect: CGRect);
    fn CGContextBeginPath(c: *mut c_void);
    fn CGContextMoveToPoint(c: *mut c_void, x: c_double, y: c_double);
    fn CGContextAddLineToPoint(c: *mut c_void, x: c_double, y: c_double);
    fn CGContextStrokePath(c: *mut c_void);
}

static COMPUTE_SCORE: AtomicI64 = AtomicI64::new(0);

unsafe fn sel(name: &str) -> Sel {
    let c = CString::new(name).unwrap();
    sel_registerName(c.as_ptr())
}

unsafe fn cls(name: &str) -> Class {
    let c = CString::new(name).unwrap();
    objc_getClass(c.as_ptr())
}

unsafe fn send0(obj: Id, s: &str) -> Id {
    let f: extern "C" fn(Id, Sel) -> Id = std::mem::transmute(objc_msgSend as *const ());
    f(obj, sel(s))
}

unsafe fn send1_ptr(obj: Id, s: &str, a1: Id) -> Id {
    let f: extern "C" fn(Id, Sel, Id) -> Id = std::mem::transmute(objc_msgSend as *const ());
    f(obj, sel(s), a1)
}

unsafe fn send1_usize(obj: Id, s: &str, a1: usize) -> Id {
    let f: extern "C" fn(Id, Sel, usize) -> Id = std::mem::transmute(objc_msgSend as *const ());
    f(obj, sel(s), a1)
}

unsafe fn send1_rect(obj: Id, s: &str, r: CGRect) -> Id {
    let f: extern "C" fn(Id, Sel, CGRect) -> Id = std::mem::transmute(objc_msgSend as *const ());
    f(obj, sel(s), r)
}

unsafe fn nsstring(text: &str) -> Id {
    let c = CString::new(text).unwrap();
    let f: extern "C" fn(Id, Sel, *const c_char) -> Id =
        std::mem::transmute(objc_msgSend as *const ());
    f(cls("NSString"), sel("stringWithUTF8String:"), c.as_ptr())
}

/// Real compute kernel auto-vectorized on arm64 NEON and x86_64 AVX2/FMA.
#[inline(never)]
fn compute_native_signal(n: usize) -> Vec<f64> {
    let mut vals = Vec::with_capacity(n);
    let mut acc = 0.0f64;
    for i in 0..n {
        let t = (i as f64) * std::f64::consts::TAU / (n as f64);
        let y = 0.5 + 0.32 * (t * 2.0).sin() + 0.16 * (t * 5.0).cos();
        acc += y * (i as f64 + 1.0);
        vals.push(y.clamp(0.05, 0.98));
    }
    COMPUTE_SCORE.store(acc.round() as i64, Ordering::Relaxed);
    vals
}

extern "C" fn rust_view_draw_rect(_self: Id, _cmd: Sel, _dirty: CGRect) {
    unsafe {
        let gctx = send0(cls("NSGraphicsContext"), "currentContext");
        if gctx.is_null() {
            return;
        }
        let cg = send0(gctx, "CGContext");
        if cg.is_null() {
            return;
        }

        // Deep Rust slate background
        CGContextSetRGBFillColor(cg, 0.08, 0.09, 0.13, 1.0);
        CGContextFillRect(
            cg,
            CGRect {
                origin: CGPoint { x: 0.0, y: 0.0 },
                size: CGSize { width: 640.0, height: 420.0 },
            },
        );

        // Elevated panel
        CGContextSetRGBFillColor(cg, 0.14, 0.16, 0.22, 1.0);
        CGContextFillRect(
            cg,
            CGRect {
                origin: CGPoint { x: 24.0, y: 64.0 },
                size: CGSize { width: 592.0, height: 276.0 },
            },
        );

        // Rust copper-orange computed waveform bars
        let signal = compute_native_signal(28);
        let step = 544.0 / (signal.len() as f64);
        for (i, &val) in signal.iter().enumerate() {
            let frac = i as f64 / signal.len() as f64;
            CGContextSetRGBFillColor(cg, 0.93, 0.36 + 0.38 * frac, 0.14 + 0.22 * (1.0 - frac), 0.95);
            CGContextFillRect(
                cg,
                CGRect {
                    origin: CGPoint {
                        x: 48.0 + (i as f64) * step + 2.0,
                        y: 92.0,
                    },
                    size: CGSize {
                        width: step - 5.0,
                        height: 20.0 + val * 185.0,
                    },
                },
            );
        }

        // Crisp cyan envelope line
        CGContextSetRGBStrokeColor(cg, 0.28, 0.86, 0.98, 1.0);
        CGContextSetLineWidth(cg, 3.0);
        CGContextBeginPath(cg);
        for (i, &val) in signal.iter().enumerate() {
            let x = 48.0 + ((i as f64) + 0.5) * step;
            let y = 112.0 + val * 185.0;
            if i == 0 {
                CGContextMoveToPoint(cg, x, y);
            } else {
                CGContextAddLineToPoint(cg, x, y);
            }
        }
        CGContextStrokePath(cg);

        // Copper emblem ring
        CGContextSetRGBFillColor(cg, 0.94, 0.42, 0.18, 1.0);
        CGContextFillEllipseInRect(
            cg,
            CGRect {
                origin: CGPoint { x: 564.0, y: 356.0 },
                size: CGSize { width: 42.0, height: 42.0 },
            },
        );
        CGContextSetRGBFillColor(cg, 0.08, 0.09, 0.13, 1.0);
        CGContextFillEllipseInRect(
            cg,
            CGRect {
                origin: CGPoint { x: 575.0, y: 367.0 },
                size: CGSize { width: 20.0, height: 20.0 },
            },
        );
    }
}

fn main() {
    let arch = std::env::consts::ARCH;
    let _ = compute_native_signal(28);
    let score = COMPUTE_SCORE.load(Ordering::Relaxed);
    eprintln!("[ObuntuRustApp] running native Rust macOS binary on arch={arch} score={score}");

    unsafe {
        let pool = send0(send0(cls("NSAutoreleasePool"), "alloc"), "init");
        let app = send0(cls("NSApplication"), "sharedApplication");
        send1_usize(app, "setActivationPolicy:", 0);

        // Dynamically register RustCanvasView : NSView
        let view_cls_name = CString::new("RustCanvasView").unwrap();
        let rust_view_cls = objc_allocateClassPair(cls("NSView"), view_cls_name.as_ptr(), 0);
        let enc = CString::new("v@:{CGRect={CGPoint=dd}{CGSize=dd}}").unwrap();
        class_addMethod(
            rust_view_cls,
            sel("drawRect:"),
            rust_view_draw_rect as *const c_void,
            enc.as_ptr(),
        );
        objc_registerClassPair(rust_view_cls);

        let rect = CGRect {
            origin: CGPoint { x: 0.0, y: 0.0 },
            size: CGSize {
                width: 640.0,
                height: 420.0,
            },
        };

        let win_alloc = send0(cls("NSWindow"), "alloc");
        let init_win: extern "C" fn(Id, Sel, CGRect, usize, usize, i8) -> Id =
            std::mem::transmute(objc_msgSend as *const ());
        let win = init_win(win_alloc, sel("initWithContentRect:styleMask:backing:defer:"), rect, 15, 2, 0);

        let title = format!("Obuntu Rust macOS App ({arch})");
        send1_ptr(win, "setTitle:", nsstring(&title));
        send0(win, "center");

        let canvas = send1_rect(send0(rust_view_cls, "alloc"), "initWithFrame:", rect);

        // Native AppKit headline label
        let header_text = format!("Rust std Native macOS App  |  Target: {arch}  |  DSP Score: {score}");
        let label = send1_ptr(cls("NSTextField"), "labelWithString:", nsstring(&header_text));
        send1_rect(
            label,
            "setFrame:",
            CGRect {
                origin: CGPoint { x: 24.0, y: 362.0 },
                size: CGSize { width: 520.0, height: 28.0 },
            },
        );
        let white = send0(cls("NSColor"), "whiteColor");
        send1_ptr(label, "setTextColor:", white);
        send1_ptr(canvas, "addSubview:", label);

        // Footer label
        let footer = send1_ptr(
            cls("NSTextField"),
            "labelWithString:",
            nsstring("Compiled Apple-Free: rustc + __darwin-ld + pure-Rust lipo + SHA-256 ad-hoc LC_CODE_SIGNATURE"),
        );
        send1_rect(
            footer,
            "setFrame:",
            CGRect {
                origin: CGPoint { x: 24.0, y: 20.0 },
                size: CGSize { width: 592.0, height: 24.0 },
            },
        );
        send1_ptr(footer, "setTextColor:", white);
        send1_ptr(canvas, "addSubview:", footer);

        send1_ptr(win, "setContentView:", canvas);
        send1_ptr(win, "makeKeyAndOrderFront:", std::ptr::null_mut());

        send0(app, "run");
        send0(pool, "drain");
    }
}
