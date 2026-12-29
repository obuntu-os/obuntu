//! Calls the engine's x86_64 functions from arm64 code.
//!
//! Both pass whole numbers and numbers with a fraction in registers of their own, in order, so
//! most calls only move one set of registers to the other. What differs is where structures
//! go, how arguments that find no register lie on the stack, and that a narrow result is not
//! widened on x86_64. For the functions that have any of these, `build.rs` reads the signature
//! from the source, as a letter for the result and one for each argument:
//!
//! | letter | what it is |
//! |---|---|
//! | `v` `p` | nothing; a pointer or a whole number of 8 bytes |
//! | `b` `c` `h` `H` `w` `W` | whole numbers of 1, 1, 2, 2, 4 and 4 bytes; `c`, `h` and `w` have a sign |
//! | `f` `d` | `float`, `double` |
//! | `2` `4` | structures of two and four doubles, such as `CGPoint` and `CGRect` |
//! | `T` `U` | structures of two and three floats |
//! | `Q` | a structure of 16 bytes without fractions, such as `NSRange` |
//! | `L048` | a larger structure, of that many bytes |

use obuntu_aot_arm64::Arm64Context;
use std::cell::RefCell;
use std::collections::HashMap;

include!(concat!(env!("OUT_DIR"), "/shapes.rs"));

