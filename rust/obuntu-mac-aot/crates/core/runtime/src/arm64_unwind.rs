//! Exceptions in arm64 code. The unwinder of the PC cannot see its frames: they are on a stack of
//! their own, with their registers in memory. This is the same interface (`_Unwind_*`) over
//! them. The app's code uses it, and so does the C++ library, which is pointed here.
//!
//! Each function's frame is described in `__unwind_info` in Apple's compact form, or, where that
//! has no words for it, in `__eh_frame` in DWARF.

use crate::arm64_nest::{self, Nest};
use crate::linker;
use std::ffi::{c_char, c_int, c_void, CStr};
use std::sync::Once;

const PC: usize = 32;
const SP: usize = 31;
const LR: usize = 30;
const FP: usize = 29;

/// The sections of an image that describe its frames, where they are in memory.
#[derive(Clone, Copy)]
pub struct Tables {
    pub base: u64,
    pub end: u64,
    pub info: (u64, usize),
    pub frames: (u64, usize),
}

fn rd32(b: &[u8], at: usize) -> Option<usize> {
    Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?) as usize)
}
fn rd16(b: &[u8], at: usize) -> Option<usize> {
    Some(u16::from_le_bytes(b.get(at..at + 2)?.try_into().ok()?) as usize)
}

/// The last of `count` entries of `size` bytes whose first word is not past `want`.
fn last_before(b: &[u8], at: usize, count: usize, size: usize, want: usize, key: impl Fn(usize) -> usize) -> Option<usize> {
    let (mut low, mut high) = (0, count);
    while low < high {
        let middle = (low + high) / 2;
        if key(rd32(b, at + middle * size)?) <= want { low = middle + 1 } else { high = middle }
    }
    low.checked_sub(1)
}

#[derive(Clone, Copy, Default)]
struct Function {
    start: u64,
    encoding: usize,
    details: u64,
    personality: u64,
    /// Its description in DWARF.
    fde: u64,
}

const HAS_DETAILS: usize = 0x4000_0000;
const MODE: usize = 0x0f00_0000;
const MODE_FRAMELESS: usize = 0x0200_0000;
const MODE_DWARF: usize = 0x0300_0000;
const MODE_FRAME: usize = 0x0400_0000;

/// The function that `pc` is in.
fn find(t: &Tables, pc: u64) -> Option<Function> {
    if t.info.1 == 0 {
        return None;
    }
    // SAFETY: a section of a loaded image.
    let b = unsafe { std::slice::from_raw_parts(t.info.0 as *const u8, t.info.1) };
    let want = (pc - t.base) as usize;
    let (common_at, common) = (rd32(b, 4)?, rd32(b, 8)?);
    let (personalities, index_at, index) = (rd32(b, 12)?, rd32(b, 20)?, rd32(b, 24)?);
    let i = last_before(b, index_at, index, 12, want, |k| k)?;
    let entry = index_at + 12 * i;
    let (first, page) = (rd32(b, entry)?, rd32(b, entry + 4)?);
    if page == 0 {
        return None;
    }
    let (entries, count) = (page + rd16(b, page + 4)?, rd16(b, page + 6)?);
    let (start, encoding) = match rd32(b, page)? {
        2 => {
            let k = last_before(b, entries, count, 8, want, |k| k)?;
            (rd32(b, entries + 8 * k)?, rd32(b, entries + 8 * k + 4)?)
        }
        3 => {
            let k = last_before(b, entries, count, 4, want, |k| first + (k & 0xff_ffff))?;
            let e = rd32(b, entries + 4 * k)?;
            let which = e >> 24;
            let at = if which < common { common_at + 4 * which } else { page + rd16(b, page + 8)? + 4 * (which - common) };
            (first + (e & 0xff_ffff), rd32(b, at)?)
        }
        _ => return None,
    };
    let mut f = Function { start: t.base + start as u64, encoding, ..Default::default() };
    if encoding & HAS_DETAILS != 0 {
        let (from, to) = (rd32(b, entry + 8)?, rd32(b, entry + 12 + 8)?);
        let k = last_before(b, from, to.checked_sub(from)? / 8, 8, start, |k| k)?;
        if rd32(b, from + 8 * k)? == start {
            f.details = t.base + rd32(b, from + 8 * k + 4)? as u64;
        }
    }
    if let Some(which) = (encoding >> 28 & 3).checked_sub(1) {
        // SAFETY: the image's own slot for the function.
        f.personality = unsafe { *((t.base + rd32(b, personalities + 4 * which)? as u64) as *const u64) };
    }
    if encoding & MODE == MODE_DWARF {
        f.fde = t.frames.0 + (encoding & 0xff_ffff) as u64;
        let (_, d) = describe(f.fde)?;
        f.details = d.details;
        f.personality = d.personality;
    }
    Some(f)
}

