//! Obuntu's macOS libSystem layer: the C-level macOS API that Mac programs import,
//! implemented natively on Linux. Where macOS and Linux agree on the ABI the Linux
//! function is used directly; where they differ (struct layouts, flag values,
//! static-initialiser signatures, Apple-only calls) a shim here translates.
//! Anything not written yet becomes a stub that names itself when called.

use std::ffi::{c_char, c_int, c_void, CStr, CString};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;

extern "C" {
    fn dlsym(h: *mut c_void, name: *const c_char) -> *mut c_void;
    fn dlopen(path: *const c_char, mode: c_int) -> *mut c_void;
    fn dlerror() -> *const c_char;
    fn mmap(addr: *mut c_void, len: usize, prot: i32, flags: i32, fd: i32, off: i64) -> *mut c_void;
    fn malloc(n: usize) -> *mut c_void;
    fn calloc(n: usize, s: usize) -> *mut c_void;
    fn realloc(p: *mut c_void, n: usize) -> *mut c_void;
    fn free(p: *mut c_void);
    fn malloc_usable_size(p: *mut c_void) -> usize;
    fn memalign(a: usize, n: usize) -> *mut c_void;
    fn open(path: *const c_char, flags: c_int, ...) -> c_int;
    fn openat(dir: c_int, path: *const c_char, flags: c_int, ...) -> c_int;
    fn pthread_mutex_lock(m: *mut c_void) -> c_int;
    fn pthread_mutex_trylock(m: *mut c_void) -> c_int;
    fn pthread_mutex_unlock(m: *mut c_void) -> c_int;
    fn pthread_mutex_destroy(m: *mut c_void) -> c_int;
    fn pthread_mutexattr_settype(a: *mut c_void, t: c_int) -> c_int;
    fn pthread_cond_wait(c: *mut c_void, m: *mut c_void) -> c_int;
    fn pthread_cond_timedwait(c: *mut c_void, m: *mut c_void, t: *const c_void) -> c_int;
    fn pthread_cond_signal(c: *mut c_void) -> c_int;
    fn pthread_cond_broadcast(c: *mut c_void) -> c_int;
    fn pthread_cond_destroy(c: *mut c_void) -> c_int;
    fn pthread_once(o: *mut c_void, f: extern "C" fn()) -> c_int;
    fn pthread_key_create(k: *mut u32, d: Option<extern "C" fn(*mut c_void)>) -> c_int;
    fn pthread_getspecific(k: u32) -> *mut c_void;
    fn pthread_setspecific(k: u32, v: *const c_void) -> c_int;
    fn gettid() -> c_int;
    fn abort() -> !;
    fn _exit(c: c_int) -> !;
}

const RTLD_DEFAULT: *mut c_void = std::ptr::null_mut();

// ---------------------------------------------------------------- program state

static EXE: Mutex<Option<CString>> = Mutex::new(None);
static ARGC: AtomicU64 = AtomicU64::new(0);
static ARGV: AtomicU64 = AtomicU64::new(0);
static ENVP: AtomicU64 = AtomicU64::new(0);
static mut PROGVARS: [u64; 5] = [0; 5];
static mut STACK_GUARD: u64 = 0x00e1_7b0b_75ca_7c1d;
static mut MACH_TASK_SELF: u32 = 0x103;
static mut ARGC_I: c_int = 0;
static OSLOG: [u64; 4] = [0; 4];

pub fn executable_path() -> String {
    EXE.lock().unwrap().as_ref().map(|c| c.to_string_lossy().into_owned()).unwrap_or_default()
}

pub fn set_executable_path(p: &str) {
    let abs = std::fs::canonicalize(p).map(|x| x.display().to_string()).unwrap_or(p.to_string());
    *EXE.lock().unwrap() = Some(CString::new(abs).unwrap());
    // random stack-protector guard, as macOS sets one per process
    let mut b = [0u8; 8];
    if let Ok(mut f) = std::fs::File::open("/dev/urandom") {
        use std::io::Read;
        let _ = f.read_exact(&mut b);
    }
    unsafe { STACK_GUARD = u64::from_le_bytes(b) & !0xff };
}

struct Args {
    _keep: Vec<CString>,
    argv: Vec<*const i8>,
    envp: Vec<*const i8>,
    apple: Vec<*const i8>,
}
unsafe impl Send for Args {}
unsafe impl Sync for Args {}
static ARGS: std::sync::OnceLock<Args> = std::sync::OnceLock::new();

/// Keep argv/envp/apple alive for the whole process, like the kernel's initial stack.
pub fn set_args(exe: &str, args: &[String]) {
    let mut keep: Vec<CString> = Vec::new();
    let mut ptr = |s: String, keep: &mut Vec<CString>| {
        let c = CString::new(s).unwrap_or_default();
        let p = c.as_ptr();
        keep.push(c);
        p
    };
    let mut argv: Vec<*const i8> = std::iter::once(exe.to_string()).chain(args.iter().cloned()).map(|a| ptr(a, &mut keep)).collect();
    argv.push(std::ptr::null());
    let mut envp: Vec<*const i8> = std::env::vars().map(|(k, v)| ptr(format!("{k}={v}"), &mut keep)).collect();
    envp.push(std::ptr::null());
    let apple = vec![ptr(format!("executable_path={exe}"), &mut keep), std::ptr::null()];
    let argc = argv.len() as i32 - 1;
    let a = ARGS.get_or_init(|| Args { _keep: keep, argv, envp, apple });
    set_program_vars(argc, a.argv.as_ptr(), a.envp.as_ptr());
}

pub fn init_args() -> (i32, *const *const i8, *const *const i8, *const *const i8) {
    match ARGS.get() {
        Some(a) => (a.argv.len() as i32 - 1, a.argv.as_ptr(), a.envp.as_ptr(), a.apple.as_ptr()),
        None => (0, std::ptr::null(), std::ptr::null(), std::ptr::null()),
    }
}

pub fn set_program_vars(argc: i32, argv: *const *const i8, envp: *const *const i8) {
    ARGC.store(argc as u64, Ordering::SeqCst);
    ARGV.store(argv as u64, Ordering::SeqCst);
    ENVP.store(envp as u64, Ordering::SeqCst);
    unsafe {
        ARGC_I = argc;
        PROGVARS = [0, &raw const ARGC_I as u64, ARGV.as_ptr() as u64, ENVP.as_ptr() as u64, 0];
    }
}
pub fn program_vars() -> *const c_void {
    &raw const PROGVARS as *const c_void
}

// ---------------------------------------------------------------- stubs for unwritten calls

static STUB_NAMES: Mutex<Vec<String>> = Mutex::new(Vec::new());
const STUB_SIZE: u64 = 32;
const STUB_MAX: u64 = 8192;

extern "C" fn stub_called(idx: u64) -> ! {
    let name = STUB_NAMES.lock().map(|v| v.get(idx as usize).cloned().unwrap_or_default()).unwrap_or_default();
    eprintln!("obuntu-mac: the program called {name}, which Obuntu's macOS layer does not implement yet");
    unsafe { _exit(127) }
}

static STUB_AREA: crate::wx::CodeArea = crate::wx::CodeArea::new((STUB_SIZE * STUB_MAX) as usize);

fn make_stub(name: &str) -> u64 {
    let mut names = STUB_NAMES.lock().unwrap();
    let idx = names.len() as u64;
    if idx >= STUB_MAX {
        return stub_called as u64;
    }
    names.push(name.to_string());
    drop(names);
    let mut code = Vec::with_capacity(22);
    code.extend([0x48, 0xbf]);
    code.extend(idx.to_le_bytes()); // mov rdi, idx
    code.extend([0x48, 0xb8]);
    code.extend((stub_called as u64).to_le_bytes()); // mov rax, handler
    code.extend([0xff, 0xe0]); // jmp rax
    STUB_AREA.write(idx * STUB_SIZE, &code)
}

// ---------------------------------------------------------------- call census (developer tool)

