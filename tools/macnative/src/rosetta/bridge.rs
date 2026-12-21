//! Apple arm64 ABI <-> SysV x86-64 ABI bridge for Obuntu Rosetta.
//!
//! Handles:
//! - Guest arm64 -> Host x86-64 calls (GP X0..X7, SIMD/FP V0..V7, stack args, X8 sret, HFA)
//! - Apple arm64 stack-based variadics (`printf`/`snprintf`/`vsnprintf`/`open`/`fcntl`/`ioctl`...)
//! - `objc_msgSend` / `objc_msgSendSuper` / `objc_msgSendSuper2` from guest arm64 code
//! - Arm64 TLV thunk (`_tlv_bootstrap` / `obuntu_tlv_get`) preserving all caller registers
//! - SMC / `mprotect` / `munmap` / `sys_icache_invalidate` hooks
//! - Arm64 `sysctlbyname` / `NXGetLocalArchInfo` feature reporting
//! - Host x86-64 -> Guest arm64 callback / block / ObjC-IMP thunks (W^X via `crate::wx::CodeArea`)

use super::cpu::Cpu;
use super::interp::strip_pac;
use std::collections::HashMap;
use std::ffi::{c_char, c_int, c_void, CStr};
use std::sync::{Mutex, OnceLock};

// ------------------------------------------------------------------ Guest -> Host raw SysV trampoline

#[repr(C, align(16))]
pub struct SysVCall {
    pub func: u64,          // 0
    pub gpr: [u64; 6],      // 8   (rdi, rsi, rdx, rcx, r8, r9)
    pub _pad: u64,          // 56  (align xmm to 64!)
    pub xmm: [[u64; 2]; 8], // 64  (xmm0..xmm7)
    pub stack_ptr: u64,     // 192
    pub stack_words: u64,   // 200 (must be even for 16-byte alignment)
    pub al_xmm_count: u64,  // 208
    pub ret_rax: u64,       // 216
    pub ret_rdx: u64,       // 224
    pub _pad2: u64,         // 232 (align ret_xmm0 to 240!)
    pub ret_xmm0: [u64; 2], // 240
    pub ret_xmm1: [u64; 2], // 256
}

std::arch::global_asm!(
    ".text",
    ".balign 16",
    ".globl rosetta_call_host_raw",
    // extern "C" fn rosetta_call_host_raw(call: *mut SysVCall)
    "rosetta_call_host_raw:",
    "    push rbp",
    "    mov rbp, rsp",
    "    push rbx",
    "    sub rsp, 8",               // rsp is now 16-byte aligned
    "    mov rbx, rdi",
    "    mov rcx, [rbx + 200]",     // stack_words (even)
    "    test rcx, rcx",
    "    jz .Lno_stack_args",
    "    mov rax, rcx",
    "    shl rax, 3",
    "    sub rsp, rax",
    "    mov rsi, [rbx + 192]",     // stack_ptr
    "    mov rdi, rsp",
    "    cld",
    "    rep movsq",
    ".Lno_stack_args:",
    "    movdqu xmm0, [rbx + 64]",
    "    movdqu xmm1, [rbx + 80]",
    "    movdqu xmm2, [rbx + 96]",
    "    movdqu xmm3, [rbx + 112]",
    "    movdqu xmm4, [rbx + 128]",
    "    movdqu xmm5, [rbx + 144]",
    "    movdqu xmm6, [rbx + 160]",
    "    movdqu xmm7, [rbx + 176]",
    "    mov rdi, [rbx + 8]",
    "    mov rsi, [rbx + 16]",
    "    mov rdx, [rbx + 24]",
    "    mov rcx, [rbx + 32]",
    "    mov r8,  [rbx + 40]",
    "    mov r9,  [rbx + 48]",
    "    mov rax, [rbx + 208]",     // al = xmm count
    "    call qword ptr [rbx + 0]",
    "    mov [rbx + 216], rax",
    "    mov [rbx + 224], rdx",
    "    movdqu [rbx + 240], xmm0",
    "    movdqu [rbx + 256], xmm1",
    "    lea rsp, [rbp - 8]",
    "    pop rbx",
    "    pop rbp",
    "    ret",
);

extern "C" {
    fn rosetta_call_host_raw(call: *mut SysVCall);
}

// ------------------------------------------------------------------ Host -> Guest callback thunks (W^X)

#[repr(C, align(16))]
struct HostToGuestFrame {
    guest_pc: u64,         // 0
    gpr: [u64; 6],         // 8   (rdi, rsi, rdx, rcx, r8, r9)
    _pad: u64,             // 56
    xmm: [[u64; 2]; 8],    // 64  (xmm0..xmm7)
    caller_stack: u64,     // 192 (&caller_args[0] = entry rsp + 8)
    ret_rax: u64,          // 200
    ret_rdx: u64,          // 208
    _pad2: u64,            // 216
    ret_xmm0: [u64; 2],    // 224
    ret_xmm1: [u64; 2],    // 240
}

std::arch::global_asm!(
    ".text",
    ".balign 16",
    ".globl rosetta_host_to_guest_entry",
    // Entered from a W^X thunk with r11 = guest_pc, [rsp] = host return address.
    "rosetta_host_to_guest_entry:",
    "    push rbp",
    "    mov rbp, rsp",
    "    sub rsp, 272",              // room for HostToGuestFrame (256 bytes, 16-byte aligned)
    "    and rsp, -16",
    "    mov [rsp + 0], r11",
    "    mov [rsp + 8], rdi",
    "    mov [rsp + 16], rsi",
    "    mov [rsp + 24], rdx",
    "    mov [rsp + 32], rcx",
    "    mov [rsp + 40], r8",
    "    mov [rsp + 48], r9",
    "    movdqu [rsp + 64], xmm0",
    "    movdqu [rsp + 80], xmm1",
    "    movdqu [rsp + 96], xmm2",
    "    movdqu [rsp + 112], xmm3",
    "    movdqu [rsp + 128], xmm4",
    "    movdqu [rsp + 144], xmm5",
    "    movdqu [rsp + 160], xmm6",
    "    movdqu [rsp + 176], xmm7",
    "    lea rax, [rbp + 16]",       // caller stack args (above saved rbp + ret addr)
    "    mov [rsp + 192], rax",
    "    mov rdi, rsp",
    "    call rosetta_invoke_from_host",
    "    mov rax, [rsp + 200]",
    "    mov rdx, [rsp + 208]",
    "    movdqu xmm0, [rsp + 224]",
    "    movdqu xmm1, [rsp + 240]",
    "    mov rsp, rbp",
    "    pop rbp",
    "    ret",
);

extern "C" {
    fn rosetta_host_to_guest_entry();
}

#[no_mangle]
extern "C" fn rosetta_invoke_from_host(frame: *mut HostToGuestFrame) {
    let f = unsafe { &mut *frame };
    let mut x_args = [0u64; 8];
    x_args[..6].copy_from_slice(&f.gpr);
    let mut stack_args = [0u64; 8];
    unsafe {
        let sp = f.caller_stack as *const u64;
        // SysV args 7 and 8 (at caller_stack[0..2]) map to arm64 x6, x7!
        // Only read within the same 4KB page as caller_stack to never fault on minimal stacks.
        let avail = ((0x1000 - (f.caller_stack & 0xfff)) / 8).min(10) as usize;
        if avail >= 1 {
            x_args[6] = *sp.add(0);
        }
        if avail >= 2 {
            x_args[7] = *sp.add(1);
        }
        for i in 2..avail {
            stack_args[i - 2] = *sp.add(i);
        }
    }
    let res = super::call_guest_full(f.guest_pc, &x_args, &f.xmm, &stack_args);
    f.ret_rax = res.x0;
    f.ret_rdx = res.x1;
    f.ret_xmm0 = res.v0;
    f.ret_xmm1 = res.v1;
}

const THUNK_SIZE: u64 = 32;
const THUNK_MAX: u64 = 32768;
static THUNK_AREA: crate::wx::CodeArea = crate::wx::CodeArea::new((THUNK_SIZE * THUNK_MAX) as usize);

struct ThunkMap {
    guest_to_thunk: HashMap<u64, u64>,
    thunk_to_guest: HashMap<u64, u64>,
    next_idx: u64,
}

fn thunks() -> &'static Mutex<ThunkMap> {
    static T: OnceLock<Mutex<ThunkMap>> = OnceLock::new();
    T.get_or_init(|| {
        Mutex::new(ThunkMap {
            guest_to_thunk: HashMap::new(),
            thunk_to_guest: HashMap::new(),
            next_idx: 0,
        })
    })
}

/// Create (or return cached) W^X x86-64 trampoline that enters Rosetta at `guest_pc`.
pub fn host_to_guest_thunk(guest_pc: u64) -> u64 {
    let guest_pc = strip_pac(guest_pc);
    let mut m = thunks().lock().unwrap();
    if let Some(&t) = m.guest_to_thunk.get(&guest_pc) {
        return t;
    }
    let idx = m.next_idx;
    if idx >= THUNK_MAX {
        return guest_pc;
    }
    m.next_idx += 1;
    // movabs r11, guest_pc; movabs rax, rosetta_host_to_guest_entry; jmp rax
    let mut code = Vec::with_capacity(24);
    code.extend([0x49, 0xbb]);
    code.extend(guest_pc.to_le_bytes());
    code.extend([0x48, 0xb8]);
    code.extend((rosetta_host_to_guest_entry as *const () as u64).to_le_bytes());
    code.extend([0xff, 0xe0]);
    let addr = THUNK_AREA.write(idx * THUNK_SIZE, &code);
    m.guest_to_thunk.insert(guest_pc, addr);
    m.thunk_to_guest.insert(addr, guest_pc);
    addr
}

/// If `addr` is a Rosetta host->guest thunk, return its underlying guest arm64 PC.
pub fn unwrap_thunk(addr: u64) -> Option<u64> {
    if !super::is_active() {
        return None;
    }
    thunks().lock().unwrap().thunk_to_guest.get(&addr).copied()
}

/// If `addr` points inside guest arm64 code, wrap it in a host-callable x86-64 thunk;
/// otherwise return `addr` unchanged (zero overhead for native x86-64 apps).
#[inline]
pub fn ensure_host_callable(addr: u64) -> u64 {
    if !super::is_active() || addr == 0 {
        return addr;
    }
    if super::is_guest_code(addr) {
        host_to_guest_thunk(addr)
    } else {
        addr
    }
}

// ------------------------------------------------------------------ Host symbol registry

#[derive(Clone, Copy, Debug)]
enum HostKind {
    Normal,
    ObjcMsgSend,
    ObjcMsgSendSuper,
    ObjcMsgSendSuper2,
    ObjcClaimAutoreleased,
    TlvThunk,
    ChkstkDarwin,
    Mprotect,
    Munmap,
    IcacheInval,
    SysctlByName,
    NxLocalArch,
    // Variadic printf/scanf families: (fixed_args_count, kind)
    Printf,
    Fprintf,
    Sprintf,
    Snprintf,
    Asprintf,
    Dprintf,
    Sscanf,
    Fscanf,
    Scanf,
    SnprintfChk,
    SprintfChk,
    SnprintfL,
    AsprintfL,
    SscanfL,
    Swprintf,
    Vswprintf,
    Syslog,
    // v*printf/v*scanf (va_list in arg index `va_idx`)
    Vprintf,
    Vfprintf,
    Vsprintf,
    Vsnprintf,
    Vasprintf,
    Vdprintf,
    Vsscanf,
    VsnprintfChk,
    VsprintfChk,
    // Apple Foundation / CoreFoundation variadic formatters
    NsLog,
    NsLogv,
    CfStrFmt,
    CfStrFmtVa,
    CfStrAppendFmt,
    CfStrAppendFmtVa,
    // Simple variadics with 1 integer/pointer vararg on guest stack -> GP reg `slot`
    VarInt1(usize),
    // Indirect struct return: arm64 passes destination ptr in X8, SysV x86-64 expects it in RDI
    SretX8,
    // Indirect struct return of Apple arm64 alt-layout std::string / filesystem::path in X8
    SretStringX8,
    // Indirect struct return of Apple arm64 alt-layout std::wstring in X8
    SretWstringX8,
    // Method on Apple arm64 alt-layout std::string (this in X0, optional const string& arg in bitmask)
    StringMethod { wide: bool, is_ctor: bool, is_dtor: bool, const_str_arg: Option<usize>, returns_sret_str: bool },
    // Host function taking a `const std::string&` or `const filesystem::path&` at arg `idx` (and optional sret string or raw sret struct!)
    ConstStrArg { idx: usize, sret_str: bool, sret_raw: bool },
    // 4-double HFA return (CGRect/NSRect): arm64 returns in v0..v3, SysV x86-64 returns via RDI sret
    Hfa4D,
    // Callback-wrapping host functions: wrap guest fn ptr at GP arg index `idx`
    WrapCb(usize),
    WrapSignal,
    // Swift calling convention (arm64 x20/x21/x22/x8 <-> x86_64 r13/r12/r14/rax)
    SwiftCC,
    // libc++ std::__1::__shared_weak_count::__release_shared / __release_weak
    // (must invoke guest arm64 virtual __on_zero_shared / __on_zero_shared_weak via Rosetta!)
    SharedRelease,
    SharedWeakRelease,
    // ARM64 Itanium C++ ABI: constructors (C1/C2) and destructors (D1/D2) MUST return `this` in X0!
    // Host Linux x86_64 constructors/destructors return void (clobbering RAX).
    CxxCtorDtor,
    // libc++ functions taking `std::fpos<mbstate_t>` (136B: pointer in arm64 X1, by-value on x86_64 stack)
    FposArg { sret: bool, has_which: bool },
}

