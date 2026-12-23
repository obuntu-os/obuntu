//! Zero-cost Objective-C exceptions (`@throw` / `@try` / `@catch` / `@finally`) for x86_64.
//!
//! Mac code carries Itanium landing pads: a personality routine plus a language-specific
//! data area (LSDA) per function. `unwind_mac` registers those with the host unwinder
//! (`libgcc_s.so.1`), and this module supplies the Objective-C half: the thrown object,
//! `__objc_personality_v0`, the exception type descriptors `@catch` compares against, and
//! the begin/end/rethrow calls a landing pad makes.
//!
//! An Objective-C exception is its own `_Unwind_Exception` with class `CLNGOBJC`. C++ sees
//! it as a foreign exception, so `catch (...)` and destructors work on it. C++ exceptions
//! that reach an Objective-C++ frame are handed to the C++ personality.

use super::abi::{self, read_u64};
use std::cell::Cell;
use std::collections::HashMap;
use std::ffi::{c_char, c_int, c_void};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, Once, OnceLock};

type Reason = c_int;
const FATAL_PHASE2_ERROR: Reason = 2;
const FATAL_PHASE1_ERROR: Reason = 3;
const HANDLER_FOUND: Reason = 6;
const INSTALL_CONTEXT: Reason = 7;
const CONTINUE_UNWIND: Reason = 8;

const UA_SEARCH_PHASE: c_int = 1;
const UA_FORCE_UNWIND: c_int = 8;

/// x86_64 registers a landing pad receives the exception and the selector in (rax, rdx).
const EH_RETURN_EXCEPTION: c_int = 0;
const EH_RETURN_SELECTOR: c_int = 1;

/// Vendor "CLNG", language "OBJC".
const OBJC_CLASS: u64 = u64::from_be_bytes(*b"CLNGOBJC");

#[repr(C, align(16))]
pub struct UnwindException {
    class: u64,
    cleanup: Option<extern "C" fn(Reason, *mut UnwindException)>,
    private: [u64; 2],
}

#[repr(C)]
struct ObjcException {
    unwind: UnwindException,
    /// Retained.
    obj: u64,
    /// `objc_begin_catch` calls not yet matched by `objc_end_catch`.
    handlers: u32,
    /// Raised and not caught yet, so the last `objc_end_catch` must not free it.
    in_flight: bool,
}

type Personality = unsafe extern "C" fn(c_int, c_int, u64, *mut UnwindException, *mut c_void) -> Reason;

extern "C" {
    fn _Unwind_GetLanguageSpecificData(ctx: *mut c_void) -> *const u8;
    fn _Unwind_GetRegionStart(ctx: *mut c_void) -> u64;
    fn _Unwind_GetIPInfo(ctx: *mut c_void, before_insn: *mut c_int) -> u64;
    fn _Unwind_GetIP(ctx: *mut c_void) -> u64;
    fn _Unwind_Backtrace(f: extern "C" fn(*mut c_void, *mut Vec<u64>) -> Reason, arg: *mut Vec<u64>) -> Reason;
    fn _Unwind_SetGR(ctx: *mut c_void, reg: c_int, value: u64);
    fn _Unwind_SetIP(ctx: *mut c_void, ip: u64);
    fn dlsym(h: *mut c_void, name: *const c_char) -> *mut c_void;
    fn _exit(c: i32) -> !;
}

// ---------------------------------------------------------------- exception type descriptors

/// `struct objc_typeinfo`, laid out as a C++ `std::type_info` so it can share an LSDA with
/// C++ types.
#[repr(C)]
struct TypeInfo {
    vtable: u64,
    name: u64,
    cls: u64,
}

/// `_objc_ehtype_vtable`: offset-to-top, type info, then the virtual functions. The C++
/// personality calls slot 4 (`can_catch` in libc++abi, `__do_catch` in libstdc++) when a C++
/// exception passes an `@catch`; an Objective-C type never catches one.
#[repr(transparent)]
struct Vtable([*const (); 9]);
unsafe impl Sync for Vtable {}

extern "C" fn type_dtor(_: u64) {}
extern "C" fn type_never(_: u64, _: u64, _: u64, _: u64) -> u64 {
    0
}

static EHTYPE_VTABLE: Vtable = Vtable([
    std::ptr::null(),
    &raw const EHTYPE_VTABLE as *const (),
    type_dtor as *const (),
    type_dtor as *const (),
    type_never as *const (),
    type_never as *const (),
    type_never as *const (),
    type_never as *const (),
    type_never as *const (),
]);

pub fn ehtype_vtable() -> u64 {
    &raw const EHTYPE_VTABLE as u64
}

/// What a descriptor's first word holds: compilers bind it to `_objc_ehtype_vtable + 16`.
fn ehtype_vptr() -> u64 {
    ehtype_vtable() + 16
}

fn leak_type(name: &str, cls: u64) -> u64 {
    let t = TypeInfo { vtable: ehtype_vptr(), name: super::leak_str(name), cls };
    Box::leak(Box::new(t)) as *const TypeInfo as u64
}

/// `_OBJC_EHTYPE_id`: matches every Objective-C object.
pub fn ehtype_id() -> u64 {
    static T: OnceLock<u64> = OnceLock::new();
    *T.get_or_init(|| leak_type("id", 0))
}