/// `OBUNTU_MAC_CENSUS=<file>`: every Swift entry the program binds goes through a small
/// trampoline that marks it called, and the names of the called ones are written to `<file>`
/// once a second. A reverse-engineering aid for finding which APIs an app really reaches; off
/// unless the variable is set.
mod census {
    use std::sync::atomic::{AtomicU8, Ordering};
    use std::sync::{Mutex, OnceLock};

    const MAX: usize = 65536;
    const SIZE: u64 = 48;
    static FLAGS: [AtomicU8; MAX] = [const { AtomicU8::new(0) }; MAX];
    static NAMES: Mutex<Vec<String>> = Mutex::new(Vec::new());
    static AREA: crate::wx::CodeArea = crate::wx::CodeArea::new(SIZE as usize * MAX);

    fn path() -> Option<&'static str> {
        static P: OnceLock<Option<String>> = OnceLock::new();
        P.get_or_init(|| std::env::var("OBUNTU_MAC_CENSUS").ok()).as_deref()
    }

    pub fn wrap(name: &str, addr: u64) -> u64 {
        let Some(out) = path() else { return addr };
        if !crate::rosetta::bridge::is_swift_entry(addr) {
            return addr;
        }
        let mut names = NAMES.lock().unwrap();
        let idx = names.len();
        if idx >= MAX {
            return addr;
        }
        if idx == 0 {
            std::thread::spawn(move || writer(out));
        }
        names.push(name.to_string());
        drop(names);
        let flag = FLAGS[idx].as_ptr() as u64;
        let mut code = Vec::with_capacity(SIZE as usize);
        code.push(0x50); // push rax
        code.extend([0x48, 0xb8]);
        code.extend(flag.to_le_bytes()); // mov rax, flag
        code.extend([0xc6, 0x00, 0x01]); // mov byte [rax], 1
        code.push(0x58); // pop rax
        code.extend([0x49, 0xbb]);
        code.extend(addr.to_le_bytes()); // mov r11, target
        code.extend([0x41, 0xff, 0xe3]); // jmp r11
        let t = AREA.write(idx as u64 * SIZE, &code);
        crate::rosetta::bridge::note_swift_entry(t);
        t
    }

    fn writer(out: &'static str) {
        let mut last = 0usize;
        loop {
            std::thread::sleep(std::time::Duration::from_millis(1000));
            let names = NAMES.lock().unwrap();
            let called: Vec<&str> =
                names.iter().enumerate().filter(|(i, _)| FLAGS[*i].load(Ordering::Relaxed) != 0).map(|(_, n)| n.as_str()).collect();
            if called.len() != last {
                last = called.len();
                let _ = std::fs::write(out, called.join("\n"));
            }
        }
    }
}

// ---------------------------------------------------------------- symbol resolution

fn linux(name: &str) -> u64 {
    let c = CString::new(name).unwrap();
    unsafe { dlsym(RTLD_DEFAULT, c.as_ptr()) as u64 }
}

/// Functions whose macOS and Linux (glibc) ABIs match exactly: used directly.
const SAME_ABI: &[&str] = &[
    "abort", "atexit", "atoi", "atol", "atoll", "bsearch", "close", "dirname", "basename",
    "dup", "dup2", "exit",
    "getenv", "getpid", "getppid", "getuid", "geteuid", "getgid", "getegid", "isatty", "pipe", "printf", "putchar", "puts", "qsort", "read", "setenv", "snprintf", "sprintf", "strerror", "strtod",
    "strtof", "strtol", "strtoll", "strtoul", "strtoull", "sysconf", "unsetenv", "usleep", "sleep",
    "vprintf", "vsnprintf", "vsprintf", "write", "unlink", "rmdir", "mkdir", "chdir", "getcwd", "rename", "access",
    "pthread_self", "pthread_equal", "pthread_join", "pthread_detach",
    "pthread_mutexattr_init", "pthread_mutexattr_destroy", "pthread_condattr_init", "pthread_condattr_destroy",
    "pthread_attr_init", "pthread_attr_destroy", "pthread_attr_setstacksize", "pthread_attr_setdetachstate", "pthread_attr_getdetachstate",
    "pthread_rwlockattr_init", "pthread_rwlockattr_destroy",
    "pthread_getspecific", "pthread_setspecific", "pthread_key_delete", "pthread_create", "pthread_mutex_init",
    "pthread_cond_init", "sched_yield", "time", "clock", "rand", "srand", "random", "srandom", "signal", "raise",
    "kill", "fork", "waitpid", "execv", "execve", "_exit", "_Exit", "atof",
    "perror", "tolower", "toupper",
    "isalpha", "isdigit", "isspace", "isalnum", "isupper", "islower", "isxdigit", "isprint", "ispunct", "iscntrl",
    "localtime_r", "gmtime_r", "mktime", "strftime", "nanosleep", "gettimeofday", "lseek", "ftruncate", "fsync",
    "mmap", "munmap", "mprotect", "madvise", "getpagesize", "sigaction",
    "pthread_sigmask", "setlocale", "__cxa_atexit", "__cxa_finalize", "__cxa_guard_acquire",
    "__cxa_guard_release", "__cxa_guard_abort", "__cxa_pure_virtual", "socket", "connect", "bind", "listen", "accept", "send", "recv", "shutdown",
    "abs", "alarm", "asctime", "btowc", "chroot", "closelog", "ctime_r", "endpwent", "fchdir", "futimens",
    "getloadavg", "getpgid", "getpgrp", "getsid", "iconv", "iconv_close", "iconv_open", "initgroups",
    "killpg", "lchown", "ldiv", "lockf", "mkfifo", "mknod", "nice", "openlog", "preadv", "pwritev",
    "sem_close", "sem_post", "sem_trywait", "sem_unlink", "sem_wait",
    "setegid", "seteuid", "setgid", "setgroups", "setpgid", "setpgrp", "setpriority", "setpwent", "setregid", "setreuid", "setuid",
    "sync", "system", "tcgetpgrp", "tcsetpgrp", "times", "tmpnam", "ttyname_r", "wait",
    "forkpty", "openpty", "login_tty", "pthread_condattr_setpshared", "pthread_mutexattr_setpshared", "pthread_setcancelstate",
    "__register_frame", "__deregister_frame",
    "endgrent", "setgrent", "getgrent", "getgrgid_r", "getgrnam_r", "getgroups", "inet_aton",
    "mkostemp", "mkstemps", "setlogmask", "shm_open", "shm_unlink", "tcflow", "tcsendbreak",
    "vfwprintf", "vsyslog", "warn", "warnx",
];
const SAME_ABI_PREFIX: &[&str] = &["str", "mem", "wcs", "wmem"];
const MATH: &[&str] = &[
    "sin", "cos", "tan", "asin", "acos", "atan", "atan2", "sinh", "cosh", "tanh", "exp", "exp2", "log", "log2", "log10",
    "pow", "sqrt", "cbrt", "floor", "ceil", "round", "trunc", "fmod", "fabs", "hypot", "lround", "llround", "lrint",
    "sinf", "cosf", "tanf", "atan2f", "expf", "logf", "powf", "sqrtf", "floorf", "ceilf", "roundf", "truncf", "fmodf",
    "fabsf", "fmin", "fmax", "fminf", "fmaxf", "fminl", "fmaxl", "modf", "frexp", "ldexp", "log1p", "expm1",
    "nan", "nanf", "log1pf", "expm1f", "asinf", "acosf", "atanf", "sinhf", "coshf", "tanhf",
    "exp2f", "log2f", "log10f", "cbrtf", "hypotf", "lroundf", "llroundf", "llroundl", "lrintf", "modff", "frexpf", "ldexpf",
    "logb", "nexttowardf", "remquo", "scalbn", "fdim", "remainderf", "rint", "rintf", "rintl",
    "cabs", "cabsf", "cabsl", "cacos", "cacosf", "cacosl", "cacosh", "cacoshf", "cacoshl",
    "carg", "cargf", "cargl", "casin", "casinf", "casinl", "casinh", "casinhf", "casinhl",
    "catan", "catanf", "catanl", "catanh", "catanhf", "catanhl", "ccos", "ccosf", "ccosl",
    "ccosh", "ccoshf", "ccoshl", "cexp", "cexpf", "cexpl", "clog", "clogf", "clogl",
    "cpow", "cpowf", "cpowl", "csin", "csinf", "csinl", "csinh", "csinhf", "csinhl",
    "csqrt", "csqrtf", "csqrtl", "ctan", "ctanf", "ctanl", "ctanh", "ctanhf", "ctanhl",
];