/// How a function that goes by a selector or a symbol is called, if that is out of the ordinary.
fn shape_of(name: &str) -> Option<&'static str> {
    SHAPES.binary_search_by(|s| s.0.cmp(name)).ok().map(|i| SHAPES[i].1)
}
thread_local! {
    static KNOWN: RefCell<HashMap<usize, Option<&'static str>>> = RefCell::new(HashMap::new());
}
/// The same, remembered for the function's address.
fn shape_at(f: usize, name: impl FnOnce() -> Option<&'static str>) -> Option<&'static str> {
    if let Some(s) = KNOWN.try_with(|k| k.borrow().get(&f).copied()).ok().flatten() {
        return s;
    }
    let s = name();
    let _ = KNOWN.try_with(|k| k.borrow_mut().insert(f, s));
    s
}

/// The registers of an x86_64 call, before it and after.
#[repr(C)]
#[derive(Default)]
pub(crate) struct Call {
    pub(crate) f: u64,
    pub(crate) gp: [u64; 6],
    /// `rax`, `r13`, `r12` and `r14`: a count of vector registers or where a result goes, and what
    /// Swift passes besides the arguments.
    pub(crate) rax: u64,
    pub(crate) r13: u64,
    pub(crate) r12: u64,
    pub(crate) r14: u64,
    pub(crate) stack: u64,
    pub(crate) words: u64,
    pub(crate) xmm: [[u64; 2]; 8],
    pub(crate) ret: [u64; 4],
    pub(crate) fret: [[u64; 2]; 4],
}

/// Makes the call that `c` describes.
#[unsafe(naked)]
pub(crate) unsafe extern "C" fn make(c: *mut Call) {
    std::arch::naked_asm!(
        "push rbp",
        "mov rbp, rsp",
        "push rbx",
        "push r12",
        "push r13",
        "push r14",
        "mov rbx, rdi",
        // The arguments on the stack, which ends on 16 bytes at the call.
        "mov rcx, [rbx + {words}]",
        "lea rax, [rcx * 8 + 15]",
        "and rax, -16",
        "sub rsp, rax",
        "mov rsi, [rbx + {stack}]",
        "mov rdi, rsp",
        "cld",
        "rep movsq",
        "movups xmm0, [rbx + {xmm}]",
        "movups xmm1, [rbx + {xmm} + 16]",
        "movups xmm2, [rbx + {xmm} + 32]",
        "movups xmm3, [rbx + {xmm} + 48]",
        "movups xmm4, [rbx + {xmm} + 64]",
        "movups xmm5, [rbx + {xmm} + 80]",
        "movups xmm6, [rbx + {xmm} + 96]",
        "movups xmm7, [rbx + {xmm} + 112]",
        "mov rdi, [rbx + {gp}]",
        "mov rsi, [rbx + {gp} + 8]",
        "mov rdx, [rbx + {gp} + 16]",
        "mov rcx, [rbx + {gp} + 24]",
        "mov r8, [rbx + {gp} + 32]",
        "mov r9, [rbx + {gp} + 40]",
        "mov rax, [rbx + {rax}]",
        "mov r13, [rbx + {r13}]",
        "mov r12, [rbx + {r12}]",
        "mov r14, [rbx + {r14}]",
        "call [rbx]",
        "mov [rbx + {ret}], rax",
        "mov [rbx + {ret} + 8], rdx",
        "mov [rbx + {ret} + 16], rcx",
        "mov [rbx + {ret} + 24], r8",
        "mov [rbx + {r12}], r12",
        "movups [rbx + {fret}], xmm0",
        "movups [rbx + {fret} + 16], xmm1",
        "movups [rbx + {fret} + 32], xmm2",
        "movups [rbx + {fret} + 48], xmm3",
        "lea rsp, [rbp - 32]",
        "pop r14",
        "pop r13",
        "pop r12",
        "pop rbx",
        "pop rbp",
        "ret",
        gp = const std::mem::offset_of!(Call, gp),
        rax = const std::mem::offset_of!(Call, rax),
        r13 = const std::mem::offset_of!(Call, r13),
        r12 = const std::mem::offset_of!(Call, r12),
        r14 = const std::mem::offset_of!(Call, r14),
        stack = const std::mem::offset_of!(Call, stack),
        words = const std::mem::offset_of!(Call, words),
        xmm = const std::mem::offset_of!(Call, xmm),
        ret = const std::mem::offset_of!(Call, ret),
        fret = const std::mem::offset_of!(Call, fret),
    );
}

/// The arguments of an arm64 call, one after the other.
struct Given<'a> {
    c: &'a Arm64Context,
    x: usize,
    v: usize,
    sp: u64,
}
impl Given<'_> {
    /// From the stack, where an argument takes the room it needs and no more.
    fn on_stack(&mut self, bytes: u64) -> u64 {
        self.sp = self.sp.next_multiple_of(bytes);
        let at = self.sp;
        self.sp += bytes;
        unsafe {
            match bytes {
                1 => *(at as *const u8) as u64,
                2 => (at as *const u16).read() as u64,
                4 => (at as *const u32).read() as u64,
                _ => (at as *const u64).read(),
            }
        }
    }
    fn whole(&mut self, bytes: u64) -> u64 {
        if self.x == 8 {
            return self.on_stack(bytes);
        }
        self.x += 1;
        self.c.x[self.x - 1]
    }
    /// The parts of a structure, which is in registers whole or not at all.
    fn wholes<const N: usize>(&mut self) -> [u64; N] {
        if self.x + N > 8 {
            self.x = 8;
        }
        std::array::from_fn(|_| self.whole(8))
    }
    fn reals<const N: usize>(&mut self, bytes: u64) -> [u64; N] {
        if self.v + N > 8 {
            self.v = 8;
        }
        std::array::from_fn(|_| {
            if self.v == 8 {
                return self.on_stack(bytes);
            }
            self.v += 1;
            self.c.v[self.v - 1][0]
        })
    }
}
/// The arguments of the x86_64 call as they are put in place.
struct Taken {
    call: Call,
    x: usize,
    v: usize,
    stack: Vec<u64>,
}
impl Taken {
    fn wholes(&mut self, a: &[u64]) {
        if self.x + a.len() > 6 {
            return self.stack.extend(a);
        }
        self.call.gp[self.x..][..a.len()].copy_from_slice(a);
        self.x += a.len();
    }
    fn reals(&mut self, a: &[u64]) {
        if self.v + a.len() > 8 {
            return self.stack.extend(a);
        }
        for &r in a {
            self.call.xmm[self.v] = [r, 0];
            self.v += 1;
        }
    }
}
fn paired(low: u64, high: u64) -> u64 {
    low & 0xffff_ffff | high << 32
}

