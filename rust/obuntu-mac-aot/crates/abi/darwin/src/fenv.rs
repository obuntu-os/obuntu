//! How arithmetic rounds and what it has noted (`<fenv.h>`), kept in macOS's structures. On this
//! processor both the older unit and the vector registers have such a state; arm64 programs have
//! one, with other numbers for the same things.

use std::arch::asm;
use std::collections::HashMap;
use std::ffi::{c_int, c_void};

/// `fenv_t` of Intel programs.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Env {
    control: u16,
    status: u16,
    mxcsr: u32,
    reserved: [u64; 1],
}
const USUAL: Env = Env { control: 0x037f, status: 0, mxcsr: 0x1f80, reserved: [0] };
/// The smallest numbers, which are slow, count as nothing.
const NO_SMALLEST: u32 = 1 << 15 | 1 << 6;
static DEFAULT: Env = USUAL;
static DEFAULT_WITHOUT_SMALLEST: Env = Env { mxcsr: USUAL.mxcsr | NO_SMALLEST, ..USUAL };
/// What may be noted: invalid, denormal, division by zero, overflow, underflow, inexact.
const NOTED: u32 = 0x3f;
/// The same, to stay quiet about.
const QUIET: u32 = NOTED << 7;

fn mxcsr() -> u32 {
    let mut v = 0u32;
    // SAFETY: reads this thread's state.
    unsafe { asm!("stmxcsr [{}]", in(reg) &mut v, options(nostack)) };
    v
}
fn set_mxcsr(v: u32) {
    // SAFETY: the bits that have no meaning are left out.
    unsafe { asm!("ldmxcsr [{}]", in(reg) &(v & 0xffff), options(nostack, readonly)) };
}
fn now() -> Env {
    let (mut control, mut status) = (0u16, 0u16);
    // SAFETY: as above.
    unsafe { asm!("fnstcw [{}]", "fnstsw [{}]", in(reg) &mut control, in(reg) &mut status, options(nostack)) };
    Env { control, status, mxcsr: mxcsr(), reserved: [0] }
}
fn set(e: &Env) {
    // The older unit's state is seven words, of which these are the first and the third.
    let mut unit = [0u32; 7];
    // SAFETY: room for all of it, which is put back but for what the program sets.
    unsafe {
        asm!("fnstenv [{}]", in(reg) unit.as_mut_ptr(), options(nostack));
        unit[0] = unit[0] & 0xffff_0000 | e.control as u32;
        unit[1] = unit[1] & !(NOTED | 0x80) | e.status as u32 & NOTED;
        asm!("fldenv [{}]", in(reg) unit.as_ptr(), options(nostack, readonly));
    }
    set_mxcsr(e.mxcsr);
}

extern "C" fn get_env(to: *mut Env) -> c_int {
    // SAFETY: the caller's structure.
    unsafe { *to = now() };
    0
}
extern "C" fn set_env(from: *const Env) -> c_int {
    // SAFETY: as above, or one of ours.
    set(unsafe { &*from });
    0
}
/// Keeps the state and begins with nothing noted and nothing that stops the program.
extern "C" fn hold(to: *mut Env) -> c_int {
    let e = now();
    unsafe { *to = e };
    set(&Env { control: e.control | NOTED as u16, status: 0, mxcsr: e.mxcsr & !NOTED | QUIET, reserved: [0] });
    0
}
/// Goes back to a state, with what was noted since noted there as well.
extern "C" fn update(from: *const Env) -> c_int {
    let n = now();
    let since = (n.mxcsr | n.status as u32) & NOTED;
    let e = unsafe { *from };
    set(&Env { status: e.status | since as u16, mxcsr: e.mxcsr | since, ..e });
    0
}

// ---------------------------------------------------------------- arm64