pub fn resolve(mac_name: &str, weak: bool, missing: &mut Vec<String>) -> u64 {
    if let Some(a) = crate::frameworks::resolve(mac_name) {
        return census::wrap(mac_name, a);
    }
    let Some(c) = mac_name.strip_prefix('_') else {
        return if mac_name == "dyld_stub_binder" { make_stub(mac_name) } else { unknown(mac_name, weak, missing) };
    };
    let shim: Option<u64> = match c {
        // data
        "__stderrp" => Some(crate::frameworks::darwin_stdio::stderrp_ptr()),
        "__stdoutp" => Some(crate::frameworks::darwin_stdio::stdoutp_ptr()),
        "__stdinp" => Some(crate::frameworks::darwin_stdio::stdinp_ptr()),
        "__stack_chk_guard" => Some(&raw const STACK_GUARD as u64),
        "mach_task_self_" => Some(&raw const MACH_TASK_SELF as u64),
        // functions with a direct Linux equivalent under another name
        "__error" => Some(linux("__errno_location")),
        "__bzero" => Some(linux("bzero")),
        "__stack_chk_fail" => Some(linux("__stack_chk_fail")),
        "_Unwind_RaiseException" => Some(crate::unwind_mac::lazy_unwind_raise_addr()),
        "_Unwind_Backtrace" => Some(crate::unwind_mac::lazy_unwind_backtrace_addr()),
        "_Unwind_Resume" | "_Unwind_GetIP" | "_Unwind_SetIP" | "_Unwind_SetGR"
        | "_Unwind_GetLanguageSpecificData" | "_Unwind_GetRegionStart" | "_Unwind_DeleteException"
        | "_Unwind_GetCFA" | "_Unwind_GetIPInfo"
        | "_Unwind_GetDataRelBase" | "_Unwind_GetTextRelBase" => Some(linux(c)),
        // translated
        "_NSGetExecutablePath" => Some(ns_get_executable_path as u64),
        "_NSGetArgc" => Some(ns_get_argc as u64),
        "_NSGetArgv" => Some(ns_get_argv as u64),
        "_NSGetEnviron" => Some(ns_get_environ as u64),
        "open" => Some(mac_open as u64),
        "openat" => Some(mac_openat as u64),
        "pthread_mutex_lock" => Some(mac_mutex_lock as u64),
        "pthread_mutex_trylock" => Some(mac_mutex_trylock as u64),
        "pthread_mutex_unlock" => Some(mac_mutex_unlock as u64),
        "pthread_mutex_destroy" => Some(mac_mutex_destroy as u64),
        "pthread_mutexattr_settype" => Some(mac_mutexattr_settype as u64),
        "pthread_cond_wait" => Some(mac_cond_wait as u64),
        "pthread_cond_timedwait" => Some(mac_cond_timedwait as u64),
        "pthread_cond_signal" => Some(mac_cond_signal as u64),
        "pthread_cond_broadcast" => Some(mac_cond_broadcast as u64),
        "pthread_cond_destroy" => Some(mac_cond_destroy as u64),
        "pthread_once" => Some(mac_once as u64),
        "pthread_key_create" => Some(mac_key_create as u64),
        "pthread_mach_thread_np" => Some(mac_mach_thread_np as u64),
        "malloc" => Some(mac_malloc as u64),
        "calloc" => Some(mac_calloc as u64),
        "realloc" => Some(mac_realloc as u64),
        "free" => Some(mac_free as u64),
        "valloc" => Some(mac_valloc as u64),
        "posix_memalign" => Some(mac_posix_memalign as u64),
        "aligned_alloc" => Some(mac_aligned_alloc as u64),
        "malloc_size" => Some(mac_malloc_size as u64),
        "malloc_good_size" => Some(mac_malloc_good_size as u64),
        "malloc_default_zone" | "malloc_default_purgeable_zone" => Some(mac_default_zone as u64),
        "malloc_zone_from_ptr" => Some(mac_zone_from_ptr as u64),
        "malloc_zone_malloc" => Some(mac_zone_malloc as u64),
        "malloc_zone_calloc" => Some(mac_zone_calloc as u64),
        "malloc_zone_realloc" => Some(mac_zone_realloc as u64),
        "malloc_zone_free" => Some(mac_zone_free as u64),
        "malloc_zone_memalign" => Some(mac_zone_memalign as u64),
        "malloc_zone_register" => Some(mac_zone_register as u64),
        "malloc_zone_unregister" => Some(mac_zone_unregister as u64),
        "malloc_create_zone" => Some(mac_create_zone as u64),
        "malloc_set_zone_name" => Some(mac_set_zone_name as u64),
        "os_release" | "_os_log_impl" => Some(mac_noop as u64),
        "_tlv_bootstrap" => Some(tlv_thunk_addr()),
        "malloc_get_all_zones" => Some(mac_get_all_zones as u64),
        "os_retain" => Some(mac_identity as u64),
        "os_log_create" => Some(&raw const OSLOG as u64),
        "os_log_type_enabled" => Some(mac_false as u64),
        "abort_report_np" => Some(mac_abort_report as u64),
        "dlopen" => Some(mac_dlopen as u64),
        "execve" => Some(mac_execve as u64),
        "execv" => Some(mac_execv as u64),
        "posix_spawn" | "posix_spawnp" => Some(mac_posix_spawn as u64),
        "tlv_atexit" | "_tlv_atexit" => Some(mac_tlv_atexit as u64),
        "dlsym" => Some(mac_dlsym as u64),
        "dlerror" => Some(mac_dlerror as u64),
        "dlclose" => Some(mac_false as u64),
        _ => None,
    };
    if let Some(a) = shim {
        if a != 0 {
            return a;
        }
    }
    let direct = SAME_ABI.contains(&c) || MATH.contains(&c) || SAME_ABI_PREFIX.iter().any(|p| c.starts_with(p));
    if direct {
        let a = linux(c);
        if a != 0 {
            return a;
        }
    }
    if let Some(a) = resolve_host_linux_library(c) {
        return a;
    }
    unknown(mac_name, weak, missing)
}