// ---------------------------------------------------------------- DWARF

struct Reader(u64);
impl Reader {
    fn take<T: Copy>(&mut self) -> T {
        // SAFETY: inside a section of a loaded image.
        let v = unsafe { (self.0 as *const T).read_unaligned() };
        self.0 += std::mem::size_of::<T>() as u64;
        v
    }
    fn unsigned(&mut self) -> u64 {
        let (mut v, mut shift) = (0, 0);
        loop {
            let b: u8 = self.take();
            if shift < 64 {
                v |= (b as u64 & 0x7f) << shift;
            }
            shift += 7;
            if b & 0x80 == 0 {
                return v;
            }
        }
    }
    fn signed(&mut self) -> i64 {
        let (mut v, mut shift) = (0i64, 0);
        loop {
            let b: u8 = self.take();
            if shift < 64 {
                v |= (b as i64 & 0x7f) << shift;
            }
            shift += 7;
            if b & 0x80 == 0 {
                return if shift < 64 && b & 0x40 != 0 { v | -1 << shift } else { v };
            }
        }
    }
    fn pointer(&mut self, how: u8) -> u64 {
        if how == 0xff {
            return 0;
        }
        let here = self.0;
        let v = match how & 0xf {
            1 => self.unsigned(),
            2 => self.take::<u16>() as u64,
            3 => self.take::<u32>() as u64,
            9 => self.signed() as u64,
            10 => self.take::<i16>() as u64,
            11 => self.take::<i32>() as u64,
            _ => self.take::<u64>(),
        };
        if v == 0 {
            return 0;
        }
        let v = if how & 0x70 == 0x10 { v.wrapping_add(here) } else { v };
        // SAFETY: a slot of the image.
        if how & 0x80 != 0 { unsafe { *(v as *const u64) } } else { v }
    }
}

#[derive(Default)]
struct Description {
    start: u64,
    code_step: u64,
    data_step: i64,
    first: (u64, u64),
    then: (u64, u64),
    details: u64,
    personality: u64,
}

fn describe(fde: u64) -> Option<(u64, Description)> {
    let mut r = Reader(fde);
    let len: u32 = r.take();
    let end = r.0 + len as u64;
    let id_at = r.0;
    let back: u32 = r.take();
    if len == 0 || back == 0 {
        return None;
    }
    let mut c = Reader(id_at - back as u64);
    let c_len: u32 = c.take();
    let c_end = c.0 + c_len as u64;
    let _: u32 = c.take();
    let _version: u8 = c.take();
    let mut words = Vec::new();
    loop {
        match c.take::<u8>() {
            0 => break,
            b => words.push(b),
        }
    }
    let mut d = Description { code_step: c.unsigned(), data_step: c.signed(), ..Default::default() };
    c.unsigned(); // the return address's register
    let (mut pointers, mut details) = (0u8, 0xff);
    if words.first() == Some(&b'z') {
        c.unsigned();
        for w in &words[1..] {
            match w {
                b'R' => pointers = c.take(),
                b'L' => details = c.take(),
                b'P' => {
                    let how = c.take();
                    d.personality = c.pointer(how);
                }
                _ => {}
            }
        }
    }
    d.first = (c.0, c_end);
    d.start = r.pointer(pointers);
    r.pointer(pointers & 0xf);
    if words.first() == Some(&b'z') {
        let n = r.unsigned();
        let after = r.0 + n;
        d.details = r.pointer(details);
        r.0 = after;
    }
    d.then = (r.0, end);
    Some((d.start, d))
}