/// `fenv_t` of arm64 programs: what is noted, and how it works.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ArmEnv {
    noted: u64,
    control: u64,
}
static ARM_DEFAULT: ArmEnv = ArmEnv { noted: 0, control: 0 };
const FLUSH: u64 = 1 << 24;
static ARM_DEFAULT_WITHOUT_SMALLEST: ArmEnv = ArmEnv { noted: 0, control: FLUSH };
/// The same note there and here.
const NOTES: [(c_int, u32); 6] = [(1, 1), (2, 4), (4, 8), (8, 16), (16, 32), (0x80, 2)];
fn to_arm(notes: u32) -> c_int {
    NOTES.iter().filter(|n| notes & n.1 != 0).fold(0, |a, n| a | n.0)
}
fn from_arm(notes: c_int) -> u32 {
    NOTES.iter().filter(|n| notes & n.0 != 0).fold(0, |a, n| a | n.1)
}
/// To the nearest, up, down and towards zero, by their numbers there from bit 22 and here from 13.
const ROUNDS: [u32; 4] = [0, 2, 1, 3];
fn arm_round() -> c_int {
    let here = mxcsr() >> 13 & 3;
    (ROUNDS.iter().position(|r| *r == here).unwrap_or(0) << 22) as c_int
}
extern "C" fn arm_get_round() -> c_int {
    arm_round()
}
extern "C" fn arm_set_round(way: c_int) -> c_int {
    if way & !(3 << 22) != 0 {
        return -1;
    }
    set_mxcsr(mxcsr() & !(3 << 13) | ROUNDS[(way >> 22) as usize] << 13);
    0
}
extern "C" fn arm_clear(notes: c_int) -> c_int {
    set_mxcsr(mxcsr() & !from_arm(notes));
    0
}
extern "C" fn arm_raise(notes: c_int) -> c_int {
    set_mxcsr(mxcsr() | from_arm(notes));
    0
}
extern "C" fn arm_test(notes: c_int) -> c_int {
    to_arm(mxcsr() & NOTED) & notes
}
extern "C" fn arm_get_flags(to: *mut u16, notes: c_int) -> c_int {
    unsafe { *to = arm_test(notes) as u16 };
    0
}
extern "C" fn arm_set_flags(from: *const u16, notes: c_int) -> c_int {
    let new = from_arm(unsafe { *from } as c_int & notes);
    set_mxcsr(mxcsr() & !from_arm(notes) | new);
    0
}
fn arm_now() -> ArmEnv {
    let m = mxcsr();
    ArmEnv { noted: to_arm(m & NOTED) as u64, control: arm_round() as u64 | if m & NO_SMALLEST != 0 { FLUSH } else { 0 } }
}
fn arm_set(e: ArmEnv) {
    let round = ROUNDS[(e.control >> 22 & 3) as usize] << 13;
    set_mxcsr(QUIET | round | from_arm(e.noted as c_int) | if e.control & FLUSH != 0 { NO_SMALLEST } else { 0 });
}
extern "C" fn arm_get_env(to: *mut ArmEnv) -> c_int {
    unsafe { *to = arm_now() };
    0
}
extern "C" fn arm_set_env(from: *const ArmEnv) -> c_int {
    arm_set(unsafe { *from });
    0
}
extern "C" fn arm_hold(to: *mut ArmEnv) -> c_int {
    unsafe { *to = arm_now() };
    set_mxcsr(mxcsr() & !NOTED);
    0
}
extern "C" fn arm_update(from: *const ArmEnv) -> c_int {
    let since = arm_now().noted;
    let e = unsafe { *from };
    arm_set(ArmEnv { noted: e.noted | since, ..e });
    0
}

type P = *const c_void;
pub fn register(syms: &mut HashMap<&'static str, usize>) {
    syms.extend([
        ("_fegetenv", get_env as P as usize),
        ("_fesetenv", set_env as P as usize),
        ("_feholdexcept", hold as P as usize),
        ("_feupdateenv", update as P as usize),
        ("__FE_DFL_ENV", &raw const DEFAULT as usize),
        ("__FE_DFL_DISABLE_SSE_DENORMS_ENV", &raw const DEFAULT_WITHOUT_SMALLEST as usize),
    ]);
}
/// What arm64 programs get for the same names.
pub fn arm64_symbol(name: &str) -> Option<usize> {
    Some(match name {
        "_fegetround" => arm_get_round as P as usize,
        "_fesetround" => arm_set_round as P as usize,
        "_feclearexcept" => arm_clear as P as usize,
        "_feraiseexcept" => arm_raise as P as usize,
        "_fetestexcept" => arm_test as P as usize,
        "_fegetexceptflag" => arm_get_flags as P as usize,
        "_fesetexceptflag" => arm_set_flags as P as usize,
        "_fegetenv" => arm_get_env as P as usize,
        "_fesetenv" => arm_set_env as P as usize,
        "_feholdexcept" => arm_hold as P as usize,
        "_feupdateenv" => arm_update as P as usize,
        "__FE_DFL_ENV" => &raw const ARM_DEFAULT as usize,
        "__FE_DFL_DISABLE_DENORMS_ENV" => &raw const ARM_DEFAULT_WITHOUT_SMALLEST as usize,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::hint::black_box;

    #[test]
    fn a_state_is_kept_and_put_back() {
        let (mut first, mut held) = (USUAL, USUAL);
        get_env(&mut first);
        assert_eq!((hold(&mut held), held), (0, first));
        assert_eq!(mxcsr() & NOTED, 0);
        const DIVISION_BY_ZERO: u32 = 4;
        let _ = black_box(black_box(1.0f64) / black_box(0.0));
        assert_eq!(mxcsr() & NOTED, DIVISION_BY_ZERO);
        update(&held);
        assert_ne!(mxcsr() & DIVISION_BY_ZERO, 0, "what happened since is still noted");
        set_env(&DEFAULT_WITHOUT_SMALLEST);
        assert_eq!(black_box(black_box(f64::MIN_POSITIVE) / black_box(4.0)), 0.0);
        set_env(&DEFAULT);
        assert_ne!(black_box(black_box(f64::MIN_POSITIVE) / black_box(4.0)), 0.0);
        set_env(&first);
    }

    #[test]
    fn arm64_programs_say_it_with_their_numbers() {
        const UP: c_int = 1 << 22;
        const DOWN: c_int = 2 << 22;
        let third = || black_box(black_box(1.0f64) / black_box(3.0));
        arm_set_round(UP);
        let (up, said) = (third(), arm_get_round());
        arm_set_round(DOWN);
        let down = third();
        arm_set_round(0);
        assert!(said == UP && up > down);
        arm_clear(0x1f);
        let _ = black_box(black_box(-1.0f64).sqrt());
        assert_eq!(arm_test(0x1f), 1, "invalid");
        arm_clear(0x1f);
        assert_eq!(arm_test(0x1f), 0);
    }
}