fn classify_symbol(name: &str) -> HostKind {
    match name {
        "_objc_msgSend" => HostKind::ObjcMsgSend,
        "_objc_msgSendSuper" => HostKind::ObjcMsgSendSuper,
        "_objc_msgSendSuper2" => HostKind::ObjcMsgSendSuper2,
        "_objc_claimAutoreleasedReturnValue" => HostKind::ObjcClaimAutoreleased,
        "__tlv_bootstrap" => HostKind::TlvThunk,
        "___chkstk_darwin" | "___chkstk_darwin_probe" => HostKind::ChkstkDarwin,
        "_mprotect" => HostKind::Mprotect,
        "_munmap" => HostKind::Munmap,
        "_sys_icache_invalidate" => HostKind::IcacheInval,
        "_sysctlbyname" => HostKind::SysctlByName,
        "_NXGetLocalArchInfo" => HostKind::NxLocalArch,
        "_printf" => HostKind::Printf,
        "_NSLog" => HostKind::NsLog,
        "_NSLogv" => HostKind::NsLogv,
        "_CFStringCreateWithFormat" => HostKind::CfStrFmt,
        "_CFStringCreateWithFormatAndArguments" => HostKind::CfStrFmtVa,
        "_CFStringAppendFormat" => HostKind::CfStrAppendFmt,
        "_CFStringAppendFormatAndArguments" => HostKind::CfStrAppendFmtVa,
        "_fprintf" => HostKind::Fprintf,
        "_sprintf" => HostKind::Sprintf,
        "_snprintf" => HostKind::Snprintf,
        "_asprintf" => HostKind::Asprintf,
        "_dprintf" => HostKind::Dprintf,
        "_sscanf" => HostKind::Sscanf,
        "_fscanf" => HostKind::Fscanf,
        "_scanf" => HostKind::Scanf,
        "___snprintf_chk" => HostKind::SnprintfChk,
        "___sprintf_chk" => HostKind::SprintfChk,
        "_snprintf_l" => HostKind::SnprintfL,
        "_asprintf_l" => HostKind::AsprintfL,
        "_sscanf_l" => HostKind::SscanfL,
        "_swprintf" => HostKind::Swprintf,
        "_vswprintf" => HostKind::Vswprintf,
        "_syslog" | "_syslog$DARWIN_EXTSN" => HostKind::Syslog,
        "_vprintf" => HostKind::Vprintf,
        "_vfprintf" => HostKind::Vfprintf,
        "_vsprintf" => HostKind::Vsprintf,
        "_vsnprintf" => HostKind::Vsnprintf,
        "_vasprintf" => HostKind::Vasprintf,
        "_vdprintf" => HostKind::Vdprintf,
        "_vsscanf" => HostKind::Vsscanf,
        "___vsnprintf_chk" => HostKind::VsnprintfChk,
        "___vsprintf_chk" => HostKind::VsprintfChk,
        "_open" | "_fcntl" | "_ioctl" => HostKind::VarInt1(2),
        "_openat" => HostKind::VarInt1(3),
        "_atexit" | "___cxa_atexit" | "_tlv_atexit" | "__tlv_atexit"
        | "__dyld_register_func_for_add_image" | "__dyld_register_func_for_remove_image"
        | "__ZSt15set_new_handlerPFvvE" | "__ZSt13set_terminatePFvvE" | "__ZSt14set_unexpectedPFvvE" => HostKind::WrapCb(0),
        "_pthread_once" | "_pthread_key_create" | "_method_setImplementation"
        | "_dispatch_source_set_event_handler_f" | "_dispatch_source_set_cancel_handler_f"
        | "_dispatch_source_set_registration_handler_f" | "_dispatch_set_finalizer_f" => HostKind::WrapCb(1),
        "_pthread_create" | "_dispatch_async_f" | "_dispatch_sync_f" | "_dispatch_once_f"
        | "_dispatch_barrier_async_f" | "_dispatch_barrier_sync_f" | "_class_addMethod" | "_class_replaceMethod"
        | "__ZNSt3__111__call_onceERVmPvPFvS2_E" => HostKind::WrapCb(2),
        "_qsort" | "_mergesort" | "_heapsort" | "_dispatch_after_f" | "_dispatch_apply_f" | "_CFArraySortValues" => HostKind::WrapCb(3),
        "_bsearch" | "_qsort_r" | "_CFArrayBSearchValues" => HostKind::WrapCb(4),
        "_signal" => HostKind::WrapSignal,
        "__ZNSt3__119__shared_weak_count16__release_sharedEv" => HostKind::SharedRelease,
        "__ZNSt3__119__shared_weak_count14__release_weakEv" => HostKind::SharedWeakRelease,
        // C++ libc++ functions returning non-trivial std::locale by value (arm64 X8 sret <-> x86_64 RDI sret)
        "__ZNKSt3__18ios_base6getlocEv"
        | "__ZNSt3__18ios_base5imbueERKNS_6localeE"
        | "__ZNKSt3__115basic_streambufIcNS_11char_traitsIcEEE6getlocEv"
        | "__ZNKSt3__115basic_streambufIwNS_11char_traitsIwEEE6getlocEv" => HostKind::SretX8,
        // C++ libc++ std::__1::basic_string<char> / <wchar_t> methods (Apple arm64 uses alternate string layout!)
        n if n.starts_with("__ZNSt3__112basic_stringIcNS_11char_traitsIcEENS_9allocatorIcEEE")
            || n.starts_with("__ZNKSt3__112basic_stringIcNS_11char_traitsIcEENS_9allocatorIcEEE")
            || n.starts_with("__ZNSt3__112basic_stringIwNS_11char_traitsIwEENS_9allocatorIwEEE")
            || n.starts_with("__ZNKSt3__112basic_stringIwNS_11char_traitsIwEENS_9allocatorIwEEE") =>
        {
            let wide = n.contains("basic_stringIw");
            let suffix = n.split("allocatorI").nth(1).unwrap_or("");
            let is_ctor = suffix.contains("EEEC1")
                || suffix.contains("EEEC2")
                || suffix.contains("EEE6__init")
                || suffix.contains("EEE25__init_copy_ctor_external")
                || suffix.contains("EEE11__init_long");
            let is_dtor = suffix.contains("EEED1") || suffix.contains("EEED2");
            let returns_sret_str = suffix.contains("6substrE");
            // Check if arg 1 (after `this`) is `const basic_string&` (RKS5_ or RKS_)
            let const_str_arg = if suffix.ends_with("RKS5_") || suffix.ends_with("RKS_") || suffix.contains("ERKS5_") || suffix.contains("ERKS_") {
                Some(1)
            } else {
                None
            };
            HostKind::StringMethod { wide, is_ctor, is_dtor, const_str_arg, returns_sret_str }
        }
        // C++ libc++ functions returning std::string or std::filesystem::path (sret X8 + classic->alt conversion)
        n if n.starts_with("__ZNSt3__19to_stringE")
            || n.starts_with("__ZNSt3__120__get_collation_nameE")
            || n.starts_with("__ZNSt3__14__fs10filesystem14__current_pathE")
            || n.starts_with("__ZNSt3__14__fs10filesystem21__temp_directory_pathE")
            || n.starts_with("__ZNKSt3__16locale4nameEv")
            || n.starts_with("__ZNKSt3__115basic_stringbuf") && n.ends_with("3strEv")
            || n.contains("14error_category") && n.contains("7messageEi") =>
        {
            HostKind::SretStringX8
        }
        n if n.starts_with("__ZNSt3__110to_wstringE") => HostKind::SretWstringX8,
        // C++ libc++ filesystem functions taking `const path&` in X0 and returning `path` in X8
        n if n.starts_with("__ZNSt3__14__fs10filesystem11__canonicalE")
            || n.starts_with("__ZNSt3__14__fs10filesystem18__weakly_canonicalE")
            || n.starts_with("__ZNSt3__14__fs10filesystem14__read_symlinkE") =>
        {
            HostKind::ConstStrArg { idx: 0, sret_str: true, sret_raw: false }
        }
        // C++ libc++ filesystem functions taking `const path&` in X0 and returning a non-string sret struct in X8 (`file_status`, `space_info`)
        n if n.starts_with("__ZNSt3__14__fs10filesystem8__statusE")
            || n.starts_with("__ZNSt3__14__fs10filesystem16__symlink_statusE")
            || n.starts_with("__ZNSt3__14__fs10filesystem7__spaceE") =>
        {
            HostKind::ConstStrArg { idx: 0, sret_str: false, sret_raw: true }
        }
        // C++ libc++ filesystem functions taking `const path&` in X0 (returning non-path scalar)
        n if n.starts_with("__ZNSt3__14__fs10filesystem") && n.contains("ERKNS1_4pathE") => {
            HostKind::ConstStrArg { idx: 0, sret_str: false, sret_raw: false }
        }
        // C++ libc++ functions taking `const basic_string<char>&` in X1 (after `this` in X0)
        n if (n.contains("basic_ofstream") || n.contains("basic_ifstream") || n.contains("basic_filebuf"))
            && n.contains("4openERKNS_12basic_stringIc")
            || n.contains("15basic_stringbufIc") && n.contains("3strERKNS_12basic_stringIc")
            || n.starts_with("__ZNSt3__16localeC") && n.contains("RKNS_12basic_stringIc") =>
        {
            HostKind::ConstStrArg { idx: 1, sret_str: false, sret_raw: false }
        }
        // C++ libc++ std::__1::operator+(const char*, const basic_string<char>&) -> sret std::string in X8, const string& in X1
        n if n.starts_with("__ZNSt3__1plIcNS_11char_traitsIcEENS_9allocatorIcEEE") => {
            HostKind::ConstStrArg { idx: 1, sret_str: true, sret_raw: false }
        }
        // C++ libc++ exception / random_device / system_error ctors taking `const std::string&`
        n if (n.starts_with("__ZNSt11logic_errorC")
            || n.starts_with("__ZNSt13runtime_errorC")
            || n.starts_with("__ZNSt3__113random_deviceC"))
            && n.contains("basic_stringIc") =>
        {
            HostKind::ConstStrArg { idx: 1, sret_str: false, sret_raw: false }
        }
        n if n.starts_with("__ZNSt3__112system_errorC") && n.contains("basic_stringIc") => {
            // (this, ec, const string&) -> arg 2 or (this, int, cat, const string&) -> arg 3
            let idx = if n.contains("C1EiRKNS_14error_categoryE") || n.contains("C2EiRKNS_14error_categoryE") { 3 } else { 2 };
            HostKind::ConstStrArg { idx, sret_str: false, sret_raw: false }
        }
        // C++ libc++ filesystem::path:: methods where `this` (X0) is a `path` (wraps std::string at offset 0)
        n if n.starts_with("__ZNKSt3__14__fs10filesystem4path") || n.starts_with("__ZNSt3__14__fs10filesystem4path") => {
            let sret_str = n.contains("18lexically_relativeE") || n.contains("16lexically_normalE");
            HostKind::ConstStrArg { idx: 0, sret_str, sret_raw: false }
        }
        // C++ libc++ free functions taking `const basic_string<char>&` in X0 (`stoi`, `stol`, `stod`, `stof`, `stoul`, `stoll`, `stoull`)
        n if (n.starts_with("__ZNSt3__14stoiE")
            || n.starts_with("__ZNSt3__14stolE")
            || n.starts_with("__ZNSt3__15stoulE")
            || n.starts_with("__ZNSt3__15stollE")
            || n.starts_with("__ZNSt3__16stoullE")
            || n.starts_with("__ZNSt3__14stofE")
            || n.starts_with("__ZNSt3__14stodE")
            || n.starts_with("__ZNSt3__15stoldE"))
            && n.contains("RKNS_12basic_stringIc") =>
        {
            HostKind::ConstStrArg { idx: 0, sret_str: false, sret_raw: false }
        }
        // C++ libc++ functions taking 136-byte `fpos<mbstate_t>` by value (arm64 X1 ptr -> x86_64 stack)
        n if n.contains("5seekgENS_4fposI11__mbstate_tEE")
            || n.contains("5seekpENS_4fposI11__mbstate_tEE") =>
        {
            HostKind::FposArg { sret: false, has_which: false }
        }
        n if (n.contains("7seekposENS_4fposI11__mbstate_tEE")
            || n.contains("10pubseekposENS_4fposI11__mbstate_tEE"))
            && (n.contains("15basic_streambuf") || n.contains("13basic_filebuf") || n.contains("15basic_stringbuf")) =>
        {
            HostKind::FposArg { sret: true, has_which: true }
        }
        // C++ libc++ functions returning other non-trivial / >16B structs via sret (arm64 X8 -> SysV RDI)
        n if n.starts_with("__ZNKSt3__18ios_base6getlocEv")
            || n.starts_with("__ZNSt3__18ios_base5imbueE")
            || n.starts_with("__ZNKSt3__115basic_streambuf") && n.ends_with("6getlocEv")
            || n.starts_with("__ZNSt3__115basic_streambuf") && n.contains("8pubimbueE")
            || n.contains("15basic_streambuf") && n.contains("7seekoffE")
            || n.contains("13basic_filebuf") && n.contains("7seekoffE")
            || n.contains("13basic_istream") && n.ends_with("5tellgEv")
            || n.contains("13basic_ostream") && n.ends_with("5tellpEv") =>
        {
            HostKind::SretX8
        }
        // CoreGraphics / CoreText C functions returning CGAffineTransform (48B, X8 sret on arm64 -> RDI on x86-64)
        "_CGAffineTransformMake"
        | "_CGAffineTransformMakeTranslation"
        | "_CGAffineTransformMakeScale"
        | "_CGAffineTransformMakeRotation"
        | "_CGAffineTransformTranslate"
        | "_CGAffineTransformScale"
        | "_CGAffineTransformRotate"
        | "_CGAffineTransformInvert"
        | "_CGAffineTransformConcat"
        | "_CGContextGetCTM"
        | "_CGContextGetTextMatrix"
        | "_CTFontGetMatrix"
        | "__swift_stdlib_operatingSystemVersion" => HostKind::SretX8,
        // CoreGraphics C functions returning CGRect (4-double HFA in v0..v3 on arm64 -> RDI sret on x86-64)
        "_CGRectIntersection"
        | "_CGRectUnion"
        | "_CGRectIntegral"
        | "_CGRectStandardize"
        | "_CGRectInset"
        | "_CGRectOffset"
        | "_CGRectApplyAffineTransform"
        | "_CGDisplayBounds"
        | "_CGContextGetClipBoundingBox"
        | "_CGPathGetBoundingBox"
        | "_CGPathGetPathBoundingBox"
        | "_CTFontGetBoundingBox" => HostKind::Hfa4D,
        n if n.starts_with("_$s") || n.starts_with("_$S") || n.starts_with("_swift_task_") => HostKind::SwiftCC,
        // C++ constructors (C1/C2) and destructors (D1/D2) in libc++/libc++abi:
        // ARM64 C++ ABI guarantees X0 == `this` on return, while x86_64 returns void!
        n if n.starts_with("__ZN") && (n.contains("C1E") || n.contains("C2E") || n.contains("D1E") || n.contains("D2E"))
            && !n.contains("12basic_stringI") =>
        {
            HostKind::CxxCtorDtor
        }
        _ => HostKind::Normal,
    }
}

fn sym_map() -> &'static Mutex<HashMap<u64, (HostKind, String)>> {
    static M: OnceLock<Mutex<HashMap<u64, (HostKind, String)>>> = OnceLock::new();
    M.get_or_init(|| {
        let mut h = HashMap::new();
        h.insert(crate::libsystem::tlv_thunk_addr(), (HostKind::TlvThunk, "__tlv_bootstrap".into()));
        if let Some(a) = crate::frameworks::objc::resolve("_objc_msgSend") {
            h.insert(a, (HostKind::ObjcMsgSend, "_objc_msgSend".into()));
        }
        if let Some(a) = crate::frameworks::objc::resolve("_objc_msgSendSuper") {
            h.insert(a, (HostKind::ObjcMsgSendSuper, "_objc_msgSendSuper".into()));
        }
        if let Some(a) = crate::frameworks::objc::resolve("_objc_msgSendSuper2") {
            h.insert(a, (HostKind::ObjcMsgSendSuper2, "_objc_msgSendSuper2".into()));
        }
        Mutex::new(h)
    })
}

pub fn register_host_symbol(name: &str, addr: u64) {
    if addr == 0 {
        return;
    }
    register_stream_hook(name, addr);
    let kind = classify_symbol(name);
    let mut m = sym_map().lock().unwrap();
    m.entry(addr).or_insert_with(|| (kind, name.to_string()));
}

/// Mark a host function that takes its arguments the Swift way (result pointer, self, error and
/// async context in their own registers), so guest code reaching it through a pointer - a witness
/// table, a class vtable, a coroutine continuation - is bridged like a call by name.
pub fn note_swift_entry(addr: u64) {
    sym_map().lock().unwrap().insert(addr, (HostKind::SwiftCC, String::new()));
}

/// Whether `addr` was registered as a Swift-convention host entry.
pub fn is_swift_entry(addr: u64) -> bool {
    matches!(sym_map().lock().unwrap().get(&addr), Some((HostKind::SwiftCC, _)))
}

// ------------------------------------------------------------------ SysV x86-64 va_list adapter

/// Linux x86-64 SysV ABI `struct __va_list_tag`: setting `gp_offset = 48` and
/// `fp_offset = 176` forces glibc's `va_arg` to read every variadic argument
/// (integer, pointer, AND double!) sequentially from `overflow_arg_area` in
/// 8-byte slots — which is the exact layout of Apple arm64's stack variadics!
#[repr(C)]
struct SysVVaList {
    gp_offset: u32,
    fp_offset: u32,
    overflow_arg_area: *mut u8,
    reg_save_area: *mut u8,
}

impl SysVVaList {
    fn from_arm64_va(ptr: u64) -> Self {
        SysVVaList {
            gp_offset: 48,
            fp_offset: 176,
            overflow_arg_area: ptr as *mut u8,
            reg_save_area: std::ptr::null_mut(),
        }
    }
}

extern "C" {
    fn vprintf(fmt: *const c_char, ap: *mut SysVVaList) -> c_int;
    fn vfprintf(f: *mut c_void, fmt: *const c_char, ap: *mut SysVVaList) -> c_int;
    fn vsprintf(buf: *mut c_char, fmt: *const c_char, ap: *mut SysVVaList) -> c_int;
    fn vsnprintf(buf: *mut c_char, n: usize, fmt: *const c_char, ap: *mut SysVVaList) -> c_int;
    fn vasprintf(out: *mut *mut c_char, fmt: *const c_char, ap: *mut SysVVaList) -> c_int;
    fn vdprintf(fd: c_int, fmt: *const c_char, ap: *mut SysVVaList) -> c_int;
    fn vsscanf(s: *const c_char, fmt: *const c_char, ap: *mut SysVVaList) -> c_int;
    fn vfscanf(f: *mut c_void, fmt: *const c_char, ap: *mut SysVVaList) -> c_int;
    fn vscanf(fmt: *const c_char, ap: *mut SysVVaList) -> c_int;
    fn vswprintf(s: *mut u32, n: usize, fmt: *const u32, ap: *mut SysVVaList) -> c_int;
    fn vsyslog(pri: c_int, fmt: *const c_char, ap: *mut SysVVaList);
    fn obuntu_tlv_get(desc: *const u64) -> *mut u8;
    fn mprotect(addr: *mut c_void, len: usize, prot: i32) -> i32;
    fn munmap(addr: *mut c_void, len: usize) -> i32;
}