/// What Swift functions are passed and give back besides.
fn is_swift(symbol: &str) -> bool {
    symbol.starts_with("_$s") || symbol.starts_with("_swift_")
}

/// Calls `f` with the arguments in `c`, and leaves its result there.
fn call(c: &mut Arm64Context, f: usize, shape: Option<&str>, swift: bool) {
    let mut to = Taken { call: Call { f: f as u64, ..Default::default() }, x: 0, v: 0, stack: Vec::new() };
    let mut rect = [0u64; 4];
    let mut letters = shape.unwrap_or("p").bytes();
    let result = letters.next().unwrap_or(b'v');
    let large = |l: &mut std::str::Bytes| l.by_ref().take(3).fold(0, |n, d| n * 10 + (d - b'0') as usize);
    if shape.is_none() {
        // The arguments that may be on the stack are the seventh and eighth, and those past them.
        const PAST: usize = 8;
        to.call.gp.copy_from_slice(&c.x[..6]);
        to.stack.extend(&c.x[6..8]);
        if c.x[31] != 0 {
            to.stack.extend((0..PAST).map(|i| unsafe { (c.x[31] as *const u64).add(i).read() }));
        }
        to.call.xmm = std::array::from_fn(|i| c.v[i]);
    } else {
        match result {
            b'4' => to.wholes(&[rect.as_mut_ptr() as u64]),
            b'L' => {
                large(&mut letters);
                to.wholes(&[c.x[8]]);
            }
            _ => {}
        }
        // Older handlers read numbers with a fraction where a structure is declared by others.
        to.call.xmm = std::array::from_fn(|i| c.v[i]);
        let mut from = Given { x: 0, v: 0, sp: c.x[31], c };
        while let Some(l) = letters.next() {
            match l {
                b'b' | b'c' => to.wholes(&[from.whole(1)]),
                b'h' | b'H' => to.wholes(&[from.whole(2)]),
                b'w' | b'W' => to.wholes(&[from.whole(4)]),
                b'f' => to.reals(&from.reals::<1>(4)),
                b'd' => to.reals(&from.reals::<1>(8)),
                b'2' => to.reals(&from.reals::<2>(8)),
                b'4' => to.stack.extend(from.reals::<4>(8)),
                b'T' => {
                    let [a, b] = from.reals::<2>(4);
                    to.reals(&[paired(a, b)]);
                }
                b'U' => {
                    let [a, b, d] = from.reals::<3>(4);
                    to.reals(&[paired(a, b), d]);
                }
                b'Q' => to.wholes(&from.wholes::<2>()),
                b'L' => {
                    let size = large(&mut letters);
                    let mut words = vec![0u64; size.div_ceil(8)];
                    unsafe { std::ptr::copy_nonoverlapping(from.whole(8) as *const u8, words.as_mut_ptr().cast(), size) };
                    to.stack.extend(words);
                }
                _ => to.wholes(&[from.whole(8)]),
            }
        }
    }
    let k = &mut to.call;
    (k.stack, k.words) = (to.stack.as_ptr() as u64, to.stack.len() as u64);
    k.rax = if swift { c.x[8] } else { 8 };
    (k.r13, k.r12, k.r14) = (c.x[20], c.x[21], c.x[22]);
    unsafe { make(k) };
    let (r, fr) = (k.ret, k.fret);
    if swift {
        c.x[..4].copy_from_slice(&r);
        c.x[21] = k.r12;
        c.v[2] = fr[2];
        c.v[3] = fr[3];
    } else {
        c.x[..2].copy_from_slice(&r[..2]);
    }
    c.v[0] = fr[0];
    c.v[1] = fr[1];
    match result {
        b'b' => c.x[0] = r[0] as u8 as u64,
        b'c' => c.x[0] = r[0] as i8 as i32 as u32 as u64,
        b'h' => c.x[0] = r[0] as i16 as i32 as u32 as u64,
        b'H' => c.x[0] = r[0] as u16 as u64,
        b'4' => (0..4).for_each(|i| c.v[i] = [rect[i], 0]),
        b'T' => (c.v[0], c.v[1]) = ([fr[0][0] & 0xffff_ffff, 0], [fr[0][0] >> 32, 0]),
        b'U' => (c.v[0], c.v[1], c.v[2]) = ([fr[0][0] & 0xffff_ffff, 0], [fr[0][0] >> 32, 0], [fr[1][0] & 0xffff_ffff, 0]),
        _ => {}
    }
}