fn dl_open_cached(names: &[&str]) -> *mut c_void {
    static CACHE: Mutex<Vec<(&'static str, usize)>> = Mutex::new(Vec::new());
    let key = names.first().copied().unwrap_or("");
    if let Some(&(_, h)) = CACHE.lock().unwrap_or_else(|e| e.into_inner()).iter().find(|(k, _)| *k == key) {
        return h as *mut c_void;
    }
    let mut found = std::ptr::null_mut();
    for &n in names {
        if let Ok(cs) = CString::new(n) {
            let h = unsafe { dlopen(cs.as_ptr(), 1) }; // RTLD_LAZY
            if !h.is_null() {
                found = h;
                break;
            }
        }
    }
    CACHE.lock().unwrap_or_else(|e| e.into_inner()).push((Box::leak(key.to_string().into_boxed_str()), found as usize));
    found
}

fn dl_sym_in(h: *mut c_void, name: &str) -> u64 {
    if h.is_null() { return 0; }
    let Ok(cs) = CString::new(name) else { return 0 };
    unsafe { dlsym(h, cs.as_ptr()) as u64 }
}

/// Resolve ABI-compatible standard C/scientific/TUI/crypto/ICU symbols from host Linux shared libraries.
fn resolve_host_linux_library(c: &str) -> Option<u64> {
    // 1. Accelerate BLAS / LAPACK ($NEWLAPACK) -> host libblas.so.3 / liblapack.so.3
    if let Some(base) = c.strip_suffix("$NEWLAPACK") {
        let blas = dl_open_cached(&["libblas.so.3", "libopenblas.so.0", "libblas.so"]);
        if base.starts_with("cblas_") {
            let a = dl_sym_in(blas, base);
            if a != 0 { return Some(a); }
        }
        let fortran = format!("{base}_");
        let lapack = dl_open_cached(&["liblapack.so.3", "libopenblas.so.0", "liblapack.so"]);
        let a = dl_sym_in(lapack, &fortran);
        if a != 0 { return Some(a); }
        let b = dl_sym_in(blas, &fortran);
        if b != 0 { return Some(b); }
        return None;
    }
    // 2. libbz2 (BZ2_*)
    if c.starts_with("BZ2_") {
        let h = dl_open_cached(&["libbz2.so.1.0", "libbz2.so.1", "libbz2.so"]);
        let a = dl_sym_in(h, c);
        if a != 0 { return Some(a); }
        return None;
    }
    // 3. libffi (ffi_*)
    if c.starts_with("ffi_") {
        let h = dl_open_cached(&["libffi.so.8", "libffi.so.7", "libffi.so"]);
        let a = dl_sym_in(h, c);
        if a != 0 { return Some(a); }
        return None;
    }
    // 4. libcrypt
    if c == "crypt" {
        let h = dl_open_cached(&["libcrypt.so.1", "libcrypt.so"]);
        let a = dl_sym_in(h, c);
        if a != 0 { return Some(a); }
        return None;
    }
    // 5. libicuuc (u_charDirection, u_getIntPropertyValue, u_getPropertyValueEnum, etc.)
    if c.starts_with("u_") {
        let h = dl_open_cached(&[
            "libicuuc.so.78", "libicuuc.so.77", "libicuuc.so.76", "libicuuc.so.75",
            "libicuuc.so.74", "libicuuc.so.72", "libicuuc.so",
        ]);
        if !h.is_null() {
            let a = dl_sym_in(h, c);
            if a != 0 { return Some(a); }
            for ver in ["78", "77", "76", "75", "74", "72", "70"] {
                let a = dl_sym_in(h, &format!("{c}_{ver}"));
                if a != 0 { return Some(a); }
            }
        }
        return None;
    }
    // 6. libreadline (rl_*, *history*, emacs_meta_keymap)
    if c.starts_with("rl_") || c.contains("history") || c == "emacs_meta_keymap" {
        let h = dl_open_cached(&["libreadline.so.8", "libreadline.so"]);
        let a = dl_sym_in(h, c);
        if a != 0 { return Some(a); }
    }
    // 7. libtirpc / libnsl (clnt_*, xdr_*, yp_*, yperr_string)
    if c.starts_with("clnt_") || c.starts_with("xdr_") {
        let h = dl_open_cached(&["libtirpc.so.3", "libtirpc.so"]);
        let a = dl_sym_in(h, c);
        if a != 0 { return Some(a); }
    }
    if c.starts_with("yp_") || c == "yperr_string" {
        let h = dl_open_cached(&["libnsl.so.1", "libnsl.so.2", "libnsl.so"]);
        let a = dl_sym_in(h, c);
        if a != 0 { return Some(a); }
    }
    // 8. libpanel / libncurses (curses + panel Python/TUI extensions)
    if c.contains("panel") {
        let h = dl_open_cached(&["libpanelw.so.6", "libpanel.so.6", "libpanel.so"]);
        let a = dl_sym_in(h, c);
        if a != 0 { return Some(a); }
    }
    let is_curses = matches!(
        c,
        "COLORS" | "COLOR_PAIRS" | "COLS" | "ESCDELAY" | "LINES" | "TABSIZE" | "acs_map" | "stdscr" | "newscr"
        | "baudrate" | "beep" | "can_change_color" | "cbreak" | "clearok" | "color_content" | "copywin"
        | "curs_set" | "def_prog_mode" | "def_shell_mode" | "delay_output" | "delwin" | "derwin" | "doupdate"
        | "echo" | "endwin" | "erasechar" | "filter" | "flash" | "flushinp" | "getattrs" | "getbegx" | "getbegy"
        | "getbkgd" | "getcurx" | "getcury" | "getmaxx" | "getmaxy" | "getmouse" | "getparx" | "getpary"
        | "getwin" | "halfdelay" | "has_colors" | "has_ic" | "has_il" | "has_key" | "idcok" | "idlok" | "immedok"
        | "init_color" | "init_pair" | "initscr" | "intrflush" | "is_leaveok" | "is_linetouched" | "is_pad"
        | "is_term_resized" | "is_wintouched" | "isendwin" | "keyname" | "keypad" | "killchar" | "leaveok"
        | "longname" | "meta" | "mouseinterval" | "mousemask" | "mvderwin" | "mvwin" | "napms" | "newpad"
        | "newwin" | "nl" | "nocbreak" | "nodelay" | "noecho" | "nonl" | "noqiflush" | "noraw" | "notimeout"
        | "overlay" | "overwrite" | "pair_content" | "pechochar" | "pnoutrefresh" | "prefresh" | "putp"
        | "putwin" | "qiflush" | "raw" | "redrawwin" | "reset_prog_mode" | "reset_shell_mode" | "resetty"
        | "resize_term" | "resizeterm" | "savetty" | "scrollok" | "set_escdelay" | "set_tabsize" | "setcchar"
        | "setupterm" | "start_color" | "subpad" | "subwin" | "syncok" | "termattrs" | "termname" | "tigetflag"
        | "tigetnum" | "tigetstr" | "tparm" | "typeahead" | "unctrl" | "unget_wch" | "ungetch" | "ungetmouse"
        | "use_default_colors" | "use_env"
    ) || c.starts_with("wadd") || c.starts_with("wattr") || c.starts_with("wbkgd") || c.starts_with("wclrto")
      || c.starts_with("wget") || c.starts_with("wins") || c.starts_with("wsync")
      || matches!(
        c,
        "wborder" | "wchgat" | "wclear" | "wcursyncup" | "wdelch" | "wechochar" | "wenclose" | "werase"
        | "whline" | "winch" | "winnstr" | "wmove" | "wnoutrefresh" | "wredrawln" | "wrefresh" | "wresize"
        | "wscrl" | "wsetscrreg" | "wtimeout" | "wtouchln" | "wvline"
    );
    if is_curses {
        let h = dl_open_cached(&["libncursesw.so.6", "libncurses.so.6", "libncurses.so"]);
        let a = dl_sym_in(h, c);
        if a != 0 { return Some(a); }
        let t = dl_open_cached(&["libtinfo.so.6", "libtinfo.so"]);
        let a = dl_sym_in(t, c);
        if a != 0 { return Some(a); }
    }
    None
}

fn unknown(mac_name: &str, weak: bool, missing: &mut Vec<String>) -> u64 {
    if weak {
        return 0;
    }
    missing.push(mac_name.to_string());
    make_stub(mac_name)
}

// ---------------------------------------------------------------- shims

extern "C" fn ns_get_executable_path(buf: *mut c_char, size: *mut u32) -> c_int {
    let g = EXE.lock().unwrap();
    let p = g.as_ref().map(|c| c.as_bytes_with_nul()).unwrap_or(b"\0");
    unsafe {
        if (*size as usize) < p.len() {
            *size = p.len() as u32;
            return -1;
        }
        std::ptr::copy_nonoverlapping(p.as_ptr() as *const c_char, buf, p.len());
    }
    0
}
extern "C" fn ns_get_argc() -> *const c_int {
    &raw const ARGC_I
}
extern "C" fn ns_get_argv() -> *const u64 {
    ARGV.as_ptr() as *const u64
}
extern "C" fn ns_get_environ() -> *const u64 {
    ENVP.as_ptr() as *const u64
}

/// macOS open() flag bits -> Linux.
fn oflags(m: c_int) -> c_int {
    let mut l = m & 3;
    for (mac, lin) in [
        (0x4, 0o4000),         // O_NONBLOCK
        (0x8, 0o2000),         // O_APPEND
        (0x80, 0o4010000),     // O_SYNC
        (0x100, 0o400000),     // O_NOFOLLOW
        (0x200, 0o100),        // O_CREAT
        (0x400, 0o1000),       // O_TRUNC
        (0x800, 0o200),        // O_EXCL
        (0x20000, 0o400),      // O_NOCTTY
        (0x100000, 0o200000),  // O_DIRECTORY
        (0x1000000, 0o2000000), // O_CLOEXEC
    ] {
        if m & mac != 0 {
            l |= lin;
        }
    }
    l
}
extern "C" fn mac_open(p: *const c_char, flags: c_int, mode: u32) -> c_int {
    unsafe { open(p, oflags(flags), mode) }
}
extern "C" fn mac_openat(d: c_int, p: *const c_char, flags: c_int, mode: u32) -> c_int {
    let d = if d == -2 { -100 } else { d }; // AT_FDCWD
    unsafe { openat(d, p, oflags(flags), mode) }
}

// macOS static initialisers carry a signature word; glibc expects zeroed storage.
// Conversion MUST be atomic across concurrent first-use callers so a second thread
// never zeroes a mutex/cond/rwlock after the first thread has already acquired it.
const MUTEX_SIG_INIT: u64 = 0x32AA_ABA7;
const MUTEX_SIG_RECURSIVE: u64 = 0x32AA_ABA1;
const COND_SIG_INIT: u64 = 0x3CB0_B1BB;
const RWLOCK_SIG_INIT: u64 = 0x2DA8_B3B4;
const ONCE_SIG_INIT: u64 = 0x30B1_BCBA;

static STATIC_SYNC_INIT_LOCK: Mutex<()> = Mutex::new(());

pub(crate) unsafe fn fix_mutex(m: *mut c_void) {
    if (m as usize) < 0x1000 {
        return;
    }
    let w = &*(m as *const AtomicU64);
    let sig = w.load(Ordering::Acquire);
    if sig != MUTEX_SIG_INIT && sig != MUTEX_SIG_RECURSIVE {
        return;
    }
    let _g = STATIC_SYNC_INIT_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let sig = w.load(Ordering::Relaxed);
    if sig == MUTEX_SIG_INIT {
        // Zero bytes 8..40 BEFORE releasing word 0 so fast-path Acquire readers never
        // observe sig!=INIT while bytes 8..40 are still uninitialized.
        std::ptr::write_bytes((m as *mut u8).add(8), 0, 32);
        w.store(0, Ordering::Release);
    } else if sig == MUTEX_SIG_RECURSIVE {
        std::ptr::write_bytes((m as *mut u8).add(8), 0, 32);
        (m as *mut i32).add(4).write(1); // glibc __kind = PTHREAD_MUTEX_RECURSIVE
        w.store(0, Ordering::Release);
    }
}
fn pret(r: c_int) -> c_int {
    crate::frameworks::abi::linux_to_mac_errno(r)
}
extern "C" fn mac_mutex_lock(m: *mut c_void) -> c_int {
    if (m as usize) < 0x1000 {
        return 22; // EINVAL
    }
    unsafe {
        fix_mutex(m);
        pret(pthread_mutex_lock(m))
    }
}
extern "C" fn mac_mutex_trylock(m: *mut c_void) -> c_int {
    if (m as usize) < 0x1000 {
        return 22; // EINVAL
    }
    unsafe {
        fix_mutex(m);
        pret(pthread_mutex_trylock(m))
    }
}
extern "C" fn mac_mutex_unlock(m: *mut c_void) -> c_int {
    if (m as usize) < 0x1000 {
        return 22; // EINVAL
    }
    unsafe { pret(pthread_mutex_unlock(m)) }
}
extern "C" fn mac_mutex_destroy(m: *mut c_void) -> c_int {
    if (m as usize) < 0x1000 {
        return 22; // EINVAL
    }
    unsafe {
        fix_mutex(m);
        pret(pthread_mutex_destroy(m))
    }
}
extern "C" fn mac_mutexattr_settype(a: *mut c_void, t: c_int) -> c_int {
    // macOS: NORMAL 0, ERRORCHECK 1, RECURSIVE 2; glibc: NORMAL 0, RECURSIVE 1, ERRORCHECK 2
    let t = match t {
        1 => 2,
        2 => 1,
        x => x,
    };
    unsafe { pret(pthread_mutexattr_settype(a, t)) }
}
pub(crate) unsafe fn fix_cond(c: *mut c_void) {
    if (c as usize) < 0x1000 {
        return;
    }
    let w = &*(c as *const AtomicU64);
    if w.load(Ordering::Acquire) != COND_SIG_INIT {
        return;
    }
    let _g = STATIC_SYNC_INIT_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    if w.load(Ordering::Relaxed) == COND_SIG_INIT {
        std::ptr::write_bytes((c as *mut u8).add(8), 0, 40);
        w.store(0, Ordering::Release);
    }
}
pub(crate) unsafe fn fix_rwlock(l: *mut c_void) {
    if (l as usize) < 0x1000 {
        return;
    }
    let w = &*(l as *const AtomicU64);
    if w.load(Ordering::Acquire) != RWLOCK_SIG_INIT {
        return;
    }
    let _g = STATIC_SYNC_INIT_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    if w.load(Ordering::Relaxed) == RWLOCK_SIG_INIT {
        std::ptr::write_bytes((l as *mut u8).add(8), 0, 48);
        w.store(0, Ordering::Release);
    }
}
extern "C" fn mac_cond_wait(c: *mut c_void, m: *mut c_void) -> c_int {
    if (c as usize) < 0x1000 || (m as usize) < 0x1000 {
        return 22; // EINVAL
    }
    unsafe {
        fix_cond(c);
        fix_mutex(m);
        pret(pthread_cond_wait(c, m))
    }
}
extern "C" fn mac_cond_timedwait(c: *mut c_void, m: *mut c_void, t: *const c_void) -> c_int {
    if (c as usize) < 0x1000 || (m as usize) < 0x1000 {
        return 22; // EINVAL
    }
    unsafe {
        fix_cond(c);
        fix_mutex(m);
        pret(pthread_cond_timedwait(c, m, t))
    }
}
extern "C" fn mac_cond_signal(c: *mut c_void) -> c_int {
    if (c as usize) < 0x1000 {
        return 22; // EINVAL
    }
    unsafe {
        fix_cond(c);
        pret(pthread_cond_signal(c))
    }
}
extern "C" fn mac_cond_broadcast(c: *mut c_void) -> c_int {
    if (c as usize) < 0x1000 {
        return 22; // EINVAL
    }
    unsafe {
        fix_cond(c);
        pret(pthread_cond_broadcast(c))
    }
}
extern "C" fn mac_cond_destroy(c: *mut c_void) -> c_int {
    if (c as usize) < 0x1000 {
        return 22; // EINVAL
    }
    unsafe {
        fix_cond(c);
        pret(pthread_cond_destroy(c))
    }
}
extern "C" fn mac_once(o: *mut c_void, f: extern "C" fn()) -> c_int {
    if (o as usize) < 0x1000 {
        return 22; // EINVAL
    }
    unsafe {
        let w = &*(o as *const AtomicU64);
        if w.load(Ordering::Acquire) == ONCE_SIG_INIT {
            let _g = STATIC_SYNC_INIT_LOCK.lock().unwrap_or_else(|e| e.into_inner());
            if w.load(Ordering::Relaxed) == ONCE_SIG_INIT {
                (o as *mut u64).add(1).write(0);
                w.store(0, Ordering::Release);
            }
        }
        pret(pthread_once((o as *mut u64).add(1) as *mut c_void, f))
    }
}
extern "C" fn mac_key_create(k: *mut u64, d: Option<extern "C" fn(*mut c_void)>) -> c_int {
    let mut key = 0u32;
    let r = unsafe { pthread_key_create(&mut key, d) };
    unsafe { k.write(key as u64) };
    pret(r)
}
extern "C" fn mac_mach_thread_np(_t: u64) -> u32 {
    unsafe { gettid() as u32 }
}
extern "C" fn mac_malloc_good_size(n: usize) -> usize {
    (n + 15) & !15
}
// ---- macOS malloc zones. Like macOS, plain malloc()/free() go through the zone list,
// so a program (e.g. Chromium) can install its own allocator as the default zone.
// malloc_zone_t layout (fields used here): 2 size, 3 malloc, 4 calloc, 5 valloc, 6 free,
// 7 realloc, 8 destroy, 9 name, 10 batch_malloc, 11 batch_free, 12 introspect, 13 version,
// 14 memalign, 15 free_definite_size, 16 pressure_relief, 17 claimed_address.
type Zone = *mut u64;
static mut DEFAULT_ZONE: [u64; 24] = [0; 24];
static mut INTROSPECT: [u64; 24] = [0; 24];
static ZONES: Mutex<Vec<u64>> = Mutex::new(Vec::new());

extern "C" fn dz_size(_z: Zone, p: *mut c_void) -> usize {
    if p.is_null() { 0 } else { unsafe { malloc_usable_size(p) } }
}
extern "C" fn dz_malloc(_z: Zone, n: usize) -> *mut c_void { unsafe { malloc(n) } }
extern "C" fn dz_calloc(_z: Zone, n: usize, s: usize) -> *mut c_void { unsafe { calloc(n, s) } }
extern "C" fn dz_valloc(_z: Zone, n: usize) -> *mut c_void { unsafe { memalign(4096, n) } }
extern "C" fn dz_free(_z: Zone, p: *mut c_void) { unsafe { free(p) } }
extern "C" fn dz_realloc(_z: Zone, p: *mut c_void, n: usize) -> *mut c_void { unsafe { realloc(p, n) } }
extern "C" fn dz_memalign(_z: Zone, a: usize, n: usize) -> *mut c_void { unsafe { memalign(a, n) } }
extern "C" fn dz_free_size(_z: Zone, p: *mut c_void, _n: usize) { unsafe { free(p) } }
extern "C" fn dz_batch_malloc(_z: Zone, n: usize, out: *mut *mut c_void, cnt: u32) -> u32 {
    for i in 0..cnt as usize { unsafe { *out.add(i) = malloc(n) }; }
    cnt
}
extern "C" fn dz_batch_free(_z: Zone, ps: *mut *mut c_void, cnt: u32) {
    for i in 0..cnt as usize { unsafe { free(*ps.add(i)) }; }
}
extern "C" fn dz_zero() -> usize { 0 }
extern "C" fn dz_good_size(_z: Zone, n: usize) -> usize { (n + 15) & !15 }

fn zones() -> std::sync::MutexGuard<'static, Vec<u64>> {
    let mut z = ZONES.lock().unwrap();
    if z.is_empty() {
        unsafe {
            let d = &raw mut DEFAULT_ZONE as *mut u64;
            let f: [(usize, u64); 15] = [
                (2, dz_size as u64), (3, dz_malloc as u64), (4, dz_calloc as u64), (5, dz_valloc as u64),
                (6, dz_free as u64), (7, dz_realloc as u64), (8, dz_zero as u64), (9, c"DefaultMallocZone".as_ptr() as u64),
                (10, dz_batch_malloc as u64), (11, dz_batch_free as u64), (12, &raw const INTROSPECT as u64),
                (13, 10), (14, dz_memalign as u64), (15, dz_free_size as u64), (16, dz_zero as u64),
            ];
            for (i, v) in f { *d.add(i) = v; }
            let ins = &raw mut INTROSPECT as *mut u64;
            for i in 0..24 { *ins.add(i) = dz_zero as u64; }
            *ins.add(1) = dz_good_size as u64;
            z.push(d as u64);
        }
    }
    z
}
fn zone0() -> Zone { zones()[0] as Zone }
unsafe fn zfn<T>(z: Zone, slot: usize) -> T { std::mem::transmute_copy(&*z.add(slot)) }

