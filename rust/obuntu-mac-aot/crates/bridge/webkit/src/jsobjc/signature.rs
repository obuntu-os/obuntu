//! Calling Objective-C methods and blocks from JavaScript by their type encoding.

use super::convert;
use crate::jsc::api::*;
use crate::jsc::engine::*;
use crate::objc::*;
use obuntu_abi_darwin::guest_call::{call_c_with_rect, GuestRect};
use obuntu_abi_swift::swiftcc::{swift_call, SwiftCall};
use std::ffi::{c_void, CStr};

#[derive(Clone, PartialEq, Debug)]
pub enum Ty {
    Void,
    Bool,
    Int { bits: u8, signed: bool },
    Float,
    Double,
    /// An object, with its class when the encoding names one.
    Object(Option<String>),
    Block,
    /// `CGPoint`, `CGSize`, `NSRange`, `CGRect`, which JavaScript sees as plain objects.
    Point,
    Size,
    Range,
    Rect,
}

#[derive(Clone, Debug)]
pub struct Signature {
    pub ret: Ty,
    /// Without the leading `self, _cmd` (methods) or block pointer (blocks).
    pub args: Vec<Ty>,
}

/// Parses `@encode` strings such as `v24@0:8@"NSString"16`. `None` when a type has no
/// JavaScript counterpart (pointers, selectors, other structures). `hidden` counts the leading
/// arguments JavaScript does not supply.
fn parse_types(s: &str, hidden: usize) -> Option<Vec<Ty>> {
    let b = s.as_bytes();
    let mut i = 0;
    let mut out = Vec::new();
    while i < b.len() {
        if matches!(b[i], b'r' | b'n' | b'N' | b'o' | b'O' | b'R' | b'V' | b'0'..=b'9' | b'-' | b'+') {
            i += 1;
            continue;
        }
        let start = i;
        i += 1;
        let int = |bits, signed| Ty::Int { bits, signed };
        out.push(match b[start] {
            b'v' => Ty::Void,
            b'B' => Ty::Bool,
            b'c' => int(8, true),
            b'C' => int(8, false),
            b's' => int(16, true),
            b'S' => int(16, false),
            b'i' | b'l' => int(32, true),
            b'I' | b'L' => int(32, false),
            b'q' => int(64, true),
            b'Q' => int(64, false),
            b'f' => Ty::Float,
            b'd' => Ty::Double,
            b'@' if b.get(i) == Some(&b'?') => {
                i += 1;
                if b.get(i) == Some(&b'<') {
                    i = matching(b, i, b'<', b'>')?;
                }
                Ty::Block
            }
            b'@' if b.get(i) == Some(&b'"') => {
                let end = i + 1 + b[i + 1..].iter().position(|&c| c == b'"')?;
                let name = &s[i + 1..end];
                i = end + 1;
                // `"<Protocol>"` names no class.
                Ty::Object(name.split('<').next().filter(|n| !n.is_empty()).map(str::to_owned))
            }
            b'@' => Ty::Object(None),
            b'#' | b':' if (1..=hidden).contains(&out.len()) => Ty::Object(None), // self or _cmd, dropped below
            b'{' => {
                i = matching(b, start, b'{', b'}')?;
                match s[start + 1..i].split('=').next()? {
                    "CGPoint" | "_NSPoint" | "NSPoint" => Ty::Point,
                    "CGSize" | "_NSSize" | "NSSize" => Ty::Size,
                    "_NSRange" | "NSRange" => Ty::Range,
                    "CGRect" | "_NSRect" | "NSRect" => Ty::Rect,
                    _ => return None,
                }
            }
            _ => return None,
        });
    }
    Some(out)
}

/// The index after the bracket that closes the one at `at`.
fn matching(b: &[u8], at: usize, open: u8, close: u8) -> Option<usize> {
    let mut depth = 0;
    for (i, &c) in b.iter().enumerate().skip(at) {
        if c == open {
            depth += 1;
        } else if c == close {
            depth -= 1;
            if depth == 0 {
                return Some(i + 1);
            }
        }
    }
    None
}

