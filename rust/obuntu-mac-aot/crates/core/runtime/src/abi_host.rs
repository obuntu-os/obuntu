//! Unified modular Apple ABI symbol table aggregating all thin Linux-native ABI & bridge crates,
//! plus direct native binding to ABI-compatible host Linux libraries (`libc++.so.1`, `libc++abi.so.1`,
//! `libz.so.1`, `libbz2.so.1.0`, `liblzma.so.5`, `libsqlite3.so.0`, `libxml2.so.16`, `libGL.so.1`,
//! `libEGL.so.1`, `libm.so.6`, and ABI-safe `libc.so.6` functions).

use std::collections::HashMap;
use std::ffi::{c_char, c_int, c_void, CString};
use std::sync::{Mutex, OnceLock};

extern "C" {
    fn dlopen(filename: *const c_char, flags: c_int) -> *mut c_void;
    fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
}

static UNIFIED_SYMS: OnceLock<HashMap<&'static str, usize>> = OnceLock::new();
static REVERSE_SYMS: OnceLock<HashMap<usize, &'static str>> = OnceLock::new();
static HOST_LIBS: OnceLock<Vec<usize>> = OnceLock::new();
static DYNAMIC_CACHE: OnceLock<Mutex<HashMap<String, Option<usize>>>> = OnceLock::new();

/// Darwin functions whose struct/flag/handle ABI differs from Linux glibc and MUST NEVER
/// bypass `obuntu-abi-darwin` via raw `dlsym(libc.so.6)`.
const DARWIN_INCOMPATIBLE_LIBC: &[&str] = &[
    "stat", "fstat", "lstat", "stat64", "fstat64", "lstat64", "fstatat", "statfs", "fstatfs",
    "open", "openat", "fcntl", "ioctl", "mmap",
    "fopen", "fdopen", "freopen", "fclose", "fread", "fwrite", "fgets", "fputs", "fgetc", "fputc",
    "getc", "putc", "ungetc", "fflush", "fseek", "ftell", "fseeko", "ftello", "feof", "ferror",
    "clearerr", "rewind", "fileno", "fprintf", "vfprintf", "fscanf", "vfscanf", "setvbuf", "setbuf",
    "flockfile", "funlockfile", "ftrylockfile", "getc_unlocked", "putc_unlocked",
    "pthread_once", "pthread_mutex_init", "pthread_mutex_lock", "pthread_mutex_trylock",
    "pthread_mutex_unlock", "pthread_mutex_destroy", "pthread_cond_init", "pthread_cond_wait",
    "pthread_cond_timedwait", "pthread_cond_signal", "pthread_cond_broadcast", "pthread_cond_destroy",
    "pthread_rwlock_init", "pthread_rwlock_rdlock", "pthread_rwlock_wrlock", "pthread_rwlock_unlock",
    "pthread_rwlock_destroy", "pthread_setname_np", "pthread_key_create", "pthread_key_delete",
    "pthread_getspecific", "pthread_setspecific", "pthread_create", "posix_spawnattr_setflags",
    "posix_spawn", "posix_spawnp", "posix_spawn_file_actions_init", "posix_spawn_file_actions_destroy",
    "posix_spawn_file_actions_adddup2", "posix_spawn_file_actions_addclose", "posix_spawn_file_actions_addopen",
    "posix_spawn_file_actions_addchdir_np", "posix_spawn_file_actions_addfchdir_np",
    "posix_spawnattr_init", "posix_spawnattr_destroy", "posix_spawnattr_getflags",
    "posix_spawnattr_setsigmask", "posix_spawnattr_getsigmask", "posix_spawnattr_setsigdefault",
    "posix_spawnattr_getsigdefault", "posix_spawnattr_setpgroup", "posix_spawnattr_getpgroup",
    "fstatat", "statvfs", "fstatvfs", "statfs", "fstatfs", "confstr",
    "opendir", "readdir", "readdir_r", "closedir", "scandir",
    "sigaction", "sigprocmask", "pthread_sigmask", "signal", "sigwait", "sigsetjmp", "siglongjmp",
    "dlopen", "dlsym", "dlclose", "dladdr", "dlerror", "sysctl", "sysctlbyname", "uname", "clock_gettime",
    "socket", "socketpair", "bind", "connect", "accept", "getsockname", "getpeername", "getsockopt", "setsockopt",
];