#[derive(Clone, Copy, PartialEq)]
enum Rule {
    Same,
    At(i64),
    Is(i64),
    Register(usize),
    AtResult(u64),
    IsResult(u64),
}

#[derive(Clone)]
struct Row {
    cfa: Rule,
    cfa_register: usize,
    rules: [Rule; 96],
}

fn dwarf_step(f: &Frame, fde: u64) -> Option<Frame> {
    let (_, d) = describe(fde)?;
    let mut row = Row { cfa: Rule::Is(0), cfa_register: SP, rules: [Rule::Same; 96] };
    let mut start = row.clone();
    let mut kept = Vec::new();
    for (n, (at, end)) in [d.first, d.then].into_iter().enumerate() {
        if n == 1 {
            start = row.clone();
        }
        let mut r = Reader(at);
        let mut pc = d.start;
        while r.0 < end && pc < f.x[PC] {
            let op: u8 = r.take();
            let low = (op & 0x3f) as usize;
            let mut set = |reg: u64, rule: Rule| {
                if let Some(slot) = row.rules.get_mut(reg as usize) {
                    *slot = rule;
                }
            };
            match (op >> 6, low) {
                (1, _) => pc += low as u64 * d.code_step,
                (2, _) => set(low as u64, Rule::At(r.unsigned() as i64 * d.data_step)),
                (3, _) => row.rules[low] = start.rules[low],
                (_, 0 | 0x2d) => {}
                (_, 1) => pc = r.take(),
                (_, 2) => pc += r.take::<u8>() as u64 * d.code_step,
                (_, 3) => pc += r.take::<u16>() as u64 * d.code_step,
                (_, 4) => pc += r.take::<u32>() as u64 * d.code_step,
                (_, 5) => {
                    let reg = r.unsigned();
                    set(reg, Rule::At(r.unsigned() as i64 * d.data_step))
                }
                (_, 6) => {
                    let reg = r.unsigned() as usize;
                    row.rules[reg.min(95)] = start.rules[reg.min(95)];
                }
                (_, 7 | 8) => set(r.unsigned(), Rule::Same),
                (_, 9) => {
                    let reg = r.unsigned();
                    set(reg, Rule::Register(r.unsigned() as usize))
                }
                (_, 0xa) => kept.push(row.clone()),
                (_, 0xb) => row = kept.pop()?,
                (_, 0xc) => (row.cfa_register, row.cfa) = (r.unsigned() as usize, Rule::Is(r.unsigned() as i64)),
                (_, 0xd) => row.cfa_register = r.unsigned() as usize,
                (_, 0xe) => row.cfa = Rule::Is(r.unsigned() as i64),
                (_, 0xf) => {
                    row.cfa = Rule::IsResult(r.0);
                    let n = r.unsigned();
                    r.0 += n;
                }
                (_, 0x10 | 0x16) => {
                    let reg = r.unsigned();
                    let at = r.0;
                    set(reg, if low == 0x10 { Rule::AtResult(at) } else { Rule::IsResult(at) });
                    let n = r.unsigned();
                    r.0 += n;
                }
                (_, 0x11) => {
                    let reg = r.unsigned();
                    set(reg, Rule::At(r.signed() * d.data_step))
                }
                (_, 0x12) => (row.cfa_register, row.cfa) = (r.unsigned() as usize, Rule::Is(r.signed() * d.data_step)),
                (_, 0x13) => row.cfa = Rule::Is(r.signed() * d.data_step),
                (_, 0x14) => {
                    let reg = r.unsigned();
                    set(reg, Rule::Is(r.unsigned() as i64 * d.data_step))
                }
                (_, 0x15) => {
                    let reg = r.unsigned();
                    set(reg, Rule::Is(r.signed() * d.data_step))
                }
                (_, 0x2e) => drop(r.unsigned()),
                _ => return None,
            }
        }
    }
    let cfa = match row.cfa {
        Rule::Is(n) if row.cfa_register < 32 => f.x[row.cfa_register].wrapping_add(n as u64),
        Rule::IsResult(at) => evaluate(f, at, None)?,
        _ => return None,
    };
    let mut to = f.clone();
    to.x[SP] = cfa;
    for (reg, rule) in row.rules.iter().enumerate() {
        // SAFETY: the frame that the description is of.
        let load = |at: u64| unsafe { *(at as *const u64) };
        let v = match *rule {
            Rule::Same => continue,
            Rule::At(n) => load(cfa.wrapping_add(n as u64)),
            Rule::Is(n) => cfa.wrapping_add(n as u64),
            Rule::Register(r) => *f.x.get(r)?,
            Rule::AtResult(at) => load(evaluate(f, at, Some(cfa))?),
            Rule::IsResult(at) => evaluate(f, at, Some(cfa))?,
        };
        match reg {
            0..=31 => to.x[reg] = v,
            72..=79 => to.d[reg - 72] = v,
            _ => {}
        }
    }
    to.x[PC] = to.x[LR];
    Some(to)
}