// ------------------------------------------------------------------ Guest -> Host dispatch

/// Marshal and execute a call from guest arm64 code (`cpu`) to host x86-64 address `target`.
pub fn dispatch_host_call(cpu: &mut Cpu, target: u64, guest_stack_bounds: (u64, u64)) {
    // 1. If target is actually a Rosetta host->guest thunk, unwrap and jump straight into guest!
    if let Some(gpc) = unwrap_thunk(target) {
        cpu.pc = gpc;
        return;
    }

    let (kind, _name) = sym_map()
        .lock()
        .unwrap()
        .get(&target)
        .cloned()
        .unwrap_or((HostKind::Normal, String::new()));

    match kind {
        HostKind::TlvThunk => {
            // Preserve all guest registers except X0!
            let p = unsafe { obuntu_tlv_get(cpu.x[0] as *const u64) } as u64;
            cpu.x[0] = p;
            cpu.pc = strip_pac(cpu.x[30]);
            return;
        }
        HostKind::ChkstkDarwin => {
            // Apple arm64 stack probe: x9 = bytes to probe below SP; preserves ALL registers!
            let bytes = cpu.x[9];
            let sp = cpu.x[31];
            let mut off = 4096u64;
            while off <= bytes && sp > off {
                let _ = unsafe { ((sp - off) as *const u8).read_volatile() };
                off += 4096;
            }
            if bytes > 0 && sp > bytes {
                let _ = unsafe { ((sp - bytes) as *const u8).read_volatile() };
            }
            cpu.pc = strip_pac(cpu.x[30]);
            return;
        }
        HostKind::CxxCtorDtor => {
            let saved_this = cpu.x[0];
            let (sb, is_dtor) = stringbuf_obj_ptr(target, cpu.x[0], cpu.x[1]);
            if sb != 0 {
                unsafe { alt_to_classic_stringbuf(sb) };
            }
            call_standard_host(cpu, target, guest_stack_bounds);
            if sb != 0 && !is_dtor {
                unsafe { classic_to_alt_stringbuf(sb) };
            }
            cpu.x[0] = saved_this;
            return;
        }
        HostKind::ObjcMsgSend => {
            dispatch_objc_msgsend(cpu, false, false, guest_stack_bounds);
            return;
        }
        HostKind::ObjcMsgSendSuper => {
            dispatch_objc_msgsend(cpu, true, false, guest_stack_bounds);
            return;
        }
        HostKind::ObjcMsgSendSuper2 => {
            dispatch_objc_msgsend(cpu, true, true, guest_stack_bounds);
            return;
        }
        HostKind::SharedRelease => {
            let this = cpu.x[0];
            if this >= 0x1000 {
                let shared = unsafe { &*((this + 8) as *const std::sync::atomic::AtomicI64) };
                if shared.fetch_sub(1, std::sync::atomic::Ordering::AcqRel) == 0 {
                    let vtbl = unsafe { *(this as *const u64) };
                    let on_zero_shared = strip_pac(unsafe { *((vtbl + 0x10) as *const u64) });
                    if super::is_guest_code(on_zero_shared) {
                        let _ = super::call_guest_2(on_zero_shared, this, 0);
                    } else if on_zero_shared >= 0x1000 {
                        let f: extern "C" fn(u64) = unsafe { std::mem::transmute(on_zero_shared) };
                        f(this);
                    }
                    let weak = unsafe { &*((this + 16) as *const std::sync::atomic::AtomicI64) };
                    let do_weak = weak.load(std::sync::atomic::Ordering::Acquire) == 0
                        || weak.fetch_sub(1, std::sync::atomic::Ordering::AcqRel) == 0;
                    if do_weak {
                        let vtbl2 = unsafe { *(this as *const u64) };
                        let on_zero_weak = strip_pac(unsafe { *((vtbl2 + 0x20) as *const u64) });
                        if super::is_guest_code(on_zero_weak) {
                            cpu.x[0] = this;
                            cpu.pc = on_zero_weak;
                            return;
                        } else if on_zero_weak >= 0x1000 {
                            let f: extern "C" fn(u64) = unsafe { std::mem::transmute(on_zero_weak) };
                            f(this);
                        }
                    }
                }
            }
            cpu.pc = strip_pac(cpu.x[30]);
            return;
        }
        HostKind::SharedWeakRelease => {
            let this = cpu.x[0];
            if this >= 0x1000 {
                let weak = unsafe { &*((this + 16) as *const std::sync::atomic::AtomicI64) };
                let do_weak = weak.load(std::sync::atomic::Ordering::Acquire) == 0
                    || weak.fetch_sub(1, std::sync::atomic::Ordering::AcqRel) == 0;
                if do_weak {
                    let vtbl = unsafe { *(this as *const u64) };
                    let on_zero_weak = strip_pac(unsafe { *((vtbl + 0x20) as *const u64) });
                    if super::is_guest_code(on_zero_weak) {
                        cpu.x[0] = this;
                        cpu.pc = on_zero_weak;
                        return;
                    } else if on_zero_weak >= 0x1000 {
                        let f: extern "C" fn(u64) = unsafe { std::mem::transmute(on_zero_weak) };
                        f(this);
                    }
                }
            }
            cpu.pc = strip_pac(cpu.x[30]);
            return;
        }
        HostKind::SwiftCC => {
            // Marshal Apple arm64 swiftcc -> host x86_64 swiftcc via swift::abi::invoke
            // Arm64 passes x6, x7 in registers before stack; x86_64 swiftcc passes args 6+ on stack
            let mut stack_words = [0u64; 8];
            stack_words[0] = cpu.x[6];
            stack_words[1] = cpu.x[7];
            let mut nstack = 2usize;
            let sp = cpu.x[31];
            if sp >= guest_stack_bounds.0 && sp + 48 <= guest_stack_bounds.1 {
                for i in 0..6u64 {
                    stack_words[2 + i as usize] = unsafe { ((sp + i * 8) as *const u64).read_unaligned() };
                }
                nstack = 8;
            }
            let mut sc = crate::frameworks::swift::abi::SwiftCall {
                func: target,
                self_: cpu.x[20],
                error: cpu.x[21],
                async_ctx: cpu.x[22],
                indirect: cpu.x[8],
                gpr: [cpu.x[0], cpu.x[1], cpu.x[2], cpu.x[3], cpu.x[4], cpu.x[5]],
                xmm: [
                    cpu.v[0][0], cpu.v[1][0], cpu.v[2][0], cpu.v[3][0],
                    cpu.v[4][0], cpu.v[5][0], cpu.v[6][0], cpu.v[7][0],
                ],
                stack: stack_words.as_ptr() as u64,
                nstack: nstack as u64,
                ret: [0; 4],
                fret: [0; 4],
            };
            crate::frameworks::swift::abi::invoke(&mut sc);
            cpu.x[0] = sc.ret[0];
            cpu.x[1] = sc.ret[1];
            cpu.x[2] = sc.ret[2];
            cpu.x[3] = sc.ret[3];
            cpu.x[21] = sc.error;
            for i in 0..4 {
                cpu.v[i][0] = sc.fret[i];
            }
            cpu.pc = strip_pac(cpu.x[30]);
            return;
        }
        HostKind::ObjcClaimAutoreleased => {
            // macOS 12+ arm64 ARC: claims or retains an autoreleased return value in X0
            let obj = cpu.x[0];
            if obj != 0 {
                if let Some(f) = crate::frameworks::objc::resolve("_objc_retainAutoreleasedReturnValue") {
                    call_standard_host(cpu, f, guest_stack_bounds);
                    return;
                }
            }
            cpu.pc = strip_pac(cpu.x[30]);
            return;
        }
        HostKind::Mprotect => {
            let addr = cpu.x[0];
            let len = cpu.x[1] as usize;
            let prot = cpu.x[2] as i32;
            let host_prot = if prot & 4 != 0 {
                // Guest arm64 executable pages: register as guest code, keep host non-exec (W^X safe!)
                super::register_dynamic_exec_range(addr, addr.saturating_add(len as u64));
                prot & !4
            } else {
                prot
            };
            let rc = unsafe { mprotect(addr as *mut c_void, len, host_prot) };
            super::invalidate_range(addr, len as u64);
            cpu.x[0] = rc as i64 as u64;
            cpu.pc = strip_pac(cpu.x[30]);
            return;
        }
        HostKind::Munmap => {
            let addr = cpu.x[0];
            let len = cpu.x[1] as usize;
            super::invalidate_range(addr, len as u64);
            let rc = unsafe { munmap(addr as *mut c_void, len) };
            cpu.x[0] = rc as i64 as u64;
            cpu.pc = strip_pac(cpu.x[30]);
            return;
        }
        HostKind::IcacheInval => {
            super::invalidate_range(cpu.x[0], cpu.x[1]);
            cpu.pc = strip_pac(cpu.x[30]);
            return;
        }
        HostKind::SysctlByName => {
            if let Some(rc) = try_arm64_sysctl(cpu) {
                cpu.x[0] = rc as i64 as u64;
                cpu.pc = strip_pac(cpu.x[30]);
                return;
            }
            call_standard_host(cpu, target, guest_stack_bounds);
            return;
        }
        HostKind::NxLocalArch => {
            let info = crate::frameworks::archinfo::nx_get_arch_info_from_name(c"arm64".as_ptr());
            cpu.x[0] = info as u64;
            cpu.pc = strip_pac(cpu.x[30]);
            return;
        }
        // Apple arm64 stack-based variadics -> glibc v*printf/v*scanf
        HostKind::Printf => {
            let mut va = SysVVaList::from_arm64_va(cpu.x[31]);
            cpu.x[0] = unsafe { vprintf(cpu.x[0] as *const c_char, &mut va) } as i64 as u64;
            cpu.pc = strip_pac(cpu.x[30]);
            return;
        }
        HostKind::Fprintf => {
            let mut va = SysVVaList::from_arm64_va(cpu.x[31]);
            let orig = cpu.x[0] as *mut c_void;
            let fp = crate::frameworks::darwin_stdio::unwrap_file(orig);
            cpu.x[0] = unsafe { vfprintf(fp, cpu.x[1] as *const c_char, &mut va) } as i64 as u64;
            crate::frameworks::darwin_stdio::sync_file(orig);
            cpu.pc = strip_pac(cpu.x[30]);
            return;
        }
        HostKind::Sprintf => {
            let mut va = SysVVaList::from_arm64_va(cpu.x[31]);
            cpu.x[0] = unsafe { vsprintf(cpu.x[0] as *mut c_char, cpu.x[1] as *const c_char, &mut va) } as i64 as u64;
            cpu.pc = strip_pac(cpu.x[30]);
            return;
        }
        HostKind::Snprintf => {
            let mut va = SysVVaList::from_arm64_va(cpu.x[31]);
            cpu.x[0] = unsafe { vsnprintf(cpu.x[0] as *mut c_char, cpu.x[1] as usize, cpu.x[2] as *const c_char, &mut va) } as i64 as u64;
            cpu.pc = strip_pac(cpu.x[30]);
            return;
        }
        HostKind::SnprintfChk => {
            // __snprintf_chk(buf, maxlen, flag, slen, fmt, ...)
            let mut va = SysVVaList::from_arm64_va(cpu.x[31]);
            cpu.x[0] = unsafe { vsnprintf(cpu.x[0] as *mut c_char, cpu.x[1] as usize, cpu.x[4] as *const c_char, &mut va) } as i64 as u64;
            cpu.pc = strip_pac(cpu.x[30]);
            return;
        }
        HostKind::SprintfChk => {
            // __sprintf_chk(buf, flag, slen, fmt, ...)
            let mut va = SysVVaList::from_arm64_va(cpu.x[31]);
            cpu.x[0] = unsafe { vsprintf(cpu.x[0] as *mut c_char, cpu.x[3] as *const c_char, &mut va) } as i64 as u64;
            cpu.pc = strip_pac(cpu.x[30]);
            return;
        }
        HostKind::SnprintfL => {
            // snprintf_l(buf, n, loc, fmt, ...)
            let mut va = SysVVaList::from_arm64_va(cpu.x[31]);
            cpu.x[0] = unsafe { vsnprintf(cpu.x[0] as *mut c_char, cpu.x[1] as usize, cpu.x[3] as *const c_char, &mut va) } as i64 as u64;
            cpu.pc = strip_pac(cpu.x[30]);
            return;
        }
        HostKind::AsprintfL => {
            // asprintf_l(out, loc, fmt, ...)
            let mut va = SysVVaList::from_arm64_va(cpu.x[31]);
            cpu.x[0] = unsafe { vasprintf(cpu.x[0] as *mut *mut c_char, cpu.x[2] as *const c_char, &mut va) } as i64 as u64;
            cpu.pc = strip_pac(cpu.x[30]);
            return;
        }
        HostKind::SscanfL => {
            // sscanf_l(s, loc, fmt, ...)
            let mut va = SysVVaList::from_arm64_va(cpu.x[31]);
            cpu.x[0] = unsafe { vsscanf(cpu.x[0] as *const c_char, cpu.x[2] as *const c_char, &mut va) } as i64 as u64;
            cpu.pc = strip_pac(cpu.x[30]);
            return;
        }
        HostKind::Swprintf => {
            // swprintf(buf, n, fmt, ...)
            let mut va = SysVVaList::from_arm64_va(cpu.x[31]);
            cpu.x[0] = unsafe { vswprintf(cpu.x[0] as *mut u32, cpu.x[1] as usize, cpu.x[2] as *const u32, &mut va) } as i64 as u64;
            cpu.pc = strip_pac(cpu.x[30]);
            return;
        }
        HostKind::Vswprintf => {
            let mut va = SysVVaList::from_arm64_va(cpu.x[3]);
            cpu.x[0] = unsafe { vswprintf(cpu.x[0] as *mut u32, cpu.x[1] as usize, cpu.x[2] as *const u32, &mut va) } as i64 as u64;
            cpu.pc = strip_pac(cpu.x[30]);
            return;
        }
        HostKind::Syslog => {
            let mut va = SysVVaList::from_arm64_va(cpu.x[31]);
            unsafe { vsyslog(cpu.x[0] as c_int, cpu.x[1] as *const c_char, &mut va) };
            cpu.pc = strip_pac(cpu.x[30]);
            return;
        }
        HostKind::Asprintf => {
            let mut va = SysVVaList::from_arm64_va(cpu.x[31]);
            cpu.x[0] = unsafe { vasprintf(cpu.x[0] as *mut *mut c_char, cpu.x[1] as *const c_char, &mut va) } as i64 as u64;
            cpu.pc = strip_pac(cpu.x[30]);
            return;
        }
        HostKind::Dprintf => {
            let mut va = SysVVaList::from_arm64_va(cpu.x[31]);
            cpu.x[0] = unsafe { vdprintf(cpu.x[0] as c_int, cpu.x[1] as *const c_char, &mut va) } as i64 as u64;
            cpu.pc = strip_pac(cpu.x[30]);
            return;
        }
        HostKind::Sscanf => {
            let mut va = SysVVaList::from_arm64_va(cpu.x[31]);
            cpu.x[0] = unsafe { vsscanf(cpu.x[0] as *const c_char, cpu.x[1] as *const c_char, &mut va) } as i64 as u64;
            cpu.pc = strip_pac(cpu.x[30]);
            return;
        }
        HostKind::Fscanf => {
            let mut va = SysVVaList::from_arm64_va(cpu.x[31]);
            let orig = cpu.x[0] as *mut c_void;
            let fp = crate::frameworks::darwin_stdio::unwrap_file(orig);
            cpu.x[0] = unsafe { vfscanf(fp, cpu.x[1] as *const c_char, &mut va) } as i64 as u64;
            crate::frameworks::darwin_stdio::sync_file(orig);
            cpu.pc = strip_pac(cpu.x[30]);
            return;
        }
        HostKind::Scanf => {
            let mut va = SysVVaList::from_arm64_va(cpu.x[31]);
            cpu.x[0] = unsafe { vscanf(cpu.x[0] as *const c_char, &mut va) } as i64 as u64;
            cpu.pc = strip_pac(cpu.x[30]);
            return;
        }
        HostKind::Vprintf => {
            let mut va = SysVVaList::from_arm64_va(cpu.x[1]);
            cpu.x[0] = unsafe { vprintf(cpu.x[0] as *const c_char, &mut va) } as i64 as u64;
            cpu.pc = strip_pac(cpu.x[30]);
            return;
        }
        HostKind::Vfprintf => {
            let mut va = SysVVaList::from_arm64_va(cpu.x[2]);
            let orig = cpu.x[0] as *mut c_void;
            let fp = crate::frameworks::darwin_stdio::unwrap_file(orig);
            cpu.x[0] = unsafe { vfprintf(fp, cpu.x[1] as *const c_char, &mut va) } as i64 as u64;
            crate::frameworks::darwin_stdio::sync_file(orig);
            cpu.pc = strip_pac(cpu.x[30]);
            return;
        }
        HostKind::Vsprintf => {
            let mut va = SysVVaList::from_arm64_va(cpu.x[2]);
            cpu.x[0] = unsafe { vsprintf(cpu.x[0] as *mut c_char, cpu.x[1] as *const c_char, &mut va) } as i64 as u64;
            cpu.pc = strip_pac(cpu.x[30]);
            return;
        }
        HostKind::Vsnprintf => {
            let mut va = SysVVaList::from_arm64_va(cpu.x[3]);
            cpu.x[0] = unsafe { vsnprintf(cpu.x[0] as *mut c_char, cpu.x[1] as usize, cpu.x[2] as *const c_char, &mut va) } as i64 as u64;
            cpu.pc = strip_pac(cpu.x[30]);
            return;
        }
        HostKind::VsnprintfChk => {
            let mut va = SysVVaList::from_arm64_va(cpu.x[5]);
            cpu.x[0] = unsafe { vsnprintf(cpu.x[0] as *mut c_char, cpu.x[1] as usize, cpu.x[4] as *const c_char, &mut va) } as i64 as u64;
            cpu.pc = strip_pac(cpu.x[30]);
            return;
        }
        HostKind::VsprintfChk => {
            let mut va = SysVVaList::from_arm64_va(cpu.x[4]);
            cpu.x[0] = unsafe { vsprintf(cpu.x[0] as *mut c_char, cpu.x[3] as *const c_char, &mut va) } as i64 as u64;
            cpu.pc = strip_pac(cpu.x[30]);
            return;
        }
        HostKind::Vasprintf => {
            let mut va = SysVVaList::from_arm64_va(cpu.x[2]);
            cpu.x[0] = unsafe { vasprintf(cpu.x[0] as *mut *mut c_char, cpu.x[1] as *const c_char, &mut va) } as i64 as u64;
            cpu.pc = strip_pac(cpu.x[30]);
            return;
        }
        HostKind::Vdprintf => {
            let mut va = SysVVaList::from_arm64_va(cpu.x[2]);
            cpu.x[0] = unsafe { vdprintf(cpu.x[0] as c_int, cpu.x[1] as *const c_char, &mut va) } as i64 as u64;
            cpu.pc = strip_pac(cpu.x[30]);
            return;
        }
        HostKind::Vsscanf => {
            let mut va = SysVVaList::from_arm64_va(cpu.x[2]);
            cpu.x[0] = unsafe { vsscanf(cpu.x[0] as *const c_char, cpu.x[1] as *const c_char, &mut va) } as i64 as u64;
            cpu.pc = strip_pac(cpu.x[30]);
            return;
        }
        HostKind::NsLog => {
            let mut va = SysVVaList::from_arm64_va(cpu.x[31]);
            if let Some(f) = crate::frameworks::foundation::resolve("_NSLogv") {
                let func: unsafe extern "C" fn(u64, *mut SysVVaList) = unsafe { std::mem::transmute(f as usize) };
                unsafe { func(cpu.x[0], &mut va) };
            }
            cpu.pc = strip_pac(cpu.x[30]);
            return;
        }
        HostKind::NsLogv => {
            let mut va = SysVVaList::from_arm64_va(cpu.x[1]);
            let func: unsafe extern "C" fn(u64, *mut SysVVaList) = unsafe { std::mem::transmute(target as usize) };
            unsafe { func(cpu.x[0], &mut va) };
            cpu.pc = strip_pac(cpu.x[30]);
            return;
        }
        HostKind::CfStrFmt => {
            let mut va = SysVVaList::from_arm64_va(cpu.x[31]);
            if let Some(f) = crate::frameworks::corefoundation::resolve("_CFStringCreateWithFormatAndArguments") {
                let func: unsafe extern "C" fn(u64, u64, u64, *mut SysVVaList) -> u64 = unsafe { std::mem::transmute(f as usize) };
                cpu.x[0] = unsafe { func(cpu.x[0], cpu.x[1], cpu.x[2], &mut va) };
            } else {
                cpu.x[0] = 0;
            }
            cpu.pc = strip_pac(cpu.x[30]);
            return;
        }
        HostKind::CfStrFmtVa => {
            let mut va = SysVVaList::from_arm64_va(cpu.x[3]);
            let func: unsafe extern "C" fn(u64, u64, u64, *mut SysVVaList) -> u64 = unsafe { std::mem::transmute(target as usize) };
            cpu.x[0] = unsafe { func(cpu.x[0], cpu.x[1], cpu.x[2], &mut va) };
            cpu.pc = strip_pac(cpu.x[30]);
            return;
        }
        HostKind::CfStrAppendFmt => {
            let mut va = SysVVaList::from_arm64_va(cpu.x[31]);
            if let Some(f) = crate::frameworks::corefoundation::resolve("_CFStringAppendFormatAndArguments") {
                let func: unsafe extern "C" fn(u64, u64, u64, *mut SysVVaList) = unsafe { std::mem::transmute(f as usize) };
                unsafe { func(cpu.x[0], cpu.x[1], cpu.x[2], &mut va) };
            }
            cpu.pc = strip_pac(cpu.x[30]);
            return;
        }
        HostKind::CfStrAppendFmtVa => {
            let mut va = SysVVaList::from_arm64_va(cpu.x[3]);
            let func: unsafe extern "C" fn(u64, u64, u64, *mut SysVVaList) = unsafe { std::mem::transmute(target as usize) };
            unsafe { func(cpu.x[0], cpu.x[1], cpu.x[2], &mut va) };
            cpu.pc = strip_pac(cpu.x[30]);
            return;
        }
        HostKind::VarInt1(slot) => {
            // Pull first variadic argument from guest stack [SP] into x[slot]
            let sp = cpu.x[31];
            let v0 = if sp != 0 { unsafe { (sp as *const u64).read_unaligned() } } else { 0 };
            let saved = cpu.x[slot];
            cpu.x[slot] = v0;
            call_standard_host(cpu, target, guest_stack_bounds);
            let _ = saved;
            return;
        }
        HostKind::SretX8 => {
            let (sb, is_dtor) = stringbuf_obj_ptr(target, cpu.x[0], cpu.x[1]);
            if sb != 0 {
                unsafe { alt_to_classic_stringbuf(sb) };
            }
            call_host_sret(cpu, target, cpu.x[8], guest_stack_bounds);
            if sb != 0 && !is_dtor {
                unsafe { classic_to_alt_stringbuf(sb) };
            }
            return;
        }
        HostKind::SretStringX8 => {
            let dst = cpu.x[8];
            let (sb, _) = stringbuf_obj_ptr(target, cpu.x[0], cpu.x[1]);
            if sb != 0 {
                unsafe { alt_to_classic_stringbuf(sb) };
            }
            call_host_sret(cpu, target, dst, guest_stack_bounds);
            if sb != 0 {
                unsafe { classic_to_alt_stringbuf(sb) };
            }
            unsafe { classic_to_alt_string(dst as *mut u8, false) };
            return;
        }
        HostKind::SretWstringX8 => {
            let dst = cpu.x[8];
            call_host_sret(cpu, target, dst, guest_stack_bounds);
            unsafe { classic_to_alt_string(dst as *mut u8, true) };
            return;
        }
        HostKind::StringMethod { wide, is_ctor, is_dtor, const_str_arg, returns_sret_str } => {
            let this_ptr = cpu.x[0];
            if !is_ctor {
                unsafe { alt_to_classic_string(this_ptr as *mut u8, wide) };
            }
            let mut tmp_arg = [0u8; 24];
            let mut saved_arg = None;
            if let Some(ai) = const_str_arg {
                let p = cpu.x[ai];
                if p != 0 && p != this_ptr {
                    unsafe {
                        std::ptr::copy_nonoverlapping(p as *const u8, tmp_arg.as_mut_ptr(), 24);
                        alt_to_classic_string(tmp_arg.as_mut_ptr(), wide);
                    }
                    saved_arg = Some((ai, p));
                    cpu.x[ai] = tmp_arg.as_mut_ptr() as u64;
                }
            }
            let sret_dst = cpu.x[8];
            if returns_sret_str {
                call_host_sret(cpu, target, sret_dst, guest_stack_bounds);
                unsafe { classic_to_alt_string(sret_dst as *mut u8, wide) };
            } else {
                call_standard_host(cpu, target, guest_stack_bounds);
            }
            if let Some((ai, orig)) = saved_arg {
                if ai != 0 {
                    cpu.x[ai] = orig;
                }
            }
            if !is_dtor {
                unsafe { classic_to_alt_string(this_ptr as *mut u8, wide) };
            }
            return;
        }
        HostKind::ConstStrArg { idx, sret_str, sret_raw } => {
            let (sb, _) = stringbuf_obj_ptr(target, cpu.x[0], cpu.x[1]);
            if sb != 0 {
                unsafe { alt_to_classic_stringbuf(sb) };
            }
            let mut tmp_arg = [0u8; 24];
            let orig = cpu.x[idx];
            if orig != 0 {
                unsafe {
                    std::ptr::copy_nonoverlapping(orig as *const u8, tmp_arg.as_mut_ptr(), 24);
                    alt_to_classic_string(tmp_arg.as_mut_ptr(), false);
                }
                cpu.x[idx] = tmp_arg.as_mut_ptr() as u64;
            }
            if sret_str {
                let dst = cpu.x[8];
                call_host_sret(cpu, target, dst, guest_stack_bounds);
                unsafe { classic_to_alt_string(dst as *mut u8, false) };
            } else if sret_raw {
                let dst = cpu.x[8];
                call_host_sret(cpu, target, dst, guest_stack_bounds);
            } else {
                call_standard_host(cpu, target, guest_stack_bounds);
            }
            if sb != 0 {
                unsafe { classic_to_alt_stringbuf(sb) };
            }
            return;
        }
        HostKind::Hfa4D => {
            let mut rect = [0u64; 4];
            call_host_sret(cpu, target, rect.as_mut_ptr() as u64, guest_stack_bounds);
            cpu.v[0] = [rect[0], 0];
            cpu.v[1] = [rect[1], 0];
            cpu.v[2] = [rect[2], 0];
            cpu.v[3] = [rect[3], 0];
            return;
        }
        HostKind::WrapCb(idx) => {
            cpu.x[idx] = ensure_host_callable(cpu.x[idx]);
            call_standard_host(cpu, target, guest_stack_bounds);
            return;
        }
        HostKind::WrapSignal => {
            if cpu.x[1] > 1 {
                cpu.x[1] = ensure_host_callable(cpu.x[1]);
            }
            call_standard_host(cpu, target, guest_stack_bounds);
            return;
        }
        HostKind::FposArg { sret, has_which } => {
            let (sb, is_dtor) = stringbuf_obj_ptr(target, cpu.x[0], cpu.x[1]);
            if sb != 0 {
                unsafe { alt_to_classic_stringbuf(sb) };
            }
            // Arm64 passes 136-byte MacFpos by pointer in X1; SysV x86_64 expects 136 bytes on stack (18 qwords aligned).
            let mut fpos_words = [0u64; 18];
            let fpos_ptr = cpu.x[1];
            if fpos_ptr >= 0x10000 {
                unsafe {
                    std::ptr::copy_nonoverlapping(fpos_ptr as *const u8, fpos_words.as_mut_ptr() as *mut u8, 136);
                }
            }
            let mut call = SysVCall {
                func: target,
                gpr: [0; 6],
                _pad: 0,
                xmm: [[0; 2]; 8],
                stack_ptr: fpos_words.as_ptr() as u64,
                stack_words: 18,
                al_xmm_count: 0,
                ret_rax: 0,
                ret_rdx: 0,
                _pad2: 0,
                ret_xmm0: [0; 2],
                ret_xmm1: [0; 2],
            };
            if sret {
                call.gpr[0] = cpu.x[8]; // RDI = sret dst
                call.gpr[1] = cpu.x[0]; // RSI = this
                if has_which {
                    call.gpr[2] = cpu.x[2]; // RDX = which
                }
            } else {
                call.gpr[0] = cpu.x[0]; // RDI = this
                if has_which {
                    call.gpr[1] = cpu.x[2]; // RSI = which
                }
            }
            unsafe { rosetta_call_host_raw(&mut call) };
            if sb != 0 && !is_dtor {
                unsafe { classic_to_alt_stringbuf(sb) };
            }
            cpu.x[0] = call.ret_rax;
            cpu.x[1] = call.ret_rdx;
            cpu.pc = strip_pac(cpu.x[30]);
            return;
        }
        HostKind::Normal => {
            let (sb, is_dtor) = stringbuf_obj_ptr(target, cpu.x[0], cpu.x[1]);
            if sb != 0 {
                unsafe { alt_to_classic_stringbuf(sb) };
            }
            call_standard_host(cpu, target, guest_stack_bounds);
            if sb != 0 && !is_dtor {
                unsafe { classic_to_alt_stringbuf(sb) };
            }
        }
    }
}