/// `_OBJC_EHTYPE_$_<name>` for a class that lives on the system side.
pub fn ehtype_for_class(name: &str) -> u64 {
    static TYPES: OnceLock<Mutex<HashMap<String, u64>>> = OnceLock::new();
    let cls = super::bind_class(name);
    let mut g = TYPES.get_or_init(Default::default).lock().unwrap();
    *g.entry(name.to_string()).or_insert_with(|| leak_type(name, cls))
}

/// Foundation also answers for `_OBJC_EHTYPE_$_NSException`, ahead of this module, with a cell
/// that is not a type descriptor. Point an image's imports of it at the real one: `@catch`
/// needs its class, and the C++ personality calls through its vtable.
pub fn bind_exception_types(sects: &[super::Section]) {
    static CELL: OnceLock<(u64, u64)> = OnceLock::new();
    let &(theirs, ours) = CELL.get_or_init(|| {
        let theirs = crate::frameworks::foundation::resolve("_OBJC_EHTYPE_$_NSException").unwrap_or(0);
        (theirs, ehtype_for_class("NSException"))
    });
    if theirs == 0 || theirs == ours {
        return;
    }
    for s in sects.iter().filter(|s| s.sect == "__got") {
        for slot in (s.addr..s.addr + (s.size & !7)).step_by(8) {
            if read_u64(slot) == theirs {
                abi::write_u64(slot, ours);
            }
        }
    }
}

/// Whether the catch clause type `ti` (0 for `@catch (...)`) catches the Objective-C `obj`.
fn type_catches(ti: u64, obj: u64) -> bool {
    if ti == 0 || ti == ehtype_id() {
        return true;
    }
    // Anything else in an Objective-C++ table is a C++ type.
    if read_u64(ti) != ehtype_vptr() {
        return false;
    }
    let cls = read_u64(ti + 16);
    obj != 0 && cls != 0 && super::ns_is_kind(obj, 0, cls) != 0
}

// ---------------------------------------------------------------- LSDA

const PE_OMIT: u8 = 0xff;

struct Reader(*const u8);

impl Reader {
    unsafe fn take<T: Copy>(&mut self) -> T {
        let v = (self.0 as *const T).read_unaligned();
        self.0 = self.0.add(std::mem::size_of::<T>());
        v
    }
    unsafe fn uleb(&mut self) -> u64 {
        let (mut v, mut shift) = (0u64, 0u32);
        loop {
            let b: u8 = self.take();
            if shift < 64 {
                v |= ((b & 0x7f) as u64) << shift;
            }
            shift += 7;
            if b & 0x80 == 0 {
                return v;
            }
        }
    }
    unsafe fn sleb(&mut self) -> i64 {
        let (mut v, mut shift) = (0i64, 0u32);
        loop {
            let b: u8 = self.take();
            if shift < 64 {
                v |= ((b & 0x7f) as i64) << shift;
            }
            shift += 7;
            if b & 0x80 == 0 {
                if shift < 64 && b & 0x40 != 0 {
                    v |= -1i64 << shift;
                }
                return v;
            }
        }
    }
    /// A `DW_EH_PE_*` encoded pointer. `None` for an encoding Mach-O x86_64 does not use.
    unsafe fn encoded(&mut self, enc: u8, func: u64) -> Option<u64> {
        let at = self.0 as u64;
        let mut v = match enc & 0x0f {
            0x00 | 0x04 | 0x0c => self.take::<u64>(),
            0x01 => self.uleb(),
            0x02 => self.take::<u16>() as u64,
            0x03 => self.take::<u32>() as u64,
            0x09 => self.sleb() as u64,
            0x0a => self.take::<i16>() as u64,
            0x0b => self.take::<i32>() as u64,
            _ => return None,
        };
        if v == 0 {
            return Some(0);
        }
        v = v.wrapping_add(match enc & 0x70 {
            0x00 => 0,
            0x10 => at,
            0x40 => func,
            _ => return None,
        });
        Some(if enc & 0x80 != 0 { read_u64(v) } else { v })
    }
}

#[derive(Debug, PartialEq)]
enum Action {
    /// The call cannot be unwound through, or the table is malformed.
    Terminate,
    /// Nothing to do in this frame.
    Continue,
    Cleanup { pad: u64 },
    Catch { pad: u64, selector: i64 },
}

struct TypeTable {
    base: u64,
    enc: u8,
    func: u64,
}

impl TypeTable {
    unsafe fn entry(&self, index: u64) -> Option<u64> {
        let size = match self.enc & 0x0f {
            0x00 | 0x04 | 0x0c => 8,
            0x02 | 0x0a => 2,
            0x03 | 0x0b => 4,
            _ => return None,
        };
        if self.base == 0 {
            return None;
        }
        Reader((self.base - index * size) as *const u8).encoded(self.enc, self.func)
    }
}

/// Look `ip` (an address inside the calling instruction) up in a function's LSDA.
/// `catches` decides a catch clause from its type; with `cleanups_only`, catch clauses and
/// exception specifications are skipped.
unsafe fn find_action(lsda: *const u8, func: u64, ip: u64, cleanups_only: bool, catches: &dyn Fn(u64) -> bool) -> Action {
    find_action_inner(lsda, func, ip, cleanups_only, catches).unwrap_or(Action::Terminate)
}