impl Signature {
    fn new(types: &str, hidden: usize) -> Option<Signature> {
        let mut t = parse_types(types, hidden)?;
        if t.len() < 1 + hidden {
            return None;
        }
        let args = t.split_off(1 + hidden);
        // JavaScript values do not convert to blocks.
        (!args.iter().any(|a| matches!(a, Ty::Block | Ty::Void))).then(|| Signature { ret: t.swap_remove(0), args })
    }

    pub fn of_method(types: &str) -> Option<Signature> {
        Signature::new(types, 2)
    }

    /// The signature the compiler stored in a block (`BLOCK_HAS_SIGNATURE`).
    pub fn of_block(block: Id) -> Option<Signature> {
        const HAS_COPY_DISPOSE: i32 = 1 << 25;
        const HAS_SIGNATURE: i32 = 1 << 30;
        let b = unsafe { &*(block as *const obuntu_abi_objc::blocks::BlockLiteral) };
        let flags = b.flags.load(std::sync::atomic::Ordering::Relaxed);
        if flags & HAS_SIGNATURE == 0 || b.descriptor.is_null() {
            return None;
        }
        let at = if flags & HAS_COPY_DISPOSE != 0 { 4 } else { 2 };
        let s = unsafe { *(b.descriptor as *const *const std::ffi::c_char).add(at) };
        if s.is_null() {
            return None;
        }
        Signature::new(unsafe { CStr::from_ptr(s) }.to_str().ok()?, 1)
    }
}

/// The registers of a call. Both architectures number integer and floating-point arguments
/// separately; a `CGRect` is four doubles on Apple chips and memory on Intel.
#[derive(Default)]
struct Registers {
    ints: Vec<u64>,
    fps: Vec<f64>,
    rect: Option<GuestRect>,
}

/// Calls `f(hidden..., args...)` with JavaScript arguments converted to the declared types and
/// gives back the result as a JavaScript value. Missing arguments are `undefined`.
pub unsafe fn invoke(context: Id, c: *mut Ctx, f: *const c_void, hidden: &[u64], sig: &Signature, args: &[Ref], exc: *mut Ref) -> Ref {
    let mut r = Registers { ints: hidden.to_vec(), ..Default::default() };
    for (i, ty) in sig.args.iter().enumerate() {
        let v = args.get(i).copied().unwrap_or(REF_UNDEFINED);
        if let Err(e) = unsafe { push_argument(context, c, &mut r, ty, v) } {
            unsafe { *exc = e };
            return 0;
        }
    }
    let rect_fits = r.rect.is_none() || (r.fps.is_empty() && r.ints.len() <= 2 && !returns_floats(&sig.ret));
    if r.ints.len() > 6 || r.fps.len() > 4 || !rect_fits || sig.ret == Ty::Rect {
        unsafe { *exc = type_error(c, "Objective-C method has more arguments than can be passed from JavaScript") };
        return 0;
    }
    let (ints, fps) = match r.rect {
        Some(rect) => ([call_c_with_rect(f as usize, &r.ints, rect), 0], [0.0; 2]),
        None => {
            let mut call = SwiftCall { func: f as u64, ..Default::default() };
            call.ints[..r.ints.len()].copy_from_slice(&r.ints);
            call.fps[..r.fps.len()].copy_from_slice(&r.fps);
            let out = swift_call(&call);
            ([out.ints[0], out.ints[1]], [out.fps[0], out.fps[1]])
        }
    };
    unsafe { result(context, c, &sig.ret, ints, fps) }
}

fn returns_floats(t: &Ty) -> bool {
    matches!(t, Ty::Float | Ty::Double | Ty::Point | Ty::Size)
}