/// The value of a DWARF expression, as far as descriptions of frames use them.
fn evaluate(f: &Frame, at: u64, first: Option<u64>) -> Option<u64> {
    let mut r = Reader(at);
    let end = r.unsigned() + r.0;
    let mut s: Vec<u64> = first.into_iter().collect();
    while r.0 < end {
        let op: u8 = r.take();
        let v = match op {
            0x06 => unsafe { *(s.pop()? as *const u64) },
            0x08 => r.take::<u8>() as u64,
            0x09 => r.take::<i8>() as u64,
            0x0a => r.take::<u16>() as u64,
            0x0b => r.take::<i16>() as u64,
            0x0c => r.take::<u32>() as u64,
            0x0d => r.take::<i32>() as u64,
            0x10 => r.unsigned(),
            0x11 => r.signed() as u64,
            0x12 => *s.last()?,
            0x1a | 0x1c | 0x22 | 0x24 => {
                let (b, a) = (s.pop()?, s.pop()?);
                match op { 0x1a => a & b, 0x1c => a.wrapping_sub(b), 0x22 => a.wrapping_add(b), _ => a << (b & 63) }
            }
            0x23 => s.pop()?.wrapping_add(r.unsigned()),
            0x30..=0x4f => op as u64 - 0x30,
            0x70..=0x8f => f.x[op as usize - 0x70].wrapping_add(r.signed() as u64),
            _ => return None,
        };
        s.push(v);
    }
    s.pop()
}

// ---------------------------------------------------------------- Frames

/// One function's state at the call it is in; what `_Unwind_Context` stands for.
#[derive(Clone)]
pub struct Frame {
    /// `x0` to `x30`, the stack pointer and the program counter.
    x: [u64; 33],
    d: [u64; 8],
    nest: usize,
    f: Function,
}

impl Frame {
    fn at(nests: &[Nest], nest: usize) -> Frame {
        // SAFETY: the context of a stretch on this thread's stack.
        let c = unsafe { &*nests[nest].ctx };
        let mut x = [0; 33];
        x[..32].copy_from_slice(&c.x);
        // It is in a call to this side, which left the way back in the link register.
        x[PC] = c.x[LR];
        Frame { x, d: std::array::from_fn(|i| c.v[8 + i][0]), nest, f: Function::default() }
    }

    /// Looks the function up. Where one stretch of arm64 code ends, goes on in the one before.
    fn settle(mut self, nests: &[Nest]) -> Option<Frame> {
        while arm64_nest::is_end(self.x[PC]) {
            let before = self.nest.checked_sub(1)?;
            if nests[before].ctx == nests[self.nest].ctx {
                // A call from one image to another: the same registers go on.
                self.x[PC] = nests[self.nest].caller;
                self.nest = before;
            } else {
                self = Frame::at(nests, before);
            }
        }
        let t = linker::arm64_tables(self.x[PC] - 1)?;
        self.f = find(&t, self.x[PC] - 1)?;
        Some(self)
    }