unsafe fn find_action_inner(lsda: *const u8, func: u64, ip: u64, cleanups_only: bool, catches: &dyn Fn(u64) -> bool) -> Option<Action> {
    let mut r = Reader(lsda);
    let lp_enc: u8 = r.take();
    let lp_start = if lp_enc == PE_OMIT { func } else { r.encoded(lp_enc, func)? };
    let tt_enc: u8 = r.take();
    let mut types = TypeTable { base: 0, enc: tt_enc, func };
    if tt_enc != PE_OMIT {
        let off = r.uleb();
        types.base = r.0 as u64 + off;
    }
    let cs_enc: u8 = r.take();
    let cs_len = r.uleb();
    let actions = r.0.add(cs_len as usize);

    while r.0 < actions {
        // Call-site fields are plain offsets: only the value format of the encoding applies.
        let start = r.encoded(cs_enc & 0x0f, func)?;
        let len = r.encoded(cs_enc & 0x0f, func)?;
        let pad = r.encoded(cs_enc & 0x0f, func)?;
        let action = r.uleb();
        if ip < func + start {
            break; // sorted by start
        }
        if ip >= func + start + len {
            continue;
        }
        if pad == 0 {
            return Some(Action::Continue);
        }
        let pad = lp_start + pad;
        if action == 0 {
            return Some(Action::Cleanup { pad });
        }
        let mut cleanup = false;
        let mut rec = Reader(actions.add(action as usize - 1));
        loop {
            let filter = rec.sleb();
            let next_from = rec.0;
            let next = rec.sleb();
            if filter == 0 {
                cleanup = true;
            } else if !cleanups_only {
                let hit = if filter > 0 {
                    catches(types.entry(filter as u64)?)
                } else {
                    !spec_allows(&types, filter, catches)?
                };
                if hit {
                    return Some(Action::Catch { pad, selector: filter });
                }
            }
            if next == 0 {
                break;
            }
            rec = Reader(next_from.offset(next as isize));
        }
        return Some(if cleanup { Action::Cleanup { pad } } else { Action::Continue });
    }
    // No entry: the compiler treated this call as one that never throws.
    Some(Action::Terminate)
}

/// A C++ `throw(A, B)` list: zero-terminated type indices after the type table.
unsafe fn spec_allows(types: &TypeTable, filter: i64, catches: &dyn Fn(u64) -> bool) -> Option<bool> {
    if types.base == 0 {
        return None;
    }
    let mut r = Reader((types.base + (-filter - 1) as u64) as *const u8);
    loop {
        match r.uleb() {
            0 => return Some(false),
            i if catches(types.entry(i)?) => return Some(true),
            _ => {}
        }
    }
}

// ---------------------------------------------------------------- personality routines

/// A libc++abi entry point: the copy Mac C++ code is bound to, else whatever the process has.
fn cxxabi(mac_name: &'static str) -> Option<u64> {
    crate::frameworks::libcxx::resolve(mac_name).or_else(|| {
        let c = std::ffi::CString::new(&mac_name[1..]).ok()?;
        let a = unsafe { dlsym(std::ptr::null_mut(), c.as_ptr()) } as u64;
        (a != 0).then_some(a)
    })
}

fn cxx_personality() -> Option<Personality> {
    static P: OnceLock<Option<Personality>> = OnceLock::new();
    *P.get_or_init(|| cxxabi("___gxx_personality_v0").map(|a| unsafe { std::mem::transmute::<u64, Personality>(a) }))
}

/// `__objc_personality_v0`.
#[no_mangle]
pub unsafe extern "C" fn obuntu_objc_personality_v0(version: c_int, actions: c_int, class: u64, exc: *mut UnwindException, ctx: *mut c_void) -> Reason {
    let search = actions & UA_SEARCH_PHASE != 0;
    let fatal = if search { FATAL_PHASE1_ERROR } else { FATAL_PHASE2_ERROR };
    if version != 1 || exc.is_null() || ctx.is_null() {
        return fatal;
    }
    if class != OBJC_CLASS {
        return match cxx_personality() {
            Some(p) => p(version, actions, class, exc, ctx),
            None => fatal,
        };
    }
    let lsda = _Unwind_GetLanguageSpecificData(ctx);
    if lsda.is_null() {
        return CONTINUE_UNWIND;
    }
    let func = _Unwind_GetRegionStart(ctx);
    let mut before_insn = 0;
    let mut ip = _Unwind_GetIPInfo(ctx, &mut before_insn);
    if before_insn == 0 {
        ip -= 1; // a return address: step back into the call
    }
    let obj = (*(exc as *const ObjcException)).obj;
    let forced = actions & UA_FORCE_UNWIND != 0;
    let (pad, selector) = match find_action(lsda, func, ip, forced, &|ti| type_catches(ti, obj)) {
        Action::Terminate => return fatal,
        Action::Continue => return CONTINUE_UNWIND,
        Action::Cleanup { .. } if search => return CONTINUE_UNWIND,
        Action::Catch { .. } if search => return HANDLER_FOUND,
        Action::Cleanup { pad } => (pad, 0),
        Action::Catch { pad, selector } => (pad, selector),
    };
    _Unwind_SetGR(ctx, EH_RETURN_EXCEPTION, exc as u64);
    _Unwind_SetGR(ctx, EH_RETURN_SELECTOR, selector as u64);
    _Unwind_SetIP(ctx, pad);
    INSTALL_CONTEXT
}

