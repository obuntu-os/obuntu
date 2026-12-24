//! C functions that take or return structures by value (`CMTime`, `CMTimeRange`) or
//! floating-point values, callable by both architectures.
//!
//! System V passes structures over 16 bytes on the stack and returns them through a hidden
//! first argument; AAPCS64 passes a pointer in the next integer register and returns through
//! `x8`. Entries declared with [`by_value!`] receive the caller's registers and read their
//! arguments through [`Args`], which knows both conventions.

pub use obuntu_abi_swift::swiftcc::SwiftFrame;
pub use obuntu_abi_swift::{swift_entry, swift_entry_addr};

pub struct Args<'f> {
    f: &'f mut SwiftFrame,
    ints: usize,
    fps: usize,
    stack_words: usize,
    result: u64,
    /// Structures arrive as pointers (AAPCS64, or a method called by the runtime).
    by_pointer: bool,
    /// Floating-point arguments were captured by the message dispatcher.
    captured_fps: bool,
}

impl<'f> Args<'f> {
    /// `returns_struct`: the function returns a structure over 16 bytes.
    pub fn new(f: &'f mut SwiftFrame, returns_struct: bool) -> Self {
        let by_pointer = f.arch == 1;
        let mut a = Args { f, ints: 0, fps: 0, stack_words: 0, result: 0, by_pointer, captured_fps: false };
        if returns_struct {
            a.result = if a.arm64() { a.f.indirect } else { a.int() };
        }
        a
    }

    /// Arguments of an Objective-C method; returns them with the receiver. x86_64 apps jump
    /// straight to the method; other senders come through the runtime, which passes
    /// structures by reference and has the floating-point registers.
    pub fn method(f: &'f mut SwiftFrame, returns_struct: bool) -> (Self, u64) {
        use obuntu_abi_objc::{dispatch::msg_has_stack_args, selector::is_known_sel};
        if f.arch == 1 {
            let mut a = Args::new(f, returns_struct);
            let this = a.int();
            a.int(); // the selector
            return (a, this);
        }
        // A structure result shifts the receiver and selector by one register. A sender that
        // did not provide for one gets no result rather than a write through its receiver.
        let has_result = returns_struct && !is_known_sel(f.gpr[1] as usize) && is_known_sel(f.gpr[2] as usize);
        let native = msg_has_stack_args();
        let mut a = Args { f, ints: 0, fps: 0, stack_words: 0, result: 0, by_pointer: !native, captured_fps: !native };
        if has_result {
            a.result = a.int();
        }
        let this = a.int();
        a.int(); // the selector
        (a, this)
    }

    pub fn arm64(&self) -> bool {
        self.f.arch == 1
    }

    fn stack_word(&mut self) -> *const u64 {
        let p = (self.f.stack as *const u64).wrapping_add(self.stack_words);
        self.stack_words += 1;
        p
    }

    /// The next integer or pointer argument.
    pub fn int(&mut self) -> u64 {
        let i = self.ints;
        self.ints += 1;
        match (i, self.arm64()) {
            (0..=5, _) => self.f.gpr[i],
            (6..=7, true) => self.f.gpr_ext[i - 6],
            _ => unsafe { *self.stack_word() },
        }
    }

    pub fn ptr<T>(&mut self) -> *mut T {
        self.int() as *mut T
    }

    /// The next `double` argument.
    pub fn f64(&mut self) -> f64 {
        self.fps += 1;
        if self.captured_fps {
            return obuntu_abi_objc::dispatch::msg_fp_args().get(self.fps - 1).copied().unwrap_or(0.0);
        }
        self.f.f64_arg(self.fps - 1)
    }

    /// The next `float` argument.
    pub fn f32(&mut self) -> f32 {
        f32::from_bits(self.f64().to_bits() as u32)
    }

    /// The next structure argument (over 16 bytes).
    pub fn val<T: Copy>(&mut self) -> T {
        let words = std::mem::size_of::<T>().div_ceil(8);
        let p = if self.by_pointer {
            self.int() as *const T
        } else {
            let p = self.stack_word() as *const T;
            self.stack_words += words - 1;
            p
        };
        unsafe { p.read_unaligned() }
    }

    pub fn ret_int(&mut self, v: u64) {
        self.f.ret1(v);
    }

    pub fn ret_f64(&mut self, v: &[f64]) {
        self.f.ret_f64(v);
    }

    pub fn ret_f32(&mut self, v: f32) {
        self.f.fret[0] = v.to_bits() as u64;
    }

    /// Returns a structure over 16 bytes.
    pub fn ret_val<T: Copy>(&mut self, v: T) {
        if self.result != 0 {
            unsafe { (self.result as *mut T).write_unaligned(v) };
        }
        self.f.ret1(self.result);
    }
}

/// Declares entry points as `name: |args| { ... }`, or `name: big |args| { ... }` for those
/// returning a structure. After `@method`, declares Objective-C methods: `name: |args, this|`.
#[macro_export]
macro_rules! by_value {
    (@returns) => { false };
    (@method $( $entry:ident : $($kind:ident)? |$a:ident, $this:ident| $body:block )*) => { $(
        mod $entry {
            #[allow(unused_imports)]
            use super::*;
            pub extern "C" fn body(f: &mut $crate::args::SwiftFrame) {
                let (mut args, $this) = $crate::args::Args::method(f, $crate::by_value!(@returns $($kind)?));
                let $a = &mut args;
                $body
            }
        }
        $crate::args::swift_entry!($entry, $entry::body);
    )* };
    (@returns big) => { true };
    ($( $entry:ident : $($kind:ident)? |$a:ident| $body:block )*) => { $(
        mod $entry {
            #[allow(unused_imports)]
            use super::*;
            pub extern "C" fn body(f: &mut $crate::args::SwiftFrame) {
                let mut args = $crate::args::Args::new(f, $crate::by_value!(@returns $($kind)?));
                let $a = &mut args;
                $body
            }
        }
        $crate::args::swift_entry!($entry, $entry::body);
    )* };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Clone, Copy, Debug, PartialEq)]
    #[repr(C)]
    struct Three(u64, u64, u64);

    crate::by_value! {
        obuntu_test_mixed: big |a| {
            let (p, first, x, second, q) = (a.int(), a.val::<Three>(), a.f64(), a.val::<Three>(), a.int());
            a.ret_val(Three(p + first.0 + second.0, first.1 * second.1 + x as u64, q + first.2 + second.2));
        }
    }

    const A: Three = Three(1, 2, 3);
    const B: Three = Three(10, 20, 30);
    const WANT: Three = Three(5 + 11, 40 + 7, 6 + 33);

    #[test]
    fn intel_convention() {
        type F = extern "C" fn(u64, Three, f64, Three, u64) -> Three;
        let f: F = unsafe { std::mem::transmute(swift_entry_addr!(obuntu_test_mixed)) };
        assert_eq!(f(5, A, 7.0, B, 6), WANT);
    }

    #[test]
    fn apple_chip_convention() {
        let addr = swift_entry_addr!(obuntu_test_mixed);
        let body = obuntu_abi_swift::swiftcc::swift_entry_body(addr).expect("recognised by the arm64 bridge");
        let mut out = Three(0, 0, 0);
        let mut f = SwiftFrame { arch: 1, indirect: &mut out as *mut Three as u64, ..Default::default() };
        f.gpr = [5, &A as *const Three as u64, &B as *const Three as u64, 6, 0, 0];
        f.xmm[0] = 7f64.to_bits();
        body(&mut f);
        assert_eq!(out, WANT);
    }
}
