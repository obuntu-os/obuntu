//! Arguments of variadic functions and methods (`...` and `va_list`) as callers pass them.
//!
//! x86_64 code passes unnamed arguments like named ones: integers in the general registers,
//! doubles in the vector registers, the rest on the stack. arm64 code passes every unnamed
//! argument in an 8-byte stack slot of its own, and its `va_list` points to such slots.

use crate::dispatch::msg_from_app;
use std::cell::Cell;
use std::ffi::c_void;

/// What a function finds in the registers and on the stack when it is called.
#[repr(C)]
pub struct EntryFrame {
    pub gp: [u64; 6],
    pub fp: [u64; 8],
    pub stack: *const u64,
}

/// The x86_64 `va_list`.
#[repr(C)]
pub struct VaListX64 {
    pub gp_offset: u32,
    pub fp_offset: u32,
    pub overflow_arg_area: *const u64,
    pub reg_save_area: *const u8,
}

const GP_BYTES: usize = 48;
const FP_BYTES: usize = 128;

/// Reads unnamed arguments one after the other.
pub struct VaArgs {
    gp: *const u64,
    gp_left: usize,
    fp: *const u8,
    fp_left: usize,
    fp_stride: usize,
    stack: *const u64,
    /// Arm64 callers: `long double` is a double.
    slots: bool,
}

impl VaArgs {
    /// The arguments after the first `named` integer ones.
    pub fn after(frame: &EntryFrame, named: usize) -> VaArgs {
        VaArgs {
            gp: frame.gp[named..].as_ptr(),
            gp_left: 6 - named,
            fp: frame.fp.as_ptr() as *const u8,
            fp_left: 8,
            fp_stride: 8,
            stack: frame.stack,
            slots: false,
        }
    }

    /// The arguments of a message sent to a variadic method with `named` integer arguments,
    /// receiver and selector included.
    pub fn of_message(frame: &EntryFrame, named: usize) -> VaArgs {
        match arm64_message_stack() {
            Some(sp) => VaArgs::in_slots(sp),
            None => VaArgs::after(frame, named),
        }
    }

    /// Arguments in consecutive 8-byte slots.
    pub fn in_slots(slots: *const u64) -> VaArgs {
        VaArgs { gp: slots, gp_left: 0, fp: std::ptr::null(), fp_left: 0, fp_stride: 8, stack: slots, slots: true }
    }

    /// # Safety
    /// `list` must be an x86_64 `va_list` with the arguments that will be read. It may be null
    /// if none will be.
    pub unsafe fn in_va_list(list: *const VaListX64) -> VaArgs {
        if list.is_null() {
            return VaArgs::in_slots(std::ptr::null());
        }
        let l = unsafe { &*list };
        let (gp, fp) = (l.gp_offset as usize, l.fp_offset as usize);
        VaArgs {
            gp: l.reg_save_area.wrapping_add(gp) as *const u64,
            gp_left: GP_BYTES.saturating_sub(gp) / 8,
            fp: l.reg_save_area.wrapping_add(fp),
            fp_left: (GP_BYTES + FP_BYTES).saturating_sub(fp) / 16,
            fp_stride: 16,
            stack: l.overflow_arg_area,
            slots: false,
        }
    }

    /// The `va_list` argument of the message being handled.
    ///
    /// # Safety
    /// `list` must be a `va_list` of the sender's processor.
    pub unsafe fn in_message_va_list(list: *const c_void) -> VaArgs {
        match arm64_message_stack() {
            Some(_) => VaArgs::in_slots(list as *const u64),
            None => unsafe { VaArgs::in_va_list(list as *const VaListX64) },
        }
    }

    fn next_on_stack(&mut self) -> u64 {
        let v = unsafe { *self.stack };
        self.stack = self.stack.wrapping_add(1);
        v
    }

    /// The next integer or pointer.
    pub fn int(&mut self) -> u64 {
        if self.gp_left == 0 {
            return self.next_on_stack();
        }
        self.gp_left -= 1;
        let v = unsafe { *self.gp };
        self.gp = self.gp.wrapping_add(1);
        v
    }

    pub fn double(&mut self) -> f64 {
        if self.fp_left == 0 {
            return f64::from_bits(self.next_on_stack());
        }
        self.fp_left -= 1;
        let v = unsafe { *(self.fp as *const f64) };
        self.fp = self.fp.wrapping_add(self.fp_stride);
        v
    }

    /// The next `long double`, rounded to a double.
    pub fn long_double(&mut self) -> f64 {
        if self.slots {
            return self.double();
        }
        let at = (self.stack as usize).next_multiple_of(16) as *const u64;
        self.stack = at.wrapping_add(2);
        extended_to_f64(unsafe { *at }, unsafe { *at.add(1) } as u16)
    }

    /// The objects up to the first nil.
    pub fn objects_to_nil(&mut self) -> Vec<*mut c_void> {
        std::iter::from_fn(|| Some(self.int() as *mut c_void).filter(|o| !o.is_null())).collect()
    }
}