static RUST_PERSONALITY: AtomicU64 = AtomicU64::new(0);

fn is_cxx_class(class: u64) -> bool {
    // "xxxxC++\0", and "xxxxC++\1" for a dependent exception, from any vendor.
    (class & 0xffff_ff00) == (u32::from_be_bytes(*b"C++\0") as u64)
}

/// Personality for this program's own Rust frames. On macOS the frameworks between a throw and
/// its `@catch` (`-raise`, enumeration, notification delivery, ...) are Objective-C and unwind;
/// here they are Rust `extern "C"` functions, whose landing pads abort the process. Application
/// exceptions pass over those frames instead, like `longjmp`: their destructors do not run.
/// Rust panics keep Rust's own rules.
unsafe extern "C" fn rust_frame_personality(version: c_int, actions: c_int, class: u64, exc: *mut UnwindException, ctx: *mut c_void) -> Reason {
    if class == OBJC_CLASS || is_cxx_class(class) {
        return CONTINUE_UNWIND;
    }
    let rust: Personality = std::mem::transmute(RUST_PERSONALITY.load(Ordering::Relaxed));
    rust(version, actions, class, exc, ctx)
}

/// Every Rust frame's unwind entry finds its personality through one pointer in `.data`,
/// which this redirects. Called for each loaded image and before each throw.
pub fn install() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| unsafe {
        let cell: *const AtomicU64;
        std::arch::asm!("lea {}, [rip + DW.ref.rust_eh_personality]", out(reg) cell, options(nomem, nostack, preserves_flags));
        RUST_PERSONALITY.store((*cell).load(Ordering::Relaxed), Ordering::Relaxed);
        (*cell).store(rust_frame_personality as *const () as u64, Ordering::Release);
    });
}

// ---------------------------------------------------------------- throw, catch, rethrow

extern "C" {
    /// `objc_exception_throw`
    pub fn obuntu_objc_exception_throw(obj: u64) -> !;
    /// `objc_exception_rethrow`
    pub fn obuntu_objc_exception_rethrow() -> !;
}

// The two functions that raise are assembly so that the frame the unwinder starts from has
// unwind information and no Rust personality. `_Unwind_RaiseException` returns only when
// nothing catches the exception; the stack is still intact then.
std::arch::global_asm!(
    ".text",
    ".balign 16",
    ".globl obuntu_objc_exception_throw",
    ".type obuntu_objc_exception_throw, @function",
    "obuntu_objc_exception_throw:",
    ".cfi_startproc",
    "    pushq %rbp",
    "    .cfi_def_cfa_offset 16",
    "    .cfi_offset %rbp, -16",
    "    movq %rsp, %rbp",
    "    .cfi_def_cfa_register %rbp",
    "    pushq %rbx",
    "    subq $8, %rsp",
    "    .cfi_offset %rbx, -24",
    "    call obuntu_objc_exception_prepare",
    "    movq %rax, %rbx",
    "    movq %rax, %rdi",
    "    call _Unwind_RaiseException@PLT",
    "    movq %rbx, %rdi",
    "    call obuntu_objc_exception_uncaught",
    "    ud2",
    ".cfi_endproc",
    ".size obuntu_objc_exception_throw, . - obuntu_objc_exception_throw",
    ".balign 16",
    ".globl obuntu_objc_exception_rethrow",
    ".type obuntu_objc_exception_rethrow, @function",
    "obuntu_objc_exception_rethrow:",
    ".cfi_startproc",
    "    pushq %rbp",
    "    .cfi_def_cfa_offset 16",
    "    .cfi_offset %rbp, -16",
    "    movq %rsp, %rbp",
    "    .cfi_def_cfa_register %rbp",
    "    pushq %rbx",
    "    subq $8, %rsp",
    "    .cfi_offset %rbx, -24",
    "    call obuntu_objc_rethrow_prepare",
    "    testq %rax, %rax",
    "    jz 2f",
    "    movq %rax, %rbx",
    "    movq %rax, %rdi",
    "    call _Unwind_RaiseException@PLT",
    "    movq %rbx, %rdi",
    "    call obuntu_objc_exception_uncaught",
    "    ud2",
    "2:  call *%rdx",
    "    ud2",
    ".cfi_endproc",
    ".size obuntu_objc_exception_rethrow, . - obuntu_objc_exception_rethrow",
    options(att_syntax)
);

/// What a thread is currently handling, innermost first: one entry per `objc_begin_catch`.
struct Caught {
    /// 0 for an exception libc++abi owns.
    exc: *mut ObjcException,
    outer: *mut Caught,
}

thread_local! {
    // A bare pointer: usable from thread-exit destructors, where `@try` blocks also run.
    static CAUGHT: Cell<*mut Caught> = const { Cell::new(std::ptr::null_mut()) };
}

extern "C" fn foreign_delete(_: Reason, exc: *mut UnwindException) {
    // C++ `catch (...)` is done with it; an enclosing @catch may still hold it.
    unsafe {
        let exc = exc as *mut ObjcException;
        (*exc).in_flight = false;
        destroy_if_unused(exc);
    }
}