/// Which zone owns p: non-default zones answer size()!=0 for their own pointers.
fn zone_of(p: *mut c_void) -> Zone {
    let list = zones().clone();
    let dflt = &raw mut DEFAULT_ZONE as u64;
    for &z in list.iter().filter(|&&z| z != dflt) {
        let size: extern "C" fn(Zone, *mut c_void) -> usize = unsafe { zfn(z as Zone, 2) };
        if size(z as Zone, p) != 0 { return z as Zone; }
    }
    dflt as Zone
}

extern "C" fn mac_default_zone() -> *const c_void { zone0() as *const c_void }
extern "C" fn mac_zone_from_ptr(p: *mut c_void) -> *const c_void { zone_of(p) as *const c_void }
extern "C" fn mac_zone_malloc(z: Zone, n: usize) -> *mut c_void {
    let f: extern "C" fn(Zone, usize) -> *mut c_void = unsafe { zfn(z, 3) }; f(z, n)
}
extern "C" fn mac_zone_calloc(z: Zone, n: usize, s: usize) -> *mut c_void {
    let f: extern "C" fn(Zone, usize, usize) -> *mut c_void = unsafe { zfn(z, 4) }; f(z, n, s)
}
extern "C" fn mac_zone_realloc(z: Zone, p: *mut c_void, n: usize) -> *mut c_void {
    let f: extern "C" fn(Zone, *mut c_void, usize) -> *mut c_void = unsafe { zfn(z, 7) }; f(z, p, n)
}
extern "C" fn mac_zone_free(z: Zone, p: *mut c_void) {
    let f: extern "C" fn(Zone, *mut c_void) = unsafe { zfn(z, 6) }; f(z, p)
}
extern "C" fn mac_zone_memalign(z: Zone, a: usize, n: usize) -> *mut c_void {
    let f: extern "C" fn(Zone, usize, usize) -> *mut c_void = unsafe { zfn(z, 14) }; f(z, a, n)
}
extern "C" fn mac_zone_register(z: u64) { zones().push(z); }
extern "C" fn mac_zone_unregister(z: u64) { zones().retain(|&x| x != z); }
extern "C" fn mac_create_zone(_start: usize, _flags: u32) -> *mut c_void {
    let z = unsafe { calloc(1, 24 * 8) } as *mut u64;
    if z.is_null() {
        return std::ptr::null_mut();
    }
    let d = zone0() as *const u64;
    unsafe { std::ptr::copy_nonoverlapping(d, z, 24) };
    zones().push(z as u64);
    z as *mut c_void
}
extern "C" fn mac_set_zone_name(z: *mut u64, name: *const c_char) {
    if !z.is_null() {
        unsafe { *z.add(9) = name as u64 };
    }
}
extern "C" fn mac_get_all_zones(_t: u32, _r: *mut c_void, addrs: *mut *mut u64, count: *mut u32) -> c_int {
    static SNAP: Mutex<Vec<u64>> = Mutex::new(Vec::new());
    let list = zones().clone();
    let mut s = SNAP.lock().unwrap();
    *s = list;
    unsafe { *addrs = s.as_mut_ptr(); *count = s.len() as u32; }
    0
}
// plain C allocation, routed like macOS
pub(crate) extern "C" fn mac_malloc(n: usize) -> *mut c_void { mac_zone_malloc(zone0(), n) }
extern "C" fn mac_calloc(n: usize, s: usize) -> *mut c_void { mac_zone_calloc(zone0(), n, s) }
extern "C" fn mac_valloc(n: usize) -> *mut c_void {
    let z = zone0(); let f: extern "C" fn(Zone, usize) -> *mut c_void = unsafe { zfn(z, 5) }; f(z, n)
}
pub(crate) extern "C" fn mac_free(p: *mut c_void) {
    if p.is_null() {
        return;
    }
    mac_zone_free(zone_of(p), p);
}
pub(crate) extern "C" fn mac_realloc(p: *mut c_void, n: usize) -> *mut c_void {
    if p.is_null() { return mac_malloc(n); }
    mac_zone_realloc(zone_of(p), p, n)
}
extern "C" fn mac_malloc_size(p: *mut c_void) -> usize {
    if p.is_null() { return 0; }
    if let Some(n) = crate::frameworks::swift::heap::guarded_size(p as u64) { return n; }
    let z = zone_of(p); let f: extern "C" fn(Zone, *mut c_void) -> usize = unsafe { zfn(z, 2) }; f(z, p)
}
extern "C" fn mac_posix_memalign(out: *mut *mut c_void, a: usize, n: usize) -> c_int {
    let p = mac_zone_memalign(zone0(), a, n);
    if p.is_null() { return 12; }
    unsafe { *out = p };
    0
}
extern "C" fn mac_aligned_alloc(a: usize, n: usize) -> *mut c_void { mac_zone_memalign(zone0(), a, n) }
extern "C" fn mac_noop() {}
extern "C" fn mac_identity(x: *mut c_void) -> *mut c_void {
    x
}
extern "C" fn mac_false() -> c_int {
    0
}
extern "C" fn mac_abort_report(fmt: *const c_char) -> ! {
    let s = unsafe { CStr::from_ptr(fmt) }.to_string_lossy();
    eprintln!("obuntu-mac: program aborted: {s}");
    unsafe { abort() }
}