fn host_libs() -> &'static [usize] {
    HOST_LIBS.get_or_init(|| {
        const LIB_NAMES: &[&[u8]] = &[
            b"libc++.so.1\0",
            b"libc++abi.so.1\0",
            b"libz.so.1\0",
            b"libbz2.so.1.0\0",
            b"liblzma.so.5\0",
            b"libsqlite3.so.0\0",
            b"libxml2.so.16\0",
            b"libcurl.so.4\0",
            b"libssl.so.3\0",
            b"libcrypto.so.3\0",
            b"libexpat.so.1\0",
            b"libGL.so.1\0",
            b"libEGL.so.1\0",
            b"libopenal.so.1\0",
            b"libcups.so.2\0",
            b"libm.so.6\0",
            b"libc.so.6\0",
        ];
        let mut handles = Vec::new();
        for &name in LIB_NAMES {
            let h = unsafe { dlopen(name.as_ptr() as *const c_char, 0x101) }; // RTLD_LAZY | RTLD_GLOBAL
            if !h.is_null() {
                handles.push(h as usize);
            }
        }
        if let Some(major) = icu_major() {
            for lib in ["libicuuc", "libicui18n"] {
                let Ok(name) = CString::new(format!("{lib}.so.{major}")) else { continue };
                let h = unsafe { dlopen(name.as_ptr(), 0x101) };
                if !h.is_null() {
                    handles.push(h as usize);
                }
            }
        }
        handles
    })
}

/// Build or fetch the process-wide modular ABI symbol table.
pub fn symbol_table() -> &'static HashMap<&'static str, usize> {
    UNIFIED_SYMS.get_or_init(|| {
        let mut syms = HashMap::with_capacity(1024);
        let (cf_base, cf_ext) = obuntu_abi_darwin::sysctl::cf_isa_addrs();
        obuntu_abi_objc::runtime::register_cf_isa(cf_base, cf_ext);
        obuntu_abi_objc::runtime::register_cf_const_str_isa(
            obuntu_abi_darwin::cf_extra::cf_const_string_isa_addr(),
        );
        obuntu_abi_darwin::register_symbols(&mut syms);
        obuntu_abi_objc::register_symbols(&mut syms);
        obuntu_abi_foundation::register_symbols(&mut syms);
        obuntu_abi_swift::register_symbols(&mut syms);
        obuntu_abi_accelerate::register_symbols(&mut syms);
        obuntu_bridge_wayland::register_symbols(&mut syms);
        obuntu_bridge_cg::register_symbols(&mut syms);
        obuntu_bridge_appkit::register_symbols(&mut syms);
        obuntu_bridge_gpu::register_symbols(&mut syms);
        obuntu_bridge_audio::register_symbols(&mut syms);
        obuntu_bridge_media::register_symbols(&mut syms);
        obuntu_bridge_webkit::register_symbols(&mut syms);
        obuntu_bridge_security::register_symbols(&mut syms);
        obuntu_bridge_desktop::register_symbols(&mut syms);
        obuntu_bridge_hid::register_symbols(&mut syms);
        obuntu_bridge_coreimage::register_symbols(&mut syms);
        obuntu_bridge_nearby::register_symbols(&mut syms);
        obuntu_bridge_print::register_symbols(&mut syms);
        obuntu_bridge_swiftui::register_symbols(&mut syms);
        syms.insert("__NSGetExecutablePath", crate::linker::dyld_ns_get_executable_path as *const () as usize);
        syms.insert("__NSGetMachExecuteHeader", crate::linker::dyld_ns_get_mach_execute_header as *const () as usize);
        syms.insert("__dyld_is_objc_constant", crate::linker::dyld_is_objc_constant as *const () as usize);
        syms.insert("_objc_addLoadImageFunc", crate::linker::objc_add_load_image_func as *const () as usize);
        syms.insert("__dyld_image_count", crate::linker::dyld_image_count as *const () as usize);
        syms.insert("__dyld_get_image_name", crate::linker::dyld_get_image_name as *const () as usize);
        syms.insert("__dyld_get_image_header", crate::linker::dyld_get_image_header as *const () as usize);
        syms.insert("__dyld_get_image_vmaddr_slide", crate::linker::dyld_get_image_vmaddr_slide as *const () as usize);
        syms.insert("__dyld_register_func_for_add_image", crate::linker::dyld_register_func_for_add_image as *const () as usize);
        syms.insert("__dyld_register_func_for_remove_image", crate::linker::dyld_register_func_for_remove_image as *const () as usize);
        syms.insert("_dlopen", darwin_dlopen as *const () as usize);
        syms.insert("_dlsym", darwin_dlsym as *const () as usize);
        syms.insert("_CFBundleGetFunctionPointerForName", function_in_bundle as *const () as usize);
        syms.insert("_CFBundleGetDataPointerForName", function_in_bundle as *const () as usize);
        syms.insert("_dlclose", darwin_dlclose as *const () as usize);
        syms.insert("_dladdr", darwin_dladdr as *const () as usize);
        obuntu_abi_darwin::cf_fd::set_symbol_finder(|name| CString::new(name).map_or(0, |n| darwin_dlsym_inner(DARWIN_DL_MAIN_HANDLE as *mut c_void, n.as_ptr()) as usize));
        syms.insert("_dlerror", darwin_dlerror as *const () as usize);
        syms.insert(
            "_$s6AppKit17NSApplicationMainys5Int32VAD_SpySpys4Int8VGSgGtF",
            obuntu_bridge_appkit::app::ns_application_main as *const () as usize,
        );
        syms.insert(
            "_$ss11CommandLineO4argcs5Int32VvgZ",
            crate::linker::swift_command_line_argc as *const () as usize,
        );
        syms.insert(
            "_$ss11CommandLineO10unsafeArgvSpySpys4Int8VGSgGvgZ",
            crate::linker::swift_command_line_unsafe_argv as *const () as usize,
        );
        if std::env::var_os("OBUNTU_MAC_TRACE_EXCEPTIONS").is_some() {
            syms.insert("___cxa_throw", traced_cxa_throw as *const () as usize);
        }
        syms
    })
}