    fn step(&self) -> Option<Frame> {
        // SAFETY: the frame that the description is of.
        let load = |at: u64| unsafe { *(at as *const u64) };
        let mut to = self.clone();
        let mut at = match self.f.encoding & MODE {
            MODE_DWARF => return dwarf_step(self, self.f.fde),
            MODE_FRAME => {
                let fp = self.x[FP];
                (to.x[FP], to.x[PC], to.x[SP]) = (load(fp), load(fp + 8), fp + 16);
                fp - 8
            }
            MODE_FRAMELESS => {
                let size = (self.f.encoding >> 12 & 0xfff) as u64 * 16;
                (to.x[PC], to.x[SP]) = (self.x[LR], self.x[SP] + size);
                (self.x[SP] + size).wrapping_sub(8)
            }
            _ => return None,
        };
        let mut next = || {
            at -= 8;
            load(at + 8)
        };
        for pair in 0..5 {
            if self.f.encoding >> pair & 1 != 0 {
                (to.x[19 + 2 * pair], to.x[20 + 2 * pair]) = (next(), next());
            }
        }
        for pair in 0..4 {
            if self.f.encoding >> (8 + pair) & 1 != 0 {
                (to.d[2 * pair], to.d[2 * pair + 1]) = (next(), next());
            }
        }
        to.x[LR] = to.x[PC];
        Some(to)
    }

    fn next(&self, nests: &[Nest]) -> Option<Frame> {
        self.step()?.settle(nests)
    }

    /// Goes on in this function.
    fn install(self, nests: &[Nest]) -> ! {
        // SAFETY: as in `at`.
        let c = unsafe { &mut *nests[self.nest].ctx };
        c.x.copy_from_slice(&self.x[..32]);
        (0..8).for_each(|i| c.v[8 + i][0] = self.d[i]);
        arm64_nest::go_on(self.nest, self.x[PC])
    }
}

fn first(nests: &[Nest]) -> Option<Frame> {
    Frame::at(nests, nests.len().checked_sub(1)?).settle(nests)
}

// ---------------------------------------------------------------- The interface

#[repr(C)]
pub struct Exception {
    class: u64,
    cleanup: u64,
    /// The function to ask at each frame when unwinding is forced, else 0.
    stop: u64,
    /// The handler's frame, or what to pass to `stop`.
    found: u64,
}

const NO_REASON: c_int = 0;
const FATAL_PHASE_2: c_int = 2;
const FATAL_PHASE_1: c_int = 3;
const END_OF_STACK: c_int = 5;
const HANDLER_FOUND: c_int = 6;
const INSTALL: c_int = 7;
const CONTINUE: c_int = 8;

const SEARCH: c_int = 1;
const CLEANUP: c_int = 2;
const HANDLER_FRAME: c_int = 4;
const FORCED: c_int = 8;
const AT_END: c_int = 16;

/// Asks a function of the app or of the C++ library; both take the same arguments.
fn ask(f: u64, actions: c_int, ue: *mut Exception, frame: *mut Frame, more: u64) -> c_int {
    // SAFETY: an exception being thrown.
    let class = unsafe { (*ue).class };
    obuntu_abi_darwin::guest_call::call_c(f as usize, &[1, actions as u64, class, ue as u64, frame as u64, more]) as c_int
}

extern "C" fn raise(ue: *mut Exception) -> c_int {
    let nests = arm64_nest::all();
    let mut at = first(&nests);
    // SAFETY: the caller's exception.
    let e = unsafe { &mut *ue };
    loop {
        let Some(mut f) = at else { return END_OF_STACK };
        if f.f.personality != 0 {
            match ask(f.f.personality, SEARCH, ue, &mut f, 0) {
                HANDLER_FOUND => {
                    (e.stop, e.found) = (0, f.x[SP]);
                    break;
                }
                CONTINUE => {}
                _ => return FATAL_PHASE_1,
            }
        }
        at = f.next(&nests);
    }
    clean_up(ue, &nests)
}