// dlopen/dlsym: Mac frameworks need Obuntu's own loader; Linux .so files go to glibc.
static DLERR: Mutex<Option<CString>> = Mutex::new(None);
const MAC_RTLD_DEFAULT: u64 = (-2i64) as u64;

/// Locate an official host Linux x86-64 `libwidevinecdm.so` (Chrome/Chromium/Brave/Zen/Firefox)
/// so any macOS Chromium/CEF/Electron app loading `libwidevinecdm.dylib` can use the native
/// Linux Widevine CDM over Chromium's standard cross-platform C/C++ CDM ABI (`content_decryption_module.h`).
#[cfg(target_arch = "x86_64")]
fn find_host_linux_widevine() -> Option<String> {
    if std::env::var_os("OBUNTU_MAC_NO_LINUX_WIDEVINE").is_some() {
        return None;
    }
    if let Ok(explicit) = std::env::var("OBUNTU_MAC_WIDEVINE_SO") {
        if std::path::Path::new(&explicit).is_file() {
            return Some(explicit);
        }
    }
    const CANDIDATES: &[&str] = &[
        "/opt/google/chrome/WidevineCdm/_platform_specific/linux_x64/libwidevinecdm.so",
        "/opt/google/chrome-beta/WidevineCdm/_platform_specific/linux_x64/libwidevinecdm.so",
        "/opt/brave.com/brave/WidevineCdm/_platform_specific/linux_x64/libwidevinecdm.so",
        "/opt/chromium.org/chromium/WidevineCdm/_platform_specific/linux_x64/libwidevinecdm.so",
        "/usr/lib/chromium/WidevineCdm/_platform_specific/linux_x64/libwidevinecdm.so",
        "/usr/lib/chromium-browser/WidevineCdm/_platform_specific/linux_x64/libwidevinecdm.so",
    ];
    for c in CANDIDATES {
        if std::path::Path::new(c).is_file() {
            return Some((*c).to_string());
        }
    }
    if let Ok(home) = std::env::var("HOME") {
        for base in [format!("{home}/.config/zen"), format!("{home}/.mozilla/firefox")] {
            if let Ok(profiles) = std::fs::read_dir(&base) {
                for prof in profiles.flatten() {
                    let gmp = prof.path().join("gmp-widevinecdm");
                    if let Ok(vers) = std::fs::read_dir(&gmp) {
                        for v in vers.flatten() {
                            let cand = v.path().join("libwidevinecdm.so");
                            if cand.is_file() {
                                return Some(cand.to_string_lossy().into_owned());
                            }
                        }
                    }
                }
            }
        }
    }
    None
}