unsafe fn destroy_if_unused(exc: *mut ObjcException) {
    if (*exc).handlers == 0 && !(*exc).in_flight {
        let obj = (*exc).obj;
        drop(Box::from_raw(exc));
        super::mem::objc_release(obj);
    }
}

#[no_mangle]
extern "C" fn obuntu_objc_exception_prepare(obj: u64) -> *mut ObjcException {
    crate::unwind_mac::ensure_registered();
    install();
    let pre = super::EXC_PREPROCESSOR.load(Ordering::Acquire);
    let obj = if pre != 0 {
        let f: unsafe extern "C" fn(u64) -> u64 = unsafe { std::mem::transmute(pre) };
        unsafe { f(obj) }
    } else {
        obj
    };
    if std::env::var_os("OBUNTU_MAC_DEBUG").is_some() {
        eprintln!("obuntu-mac: objc exception thrown: {}", describe(obj));
    }
    Box::into_raw(Box::new(ObjcException {
        unwind: UnwindException { class: OBJC_CLASS, cleanup: Some(foreign_delete), private: [0; 2] },
        obj: super::mem::objc_retain(obj),
        handlers: 0,
        in_flight: true,
    }))
}

#[repr(C)]
struct Rethrow {
    exc: *mut ObjcException,
    cxa_rethrow: u64,
}

#[no_mangle]
extern "C" fn obuntu_objc_rethrow_prepare() -> Rethrow {
    crate::unwind_mac::ensure_registered();
    let top = CAUGHT.get();
    if top.is_null() {
        eprintln!("obuntu-mac: objc_exception_rethrow called with no exception being handled");
        unsafe { _exit(127) }
    }
    let exc = unsafe { (*top).exc };
    if exc.is_null() {
        // `@throw;` of a C++ exception caught by `@catch (...)`.
        let cxa_rethrow = cxxabi("___cxa_rethrow").expect("libc++abi caught this exception");
        return Rethrow { exc, cxa_rethrow };
    }
    unsafe { (*exc).in_flight = true };
    Rethrow { exc, cxa_rethrow: 0 }
}

/// `objc_begin_catch`: returns the caught object.
pub unsafe extern "C" fn objc_begin_catch(exc: *mut UnwindException) -> u64 {
    let (held, value) = if (*exc).class == OBJC_CLASS {
        let e = exc as *mut ObjcException;
        (*e).handlers += 1;
        (*e).in_flight = false;
        (e, (*e).obj)
    } else {
        let begin: unsafe extern "C" fn(*mut UnwindException) -> u64 =
            std::mem::transmute(cxxabi("___cxa_begin_catch").expect("a C++ exception needs libc++abi"));
        (std::ptr::null_mut(), begin(exc))
    };
    let outer = CAUGHT.get();
    CAUGHT.set(Box::into_raw(Box::new(Caught { exc: held, outer })));
    value
}

/// `objc_end_catch`: leaves the innermost handler and releases its exception.
pub unsafe extern "C" fn objc_end_catch() {
    let top = CAUGHT.get();
    if top.is_null() {
        return;
    }
    let top = Box::from_raw(top);
    CAUGHT.set(top.outer);
    if top.exc.is_null() {
        let end: unsafe extern "C" fn() = std::mem::transmute(cxxabi("___cxa_end_catch").expect("libc++abi began this catch"));
        end();
    } else {
        (*top.exc).handlers -= 1;
        destroy_if_unused(top.exc);
    }
}

fn describe(obj: u64) -> String {
    let text = |name: &str| {
        if obj == 0 || super::ns_responds(obj, 0, super::selector(name)) == 0 {
            return String::new();
        }
        let s = unsafe { super::msg_send(obj, name, &[]) };
        crate::frameworks::corefoundation::cf::bridge::str_text(s as _).unwrap_or_default()
    };
    format!("{obj:#x} ({}) name={:?} reason={:?}", super::class_name_of_object(obj), text("name"), text("reason"))
}

extern "C" fn collect_frame(ctx: *mut c_void, out: *mut Vec<u64>) -> Reason {
    let out = unsafe { &mut *out };
    out.push(unsafe { _Unwind_GetIP(ctx) });
    if out.len() < 64 { 0 } else { FATAL_PHASE1_ERROR }
}