/// Reverse lookup from a host ABI function/global address back to its Darwin symbol name.
pub fn symbol_name_for_addr(addr: usize) -> Option<&'static str> {
    if addr == 0 {
        return None;
    }
    let rev = REVERSE_SYMS.get_or_init(|| {
        let mut m = HashMap::with_capacity(symbol_table().len());
        for (&name, &a) in symbol_table() {
            m.entry(a).or_insert(name);
        }
        m
    });
    rev.get(&addr).copied()
}

/// Major version of the host's ICU (`libicuuc.so.<major>`), found by probing the loader.
fn icu_major() -> Option<u32> {
    static MAJOR: OnceLock<Option<u32>> = OnceLock::new();
    *MAJOR.get_or_init(|| {
        (60..=120).rev().find(|m| {
            let Ok(name) = CString::new(format!("libicuuc.so.{m}")) else { return false };
            let h = unsafe { dlopen(name.as_ptr(), 0x101) };
            !h.is_null()
        })
    })
}

/// ICU C API names (`u_charDirection`, `ucol_open`, `ubrk_next`, ...). Linux ICU exports them
/// with a version suffix (`u_charDirection_78`), Apple's libicucore without one.
fn is_icu_c_api(name: &str) -> bool {
    let Some((prefix, rest)) = name.split_once('_') else { return false };
    !rest.is_empty()
        && prefix.starts_with('u')
        && prefix.len() <= 9
        && prefix.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
}

/// Allocator entry points resolved in the global scope (`RTLD_DEFAULT`) instead of libc's handle.
const INTERPOSABLE_ALLOCATOR: &[&str] = &[
    "malloc", "calloc", "realloc", "free", "reallocf", "valloc", "aligned_alloc", "posix_memalign",
    "malloc_usable_size", "strdup", "strndup",
];

fn resolve_via_host_so(darwin_base: &str) -> Option<usize> {
    // Mach-O C/C++ symbols carry one extra leading underscore compared to Linux ELF.
    let linux_name = darwin_base.strip_prefix('_').unwrap_or(darwin_base);
    if linux_name.is_empty() || linux_name.starts_with("$s") || linux_name.starts_with("OBJC_") {
        return None;
    }
    if DARWIN_INCOMPATIBLE_LIBC.contains(&linux_name) {
        return None;
    }
    let lookup = |name: &str| -> Option<usize> {
        let cname = CString::new(name).ok()?;
        if INTERPOSABLE_ALLOCATOR.contains(&name) {
            // The process-global definition, so an LD_PRELOAD allocator (jemalloc, mimalloc,
            // sanitizers) serves guest and host frees alike.
            let p = unsafe { dlsym(std::ptr::null_mut::<c_void>(), cname.as_ptr()) };
            if !p.is_null() {
                return Some(p as usize);
            }
        }
        host_libs().iter().find_map(|&h| {
            let p = unsafe { dlsym(h as *mut c_void, cname.as_ptr()) };
            (!p.is_null()).then_some(p as usize)
        })
    };
    lookup(linux_name).or_else(|| {
        let major = icu_major().filter(|_| is_icu_c_api(linux_name))?;
        lookup(&format!("{linux_name}_{major}"))
    }).or_else(|| linux_name.strip_prefix("gl").filter(|n| n.starts_with(|c: char| c.is_ascii_uppercase())).and_then(|_| obuntu_bridge_appkit::opengl::function(linux_name))).or_else(|| crate::terminal::find(linux_name))
}