extern "C" fn mac_dlopen(path: *const c_char, mode: c_int) -> *mut c_void {
    if path.is_null() {
        return MAC_RTLD_DEFAULT as *mut c_void;
    }
    let p = unsafe { CStr::from_ptr(path) }.to_string_lossy().to_string();
    #[cfg(target_arch = "x86_64")]
    if std::path::Path::new(&p).file_name().and_then(|s| s.to_str()) == Some("libwidevinecdm.dylib") {
        if let Some(linux_so) = find_host_linux_widevine() {
            if let Ok(c_so) = CString::new(linux_so.clone()) {
                let lmode = if mode & 2 != 0 { 2 } else { 1 } | if mode & 8 != 0 { 0x100 } else { 0 };
                let h = unsafe { dlopen(c_so.as_ptr(), lmode) };
                if !h.is_null() {
                    return h;
                }
            }
        }
    }
    let is_macho = std::fs::read(&p).map(|d| !crate::macho::slices(&d).is_empty()).unwrap_or(false);
    if is_macho {
        return match crate::loader::dlopen_mac(&p) {
            Ok(h) => h as *mut c_void,
            Err(e) => {
                *DLERR.lock().unwrap() = CString::new(format!("obuntu-mac: {e}")).ok();
                std::ptr::null_mut()
            }
        };
    }
    let lmode = if mode & 2 != 0 { 2 } else { 1 } | if mode & 8 != 0 { 0x100 } else { 0 };
    let h = unsafe { dlopen(path, lmode) };
    if h.is_null() {
        let e = unsafe { dlerror() };
        if !e.is_null() {
            *DLERR.lock().unwrap() = Some(unsafe { CStr::from_ptr(e) }.to_owned());
        }
    }
    h
}
extern "C" fn mac_dlsym(h: *mut c_void, name: *const c_char) -> *mut c_void {
    let n = unsafe { CStr::from_ptr(name) }.to_string_lossy().to_string();
    if crate::loader::is_mac_handle(h as u64) {
        let a = crate::loader::dlsym_mac(h as u64, &n).unwrap_or(0);
        if a == 0 {
            *DLERR.lock().unwrap() = CString::new(format!("obuntu-mac: symbol {n} not found")).ok();
        }
        return a as *mut c_void;
    }
    if (h as i64) < 0 {
        let mut miss = Vec::new();
        let a = resolve(&format!("_{n}"), true, &mut miss);
        if a == 0 {
            *DLERR.lock().unwrap() = CString::new(format!("obuntu-mac: symbol {n} not found")).ok();
        }
        return a as *mut c_void;
    }
    unsafe { dlsym(h, name) }
}
extern "C" fn mac_dlerror() -> *const c_char {
    static mut LAST: Option<CString> = None;
    let e = DLERR.lock().unwrap().take();
    unsafe {
        LAST = e;
        (*(&raw const LAST)).as_ref().map(|c| c.as_ptr()).unwrap_or(std::ptr::null())
    }
}

// ---------------------------------------------------------------- thread-local variables

struct Tlv {
    start: u64,
    init_len: usize,
    total: usize,
    pkey: u32,
}
static TLVS: Mutex<Vec<Tlv>> = Mutex::new(Vec::new());

pub fn tlv_register(start: u64, init_len: usize, total: usize) -> u64 {
    let mut pkey = 0u32;
    unsafe { pthread_key_create(&mut pkey, None) };
    let mut t = TLVS.lock().unwrap();
    t.push(Tlv { start, init_len, total, pkey });
    (t.len() - 1) as u64
}

#[no_mangle]
extern "C" fn obuntu_tlv_get(desc: *const u64) -> *mut u8 {
    unsafe {
        let key = *desc.add(1) as usize;
        let off = *desc.add(2) as usize;
        let t = TLVS.lock().unwrap();
        let tv = &t[key];
        let mut blk = pthread_getspecific(tv.pkey) as *mut u8;
        if blk.is_null() {
            blk = calloc(1, tv.total.max(1)) as *mut u8;
            std::ptr::copy_nonoverlapping(tv.start as *const u8, blk, tv.init_len);
            pthread_setspecific(tv.pkey, blk as *const c_void);
        }
        blk.add(off)
    }
}