/// Runs what each frame has to do on the way to the handler, and then the handler.
fn clean_up(ue: *mut Exception, nests: &[Nest]) -> c_int {
    // SAFETY: as above.
    let found = unsafe { (*ue).found };
    let mut at = first(nests);
    while let Some(mut f) = at {
        let here = f.x[SP] == found;
        if f.f.personality != 0 {
            match ask(f.f.personality, CLEANUP | if here { HANDLER_FRAME } else { 0 }, ue, &mut f, 0) {
                INSTALL => f.install(nests),
                CONTINUE if !here => {}
                _ => return FATAL_PHASE_2,
            }
        }
        at = f.next(nests);
    }
    END_OF_STACK
}

extern "C" fn force(ue: *mut Exception, stop: u64, argument: u64) -> c_int {
    // SAFETY: as above.
    unsafe { ((*ue).stop, (*ue).found) = (stop, argument) };
    forced(ue)
}

fn forced(ue: *mut Exception) -> c_int {
    let nests = arm64_nest::all();
    // SAFETY: as above.
    let (stop, argument) = unsafe { ((*ue).stop, (*ue).found) };
    let mut at = first(&nests);
    let mut last = None;
    while let Some(mut f) = at {
        if ask(stop, CLEANUP | FORCED, ue, &mut f, argument) != NO_REASON {
            return FATAL_PHASE_2;
        }
        if f.f.personality != 0 {
            match ask(f.f.personality, CLEANUP | FORCED, ue, &mut f, 0) {
                INSTALL => f.install(&nests),
                CONTINUE => {}
                _ => return FATAL_PHASE_2,
            }
        }
        at = f.next(&nests);
        last = Some(f);
    }
    if let Some(mut f) = last {
        f.x[SP] = 0;
        ask(stop, CLEANUP | FORCED | AT_END, ue, &mut f, argument);
    }
    END_OF_STACK
}

extern "C" fn resume(ue: *mut Exception) -> ! {
    // SAFETY: as above.
    if unsafe { (*ue).stop } != 0 {
        forced(ue);
    } else {
        clean_up(ue, &arm64_nest::all());
    }
    eprintln!("[obuntu-mac-aot] an exception has nowhere to go on to");
    std::process::abort()
}

extern "C" fn resume_or_rethrow(ue: *mut Exception) -> c_int {
    // SAFETY: as above.
    if unsafe { (*ue).stop } == 0 { raise(ue) } else { forced(ue) }
}

extern "C" fn delete(ue: *mut Exception) {
    const FOREIGN: u64 = 1;
    // SAFETY: as above.
    let cleanup = unsafe { (*ue).cleanup };
    if cleanup != 0 {
        obuntu_abi_darwin::guest_call::call_c(cleanup as usize, &[FOREIGN, ue as u64]);
    }
}

extern "C" fn backtrace(each: u64, argument: u64) -> c_int {
    let nests = arm64_nest::all();
    let mut at = first(&nests);
    while let Some(mut f) = at {
        let r = obuntu_abi_darwin::guest_call::call_c(each as usize, &[&raw mut f as u64, argument]) as c_int;
        if r != NO_REASON {
            return FATAL_PHASE_1;
        }
        at = f.next(&nests);
    }
    END_OF_STACK
}

extern "C" fn get_register(f: &Frame, i: c_int) -> u64 {
    f.x.get(i as usize).copied().unwrap_or(0)
}
extern "C" fn set_register(f: &mut Frame, i: c_int, v: u64) {
    if let Some(x) = f.x.get_mut(i as usize) {
        *x = v;
    }
}
extern "C" fn get_pc(f: &Frame) -> u64 {
    f.x[PC]
}
extern "C" fn get_pc_info(f: &Frame, before: *mut c_int) -> u64 {
    // SAFETY: the caller's variable.
    unsafe { *before = 0 };
    f.x[PC]
}
extern "C" fn set_pc(f: &mut Frame, v: u64) {
    f.x[PC] = v;
}
extern "C" fn get_cfa(f: &Frame) -> u64 {
    f.x[SP]
}
extern "C" fn get_start(f: &Frame) -> u64 {
    f.f.start
}
extern "C" fn get_details(f: &Frame) -> u64 {
    f.f.details
}
extern "C" fn get_no_base(_: &Frame) -> u64 {
    0 // addresses are never relative to these on a Mac
}
extern "C" fn find_function(pc: u64) -> u64 {
    linker::arm64_tables(pc).and_then(|t| find(&t, pc)).map_or(0, |f| f.start)
}