/// Resolve an imported Mach-O symbol name across:
/// 1. Our modular Darwin/ObjC/Foundation/Swift/Bridge ABI crates (priority #1)
/// 2. Live Objective-C class registry (`_OBJC_CLASS_$_*` / `_OBJC_METACLASS_$_*`)
/// 3. Direct host Linux native libraries (`libc++.so.1`, `libc++abi.so.1`, `libz`, `libsqlite3`, `libGL`, `libm`, safe `libc`)
pub fn resolve_symbol(raw: &str) -> Option<usize> {
    if crate::arm64_nest::any_image() {
        if let Some(f) = crate::arm64_unwind::symbol(raw).or_else(|| crate::arm64_jit::symbol(raw)).or_else(|| crate::arm64_cxx::symbol(raw)).or_else(|| obuntu_abi_darwin::fenv::arm64_symbol(raw)) {
            return Some(f);
        }
    }
    let table = symbol_table();
    if let Some(&addr) = table.get(raw) {
        return Some(addr);
    }
    if let Some(addr) = obuntu_bridge_swiftui::resolve_dynamic_symbol(raw) {
        return Some(addr);
    }
    // Strip Darwin versioned suffixes like `_open$NOCANCEL`, `_stat$INODE64`, `_fopen$DARWIN_EXTSN`
    let base = raw.split_once('$').map(|(b, _)| b).unwrap_or(raw);
    if base != raw {
        if let Some(&addr) = table.get(base) {
            return Some(addr);
        }
    }
    // Not from `__exit` to `_exit`: those are C's `_exit` and `exit`.
    if let Some(stripped) = base.strip_prefix('_').filter(|s| !s.starts_with('_')) {
        if let Some(&addr) = table.get(stripped) {
            return Some(addr);
        }
    }

    // Objective-C exception type infos for runtime-provided classes (`@catch (NSException *e)`)
    if let Some(cls_name) = raw.strip_prefix("_OBJC_EHTYPE_$_") {
        return Some(obuntu_abi_objc::exceptions::ehtype_for(Some(cls_name)));
    }
    if raw == "_OBJC_EHTYPE_id" {
        return Some(obuntu_abi_objc::exceptions::ehtype_for(None));
    }

    // Check live ObjC class registry for dynamically registered classes
    if let Some(cls_name) = raw.strip_prefix("_OBJC_CLASS_$_") {
        if let Ok(cname) = CString::new(cls_name) {
            let cls = obuntu_abi_objc::runtime::objc_getClass(cname.as_ptr());
            if !cls.is_null() {
                return Some(cls as usize);
            }
        }
    }
    if let Some(cls_name) = raw.strip_prefix("_OBJC_METACLASS_$_") {
        if let Ok(cname) = CString::new(cls_name) {
            let meta = obuntu_abi_objc::runtime::objc_getMetaClass(cname.as_ptr());
            if !meta.is_null() {
                return Some(meta as usize);
            }
        }
    }

    // Swift type and protocol descriptors of frameworks this runtime does not implement as
    // code still name their types: bind them to descriptors that carry that name, so type
    // names referring to them resolve to whatever metadata the runtime has for the type.
    if raw.starts_with("_$s") {
        return obuntu_bridge_swiftui::resolve_symbol(raw)
            .or_else(|| obuntu_abi_swift::metadata::named_descriptor_for_symbol(raw));
    }

    let cache = DYNAMIC_CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Some(&cached) = cache.lock().unwrap().get(base) {
        return cached;
    }
    let resolved = resolve_via_host_so(base).or_else(|| if is_called(raw) { None } else { crate::constants::known(base.strip_prefix('_').unwrap_or(base)).or_else(|| synthesize_apple_const_nsstring(base)) });
    cache.lock().unwrap().insert(base.to_owned(), resolved);
    resolved
}

/// What the programs loaded so far call as functions, by their own tables of calls.
fn called() -> &'static Mutex<std::collections::HashSet<String>> {
    static CALLED: OnceLock<Mutex<std::collections::HashSet<String>>> = OnceLock::new();
    CALLED.get_or_init(Default::default)
}

/// Tells the resolver which imports a program calls: one nobody implements is missing then,
/// however much its name looks like a constant's.
pub fn note_called<'a>(names: impl Iterator<Item = &'a str>) {
    let mut all = called().lock().unwrap();
    let mut cache = DYNAMIC_CACHE.get_or_init(|| Mutex::new(HashMap::new())).lock().unwrap();
    for n in names {
        if !all.contains(n) {
            all.insert(n.to_owned());
            cache.remove(n);
        }
    }
}