/// The value of an x87 80-bit number.
fn extended_to_f64(mantissa: u64, sign_exponent: u16) -> f64 {
    let sign = if sign_exponent & 0x8000 != 0 { -1.0 } else { 1.0 };
    match (sign_exponent & 0x7fff) as i32 {
        0x7fff if mantissa << 1 != 0 => f64::NAN,
        0x7fff => sign * f64::INFINITY,
        // Scaled in two steps: one factor may be out of range when the result is not.
        e => {
            let power = e - 16383 - 63;
            let half = (power / 2).clamp(-1000, 1000);
            sign * mantissa as f64 * 2f64.powi(half) * 2f64.powi((power - half).clamp(-1000, 1000))
        }
    }
}

thread_local! {
    /// Where the arm64 app sending a message has its unnamed arguments.
    static ARM64_STACK: Cell<usize> = const { Cell::new(0) };
}

/// Records where the message an arm64 app is about to send has its unnamed arguments;
/// returns the previous place, to put back afterwards.
pub fn set_arm64_message_stack(sp: usize) -> usize {
    ARM64_STACK.with(|c| c.replace(sp))
}

fn arm64_message_stack() -> Option<*const u64> {
    // Messages the runtime sends while handling the app's are laid out for x86_64.
    let sp = ARM64_STACK.with(|c| c.get());
    (sp != 0 && msg_from_app()).then_some(sp as *const u64)
}

/// Defines `$name`, an entry point that hands `$body` (a
/// `extern "C-unwind" fn(&EntryFrame) -> u64`) the registers and the stack it is called with.
#[macro_export]
macro_rules! variadic_entry {
    ($vis:vis $name:ident, $body:path) => {
        #[cfg(target_arch = "x86_64")]
        #[unsafe(naked)]
        $vis unsafe extern "C-unwind" fn $name() {
            std::arch::naked_asm!(
                ".cfi_startproc",
                "push rbp",
                ".cfi_def_cfa_offset 16",
                ".cfi_offset rbp, -16",
                "mov rbp, rsp",
                ".cfi_def_cfa_register rbp",
                "sub rsp, 128",
                "mov [rsp], rdi",
                "mov [rsp + 8], rsi",
                "mov [rsp + 16], rdx",
                "mov [rsp + 24], rcx",
                "mov [rsp + 32], r8",
                "mov [rsp + 40], r9",
                "movsd [rsp + 48], xmm0",
                "movsd [rsp + 56], xmm1",
                "movsd [rsp + 64], xmm2",
                "movsd [rsp + 72], xmm3",
                "movsd [rsp + 80], xmm4",
                "movsd [rsp + 88], xmm5",
                "movsd [rsp + 96], xmm6",
                "movsd [rsp + 104], xmm7",
                "lea rax, [rbp + 16]",
                "mov [rsp + 112], rax",
                "mov rdi, rsp",
                "call {body}",
                "leave",
                ".cfi_def_cfa rsp, 8",
                "ret",
                ".cfi_endproc",
                body = sym $body,
            )
        }
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    extern "C-unwind" fn mixed(f: &EntryFrame) -> u64 {
        let mut a = VaArgs::after(f, 2);
        let ints: Vec<u64> = (0..6).map(|_| a.int()).collect();
        let doubles: Vec<f64> = (0..10).map(|_| a.double()).collect();
        assert_eq!(ints, [1, 2, 3, 4, 5, 6]);
        assert_eq!(doubles, [0.5, 1.5, 2.5, 3.5, 4.5, 5.5, 6.5, 7.5, 8.5, 9.5]);
        f.gp[0] + f.gp[1]
    }
    variadic_entry!(mixed_entry, mixed);

    #[test]
    fn registers_come_before_the_stack() {
        let f: unsafe extern "C" fn(u64, u64, ...) -> u64 = unsafe { std::mem::transmute(mixed_entry as *const ()) };
        let sum = unsafe {
            f(40, 2, 1u64, 2u64, 3u64, 4u64, 5u64, 6u64, 0.5f64, 1.5f64, 2.5f64, 3.5f64, 4.5f64, 5.5f64, 6.5f64, 7.5f64, 8.5f64, 9.5f64)
        };
        assert_eq!(sum, 42);
    }

    #[test]
    fn slots_hold_every_argument_in_order() {
        let slots = [7, 2.5f64.to_bits(), 9, 0.25f64.to_bits()];
        let mut a = VaArgs::in_slots(slots.as_ptr());
        assert_eq!((a.int(), a.double(), a.int(), a.long_double()), (7, 2.5, 9, 0.25));
    }

    #[test]
    fn extended_numbers_are_rounded_to_doubles() {
        assert_eq!(extended_to_f64(1 << 63, 16383), 1.0);
        assert_eq!(extended_to_f64(0xc000_0000_0000_0000, 0x8000 | 16384), -3.0);
        assert_eq!(extended_to_f64(0, 0), 0.0);
        assert_eq!(extended_to_f64(1 << 63, 0x7fff), f64::INFINITY);
        assert!(extended_to_f64(3 << 62, 0x7fff).is_nan());
        assert_eq!(extended_to_f64(1 << 63, 1), 0.0);
    }
}