unsafe fn push_argument(context: Id, c: *mut Ctx, r: &mut Registers, ty: &Ty, v: Ref) -> Result<(), Ref> {
    let mut exc: Ref = 0;
    let e = &raw mut exc;
    unsafe {
        match ty {
            Ty::Bool => r.ints.push(JSValueToBoolean(c, v)),
            Ty::Int { bits: 64, signed } => {
                let d = to_number(c, v, e);
                r.ints.push(if *signed { d as i64 as u64 } else { d as u64 });
            }
            Ty::Int { bits, signed } => {
                let n = JSValueToInt32(c, v, e);
                r.ints.push(match (bits, signed) {
                    (8, true) => n as i8 as i32 as u32,
                    (8, false) => n as u8 as u32,
                    (16, true) => n as i16 as i32 as u32,
                    (16, false) => n as u16 as u32,
                    _ => n as u32,
                } as u64);
            }
            // A `float` travels in the low half of its register.
            Ty::Float => r.fps.push(f64::from_bits((to_number(c, v, e) as f32).to_bits() as u64)),
            Ty::Double => r.fps.push(to_number(c, v, e)),
            Ty::Object(class) => r.ints.push(convert::to_class(context, c, v, class.as_deref(), e) as u64),
            Ty::Point => r.fps.extend(convert::fields(c, v, ["x", "y"], e)),
            Ty::Size => r.fps.extend(convert::fields(c, v, ["width", "height"], e)),
            Ty::Range => r.ints.extend(convert::fields(c, v, ["location", "length"], e).map(|d| d as u64)),
            Ty::Rect => {
                if r.rect.is_some() {
                    return Err(type_error(c, "only one rectangle can be passed from JavaScript"));
                }
                let [x, y] = convert::fields(c, v, ["x", "y"], e);
                let [w, h] = convert::fields(c, v, ["width", "height"], e);
                r.rect = Some(GuestRect { x, y, w, h });
            }
            Ty::Void | Ty::Block => unreachable!("rejected by Signature::new"),
        }
    }
    if exc == 0 { Ok(()) } else { Err(exc) }
}

unsafe fn result(context: Id, c: *mut Ctx, ty: &Ty, i: [u64; 2], f: [f64; 2]) -> Ref {
    unsafe {
        match ty {
            Ty::Void => REF_UNDEFINED,
            Ty::Bool => JSValueMakeBoolean(c, i[0]),
            Ty::Int { bits, signed } => number(match (bits, signed) {
                (8, true) => i[0] as i8 as f64,
                (8, false) => i[0] as u8 as f64,
                (16, true) => i[0] as i16 as f64,
                (16, false) => i[0] as u16 as f64,
                (32, true) => i[0] as i32 as f64,
                (32, false) => i[0] as u32 as f64,
                (_, true) => i[0] as i64 as f64,
                (_, false) => i[0] as f64,
            }),
            Ty::Float => number(f32::from_bits(f[0].to_bits() as u32) as f64),
            Ty::Double => number(f[0]),
            Ty::Object(_) | Ty::Block => convert::to_js(context, c, i[0] as Id),
            Ty::Point => convert::object_with(c, &[("x", f[0]), ("y", f[1])]),
            Ty::Size => convert::object_with(c, &[("width", f[0]), ("height", f[1])]),
            Ty::Range => convert::object_with(c, &[("location", i[0] as f64), ("length", i[1] as f64)]),
            Ty::Rect => unreachable!("rejected by invoke"),
        }
    }
}

pub unsafe fn type_error(c: *mut Ctx, msg: &str) -> Ref {
    unsafe {
        let _l = enter(c);
        let e = crate::jsc::object::JSObjectMakeError(c, 1, &string(c, msg), std::ptr::null_mut());
        // `new Error` made a plain error; give it TypeError's identity.
        let g = JSContextGetGlobalObject(c);
        let get = |o, n: &str| {
            let s = jstr_from_str(n);
            let r = crate::jsc::object::JSObjectGetProperty(c, o, s, std::ptr::null_mut());
            JSStringRelease(s);
            r
        };
        crate::jsc::object::JSObjectSetPrototype(c, e, get(get(g, "TypeError"), "prototype"));
        e
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodings_parse_into_types() {
        let s = Signature::of_method("d56@0:8@\"NSString\"16f24q28{CGPoint=dd}36@\"<NSCopying>\"52").unwrap();
        assert_eq!(s.ret, Ty::Double);
        assert_eq!(
            s.args,
            [Ty::Object(Some("NSString".into())), Ty::Float, Ty::Int { bits: 64, signed: true }, Ty::Point, Ty::Object(None)]
        );
        assert!(Signature::of_method("v24@0:8^v16").is_none());
        assert!(Signature::of_method("v24@0:8:16").is_none());
        assert!(Signature::of_method("v24@0:8@?<v@?>16").is_none(), "no blocks from JavaScript");
        assert_eq!(Signature::of_method("@?16@0:8").unwrap().ret, Ty::Block);
    }
}