fn is_called(raw: &str) -> bool {
    called().lock().unwrap().contains(raw)
}

/// Whether the only thing known of a constant is its name.
pub fn is_guessed(raw: &str) -> bool {
    resolve_symbol(raw).is_some_and(|a| guessed().lock().unwrap().contains(&a))
}

fn guessed() -> &'static Mutex<std::collections::HashSet<usize>> {
    static GUESSED: OnceLock<Mutex<std::collections::HashSet<usize>>> = OnceLock::new();
    GUESSED.get_or_init(Default::default)
}

/// Synthesize a real static `NSString*` global cell for standard Apple SDK string constant symbols
/// (`NS*Notification`, `NS*Key`, `NS*Mode`, `AV*Key`, `kCF*`, `kCG*`, `kSec*`, `kUT*`, etc.) so
/// indirect GOT dereferences (`mov (%rax), %rdx`) always yield a valid, immutable `NSString`.
fn synthesize_apple_const_nsstring(raw: &str) -> Option<usize> {
    let name = raw.strip_prefix('_')?;
    let is_const_str = (name.starts_with("NS")
        && (name.ends_with("Notification")
            || name.ends_with("Key")
            || name.ends_with("Mode")
            || name.ends_with("Domain")
            || name.ends_with("Name")
            || name.ends_with("Type")
            || name.ends_with("Role")
            || name.ends_with("Subrole")
            || name.ends_with("Attribute")
            || name.ends_with("AttributeName")
            || name.ends_with("Exception")
            || name.ends_with("Pboard")
            || name.ends_with("PboardType")
            || name.ends_with("Option")
            || name.ends_with("Code")
            || name.ends_with("Identifier")
            || name.ends_with("Factor")
            || name.starts_with("NSAppearanceName")
            || name.starts_with("NSPasteboardType")
            || name.starts_with("NSPasteboardName")
            || name.starts_with("NSImageName")
            || name.starts_with("NSFontTextStyle")
            || name.starts_with("NSLocale")
            || name.starts_with("NSFile")
            || name.starts_with("NSProgress")
            || name.starts_with("NSRunLoop")
            || name.starts_with("NSDefaultRunLoop")
            || name.starts_with("NSAccessibility")
            || name.starts_with("NSColorSpace")
            || name.starts_with("NSDevice")
            || name.starts_with("NSPrint")
            || name.starts_with("NSURL")))
        || (name.starts_with("AX") && (name.ends_with("Notification") || name.ends_with("Attribute") || name.ends_with("Key")))
        || name.starts_with("MPMediaItemProperty")
        || name.starts_with("MPNowPlayingInfoProperty")
        || (name.starts_with("CB") && name.ends_with("Key"))
        || name.starts_with("ASAuthorization")
        || name.starts_with("ASWebAuthentication")
        || name.starts_with("CSSearchableItem")
        || name.starts_with("UNNotification")
        || name.starts_with("SCStreamFrameInfo")
        || name.starts_with("UTType")
        || (name.starts_with("AV")
            && (name.ends_with("Notification")
                || name.ends_with("Key")
                || name.starts_with("AVFileType")
                || name.starts_with("AVMediaType")
                || name.starts_with("AVVideo")
                || name.starts_with("AVAudio")))
        || (name.starts_with("kCF")
            || name.starts_with("kCG")
            || name.starts_with("kCT")
            || name.starts_with("kCV")
            || name.starts_with("kCM")
            || name.starts_with("kSC")
            || name.starts_with("kLS")
            || name.starts_with("kMD")
            || name.starts_with("kMA")
            || name.starts_with("kMIDI")
            || name.starts_with("kSec")
            || name.starts_with("kUT")
            || name.starts_with("kCA"))
            && !name.contains("Allocator")
            && !name.contains("CallBacks");
    let is_explicit_k_const = (name.starts_with('k')
        && name.as_bytes().get(1).is_some_and(|b| b.is_ascii_uppercase()))
        || name.ends_with("Notification")
        || name.ends_with("AttributeName")
        || name.ends_with("PboardType");
    let is_fn_like = !is_explicit_k_const
        && (matches!(
            name,
            "NSUserName"
                | "NSFullUserName"
                | "NSHomeDirectory"
                | "NSHomeDirectoryForUser"
                | "NSTemporaryDirectory"
                | "NSOpenStepRootDirectory"
                | "NSGetSizeAndAlignment"
                | "NSPageSize"
                | "NSLogPageSize"
                | "NSRoundUpToMultipleOfPageSize"
                | "NSRoundDownToMultipleOfPageSize"
                | "NSRealMemoryAvailable"
                | "NSAllocateMemoryPages"
                | "NSDeallocateMemoryPages"
        ) || name.contains("Create")
            || name.contains("Copy")
            || name.contains("Post")
            || name.contains("Register")
            || name.contains("Unregister")
            || name.contains("Unignored")
            || name.contains("FromString")
            || name.contains("StringFrom")
            || name.contains("Equal")
            || name.contains("Intersects"));
    if !is_const_str || is_fn_like {
        return None;
    }
    let ns = obuntu_abi_foundation::strings::nsstring_from_str(name) as usize;
    let cell: &'static usize = Box::leak(Box::new(ns));
    let cell_addr = (cell as *const usize) as usize;
    guessed().lock().unwrap().insert(cell_addr);
    crate::diag::tag_address(cell_addr, format!("synthesized_const_nsstring_cell:{name}"));
    crate::diag::tag_address(ns, format!("synthesized_const_nsstring:{name}"));
    Some(cell_addr)
}