/// Calls a function that reads its arguments from the registers itself, as they are; false if
/// it is not one.
fn call_with_registers(c: &mut Arm64Context, f: usize) -> bool {
    let Some(body) = obuntu_abi_swift::swiftcc::swift_entry_body(f) else { return false };
    let mut r = obuntu_abi_swift::swiftcc::SwiftFrame {
        gpr: std::array::from_fn(|i| c.x[i]),
        indirect: c.x[8],
        self_: c.x[20],
        error: c.x[21],
        async_ctx: c.x[22],
        xmm: std::array::from_fn(|i| c.v[i][0]),
        stack: c.x[31],
        gpr_ext: [c.x[6], c.x[7]],
        arch: 1,
        ..Default::default()
    };
    body(&mut r);
    c.x[..4].copy_from_slice(&r.ret);
    (0..4).for_each(|i| c.v[i] = [r.fret[i], 0]);
    c.x[21] = r.error;
    true
}

/// Calls a C or Swift function; `symbol` is empty if it is not known by one.
pub fn call_function(c: &mut Arm64Context, f: usize, symbol: &str) {
    if call_with_registers(c, f) {
        return;
    }
    if symbol.is_empty() || symbol.starts_with("__Z") {
        if let Some(rule) = crate::arm64_cxx::rule_at(f, symbol) {
            return crate::arm64_cxx::call(c, f, rule);
        }
    }
    let shape = shape_at(f, || {
        shape_of(symbol).or_else(|| {
            // A method called through a pointer to it has its selector in the second register.
            let known = symbol.is_empty() && obuntu_abi_objc::selector::is_known_sel(c.x[1] as usize);
            known.then(|| shape_of(&selector(c.x[1])))?
        })
    });
    call(c, f, shape, is_swift(symbol));
}
fn selector(s: u64) -> std::borrow::Cow<'static, str> {
    unsafe { std::ffi::CStr::from_ptr(s as *const std::ffi::c_char) }.to_string_lossy()
}
/// Calls a method of the engine for an app's message.
pub fn call_method(c: &mut Arm64Context, imp: usize) {
    let shape = shape_at(imp, || shape_of(&selector(c.x[1])));
    let _message = obuntu_abi_objc::dispatch::AppMessage::new([0, 1, 2, 3].map(|i| f64::from_bits(c.v[i][0])));
    let before = obuntu_abi_objc::variadic::set_arm64_message_stack(c.x[31] as usize);
    if !call_with_registers(c, imp) {
        call(c, imp, shape, false);
    }
    obuntu_abi_objc::variadic::set_arm64_message_stack(before);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct R(f64, f64, f64, f64);
    #[repr(C)]
    #[derive(Clone, Copy)]
    struct P2(f64, f64);
    #[repr(C)]
    #[derive(Clone, Copy)]
    struct N(u64, u64);
    #[repr(C)]
    #[derive(Clone, Copy)]
    struct M([f64; 6]);
    #[repr(C)]
    #[derive(Clone, Copy)]
    struct F3(f32, f32, f32);

    fn context(stack: &[u64]) -> Arm64Context {
        let mut c = Arm64Context::default();
        for i in 0..8 {
            c.x[i] = i as u64 + 1;
            c.v[i] = [(i as f64 + 0.5).to_bits(), 0];
        }
        c.x[31] = stack.as_ptr() as u64;
        c
    }
    fn real(c: &Arm64Context, i: usize) -> f64 {
        f64::from_bits(c.v[i][0])
    }

    #[test]
    fn rectangles_and_points_go_in_and_come_out() {
        extern "C" fn f(a: u64, b: u64, r: R, p: P2, by: f64, n: u64) -> R {
            assert_eq!((a, b, n), (1, 2, 3));
            R(r.0 + p.0, r.1 + p.1, r.2 * by, r.3)
        }
        let mut c = context(&[0; 12]);
        call(&mut c, f as *const () as usize, Some("4pp42dp"), false);
        assert_eq!([0, 1, 2, 3].map(|i| real(&c, i)), [5.0, 7.0, 16.25, 3.5]);
    }

    #[test]
    fn structures_that_find_no_register_are_on_the_stack() {
        // A rectangle after six doubles, then a small structure after seven whole numbers.
        extern "C" fn f(_: P2, _: P2, _: P2, r: R, _: u64, _: u64, _: u64, _: u64, _: u64, _: u64, g: u64, n: N, last: u8, w: i32) -> N {
            assert_eq!((g, r.0, r.3, last, w), (7, 1.0, 4.0, 9, -5));
            N(n.0 + 1, n.1 + 1)
        }
        let d = |x: f64| x.to_bits();
        let stack = [d(1.0), d(2.0), d(3.0), d(4.0), 70, 80, 9 | (-5i32 as u32 as u64) << 32, 0, 0, 0];
        let mut c = context(&stack);
        call(&mut c, f as *const () as usize, Some("Q2224pppppppQbw"), false);
        assert_eq!((c.x[0], c.x[1]), (71, 81));
    }

    #[test]
    fn large_structures_go_by_their_address() {
        extern "C" fn f(m: M, a: u64) -> M {
            M(m.0.map(|x| x * a as f64))
        }
        let (m, mut out) = ([1.0, 2.0, 3.0, 4.0, 5.0, 6.0], [0.0f64; 6]);
        let mut c = context(&[0; 12]);
        (c.x[0], c.x[8]) = (m.as_ptr() as u64, out.as_mut_ptr() as u64);
        call(&mut c, f as *const () as usize, Some("L048L048p"), false);
        assert_eq!(out, [2.0, 4.0, 6.0, 8.0, 10.0, 12.0]);
    }

    #[test]
    fn floats_and_narrow_results() {
        extern "C" fn f(r: F3) -> F3 {
            F3(r.2, r.1, r.0)
        }
        let mut c = context(&[0; 12]);
        (0..3).for_each(|i| c.v[i] = [(i as f32).to_bits() as u64, 0]);
        call(&mut c, f as *const () as usize, Some("UU"), false);
        assert_eq!([0, 1, 2].map(|i| f32::from_bits(c.v[i][0] as u32)), [2.0, 1.0, 0.0]);
        extern "C" fn full(_: u64) -> u64 {
            0xffff_ff01
        }
        call(&mut c, full as *const () as usize, Some("bp"), false);
        assert_eq!(c.x[0], 1);
    }

    #[test]
    fn other_calls_pass_all_registers_and_the_stack() {
        extern "C" fn f(a: u64, _: u64, _: u64, _: u64, _: u64, _: u64, g: u64, h: u64, i: u64, j: u64, x: f64, y: f64) -> f64 {
            (a + g * 10 + h * 100 + i * 1000 + j * 10000) as f64 + x + y
        }
        let stack = [9, 6, 0, 0, 0, 0, 0, 0];
        let mut c = context(&stack);
        call(&mut c, f as *const () as usize, None, false);
        assert_eq!(real(&c, 0), 69871.0 + 2.0);
    }

    #[test]
    fn the_source_was_read() {
        assert_eq!(shape_of("setFrame:"), Some("vpp4"));
        assert_eq!(shape_of("_CGContextFillRect"), Some("vp4"));
        assert_eq!(shape_of("_CATransform3DConcat"), Some("L128L128L128"));
        assert_eq!(shape_of("decimalNumberWithDecimal:"), Some("pppL020"));
        assert_eq!(shape_of("setTitle:"), None);
    }
}