/// No frame catches the exception: report it, run the program's uncaught-exception handler, stop.
#[no_mangle]
unsafe extern "C" fn obuntu_objc_exception_uncaught(exc: *mut ObjcException) -> ! {
    // The handler is program code and can throw too; that ends the process rather than recursing.
    static HANDLING: AtomicBool = AtomicBool::new(false);
    let obj = (*exc).obj;
    eprintln!("obuntu-mac: uncaught objc exception: {}", describe(obj));
    if HANDLING.swap(true, Ordering::AcqRel) {
        _exit(127)
    }
    // The frames the search for a handler went through: a stack that ends early means a function
    // without unwind information, not a missing @catch.
    let mut frames = Vec::new();
    _Unwind_Backtrace(collect_frame, &mut frames);
    eprintln!("obuntu-mac: throw call stack:");
    for (i, ip) in frames.iter().enumerate() {
        eprintln!("obuntu-mac:   {i:2} {}", crate::loader::describe(*ip));
    }
    if let Some(get) = crate::frameworks::foundation::resolve("_NSGetUncaughtExceptionHandler") {
        let get: unsafe extern "C" fn() -> u64 = std::mem::transmute(get);
        let handler = get();
        if handler != 0 {
            let handler = crate::rosetta::bridge::ensure_host_callable(handler);
            let handler: unsafe extern "C" fn(u64) = std::mem::transmute(handler);
            handler(obj);
        }
    }
    _exit(127)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frameworks::objc::{self, abi::fn_addr, mem};
    use std::sync::MutexGuard;

    // `obuntu_eh_test_try(f, arg, out)` is `@try { f(arg) } @catch (T1) {} @catch (T2) {}` as
    // clang compiles it: the Objective-C personality and an LSDA with two catch clauses, whose
    // types come from `obuntu_eh_test_types`. Returns 1 from the landing pad, with the selector
    // and the exception in `out`.
    std::arch::global_asm!(
        ".text",
        ".balign 16",
        ".globl obuntu_eh_test_try",
        "obuntu_eh_test_try:",
        ".Leht_func:",
        ".cfi_startproc",
        ".cfi_personality 0x9b, obuntu_eh_test_personality",
        ".cfi_lsda 0x1b, .Leht_lsda",
        "    pushq %rbp",
        "    .cfi_def_cfa_offset 16",
        "    .cfi_offset %rbp, -16",
        "    movq %rsp, %rbp",
        "    .cfi_def_cfa_register %rbp",
        "    pushq %rbx",
        "    subq $8, %rsp",
        "    .cfi_offset %rbx, -24",
        "    movq %rdx, %rbx",
        "    movq %rdi, %rax",
        "    movq %rsi, %rdi",
        ".Leht_call:",
        "    callq *%rax",
        ".Leht_call_end:",
        "    xorl %eax, %eax",
        "    jmp .Leht_out",
        ".Leht_pad:",
        "    movslq %edx, %rdx",
        "    movq %rdx, (%rbx)",
        "    movq %rax, 8(%rbx)",
        "    movl $1, %eax",
        ".Leht_out:",
        "    movq -8(%rbp), %rbx",
        "    leave",
        "    .cfi_def_cfa %rsp, 8",
        "    ret",
        ".cfi_endproc",
        ".section .gcc_except_table,\"a\",@progbits",
        ".balign 4",
        ".Leht_lsda:",
        "    .byte 0xff",
        "    .byte 0x9b",
        "    .uleb128 .Leht_types - .Leht_tref",
        ".Leht_tref:",
        "    .byte 0x01",
        "    .uleb128 .Leht_cs_end - .Leht_cs",
        ".Leht_cs:",
        "    .uleb128 .Leht_call - .Leht_func",
        "    .uleb128 .Leht_call_end - .Leht_call",
        "    .uleb128 .Leht_pad - .Leht_func",
        "    .uleb128 1",
        ".Leht_cs_end:",
        "    .byte 1, 1",
        "    .byte 2, 0",
        "    .balign 4",
        "    .long obuntu_eh_test_types + 8 - .",
        "    .long obuntu_eh_test_types - .",
        ".Leht_types:",
        ".data",
        ".balign 8",
        "obuntu_eh_test_personality: .quad obuntu_objc_personality_v0",
        ".globl obuntu_eh_test_types",
        "obuntu_eh_test_types: .quad 0, 0",
        ".text",
        options(att_syntax)
    );

    extern "C" {
        fn obuntu_eh_test_try(f: unsafe extern "C" fn(u64), arg: u64, out: *mut [u64; 2]) -> u64;
        static mut obuntu_eh_test_types: [u64; 2];
    }

    static TYPES_LOCK: Mutex<()> = Mutex::new(());

    /// Fix the two catch clauses for the duration of a test.
    fn clauses(a: u64, b: u64) -> MutexGuard<'static, ()> {
        crate::frameworks::foundation::ensure();
        let g = TYPES_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        unsafe { (&raw mut obuntu_eh_test_types).write([a, b]) };
        g
    }

    /// `(selector, exception)` when the call was caught.
    fn attempt(f: unsafe extern "C" fn(u64), arg: u64) -> Option<(u64, *mut UnwindException)> {
        let mut out = [0u64; 2];
        let caught = unsafe { obuntu_eh_test_try(f, arg, &mut out) };
        (caught == 1).then(|| (out[0], out[1] as *mut UnwindException))
    }

    fn ehtype(cls: &str) -> u64 {
        objc::resolve(&format!("_OBJC_EHTYPE_$_{cls}")).unwrap()
    }

    /// A Rust framework method between the throw and the @catch, with something to drop.
    unsafe extern "C" fn throw_through_rust(obj: u64) {
        let _text = std::hint::black_box(format!("{obj:#x}"));
        objc::throw_exception(obj);
    }
    unsafe extern "C" fn no_throw(_: u64) {}

    #[test]
    fn parses_lsda() {
        // One 8-byte absolute type table, udata4 call sites.
        let mut t: Vec<u8> = vec![0xff, 0x00, 0];
        let after_tt_off = t.len();
        t.extend([0x03, 4 * 13]);
        let mut site = |start: u32, len: u32, pad: u32, action: u8| {
            for v in [start, len, pad] {
                t.extend(v.to_le_bytes());
            }
            t.push(action);
        };
        site(0x00, 0x10, 0, 0); // may throw, nothing to run
        site(0x10, 0x10, 0x100, 0); // cleanup
        site(0x20, 0x10, 0x200, 1); // catch type 2, then type 1
        site(0x30, 0x10, 0x300, 5); // catch type 2, then cleanup
        t.extend([2, 1, 1, 0]); // action 1: filter 2, next record; action 3: filter 1, end
        t.extend([2, 1, 0, 0]); // action 5: filter 2, next record; action 7: cleanup, end
        t.extend(0xBBBBu64.to_le_bytes()); // type 2
        t.extend(0xAAAAu64.to_le_bytes()); // type 1
        t[2] = (t.len() - after_tt_off) as u8;

        let func = 0x1000;
        let at = |off: u64, cleanups_only: bool, want: u64| unsafe {
            find_action(t.as_ptr(), func, func + off, cleanups_only, &|ti| ti == want)
        };
        assert_eq!(at(0x05, false, 0xAAAA), Action::Continue);
        assert_eq!(at(0x1f, false, 0xAAAA), Action::Cleanup { pad: 0x1100 });
        assert_eq!(at(0x20, false, 0xAAAA), Action::Catch { pad: 0x1200, selector: 1 });
        assert_eq!(at(0x20, false, 0xBBBB), Action::Catch { pad: 0x1200, selector: 2 });
        assert_eq!(at(0x20, false, 0xCCCC), Action::Continue);
        assert_eq!(at(0x20, true, 0xAAAA), Action::Continue);
        assert_eq!(at(0x30, false, 0xBBBB), Action::Catch { pad: 0x1300, selector: 2 });
        assert_eq!(at(0x30, false, 0xAAAA), Action::Cleanup { pad: 0x1300 });
        assert_eq!(at(0x30, true, 0xBBBB), Action::Cleanup { pad: 0x1300 });
        assert_eq!(at(0x40, false, 0xAAAA), Action::Terminate);
    }

    #[test]
    fn exception_specification_blocks_other_types() {
        // throw(type 1): filter -1 selects the list that follows the type table.
        let mut t: Vec<u8> = vec![0xff, 0x00, 0, 0x01, 4, 0x00, 0x10, 0x20, 1, 0x7f, 0];
        t.extend(0xAAAAu64.to_le_bytes());
        t[2] = (t.len() - 3) as u8;
        t.extend([1, 0]);
        let at = |want: u64| unsafe { find_action(t.as_ptr(), 0x1000, 0x1008, false, &|ti| ti == want) };
        assert_eq!(at(0xAAAA), Action::Continue);
        assert_eq!(at(0xBBBB), Action::Catch { pad: 0x1020, selector: -1 });
    }

    #[test]
    fn exception_type_descriptors() {
        crate::frameworks::foundation::ensure();
        let t = ehtype("NSException");
        assert_eq!(t, ehtype("NSException"));
        assert_eq!(read_u64(t), objc::resolve("_objc_ehtype_vtable").unwrap() + 16);
        assert_eq!(abi::cstr_unchecked(read_u64(t + 8)), "NSException");
        assert_eq!(read_u64(t + 16), objc::class_by_name("NSException"));
        let id = objc::resolve("_OBJC_EHTYPE_id").unwrap();
        assert_eq!((read_u64(id), read_u64(id + 16)), (read_u64(t), 0));

        // An image that was bound to Foundation's placeholder ends up with the descriptor.
        let placeholder = crate::frameworks::foundation::resolve("_OBJC_EHTYPE_$_NSException").unwrap_or(t);
        let got = Box::new([7u64, placeholder, 9]);
        let sect = objc::Section { seg: "__DATA_CONST".into(), sect: "__got".into(), addr: got.as_ptr() as u64, size: 24 };
        bind_exception_types(&[sect]);
        assert_eq!(*std::hint::black_box(got), [7, t, 9]);
    }

    #[test]
    fn catches_by_class_and_releases() {
        let base = objc::define_class("ObuntuEhBase", objc::nsobject(), 0);
        let sub = objc::define_class("ObuntuEhSub", base, 0);
        let other = objc::define_class("ObuntuEhOther", objc::nsobject(), 0);
        let _g = clauses(ehtype("ObuntuEhOther"), ehtype("ObuntuEhBase"));
        assert!(attempt(no_throw, 0).is_none());
        for (cls, selector) in [(sub, 2), (base, 2), (other, 1)] {
            let obj = objc::alloc_object(cls);
            let (sel, exc) = attempt(throw_through_rust, obj).expect("caught");
            assert_eq!(sel, selector);
            unsafe {
                assert_eq!(objc_begin_catch(exc), obj);
                assert_eq!(mem::retain_count(obj), 2);
                objc_end_catch();
            }
            assert_eq!(mem::retain_count(obj), 1);
            objc::release_object(obj);
        }
        assert!(CAUGHT.get().is_null());
    }

    #[test]
    fn rethrow_reaches_the_outer_frame() {
        unsafe extern "C" fn inner(obj: u64) {
            let mut out = [0u64; 2];
            assert_eq!(obuntu_eh_test_try(throw_through_rust, obj, &mut out), 1);
            assert_eq!(objc_begin_catch(out[1] as *mut UnwindException), obj);
            // `@throw;` inside the handler, whose landing pad ends the inner catch.
            obuntu_objc_exception_rethrow()
        }
        let cls = objc::define_class("ObuntuEhOuter", objc::nsobject(), 0);
        let _g = clauses(ehtype("NSException"), ehtype("ObuntuEhOuter"));
        let obj = objc::alloc_object(cls);
        let (sel, exc) = attempt(inner, obj).expect("rethrown");
        assert_eq!(sel, 2);
        unsafe {
            objc_end_catch();
            assert_eq!(mem::retain_count(obj), 2, "a rethrown exception outlives the first handler");
            assert_eq!(objc_begin_catch(exc), obj);
            objc_end_catch();
        }
        assert_eq!(mem::retain_count(obj), 1);
        objc::release_object(obj);
    }

    #[test]
    fn foundation_raise_is_catchable() {
        unsafe extern "C" fn raise(obj: u64) {
            objc::msg_send(obj, "raise", &[]);
        }
        let _g = clauses(ehtype("NSException"), 0);
        let obj = unsafe { objc::msg_send(objc::class_by_name("NSException"), "new", &[]) };
        let (sel, exc) = attempt(raise, obj).expect("caught");
        assert_eq!(sel, 1);
        unsafe {
            assert_eq!(objc_begin_catch(exc), obj);
            objc_end_catch();
        }
        objc::release_object(obj);
    }

    #[test]
    fn unrecognized_selector_is_catchable() {
        unsafe extern "C" fn send(obj: u64) {
            objc::msg_send(obj, "obuntuNoSuchMethod", &[]);
        }
        let _g = clauses(ehtype("NSException"), 0);
        let obj = objc::alloc_object(objc::nsobject());
        let (sel, exc) = attempt(send, obj).expect("caught");
        assert_eq!(sel, 1);
        unsafe {
            let text = describe(objc_begin_catch(exc));
            assert!(text.contains("NSInvalidArgumentException") && text.contains("obuntuNoSuchMethod"), "{text}");
            objc_end_catch();
        }
        objc::release_object(obj);
    }

    #[test]
    fn cxx_exceptions_pass_objc_clauses() {
        unsafe extern "C" fn throw_int(v: u64) {
            let alloc: unsafe extern "C" fn(usize) -> *mut i32 = std::mem::transmute(cxxabi("___cxa_allocate_exception").unwrap());
            let throw: unsafe extern "C" fn(*mut i32, u64, u64) = std::mem::transmute(cxxabi("___cxa_throw").unwrap());
            let p = alloc(4);
            *p = v as i32;
            throw(p, cxxabi("__ZTIi").unwrap(), 0);
        }
        unsafe extern "C" fn throw_int_again(v: u64) {
            let mut out = [0u64; 2];
            assert_eq!(obuntu_eh_test_try(throw_int, v, &mut out), 1);
            objc_begin_catch(out[1] as *mut UnwindException);
            obuntu_objc_exception_rethrow()
        }
        // @catch (NSException *) is asked first and declines; @catch (...) takes it.
        let _g = clauses(ehtype("NSException"), 0);
        for f in [throw_int as unsafe extern "C" fn(u64), throw_int_again] {
            let (sel, exc) = attempt(f, 42).expect("caught");
            assert_eq!(sel, 2);
            unsafe {
                if !CAUGHT.get().is_null() {
                    objc_end_catch(); // what the inner landing pad does after a rethrow
                }
                assert_eq!(*(objc_begin_catch(exc) as *const i32), 42);
                objc_end_catch();
            }
            assert!(CAUGHT.get().is_null());
        }
    }

    #[test]
    fn cxx_catch_all_takes_an_objc_exception() {
        let _g = clauses(0, 0);
        let obj = objc::alloc_object(objc::nsobject());
        let (_, exc) = attempt(throw_through_rust, obj).expect("caught");
        unsafe {
            let begin: unsafe extern "C" fn(*mut UnwindException) -> u64 = std::mem::transmute(cxxabi("___cxa_begin_catch").unwrap());
            let end: unsafe extern "C" fn() = std::mem::transmute(cxxabi("___cxa_end_catch").unwrap());
            begin(exc);
            assert_eq!(mem::retain_count(obj), 2);
            end();
        }
        assert_eq!(mem::retain_count(obj), 1);
        objc::release_object(obj);
    }

    #[test]
    fn unwinds_through_the_message_send_miss_path() {
        // The first message to a class runs +initialize under objc_msgSend's own frame.
        unsafe extern "C" fn initialize(_: u64, _: u64) {
            objc::throw_exception(objc::autorelease_object(objc::alloc_object(objc::nsobject())))
        }
        unsafe extern "C" fn send(cls: u64) {
            let f: unsafe extern "C" fn(u64, u64) -> u64 = std::mem::transmute(objc::resolve("_objc_msgSend").unwrap());
            f(cls, objc::selector("self"));
        }
        let cls = objc::define_class("ObuntuEhInit", objc::nsobject(), 0);
        objc::add_method(cls, "initialize", fn_addr(initialize as *const ()), "v@:", true);
        let _g = clauses(ehtype_id(), 0);
        let pool = objc::pool_push_token();
        let (sel, exc) = attempt(send, cls).expect("caught");
        assert_eq!(sel, 1);
        unsafe {
            objc_begin_catch(exc);
            objc_end_catch();
        }
        objc::pool_pop_token(pool);
    }
}