// --- Darwin dyld `dlopen`/`dlsym`/`dlclose`/`dladdr`/`dlerror` ---

const DARWIN_DL_MAIN_HANDLE: usize = 0x4f42_444c_0000_0001;

pub extern "C" fn darwin_dlopen(path: *const c_char, mode: c_int) -> *mut c_void {
    let r = darwin_dlopen_inner(path, mode);
    if std::env::var_os("OBUNTU_MAC_TRACE_DLSYM").is_some() {
        let name = if path.is_null() { "(null)".into() } else { unsafe { std::ffi::CStr::from_ptr(path).to_string_lossy() } };
        eprintln!("[dlopen] {name} -> {r:p}");
    }
    r
}

/// macOS system libraries under `/usr/lib` that the runtime implements; their symbols
/// resolve through the process-wide table.
const SYSTEM_DYLIBS: &[&str] = &[
    "libSystem", "libc++", "libc++abi", "libobjc", "libz", "libbz2", "libiconv", "libcharset", "libxml2",
    "libxslt", "libsqlite3", "libcompression", "libresolv", "libncurses", "libedit", "libcurl", "libbsm",
    "libutil", "libdl", "libm", "libpthread", "libc.", "libicucore", "libarchive", "liblzma", "libexpat",
    "libffi", "libnetwork", "libMobileGestalt", "libsandbox", "libswift", "libcups", "libpam",
    "libapple_nghttp2", "libboringssl", "libcoretls", "libDiagnosticMessagesClient", "libenergytrace",
];

fn is_system_library(path: &str) -> bool {
    if path.starts_with("/System/Library/Frameworks/") || path.starts_with("/System/Library/PrivateFrameworks/") {
        return true;
    }
    let name = path.strip_prefix("/usr/lib/").or_else(|| path.strip_prefix("/usr/lib/swift/"));
    name.is_some_and(|n| SYSTEM_DYLIBS.iter().any(|p| n.starts_with(p)))
}

fn set_dlerror(msg: String) {
    if let Ok(c) = std::ffi::CString::new(msg) {
        DLERROR.with(|e| *e.borrow_mut() = Some(c));
    }
}

thread_local! {
    static DLERROR: std::cell::RefCell<Option<std::ffi::CString>> = const { std::cell::RefCell::new(None) };
}

fn darwin_dlopen_inner(path: *const c_char, mode: c_int) -> *mut c_void {
    if path.is_null() {
        return DARWIN_DL_MAIN_HANDLE as *mut c_void;
    }
    let s = unsafe { std::ffi::CStr::from_ptr(path).to_string_lossy() };
    if is_system_library(&s) {
        return DARWIN_DL_MAIN_HANDLE as *mut c_void;
    }
    let p = std::path::Path::new(s.as_ref());
    const ONLY_IF_LOADED: c_int = 0x10;
    if mode & ONLY_IF_LOADED != 0 && !crate::linker::is_loaded(p) {
        set_dlerror(format!("dlopen({s}, {mode}): image not already loaded"));
        return std::ptr::null_mut();
    }
    if p.is_file() {
        if let Some(handle) = crate::linker::dlopen_macho_image(p) {
            return handle as *mut c_void;
        }
        set_dlerror(format!("dlopen({s}, {mode}): not a loadable Mach-O image"));
        return std::ptr::null_mut();
    }
    // A bare `libfoo.dylib` searches the same places dyld does for a leaf name: the
    // main executable's directory and its Frameworks folder.
    if !s.contains('/') {
        if let Some(main) = crate::linker::main_executable_dir() {
            for dir in [main.clone(), main.join("../Frameworks")] {
                let cand = dir.join(s.as_ref());
                if cand.is_file() {
                    if let Some(handle) = crate::linker::dlopen_macho_image(&cand) {
                        return handle as *mut c_void;
                    }
                }
            }
        }
    }
    set_dlerror(format!("dlopen({s}, {mode}): image not found"));
    std::ptr::null_mut()
}