fn table() -> [(&'static CStr, usize); 17] {
    [
        (c"_Unwind_RaiseException", raise as *const () as usize),
        (c"_Unwind_ForcedUnwind", force as *const () as usize),
        (c"_Unwind_Resume", resume as *const () as usize),
        (c"_Unwind_Resume_or_Rethrow", resume_or_rethrow as *const () as usize),
        (c"_Unwind_DeleteException", delete as *const () as usize),
        (c"_Unwind_Backtrace", backtrace as *const () as usize),
        (c"_Unwind_GetGR", get_register as *const () as usize),
        (c"_Unwind_SetGR", set_register as *const () as usize),
        (c"_Unwind_GetIP", get_pc as *const () as usize),
        (c"_Unwind_GetIPInfo", get_pc_info as *const () as usize),
        (c"_Unwind_SetIP", set_pc as *const () as usize),
        (c"_Unwind_GetCFA", get_cfa as *const () as usize),
        (c"_Unwind_GetRegionStart", get_start as *const () as usize),
        (c"_Unwind_GetLanguageSpecificData", get_details as *const () as usize),
        (c"_Unwind_GetTextRelBase", get_no_base as *const () as usize),
        (c"_Unwind_GetDataRelBase", get_no_base as *const () as usize),
        (c"_Unwind_FindEnclosingFunction", find_function as *const () as usize),
    ]
}

/// The function an arm64 app gets for one of these names.
pub fn symbol(name: &str) -> Option<usize> {
    let name = name.strip_prefix("__Unwind_")?;
    table().iter().find(|t| t.0.to_bytes().strip_prefix(b"_Unwind_") == Some(name.as_bytes())).map(|t| t.1)
}

/// Points the C++ library here, which looks for handlers through this interface. Only its own
/// references change: the rest of the engine keeps the unwinder of the PC.
pub fn adopt_cxx_library() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        extern "C" {
            fn dlopen(name: *const c_char, flags: c_int) -> *mut c_void;
            fn mprotect(at: *mut u8, len: usize, prot: c_int) -> c_int;
        }
        #[repr(C)]
        struct LinkMap {
            base: u64,
            name: *const c_char,
            dynamic: *const [u64; 2],
        }
        const NOW_AND_GLOBAL: c_int = 0x102;
        // SAFETY: walks the tables of a library that is loaded, as the loader itself does.
        unsafe {
            let map = dlopen(c"libc++abi.so.1".as_ptr(), NOW_AND_GLOBAL).cast::<LinkMap>();
            if map.is_null() {
                return;
            }
            let (mut entry, mut found) = ((*map).dynamic, [0u64; 40]);
            while (*entry)[0] != 0 {
                if let Some(f) = found.get_mut((*entry)[0] as usize) {
                    *f = (*entry)[1];
                }
                entry = entry.add(1);
            }
            let (strings, symbols) = (found[5], found[6]);
            for (at, len) in [(found[23], found[2]), (found[7], found[8])] {
                for i in 0..len / 24 {
                    let [slot, info, _] = *((at + i * 24) as *const [u64; 3]);
                    const SLOT: u64 = 7;
                    const GLOBAL: u64 = 6;
                    if ![SLOT, GLOBAL].contains(&(info & 0xffff_ffff)) {
                        continue;
                    }
                    let name = *((symbols + (info >> 32) * 24) as *const u32) as u64;
                    let name = CStr::from_ptr((strings + name) as *const c_char);
                    let Some((_, ours)) = table().into_iter().find(|t| t.0 == name) else { continue };
                    let slot = (*map).base + slot;
                    mprotect((slot & !4095) as *mut u8, 4096, 3);
                    *(slot as *mut usize) = ours;
                }
            }
        }
    });
}