fn stream_hook_map() -> &'static Mutex<HashMap<u64, u8>> {
    // 1 = basic_stringbuf/basic_streambuf, 2 = basic_stringbuf dtor,
    // 3 = basic_ostream/basic_istream, 4 = sentry ctor (arg1 = os), 5 = sentry dtor (*(this+8) = os)
    static M: OnceLock<Mutex<HashMap<u64, u8>>> = OnceLock::new();
    M.get_or_init(|| Mutex::new(HashMap::new()))
}

fn register_stream_hook(name: &str, addr: u64) {
    if !name.starts_with("__ZNSt3__1") && !name.starts_with("__ZNKSt3__1") {
        return;
    }
    let tag = if name.contains("15basic_stringbufIc") {
        if name.contains("D1Ev") || name.contains("D2Ev") || name.contains("D0Ev") {
            2
        } else {
            1
        }
    } else if name.contains("15basic_streambufIc") {
        1
    } else if (name.contains("13basic_ostreamIc") || name.contains("13basic_istreamIc")) && name.contains("6sentry") {
        if name.contains("C1E") || name.contains("C2E") { 4 } else { 5 }
    } else if name.contains("13basic_ostreamIc") || name.contains("13basic_istreamIc") {
        3
    } else {
        0
    };
    if tag != 0 {
        stream_hook_map().lock().unwrap().insert(addr, tag);
    }
}

fn stringbuf_vtbl_and_ovf() -> &'static (u64, u64) {
    static V: std::sync::OnceLock<(u64, u64)> = std::sync::OnceLock::new();
    V.get_or_init(|| {
        let vtbl = crate::frameworks::libcxx::resolve("__ZTVNSt3__115basic_stringbufIcNS_11char_traitsIcEENS_9allocatorIcEEEE")
            .map(|a| a + 16)
            .unwrap_or(0);
        let ovf = crate::frameworks::libcxx::resolve("__ZNSt3__115basic_stringbufIcNS_11char_traitsIcEENS_9allocatorIcEEE8overflowEi")
            .unwrap_or(0);
        (vtbl, ovf)
    })
}

fn check_stringbuf_ptr(sb: u64) -> u64 {
    if sb < 0x10000 || sb >= 0x0000_7fff_ffff_0000 || (sb & 7) != 0 {
        return 0;
    }
    let (vtbl, ovf) = stringbuf_vtbl_and_ovf();
    let obj_vtbl = unsafe { *(sb as *const u64) };
    if *vtbl != 0 && obj_vtbl == *vtbl {
        return sb;
    }
    if *ovf != 0 && obj_vtbl >= 0x10000 && obj_vtbl < 0x0000_7fff_ffff_0000 && (obj_vtbl & 7) == 0 {
        if unsafe { *((obj_vtbl + 0x68) as *const u64) } == *ovf {
            return sb;
        }
    }
    0
}