/// A function or variable by its name, wherever it is.
extern "C" fn function_in_bundle(_bundle: *const c_void, name: *const c_void) -> *mut c_void {
    let name = obuntu_abi_darwin::cf_extra::cf_string_to_rust(name).and_then(|n| CString::new(n).ok());
    name.map_or(std::ptr::null_mut(), |n| darwin_dlsym(DARWIN_DL_MAIN_HANDLE as *mut c_void, n.as_ptr()))
}
/// `dlsym`; `OBUNTU_MAC_TRACE_DLSYM` logs every lookup and its result.
pub extern "C-unwind" fn darwin_dlsym(handle: *mut c_void, sym: *const c_char) -> *mut c_void {
    let r = darwin_dlsym_inner(handle, sym);
    if std::env::var_os("OBUNTU_MAC_TRACE_DLSYM").is_some() && !sym.is_null() {
        let name = unsafe { std::ffi::CStr::from_ptr(sym).to_string_lossy() };
        eprintln!("[dlsym] {handle:p} {name} -> {r:p}");
    }
    r
}

fn darwin_dlsym_inner(handle: *mut c_void, sym: *const c_char) -> *mut c_void {
    if sym.is_null() {
        return std::ptr::null_mut();
    }
    let name = unsafe { std::ffi::CStr::from_ptr(sym).to_string_lossy() };
    let h = handle as usize;
    // Darwin `RTLD_NEXT` ((void*)-1): skip guest interposer exports and resolve directly from host ABI/.so!
    if h == usize::MAX {
        let prefixed = format!("_{name}");
        if let Some(addr) = resolve_symbol(&prefixed).or_else(|| resolve_symbol(&name)) {
            return addr as *mut c_void;
        }
        return std::ptr::null_mut();
    }
    if let Some(addr) = crate::linker::dlsym_macho_handle(h, &name) {
        return addr as *mut c_void;
    }
    let prefixed = format!("_{name}");
    if let Some(addr) = resolve_symbol(&prefixed).or_else(|| resolve_symbol(&name)) {
        return addr as *mut c_void;
    }
    // Every handle is one of `darwin_dlopen`'s, none of which mean anything to the host.
    set_dlerror(format!("dlsym({handle:p}, {name}): symbol not found"));
    std::ptr::null_mut()
}

pub extern "C" fn darwin_dlclose(_handle: *mut c_void) -> c_int {
    0
}

#[repr(C)]
pub struct DarwinDlInfo {
    pub dli_fname: *const c_char,
    pub dli_fbase: *mut c_void,
    pub dli_sname: *const c_char,
    pub dli_saddr: *mut c_void,
}

#[repr(C)]
pub(crate) struct HostDlInfo {
    fname: *const c_char,
    fbase: *mut c_void,
    pub(crate) sname: *const c_char,
    pub(crate) saddr: *mut c_void,
}
impl HostDlInfo {
    /// What a system library has at an address.
    pub(crate) fn at(addr: *const c_void) -> Option<HostDlInfo> {
        extern "C" {
            #[link_name = "dladdr"]
            fn host_dladdr(addr: *const c_void, info: *mut HostDlInfo) -> c_int;
        }
        let mut h = HostDlInfo { fname: std::ptr::null(), fbase: std::ptr::null_mut(), sname: std::ptr::null(), saddr: std::ptr::null_mut() };
        (unsafe { host_dladdr(addr, &mut h) } != 0).then_some(h)
    }
}

/// `dladdr`: guest code reports its Mach-O image; addresses in the runtime itself (the
/// libSystem/framework implementations) report the system library they stand in for.
pub extern "C" fn darwin_dladdr(addr: *const c_void, info: *mut DarwinDlInfo) -> c_int {
    if addr.is_null() || info.is_null() {
        return 0;
    }
    if let Some((fname, base, sname, saddr)) = crate::linker::guest_dladdr(addr as usize) {
        unsafe {
            (*info).dli_fname = fname;
            (*info).dli_fbase = base as *mut c_void;
            (*info).dli_sname = sname;
            (*info).dli_saddr = saddr as *mut c_void;
        }
        return 1;
    }
    let Some(h) = HostDlInfo::at(addr) else { return 0 };
    unsafe {
        (*info).dli_fname = b"/usr/lib/libSystem.B.dylib\0".as_ptr() as *const c_char;
        (*info).dli_fbase = h.fbase;
        (*info).dli_sname = h.sname;
        (*info).dli_saddr = h.saddr;
    }
    1
}