// macOS TLV thunks must preserve every register (including SIMD and flags) except rax,
// and maintain 16-byte stack alignment for the C helper even if called from misaligned code.
std::arch::global_asm!(
    ".globl obuntu_tlv_thunk",
    "obuntu_tlv_thunk:",
    "push rbp",
    "mov rbp, rsp",
    "pushfq",
    "push rdi", "push rsi", "push rdx", "push rcx", "push r8", "push r9", "push r10", "push r11",
    "sub rsp, 256",
    "and rsp, -16",
    "movdqa [rsp], xmm0",     "movdqa [rsp+16], xmm1",  "movdqa [rsp+32], xmm2",  "movdqa [rsp+48], xmm3",
    "movdqa [rsp+64], xmm4",  "movdqa [rsp+80], xmm5",  "movdqa [rsp+96], xmm6",  "movdqa [rsp+112], xmm7",
    "movdqa [rsp+128], xmm8", "movdqa [rsp+144], xmm9", "movdqa [rsp+160], xmm10","movdqa [rsp+176], xmm11",
    "movdqa [rsp+192], xmm12","movdqa [rsp+208], xmm13","movdqa [rsp+224], xmm14","movdqa [rsp+240], xmm15",
    "call obuntu_tlv_get",
    "movdqa xmm0, [rsp]",     "movdqa xmm1, [rsp+16]",  "movdqa xmm2, [rsp+32]",  "movdqa xmm3, [rsp+48]",
    "movdqa xmm4, [rsp+64]",  "movdqa xmm5, [rsp+80]",  "movdqa xmm6, [rsp+96]",  "movdqa xmm7, [rsp+112]",
    "movdqa xmm8, [rsp+128]", "movdqa xmm9, [rsp+144]", "movdqa xmm10, [rsp+160]","movdqa xmm11, [rsp+176]",
    "movdqa xmm12, [rsp+192]", "movdqa xmm13, [rsp+208]","movdqa xmm14, [rsp+224]","movdqa xmm15, [rsp+240]",
    "lea rsp, [rbp-72]",
    "pop r11", "pop r10", "pop r9", "pop r8", "pop rcx", "pop rdx", "pop rsi", "pop rdi",
    "popfq",
    "pop rbp",
    "ret",
);
extern "C" {
    fn obuntu_tlv_thunk();
}
pub fn tlv_thunk_addr() -> u64 {
    obuntu_tlv_thunk as u64
}

// ---------------------------------------------------------------- desktop integration

/// Mac `open <target>`: web links go to Obuntu's default browser, everything else to
/// the default app for it (obuntu-default-apps keeps xdg-open's defaults in step).
pub fn mac_open_command(args: &[String]) -> c_int {
    let targets: Vec<&String> = args.iter().skip(1).filter(|a| !a.starts_with('-')).collect();
    for t in targets {
        crate::desktop::open(t);
    }
    0
}

unsafe fn cvec(v: *const *const c_char) -> Vec<String> {
    let mut out = Vec::new();
    if v.is_null() {
        return out;
    }
    let mut i = 0;
    while !(*v.add(i)).is_null() {
        out.push(CStr::from_ptr(*v.add(i)).to_string_lossy().to_string());
        i += 1;
    }
    out
}

extern "C" {
    fn execve(p: *const c_char, a: *const *const c_char, e: *const *const c_char) -> c_int;
    fn posix_spawn(pid: *mut c_int, p: *const c_char, fa: *const c_void, at: *const c_void, a: *const *const c_char, e: *const *const c_char) -> c_int;
    fn fork() -> c_int;
    fn __cxa_thread_atexit_impl(f: extern "C" fn(*mut c_void), o: *mut c_void, d: *mut c_void) -> c_int;
}

extern "C" fn mac_execve(p: *const c_char, a: *const *const c_char, e: *const *const c_char) -> c_int {
    let path = unsafe { CStr::from_ptr(p) }.to_string_lossy().to_string();
    if path == "/usr/bin/open" {
        unsafe { _exit(mac_open_command(&cvec(a))) }
    }
    unsafe { execve(p, a, e) }
}
extern "C" fn mac_execv(p: *const c_char, a: *const *const c_char) -> c_int {
    mac_execve(p, a, ENVP.load(Ordering::SeqCst) as *const *const c_char)
}
extern "C" fn mac_posix_spawn(pid: *mut c_int, p: *const c_char, fa: *const c_void, at: *const c_void, a: *const *const c_char, e: *const *const c_char) -> c_int {
    let path = unsafe { CStr::from_ptr(p) }.to_string_lossy().to_string();
    if path == "/usr/bin/open" || path == "open" {
        if !pid.is_null() {
            unsafe { *pid = 0 };
        }
        return mac_open_command(&unsafe { cvec(a) });
    }
    // macOS file actions / attributes are opaque pointers, not glibc structs
    let fa = unsafe { if fa.is_null() || (*(fa as *const u64)) == 0 { std::ptr::null() } else { return 78 } }; // ENOSYS (mac)
    let at = unsafe { if at.is_null() || (*(at as *const u64)) == 0 { std::ptr::null() } else { return 78 } };
    unsafe { posix_spawn(pid, p, fa, at, a, e) }
}
extern "C" fn mac_tlv_atexit(f: extern "C" fn(*mut c_void), o: *mut c_void) {
    // glibc finds the owning ELF object from the dso pointer; Mac code has none, so
    // register the destructor against obuntu-mac itself (a static inside this binary).
    static DSO_ANCHOR: u8 = 0;
    unsafe { __cxa_thread_atexit_impl(f, o, &DSO_ANCHOR as *const u8 as *mut c_void) };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[cfg(target_arch = "x86_64")]
    fn host_linux_widevine_cdm_bridge_resolves_standard_exports() {
        let Some(_) = find_host_linux_widevine() else { return };
        let h = mac_dlopen(c"/nonexistent/WidevineCdm/_platform_specific/mac_x64/libwidevinecdm.dylib".as_ptr(), 2);
        assert!(!h.is_null(), "expected host Linux libwidevinecdm.so bridge");
        for sym in [c"GetCdmVersion", c"InitializeCdmModule_4", c"CreateCdmInstance", c"DeinitializeCdmModule", c"VerifyCdmHost_0"] {
            let p = mac_dlsym(h, sym.as_ptr());
            assert!(!p.is_null(), "missing CDM export {:?}", sym);
        }
        let get_ver: extern "C" fn() -> *const c_char = unsafe { std::mem::transmute(mac_dlsym(h, c"GetCdmVersion".as_ptr())) };
        let ver = unsafe { CStr::from_ptr(get_ver()) }.to_string_lossy();
        assert!(!ver.is_empty(), "GetCdmVersion returned empty string");
    }

    #[test]
    fn static_darwin_mutex_and_rwlock_init_is_race_free() {
        use std::sync::{Arc, Barrier};
        for _ in 0..32 {
            let mut m = Box::new([0u64; 8]);
            m[0] = MUTEX_SIG_INIT;
            let m_ptr = m.as_mut_ptr() as usize;
            let counter = Arc::new(std::cell::UnsafeCell::new(0usize));
            struct SendCounter(Arc<std::cell::UnsafeCell<usize>>);
            unsafe impl Send for SendCounter {}
            unsafe impl Sync for SendCounter {}
            let sc = Arc::new(SendCounter(counter));
            let bar = Arc::new(Barrier::new(8));
            let mut threads = Vec::new();
            for _ in 0..8 {
                let b = bar.clone();
                let c = sc.clone();
                threads.push(std::thread::spawn(move || {
                    b.wait();
                    for _ in 0..200 {
                        assert_eq!(mac_mutex_lock(m_ptr as *mut c_void), 0);
                        unsafe {
                            let p = c.0.get();
                            let v = *p;
                            *p = v + 1;
                        }
                        assert_eq!(mac_mutex_unlock(m_ptr as *mut c_void), 0);
                    }
                }));
            }
            for t in threads {
                t.join().unwrap();
            }
            assert_eq!(unsafe { *sc.0.get() }, 1600);
            assert_eq!(mac_mutex_destroy(m_ptr as *mut c_void), 0);
        }
        let mut rw = [0u64; 25];
        rw[0] = RWLOCK_SIG_INIT;
        unsafe { fix_rwlock(rw.as_mut_ptr() as *mut c_void) };
        assert_eq!(rw[0], 0);
    }
}