fn stream_rdbuf_stringbuf(os: u64) -> u64 {
    if os < 0x10000 || os >= 0x0000_7fff_ffff_0000 || (os & 7) != 0 {
        return 0;
    }
    let vtbl = unsafe { *(os as *const u64) };
    if vtbl < 0x10000 || vtbl >= 0x0000_7fff_ffff_0000 || (vtbl & 7) != 0 {
        return 0;
    }
    let vbase_off = unsafe { *((vtbl - 0x18) as *const i64) };
    if !(0..=512).contains(&vbase_off) {
        return 0;
    }
    let ios_base = (os as i64 + vbase_off) as u64;
    let sb = unsafe { *((ios_base + 0x28) as *const u64) };
    check_stringbuf_ptr(sb)
}

fn stringbuf_obj_ptr(target: u64, this: u64, arg1: u64) -> (u64, bool) {
    let tag = stream_hook_map().lock().unwrap().get(&target).copied().unwrap_or(0);
    match tag {
        1 => (check_stringbuf_ptr(this), false),
        2 => (check_stringbuf_ptr(this), true),
        3 => (stream_rdbuf_stringbuf(this), false),
        4 => (stream_rdbuf_stringbuf(arg1), false),
        5 => {
            if this >= 0x10000 && this < 0x0000_7fff_ffff_0000 && (this & 7) == 0 {
                let os = unsafe { *((this + 8) as *const u64) };
                (stream_rdbuf_stringbuf(os), false)
            } else {
                (0, false)
            }
        }
        _ => (0, false),
    }
}

/// Convert `std::__1::basic_stringbuf<char>` from Apple arm64 alternate SSO layout to Linux classic layout.
/// In SSO mode, `basic_stringbuf` keeps its 7 streambuf/high-water pointers (`+0x10..+0x38`, `+0x58`)
/// pointing directly into `__str_`'s inline buffer (`+0x40` in alt layout vs `+0x41` in classic layout),
/// and writes characters through `pptr` without necessarily updating `__str_`'s length byte. We therefore
/// preserve all 22 inline SSO bytes and shift any pointers inside `[str_p, str_p + 23]` by `+1`.
unsafe fn alt_to_classic_stringbuf(sb: u64) {
    const PTR_OFFS: [u64; 7] = [0x10, 0x18, 0x20, 0x28, 0x30, 0x38, 0x58];
    let str_p = sb + 0x40;
    let b = std::slice::from_raw_parts_mut(str_p as *mut u8, 24);
    if b[23] & 0x80 != 0 {
        alt_to_classic_string(str_p as *mut u8, false);
    } else {
        let len = (b[23] as usize).min(22);
        let mut tmp = [0u8; 24];
        tmp[0] = (len as u8) << 1;
        tmp[1..23].copy_from_slice(&b[0..22]);
        b.copy_from_slice(&tmp);
        for off in PTR_OFFS {
            let slot = (sb + off) as *mut u64;
            let p = slot.read_unaligned();
            if p >= str_p && p <= str_p + 23 {
                slot.write_unaligned(p + 1);
            }
        }
    }
}

/// Inverse of `alt_to_classic_stringbuf`: convert `basic_stringbuf<char>` back from classic to Apple arm64 alt layout.
unsafe fn classic_to_alt_stringbuf(sb: u64) {
    const PTR_OFFS: [u64; 7] = [0x10, 0x18, 0x20, 0x28, 0x30, 0x38, 0x58];
    let str_p = sb + 0x40;
    let b = std::slice::from_raw_parts_mut(str_p as *mut u8, 24);
    if b[0] & 1 != 0 {
        classic_to_alt_string(str_p as *mut u8, false);
    } else {
        let len = ((b[0] >> 1) as usize).min(22);
        let mut tmp = [0u8; 24];
        tmp[0..22].copy_from_slice(&b[1..23]);
        tmp[23] = len as u8;
        b.copy_from_slice(&tmp);
        for off in PTR_OFFS {
            let slot = (sb + off) as *mut u64;
            let p = slot.read_unaligned();
            if p >= str_p + 1 && p <= str_p + 24 {
                slot.write_unaligned(p - 1);
            }
        }
    }
}

fn read_guest_stack_words(sp: u64, bounds: (u64, u64), out: &mut [u64]) -> usize {
    if sp == 0 {
        return 0;
    }
    let avail_bytes = if sp >= bounds.0 && sp < bounds.1 {
        bounds.1 - sp
    } else {
        0x1000 - (sp & 0xfff)
    };
    let n = ((avail_bytes / 8) as usize).min(out.len());
    for i in 0..n {
        out[i] = unsafe { ((sp + i as u64 * 8) as *const u64).read_unaligned() };
    }
    n
}

fn call_standard_host(cpu: &mut Cpu, target: u64, guest_stack_bounds: (u64, u64)) {
    let mut stack_buf = [0u64; 18];
    // Arm64 x6, x7 become SysV stack[0], stack[1], followed by guest [SP..]
    stack_buf[0] = cpu.x[6];
    stack_buf[1] = cpu.x[7];
    let extra = read_guest_stack_words(cpu.x[31], guest_stack_bounds, &mut stack_buf[2..18]);
    let words = ((2 + extra) + 1) & !1; // even for 16-byte stack alignment

    let mut call = SysVCall {
        func: target,
        gpr: [cpu.x[0], cpu.x[1], cpu.x[2], cpu.x[3], cpu.x[4], cpu.x[5]],
        _pad: 0,
        xmm: [
            cpu.v[0], cpu.v[1], cpu.v[2], cpu.v[3], cpu.v[4], cpu.v[5], cpu.v[6], cpu.v[7],
        ],
        stack_ptr: stack_buf.as_ptr() as u64,
        stack_words: words as u64,
        al_xmm_count: 8,
        ret_rax: 0,
        ret_rdx: 0,
        _pad2: 0,
        ret_xmm0: [0, 0],
        ret_xmm1: [0, 0],
    };
    unsafe { rosetta_call_host_raw(&mut call) };
    cpu.x[0] = call.ret_rax;
    cpu.x[1] = call.ret_rdx;
    cpu.v[0] = call.ret_xmm0;
    cpu.v[1] = call.ret_xmm1;
    cpu.pc = strip_pac(cpu.x[30]);
}