/// `dlerror`: the last failure on this thread, cleared once read.
pub extern "C" fn darwin_dlerror() -> *const c_char {
    static KEEP: std::sync::Mutex<Vec<std::ffi::CString>> = std::sync::Mutex::new(Vec::new());
    match DLERROR.with(|e| e.borrow_mut().take()) {
        Some(c) => {
            let p = c.as_ptr();
            let mut k = KEEP.lock().unwrap();
            if k.len() > 16 {
                k.remove(0);
            }
            k.push(c);
            p
        }
        None => std::ptr::null(),
    }
}

pub extern "C" fn traced_cxa_throw(exc: *mut c_void, tinfo: *mut c_void, dtor: *mut c_void) -> ! {
    let mut rbp: u64;
    unsafe { std::arch::asm!("mov {}, rbp", out(reg) rbp, options(nomem, nostack)); }
    let tname = if !tinfo.is_null() {
        let p = unsafe { *((tinfo as usize + 8) as *const *const c_char) };
        if !p.is_null() { unsafe { std::ffi::CStr::from_ptr(p).to_string_lossy().into_owned() } } else { "?".into() }
    } else {
        "?".into()
    };
    crate::linker::dump_guest_frames(&format!("__cxa_throw({tname})"), rbp);
    if tname.contains("system_error") && !exc.is_null() {
        // libc++ std::system_error: { vptr, __libcpp_refstring (char*), error_code { int, category* } }
        let what = unsafe { *((exc as usize + 8) as *const *const c_char) };
        let code = unsafe { *((exc as usize + 16) as *const i32) };
        let msg = if what.is_null() { String::new() } else { unsafe { std::ffi::CStr::from_ptr(what) }.to_string_lossy().into_owned() };
        eprintln!("[obuntu-mac-aot]   system_error code={code}: {msg}");
    }
    extern "C" {
        fn backtrace(buf: *mut *mut c_void, size: c_int) -> c_int;
    }
    let mut frames = [std::ptr::null_mut::<c_void>(); 24];
    let n = unsafe { backtrace(frames.as_mut_ptr(), frames.len() as c_int) };
    for (i, pc) in frames.iter().take(n.max(0) as usize).enumerate() {
        eprintln!("[obuntu-mac-aot]   #{i} {}", crate::linker::describe_pc(*pc as u64));
    }
    let real = resolve_via_host_so("___cxa_throw").expect("host __cxa_throw");
    let f: extern "C" fn(*mut c_void, *mut c_void, *mut c_void) -> ! = unsafe { std::mem::transmute(real) };
    f(exc, tinfo, dtor)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn icu_and_cups_resolve_to_working_host_functions() {
        assert!(is_icu_c_api("u_charDirection") && is_icu_c_api("ucol_open") && is_icu_c_api("ubrk_next"));
        assert!(!is_icu_c_api("uname") && !is_icu_c_api("strlen") && !is_icu_c_api("u_"));
        if icu_major().is_some() {
            let dir = resolve_symbol("_u_charDirection").expect("ICU u_charDirection");
            let f: extern "C" fn(i32) -> i32 = unsafe { std::mem::transmute(dir) };
            assert_eq!(f('A' as i32), 0, "U_LEFT_TO_RIGHT");
            assert_eq!(f(0x05D0), 1, "U_RIGHT_TO_LEFT (Hebrew alef)");
        }
        if let Some(server) = resolve_symbol("_cupsServer") {
            let f: extern "C" fn() -> *const c_char = unsafe { std::mem::transmute(server) };
            assert!(!f().is_null());
        }
    }
}

#[cfg(test)]
mod dlsym_tests {
    use super::*;

    #[test]
    fn a_function_nobody_has_is_missing_however_it_is_spelled() {
        assert!(resolve_symbol("_NSFileObuntuTestCode").is_some() && is_guessed("_NSFileObuntuTestCode"));
        note_called(["_NSFileObuntuTestCode"].into_iter());
        assert!(resolve_symbol("_NSFileObuntuTestCode").is_none());
    }

    #[test]
    fn a_symbol_nobody_has_is_not_found_whatever_the_handle() {
        let not_a_host_handle = [0xfcf7_d805_b40c_e8b3u64; 64];
        for handle in [0, DARWIN_DL_MAIN_HANDLE, usize::MAX - 1, not_a_host_handle.as_ptr() as usize] {
            assert!(darwin_dlsym(handle as *mut c_void, c"obuntu_no_such_symbol".as_ptr()).is_null());
        }
    }
}
