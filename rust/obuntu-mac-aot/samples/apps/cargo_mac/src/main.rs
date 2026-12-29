//! ObuntuCargoApp — Multi-file Cargo project cross-built to Universal (arm64 + x86_64) macOS .app!

mod compute;

use std::ffi::{c_char, c_double, c_void, CString};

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
    fn CGContextFillRect(c: *mut c_void, rect: CGRect);
}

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

extern "C" fn cargo_view_draw_rect(_self: Id, _cmd: Sel, _dirty: CGRect) {
    unsafe {
        let gctx = send0(cls("NSGraphicsContext"), "currentContext");
        if gctx.is_null() {
            return;
        }
        let cg = send0(gctx, "CGContext");
        if cg.is_null() {
            return;
        }
        CGContextSetRGBFillColor(cg, 0.05, 0.10, 0.14, 1.0);
        CGContextFillRect(
            cg,
            CGRect {
                origin: CGPoint { x: 0.0, y: 0.0 },
                size: CGSize { width: 600.0, height: 380.0 },
            },
        );
        let (bars, _) = compute::harmonic_bars(24);
        let step = 536.0 / (bars.len() as f64);
        for (i, &v) in bars.iter().enumerate() {
            let f = i as f64 / bars.len() as f64;
            CGContextSetRGBFillColor(cg, 0.12 + 0.32 * f, 0.78 - 0.18 * f, 0.96 - 0.35 * f, 1.0);
            CGContextFillRect(
                cg,
                CGRect {
                    origin: CGPoint { x: 32.0 + (i as f64) * step + 2.0, y: 56.0 },
                    size: CGSize { width: step - 4.0, height: 24.0 + v * 220.0 },
                },
            );
        }
    }
}

fn main() {
    let arch = std::env::consts::ARCH;
    let (_, checksum) = compute::harmonic_bars(24);
    eprintln!("[ObuntuCargoApp] Cargo multi-file macOS app arch={arch} checksum={checksum}");

    unsafe {
        let pool = send0(send0(cls("NSAutoreleasePool"), "alloc"), "init");
        let app = send0(cls("NSApplication"), "sharedApplication");
        let set_pol: extern "C" fn(Id, Sel, usize) -> Id = std::mem::transmute(objc_msgSend as *const ());
        set_pol(app, sel("setActivationPolicy:"), 0);

        let cname = CString::new("CargoCanvasView").unwrap();
        let vcls = objc_allocateClassPair(cls("NSView"), cname.as_ptr(), 0);
        let enc = CString::new("v@:{CGRect={CGPoint=dd}{CGSize=dd}}").unwrap();
        class_addMethod(vcls, sel("drawRect:"), cargo_view_draw_rect as *const c_void, enc.as_ptr());
        objc_registerClassPair(vcls);

        let rect = CGRect {
            origin: CGPoint { x: 0.0, y: 0.0 },
            size: CGSize { width: 600.0, height: 380.0 },
        };
        let init_win: extern "C" fn(Id, Sel, CGRect, usize, usize, i8) -> Id =
            std::mem::transmute(objc_msgSend as *const ());
        let win = init_win(
            send0(cls("NSWindow"), "alloc"),
            sel("initWithContentRect:styleMask:backing:defer:"),
            rect,
            15,
            2,
            0,
        );
        send1_ptr(win, "setTitle:", nsstring(&format!("Obuntu Cargo App ({arch})")));
        send0(win, "center");

        let view = send1_rect(send0(vcls, "alloc"), "initWithFrame:", rect);
        let label = send1_ptr(
            cls("NSTextField"),
            "labelWithString:",
            nsstring(&format!("Cargo Universal macOS App | arch={arch} | checksum={checksum}")),
        );
        send1_rect(
            label,
            "setFrame:",
            CGRect {
                origin: CGPoint { x: 24.0, y: 332.0 },
                size: CGSize { width: 550.0, height: 28.0 },
            },
        );
        send1_ptr(label, "setTextColor:", send0(cls("NSColor"), "whiteColor"));
        send1_ptr(view, "addSubview:", label);

        send1_ptr(win, "setContentView:", view);
        send1_ptr(win, "makeKeyAndOrderFront:", std::ptr::null_mut());
        send0(app, "run");
        send0(pool, "drain");
    }
}