/// Dispatch `objc_msgSend` / `Super` / `Super2` from guest arm64 code.
fn dispatch_objc_msgsend(cpu: &mut Cpu, is_super: bool, is_super2: bool, guest_stack_bounds: (u64, u64)) {
    let (recv, cls) = if is_super {
        let sup_ptr = cpu.x[0];
        if sup_ptr == 0 {
            (0, 0)
        } else {
            let r = unsafe { (sup_ptr as *const u64).read_unaligned() };
            let mut c = unsafe { ((sup_ptr + 8) as *const u64).read_unaligned() };
            if is_super2 && c != 0 {
                c = unsafe { ((c + 8) as *const u64).read_unaligned() };
            }
            cpu.x[0] = r;
            (r, c)
        }
    } else {
        let r = cpu.x[0];
        if r == 0 {
            (0, 0)
        } else if r & 1 != 0 {
            let c = unsafe { crate::frameworks::objc::obuntu_objc_tagged_class(r) };
            (r, c)
        } else {
            let c = unsafe { (r as *const u64).read_unaligned() };
            (r, c)
        }
    };

    if recv == 0 || cls == 0 {
        cpu.x[0] = 0;
        cpu.x[1] = 0;
        cpu.v[0] = [0, 0];
        cpu.v[1] = [0, 0];
        cpu.v[2] = [0, 0];
        cpu.v[3] = [0, 0];
        cpu.pc = strip_pac(cpu.x[30]);
        return;
    }

    let sel = cpu.x[1];
    let (imp, types) = crate::frameworks::objc::lookup_imp_and_types(cls, sel);
    if imp == 0 {
        cpu.x[0] = 0;
        cpu.pc = strip_pac(cpu.x[30]);
        return;
    }

    // If the resolved IMP is guest arm64 code (either raw or wrapped in our thunk), jump straight into guest!
    if let Some(gpc) = unwrap_thunk(imp) {
        cpu.pc = gpc;
        return;
    }
    if super::is_guest_code(imp) {
        cpu.pc = imp;
        return;
    }

    // Host Rust framework IMP! Check Apple arm64 stack-based ObjC variadic selectors first.
    if sel != 0 {
        let sel_str = unsafe { std::ffi::CStr::from_ptr(sel as *const c_char).to_str().unwrap_or("") };
        match sel_str {
            "arrayWithObjects:"
            | "initWithObjects:"
            | "setWithObjects:"
            | "orderedSetWithObjects:"
            | "dictionaryWithObjectsAndKeys:"
            | "initWithObjectsAndKeys:" => {
                call_host_objc_nil_variadic(cpu, imp, 3, guest_stack_bounds);
                return;
            }
            "initWithColorsAndLocations:" => {
                call_host_objc_colors_locs_variadic(cpu, imp, guest_stack_bounds);
                return;
            }
            "predicateWithFormat:" => {
                call_host_objc_format_variadic(cpu, imp, 3, 2, guest_stack_bounds);
                return;
            }
            "raise:format:" => {
                call_host_objc_format_variadic(cpu, imp, 4, 3, guest_stack_bounds);
                return;
            }
            "handleFailureInMethod:object:file:lineNumber:description:" => {
                call_host_objc_format_variadic(cpu, imp, 7, 6, guest_stack_bounds);
                return;
            }
            "handleFailureInFunction:file:lineNumber:description:" => {
                call_host_objc_format_variadic(cpu, imp, 6, 5, guest_stack_bounds);
                return;
            }
            "stringWithFormat:" | "localizedStringWithFormat:" => {
                let mut va = SysVVaList::from_arm64_va(cpu.x[31]);
                let alloc_obj = unsafe { crate::frameworks::objc::msg_send(recv, "alloc", &[]) };
                let inst_cls = if alloc_obj != 0 { crate::frameworks::objc::object_get_class(alloc_obj) } else { 0 };
                let va_sel = crate::frameworks::objc::selector("initWithFormat:arguments:");
                let (va_imp, _) = crate::frameworks::objc::lookup_imp_and_types(inst_cls, va_sel);
                if alloc_obj != 0 && va_imp != 0 {
                    let f: unsafe extern "C" fn(u64, u64, u64, *mut SysVVaList) -> u64 = unsafe { std::mem::transmute(va_imp as usize) };
                    let res = unsafe { f(alloc_obj, va_sel, cpu.x[2], &mut va) };
                    cpu.x[0] = unsafe { crate::frameworks::objc::msg_send(res, "autorelease", &[]) };
                    cpu.pc = strip_pac(cpu.x[30]);
                    return;
                }
                call_host_objc_format_variadic(cpu, imp, 3, 2, guest_stack_bounds);
                return;
            }
            "initWithFormat:" => {
                let mut va = SysVVaList::from_arm64_va(cpu.x[31]);
                let va_sel = crate::frameworks::objc::selector("initWithFormat:arguments:");
                let (va_imp, _) = crate::frameworks::objc::lookup_imp_and_types(cls, va_sel);
                if va_imp != 0 {
                    let f: unsafe extern "C" fn(u64, u64, u64, *mut SysVVaList) -> u64 = unsafe { std::mem::transmute(va_imp as usize) };
                    cpu.x[0] = unsafe { f(recv, va_sel, cpu.x[2], &mut va) };
                    cpu.pc = strip_pac(cpu.x[30]);
                    return;
                }
                call_host_objc_format_variadic(cpu, imp, 3, 2, guest_stack_bounds);
                return;
            }
            "initWithFormat:locale:" => {
                let mut va = SysVVaList::from_arm64_va(cpu.x[31]);
                let va_sel = crate::frameworks::objc::selector("initWithFormat:locale:arguments:");
                let (va_imp, _) = crate::frameworks::objc::lookup_imp_and_types(cls, va_sel);
                if va_imp != 0 {
                    let f: unsafe extern "C" fn(u64, u64, u64, u64, *mut SysVVaList) -> u64 = unsafe { std::mem::transmute(va_imp as usize) };
                    cpu.x[0] = unsafe { f(recv, va_sel, cpu.x[2], cpu.x[3], &mut va) };
                    cpu.pc = strip_pac(cpu.x[30]);
                    return;
                }
                call_host_objc_format_variadic(cpu, imp, 4, 2, guest_stack_bounds);
                return;
            }
            "initWithFormat:arguments:" => {
                let mut va = SysVVaList::from_arm64_va(cpu.x[3]);
                let f: unsafe extern "C" fn(u64, u64, u64, *mut SysVVaList) -> u64 = unsafe { std::mem::transmute(imp as usize) };
                cpu.x[0] = unsafe { f(recv, sel, cpu.x[2], &mut va) };
                cpu.pc = strip_pac(cpu.x[30]);
                return;
            }
            "initWithFormat:locale:arguments:" => {
                let mut va = SysVVaList::from_arm64_va(cpu.x[4]);
                let f: unsafe extern "C" fn(u64, u64, u64, u64, *mut SysVVaList) -> u64 = unsafe { std::mem::transmute(imp as usize) };
                cpu.x[0] = unsafe { f(recv, sel, cpu.x[2], cpu.x[3], &mut va) };
                cpu.pc = strip_pac(cpu.x[30]);
                return;
            }
            "appendFormat:" | "stringByAppendingFormat:" => {
                let mut va = SysVVaList::from_arm64_va(cpu.x[31]);
                let ns_cls = crate::frameworks::objc::class_by_name("NSString");
                let alloc_obj = unsafe { crate::frameworks::objc::msg_send(ns_cls, "alloc", &[]) };
                let inst_cls = if alloc_obj != 0 { crate::frameworks::objc::object_get_class(alloc_obj) } else { 0 };
                let va_sel = crate::frameworks::objc::selector("initWithFormat:arguments:");
                let (va_imp, _) = crate::frameworks::objc::lookup_imp_and_types(inst_cls, va_sel);
                if alloc_obj != 0 && va_imp != 0 {
                    let f: unsafe extern "C" fn(u64, u64, u64, *mut SysVVaList) -> u64 = unsafe { std::mem::transmute(va_imp as usize) };
                    let piece = unsafe { f(alloc_obj, va_sel, cpu.x[2], &mut va) };
                    if sel_str == "appendFormat:" {
                        unsafe { crate::frameworks::objc::msg_send(recv, "appendString:", &[piece]) };
                    } else {
                        cpu.x[0] = unsafe { crate::frameworks::objc::msg_send(recv, "stringByAppendingString:", &[piece]) };
                    }
                    unsafe { crate::frameworks::objc::msg_send(piece, "release", &[]) };
                    cpu.pc = strip_pac(cpu.x[30]);
                    return;
                }
                call_host_objc_format_variadic(cpu, imp, 3, 2, guest_stack_bounds);
                return;
            }
            _ => {}
        }
    }

    // Host Rust framework IMP! Check ObjC type encoding for >16B struct returns (HFA or sret),
    // >16B struct parameters, packed float HFA (2..4 floats packed into XMM pairs on SysV),
    // or 16B GP structs straddling SysV's 6-register GP boundary.
    if let Some(ref enc) = types {
        if let Some((ret_ty, param_tys)) = parse_objc_signature(enc.as_bytes()) {
            let needs_special = ret_ty.size > 16
                || matches!(ret_ty.hfa, ObjcHfa::Float(n) if n >= 2)
                || param_tys.iter().any(|p| {
                    p.size > 16
                        || matches!(p.hfa, ObjcHfa::Float(n) if n >= 2)
                        || (p.size > 8 && p.size <= 16 && matches!(p.hfa, ObjcHfa::None))
                });
            if needs_special {
                call_host_objc_abi(cpu, imp, &ret_ty, &param_tys, guest_stack_bounds);
                return;
            }
        }
    }

    call_standard_host(cpu, imp, guest_stack_bounds);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FormatArgKind {
    Gp,
    Float,
}

/// Parse printf / NSString / NSPredicate format specifiers to determine whether each
/// variadic argument is an integer/pointer (`Gp`) or floating-point (`Float`, promoted to `f64`).
fn parse_objc_format_varargs(fmt: &str) -> Vec<FormatArgKind> {
    let b = fmt.as_bytes();
    let mut i = 0usize;
    let mut seq: Vec<FormatArgKind> = Vec::new();
    let mut pos_map: Vec<Option<FormatArgKind>> = Vec::new();
    let mut used_pos = false;

    let mut record = |pos: Option<usize>, kind: FormatArgKind| {
        if let Some(p) = pos {
            if p >= 1 && p <= 64 {
                used_pos = true;
                if pos_map.len() < p {
                    pos_map.resize(p, None);
                }
                pos_map[p - 1] = Some(kind);
            }
        } else if seq.len() < 64 {
            seq.push(kind);
        }
    };

    let parse_pos = |b: &[u8], i: &mut usize| -> Option<usize> {
        let start = *i;
        let mut val = 0usize;
        let mut digits = 0usize;
        while *i < b.len() && b[*i].is_ascii_digit() {
            val = val.saturating_mul(10).saturating_add((b[*i] - b'0') as usize);
            *i += 1;
            digits += 1;
        }
        if digits > 0 && *i < b.len() && b[*i] == b'$' {
            *i += 1;
            Some(val)
        } else {
            *i = start;
            None
        }
    };

    while i < b.len() {
        if b[i] != b'%' {
            i += 1;
            continue;
        }
        i += 1;
        if i >= b.len() {
            break;
        }
        if b[i] == b'%' {
            i += 1;
            continue;
        }
        let arg_pos = parse_pos(b, &mut i);
        // Flags
        while i < b.len() && matches!(b[i], b'-' | b'+' | b' ' | b'#' | b'0' | b'\'') {
            i += 1;
        }
        // Width
        if i < b.len() && b[i] == b'*' {
            i += 1;
            let w_pos = parse_pos(b, &mut i);
            record(w_pos, FormatArgKind::Gp);
        } else {
            while i < b.len() && b[i].is_ascii_digit() {
                i += 1;
            }
        }
        // Precision
        if i < b.len() && b[i] == b'.' {
            i += 1;
            if i < b.len() && b[i] == b'*' {
                i += 1;
                let p_pos = parse_pos(b, &mut i);
                record(p_pos, FormatArgKind::Gp);
            } else {
                while i < b.len() && b[i].is_ascii_digit() {
                    i += 1;
                }
            }
        }
        // Length modifiers
        while i < b.len() && matches!(b[i], b'h' | b'l' | b'q' | b'j' | b'z' | b't' | b'L') {
            i += 1;
        }
        if i >= b.len() {
            break;
        }
        let conv = b[i];
        i += 1;
        let kind = match conv {
            b'f' | b'F' | b'e' | b'E' | b'g' | b'G' | b'a' | b'A' => FormatArgKind::Float,
            _ => FormatArgKind::Gp,
        };
        record(arg_pos, kind);
    }

    if used_pos {
        pos_map.into_iter().map(|k| k.unwrap_or(FormatArgKind::Gp)).collect()
    } else {
        seq
    }
}

fn guest_stack_avail_words(sp: u64, bounds: (u64, u64), max_words: usize) -> usize {
    if sp == 0 {
        return 0;
    }
    let avail_bytes = if sp >= bounds.0 && sp < bounds.1 {
        bounds.1 - sp
    } else {
        0x1000 - (sp & 0xfff)
    };
    ((avail_bytes / 8) as usize).min(max_words)
}

/// Marshal an Apple arm64 nil-terminated pointer variadic ObjC call (e.g. `arrayWithObjects:`,
/// `initWithObjects:`, `setWithObjects:`, `dictionaryWithObjectsAndKeys:`) to SysV x86-64.
fn call_host_objc_nil_variadic(
    cpu: &mut Cpu,
    target: u64,
    fixed_gp: usize,
    guest_stack_bounds: (u64, u64),
) {
    let mut gpr = [0u64; 6];
    let mut sysv_stack: Vec<u64> = Vec::new();
    let mut sg = 0usize;

    let push_gp = |val: u64, gpr: &mut [u64; 6], sg: &mut usize, stk: &mut Vec<u64>| {
        if *sg < 6 {
            gpr[*sg] = val;
            *sg += 1;
        } else {
            stk.push(val);
        }
    };

    for i in 0..fixed_gp.min(8) {
        push_gp(cpu.x[i], &mut gpr, &mut sg, &mut sysv_stack);
    }

    let first_obj = if fixed_gp > 0 { cpu.x[fixed_gp - 1] } else { 0 };
    if first_obj != 0 {
        let sp = cpu.x[31];
        let avail = guest_stack_avail_words(sp, guest_stack_bounds, 256);
        let mut saw_nil = false;
        for i in 0..avail {
            let w = unsafe { ((sp + i as u64 * 8) as *const u64).read_unaligned() };
            push_gp(w, &mut gpr, &mut sg, &mut sysv_stack);
            if w == 0 {
                saw_nil = true;
                break;
            }
        }
        if !saw_nil {
            push_gp(0, &mut gpr, &mut sg, &mut sysv_stack);
        }
    } else {
        push_gp(0, &mut gpr, &mut sg, &mut sysv_stack);
    }

    if sysv_stack.len() % 2 != 0 {
        sysv_stack.push(0);
    }

    let mut call = SysVCall {
        func: target,
        gpr,
        _pad: 0,
        xmm: [[0; 2]; 8],
        stack_ptr: if sysv_stack.is_empty() { 0 } else { sysv_stack.as_ptr() as u64 },
        stack_words: sysv_stack.len() as u64,
        al_xmm_count: 0,
        ret_rax: 0,
        ret_rdx: 0,
        _pad2: 0,
        ret_xmm0: [0, 0],
        ret_xmm1: [0, 0],
    };
    unsafe { rosetta_call_host_raw(&mut call) };
    cpu.x[0] = call.ret_rax;
    cpu.x[1] = call.ret_rdx;
    cpu.v[0] = call.ret_xmm0;
    cpu.v[1] = call.ret_xmm1;
    cpu.pc = strip_pac(cpu.x[30]);
}

/// Marshal `-[NSGradient initWithColorsAndLocations:firstColor, loc0, color1, loc1, ..., nil]`.
fn call_host_objc_colors_locs_variadic(
    cpu: &mut Cpu,
    target: u64,
    guest_stack_bounds: (u64, u64),
) {
    let mut gpr = [cpu.x[0], cpu.x[1], cpu.x[2], 0, 0, 0];
    let mut xmm = [[0u64; 2]; 8];
    let mut sysv_stack: Vec<u64> = Vec::new();
    let mut sg = 3usize;
    let mut sf = 0usize;

    if cpu.x[2] != 0 {
        let sp = cpu.x[31];
        let avail = guest_stack_avail_words(sp, guest_stack_bounds, 128);
        let mut idx = 0usize;
        let mut saw_nil = false;
        while idx + 1 < avail {
            let loc_bits = unsafe { ((sp + idx as u64 * 8) as *const u64).read_unaligned() };
            let next_col = unsafe { ((sp + (idx + 1) as u64 * 8) as *const u64).read_unaligned() };
            idx += 2;
            if sf < 8 {
                xmm[sf] = [loc_bits, 0];
                sf += 1;
            } else {
                sysv_stack.push(loc_bits);
            }
            if sg < 6 {
                gpr[sg] = next_col;
                sg += 1;
            } else {
                sysv_stack.push(next_col);
            }
            if next_col == 0 {
                saw_nil = true;
                break;
            }
        }
        if !saw_nil {
            if sg < 6 {
                gpr[sg] = 0;
            } else {
                sysv_stack.push(0);
            }
        }
    }

    if sysv_stack.len() % 2 != 0 {
        sysv_stack.push(0);
    }

    let mut call = SysVCall {
        func: target,
        gpr,
        _pad: 0,
        xmm,
        stack_ptr: if sysv_stack.is_empty() { 0 } else { sysv_stack.as_ptr() as u64 },
        stack_words: sysv_stack.len() as u64,
        al_xmm_count: sf.min(8) as u64,
        ret_rax: 0,
        ret_rdx: 0,
        _pad2: 0,
        ret_xmm0: [0, 0],
        ret_xmm1: [0, 0],
    };
    unsafe { rosetta_call_host_raw(&mut call) };
    cpu.x[0] = call.ret_rax;
    cpu.x[1] = call.ret_rdx;
    cpu.v[0] = call.ret_xmm0;
    cpu.v[1] = call.ret_xmm1;
    cpu.pc = strip_pac(cpu.x[30]);
}

/// Marshal an Apple arm64 format-string variadic ObjC call (e.g. `predicateWithFormat:`,
/// `raise:format:`, `handleFailureInMethod:...`) to SysV x86-64 using the format string to route
/// integer/pointer args to GP regs and float/double args to XMM regs (setting `al = xmm_count`).
fn call_host_objc_format_variadic(
    cpu: &mut Cpu,
    target: u64,
    fixed_gp: usize,
    fmt_arg_idx: usize,
    guest_stack_bounds: (u64, u64),
) {
    let fmt_obj = cpu.x[fmt_arg_idx];
    let fmt_str = if fmt_obj != 0 {
        let utf8 = unsafe { crate::frameworks::objc::msg_send(fmt_obj, "UTF8String", &[]) } as *const c_char;
        if !utf8.is_null() {
            unsafe { CStr::from_ptr(utf8) }.to_string_lossy().into_owned()
        } else {
            String::new()
        }
    } else {
        String::new()
    };
    call_host_objc_format_variadic_with_str(cpu, target, fixed_gp, &fmt_str, guest_stack_bounds);
}

fn call_host_objc_format_variadic_with_str(
    cpu: &mut Cpu,
    target: u64,
    fixed_gp: usize,
    fmt_str: &str,
    guest_stack_bounds: (u64, u64),
) {
    let kinds = parse_objc_format_varargs(fmt_str);

    let mut gpr = [0u64; 6];
    let mut xmm = [[0u64; 2]; 8];
    let mut sysv_stack: Vec<u64> = Vec::new();
    let mut sg = 0usize;
    let mut sf = 0usize;

    for i in 0..fixed_gp.min(8) {
        if sg < 6 {
            gpr[sg] = cpu.x[i];
            sg += 1;
        } else {
            sysv_stack.push(cpu.x[i]);
        }
    }

    let mut va_words = vec![0u64; kinds.len()];
    let n_read = read_guest_stack_words(cpu.x[31], guest_stack_bounds, &mut va_words);
    for (i, kind) in kinds.iter().enumerate() {
        let w = if i < n_read { va_words[i] } else { 0 };
        match kind {
            FormatArgKind::Float => {
                if sf < 8 {
                    xmm[sf] = [w, 0];
                    sf += 1;
                } else {
                    sysv_stack.push(w);
                }
            }
            FormatArgKind::Gp => {
                if sg < 6 {
                    gpr[sg] = w;
                    sg += 1;
                } else {
                    sysv_stack.push(w);
                }
            }
        }
    }

    if sysv_stack.len() % 2 != 0 {
        sysv_stack.push(0);
    }

    let mut call = SysVCall {
        func: target,
        gpr,
        _pad: 0,
        xmm,
        stack_ptr: if sysv_stack.is_empty() { 0 } else { sysv_stack.as_ptr() as u64 },
        stack_words: sysv_stack.len() as u64,
        al_xmm_count: sf.min(8) as u64,
        ret_rax: 0,
        ret_rdx: 0,
        _pad2: 0,
        ret_xmm0: [0, 0],
        ret_xmm1: [0, 0],
    };
    unsafe { rosetta_call_host_raw(&mut call) };
    cpu.x[0] = call.ret_rax;
    cpu.x[1] = call.ret_rdx;
    cpu.v[0] = call.ret_xmm0;
    cpu.v[1] = call.ret_xmm1;
    cpu.pc = strip_pac(cpu.x[30]);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ObjcHfa {
    None,
    Float(usize),
    Double(usize),
}

#[derive(Clone, Copy, Debug)]
struct ObjcTypeInfo {
    size: usize,
    align: usize,
    hfa: ObjcHfa,
    is_fp: bool,
}

impl ObjcTypeInfo {
    const fn gp(size: usize) -> Self {
        Self { size, align: if size == 0 { 1 } else { size }, hfa: ObjcHfa::None, is_fp: false }
    }
}

fn align_up(v: usize, a: usize) -> usize {
    if a <= 1 { v } else { (v + a - 1) & !(a - 1) }
}

fn skip_objc_qual_and_digits(b: &[u8], i: &mut usize) {
    while *i < b.len() {
        match b[*i] {
            b'r' | b'n' | b'N' | b'o' | b'O' | b'R' | b'V' | b'A' | b'0'..=b'9' => *i += 1,
            _ => break,
        }
    }
}

fn parse_objc_one(b: &[u8], i: &mut usize) -> Option<ObjcTypeInfo> {
    skip_objc_qual_and_digits(b, i);
    if *i >= b.len() {
        return None;
    }
    let ch = b[*i];
    *i += 1;
    let ty = match ch {
        b'v' => ObjcTypeInfo::gp(0),
        b'c' | b'C' | b'B' => ObjcTypeInfo::gp(1),
        b's' | b'S' => ObjcTypeInfo::gp(2),
        b'i' | b'I' => ObjcTypeInfo::gp(4),
        b'l' | b'L' | b'q' | b'Q' | b'*' | b'#' | b':' => ObjcTypeInfo::gp(8),
        b'@' => {
            if *i < b.len() && b[*i] == b'?' {
                *i += 1;
            } else if *i < b.len() && b[*i] == b'"' {
                *i += 1;
                while *i < b.len() && b[*i] != b'"' {
                    *i += 1;
                }
                if *i < b.len() {
                    *i += 1;
                }
            }
            ObjcTypeInfo::gp(8)
        }
        b'^' => {
            let _ = parse_objc_one(b, i);
            ObjcTypeInfo::gp(8)
        }
        b'f' => ObjcTypeInfo { size: 4, align: 4, hfa: ObjcHfa::Float(1), is_fp: true },
        b'd' => ObjcTypeInfo { size: 8, align: 8, hfa: ObjcHfa::Double(1), is_fp: true },
        b'[' => {
            let mut n = 0usize;
            while *i < b.len() && b[*i].is_ascii_digit() {
                n = n.saturating_mul(10).saturating_add((b[*i] - b'0') as usize);
                *i += 1;
            }
            let elem = parse_objc_one(b, i).unwrap_or(ObjcTypeInfo::gp(8));
            if *i < b.len() && b[*i] == b']' {
                *i += 1;
            }
            let sz = n.saturating_mul(align_up(elem.size, elem.align));
            let hfa = match elem.hfa {
                ObjcHfa::Float(k) if n > 0 && k * n <= 4 => ObjcHfa::Float(k * n),
                ObjcHfa::Double(k) if n > 0 && k * n <= 4 => ObjcHfa::Double(k * n),
                _ => ObjcHfa::None,
            };
            ObjcTypeInfo { size: sz, align: elem.align, hfa, is_fp: !matches!(hfa, ObjcHfa::None) }
        }
        b'{' | b'(' => {
            let close = if ch == b'{' { b'}' } else { b')' };
            let is_union = ch == b'(';
            // Skip struct/union name up to '=' or close
            while *i < b.len() && b[*i] != b'=' && b[*i] != close {
                *i += 1;
            }
            if *i >= b.len() {
                return None;
            }
            if b[*i] == close {
                *i += 1;
                return Some(ObjcTypeInfo::gp(8));
            }
            *i += 1; // skip '='
            let mut off = 0usize;
            let mut max_align = 1usize;
            let mut hfa: Option<ObjcHfa> = None;
            let mut hfa_ok = !is_union;
            while *i < b.len() && b[*i] != close {
                // Skip optional quoted field name: "origin"
                if b[*i] == b'"' {
                    *i += 1;
                    while *i < b.len() && b[*i] != b'"' {
                        *i += 1;
                    }
                    if *i < b.len() {
                        *i += 1;
                    }
                    continue;
                }
                let Some(f) = parse_objc_one(b, i) else { break };
                max_align = max_align.max(f.align);
                if is_union {
                    off = off.max(f.size);
                } else {
                    let aligned = align_up(off, f.align);
                    if aligned != off {
                        hfa_ok = false;
                    }
                    off = aligned + f.size;
                    if hfa_ok {
                        hfa = match (hfa, f.hfa) {
                            (None, ObjcHfa::Float(n)) if n <= 4 => Some(ObjcHfa::Float(n)),
                            (None, ObjcHfa::Double(n)) if n <= 4 => Some(ObjcHfa::Double(n)),
                            (Some(ObjcHfa::Float(a)), ObjcHfa::Float(b)) if a + b <= 4 => Some(ObjcHfa::Float(a + b)),
                            (Some(ObjcHfa::Double(a)), ObjcHfa::Double(b)) if a + b <= 4 => Some(ObjcHfa::Double(a + b)),
                            _ => {
                                hfa_ok = false;
                                None
                            }
                        };
                    }
                }
            }
            if *i < b.len() && b[*i] == close {
                *i += 1;
            }
            let sz = align_up(off, max_align);
            let final_hfa = if hfa_ok { hfa.unwrap_or(ObjcHfa::None) } else { ObjcHfa::None };
            ObjcTypeInfo { size: sz, align: max_align, hfa: final_hfa, is_fp: !matches!(final_hfa, ObjcHfa::None) }
        }
        _ => ObjcTypeInfo::gp(8),
    };
    while *i < b.len() && b[*i].is_ascii_digit() {
        *i += 1;
    }
    Some(ty)
}

fn parse_objc_signature(b: &[u8]) -> Option<(ObjcTypeInfo, Vec<ObjcTypeInfo>)> {
    let mut i = 0;
    let ret = parse_objc_one(b, &mut i)?;
    let mut params = Vec::new();
    while i < b.len() {
        let before = i;
        if let Some(p) = parse_objc_one(b, &mut i) {
            params.push(p);
        }
        if i == before {
            break;
        }
    }
    Some((ret, params))
}

fn call_host_objc_abi(
    cpu: &mut Cpu,
    target: u64,
    ret_ty: &ObjcTypeInfo,
    params: &[ObjcTypeInfo],
    guest_stack_bounds: (u64, u64),
) {
    let mut gpr = [0u64; 6];
    let mut xmm = [[0u64; 2]; 8];
    let mut sysv_stack: Vec<u64> = Vec::with_capacity(24);
    let mut sg = 0usize; // SysV GP index (0..6)
    let mut sf = 0usize; // SysV XMM index (0..8)

    let mut hfa_ret_buf = [0u64; 4];
    let ret_is_sret = ret_ty.size > 16;
    let ret_is_hfa = ret_is_sret && !matches!(ret_ty.hfa, ObjcHfa::None);
    if ret_is_sret {
        gpr[0] = if ret_is_hfa { hfa_ret_buf.as_mut_ptr() as u64 } else { cpu.x[8] };
        sg = 1;
    }

    let mut ag = 0usize; // ARM64 GP index (0..8)
    let mut af = 0usize; // ARM64 SIMD index (0..8)
    let mut a_sp = cpu.x[31]; // ARM64 guest stack cursor

    let read_a_stack = |sp: &mut u64, align: usize, size: usize| -> Vec<u64> {
        // Apple arm64 Darwin PCS packs non-variadic stack arguments to their natural alignment.
        let a = align.max(1);
        *sp = align_up(*sp as usize, a) as u64;
        let words = (size + 7) / 8;
        let mut out = vec![0u64; words];
        if size > 0 && *sp >= guest_stack_bounds.0 && *sp + (size as u64) <= guest_stack_bounds.1 {
            let mut rem = size;
            let mut cur = *sp;
            for k in 0..words {
                let take = rem.min(8);
                let mut bytes = [0u8; 8];
                unsafe {
                    std::ptr::copy_nonoverlapping(cur as *const u8, bytes.as_mut_ptr(), take);
                }
                out[k] = u64::from_le_bytes(bytes);
                cur += take as u64;
                rem -= take;
            }
        }
        *sp += size as u64;
        out
    };

    for p in params {
        if p.size == 0 {
            continue;
        }
        if p.size > 16 {
            // SysV always passes >16B structs on the stack by value.
            match p.hfa {
                ObjcHfa::Double(n) => {
                    if af + n <= 8 {
                        for k in 0..n {
                            sysv_stack.push(cpu.v[af + k][0]);
                        }
                        af += n;
                    } else {
                        af = 8;
                        sysv_stack.extend(read_a_stack(&mut a_sp, 8, n * 8));
                    }
                }
                ObjcHfa::Float(n) => {
                    let mut vals = [0u32; 4];
                    if af + n <= 8 {
                        for k in 0..n {
                            vals[k] = cpu.v[af + k][0] as u32;
                        }
                        af += n;
                    } else {
                        af = 8;
                        let ws = read_a_stack(&mut a_sp, 4, n * 4);
                        for k in 0..n {
                            let w = ws.get(k / 2).copied().unwrap_or(0);
                            vals[k] = if k % 2 == 0 { w as u32 } else { (w >> 32) as u32 };
                        }
                    }
                    let qwords = (n + 1) / 2;
                    for q in 0..qwords {
                        let lo = vals[q * 2] as u64;
                        let hi = vals.get(q * 2 + 1).copied().unwrap_or(0) as u64;
                        sysv_stack.push(lo | (hi << 32));
                    }
                }
                ObjcHfa::None => {
                    // ARM64 passes non-HFA >16B composite by pointer in a GP register (or stack).
                    let ptr = if ag < 8 {
                        let v = cpu.x[ag];
                        ag += 1;
                        v
                    } else {
                        read_a_stack(&mut a_sp, 8, 8)[0]
                    };
                    let words = (p.size + 7) / 8;
                    if ptr >= 0x1000 {
                        for k in 0..words {
                            sysv_stack.push(unsafe { ((ptr + (k as u64) * 8) as *const u64).read_unaligned() });
                        }
                    } else {
                        for _ in 0..words {
                            sysv_stack.push(0);
                        }
                    }
                }
            }
        } else if let ObjcHfa::Double(n) = p.hfa {
            // 1 or 2 doubles (double, CGPoint, CGSize)
            let mut vals = [0u64; 2];
            if af + n <= 8 {
                for k in 0..n {
                    vals[k] = cpu.v[af + k][0];
                }
                af += n;
            } else {
                af = 8;
                let ws = read_a_stack(&mut a_sp, 8, n * 8);
                for k in 0..n {
                    vals[k] = ws[k];
                }
            }
            if sf + n <= 8 {
                for k in 0..n {
                    xmm[sf + k] = [vals[k], 0];
                }
                sf += n;
            } else {
                for k in 0..n {
                    sysv_stack.push(vals[k]);
                }
            }
        } else if let ObjcHfa::Float(n) = p.hfa {
            let mut vals = [0u32; 4];
            if af + n <= 8 {
                for k in 0..n {
                    vals[k] = cpu.v[af + k][0] as u32;
                }
                af += n;
            } else {
                af = 8;
                let ws = read_a_stack(&mut a_sp, 4, n * 4);
                for k in 0..n {
                    let w = ws.get(k / 2).copied().unwrap_or(0);
                    vals[k] = if k % 2 == 0 { w as u32 } else { (w >> 32) as u32 };
                }
            }
            let qwords = (n + 1) / 2;
            if sf + qwords <= 8 {
                for q in 0..qwords {
                    let lo = vals[q * 2] as u64;
                    let hi = vals.get(q * 2 + 1).copied().unwrap_or(0) as u64;
                    xmm[sf + q] = [lo | (hi << 32), 0];
                }
                sf += qwords;
            } else {
                for q in 0..qwords {
                    let lo = vals[q * 2] as u64;
                    let hi = vals.get(q * 2 + 1).copied().unwrap_or(0) as u64;
                    sysv_stack.push(lo | (hi << 32));
                }
            }
        } else {
            // Integer / pointer / <=16B integer struct (1 or 2 GP words)
            let words = (p.size + 7) / 8;
            let mut vals = [0u64; 2];
            if ag + words <= 8 {
                for k in 0..words {
                    vals[k] = cpu.x[ag + k];
                }
                ag += words;
            } else {
                ag = 8;
                let ws = read_a_stack(&mut a_sp, p.align, p.size);
                for k in 0..words {
                    vals[k] = ws[k];
                }
            }
            if sg + words <= 6 {
                for k in 0..words {
                    gpr[sg + k] = vals[k];
                }
                sg += words;
            } else {
                for k in 0..words {
                    sysv_stack.push(vals[k]);
                }
            }
        }
    }

    if sysv_stack.len() % 2 != 0 {
        sysv_stack.push(0);
    }

    let mut call = SysVCall {
        func: target,
        gpr,
        _pad: 0,
        xmm,
        stack_ptr: if sysv_stack.is_empty() { 0 } else { sysv_stack.as_ptr() as u64 },
        stack_words: sysv_stack.len() as u64,
        al_xmm_count: sf.min(8) as u64,
        ret_rax: 0,
        ret_rdx: 0,
        _pad2: 0,
        ret_xmm0: [0, 0],
        ret_xmm1: [0, 0],
    };
    unsafe { rosetta_call_host_raw(&mut call) };

    if ret_is_hfa {
        match ret_ty.hfa {
            ObjcHfa::Double(n) => {
                for k in 0..n.min(4) {
                    cpu.v[k] = [hfa_ret_buf[k], 0];
                }
            }
            ObjcHfa::Float(n) => {
                for k in 0..n.min(4) {
                    let w = hfa_ret_buf[k / 2];
                    let f = if k % 2 == 0 { w as u32 } else { (w >> 32) as u32 };
                    cpu.v[k] = [f as u64, 0];
                }
            }
            ObjcHfa::None => {}
        }
    } else if ret_is_sret {
        // Non-HFA >16B return was written directly to cpu.x[8] by SysV sret.
        cpu.x[0] = call.ret_rax;
    } else if let ObjcHfa::Float(n) = ret_ty.hfa {
        // SysV packs 2..4 floats into xmm0 (f0,f1) and xmm1 (f2,f3); arm64 returns in s0..s3.
        let words = [call.ret_xmm0[0], call.ret_xmm1[0]];
        for k in 0..n.min(4) {
            let w = words[k / 2];
            let f = if k % 2 == 0 { w as u32 } else { (w >> 32) as u32 };
            cpu.v[k] = [f as u64, 0];
        }
    } else {
        cpu.x[0] = call.ret_rax;
        cpu.x[1] = call.ret_rdx;
        cpu.v[0] = call.ret_xmm0;
        cpu.v[1] = call.ret_xmm1;
    }
    cpu.pc = strip_pac(cpu.x[30]);
}

/// Call a host SysV x86-64 function taking a hidden `sret` pointer in `rdi`,
/// shifting arm64 `x0..x4 -> rsi..r9` and `x5..x7 -> stack[0..3]`.
pub fn call_host_sret(cpu: &mut Cpu, target: u64, sret_ptr: u64, guest_stack_bounds: (u64, u64)) {
    let mut stack_buf = [0u64; 20];
    stack_buf[0] = cpu.x[5];
    stack_buf[1] = cpu.x[6];
    stack_buf[2] = cpu.x[7];
    let extra = read_guest_stack_words(cpu.x[31], guest_stack_bounds, &mut stack_buf[3..19]);
    let words = ((3 + extra) + 1) & !1;

    let mut call = SysVCall {
        func: target,
        gpr: [sret_ptr, cpu.x[0], cpu.x[1], cpu.x[2], cpu.x[3], cpu.x[4]],
        _pad: 0,
        xmm: [
            cpu.v[0], cpu.v[1], cpu.v[2], cpu.v[3], cpu.v[4], cpu.v[5], cpu.v[6], cpu.v[7],
        ],
        stack_ptr: stack_buf.as_ptr() as u64,
        stack_words: words as u64,
        al_xmm_count: 8,
        ret_rax: 0,
        ret_rdx: 0,
        _pad2: 0,
        ret_xmm0: [0, 0],
        ret_xmm1: [0, 0],
    };
    unsafe { rosetta_call_host_raw(&mut call) };
    cpu.x[0] = call.ret_rax;
    cpu.pc = strip_pac(cpu.x[30]);
}

/// Convert Apple arm64 `_LIBCPP_ABI_ALTERNATE_STRING_LAYOUT` (24B) -> Linux classic layout (24B).
unsafe fn alt_to_classic_string(p: *mut u8, wide: bool) {
    if p.is_null() {
        return;
    }
    let b = std::slice::from_raw_parts_mut(p, 24);
    if b[23] & 0x80 != 0 {
        let data = u64::from_le_bytes(b[0..8].try_into().unwrap());
        let size = u64::from_le_bytes(b[8..16].try_into().unwrap());
        let cap = u64::from_le_bytes(b[16..24].try_into().unwrap()) & !(1u64 << 63);
        b[0..8].copy_from_slice(&(cap | 1).to_le_bytes());
        b[8..16].copy_from_slice(&size.to_le_bytes());
        b[16..24].copy_from_slice(&data.to_le_bytes());
    } else if wide {
        let len = (b[23] as usize).min(5);
        let mut tmp = [0u8; 24];
        tmp[0] = (len as u8) << 1;
        tmp[4..4 + len * 4].copy_from_slice(&b[..len * 4]);
        b.copy_from_slice(&tmp);
    } else {
        let len = (b[23] as usize).min(22);
        let mut tmp = [0u8; 24];
        tmp[0] = (len as u8) << 1;
        tmp[1..1 + len].copy_from_slice(&b[..len]);
        b.copy_from_slice(&tmp);
    }
}

/// Convert Linux classic `std::__1::basic_string` (24B) -> Apple arm64 alternate layout (24B).
unsafe fn classic_to_alt_string(p: *mut u8, wide: bool) {
    if p.is_null() {
        return;
    }
    let b = std::slice::from_raw_parts_mut(p, 24);
    if b[0] & 1 != 0 {
        let cap = u64::from_le_bytes(b[0..8].try_into().unwrap()) & !1;
        let size = u64::from_le_bytes(b[8..16].try_into().unwrap());
        let data = u64::from_le_bytes(b[16..24].try_into().unwrap());
        b[0..8].copy_from_slice(&data.to_le_bytes());
        b[8..16].copy_from_slice(&size.to_le_bytes());
        b[16..24].copy_from_slice(&(cap | (1u64 << 63)).to_le_bytes());
    } else if wide {
        let len = ((b[0] >> 1) as usize).min(5);
        let mut tmp = [0u8; 24];
        tmp[..len * 4].copy_from_slice(&b[4..4 + len * 4]);
        tmp[23] = len as u8;
        b.copy_from_slice(&tmp);
    } else {
        let len = ((b[0] >> 1) as usize).min(22);
        let mut tmp = [0u8; 24];
        tmp[..len].copy_from_slice(&b[1..1 + len]);
        tmp[23] = len as u8;
        b.copy_from_slice(&tmp);
    }
}

// ------------------------------------------------------------------ Arm64 sysctlbyname overrides

fn try_arm64_sysctl(cpu: &Cpu) -> Option<i32> {
    let name_ptr = cpu.x[0] as *const c_char;
    if name_ptr.is_null() {
        return None;
    }
    let name = unsafe { CStr::from_ptr(name_ptr) }.to_string_lossy();
    let oldp = cpu.x[1] as *mut u8;
    let oldlenp = cpu.x[2] as *mut usize;

    let put_cstr = |s: &str| -> i32 {
        let bytes = s.as_bytes();
        let need = bytes.len() + 1;
        if !oldlenp.is_null() && oldp.is_null() {
            unsafe { *oldlenp = need };
            return 0;
        }
        if oldp.is_null() || oldlenp.is_null() {
            return 0;
        }
        if unsafe { *oldlenp } < need {
            unsafe { *oldlenp = need };
            return -1;
        }
        unsafe {
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), oldp, bytes.len());
            *oldp.add(bytes.len()) = 0;
            *oldlenp = need;
        }
        0
    };

    let put_u32 = |v: u32| -> i32 {
        if !oldlenp.is_null() && oldp.is_null() {
            unsafe { *oldlenp = 4 };
            return 0;
        }
        if oldp.is_null() || oldlenp.is_null() {
            return 0;
        }
        if unsafe { *oldlenp } < 4 {
            return -1;
        }
        unsafe {
            std::ptr::copy_nonoverlapping(v.to_le_bytes().as_ptr(), oldp, 4);
            *oldlenp = 4;
        }
        0
    };

    match name.as_ref() {
        "hw.machine" | "hw.machine_arch" => Some(put_cstr("arm64")),
        "hw.model" => Some(put_cstr("Mac14,2")),
        "machdep.cpu.brand_string" => Some(put_cstr("Apple M2 (Obuntu Rosetta)")),
        "sysctl.proc_cputype" => Some(put_u32(crate::macho::CPU_ARM64)),
        "hw.cpufamily" => Some(put_u32(0xda33d83d)), // CPUFAMILY_ARM_BLIZZARD_AVALANCHE
        "hw.cachelinesize" | "machdep.cpu.cache.linesize" => {
            if !oldlenp.is_null() && oldp.is_null() {
                unsafe { *oldlenp = 8 };
                return Some(0);
            }
            if !oldp.is_null() && !oldlenp.is_null() {
                let sz = unsafe { *oldlenp };
                if sz >= 8 {
                    unsafe {
                        std::ptr::copy_nonoverlapping(128u64.to_le_bytes().as_ptr(), oldp, 8);
                        *oldlenp = 8;
                    }
                } else if sz >= 4 {
                    unsafe {
                        std::ptr::copy_nonoverlapping(128u32.to_le_bytes().as_ptr(), oldp, 4);
                        *oldlenp = 4;
                    }
                }
            }
            Some(0)
        }
        "hw.tbfrequency" => {
            if !oldlenp.is_null() && oldp.is_null() {
                unsafe { *oldlenp = 8 };
                return Some(0);
            }
            if !oldp.is_null() && !oldlenp.is_null() && unsafe { *oldlenp } >= 8 {
                unsafe {
                    std::ptr::copy_nonoverlapping(super::interp::CNTFRQ.to_le_bytes().as_ptr(), oldp, 8);
                    *oldlenp = 8;
                }
            }
            Some(0)
        }
        "hw.optional.arm64"
        | "hw.optional.neon"
        | "hw.optional.floatingpoint"
        | "hw.optional.AdvSIMD"
        | "hw.optional.AdvSIMD_HPFPCvt"
        | "hw.optional.armv8_1_atomics"
        | "hw.optional.armv8_crc32"
        | "hw.optional.armv8_2_fhm"
        | "hw.optional.armv8_2_sha512"
        | "hw.optional.armv8_2_sha3"
        | "hw.optional.arm.FEAT_FP16"
        | "hw.optional.arm.FEAT_LSE"
        | "hw.optional.arm.FEAT_DotProd"
        | "hw.optional.arm.FEAT_AES"
        | "hw.optional.arm.FEAT_PMULL"
        | "hw.optional.arm.FEAT_SHA1"
        | "hw.optional.arm.FEAT_SHA256"
        | "hw.optional.arm.FEAT_SHA512"
        | "hw.optional.arm.FEAT_SHA3"
        | "hw.optional.arm.FEAT_CRC32"
        | "hw.optional.arm.FEAT_RDM"
        | "hw.optional.arm.FEAT_FHM"
        | "hw.optional.arm.FEAT_FCMA"
        | "hw.optional.arm.FEAT_JSCVT"
        | "hw.optional.arm.FEAT_LRCPC"
        | "hw.optional.arm.FEAT_LRCPC2"
        | "hw.optional.arm.FEAT_PAuth"
        | "hw.optional.arm.FEAT_FlagM"
        | "hw.optional.arm.FEAT_FlagM2"
        | "hw.optional.arm.FEAT_FRINTTS"
        | "hw.optional.arm.FEAT_SB"
        | "hw.optional.arm.FEAT_CSDB" => Some(put_u32(1)),
        n if n.starts_with("hw.optional.arm.") => Some(put_u32(0)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stringbuf_sso_preserves_inline_bytes_and_shifts_pointers() {
        // Simulate basic_stringbuf<char> (0x68 bytes) in Apple arm64 alt SSO layout with __str_ length = 0,
        // where pbase/pptr/epptr/hm point directly into the inline SSO buffer at sb+0x40.
        let mut buf = [0u64; 14];
        let sb = buf.as_mut_ptr() as u64;
        let str_p = sb + 0x40;
        unsafe {
            // Set pbase=str_p, pptr=str_p, epptr=str_p+22, hm=str_p
            ((sb + 0x28) as *mut u64).write_unaligned(str_p);
            ((sb + 0x30) as *mut u64).write_unaligned(str_p);
            ((sb + 0x38) as *mut u64).write_unaligned(str_p + 22);
            ((sb + 0x58) as *mut u64).write_unaligned(str_p);

            alt_to_classic_stringbuf(sb);
            // Pointers must shift by +1 into classic inline SSO data at str_p + 1
            assert_eq!(((sb + 0x28) as *const u64).read_unaligned(), str_p + 1);
            assert_eq!(((sb + 0x30) as *const u64).read_unaligned(), str_p + 1);
            assert_eq!(((sb + 0x38) as *const u64).read_unaligned(), str_p + 23);
            assert_eq!(((sb + 0x58) as *const u64).read_unaligned(), str_p + 1);

            // Host xsputn writes 20-byte "ocio_profile_version" (starts with odd 'o' = 0x6f!) to pptr (str_p+1)
            let msg = b"ocio_profile_version";
            let pptr = ((sb + 0x30) as *const u64).read_unaligned();
            std::ptr::copy_nonoverlapping(msg.as_ptr(), pptr as *mut u8, msg.len());
            ((sb + 0x30) as *mut u64).write_unaligned(pptr + msg.len() as u64);

            classic_to_alt_stringbuf(sb);
            // Must remain SSO (byte 23 high bit clear!), preserve all 20 chars at str_p[0..20], and shift pointers back
            let b = std::slice::from_raw_parts(str_p as *const u8, 24);
            assert_eq!(b[23] & 0x80, 0, "must stay SSO and not corrupt into long string");
            assert_eq!(&b[..msg.len()], msg);
            assert_eq!(((sb + 0x28) as *const u64).read_unaligned(), str_p);
            assert_eq!(((sb + 0x30) as *const u64).read_unaligned(), str_p + msg.len() as u64);
            assert_eq!(((sb + 0x38) as *const u64).read_unaligned(), str_p + 22);
            assert_eq!(((sb + 0x58) as *const u64).read_unaligned(), str_p);
        }
    }

    #[test]
    fn classify_fpos_and_istream_sentry_hooks() {
        assert!(matches!(
            classify_symbol("__ZNSt3__113basic_istreamIcNS_11char_traitsIcEEE5seekgENS_4fposI11__mbstate_tEE"),
            HostKind::FposArg { sret: false, has_which: false }
        ));
        assert!(matches!(
            classify_symbol("__ZNSt3__115basic_streambufIcNS_11char_traitsIcEEE10pubseekposENS_4fposI11__mbstate_tEEj"),
            HostKind::FposArg { sret: true, has_which: true }
        ));
        register_stream_hook("__ZNSt3__113basic_istreamIcNS_11char_traitsIcEEE6sentryC1ERS3_b", 0x1234_5678);
        assert_eq!(stream_hook_map().lock().unwrap().get(&0x1234_5678).copied(), Some(4));
    }

    #[test]
    fn parse_objc_format_varargs_handles_mixed_and_positional() {
        assert_eq!(
            parse_objc_format_varargs("hello %@ %d %.2f %% %*.*e %K %g"),
            vec![
                FormatArgKind::Gp,
                FormatArgKind::Gp,
                FormatArgKind::Float,
                FormatArgKind::Gp,
                FormatArgKind::Gp,
                FormatArgKind::Float,
                FormatArgKind::Gp,
                FormatArgKind::Float,
            ]
        );
        assert_eq!(
            parse_objc_format_varargs("%2$f and %1$@"),
            vec![FormatArgKind::Gp, FormatArgKind::Float]
        );
    }

    #[test]
    fn nil_terminated_objc_variadic_reads_arm64_stack_and_ignores_garbage_regs() {
        unsafe extern "C" fn sum_nil_list(_recv: u64, _sel: u64, first: u64, mut ap: ...) -> u64 {
            let mut total = 0u64;
            let mut cur = first;
            while cur != 0 {
                total = total.wrapping_add(cur);
                cur = ap.next_arg();
            }
            total
        }

        // 8 items: first in x2, remaining 7 + nil on arm64 stack (spills past rcx/r8/r9 onto x86_64 stack!)
        let guest_stack: [u64; 10] = [20, 30, 40, 50, 60, 70, 80, 0, 999, 999];
        let sp = guest_stack.as_ptr() as u64;
        let bounds = (sp, sp + (guest_stack.len() * 8) as u64);

        let mut cpu = Cpu::default();
        cpu.x[0] = 0x1111;
        cpu.x[1] = 0x2222;
        cpu.x[2] = 10;
        // Simulate garbage in x3..x5 like Blender's GHOST_WindowCocoa crash (0x498)!
        cpu.x[3] = 0x498;
        cpu.x[4] = 0xdead_beef;
        cpu.x[5] = 0xbad_cafe;
        cpu.x[30] = 0x4000_0000;
        cpu.x[31] = sp;

        call_host_objc_nil_variadic(&mut cpu, sum_nil_list as *const () as u64, 3, bounds);
        assert_eq!(cpu.x[0], 10 + 20 + 30 + 40 + 50 + 60 + 70 + 80);
        assert_eq!(cpu.pc, 0x4000_0000);

        // Empty list (first == 0) must not read stack
        cpu.x[2] = 0;
        call_host_objc_nil_variadic(&mut cpu, sum_nil_list as *const () as u64, 3, bounds);
        assert_eq!(cpu.x[0], 0);
    }

    #[test]
    fn colors_and_locs_variadic_marshals_mixed_gp_and_fp_with_spill() {
        unsafe extern "C" fn sum_stops(_this: u64, _sel: u64, first: u64, mut ap: ...) -> u64 {
            let mut sum_cols = 0u64;
            let mut sum_locs = 0.0f64;
            let mut cur = first;
            while cur != 0 {
                let loc: f64 = ap.next_arg();
                sum_cols += cur;
                sum_locs += loc;
                cur = ap.next_arg();
            }
            sum_cols * 1000 + (sum_locs * 100.0).round() as u64
        }

        // 5 stops: color0 in x2; stack has [loc0, col1, loc1, col2, loc2, col3, loc3, col4, loc4, 0]
        // col4 overflows GP regs (rcx=col1, r8=col2, r9=col3 -> stack=col4, 0) while locs stay in xmm0..xmm4!
        let guest_stack: [u64; 10] = [
            0.0f64.to_bits(), 2,
            0.25f64.to_bits(), 3,
            0.5f64.to_bits(), 4,
            0.75f64.to_bits(), 5,
            1.0f64.to_bits(), 0,
        ];
        let sp = guest_stack.as_ptr() as u64;
        let bounds = (sp, sp + (guest_stack.len() * 8) as u64);

        let mut cpu = Cpu::default();
        cpu.x[0] = 0x1;
        cpu.x[1] = 0x2;
        cpu.x[2] = 1;
        cpu.x[3] = 0x498;
        cpu.x[30] = 0x5000_0000;
        cpu.x[31] = sp;

        call_host_objc_colors_locs_variadic(&mut cpu, sum_stops as *const () as u64, bounds);
        // sum_cols = 1+2+3+4+5 = 15, sum_locs = 2.5 -> 15*1000 + 250 = 15250
        assert_eq!(cpu.x[0], 15250);
    }

    #[test]
    fn format_variadic_routes_ints_and_floats_from_arm64_stack() {
        unsafe extern "C" fn fmt_callee(_cls: u64, _sel: u64, _name: u64, _fmt: u64, mut ap: ...) -> u64 {
            let a: u64 = ap.next_arg();
            let b: f64 = ap.next_arg();
            let c: u64 = ap.next_arg();
            let d: f64 = ap.next_arg();
            let e: u64 = ap.next_arg();
            a + c + e + ((b + d) * 10.0).round() as u64
        }

        // Fixed = 4 (rdi..rcx), so varargs: a->r8, c->r9, e->stack[0]; b->xmm0, d->xmm1!
        let guest_stack: [u64; 5] = [100, 1.5f64.to_bits(), 200, 2.5f64.to_bits(), 300];
        let sp = guest_stack.as_ptr() as u64;
        let bounds = (sp, sp + (guest_stack.len() * 8) as u64);

        let mut cpu = Cpu::default();
        cpu.x[0] = 1;
        cpu.x[1] = 2;
        cpu.x[2] = 3;
        cpu.x[3] = 4;
        cpu.x[4] = 0xdead;
        cpu.x[5] = 0xbeef;
        cpu.x[30] = 0x6000_0000;
        cpu.x[31] = sp;

        call_host_objc_format_variadic_with_str(
            &mut cpu,
            fmt_callee as *const () as u64,
            4,
            "%llu %.1f %@ %.1g %ld",
            bounds,
        );
        // 100 + 200 + 300 + 40 = 640
        assert_eq!(cpu.x[0], 640);
    }

    #[test]
    fn classify_extra_c_variadic_symbols() {
        assert!(matches!(classify_symbol("_snprintf_l"), HostKind::SnprintfL));
        assert!(matches!(classify_symbol("_asprintf_l"), HostKind::AsprintfL));
        assert!(matches!(classify_symbol("_sscanf_l"), HostKind::SscanfL));
        assert!(matches!(classify_symbol("_swprintf"), HostKind::Swprintf));
        assert!(matches!(classify_symbol("_vswprintf"), HostKind::Vswprintf));
        assert!(matches!(classify_symbol("_syslog$DARWIN_EXTSN"), HostKind::Syslog));
    }

    #[test]
    fn objc_abi_handles_metal_structs_and_packed_float_hfa_return() {
        #[repr(C)]
        #[derive(Clone, Copy)]
        struct MtlSize { w: u64, h: u64, d: u64 }
        #[repr(C)]
        #[derive(Clone, Copy)]
        struct Float4 { a: f32, b: f32, c: f32, d: f32 }

        unsafe extern "C" fn copy_b2t_like(
            _self: u64, _cmd: u64, buf: u64, off: u64, bpr: u64, bpi: u64,
            sz: MtlSize, tex: u64, slice: u64, level: u64, origin: MtlSize,
        ) -> u64 {
            buf + off + bpr + bpi + sz.w + sz.h + sz.d + tex + slice + level + origin.w + origin.h + origin.d
        }

        let (ret_ty, param_tys) = parse_objc_signature(b"Q@:@QQQ{MTLSize=QQQ}@QQ{MTLOrigin=QQQ}").unwrap();
        let src_sz = MtlSize { w: 10, h: 20, d: 30 };
        let dst_orig = MtlSize { w: 100, h: 200, d: 300 };
        // Arm64 stack holds: [0]=slice, [8]=level, [16]=&dst_orig
        let guest_stack: [u64; 4] = [7, 8, &dst_orig as *const MtlSize as u64, 0];
        let sp = guest_stack.as_ptr() as u64;
        let bounds = (sp, sp + 32);

        let mut cpu = Cpu::default();
        cpu.x[0] = 0;
        cpu.x[1] = 0;
        cpu.x[2] = 1; // buf
        cpu.x[3] = 2; // off
        cpu.x[4] = 3; // bpr
        cpu.x[5] = 4; // bpi
        cpu.x[6] = &src_sz as *const MtlSize as u64;
        cpu.x[7] = 5; // tex
        cpu.x[30] = 0x7000_0000;
        cpu.x[31] = sp;

        call_host_objc_abi(&mut cpu, copy_b2t_like as *const () as u64, &ret_ty, &param_tys, bounds);
        assert_eq!(cpu.x[0], 1 + 2 + 3 + 4 + 10 + 20 + 30 + 5 + 7 + 8 + 100 + 200 + 300);

        // Float4 HFA return: SysV returns packed in xmm0/xmm1; arm64 expects s0..s3
        unsafe extern "C" fn ret_float4(_self: u64, _cmd: u64, v: Float4) -> Float4 {
            Float4 { a: v.a + 1.0, b: v.b + 2.0, c: v.c + 3.0, d: v.d + 4.0 }
        }
        let (ret_f4, params_f4) = parse_objc_signature(b"{F4=ffff}@:{F4=ffff}").unwrap();
        let mut cpu2 = Cpu::default();
        cpu2.v[0] = [10.0f32.to_bits() as u64, 0];
        cpu2.v[1] = [20.0f32.to_bits() as u64, 0];
        cpu2.v[2] = [30.0f32.to_bits() as u64, 0];
        cpu2.v[3] = [40.0f32.to_bits() as u64, 0];
        cpu2.x[30] = 0x8000_0000;
        call_host_objc_abi(&mut cpu2, ret_float4 as *const () as u64, &ret_f4, &params_f4, (0, 0));
        assert_eq!(f32::from_bits(cpu2.v[0][0] as u32), 11.0);
        assert_eq!(f32::from_bits(cpu2.v[1][0] as u32), 22.0);
        assert_eq!(f32::from_bits(cpu2.v[2][0] as u32), 33.0);
        assert_eq!(f32::from_bits(cpu2.v[3][0] as u32), 44.0);
    }
}
