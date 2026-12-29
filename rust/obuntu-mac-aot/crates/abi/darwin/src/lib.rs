//! Thin Darwin/XNU kernel & `libSystem.B.dylib` ABI library for Obuntu Mac AOT.

pub mod apple_events;
pub mod bridging;
pub mod cf;
pub mod cf_extra;
pub mod cf_fd;
pub mod dir_sig;
pub mod block_calls;
pub mod commpage;
mod mach_threads;
pub mod compression;
pub mod copyfile;
pub mod counted;
pub mod fast;
pub mod fenv;
pub mod threads;
pub mod tidy;
pub mod disks;
pub mod marks;
pub mod message_port;
pub mod oslog;
pub mod pcsc;
pub mod power;
pub mod programs;
mod terminals;
pub mod fs_events;
pub mod notify;
pub mod signals;
pub mod xpc;
pub mod xar;
pub mod darwin_misc;
pub mod gs_tls;
pub mod guest_call;
pub mod io_ax;
mod io_policy;
mod system_more;
pub mod kqueue;
pub mod libc_differs;
pub mod libc_extra;
pub mod sigset_jmp;
pub mod dispatch_io;
pub mod pwd;
pub mod queues;
pub mod network_path;
pub mod exception_ports;
pub mod task_ports;
pub mod libkern_atomic;
pub mod locale;
pub mod mach_ipc;
pub mod mach_ipc_broker;
pub mod mach_sys;
pub mod os_identity;
pub mod posix;
pub mod pthread_sync;
pub mod resolv;
pub mod cf_mach_port;
pub mod runloop;
pub(crate) mod runloop_items;
pub mod socket;
pub mod stdio;
pub mod stdio_ext;
pub mod sync;
pub mod sysconfig;
pub mod sysctl;
pub mod sysctl_db;
pub mod sysctl_route;
pub mod work_blocks;
pub mod xnu_syscall;

use std::collections::HashMap;
use std::ffi::{c_char, c_int, c_void};

extern "C" {
    fn malloc(size: usize) -> *mut c_void;
    fn calloc(nmemb: usize, size: usize) -> *mut c_void;
    fn memcpy(dst: *mut c_void, src: *const c_void, n: usize) -> *mut c_void;
    fn memmove(dst: *mut c_void, src: *const c_void, n: usize) -> *mut c_void;
    fn memset(dst: *mut c_void, c: c_int, n: usize) -> *mut c_void;
    fn memcmp(a: *const c_void, b: *const c_void, n: usize) -> c_int;
    fn strlen(s: *const c_char) -> usize;
    fn strcmp(a: *const c_char, b: *const c_char) -> c_int;
    fn strncmp(a: *const c_char, b: *const c_char, n: usize) -> c_int;
    fn strncpy(dst: *mut c_char, src: *const c_char, n: usize) -> *mut c_char;
    fn strdup(s: *const c_char) -> *mut c_char;
    fn getenv(name: *const c_char) -> *mut c_char;
    fn getpid() -> c_int;
    fn getuid() -> u32;
    fn geteuid() -> u32;
    fn getgid() -> u32;
    fn getegid() -> u32;
    #[cfg(test)]
    fn read(fd: c_int, buf: *mut c_void, count: usize) -> isize;
    #[cfg(test)]
    fn write(fd: c_int, buf: *const c_void, count: usize) -> isize;
    #[cfg(test)]
    fn close(fd: c_int) -> c_int;
    fn usleep(usec: u32) -> c_int;
    fn clock_gettime(clk_id: c_int, tp: *mut c_void) -> c_int;
    fn pthread_mutex_init(m: *mut c_void, a: *const c_void) -> c_int;
    fn pthread_mutex_lock(m: *mut c_void) -> c_int;
    fn pthread_mutex_unlock(m: *mut c_void) -> c_int;
    fn pthread_mutex_destroy(m: *mut c_void) -> c_int;
    fn __errno_location() -> *mut c_int;
    fn abort() -> !;
}

/// Where this thread's error number is, in a Mac's numbers.
pub fn error_number() -> *mut c_int {
    darwin_error()
}

extern "C" fn darwin_error() -> *mut c_int {
    unsafe { __errno_location() }
}

extern "C" fn darwin_c_exit(code: c_int) -> ! {
    if std::env::var_os("OBUNTU_MAC_TRACE_APP").is_some() {
        eprintln!("[darwin] exit({code})");
    }
    signals::end(code)
}

extern "C" fn darwin_bzero(ptr: *mut c_void, n: usize) {
    if !ptr.is_null() && n > 0 {
        unsafe { memset(ptr, 0, n); }
    }
}

pub extern "C" fn darwin_clock_gettime(clock_id: c_int, tp: *mut c_void) -> c_int {
    let linux_clk = match clock_id {
        0 => 0,      // CLOCK_REALTIME
        4 | 5 => 4,  // CLOCK_MONOTONIC_RAW[_APPROX]
        6 | 8 | 9 => 1, // CLOCK_MONOTONIC / CLOCK_UPTIME_RAW[_APPROX]
        12 => 2,     // CLOCK_PROCESS_CPUTIME_ID
        16 => 3,     // CLOCK_THREAD_CPUTIME_ID
        _ => 1,      // fallback to CLOCK_MONOTONIC
    };
    unsafe { clock_gettime(linux_clk, tp) }
}

/// Register all Darwin `libSystem` / Mach / kqueue / GCD / sysctl / CoreFoundation ABI symbols
/// into the runtime's flat direct-binding symbol table.
pub fn register_symbols(syms: &mut HashMap<&'static str, usize>) {
    let entries: &[(&'static str, usize)] = &[
        // Allocator & string/memory libc
        ("_malloc", malloc as *const () as usize),
        ("_calloc", calloc as *const () as usize),
        ("_realloc", mach_sys::darwin_realloc as *const () as usize),
        ("_free", mach_sys::darwin_free as *const () as usize),
        ("_memcpy", memcpy as *const () as usize),
        ("_memmove", memmove as *const () as usize),
        ("_memset", memset as *const () as usize),
        ("_memcmp", memcmp as *const () as usize),
        ("___bzero", darwin_bzero as *const () as usize),
        ("_bzero", darwin_bzero as *const () as usize),
        ("_strlen", strlen as *const () as usize),
        ("_strcmp", strcmp as *const () as usize),
        ("_strncmp", strncmp as *const () as usize),
        ("_strncpy", strncpy as *const () as usize),
        ("_strdup", strdup as *const () as usize),
        ("_getenv", getenv as *const () as usize),
        ("___error", darwin_error as *const () as usize),
        ("_exit", darwin_c_exit as *const () as usize),
        ("_abort", abort as *const () as usize),
        // POSIX I/O & process
        ("_getpid", getpid as *const () as usize),
        ("_getuid", getuid as *const () as usize),
        ("_geteuid", geteuid as *const () as usize),
        ("_getgid", getgid as *const () as usize),
        ("_getegid", getegid as *const () as usize),
        ("_read", posix::darwin_read as *const () as usize),
        ("_write", posix::darwin_write as *const () as usize),
        ("_close", posix::darwin_close as *const () as usize),
        ("_usleep", usleep as *const () as usize),
        ("_clock_gettime", darwin_clock_gettime as *const () as usize),
        ("_pthread_mutex_init", pthread_mutex_init as *const () as usize),
        ("_pthread_mutex_lock", pthread_mutex_lock as *const () as usize),
        ("_pthread_mutex_unlock", pthread_mutex_unlock as *const () as usize),
        ("_pthread_mutex_destroy", pthread_mutex_destroy as *const () as usize),
        // Darwin stdio (struct __sFILE ABI safe)
        ("_fopen", stdio::darwin_fopen as *const () as usize),
        ("_fdopen", stdio::darwin_fdopen as *const () as usize),
        ("_fclose", stdio::darwin_fclose as *const () as usize),
        ("_fread", stdio::darwin_fread as *const () as usize),
        ("_fwrite", stdio::darwin_fwrite as *const () as usize),
        ("___srget", stdio::darwin_srget as *const () as usize),
        ("___swbuf", stdio::darwin_swbuf as *const () as usize),
        ("_fputs", stdio::darwin_fputs as *const () as usize),
        ("_puts", stdio::darwin_puts as *const () as usize),
        ("_fflush", stdio::darwin_fflush as *const () as usize),
        ("_fseek", stdio::darwin_fseek as *const () as usize),
        ("_ftell", stdio::darwin_ftell as *const () as usize),
        ("_fseeko", stdio::darwin_fseeko as *const () as usize),
        ("_ftello", stdio::darwin_ftello as *const () as usize),
        ("_feof", stdio::darwin_feof as *const () as usize),
        ("_ferror", stdio::darwin_ferror as *const () as usize),
        ("_clearerr", stdio::darwin_clearerr as *const () as usize),
        ("_fileno", stdio::darwin_fileno as *const () as usize),
        // Mach & IPC
        ("_mach_task_self", mach_ipc::mach_task_self as *const () as usize),
        ("_mach_thread_self", mach_ipc::mach_thread_self as *const () as usize),
        ("_mach_host_self", mach_ipc::mach_host_self as *const () as usize),
        ("_mach_reply_port", mach_ipc::mach_reply_port as *const () as usize),
        ("_mig_get_reply_port", mach_ipc::mig_get_reply_port as *const () as usize),
        ("_mig_put_reply_port", mach_ipc::mig_put_reply_port as *const () as usize),
        ("_mig_dealloc_reply_port", mach_ipc::mig_dealloc_reply_port as *const () as usize),
        ("_mach_port_allocate", mach_ipc::mach_port_allocate as *const () as usize),
        ("_mach_port_deallocate", mach_ipc::mach_port_deallocate as *const () as usize),
        ("_mach_msg", mach_ipc::mach_msg as *const () as usize),
        ("_mach_timebase_info", mach_ipc::mach_timebase_info as *const () as usize),
        ("_mach_wait_until", mach_ipc::mach_wait_until as *const () as usize),
        ("_mach_absolute_time", mach_ipc::mach_absolute_time as *const () as usize),
        ("_mach_continuous_time", mach_ipc::mach_absolute_time as *const () as usize),
        ("_mach_approximate_time", mach_ipc::mach_absolute_time as *const () as usize),
        ("_mach_continuous_approximate_time", mach_ipc::mach_absolute_time as *const () as usize),
        ("_mach_vm_allocate", mach_ipc::mach_vm_allocate as *const () as usize),
        ("_mach_vm_deallocate", mach_ipc::mach_vm_deallocate as *const () as usize),
        // kqueue & sync & GCD
        ("_kqueue", kqueue::darwin_kqueue as *const () as usize),
        ("_kevent", kqueue::darwin_kevent as *const () as usize),
        ("_os_unfair_lock_lock", sync::os_unfair_lock_lock as *const () as usize),
        ("_os_unfair_lock_lock_with_options", sync::os_unfair_lock_lock_with_options as *const () as usize),
        ("_os_unfair_lock_lock_no_tsd", sync::os_unfair_lock_lock as *const () as usize),
        ("_os_unfair_lock_trylock", sync::os_unfair_lock_trylock as *const () as usize),
        ("_os_unfair_lock_unlock", sync::os_unfair_lock_unlock as *const () as usize),
        ("_os_unfair_recursive_lock_lock_with_options", sync::os_unfair_recursive_lock_lock_with_options as *const () as usize),
        ("_os_unfair_recursive_lock_unlock", sync::os_unfair_recursive_lock_unlock as *const () as usize),
        ("_dispatch_main", sync::dispatch_main as *const () as usize),
        // Darwin libc++ C++20 64-bit atomic wait/notify (`__cxx_atomic_contention_t = long long`)
        ("__ZNSt3__129__libcpp_atomic_monitorEPVKv", sync::libcpp_atomic_monitor as *const () as usize),
        ("__ZNSt3__120__libcpp_atomic_waitEPVKvx", sync::libcpp_atomic_wait as *const () as usize),
        ("__ZNSt3__123__cxx_atomic_notify_oneEPVKv", sync::libcpp_atomic_notify_one as *const () as usize),
        ("__ZNSt3__123__cxx_atomic_notify_allEPVKv", sync::libcpp_atomic_notify_all as *const () as usize),
        ("__ZNSt3__129__libcpp_atomic_monitorEPVKNS_17__cxx_atomic_implIxNS_22__cxx_atomic_base_implIxEEEE", sync::libcpp_atomic_monitor_direct as *const () as usize),
        ("__ZNSt3__120__libcpp_atomic_waitEPVKNS_17__cxx_atomic_implIxNS_22__cxx_atomic_base_implIxEEEEx", sync::libcpp_atomic_wait_direct as *const () as usize),
        ("__ZNSt3__123__cxx_atomic_notify_oneEPVKNS_17__cxx_atomic_implIxNS_22__cxx_atomic_base_implIxEEEE", sync::libcpp_atomic_notify_one_direct as *const () as usize),
        ("__ZNSt3__123__cxx_atomic_notify_allEPVKNS_17__cxx_atomic_implIxNS_22__cxx_atomic_base_implIxEEEE", sync::libcpp_atomic_notify_all_direct as *const () as usize),
    ];
    for &(k, v) in entries {
        syms.insert(k, v);
    }
    let extra: [(&'static str, usize); 18] = [
        ("___ulock_wait", sync::ulock_wait as *const () as usize),
        ("___ulock_wait2", sync::ulock_wait2 as *const () as usize),
        ("___ulock_wake", sync::ulock_wake as *const () as usize),
        ("_dispatch_once_f", sync::dispatch_once_f as *const () as usize),
        ("_dispatch_semaphore_create", sync::dispatch_semaphore_create as *const () as usize),
        ("_dispatch_semaphore_signal", sync::dispatch_semaphore_signal as *const () as usize),
        ("_dispatch_semaphore_wait", sync::dispatch_semaphore_wait as *const () as usize),
        ("_sysctlbyname", sysctl::darwin_sysctlbyname as *const () as usize),
        ("_CFAllocatorGetDefault", sysctl::cf_allocator_get_default as *const () as usize),
        ("_CFStringCreateWithCString", sysctl::cf_string_create_with_cstr as *const () as usize),
        ("_CFStringGetCStringPtr", sysctl::cf_string_get_cstr_ptr as *const () as usize),
        ("_CFStringGetLength", sysctl::cf_string_get_length as *const () as usize),
        ("_CFDataCreate", sysctl::cf_data_create as *const () as usize),
        ("_CFDataCreateWithBytesNoCopy", sysctl::cf_data_create_with_bytes_no_copy as *const () as usize),
        ("_CFDataGetBytePtr", sysctl::cf_data_get_byte_ptr as *const () as usize),
        ("_CFDataGetLength", sysctl::cf_data_get_length as *const () as usize),
        ("_CFRetain", sysctl::cf_retain as *const () as usize),
        ("_CFRelease", sysctl::cf_release as *const () as usize),
    ];
    for (k, v) in extra {
        syms.insert(k, v);
    }
    syms.insert("_CFGetRetainCount", sysctl::cf_get_retain_count as *const () as usize);
    syms.insert("_getattrlist", posix::darwin_getattrlist as *const () as usize);
    syms.insert("___darwin_check_fd_set_overflow", posix::darwin_check_fd_set_overflow as *const () as usize);

    // Initialize Darwin FILE* slots and register stdio/locale/POSIX/libm symbols
    stdio::init_std_streams();
    syms.insert("___stdinp", std::ptr::addr_of!(stdio::DARWIN_STDIN_SLOT) as usize);
    syms.insert("___stdoutp", std::ptr::addr_of!(stdio::DARWIN_STDOUT_SLOT) as usize);
    syms.insert("___stderrp", std::ptr::addr_of!(stdio::DARWIN_STDERR_SLOT) as usize);
    syms.insert("_fprintf", stdio::obuntu_darwin_fprintf as *const () as usize);
    syms.insert("_vfprintf", stdio::darwin_vfprintf as *const () as usize);
    syms.insert("_fputc", stdio::darwin_swbuf as *const () as usize);
    syms.insert("_putc", stdio::darwin_swbuf as *const () as usize);
    syms.insert("_fgetc", stdio::darwin_srget as *const () as usize);
    syms.insert("_getc", stdio::darwin_srget as *const () as usize);
    syms.insert("_fgets", stdio::darwin_fgets as *const () as usize);
    syms.insert("_ungetc", stdio::darwin_ungetc as *const () as usize);
    syms.insert("__DefaultRuneLocale", (&locale::DEFAULT_RUNE_LOCALE as *const locale::DarwinRuneLocale) as usize);
    syms.insert("___maskrune", locale::darwin_maskrune as *const () as usize);
    syms.insert("_tolower", locale::darwin_tolower as *const () as usize);
    syms.insert("_toupper", locale::darwin_toupper as *const () as usize);
    syms.insert("_setlocale", locale::darwin_setlocale as *const () as usize);
    syms.insert("_newlocale", locale::darwin_newlocale as *const () as usize);
    syms.insert("_strtod_l", locale::darwin_strtod_l as *const () as usize);
    syms.insert("_strtof_l", locale::darwin_strtof_l as *const () as usize);
    syms.insert("_strtol_l", locale::darwin_strtol_l as *const () as usize);
    syms.insert("_strtoul_l", locale::darwin_strtoul_l as *const () as usize);
    syms.insert("_strtoll_l", locale::darwin_strtoll_l as *const () as usize);
    syms.insert("_strtoull_l", locale::darwin_strtoull_l as *const () as usize);
    syms.insert("_mbtowc_l", locale::darwin_mbtowc_l as *const () as usize);
    syms.insert("_wctomb_l", locale::darwin_wctomb_l as *const () as usize);
    syms.insert("_mbrlen_l", locale::darwin_mbrlen_l as *const () as usize);
    syms.insert("_mbrtowc_l", locale::darwin_mbrtowc_l as *const () as usize);
    syms.insert("_wcrtomb_l", locale::darwin_wcrtomb_l as *const () as usize);
    syms.insert("_mbsrtowcs_l", locale::darwin_mbsrtowcs_l as *const () as usize);
    syms.insert("_wcsrtombs_l", locale::darwin_wcsrtombs_l as *const () as usize);
    syms.insert("_mbsnrtowcs_l", locale::darwin_mbsnrtowcs_l as *const () as usize);
    syms.insert("_wcsnrtombs_l", locale::darwin_wcsnrtombs_l as *const () as usize);
    syms.insert("_btowc_l", locale::darwin_btowc_l as *const () as usize);
    syms.insert("_wctob_l", locale::darwin_wctob_l as *const () as usize);
    syms.insert("____mb_cur_max_l", locale::darwin_mb_cur_max_l as *const () as usize);
    syms.insert("___mb_cur_max_l", locale::darwin_mb_cur_max_l as *const () as usize);
    syms.insert("_vsnprintf_l", locale::darwin_vsnprintf_l as *const () as usize);
    syms.insert("_vsscanf_l", locale::darwin_vsscanf_l as *const () as usize);
    syms.insert("_vasprintf_l", locale::darwin_vasprintf_l as *const () as usize);
    #[cfg(target_arch = "x86_64")]
    {
        syms.insert("_snprintf_l", locale::obuntu_darwin_snprintf_l as *const () as usize);
        syms.insert("_sscanf_l", locale::obuntu_darwin_sscanf_l as *const () as usize);
        syms.insert("_asprintf_l", locale::obuntu_darwin_asprintf_l as *const () as usize);
    }
    syms.insert("__ZNSt3__15ctypeIcE13classic_tableEv", locale::libcxx_ctype_char_classic_table as *const () as usize);
    syms.insert("__ZNSt3__15ctypeIcE2idE", std::ptr::addr_of!(locale::DARWIN_CTYPE_CHAR_ID) as usize);
    syms.insert("__ZNKSt3__16locale9use_facetERNS0_2idE", locale::libcxx_locale_use_facet as *const () as usize);
    syms.insert("__ZNKSt3__16locale9has_facetERNS0_2idE", locale::libcxx_locale_has_facet as *const () as usize);
    syms.insert("__ZNSt3__16localeC1EPKc", locale::libcxx_locale_ctor_cstr as *const () as usize);
    syms.insert("__ZNSt3__16localeC2EPKc", locale::libcxx_locale_ctor_cstr as *const () as usize);

    syms.insert("_dispatch_group_create", sync::dispatch_group_create as *const () as usize);
    syms.insert("_dispatch_group_enter", sync::dispatch_group_enter as *const () as usize);
    syms.insert("_dispatch_group_leave", sync::dispatch_group_leave as *const () as usize);
    syms.insert("_dispatch_group_wait", sync::dispatch_group_wait as *const () as usize);
    syms.insert("_dispatch_group_async_f", sync::dispatch_group_async_f as *const () as usize);
    syms.insert("_dispatch_group_notify", sync::dispatch_group_notify as *const () as usize);
    syms.insert("_dispatch_group_notify_f", sync::dispatch_group_notify_f as *const () as usize);
    syms.insert("_dispatch_time", sync::dispatch_time as *const () as usize);
    syms.insert("_dispatch_walltime", sync::dispatch_walltime as *const () as usize);
    syms.insert("_dispatch_after_f", sync::dispatch_after_f as *const () as usize);
    syms.insert("_dispatch_retain", sync::dispatch_retain as *const () as usize);
    syms.insert("_dispatch_release", sync::dispatch_release as *const () as usize);
    syms.insert("_os_retain", sync::os_retain as *const () as usize);
    syms.insert("_os_release", sync::os_release as *const () as usize);
    syms.insert("_dispatch_set_context", sync::dispatch_set_context as *const () as usize);
    syms.insert("_dispatch_get_context", sync::dispatch_get_context as *const () as usize);
    syms.insert("_dispatch_set_finalizer_f", sync::dispatch_set_finalizer_f as *const () as usize);
    queues::register(syms);
    work_blocks::register(syms);
    syms.insert("_dispatch_data_create_concat", sync::dispatch_data_create_concat as *const () as usize);
    syms.insert("_dispatch_data_create_subrange", sync::dispatch_data_create_subrange as *const () as usize);
    syms.insert("_dispatch_data_copy_region", sync::dispatch_data_copy_region as *const () as usize);
    syms.insert("_dispatch_data_create", sync::dispatch_data_create as *const () as usize);
    dispatch_io::register_symbols(syms);
    syms.insert("_dispatch_data_get_size", sync::dispatch_data_get_size as *const () as usize);
    syms.insert("_dispatch_data_create_map", sync::dispatch_data_create_map as *const () as usize);
    syms.insert("_dispatch_data_apply", sync::dispatch_data_apply as *const () as usize);
    syms.insert("__dispatch_data_empty", (&sync::DISPATCH_DATA_EMPTY as *const sync::DispatchData) as usize);
    syms.insert("__dispatch_data_destructor_free", (&sync::DISPATCH_DATA_DESTRUCTOR_FREE as *const u64) as usize);
    syms.insert("__dispatch_data_destructor_munmap", (&sync::DISPATCH_DATA_DESTRUCTOR_MUNMAP as *const u64) as usize);
    syms.insert("_dispatch_source_create", sync::dispatch_source_create as *const () as usize);
    syms.insert("_dispatch_source_set_timer", sync::dispatch_source_set_timer as *const () as usize);
    syms.insert("_dispatch_source_set_event_handler_f", sync::dispatch_source_set_event_handler_f as *const () as usize);
    syms.insert("_dispatch_resume", sync::dispatch_resume as *const () as usize);
    syms.insert("_dispatch_suspend", sync::dispatch_suspend as *const () as usize);
    syms.insert("_dispatch_source_cancel", sync::dispatch_source_cancel as *const () as usize);
    syms.insert("_os_log_create", sync::os_log_create as *const () as usize);
    syms.insert("__os_log_create", sync::os_log_create_for as *const () as usize);
    syms.insert("__os_log_disabled", sync::os_log_disabled());
    syms.insert("_os_log_type_enabled", sync::os_log_type_enabled as *const () as usize);
    syms.insert("_rewind", stdio::darwin_rewind as *const () as usize);
    syms.insert("_kevent64", kqueue::darwin_kevent64 as *const () as usize);

    posix::register_glibc_and_libm(syms);
    pthread_sync::register_pthread_sync_symbols(syms);
    dir_sig::register_dir_sig_symbols(syms);
    cf::register_cf_symbols(syms);
    mach_sys::register_mach_sys_symbols(syms);
    socket::register_socket_symbols(syms);
    resolv::register_resolv_symbols(syms);
    gs_tls::register_gs_tls_symbols(syms);
    io_ax::register_io_ax_symbols(syms);
    pcsc::register(syms);
    power::register(syms);
    io_policy::register(syms);
    system_more::register(syms);
    xar::register(syms);
    darwin_misc::register(syms);
    programs::register(syms);
    terminals::register(syms);
    fs_events::register(syms);
    copyfile::register(syms);
    message_port::register(syms);
    threads::register(syms);
    fenv::register(syms);
    sysconfig::register_sysconfig_symbols(syms);
    cf_fd::register_cf_fd_symbols(syms);
    locale::register_locale_symbols(syms);
    apple_events::register_apple_events_symbols(syms);
    libkern_atomic::register(syms);
    libc_extra::register(syms);
    copyfile::register(syms);
    mach_threads::register(syms);
    sigset_jmp::register(syms);
    pwd::register(syms);
    network_path::register(syms);
    exception_ports::register(syms);
    task_ports::register(syms);
    stdio_ext::register(syms);
    // Last, as the lists before have some of them as Linux does them.
    libc_differs::register(syms);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::CString;

    #[test]
    fn darwin_stdio_mach_kqueue_sysctl_and_cf_work_natively() {
        // Test sysctlbyname on real host
        let name = CString::new("hw.ncpu").unwrap();
        let mut ncpu = 0u32;
        let mut len = 4usize;
        assert_eq!(
            sysctl::darwin_sysctlbyname(name.as_ptr(), &mut ncpu as *mut u32 as *mut c_void, &mut len, std::ptr::null_mut(), 0),
            0
        );
        assert!(ncpu >= 1);

        // Test Mach port allocate + send + receive
        let mut port = 0u32;
        assert_eq!(mach_ipc::mach_port_allocate(1, 1, &mut port), 0);
        let mut hdr = mach_ipc::MachMsgHeader {
            msgh_bits: 0x13,
            msgh_size: 24,
            msgh_remote_port: port,
            msgh_local_port: port,
            msgh_voucher_port: 0,
            msgh_id: 777,
        };
        assert_eq!(mach_ipc::mach_msg(&mut hdr, 1, 24, 0, 0, 0, 0), 0);
        let mut rx = mach_ipc::MachMsgHeader { msgh_bits: 0, msgh_size: 0, msgh_remote_port: 0, msgh_local_port: 0, msgh_voucher_port: 0, msgh_id: 0 };
        assert_eq!(mach_ipc::mach_msg(&mut rx, 2, 0, 24, port, 0, 0), 0);
        assert_eq!(rx.msgh_id, 777);
        assert_eq!(mach_ipc::mach_port_deallocate(1, port), 0);

        // Test kqueue backed by epoll
        let kq = kqueue::darwin_kqueue();
        assert!(kq >= 0);
        unsafe { close(kq); }

        // Test CoreFoundation String refcounting
        let cstr = CString::new("Obuntu Native").unwrap();
        let cf = sysctl::cf_string_create_with_cstr(std::ptr::null(), cstr.as_ptr(), 0x0800_0100);
        assert_eq!(sysctl::cf_string_get_length(cf), 13);
        sysctl::cf_retain(cf);
        assert_eq!(sysctl::cf_get_retain_count(cf), 2);
        sysctl::cf_release(cf);
        sysctl::cf_release(cf);
    }

    #[test]
    fn all_expanded_darwin_symbols_are_registered() {
        let mut syms = HashMap::new();
        register_symbols(&mut syms);
        let required = [
            // Runtime / math / fortified C / dir / sig
            "___tolower", "___toupper", "___sincos_stret", "___sincosf_stret",
            "___exp10f", "___fpclassifyd", "___isfinited", "___sprintf_chk",
            "___snprintf_chk", "___strcat_chk", "___strncat_chk", "__NSGetEnviron",
            "__Exit", "_NXGetLocalArchInfo",
            "_opendir", "_opendir$INODE64", "_readdir", "_readdir$INODE64", "_closedir",
            "_sigaction", "_signal",
            // CoreFoundation constants
            "___CFConstantStringClassReference", "___kCFBooleanTrue", "___kCFBooleanFalse",
            "_kCFAllocatorDefault", "_kCFAllocatorNull",
            "_kCFTypeArrayCallBacks", "_kCFTypeDictionaryKeyCallBacks", "_kCFTypeDictionaryValueCallBacks",
            "_kCFBundleVersionKey", "_kCFBundleIdentifierKey", "_kCFBundleNameKey",
            "_kCFRunLoopDefaultMode", "_kCFRunLoopCommonModes",
            // CoreFoundation functions
            "_CFGetTypeID", "_CFStringGetTypeID", "_CFNumberGetTypeID", "_CFBooleanGetTypeID",
            "_CFArrayGetTypeID", "_CFDictionaryGetTypeID", "_CFDataGetTypeID", "_CFURLGetTypeID",
            "_CFStringGetCString", "_CFDataGetBytes", "_CFDataCreateMutable",
            "_CFDataGetMutableBytePtr", "_CFDataIncreaseLength",
            "_CFDictionaryContainsKey", "_CFDictionaryGetKeysAndValues",
            "_CFDictionaryAddValue", "_CFDictionaryRemoveValue", "_CFDictionaryRemoveAllValues",
            "_CFDictionaryApplyFunction", "_CFArrayApplyFunction",
            "_CFEqual", "_CFAbsoluteTimeGetCurrent",
            "_CFAllocatorAllocate", "_CFAllocatorDeallocate", "_CFAutorelease",
            "_CFCopyDescription",
            "_CFURLCopyFileSystemPath", "_CFURLCopyResourcePropertyForKey",
            "_CFBundleCopyInfoDictionaryInDirectory", "_CFBundleCopyExecutableArchitecturesForURL",
            "_CFErrorGetCode", "_CFErrorCopyDescription",
            // GCD / os_log
            "_dispatch_barrier_sync_f", "_dispatch_barrier_async_f", "_dispatch_apply_f",
            "_dispatch_source_create", "_dispatch_source_set_timer",
            "_dispatch_source_set_event_handler_f", "_dispatch_resume",
            "_dispatch_suspend", "_dispatch_source_cancel",
            "_os_log_create", "_os_log_type_enabled",
        ];
        for name in required {
            let addr = syms.get(name).copied().unwrap_or(0);
            assert_ne!(addr, 0, "missing or null symbol: {name}");
        }
    }

    #[test]
    fn darwin_math_fortified_env_and_arch_info() {
        let sc = posix::darwin_sincos_stret(std::f64::consts::FRAC_PI_6);
        assert!((sc.s - 0.5).abs() < 1e-12);
        assert!((sc.c - (3.0f64.sqrt() / 2.0)).abs() < 1e-12);

        let scf = posix::darwin_sincosf_stret(0.0);
        assert!((scf.s - 0.0).abs() < 1e-6);
        assert!((scf.c - 1.0).abs() < 1e-6);

        assert!((posix::darwin_exp10f(3.0) - 1000.0).abs() < 1e-3);
        assert_eq!(posix::darwin_fpclassifyd(f64::NAN), 1);
        assert_eq!(posix::darwin_fpclassifyd(f64::INFINITY), 2);
        assert_eq!(posix::darwin_fpclassifyd(-0.0), 3);
        assert_eq!(posix::darwin_fpclassifyd(42.0), 4);
        assert_eq!(posix::darwin_fpclassifyd(f64::MIN_POSITIVE / 2.0), 5);
        assert_eq!(posix::darwin_isfinited(1.5), 1);
        assert_eq!(posix::darwin_isfinited(f64::NAN), 0);
        assert_eq!(posix::darwin_isfinited(f64::NEG_INFINITY), 0);

        // Fortified strcat_chk & strncat_chk
        let mut buf = [0u8; 32];
        buf[..5].copy_from_slice(b"hello");
        let suffix = CString::new(" world").unwrap();
        posix::darwin_strcat_chk(buf.as_mut_ptr() as *mut c_char, suffix.as_ptr(), buf.len());
        assert_eq!(unsafe { std::ffi::CStr::from_ptr(buf.as_ptr() as *const c_char).to_str().unwrap() }, "hello world");
        let extra = CString::new("!!!extra").unwrap();
        posix::darwin_strncat_chk(buf.as_mut_ptr() as *mut c_char, extra.as_ptr(), 3, buf.len());
        assert_eq!(unsafe { std::ffi::CStr::from_ptr(buf.as_ptr() as *const c_char).to_str().unwrap() }, "hello world!!!");

        // Fortified variadic ___snprintf_chk & ___sprintf_chk via symbol table
        let mut syms = HashMap::new();
        register_symbols(&mut syms);
        let snprintf_chk: extern "C" fn(*mut c_char, usize, c_int, usize, *const c_char, ...) -> c_int =
            unsafe { std::mem::transmute(syms["___snprintf_chk"]) };
        let sprintf_chk: extern "C" fn(*mut c_char, c_int, usize, *const c_char, ...) -> c_int =
            unsafe { std::mem::transmute(syms["___sprintf_chk"]) };
        let mut out = [0u8; 64];
        let fmt = CString::new("%s=%d").unwrap();
        let key = CString::new("ans").unwrap();
        let n = snprintf_chk(out.as_mut_ptr() as *mut c_char, out.len(), 0, out.len(), fmt.as_ptr(), key.as_ptr(), 42 as c_int);
        assert_eq!(n, 6);
        assert_eq!(unsafe { std::ffi::CStr::from_ptr(out.as_ptr() as *const c_char).to_str().unwrap() }, "ans=42");
        let n2 = sprintf_chk(out.as_mut_ptr() as *mut c_char, 0, usize::MAX, fmt.as_ptr(), key.as_ptr(), 99 as c_int);
        assert_eq!(n2, 6);
        assert_eq!(unsafe { std::ffi::CStr::from_ptr(out.as_ptr() as *const c_char).to_str().unwrap() }, "ans=99");

        // _NSGetEnviron & NXGetLocalArchInfo
        let envpp = posix::darwin_ns_get_environ();
        assert!(!envpp.is_null());
        assert!(!unsafe { *envpp }.is_null());

        let arch = dir_sig::darwin_nx_get_local_arch_info();
        assert!(!arch.is_null());
        let arch_ref = unsafe { &*arch };
        assert_eq!(arch_ref.byteorder, 1);
        let arch_name = unsafe { std::ffi::CStr::from_ptr(arch_ref.name).to_str().unwrap() };
        assert!(arch_name == "x86_64" || arch_name == "arm64");
    }

    #[test]
    fn darwin_dirent_and_signal_translation() {
        // Test opendir / readdir / closedir with 1048-byte DarwinDirent
        let tmp = std::env::temp_dir().join(format!("obuntu_darwin_dir_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();
        std::fs::write(tmp.join("alpha.txt"), b"hello").unwrap();
        std::fs::create_dir(tmp.join("subdir")).unwrap();

        let cpath = CString::new(tmp.to_string_lossy().as_ref()).unwrap();
        let dir = dir_sig::darwin_opendir(cpath.as_ptr());
        assert!(!dir.is_null());
        let mut seen = Vec::new();
        loop {
            let ent = dir_sig::darwin_readdir(dir);
            if ent.is_null() {
                break;
            }
            let e = unsafe { &*ent };
            let name = unsafe { std::ffi::CStr::from_ptr(e.d_name.as_ptr()).to_str().unwrap().to_owned() };
            assert_eq!(e.d_namlen as usize, name.len());
            assert!(e.d_ino != 0);
            seen.push((name, e.d_type));
        }
        assert_eq!(dir_sig::darwin_closedir(dir), 0);
        let _ = std::fs::remove_dir_all(&tmp);

        assert!(seen.iter().any(|(n, t)| n == "alpha.txt" && (*t == 8 || *t == 0)));
        assert!(seen.iter().any(|(n, t)| n == "subdir" && (*t == 4 || *t == 0)));

        // Signal number translation check
        assert_eq!(dir_sig::darwin_to_linux_sig(10), 7);  // SIGBUS
        assert_eq!(dir_sig::darwin_to_linux_sig(30), 10); // SIGUSR1
        assert_eq!(dir_sig::darwin_to_linux_sig(31), 12); // SIGUSR2
        assert_eq!(dir_sig::darwin_to_linux_sig(20), 17); // SIGCHLD
        assert_eq!(dir_sig::darwin_to_linux_sig(19), 18); // SIGCONT
        assert_eq!(dir_sig::darwin_to_linux_sig(17), 19); // SIGSTOP
        assert_eq!(dir_sig::darwin_to_linux_sig(18), 20); // SIGTSTP
        assert_eq!(dir_sig::darwin_to_linux_sig(16), 23); // SIGURG

        // Round-trip sigaction on SIGUSR1 (Darwin 30 -> Linux 10)
        let mut orig = dir_sig::DarwinSigaction::default();
        assert_eq!(signals::darwin_sigaction(30, std::ptr::null(), &mut orig), 0);
        let new_act = dir_sig::DarwinSigaction {
            sa_handler: 1, // SIG_IGN
            sa_mask: 1u32 << (31 - 1), // Darwin SIGUSR2
            sa_flags: 0x0002, // Darwin SA_RESTART
        };
        assert_eq!(signals::darwin_sigaction(30, &new_act, std::ptr::null_mut()), 0);
        let mut queried = dir_sig::DarwinSigaction::default();
        assert_eq!(signals::darwin_sigaction(30, std::ptr::null(), &mut queried), 0);
        assert_eq!(queried.sa_handler, 1);
        assert_ne!(queried.sa_mask & (1u32 << (31 - 1)), 0);
        assert_ne!(queried.sa_flags & 0x0002, 0);
        // Restore original disposition
        assert_eq!(signals::darwin_sigaction(30, &orig, std::ptr::null_mut()), 0);
    }

    #[test]
    fn corefoundation_extended_types_collections_bundle_and_errors() {
        // Constant CFString keys & CFBoolean
        let bundle_id_key = cf_extra::K_CF_BUNDLE_IDENTIFIER_KEY.0;
        assert_eq!(cf_extra::cf_get_type_id(bundle_id_key), cf_extra::cf_string_get_type_id());
        assert_eq!(sysctl::cf_string_get_length(bundle_id_key), 18);
        let mut cbuf = [0i8; 32];
        assert!(cf_extra::cf_string_get_cstring(bundle_id_key, cbuf.as_mut_ptr(), 32, 0x0800_0100));
        assert_eq!(unsafe { std::ffi::CStr::from_ptr(cbuf.as_ptr()).to_str().unwrap() }, "CFBundleIdentifier");
        // Buffer too small must return false
        assert!(!cf_extra::cf_string_get_cstring(bundle_id_key, cbuf.as_mut_ptr(), 5, 0x0800_0100));

        // Heap CFString equal to static CFConstString
        let heap_key_c = CString::new("CFBundleIdentifier").unwrap();
        let heap_key = sysctl::cf_string_create_with_cstr(std::ptr::null(), heap_key_c.as_ptr(), 0x0800_0100);
        assert!(cf_extra::cf_equal(bundle_id_key, heap_key));

        let b_true = cf::K_CF_BOOLEAN_TRUE.0;
        let b_false = cf::K_CF_BOOLEAN_FALSE.0;
        assert_eq!(cf_extra::cf_get_type_id(b_true), cf_extra::cf_boolean_get_type_id());
        assert!(cf::cf_boolean_get_value(b_true));
        assert!(!cf::cf_boolean_get_value(b_false));
        assert!(!cf_extra::cf_equal(b_true, b_false));

        // Mutable CFData
        let mdata = sysctl::cf_data_create_mutable(std::ptr::null(), 16);
        assert_eq!(cf_extra::cf_get_type_id(mdata), cf_extra::cf_data_get_type_id());
        sysctl::cf_data_increase_length(mdata, 6);
        assert_eq!(sysctl::cf_data_get_length(mdata), 6);
        let mptr = sysctl::cf_data_get_mutable_byte_ptr(mdata);
        assert!(!mptr.is_null());
        unsafe { std::ptr::copy_nonoverlapping(b"OBUNTU".as_ptr(), mptr, 6); }
        let mut slice = [0u8; 4];
        sysctl::cf_data_get_bytes(mdata, cf_extra::CfRange { location: 1, length: 4 }, slice.as_mut_ptr());
        assert_eq!(&slice, b"BUNT");
        sysctl::cf_release(mdata);

        // CFDictionary with CFEqual keys, add/set/contains/getKeysAndValues/apply/remove
        let dict = cf::cf_dict_create_mutable(
            std::ptr::null(),
            4,
            &cf_extra::K_CF_TYPE_DICT_KEY_CALLBACKS as *const _ as *const c_void,
            &cf_extra::K_CF_TYPE_DICT_VALUE_CALLBACKS as *const _ as *const c_void,
        );
        assert_eq!(cf_extra::cf_get_type_id(dict), cf_extra::cf_dictionary_get_type_id());
        let val1_c = CString::new("com.obuntu.test").unwrap();
        let val1 = sysctl::cf_string_create_with_cstr(std::ptr::null(), val1_c.as_ptr(), 0x0800_0100);
        let val2_c = CString::new("should-not-replace").unwrap();
        let val2 = sysctl::cf_string_create_with_cstr(std::ptr::null(), val2_c.as_ptr(), 0x0800_0100);

        cf_extra::cf_dictionary_add_value(dict, bundle_id_key, val1);
        cf_extra::cf_dictionary_add_value(dict, heap_key, val2); // Must NOT overwrite existing key!
        assert!(cf_extra::cf_dictionary_contains_key(dict, heap_key));
        assert_eq!(cf::cf_dict_get_value(dict, heap_key), val1 as *const c_void);

        let mut ks = [std::ptr::null(); 2];
        let mut vs = [std::ptr::null(); 2];
        cf_extra::cf_dictionary_get_keys_and_values(dict, ks.as_mut_ptr(), vs.as_mut_ptr());
        assert_eq!(vs[0], val1 as *const c_void);

        extern "C" fn count_dict(_k: *const c_void, _v: *const c_void, ctx: *mut c_void) {
            unsafe { *(ctx as *mut usize) += 1; }
        }
        let mut seen_entries = 0usize;
        cf_extra::cf_dictionary_apply_function(dict, Some(count_dict), &mut seen_entries as *mut usize as *mut c_void);
        assert_eq!(seen_entries, 1);

        cf_extra::cf_dictionary_remove_value(dict, heap_key);
        assert!(!cf_extra::cf_dictionary_contains_key(dict, bundle_id_key));
        cf::cf_dict_set_value(dict, bundle_id_key, std::ptr::null());
        assert!(cf_extra::cf_dictionary_contains_key(dict, bundle_id_key));
        cf_extra::cf_dictionary_remove_all_values(dict);
        assert_eq!(cf::cf_dict_get_count(dict), 0);
        sysctl::cf_release(dict);
        sysctl::cf_release(val1);
        sysctl::cf_release(val2);
        sysctl::cf_release(heap_key);

        // CFArrayApplyFunction + CFNumber
        let arr = cf::cf_array_create_mutable(std::ptr::null(), 4, &cf_extra::K_CF_TYPE_ARRAY_CALLBACKS as *const _ as *const c_void);
        assert_eq!(cf_extra::cf_get_type_id(arr), cf_extra::cf_array_get_type_id());
        let n1 = cf::cf_number_create(std::ptr::null(), 4, &10i64 as *const i64 as *const c_void);
        let n2 = cf::cf_number_create(std::ptr::null(), 4, &20i64 as *const i64 as *const c_void);
        let n3 = cf::cf_number_create(std::ptr::null(), 4, &30i64 as *const i64 as *const c_void);
        assert_eq!(cf_extra::cf_get_type_id(n1), cf_extra::cf_number_get_type_id());
        cf::cf_array_append_value(arr, n1);
        cf::cf_array_append_value(arr, n2);
        cf::cf_array_append_value(arr, n3);
        extern "C" fn sum_nums(item: *const c_void, ctx: *mut c_void) {
            let mut v = 0i64;
            if cf::cf_number_get_value(item, 4, &mut v as *mut i64 as *mut c_void) {
                unsafe { *(ctx as *mut i64) += v; }
            }
        }
        let mut total = 0i64;
        cf_extra::cf_array_apply_function(arr, cf_extra::CfRange { location: 1, length: 2 }, Some(sum_nums), &mut total as *mut i64 as *mut c_void);
        assert_eq!(total, 50);
        sysctl::cf_release(arr);
        sysctl::cf_release(n1);
        sysctl::cf_release(n2);
        sysctl::cf_release(n3);

        // Allocator, AbsoluteTime, Autorelease, Description, Locale
        assert!(cf_extra::cf_absolute_time_get_current() > 700_000_000.0);
        let p = cf_extra::cf_allocator_allocate(cf_extra::K_CF_ALLOCATOR_DEFAULT.0, 64, 0);
        assert!(!p.is_null());
        cf_extra::cf_allocator_deallocate(cf_extra::K_CF_ALLOCATOR_DEFAULT.0, p);
        assert!(cf_extra::cf_allocator_allocate(cf_extra::K_CF_ALLOCATOR_NULL.0, 64, 0).is_null());

        // An app's own allocator does the work itself, and is told when it is let go.
        extern "C" fn give(size: isize, _hint: usize, info: *mut u64) -> *mut c_void {
            unsafe { *info += size as u64 };
            unsafe { malloc(size as usize) }
        }
        extern "C" fn take(p: *mut c_void, info: *mut u64) {
            unsafe {
                *info += 1000;
                mach_sys::darwin_free(p);
            }
        }
        extern "C" fn end(info: *mut u64) {
            unsafe { *info += 1_000_000 };
        }
        let mut count = 0u64;
        let context = [0, &raw mut count as usize, 0, end as *const () as usize, 0, give as *const () as usize, 0, take as *const () as usize, 0];
        let own = cf_extra::cf_allocator_create(std::ptr::null(), &context);
        let p = cf_extra::cf_allocator_allocate(own, 7, 0);
        unsafe { *(p as *mut [u8; 3]) = *b"ab\0" };
        let s = cf_fd::cf_string_create_with_cstr_nocopy(std::ptr::null(), p.cast(), 0x0800_0100, own);
        assert_eq!((cf_extra::cf_string_to_rust(s).as_deref(), count), (Some("ab"), 1007));
        sysctl::cf_release(s);
        sysctl::cf_release(own);
        assert_eq!(unsafe { std::ptr::read_volatile(&count) }, 1_001_007);

        // CFURL, CFBundle Info.plist, Mach-O universal architecture inspection, and CFError
        let bundle_dir = std::env::temp_dir().join(format!("obuntu_cf_bundle_{}.app", std::process::id()));
        let _ = std::fs::remove_dir_all(&bundle_dir);
        std::fs::create_dir_all(bundle_dir.join("Contents/MacOS")).unwrap();
        std::fs::write(
            bundle_dir.join("Contents/Info.plist"),
            r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
  <key>CFBundleIdentifier</key><string>com.obuntu.Demo</string>
  <key>CFBundleVersion</key><string>42</string>
  <key>CFBundleExecutable</key><string>DemoBin</string>
</dict></plist>"#,
        ).unwrap();
        // Write a valid 2-slice Universal Fat Mach-O header (x86_64 + arm64)
        let mut fat = Vec::new();
        fat.extend_from_slice(&0xcafe_babeu32.to_be_bytes());
        fat.extend_from_slice(&2u32.to_be_bytes());
        // Slice 0: CPU_TYPE_X86_64 (0x01000007)
        fat.extend_from_slice(&0x0100_0007u32.to_be_bytes());
        fat.extend_from_slice(&[0u8; 16]);
        // Slice 1: CPU_TYPE_ARM64 (0x0100000c)
        fat.extend_from_slice(&0x0100_000cu32.to_be_bytes());
        fat.extend_from_slice(&[0u8; 16]);
        std::fs::write(bundle_dir.join("Contents/MacOS/DemoBin"), &fat).unwrap();

        let url_str = bundle_dir.to_string_lossy();
        let url = cf::cf_url_create_from_fs_rep(std::ptr::null(), url_str.as_ptr(), url_str.len() as isize, true);
        assert_eq!(cf_extra::cf_get_type_id(url), cf_extra::cf_url_get_type_id());
        let fs_path = cf_extra::cf_url_copy_file_system_path(url, 0);
        assert!(cf_extra::cf_string_get_cstring(fs_path, cbuf.as_mut_ptr(), 32, 0x0800_0100) || sysctl::cf_string_get_length(fs_path) == url_str.len() as isize);
        sysctl::cf_release(fs_path);

        // Resource property: is directory
        let is_dir_key_c = CString::new("NSURLIsDirectoryKey").unwrap();
        let is_dir_key = sysctl::cf_string_create_with_cstr(std::ptr::null(), is_dir_key_c.as_ptr(), 0x0800_0100);
        let mut prop_val: *const c_void = std::ptr::null();
        let mut err_out: *mut c_void = std::ptr::null_mut();
        assert!(cf_extra::cf_url_copy_resource_property_for_key(url, is_dir_key, &mut prop_val, &mut err_out));
        assert!(cf::cf_boolean_get_value(prop_val));
        assert!(err_out.is_null());

        // Missing file produces CFError with code & description
        let missing = b"/tmp/obuntu_definitely_missing_file_987654321";
        let bad_url = cf::cf_url_create_from_fs_rep(std::ptr::null(), missing.as_ptr(), missing.len() as isize, false);
        assert!(!cf_extra::cf_url_copy_resource_property_for_key(bad_url, is_dir_key, &mut prop_val, &mut err_out));
        assert!(!err_out.is_null());
        assert_ne!(cf_extra::cf_error_get_code(err_out), 0);
        let edesc = cf_extra::cf_error_copy_description(err_out);
        assert!(sysctl::cf_string_get_length(edesc) > 0);
        sysctl::cf_release(edesc);
        sysctl::cf_release(err_out);
        sysctl::cf_release(bad_url);
        sysctl::cf_release(is_dir_key);

        // Info.plist parsing
        let info = cf_extra::cf_bundle_copy_info_dictionary_in_directory(url);
        assert!(!info.is_null());
        let got_id = cf::cf_dict_get_value(info, cf_extra::K_CF_BUNDLE_IDENTIFIER_KEY.0);
        assert!(cf_extra::cf_string_get_cstring(got_id, cbuf.as_mut_ptr(), 32, 0x0800_0100));
        assert_eq!(unsafe { std::ffi::CStr::from_ptr(cbuf.as_ptr()).to_str().unwrap() }, "com.obuntu.Demo");
        sysctl::cf_release(info);

        // Executable architectures
        let archs = cf_extra::cf_bundle_copy_executable_architectures_for_url(url);
        assert!(!archs.is_null());
        assert_eq!(cf::cf_array_get_count(archs), 2);
        let mut a0 = 0i32;
        let mut a1 = 0i32;
        assert!(cf::cf_number_get_value(cf::cf_array_get_value_at_index(archs, 0), 3, &mut a0 as *mut i32 as *mut c_void));
        assert!(cf::cf_number_get_value(cf::cf_array_get_value_at_index(archs, 1), 3, &mut a1 as *mut i32 as *mut c_void));
        assert_eq!(a0, 0x0100_0007);
        assert_eq!(a1, 0x0100_000c);
        sysctl::cf_release(archs);
        sysctl::cf_release(url);
        let _ = std::fs::remove_dir_all(&bundle_dir);
    }

    #[test]
    fn gcd_barriers_apply_sources_and_os_log() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        // dispatch_apply_f on concurrent global queue
        static APPLY_SUM: AtomicUsize = AtomicUsize::new(0);
        APPLY_SUM.store(0, Ordering::SeqCst);
        extern "C" fn add_idx(ctx: *mut c_void, idx: usize) {
            let sum = unsafe { &*(ctx as *const AtomicUsize) };
            sum.fetch_add(idx + 1, Ordering::Relaxed);
        }
        let global_q = sync::dispatch_get_global_queue(0, 0);
        sync::dispatch_apply_f(64, global_q, &APPLY_SUM as *const AtomicUsize as *mut c_void, add_idx);
        assert_eq!(APPLY_SUM.load(Ordering::SeqCst), 64 * 65 / 2);

        // dispatch_barrier_sync_f & dispatch_barrier_async_f
        let label = CString::new("com.obuntu.concurrent").unwrap();
        let cq = sync::dispatch_queue_create(label.as_ptr(), 1 as *const c_void);
        let sem = sync::dispatch_semaphore_create(0);
        extern "C" fn signal_sem(ctx: *mut c_void) {
            sync::dispatch_semaphore_signal(ctx);
        }
        let mut sync_ran = false;
        extern "C" fn set_true(ctx: *mut c_void) {
            unsafe { *(ctx as *mut bool) = true; }
        }
        sync::dispatch_barrier_sync_f(cq, &mut sync_ran as *mut bool as *mut c_void, set_true);
        assert!(sync_ran);
        sync::dispatch_barrier_async_f(cq, sem, signal_sem);
        assert_eq!(sync::dispatch_semaphore_wait(sem, sync::dispatch_time(0, 2_000_000_000)), 0);

        // dispatch_source timer: suspended by default -> resume -> fires -> suspend/cancel
        static TIMER_TICKS: AtomicUsize = AtomicUsize::new(0);
        TIMER_TICKS.store(0, Ordering::SeqCst);
        extern "C" fn on_timer(_ctx: *mut c_void) {
            TIMER_TICKS.fetch_add(1, Ordering::SeqCst);
        }
        let src = sync::dispatch_source_create(std::ptr::null(), 0, 0, global_q);
        sync::dispatch_source_set_event_handler_f(src, Some(on_timer));
        sync::dispatch_source_set_timer(src, 0, 5_000_000, 0); // immediate, 5ms interval
        std::thread::sleep(std::time::Duration::from_millis(20));
        assert_eq!(TIMER_TICKS.load(Ordering::SeqCst), 0, "source must not fire while suspended");

        sync::dispatch_resume(src);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while TIMER_TICKS.load(Ordering::SeqCst) < 2 && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(TIMER_TICKS.load(Ordering::SeqCst) >= 2);
        sync::dispatch_suspend(src);
        sync::dispatch_source_cancel(src);
        sync::dispatch_release(src);

        // os_log_create & os_log_type_enabled
        let sub = CString::new("com.obuntu.mac").unwrap();
        let cat = CString::new("abi").unwrap();
        let log = sync::os_log_create(sub.as_ptr(), cat.as_ptr());
        assert!(!log.is_null());
        assert!(sync::os_log_type_enabled(log, 0x00)); // DEFAULT
        assert!(sync::os_log_type_enabled(log, 0x01)); // INFO
        assert!(sync::os_log_type_enabled(log, 0x10)); // ERROR
        assert!(sync::os_log_type_enabled(log, 0x11)); // FAULT
    }

    #[test]
    fn audited_missing_darwin_cf_gcd_mach_io_ax_symbols_registered() {
        let mut syms = HashMap::new();
        register_symbols(&mut syms);
        let required = [
            // 1. CoreFoundation
            "_CFMachPortCreateRunLoopSource", "_CFMachPortCreate", "_CFMachPortInvalidate", "_CFMachPortGetPort",
            "_CFDictionaryGetValueIfPresent", "_CFHash", "_CFNumberIsFloatType", "_CFErrorGetDomain", "_CFErrorGetTypeID",
            "_CFPreferencesGetAppBooleanValue",
            "_CFSetCreate", "_CFSetCreateMutable", "_CFSetAddValue", "_CFSetGetCount", "_CFSetGetValues", "_CFSetContainsValue",
            
            // 2. Darwin / Mach / GCD
            "_dispatch_data_create", "_dispatch_data_get_size", "_dispatch_data_create_map", "_dispatch_data_apply",
            "_dispatch_queue_create_with_target$V2", "_dispatch_queue_get_label", "_dispatch_block_create",
            "_dispatch_walltime", "_dispatch_set_context", "_dispatch_get_context", "_dispatch_set_finalizer_f",
            "_os_release", "_os_retain",
            "_pthread_from_mach_thread_np", "_pthread_cond_timedwait_relative_np",
            "_pthread_override_qos_class_start_np", "_pthread_override_qos_class_end_np", "_pthread_mutexattr_setpolicy_np",
            "_task_threads", "_host_processor_info", "_task_swap_exception_ports",
            "_thread_get_exception_ports", "_thread_set_exception_ports", "_thread_terminate",
            "_vm_read_overwrite", "_mach_vm_read_overwrite",
            // 3. IOKit / SystemConfiguration / Accessibility / FSEvents
            "_IOAllowPowerChange", 
            "_IOPMCopyAssertionsByProcess", "_SCDynamicStoreCopyConsoleUser",
            "_AXUIElementCreateApplication", "_AXUIElementCreateSystemWide", "_AXUIElementCopyAttributeValue",
            "_AXUIElementCopyParameterizedAttributeValue", "_AXUIElementCopyElementAtPosition",
            "_AXUIElementSetAttributeValue", "_AXUIElementGetPid",
            "_AXObserverCreate", "_AXObserverGetRunLoopSource", "_AXObserverAddNotification", "_AXObserverRemoveNotification",
            "_AXValueCreate", "_AXValueGetType", "_AXValueGetTypeID", "_AXValueGetValue",
            "_FSEventStreamCreate", "_FSEventStreamScheduleWithRunLoop", "_FSEventStreamSetDispatchQueue",
            "_FSEventStreamStart", "_FSEventStreamStop", "_FSEventStreamInvalidate",
            "_FSEventStreamRelease", "_FSEventStreamFlushSync",
        ];
        for name in required {
            let addr = syms.get(name).copied().unwrap_or(0);
            assert_ne!(addr, 0, "missing or null audited symbol: {name}");
        }
    }

    #[test]
    fn cf_machport_set_hash_prefs_network_stream_work() {
        // CFMachPort + RunLoopSource
        let mut should_free = true;
        let mp = runloop::cf_mach_port_create(std::ptr::null(), std::ptr::null(), std::ptr::null(), &mut should_free);
        assert!(!mp.is_null());
        assert!(!should_free);
        assert_ne!(runloop::cf_mach_port_get_port(mp), 0);
        let rls = runloop::cf_mach_port_create_runloop_source(std::ptr::null(), mp, 0);
        assert!(!rls.is_null());
        let rl = runloop::cf_runloop_get_current();
        runloop::cf_runloop_add_source(rl, rls, cf_extra::K_CF_RUNLOOP_DEFAULT_MODE.0);
        assert!(runloop::cf_runloop_contains_source(rl, rls, cf_extra::K_CF_RUNLOOP_DEFAULT_MODE.0));
        runloop::cf_runloop_remove_source(rl, rls, cf_extra::K_CF_RUNLOOP_DEFAULT_MODE.0);
        runloop::cf_mach_port_invalidate(mp);
        assert!(runloop::cf_mach_port_create_runloop_source(std::ptr::null(), mp, 0).is_null());
        sysctl::cf_release(mp);

        // CFDictionaryGetValueIfPresent, CFHash, CFNumberIsFloatType, CFErrorGetDomain/TypeID
        let dict = cf::cf_dict_create_mutable(
            std::ptr::null(),
            4,
            &cf_extra::K_CF_TYPE_DICT_KEY_CALLBACKS as *const _ as *const c_void,
            &cf_extra::K_CF_TYPE_DICT_VALUE_CALLBACKS as *const _ as *const c_void,
        );
        let k1_c = CString::new("alpha").unwrap();
        let k1 = sysctl::cf_string_create_with_cstr(std::ptr::null(), k1_c.as_ptr(), 0x0800_0100);
        let k1_dup = sysctl::cf_string_create_with_cstr(std::ptr::null(), k1_c.as_ptr(), 0x0800_0100);
        assert_eq!(cf_extra::cf_hash(k1), cf_extra::cf_hash(k1_dup));
        cf::cf_dict_set_value(dict, k1, std::ptr::null());
        let mut out_val: *const c_void = 0x1234 as *const c_void;
        assert!(cf::cf_dict_get_value_if_present(dict, k1_dup, &mut out_val));
        assert!(out_val.is_null());
        let missing_c = CString::new("missing").unwrap();
        let missing_k = sysctl::cf_string_create_with_cstr(std::ptr::null(), missing_c.as_ptr(), 0x0800_0100);
        out_val = 0x5678 as *const c_void;
        assert!(!cf::cf_dict_get_value_if_present(dict, missing_k, &mut out_val));
        assert_eq!(out_val, 0x5678 as *const c_void);
        sysctl::cf_release(dict);

        let n_int = cf::cf_number_create(std::ptr::null(), 4, &42i64 as *const i64 as *const c_void);
        let n_flt = cf::cf_number_create(std::ptr::null(), 6, &3.5f64 as *const f64 as *const c_void);
        assert!(!cf::cf_number_is_float_type(n_int));
        assert!(cf::cf_number_is_float_type(n_flt));
        sysctl::cf_release(n_int);
        sysctl::cf_release(n_flt);

        let err = cf_extra::cf_error_create_internal("NSPOSIXErrorDomain", 2, "no entry");
        assert_eq!(cf_extra::cf_get_type_id(err), cf_extra::cf_error_get_type_id());
        let dom = cf_extra::cf_error_get_domain(err);
        assert!(!dom.is_null());
        let mut dom_buf = [0i8; 64];
        assert!(cf_extra::cf_string_get_cstring(dom, dom_buf.as_mut_ptr(), 64, 0x0800_0100));
        assert_eq!(unsafe { std::ffi::CStr::from_ptr(dom_buf.as_ptr()).to_str().unwrap() }, "NSPOSIXErrorDomain");
        sysctl::cf_release(err);

        // CFPreferencesGetAppBooleanValue
        let pref_k_c = CString::new("ObuntuTestBoolPref").unwrap();
        let pref_k = sysctl::cf_string_create_with_cstr(std::ptr::null(), pref_k_c.as_ptr(), 0x0800_0100);
        let mut exists = true;
        assert!(!cf::cf_preferences_get_app_boolean_value(pref_k, std::ptr::null(), &mut exists));
        assert!(!exists);
        cf::cf_preferences_set_app_value(pref_k, cf::K_CF_BOOLEAN_TRUE.0, std::ptr::null());
        assert!(cf::cf_preferences_get_app_boolean_value(pref_k, std::ptr::null(), &mut exists));
        assert!(exists);
        cf::cf_preferences_set_app_value(pref_k, std::ptr::null(), std::ptr::null());
        sysctl::cf_release(pref_k);

        // CFSet
        let set = cf::cf_set_create_mutable(
            std::ptr::null(),
            4,
            &cf_extra::K_CF_TYPE_DICT_KEY_CALLBACKS as *const _ as *const c_void,
        );
        cf::cf_set_add_value(set, k1);
        cf::cf_set_add_value(set, k1_dup);
        cf::cf_set_add_value(set, missing_k);
        assert_eq!(cf::cf_set_get_count(set), 2);
        assert!(cf::cf_set_contains_value(set, k1_dup));
        let mut vals = [std::ptr::null(); 2];
        cf::cf_set_get_values(set, vals.as_mut_ptr());
        assert!(!vals[0].is_null() && !vals[1].is_null());
        sysctl::cf_release(set);
        let vals_in = [k1 as *const c_void, k1_dup as *const c_void];
        let imm_set = cf::cf_set_create(
            std::ptr::null(),
            vals_in.as_ptr(),
            2,
            &cf_extra::K_CF_TYPE_DICT_KEY_CALLBACKS as *const _ as *const c_void,
        );
        assert_eq!(cf::cf_set_get_count(imm_set), 1);
        sysctl::cf_release(imm_set);
        sysctl::cf_release(k1);
        sysctl::cf_release(k1_dup);
        sysctl::cf_release(missing_k);
    }

    #[test]
    fn gcd_data_context_pthread_mach_and_io_ax_work() {
        use std::sync::atomic::{AtomicBool, Ordering};

        // dispatch_data_create / get_size / create_map / apply / os_retain / os_release
        let payload = b"ObuntuDispatchData";
        let dd = sync::dispatch_data_create(payload.as_ptr() as *const c_void, payload.len(), std::ptr::null_mut(), std::ptr::null());
        assert_eq!(sync::dispatch_data_get_size(dd), payload.len());
        let mut map_ptr = std::ptr::null();
        let mut map_len = 0usize;
        let mapped = sync::dispatch_data_create_map(dd, &mut map_ptr, &mut map_len);
        assert_eq!(map_len, payload.len());
        assert_eq!(unsafe { std::slice::from_raw_parts(map_ptr as *const u8, map_len) }, payload);

        #[repr(C)]
        struct TestApplyBlock {
            isa: *const c_void,
            flags: i32,
            reserved: i32,
            invoke: extern "C" fn(*mut c_void, *mut c_void, usize, *const c_void, usize) -> bool,
            seen_len: usize,
        }
        extern "C" fn apply_cb(blk: *mut c_void, _region: *mut c_void, offset: usize, _buf: *const c_void, sz: usize) -> bool {
            assert_eq!(offset, 0);
            unsafe { (*(blk as *mut TestApplyBlock)).seen_len = sz; }
            true
        }
        let mut blk = TestApplyBlock {
            isa: std::ptr::null(),
            flags: 0,
            reserved: 0,
            invoke: apply_cb,
            seen_len: 0,
        };
        assert!(sync::dispatch_data_apply(dd, &mut blk as *mut TestApplyBlock as *mut c_void));
        assert_eq!(blk.seen_len, payload.len());
        sync::os_release(mapped);
        sync::os_release(dd);

        // dispatch_queue_create_with_target + label + context + finalizer + walltime
        static FIN_CALLED: AtomicBool = AtomicBool::new(false);
        FIN_CALLED.store(false, Ordering::SeqCst);
        extern "C" fn on_fin(ctx: *mut c_void) {
            if ctx == (0xdead_beefusize as *mut c_void) {
                FIN_CALLED.store(true, Ordering::SeqCst);
            }
        }
        let qname = CString::new("com.obuntu.targetq").unwrap();
        let q = sync::dispatch_queue_create_with_target(qname.as_ptr(), std::ptr::null(), sync::dispatch_get_global_queue(0, 0));
        let lbl = unsafe { std::ffi::CStr::from_ptr(sync::dispatch_queue_get_label(q)).to_str().unwrap() };
        assert_eq!(lbl, "com.obuntu.targetq");
        sync::dispatch_set_context(q, 0xdead_beefusize as *mut c_void);
        assert_eq!(sync::dispatch_get_context(q), 0xdead_beefusize as *mut c_void);
        sync::dispatch_set_finalizer_f(q, Some(on_fin));
        let q2 = sync::os_retain(q);
        assert_eq!(q2, q);
        sync::os_release(q2);
        assert!(!FIN_CALLED.load(Ordering::SeqCst));
        sync::os_release(q);
        assert!(FIN_CALLED.load(Ordering::SeqCst));
        assert!(sync::dispatch_walltime(std::ptr::null(), 1_000_000) > 1);

        // pthread_cond_timedwait_relative_np + qos override + mutexattr_setpolicy_np + pthread_from_mach_thread_np
        let mut mattr = [0u64; 2];
        let mattr_ptr = mattr.as_mut_ptr() as *mut u8;
        assert_eq!(pthread_sync::darwin_pthread_mutexattr_init(mattr_ptr), 0);
        assert_eq!(pthread_sync::darwin_pthread_mutexattr_setpolicy_np(mattr_ptr, 1), 0);
        let mut mtx = [0u64; 8];
        let mut cond = [0u64; 6];
        let mtx_ptr = mtx.as_mut_ptr() as *mut u8;
        let cond_ptr = cond.as_mut_ptr() as *mut u8;
        assert_eq!(pthread_sync::darwin_pthread_mutex_init(mtx_ptr, mattr_ptr as *const u8), 0);
        assert_eq!(pthread_sync::darwin_pthread_cond_init(cond_ptr, std::ptr::null()), 0);
        assert_eq!(pthread_sync::darwin_pthread_mutex_lock(mtx_ptr), 0);
        let rel = pthread_sync::Timespec { tv_sec: 0, tv_nsec: 15_000_000 }; // 15ms
        let rc = pthread_sync::darwin_pthread_cond_timedwait_relative_np(cond_ptr, mtx_ptr, &rel);
        assert_eq!(rc, 60); // DARWIN_ETIMEDOUT
        assert_eq!(pthread_sync::darwin_pthread_mutex_unlock(mtx_ptr), 0);

        let ov = pthread_sync::darwin_pthread_override_qos_class_start_np(std::ptr::null_mut(), 0x21, 0);
        assert!(!ov.is_null());
        assert_eq!(pthread_sync::darwin_pthread_override_qos_class_end_np(ov), 0);

        let self_pt = threads::current() as *mut c_void;
        let mthread = mach_sys::darwin_pthread_mach_thread_np(self_pt);
        assert_eq!(mach_sys::darwin_pthread_from_mach_thread_np(mthread), self_pt);

        // Mach task_threads, host_processor_info, exception ports, vm_read_overwrite
        let mut tlist = std::ptr::null_mut();
        let mut tcnt = 0u32;
        assert_eq!(mach_sys::darwin_task_threads(1, &mut tlist, &mut tcnt), 0);
        assert!(tcnt >= 1 && !tlist.is_null());
        assert_eq!(mach_sys::darwin_mach_vm_deallocate(1, tlist as u64, (tcnt as u64) * 4), 0);

        let mut ncpu = 0u32;
        let mut pinfo = std::ptr::null_mut();
        let mut pcnt = 0u32;
        assert_eq!(mach_sys::darwin_host_processor_info(3, 2, &mut ncpu, &mut pinfo, &mut pcnt), 0);
        assert!(ncpu >= 1 && pcnt == ncpu * 4 && !pinfo.is_null());
        assert_eq!(mach_sys::darwin_mach_vm_deallocate(1, pinfo as u64, (pcnt as u64) * 4), 0);

        let src_bytes = [1u8, 2, 3, 4, 5, 6, 7, 8];
        let mut dst_bytes = [0u8; 8];
        let mut out_sz = 0u64;
        assert_eq!(
            mach_sys::darwin_mach_vm_read_overwrite(
                1,
                src_bytes.as_ptr() as u64,
                8,
                dst_bytes.as_mut_ptr() as u64,
                &mut out_sz,
            ),
            0
        );
        assert_eq!(out_sz, 8);
        assert_eq!(dst_bytes, src_bytes);

        // IOKit / SystemConfiguration / Accessibility / FSEvents
        let mut assertions = std::ptr::null_mut();
        assert_eq!(io_ax::io_pm_copy_assertions_by_process(&mut assertions), 0);
        assert!(!assertions.is_null());
        sysctl::cf_release(assertions);

        let mut uid = u32::MAX;
        let mut gid = u32::MAX;
        let user_cf = io_ax::sc_dynamic_store_copy_console_user(std::ptr::null(), &mut uid, &mut gid);
        assert!(sysctl::cf_string_get_length(user_cf) > 0);
        assert_ne!(uid, u32::MAX);
        assert_ne!(gid, u32::MAX);
        sysctl::cf_release(user_cf);

        let ax_app = io_ax::ax_ui_element_create_application(12345);
        let mut got_pid = 0;
        assert_eq!(io_ax::ax_ui_element_get_pid(ax_app, &mut got_pid), 0);
        assert_eq!(got_pid, 12345);
        sysctl::cf_release(ax_app);

        let mut ax_obs = std::ptr::null_mut();
        assert_eq!(io_ax::ax_observer_create(12345, std::ptr::null(), &mut ax_obs), 0);
        assert!(!io_ax::ax_observer_get_run_loop_source(ax_obs).is_null());
        sysctl::cf_release(ax_obs);

        let rect: [f64; 4] = [10.0, 20.0, 300.0, 400.0];
        let ax_val = io_ax::ax_value_create(3, rect.as_ptr() as *const c_void);
        assert_eq!(io_ax::ax_value_get_type(ax_val), 3);
        assert_eq!(cf_extra::cf_get_type_id(ax_val), io_ax::ax_value_get_type_id());
        let mut rect_out = [0.0f64; 4];
        assert!(io_ax::ax_value_get_value(ax_val, 3, rect_out.as_mut_ptr() as *mut c_void));
        assert_eq!(rect_out, rect);
        assert!(!io_ax::ax_value_get_value(ax_val, 1, rect_out.as_mut_ptr() as *mut c_void));
        sysctl::cf_release(ax_val);

    }

    #[test]
    fn gcd_block_refcount_copy_release_and_serial_queue_strict_fifo() {
        use std::sync::atomic::{AtomicI32, AtomicUsize, Ordering};
        use std::sync::Mutex;

        // 1. Verify dispatch_block_create sets BLOCK_NEEDS_FREE | 2 on stack block,
        //    and re-copying a heap block bumps refcount without re-mallocing or double copy_helper.
        static COPY_CALLS: AtomicUsize = AtomicUsize::new(0);
        static DISPOSE_CALLS: AtomicUsize = AtomicUsize::new(0);
        static INVOKE_CALLS: AtomicUsize = AtomicUsize::new(0);
        COPY_CALLS.store(0, Ordering::SeqCst);
        DISPOSE_CALLS.store(0, Ordering::SeqCst);
        INVOKE_CALLS.store(0, Ordering::SeqCst);

        #[repr(C)]
        struct TestDesc {
            reserved: usize,
            size: usize,
            copy_helper: extern "C" fn(*mut c_void, *const c_void),
            dispose_helper: extern "C" fn(*mut c_void),
        }
        #[repr(C)]
        struct TestStackBlock {
            isa: *const c_void,
            flags: i32,
            reserved: i32,
            invoke: extern "C" fn(*mut c_void),
            desc: *const TestDesc,
            payload: u64,
        }
        extern "C" fn on_copy(_dst: *mut c_void, _src: *const c_void) {
            COPY_CALLS.fetch_add(1, Ordering::SeqCst);
        }
        extern "C" fn on_dispose(_blk: *mut c_void) {
            DISPOSE_CALLS.fetch_add(1, Ordering::SeqCst);
        }
        extern "C" fn on_invoke(_blk: *mut c_void) {
            INVOKE_CALLS.fetch_add(1, Ordering::SeqCst);
        }
        static DESC: TestDesc = TestDesc {
            reserved: 0,
            size: std::mem::size_of::<TestStackBlock>(),
            copy_helper: on_copy,
            dispose_helper: on_dispose,
        };
        let mut stack_blk = TestStackBlock {
            isa: std::ptr::null(),
            flags: 1 << 25, // BLOCK_HAS_COPY_DISPOSE (stack block, no BLOCK_NEEDS_FREE)
            reserved: 0,
            invoke: on_invoke,
            desc: &DESC as *const TestDesc,
            payload: 0x1234_5678,
        };
        let heap1 = sync::block_copy(&mut stack_blk as *mut TestStackBlock as *mut c_void);
        assert_ne!(heap1, &mut stack_blk as *mut TestStackBlock as *mut c_void);
        assert_eq!(COPY_CALLS.load(Ordering::SeqCst), 1);
        let flags1 = unsafe { (&*((heap1 as *const u8).add(8) as *const AtomicI32)).load(Ordering::SeqCst) };
        assert_ne!(flags1 & (1 << 24), 0, "heap block must have BLOCK_NEEDS_FREE");
        assert_eq!(flags1 & 0xfffe, 2, "initial heap refcount must be 2 (1 ref)");

        // Second copy of ALREADY heap block MUST return same pointer & bump refcount to 4 without copy_helper!
        let heap2 = sync::block_copy(heap1);
        assert_eq!(heap2, heap1);
        assert_eq!(COPY_CALLS.load(Ordering::SeqCst), 1);
        let flags2 = unsafe { (&*((heap1 as *const u8).add(8) as *const AtomicI32)).load(Ordering::SeqCst) };
        assert_eq!(flags2 & 0xfffe, 4, "second copy must bump refcount to 4 (2 refs)");

        // Dispatch async onto serial queue: dispatch_async_block copies (rc -> 6), runs, releases (rc -> 4)
        let qname = CString::new("com.obuntu.fifo.test").unwrap();
        let sq = sync::dispatch_queue_create(qname.as_ptr(), std::ptr::null()); // serial!
        work_blocks::dispatch_async(sq, heap1);
        // Wait for block to run via serial barrier sync
        extern "C" fn noop(_ctx: *mut c_void) {}
        sync::dispatch_sync_f(sq, std::ptr::null_mut(), noop);
        assert_eq!(INVOKE_CALLS.load(Ordering::SeqCst), 1);
        assert_eq!(DISPOSE_CALLS.load(Ordering::SeqCst), 0);

        // Release our two references -> dispose runs exactly once on final release
        sync::block_release(heap2);
        assert_eq!(DISPOSE_CALLS.load(Ordering::SeqCst), 0);
        sync::block_release(heap1);
        assert_eq!(DISPOSE_CALLS.load(Ordering::SeqCst), 1);

        // 2. Strict FIFO ordering on serial DispatchQueue across 100 async submissions
        static FIFO_ORDER: std::sync::OnceLock<Mutex<Vec<usize>>> = std::sync::OnceLock::new();
        let vec_lock = FIFO_ORDER.get_or_init(|| Mutex::new(Vec::new()));
        vec_lock.lock().unwrap().clear();
        extern "C" fn push_idx(ctx: *mut c_void) {
            let idx = ctx as usize;
            FIFO_ORDER.get().unwrap().lock().unwrap().push(idx);
        }
        for i in 0..100usize {
            sync::dispatch_async_f(sq, i as *mut c_void, push_idx);
        }
        let done_sem = sync::dispatch_semaphore_create(0);
        extern "C" fn sig_done(ctx: *mut c_void) {
            sync::dispatch_semaphore_signal(ctx);
        }
        sync::dispatch_async_f(sq, done_sem, sig_done);
        assert_eq!(sync::dispatch_semaphore_wait(done_sem, sync::dispatch_time(0, 5_000_000_000)), 0);
        let recorded = vec_lock.lock().unwrap().clone();
        let expected: Vec<usize> = (0..100).collect();
        assert_eq!(recorded, expected, "serial DispatchQueue must execute strictly FIFO");

        sync::dispatch_release(done_sem);
        sync::dispatch_release(sq);
    }

    #[test]
    fn cross_client_mach_ipc_broker_bootstrap_complex_ports_and_ool() {
        use mach_ipc_broker::{
            BrokerClient, BOOTSTRAP_UNKNOWN_SERVICE, MACH_MSGH_BITS_COMPLEX,
            MACH_MSG_SUCCESS, MACH_MSG_TYPE_COPY_SEND, MACH_MSG_TYPE_MAKE_SEND,
            MACH_RCV_MSG, MACH_RCV_TIMED_OUT, MACH_RCV_TIMEOUT, MACH_SEND_MSG,
        };

        let tmp_dir = std::env::temp_dir().join(format!(
            "obuntu_mach_broker_test_{}_{}",
            std::process::id(),
            mach_ipc::mach_absolute_time()
        ));
        let _ = std::fs::remove_dir_all(&tmp_dir);

        // Two completely separate BrokerClients (separate AF_UNIX connections & broker task namespaces,
        // identical to parent MSTeams <-> child WebView2 or Spotify <-> Helper).
        let server = BrokerClient::connect_at(&tmp_dir).expect("server broker connect");
        let client = BrokerClient::connect_at(&tmp_dir).expect("client broker connect");

        // Unknown service must return BOOTSTRAP_UNKNOWN_SERVICE
        assert_eq!(client.bootstrap_look_up("com.obuntu.nonexistent"), Err(BOOTSTRAP_UNKNOWN_SERVICE));

        // 1. Server checks in a Mojo bootstrap service; client looks it up
        let srv_port = server.bootstrap_check_in("com.obuntu.teams.mojo").expect("check_in");
        assert!(server.port_evfd(srv_port).is_some());
        let cli_send_port = client.bootstrap_look_up("com.obuntu.teams.mojo").expect("look_up");

        // 2. Client allocates its own reply port and sends a COMPLEX Mach message carrying:
        //    - Descriptor 0: MACH_MSG_PORT_DESCRIPTOR (COPY_SEND of client's reply port)
        //    - Descriptor 1: MACH_MSG_OOL_DESCRIPTOR (out-of-line bytes via memfd + SCM_RIGHTS)
        let cli_reply_port = client.port_allocate().expect("client reply port");
        let ool_payload = b"CrossProcessMojoOOLPayload-1234567890";

        // Build exact 64-bit Darwin complex message:
        //   0..24:  mach_msg_header_t
        //   24..28: msgh_descriptor_count = 2
        //   28..40: mach_msg_port_descriptor_t (12B)
        //   40..56: mach_msg_ool_descriptor_t  (16B)
        //   56..64: inline payload ("MOJOTEST")
        let mut tx = [0u8; 64];
        tx[0..4].copy_from_slice(&(MACH_MSGH_BITS_COMPLEX | MACH_MSG_TYPE_COPY_SEND).to_le_bytes());
        tx[4..8].copy_from_slice(&64u32.to_le_bytes());
        tx[8..12].copy_from_slice(&cli_send_port.to_le_bytes());
        tx[20..24].copy_from_slice(&0x4d4f_4a4fu32.to_le_bytes()); // msgh_id
        tx[24..28].copy_from_slice(&2u32.to_le_bytes()); // 2 descriptors
        // Port descriptor at 28..40
        tx[28..32].copy_from_slice(&cli_reply_port.to_le_bytes());
        tx[38] = MACH_MSG_TYPE_MAKE_SEND as u8;
        tx[39] = 0; // MACH_MSG_PORT_DESCRIPTOR
        // OOL descriptor at 40..56
        tx[40..48].copy_from_slice(&(ool_payload.as_ptr() as u64).to_le_bytes());
        tx[48] = 0; // deallocate = false
        tx[51] = 1; // MACH_MSG_OOL_DESCRIPTOR
        tx[52..56].copy_from_slice(&(ool_payload.len() as u32).to_le_bytes());
        // Inline bytes at 56..64
        tx[56..64].copy_from_slice(b"MOJOTEST");

        assert_eq!(
            client.mach_msg(tx.as_mut_ptr(), MACH_SEND_MSG, 64, 0, 0, 0),
            MACH_MSG_SUCCESS
        );

        // 3. Server receives the complex message
        let mut rx = [0u8; 128];
        assert_eq!(
            server.mach_msg(rx.as_mut_ptr(), MACH_RCV_MSG | MACH_RCV_TIMEOUT, 0, 128, srv_port, 1000),
            MACH_MSG_SUCCESS
        );
        assert_eq!(u32::from_le_bytes(rx[20..24].try_into().unwrap()), 0x4d4f_4a4f);
        assert_eq!(&rx[56..64], b"MOJOTEST");

        // Verify transferred OOL memory via memfd mmap
        let ool_addr = u64::from_le_bytes(rx[40..48].try_into().unwrap());
        let ool_size = u32::from_le_bytes(rx[52..56].try_into().unwrap());
        assert_ne!(ool_addr, 0);
        assert_eq!(ool_size as usize, ool_payload.len());
        let got_ool = unsafe { std::slice::from_raw_parts(ool_addr as *const u8, ool_size as usize) };
        assert_eq!(got_ool, ool_payload);
        assert_eq!(mach_ipc::mach_vm_deallocate(1, ool_addr, ool_size as u64), 0);

        // Extract transferred port right in server's namespace and reply back to client!
        let srv_reply_right = u32::from_le_bytes(rx[28..32].try_into().unwrap());
        assert!(srv_reply_right >= mach_ipc_broker::IPC_NAME_BASE);
        let mut reply_tx = [0u8; 32];
        reply_tx[0..4].copy_from_slice(&MACH_MSG_TYPE_COPY_SEND.to_le_bytes());
        reply_tx[4..8].copy_from_slice(&32u32.to_le_bytes());
        reply_tx[8..12].copy_from_slice(&srv_reply_right.to_le_bytes());
        reply_tx[20..24].copy_from_slice(&9001u32.to_le_bytes());
        reply_tx[24..32].copy_from_slice(b"PONG1234");
        assert_eq!(
            server.mach_msg(reply_tx.as_mut_ptr(), MACH_SEND_MSG, 32, 0, 0, 0),
            MACH_MSG_SUCCESS
        );

        let mut reply_rx = [0u8; 64];
        assert_eq!(
            client.mach_msg(reply_rx.as_mut_ptr(), MACH_RCV_MSG | MACH_RCV_TIMEOUT, 0, 64, cli_reply_port, 1000),
            MACH_MSG_SUCCESS
        );
        assert_eq!(u32::from_le_bytes(reply_rx[20..24].try_into().unwrap()), 9001);
        assert_eq!(&reply_rx[24..32], b"PONG1234");

        // 4. Empty queue timeout returns MACH_RCV_TIMED_OUT cleanly via eventfd poll
        assert_eq!(
            client.mach_msg(reply_rx.as_mut_ptr(), MACH_RCV_MSG | MACH_RCV_TIMEOUT, 0, 64, cli_reply_port, 10),
            MACH_RCV_TIMED_OUT
        );

        // 5. bootstrap_register + bootstrap_look_up across clients
        let reg_port = server.port_allocate().expect("reg_port");
        assert_eq!(server.bootstrap_register("com.obuntu.spotify.helper", reg_port), 0);
        let looked_up = client.bootstrap_look_up("com.obuntu.spotify.helper").expect("look_up registered");
        assert!(looked_up >= mach_ipc_broker::IPC_NAME_BASE);

        let _ = std::fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn chromium_waitable_event_mach_port_lifecycle_and_concurrency() {
        use crate::mach_ipc::{
            mach_msg, mach_port_construct, mach_port_deallocate, mach_port_destruct,
            mach_port_insert_right, mach_port_set_attributes, MachMsgHeader, MachPortOptions,
            KERN_SUCCESS, MACH_MSG_SUCCESS, MACH_RCV_INVALID_NAME, MACH_RCV_TIMED_OUT,
            MACH_RCV_TOO_LARGE, MACH_SEND_TIMED_OUT,
        };
        use crate::mach_ipc_broker::{
            MACH_MSG_TYPE_COPY_SEND, MACH_MSG_TYPE_MAKE_SEND, MACH_RCV_LARGE, MACH_RCV_MSG,
            MACH_RCV_TIMEOUT, MACH_SEND_MSG, MACH_SEND_TIMEOUT, MPO_INSERT_SEND_RIGHT, MPO_QLIMIT,
        };

        // 1. Construct port just like Chromium WaitableEvent(AUTOMATIC): qlimit=1 + send right.
        let opts = MachPortOptions {
            flags: MPO_QLIMIT | MPO_INSERT_SEND_RIGHT,
            mpl_qlimit: 1,
        };
        let mut port = 0u32;
        assert_eq!(
            mach_port_construct(1, &opts as *const MachPortOptions as *const c_void, 0, &mut port),
            KERN_SUCCESS
        );
        assert!(mach_ipc::is_allocated_ipc_port(port));

        // 2. Insert an extra send right and call mach_port_deallocate twice:
        //    receive right MUST remain alive (must NOT cause MACH_RCV_INVALID_NAME)!
        assert_eq!(mach_port_insert_right(1, port, port, MACH_MSG_TYPE_MAKE_SEND), KERN_SUCCESS);
        assert_eq!(mach_port_deallocate(1, port), KERN_SUCCESS);
        assert_eq!(mach_port_deallocate(1, port), KERN_SUCCESS);

        let mut rcv_buf = [0u8; 32];
        assert_eq!(
            mach_msg(
                rcv_buf.as_mut_ptr() as *mut MachMsgHeader,
                MACH_RCV_MSG | MACH_RCV_TIMEOUT,
                0,
                32,
                port,
                5,
                0,
            ),
            MACH_RCV_TIMED_OUT
        );

        // 3. Re-insert send right, Signal() twice with MACH_SEND_TIMEOUT:
        //    first succeeds, second hits qlimit=1 and returns MACH_SEND_TIMED_OUT (0x1000_0004).
        assert_eq!(mach_port_insert_right(1, port, port, MACH_MSG_TYPE_MAKE_SEND), KERN_SUCCESS);
        let mut send_hdr = MachMsgHeader {
            msgh_bits: MACH_MSG_TYPE_COPY_SEND,
            msgh_size: 24,
            msgh_remote_port: port,
            msgh_local_port: 0,
            msgh_voucher_port: 0,
            msgh_id: 0,
        };
        assert_eq!(
            mach_msg(&mut send_hdr, MACH_SEND_MSG | MACH_SEND_TIMEOUT, 24, 0, 0, 0, 0),
            MACH_MSG_SUCCESS
        );
        assert_eq!(
            mach_msg(&mut send_hdr, MACH_SEND_MSG | MACH_SEND_TIMEOUT, 24, 0, 0, 0, 0),
            MACH_SEND_TIMED_OUT
        );

        // 4. MANUAL-style peek with MACH_RCV_LARGE + rcv_size=0 returns MACH_RCV_TOO_LARGE
        //    WITHOUT consuming the queued message; subsequent 32-byte receive consumes it.
        assert_eq!(
            mach_msg(
                rcv_buf.as_mut_ptr() as *mut MachMsgHeader,
                MACH_RCV_MSG | MACH_RCV_LARGE | MACH_RCV_TIMEOUT,
                0,
                0,
                port,
                0,
                0,
            ),
            MACH_RCV_TOO_LARGE
        );
        assert_eq!(
            mach_msg(
                rcv_buf.as_mut_ptr() as *mut MachMsgHeader,
                MACH_RCV_MSG | MACH_RCV_TIMEOUT,
                0,
                32,
                port,
                0,
                0,
            ),
            MACH_MSG_SUCCESS
        );

        // 5. Concurrent multi-threaded TimedWait + Signal on the same process BrokerClient.
        let waiter = std::thread::spawn(move || {
            let mut buf = [0u8; 32];
            mach_msg(
                buf.as_mut_ptr() as *mut MachMsgHeader,
                MACH_RCV_MSG | MACH_RCV_TIMEOUT,
                0,
                32,
                port,
                2000,
                0,
            )
        });
        std::thread::sleep(std::time::Duration::from_millis(15));
        assert_eq!(
            mach_msg(&mut send_hdr, MACH_SEND_MSG | MACH_SEND_TIMEOUT, 24, 0, 0, 0, 0),
            MACH_MSG_SUCCESS
        );
        assert_eq!(waiter.join().unwrap(), MACH_MSG_SUCCESS);

        // 6. mach_port_set_attributes(MACH_PORT_LIMITS_INFO) raises qlimit to 2.
        let new_qlimit = 2u32;
        assert_eq!(
            mach_port_set_attributes(1, port, 1, &new_qlimit as *const u32 as *const c_void, 1),
            KERN_SUCCESS
        );
        assert_eq!(mach_msg(&mut send_hdr, MACH_SEND_MSG | MACH_SEND_TIMEOUT, 24, 0, 0, 0, 0), MACH_MSG_SUCCESS);
        assert_eq!(mach_msg(&mut send_hdr, MACH_SEND_MSG | MACH_SEND_TIMEOUT, 24, 0, 0, 0, 0), MACH_MSG_SUCCESS);
        assert_eq!(mach_msg(&mut send_hdr, MACH_SEND_MSG | MACH_SEND_TIMEOUT, 24, 0, 0, 0, 0), MACH_SEND_TIMED_OUT);

        // 7. mach_port_destruct destroys the receive right; subsequent recv returns MACH_RCV_INVALID_NAME.
        assert_eq!(mach_port_destruct(1, port, -1, 0), KERN_SUCCESS);
        assert_eq!(
            mach_msg(
                rcv_buf.as_mut_ptr() as *mut MachMsgHeader,
                MACH_RCV_MSG | MACH_RCV_TIMEOUT,
                0,
                32,
                port,
                0,
                0,
            ),
            MACH_RCV_INVALID_NAME
        );
    }

    #[test]
    fn darwin_xattr_and_strerror_errno_translation() {
        // 1. Errno bidirectional mapping for xattr & common BSD errors
        assert_eq!(sysctl::linux_to_darwin_errno(61), 93); // ENODATA -> ENOATTR
        assert_eq!(sysctl::linux_to_darwin_errno(95), 45); // EOPNOTSUPP -> ENOTSUP
        assert_eq!(sysctl::darwin_to_linux_errno(93), 61);
        assert_eq!(sysctl::darwin_to_linux_errno(45), 95);

        // 2. Darwin strerror & POSIX XSI strerror_r
        let s93 = unsafe { std::ffi::CStr::from_ptr(posix::darwin_strerror(93)).to_str().unwrap() };
        assert_eq!(s93, "Attribute not found");
        let s45 = unsafe { std::ffi::CStr::from_ptr(posix::darwin_strerror(45)).to_str().unwrap() };
        assert_eq!(s45, "Operation not supported");

        let mut msg_buf = [0i8; 64];
        assert_eq!(posix::darwin_strerror_r(93, msg_buf.as_mut_ptr(), msg_buf.len()), 0);
        assert_eq!(unsafe { std::ffi::CStr::from_ptr(msg_buf.as_ptr()).to_str().unwrap() }, "Attribute not found");
        assert_eq!(posix::darwin_strerror_r(45, msg_buf.as_mut_ptr(), msg_buf.len()), 0);
        assert_eq!(unsafe { std::ffi::CStr::from_ptr(msg_buf.as_ptr()).to_str().unwrap() }, "Operation not supported");
        // Tiny buffer returns ERANGE (34)
        let mut tiny = [0i8; 4];
        assert_eq!(posix::darwin_strerror_r(93, tiny.as_mut_ptr(), tiny.len()), 34);

        // 3. Test Crashpad's exact getxattr/setxattr/listxattr/removexattr call pattern
        //    First on a file in a workspace/disk directory (likely ext4/btrfs with user xattr support)
        //    and also verify missing/unsupported errnos are ALWAYS translated to Darwin 93 or 45 (never Linux 61 or 95).
        let test_path = std::env::temp_dir().join(format!("obuntu_xattr_test_{}", std::process::id()));
        std::fs::write(&test_path, b"crashpad").unwrap();
        let cpath = CString::new(test_path.to_string_lossy().as_ref()).unwrap();
        let attr = CString::new("org.chromium.crashpad.database.initialized").unwrap();

        let sz = posix::darwin_getxattr(cpath.as_ptr(), attr.as_ptr(), std::ptr::null_mut(), 0, 0, 0);
        assert_eq!(sz, -1);
        let e = unsafe { *darwin_error() };
        assert!(
            e == 93 || e == 45,
            "expected Darwin ENOATTR (93) or ENOTSUP (45), got {e} (must not be Linux 61/95)"
        );

        // If the filesystem supports user xattrs, test full set -> get -> list -> remove -> ENOATTR round-trip.
        let val = b"1";
        let set_rc = posix::darwin_setxattr(
            cpath.as_ptr(),
            attr.as_ptr(),
            val.as_ptr() as *const c_void,
            val.len(),
            0,
            0,
        );
        if set_rc == 0 {
            let mut out = [0u8; 16];
            let got = posix::darwin_getxattr(
                cpath.as_ptr(),
                attr.as_ptr(),
                out.as_mut_ptr() as *mut c_void,
                out.len(),
                0,
                0,
            );
            assert_eq!(got, 1);
            assert_eq!(&out[..1], b"1");

            let list_len = posix::darwin_listxattr(cpath.as_ptr(), std::ptr::null_mut(), 0, 0);
            assert!(list_len > 0);
            let mut lbuf = vec![0i8; list_len as usize];
            let list_got = posix::darwin_listxattr(cpath.as_ptr(), lbuf.as_mut_ptr(), lbuf.len(), 0);
            assert_eq!(list_got, list_len);
            let lbytes: Vec<u8> = lbuf.iter().map(|&b| b as u8).collect();
            assert!(
                lbytes.split(|&b| b == 0).any(|s| s == b"org.chromium.crashpad.database.initialized"),
                "listxattr must strip Linux user. prefix"
            );

            assert_eq!(posix::darwin_removexattr(cpath.as_ptr(), attr.as_ptr(), 0), 0);
            assert_eq!(posix::darwin_getxattr(cpath.as_ptr(), attr.as_ptr(), std::ptr::null_mut(), 0, 0, 0), -1);
            assert_eq!(unsafe { *darwin_error() }, 93); // Darwin ENOATTR
        } else {
            let set_e = unsafe { *darwin_error() };
            assert_eq!(set_e, 45, "unsupported fs setxattr must report Darwin ENOTSUP (45), got {set_e}");
        }
        let _ = std::fs::remove_file(&test_path);
    }

    #[test]
    fn mach_port_set_insert_extract_move_and_multiplexed_recv() {
        use crate::mach_ipc::{
            mach_msg, mach_port_allocate, mach_port_destruct, mach_port_extract_member,
            mach_port_insert_member, mach_port_insert_right, mach_port_mod_refs,
            mach_port_move_member, mach_port_type, MachMsgHeader, KERN_SUCCESS, MACH_MSG_SUCCESS,
            MACH_RCV_INVALID_NAME, MACH_RCV_TIMED_OUT,
        };
        use crate::mach_ipc_broker::{
            MACH_MSG_TYPE_COPY_SEND, MACH_MSG_TYPE_MAKE_SEND, MACH_PORT_RIGHT_PORT_SET,
            MACH_PORT_RIGHT_RECEIVE, MACH_PORT_TYPE_PORT_SET, MACH_RCV_MSG, MACH_RCV_TIMEOUT,
            MACH_SEND_MSG,
        };

        let mut syms = HashMap::new();
        register_symbols(&mut syms);
        assert!(syms.contains_key("_mach_port_insert_member"));
        assert!(syms.contains_key("_mach_port_extract_member"));
        assert!(syms.contains_key("_mach_port_move_member"));

        // 1. Allocate a port set + two member receive ports
        let mut pset = 0u32;
        let mut pset2 = 0u32;
        let mut port_a = 0u32;
        let mut port_b = 0u32;
        assert_eq!(mach_port_allocate(1, MACH_PORT_RIGHT_PORT_SET, &mut pset), KERN_SUCCESS);
        assert_eq!(mach_port_allocate(1, MACH_PORT_RIGHT_PORT_SET, &mut pset2), KERN_SUCCESS);
        assert_eq!(mach_port_allocate(1, MACH_PORT_RIGHT_RECEIVE, &mut port_a), KERN_SUCCESS);
        assert_eq!(mach_port_allocate(1, MACH_PORT_RIGHT_RECEIVE, &mut port_b), KERN_SUCCESS);
        assert_eq!(mach_port_insert_right(1, port_a, port_a, MACH_MSG_TYPE_MAKE_SEND), KERN_SUCCESS);
        assert_eq!(mach_port_insert_right(1, port_b, port_b, MACH_MSG_TYPE_MAKE_SEND), KERN_SUCCESS);

        // Verify mach_port_type reports MACH_PORT_TYPE_PORT_SET (0x8_0000)
        let mut ptype = 0u32;
        assert_eq!(mach_port_type(1, pset, &mut ptype), KERN_SUCCESS);
        assert_eq!(ptype, MACH_PORT_TYPE_PORT_SET);

        // 2. Empty port set times out cleanly
        let mut rcv = [0u8; 64];
        assert_eq!(
            mach_msg(
                rcv.as_mut_ptr() as *mut MachMsgHeader,
                MACH_RCV_MSG | MACH_RCV_TIMEOUT,
                0,
                64,
                pset,
                10,
                0,
            ),
            MACH_RCV_TIMED_OUT
        );

        // 3. Queue a message on port_a BEFORE inserting into pset; insert wakes pset immediately
        let mut send_a = MachMsgHeader {
            msgh_bits: MACH_MSG_TYPE_COPY_SEND,
            msgh_size: 24,
            msgh_remote_port: port_a,
            msgh_local_port: 0,
            msgh_voucher_port: 0,
            msgh_id: 1001,
        };
        assert_eq!(mach_msg(&mut send_a, MACH_SEND_MSG, 24, 0, 0, 0, 0), MACH_MSG_SUCCESS);
        assert_eq!(mach_port_insert_member(1, port_a, pset), KERN_SUCCESS);
        assert_eq!(mach_port_insert_member(1, port_b, pset), KERN_SUCCESS);

        assert_eq!(
            mach_msg(
                rcv.as_mut_ptr() as *mut MachMsgHeader,
                MACH_RCV_MSG | MACH_RCV_TIMEOUT,
                0,
                64,
                pset,
                100,
                0,
            ),
            MACH_MSG_SUCCESS
        );
        let hdr_a = unsafe { &*(rcv.as_ptr() as *const MachMsgHeader) };
        assert_eq!(hdr_a.msgh_local_port, port_a);
        assert_eq!(hdr_a.msgh_id, 1001);

        // 4. Blocking receive on pset woken from another thread sending to port_b
        let waiter = std::thread::spawn(move || {
            let mut buf = [0u8; 64];
            let rc = mach_msg(
                buf.as_mut_ptr() as *mut MachMsgHeader,
                MACH_RCV_MSG | MACH_RCV_TIMEOUT,
                0,
                64,
                pset,
                2000,
                0,
            );
            let h = unsafe { &*(buf.as_ptr() as *const MachMsgHeader) };
            (rc, h.msgh_local_port, h.msgh_id)
        });
        std::thread::sleep(std::time::Duration::from_millis(15));
        let mut send_b = MachMsgHeader {
            msgh_bits: MACH_MSG_TYPE_COPY_SEND,
            msgh_size: 24,
            msgh_remote_port: port_b,
            msgh_local_port: 0,
            msgh_voucher_port: 0,
            msgh_id: 2002,
        };
        assert_eq!(mach_msg(&mut send_b, MACH_SEND_MSG, 24, 0, 0, 0, 0), MACH_MSG_SUCCESS);
        assert_eq!(waiter.join().unwrap(), (MACH_MSG_SUCCESS, port_b, 2002));

        // 5. Move port_b to pset2 and extract port_a from pset
        assert_eq!(mach_port_move_member(1, port_b, pset2), KERN_SUCCESS);
        assert_eq!(mach_port_extract_member(1, port_a, pset), KERN_SUCCESS);
        assert_eq!(mach_msg(&mut send_b, MACH_SEND_MSG, 24, 0, 0, 0, 0), MACH_MSG_SUCCESS);
        // pset should now time out; pset2 should receive port_b's message!
        assert_eq!(
            mach_msg(
                rcv.as_mut_ptr() as *mut MachMsgHeader,
                MACH_RCV_MSG | MACH_RCV_TIMEOUT,
                0,
                64,
                pset,
                5,
                0,
            ),
            MACH_RCV_TIMED_OUT
        );
        assert_eq!(
            mach_msg(
                rcv.as_mut_ptr() as *mut MachMsgHeader,
                MACH_RCV_MSG | MACH_RCV_TIMEOUT,
                0,
                64,
                pset2,
                100,
                0,
            ),
            MACH_MSG_SUCCESS
        );
        let hdr_b = unsafe { &*(rcv.as_ptr() as *const MachMsgHeader) };
        assert_eq!(hdr_b.msgh_local_port, port_b);

        // 6. Destroy pset via mach_port_mod_refs(PORT_SET, -1)
        assert_eq!(mach_port_mod_refs(1, pset, MACH_PORT_RIGHT_PORT_SET, -1), KERN_SUCCESS);
        assert_eq!(
            mach_msg(
                rcv.as_mut_ptr() as *mut MachMsgHeader,
                MACH_RCV_MSG | MACH_RCV_TIMEOUT,
                0,
                64,
                pset,
                5,
                0,
            ),
            MACH_RCV_INVALID_NAME
        );
        assert_eq!(mach_port_mod_refs(1, pset2, MACH_PORT_RIGHT_PORT_SET, -1), KERN_SUCCESS);
        assert_eq!(mach_port_destruct(1, port_a, -1, 0), KERN_SUCCESS);
        assert_eq!(mach_port_destruct(1, port_b, -1, 0), KERN_SUCCESS);
    }

    #[test]
    fn mach_audit_trailer_dispatch_source_mach_recv_and_crt_pthread_attr() {
        use crate::mach_ipc::{
            mach_msg, mach_port_allocate, mach_port_destruct, mach_port_insert_right,
            MachMsgHeader, KERN_SUCCESS, MACH_MSG_SUCCESS,
        };
        use crate::mach_ipc_broker::{
            MACH_MSG_TYPE_COPY_SEND, MACH_MSG_TYPE_MAKE_SEND, MACH_PORT_RIGHT_RECEIVE,
            MACH_RCV_MSG, MACH_RCV_TIMEOUT, MACH_SEND_MSG,
        };
        use crate::mach_sys::{
            darwin_audit_token_to_auid, darwin_audit_token_to_egid, darwin_audit_token_to_euid,
            darwin_audit_token_to_pid, darwin_audit_token_to_rgid, darwin_audit_token_to_ruid,
            AuditToken,
        };
        use std::sync::atomic::Ordering;

        // 1. Verify symbols are registered
        let mut syms = HashMap::new();
        register_symbols(&mut syms);
        for sym in [
            "_audit_token_to_pid",
            "_audit_token_to_euid",
            "_audit_token_to_egid",
            "_audit_token_to_ruid",
            "_audit_token_to_rgid",
            "_audit_token_to_auid",
            "__NSGetArgc",
            "__NSGetArgv",
            "_pthread_attr_setdetachstate",
            "_pthread_attr_getdetachstate",
        ] {
            assert!(syms.contains_key(sym), "missing symbol {sym}");
        }

        // 2. XNU mach_msg_audit_trailer_t (`MACH_RCV_TRAILER_AUDIT = 3 << 24`)
        const MACH_RCV_TRAILER_AUDIT: u32 = 3u32 << 24;
        let mut port = 0u32;
        assert_eq!(mach_port_allocate(1, MACH_PORT_RIGHT_RECEIVE, &mut port), KERN_SUCCESS);
        assert_eq!(mach_port_insert_right(1, port, port, MACH_MSG_TYPE_MAKE_SEND), KERN_SUCCESS);

        let mut tx = MachMsgHeader {
            msgh_bits: MACH_MSG_TYPE_COPY_SEND,
            msgh_size: 24,
            msgh_remote_port: port,
            msgh_local_port: 0,
            msgh_voucher_port: 0,
            msgh_id: 0x5245_4e44,
        };
        assert_eq!(mach_msg(&mut tx, MACH_SEND_MSG, 24, 0, 0, 0, 0), MACH_MSG_SUCCESS);

        // 24-byte message + 52-byte mach_msg_audit_trailer_t = 76 bytes
        let mut rx = [0u8; 96];
        assert_eq!(
            mach_msg(
                rx.as_mut_ptr() as *mut MachMsgHeader,
                MACH_RCV_MSG | MACH_RCV_TIMEOUT | MACH_RCV_TRAILER_AUDIT,
                0,
                rx.len() as u32,
                port,
                1000,
                0,
            ),
            MACH_MSG_SUCCESS
        );
        // Trailer starts at 4-byte aligned offset 24:
        // +0: trailer_type (0), +4: trailer_size (52), +20..52: audit_token_t (8 x u32)
        assert_eq!(u32::from_le_bytes(rx[24..28].try_into().unwrap()), 0);
        assert_eq!(u32::from_le_bytes(rx[28..32].try_into().unwrap()), 52);
        let mut audit = AuditToken { val: [0u32; 8] };
        for i in 0..8 {
            audit.val[i] = u32::from_le_bytes(rx[44 + i * 4..48 + i * 4].try_into().unwrap());
        }
        let my_pid = std::process::id();
        let my_uid = unsafe { getuid() };
        let my_gid = unsafe { getgid() };
        assert_eq!(audit.val[5], my_pid);
        assert_eq!(darwin_audit_token_to_pid(audit), my_pid as c_int);
        assert_eq!(darwin_audit_token_to_euid(audit), my_uid);
        assert_eq!(darwin_audit_token_to_ruid(audit), my_uid);
        assert_eq!(darwin_audit_token_to_auid(audit), my_uid);
        assert_eq!(darwin_audit_token_to_egid(audit), my_gid);
        assert_eq!(darwin_audit_token_to_rgid(audit), my_gid);

        // 3. Real DISPATCH_SOURCE_TYPE_MACH_RECV wakeup & message delivery
        struct RecvCtx {
            port: u32,
            got_id: std::sync::atomic::AtomicI32,
            got_pid: std::sync::atomic::AtomicU32,
            done: std::sync::Mutex<bool>,
            cv: std::sync::Condvar,
        }
        extern "C" fn mach_recv_cb(raw: *mut c_void) {
            let ctx = unsafe { &*(raw as *const RecvCtx) };
            let mut buf = [0u8; 96];
            let rc = mach_msg(
                buf.as_mut_ptr() as *mut MachMsgHeader,
                MACH_RCV_MSG | MACH_RCV_TIMEOUT | MACH_RCV_TRAILER_AUDIT,
                0,
                buf.len() as u32,
                ctx.port,
                0,
                0,
            );
            if rc == MACH_MSG_SUCCESS {
                let id = i32::from_le_bytes(buf[20..24].try_into().unwrap());
                let pid = u32::from_le_bytes(buf[44 + 5 * 4..48 + 5 * 4].try_into().unwrap());
                ctx.got_id.store(id, Ordering::Release);
                ctx.got_pid.store(pid, Ordering::Release);
                *ctx.done.lock().unwrap() = true;
                ctx.cv.notify_all();
            }
        }

        let rctx = Box::new(RecvCtx {
            port,
            got_id: std::sync::atomic::AtomicI32::new(0),
            got_pid: std::sync::atomic::AtomicU32::new(0),
            done: std::sync::Mutex::new(false),
            cv: std::sync::Condvar::new(),
        });
        let qname = CString::new("com.obuntu.rendezvous.test").unwrap();
        let q = sync::dispatch_queue_create(qname.as_ptr(), std::ptr::null());
        let src = sync::dispatch_source_create(
            (&sync::DISPATCH_SOURCE_TYPES[5] as *const u64) as *const c_void, // MACH_RECV
            port as usize,
            0,
            q,
        );
        sync::dispatch_set_context(src, (&*rctx as *const RecvCtx) as *mut c_void);
        sync::dispatch_source_set_event_handler_f(src, Some(mach_recv_cb));
        sync::dispatch_resume(src);

        // Send a Mach message to `port` -> dispatch source must wake up and run `mach_recv_cb`!
        let mut msg2 = MachMsgHeader {
            msgh_bits: MACH_MSG_TYPE_COPY_SEND,
            msgh_size: 24,
            msgh_remote_port: port,
            msgh_local_port: 0,
            msgh_voucher_port: 0,
            msgh_id: 7777,
        };
        assert_eq!(mach_msg(&mut msg2, MACH_SEND_MSG, 24, 0, 0, 0, 0), MACH_MSG_SUCCESS);

        {
            let guard = rctx.done.lock().unwrap();
            let (g, _) = rctx
                .cv
                .wait_timeout_while(guard, std::time::Duration::from_secs(2), |done| !*done)
                .unwrap();
            assert!(*g, "DISPATCH_SOURCE_TYPE_MACH_RECV failed to wake up");
        }
        assert_eq!(rctx.got_id.load(Ordering::Acquire), 7777);
        assert_eq!(rctx.got_pid.load(Ordering::Acquire), my_pid);

        sync::dispatch_source_cancel(src);
        assert_eq!(sync::dispatch_source_testcancel(src), 1);
        sync::dispatch_release(src);
        sync::dispatch_release(q);
        assert_eq!(mach_port_destruct(1, port, -1, 0), KERN_SUCCESS);

        // 4. DISPATCH_SOURCE_TYPE_DATA_ADD merge + get_data
        struct DataCtx {
            src: usize,
            sum: std::sync::atomic::AtomicUsize,
            done: std::sync::Mutex<bool>,
            cv: std::sync::Condvar,
        }
        extern "C" fn data_add_cb(raw: *mut c_void) {
            let ctx = unsafe { &*(raw as *const DataCtx) };
            let d = sync::dispatch_source_get_data(ctx.src as *const c_void);
            if ctx.sum.fetch_add(d, Ordering::AcqRel) + d >= 7 {
                *ctx.done.lock().unwrap() = true;
                ctx.cv.notify_all();
            }
        }
        let dsrc = sync::dispatch_source_create(
            (&sync::DISPATCH_SOURCE_TYPES[9] as *const u64) as *const c_void, // DATA_ADD
            0,
            0,
            sync::dispatch_get_global_queue(0, 0),
        );
        let dctx = Box::new(DataCtx {
            src: dsrc as usize,
            sum: std::sync::atomic::AtomicUsize::new(0),
            done: std::sync::Mutex::new(false),
            cv: std::sync::Condvar::new(),
        });
        sync::dispatch_set_context(dsrc, (&*dctx as *const DataCtx) as *mut c_void);
        sync::dispatch_source_set_event_handler_f(dsrc, Some(data_add_cb));
        sync::dispatch_activate(dsrc);
        sync::dispatch_source_merge_data(dsrc, 3);
        sync::dispatch_source_merge_data(dsrc, 4);
        {
            let guard = dctx.done.lock().unwrap();
            let (g, _) = dctx
                .cv
                .wait_timeout_while(guard, std::time::Duration::from_secs(2), |done| !*done)
                .unwrap();
            assert!(*g, "DISPATCH_SOURCE_TYPE_DATA_ADD failed to deliver merged data");
        }
        assert_eq!(dctx.sum.load(Ordering::Acquire), 7);
        sync::dispatch_source_cancel(dsrc);
        sync::dispatch_release(dsrc);

        // 5. _NSGetArgc / _NSGetArgv
        let argcp = posix::darwin_ns_get_argc();
        let argvp = posix::darwin_ns_get_argv();
        assert!(!argcp.is_null() && !argvp.is_null());
        unsafe {
            assert!(*argcp >= 1);
            assert!(!(*argvp).is_null());
            assert!(!(**argvp).is_null());
        }

        // 6. pthread_attr_setdetachstate / getdetachstate (Darwin 1=JOINABLE, 2=DETACHED)
        unsafe extern "C" {
            fn pthread_attr_init(attr: *mut u8) -> c_int;
            fn pthread_attr_destroy(attr: *mut u8) -> c_int;
        }
        let mut attr = [0u8; 64]; // Darwin sizeof(pthread_attr_t) == 64
        assert_eq!(unsafe { pthread_attr_init(attr.as_mut_ptr()) }, 0);
        assert_eq!(pthread_sync::darwin_pthread_attr_setdetachstate(attr.as_mut_ptr() as *mut c_void, 2), 0);
        let mut st = 0;
        assert_eq!(pthread_sync::darwin_pthread_attr_getdetachstate(attr.as_ptr() as *const c_void, &mut st), 0);
        assert_eq!(st, 2);
        assert_eq!(pthread_sync::darwin_pthread_attr_setdetachstate(attr.as_mut_ptr() as *mut c_void, 1), 0);
        assert_eq!(pthread_sync::darwin_pthread_attr_getdetachstate(attr.as_ptr() as *const c_void, &mut st), 0);
        assert_eq!(st, 1);
        // Invalid state (e.g. 0 or 99) must return Darwin EINVAL (22)
        assert_eq!(pthread_sync::darwin_pthread_attr_setdetachstate(attr.as_mut_ptr() as *mut c_void, 99), 22);
        assert_eq!(unsafe { pthread_attr_destroy(attr.as_mut_ptr()) }, 0);
    }

    #[test]
    fn cross_client_mach_memory_entry_zero_copy_and_ro_protection() {
        use crate::mach_ipc_broker::{
            BrokerClient, MACH_MSGH_BITS_COMPLEX, MACH_MSG_SUCCESS, MACH_MSG_TYPE_COPY_SEND,
            MACH_RCV_MSG, MACH_RCV_TIMEOUT, MACH_SEND_MSG,
        };
        use crate::mach_sys::{
            darwin_mach_vm_deallocate, mach_make_memory_entry_64_with, mach_vm_map_with,
        };

        let tmp_dir = std::env::temp_dir().join(format!("obuntu-shm-ipc-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp_dir);

        // Two independent BrokerClients (distinct task port namespaces, identical to parent <-> child).
        let client_a = BrokerClient::connect_at(&tmp_dir).expect("client_a connect");
        let client_b = BrokerClient::connect_at(&tmp_dir).expect("client_b connect");

        // Client B checks in a bootstrap port; Client A looks it up.
        let b_srv = client_b.bootstrap_check_in("com.obuntu.shm.rendezvous").expect("check_in");
        let a_dest = client_a.bootstrap_look_up("com.obuntu.shm.rendezvous").expect("look_up");

        // 1. Client A creates a RW memory entry (MAP_MEM_NAMED_CREATE | VM_PROT_READ | VM_PROT_WRITE),
        //    maps it, writes 0xCAFE_BABE, then creates a RO sub-entry from that mapped address!
        const MAP_MEM_NAMED_CREATE: c_int = 0x020000;
        const VM_FLAGS_ANYWHERE: c_int = 0x0001;
        const VM_PROT_READ: c_int = 1;
        const VM_PROT_RW: c_int = 3;

        let mut sz = 4096u64;
        let mut a_rw_port = 0u32;
        assert_eq!(
            mach_make_memory_entry_64_with(
                &client_a,
                &mut sz,
                0,
                MAP_MEM_NAMED_CREATE | VM_PROT_RW,
                &mut a_rw_port,
                0,
            ),
            0
        );
        assert!(mach_ipc::is_allocated_ipc_port(a_rw_port));

        let mut a_addr = 0u64;
        assert_eq!(
            mach_vm_map_with(
                &client_a,
                &mut a_addr,
                4096,
                0,
                VM_FLAGS_ANYWHERE,
                a_rw_port,
                0,
                0,
                VM_PROT_RW,
                VM_PROT_RW,
                0,
            ),
            0
        );
        assert!(a_addr >= 0x1000);
        unsafe { *(a_addr as *mut u32) = 0xCAFE_BABE; }

        // Create a Read-Only memory entry directly from the mapped virtual address
        // (matching Chromium PlatformSharedMemoryRegion::ConvertToReadOnly).
        let mut ro_sz = 4096u64;
        let mut a_ro_port = 0u32;
        assert_eq!(
            mach_make_memory_entry_64_with(&client_a, &mut ro_sz, a_addr, VM_PROT_READ, &mut a_ro_port, 0),
            0
        );
        assert!(mach_ipc::is_allocated_ipc_port(a_ro_port));

        // 2. Client A transfers BOTH memory entry ports to Client B via complex mach_msg!
        //    0..24:  mach_msg_header_t
        //    24..28: msgh_descriptor_count = 2
        //    28..40: port descriptor 0 (a_rw_port)
        //    40..52: port descriptor 1 (a_ro_port)
        let mut tx = [0u8; 52];
        tx[0..4].copy_from_slice(&(MACH_MSGH_BITS_COMPLEX | MACH_MSG_TYPE_COPY_SEND).to_le_bytes());
        tx[4..8].copy_from_slice(&52u32.to_le_bytes());
        tx[8..12].copy_from_slice(&a_dest.to_le_bytes());
        tx[20..24].copy_from_slice(&0x5348_4d31u32.to_le_bytes());
        tx[24..28].copy_from_slice(&2u32.to_le_bytes());
        // Descriptor 0: RW memory entry port
        tx[28..32].copy_from_slice(&a_rw_port.to_le_bytes());
        tx[38] = MACH_MSG_TYPE_COPY_SEND as u8;
        tx[39] = 0; // MACH_MSG_PORT_DESCRIPTOR
        // Descriptor 1: RO memory entry port
        tx[40..44].copy_from_slice(&a_ro_port.to_le_bytes());
        tx[50] = MACH_MSG_TYPE_COPY_SEND as u8;
        tx[51] = 0; // MACH_MSG_PORT_DESCRIPTOR

        assert_eq!(client_a.mach_msg(tx.as_mut_ptr(), MACH_SEND_MSG, 52, 0, 0, 0), MACH_MSG_SUCCESS);

        // Client B receives both ports in its own task namespace
        let mut rx = [0u8; 128];
        assert_eq!(
            client_b.mach_msg(rx.as_mut_ptr(), MACH_RCV_MSG | MACH_RCV_TIMEOUT, 0, 128, b_srv, 1000),
            MACH_MSG_SUCCESS
        );
        let b_rw_port = u32::from_le_bytes(rx[28..32].try_into().unwrap());
        let b_ro_port = u32::from_le_bytes(rx[40..44].try_into().unwrap());
        assert!(mach_ipc::is_allocated_ipc_port(b_rw_port));
        assert!(mach_ipc::is_allocated_ipc_port(b_ro_port));

        // 3. Client B maps b_rw_port, reads 0xCAFE_BABE, mutates to 0xDEAD_BEEF -> visible in Client A!
        let mut b_rw_addr = 0u64;
        assert_eq!(
            mach_vm_map_with(
                &client_b,
                &mut b_rw_addr,
                4096,
                0,
                VM_FLAGS_ANYWHERE,
                b_rw_port,
                0,
                0,
                VM_PROT_RW,
                VM_PROT_RW,
                0,
            ),
            0
        );
        assert_eq!(unsafe { *(b_rw_addr as *const u32) }, 0xCAFE_BABE);
        unsafe { *(b_rw_addr as *mut u32) = 0xDEAD_BEEF; }
        assert_eq!(unsafe { *(a_addr as *const u32) }, 0xDEAD_BEEF);

        // 4. Client B trying to map b_ro_port as RW must fail with KERN_PROTECTION_FAILURE (17),
        //    while mapping as RO succeeds and sees the live 0xDEAD_BEEF value!
        let mut b_ro_fail_addr = 0u64;
        assert_eq!(
            mach_vm_map_with(
                &client_b,
                &mut b_ro_fail_addr,
                4096,
                0,
                VM_FLAGS_ANYWHERE,
                b_ro_port,
                0,
                0,
                VM_PROT_RW,
                VM_PROT_RW,
                0,
            ),
            17 // KERN_PROTECTION_FAILURE
        );
        let mut b_ro_addr = 0u64;
        assert_eq!(
            mach_vm_map_with(
                &client_b,
                &mut b_ro_addr,
                4096,
                0,
                VM_FLAGS_ANYWHERE,
                b_ro_port,
                0,
                0,
                VM_PROT_READ,
                VM_PROT_READ,
                0,
            ),
            0
        );
        assert_eq!(unsafe { *(b_ro_addr as *const u32) }, 0xDEAD_BEEF);

        assert_eq!(darwin_mach_vm_deallocate(1, a_addr, 4096), 0);
        assert_eq!(darwin_mach_vm_deallocate(1, b_rw_addr, 4096), 0);
        assert_eq!(darwin_mach_vm_deallocate(1, b_ro_addr, 4096), 0);
        let _ = std::fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn cross_client_fileport_makeport_makefd_and_task_self_trap() {
        use crate::mach_ipc_broker::{
            BrokerClient, MACH_MSGH_BITS_COMPLEX, MACH_MSG_SUCCESS, MACH_MSG_TYPE_COPY_SEND,
            MACH_RCV_MSG, MACH_RCV_TIMEOUT, MACH_SEND_MSG,
        };

        let mut syms = HashMap::new();
        register_symbols(&mut syms);
        assert!(syms.contains_key("_task_self_trap"));
        assert!(syms.contains_key("_fileport_makeport"));
        assert!(syms.contains_key("_fileport_makefd"));
        assert_eq!(mach_ipc::task_self_trap(), 1);

        // Invalid fd / port must fail cleanly with Darwin EBADF (9)
        let mut dummy_port = 0u32;
        assert_eq!(mach_ipc::fileport_makeport(-1, &mut dummy_port), -1);
        assert_eq!(unsafe { *darwin_error() }, 9);
        assert_eq!(mach_ipc::fileport_makefd(0), -1);
        assert_eq!(unsafe { *darwin_error() }, 9);

        // Cross-client fileport transfer over Mach IPC broker
        let tmp_dir = std::env::temp_dir().join(format!("obuntu-fileport-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp_dir);
        let client_a = BrokerClient::connect_at(&tmp_dir).expect("client_a connect");
        let client_b = BrokerClient::connect_at(&tmp_dir).expect("client_b connect");

        let b_srv = client_b.bootstrap_check_in("com.obuntu.fileport.test").expect("check_in");
        let a_dest = client_a.bootstrap_look_up("com.obuntu.fileport.test").expect("look_up");

        unsafe extern "C" {
            fn pipe(fds: *mut c_int) -> c_int;
        }
        let mut fds = [-1 as c_int; 2];
        assert_eq!(unsafe { pipe(fds.as_mut_ptr()) }, 0);
        let msg = b"hello-fileport";
        assert_eq!(unsafe { write(fds[1], msg.as_ptr() as *const c_void, msg.len()) }, msg.len() as isize);

        // Client A wraps read end of pipe in a Mach fileport and closes its original read fd
        let a_fport = client_a.make_fileport(fds[0]).expect("make_fileport");
        unsafe {
            close(fds[0]);
            close(fds[1]);
        }

        // Transfer fileport via complex mach_msg (MACH_MSG_PORT_DESCRIPTOR)
        let mut tx = [0u8; 40];
        tx[0..4].copy_from_slice(&(MACH_MSGH_BITS_COMPLEX | MACH_MSG_TYPE_COPY_SEND).to_le_bytes());
        tx[4..8].copy_from_slice(&40u32.to_le_bytes());
        tx[8..12].copy_from_slice(&a_dest.to_le_bytes());
        tx[20..24].copy_from_slice(&0x4650_4f52u32.to_le_bytes());
        tx[24..28].copy_from_slice(&1u32.to_le_bytes());
        tx[28..32].copy_from_slice(&a_fport.to_le_bytes());
        tx[38] = MACH_MSG_TYPE_COPY_SEND as u8;
        tx[39] = 0; // MACH_MSG_PORT_DESCRIPTOR
        assert_eq!(client_a.mach_msg(tx.as_mut_ptr(), MACH_SEND_MSG, 40, 0, 0, 0), MACH_MSG_SUCCESS);

        // Client B receives the port, unwraps it via get_fileport, and reads "hello-fileport"!
        let mut rx = [0u8; 128];
        assert_eq!(
            client_b.mach_msg(rx.as_mut_ptr(), MACH_RCV_MSG | MACH_RCV_TIMEOUT, 0, 128, b_srv, 1000),
            MACH_MSG_SUCCESS
        );
        let b_fport = u32::from_le_bytes(rx[28..32].try_into().unwrap());
        assert!(mach_ipc::is_allocated_ipc_port(b_fport));
        let b_fd = client_b.get_fileport(b_fport).expect("get_fileport");
        assert!(b_fd >= 0);

        let mut out = [0u8; 32];
        let n = unsafe { read(b_fd, out.as_mut_ptr() as *mut c_void, out.len()) };
        assert_eq!(n, msg.len() as isize);
        assert_eq!(&out[..msg.len()], msg);
        unsafe { close(b_fd); }

        let _ = std::fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn iokit_gpu_pci_cscheckfix_fcntl_getpath_and_gs_tls() {
        // 1. __CSCheckFixDisable registered and callable
        let mut syms = HashMap::new();
        register_symbols(&mut syms);
        assert!(syms.contains_key("__CSCheckFixDisable"));
        assert!(syms.contains_key("_fcntl$NOCANCEL"));
        assert!(syms.contains_key("_thread_switch"));
        assert!(syms.contains_key("_swtch_pri"));
        assert!(syms.contains_key("_swtch"));
        assert_eq!(mach_sys::darwin_thread_switch(0, 1, 1), 0);
        assert_eq!(mach_sys::darwin_swtch_pri(0), 0);
        assert_eq!(mach_sys::darwin_swtch(), 0);
        cf_extra::cs_check_fix_disable();

        // fdopendir$INODE64 + dirfd + readdir_r$INODE64 + rewinddir
        for dsym in ["_fdopendir$INODE64", "_dirfd", "_readdir_r$INODE64", "_rewinddir"] {
            assert!(syms.contains_key(dsym), "missing symbol {dsym}");
        }
        let dtmp = std::env::temp_dir().join(format!("obuntu_fdopendir_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dtmp);
        std::fs::create_dir_all(&dtmp).unwrap();
        std::fs::write(dtmp.join("index-dir"), b"ok").unwrap();
        let cdtmp = CString::new(dtmp.to_string_lossy().as_ref()).unwrap();
        let dfd = posix::darwin_open(cdtmp.as_ptr(), 0, 0);
        assert!(dfd >= 0);
        let dp = dir_sig::darwin_fdopendir(dfd);
        assert!(!dp.is_null());
        assert_eq!(dir_sig::darwin_dirfd(dp), dfd);
        let mut seen_r = Vec::new();
        let mut ent_buf = dir_sig::DarwinDirent {
            d_ino: 0,
            d_seekoff: 0,
            d_reclen: 0,
            d_namlen: 0,
            d_type: 0,
            d_name: [0; 1024],
        };
        loop {
            let mut res: *mut dir_sig::DarwinDirent = std::ptr::null_mut();
            assert_eq!(dir_sig::darwin_readdir_r(dp, &mut ent_buf, &mut res), 0);
            if res.is_null() {
                break;
            }
            let name = unsafe { std::ffi::CStr::from_ptr(ent_buf.d_name.as_ptr()).to_str().unwrap().to_owned() };
            assert_eq!(ent_buf.d_namlen as usize, name.len());
            seen_r.push(name);
        }
        assert!(seen_r.iter().any(|n| n == "index-dir"));
        dir_sig::darwin_rewinddir(dp);
        assert!(!dir_sig::darwin_readdir(dp).is_null());
        assert_eq!(dir_sig::darwin_closedir(dp), 0);
        let _ = std::fs::remove_dir_all(&dtmp);

        // 3. fcntl(F_GETPATH = 50) populates real file path (never leaves stack garbage!)
        let tmp_path = std::env::temp_dir().join(format!("obuntu_fgetpath_{}.tmp", std::process::id()));
        std::fs::write(&tmp_path, b"simplecache").unwrap();
        let ctmp = CString::new(tmp_path.to_string_lossy().as_ref()).unwrap();
        let fd = posix::darwin_open(ctmp.as_ptr(), 0 /* O_RDONLY */, 0);
        assert!(fd >= 0);

        let mut stack_buf = [0xAAu8; 1024];
        assert_eq!(posix::darwin_fcntl(fd, 50 /* F_GETPATH */, stack_buf.as_mut_ptr() as isize), 0);
        let got_path = unsafe { std::ffi::CStr::from_ptr(stack_buf.as_ptr() as *const c_char).to_str().unwrap() };
        assert_eq!(got_path, tmp_path.to_string_lossy().as_ref());
        assert_eq!(posix::darwin_fcntl(fd, 51 /* F_FULLFSYNC */, 0), 0);
        unsafe { close(fd); }

        // Invalid fd must fail F_GETPATH with -1 / EBADF (9)
        assert_eq!(posix::darwin_fcntl(-1, 50, stack_buf.as_mut_ptr() as isize), -1);
        assert_eq!(unsafe { *darwin_error() }, 9);

        // darwin_open / darwin_mkdirat must preserve real errno (ENOENT=2, EEXIST=17), NEVER clobber with 1 (EPERM)!
        let missing = CString::new("/tmp/obuntu_definitely_missing_simplecache_entry_99999").unwrap();
        assert_eq!(posix::darwin_open(missing.as_ptr(), 0, 0), -1);
        assert_eq!(unsafe { *darwin_error() }, 2); // ENOENT
        let tmp_dir_c = CString::new("/tmp").unwrap();
        assert_eq!(posix::darwin_mkdirat(-2, tmp_dir_c.as_ptr(), 0o755), -1);
        assert_eq!(unsafe { *darwin_error() }, 17); // EEXIST

        // _realpath$DARWIN_EXTSN, _mkdtemp, _mkstemp, _readlink, _readlinkat
        for psym in ["_realpath$DARWIN_EXTSN", "_mkdtemp", "_mkstemp", "_readlink", "_readlinkat"] {
            assert!(syms.contains_key(psym), "missing symbol {psym}");
        }
        let mut rp_buf = [0i8; 1024];
        let rp = posix::darwin_realpath(ctmp.as_ptr(), rp_buf.as_mut_ptr());
        assert_eq!(rp, rp_buf.as_mut_ptr());
        let rp_str = unsafe { std::ffi::CStr::from_ptr(rp).to_str().unwrap() };
        assert!(rp_str.ends_with(&format!("obuntu_fgetpath_{}.tmp", std::process::id())));
        let _ = std::fs::remove_file(&tmp_path);

        // 4. gs_tls worker thread destructor fires cleanly during normal execution
        static DTOR_HIT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        extern "C" fn test_tls_dtor(v: *mut c_void) {
            DTOR_HIT.store(v as usize, std::sync::atomic::Ordering::Release);
        }
        let mut key = 0usize;
        assert_eq!(gs_tls::darwin_pthread_key_create(&mut key, Some(test_tls_dtor)), 0);
        let t = std::thread::spawn(move || {
            assert_eq!(gs_tls::darwin_pthread_setspecific(key, 0x1234 as *const c_void), 0);
            assert_eq!(gs_tls::darwin_pthread_getspecific(key) as usize, 0x1234);
        });
        t.join().unwrap();
        assert_eq!(DTOR_HIT.load(std::sync::atomic::Ordering::Acquire), 0x1234);
        assert_eq!(gs_tls::darwin_pthread_key_delete(key), 0);
    }

    #[test]
    fn dispatch_group_notify_and_async_f_fire_on_zero_transition() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        let mut syms = HashMap::new();
        register_symbols(&mut syms);
        for sym in [
            "_dispatch_group_create",
            "_dispatch_group_enter",
            "_dispatch_group_leave",
            "_dispatch_group_wait",
            "_dispatch_group_async",
            "_dispatch_group_async_f",
            "_dispatch_group_notify",
            "_dispatch_group_notify_f",
        ] {
            assert!(syms.contains_key(sym), "missing symbol {sym}");
        }

        let qname = CString::new("com.obuntu.group.notify.test").unwrap();
        let q = sync::dispatch_queue_create(qname.as_ptr(), std::ptr::null());
        let g = sync::dispatch_group_create();

        // 1. Enter group, register notify_f + Apple Block notify, verify neither fires before leave!
        let fn_fired = Box::new((AtomicUsize::new(0), std::sync::Mutex::new(false), std::sync::Condvar::new()));
        extern "C" fn notify_fn(raw: *mut c_void) {
            let st = unsafe { &*(raw as *const (AtomicUsize, std::sync::Mutex<bool>, std::sync::Condvar)) };
            st.0.fetch_add(1, Ordering::AcqRel);
            *st.1.lock().unwrap() = true;
            st.2.notify_all();
        }

        #[repr(C)]
        struct TestBlockDesc {
            reserved: usize,
            size: usize,
        }
        #[repr(C)]
        struct TestBlock {
            isa: *const c_void,
            flags: i32,
            reserved: i32,
            invoke: extern "C" fn(*mut c_void),
            desc: *const TestBlockDesc,
            state_ptr: usize,
        }
        static BLK_DESC: TestBlockDesc = TestBlockDesc {
            reserved: 0,
            size: std::mem::size_of::<TestBlock>(),
        };
        extern "C" fn block_invoke(raw: *mut c_void) {
            let b = unsafe { &*(raw as *const TestBlock) };
            let st = unsafe { &*(b.state_ptr as *const (AtomicUsize, std::sync::Mutex<bool>, std::sync::Condvar)) };
            st.0.fetch_add(1, Ordering::AcqRel);
            *st.1.lock().unwrap() = true;
            st.2.notify_all();
        }
        let blk_state = Box::new((AtomicUsize::new(0), std::sync::Mutex::new(false), std::sync::Condvar::new()));
        let mut stack_blk = TestBlock {
            isa: std::ptr::null(),
            flags: 0, // stack block -> must be heap-copied by dispatch_group_notify!
            reserved: 0,
            invoke: block_invoke,
            desc: &BLK_DESC,
            state_ptr: (&*blk_state as *const _) as usize,
        };

        sync::dispatch_group_enter(g);
        sync::dispatch_group_notify_f(g, q, (&*fn_fired as *const _) as *mut c_void, notify_fn);
        sync::dispatch_group_notify(g, q, &mut stack_blk as *mut TestBlock as *mut c_void);
        // Zero out stack block immediately to prove dispatch_group_notify heap-copied it!
        unsafe { std::ptr::write_volatile(&mut stack_blk.state_ptr, 0); }

        // Also run a task via dispatch_group_async_f
        let work_ran = Box::new(AtomicUsize::new(0));
        extern "C" fn group_work(raw: *mut c_void) {
            let a = unsafe { &*(raw as *const AtomicUsize) };
            a.fetch_add(1, Ordering::AcqRel);
        }
        sync::dispatch_group_async_f(g, q, (&*work_ran as *const AtomicUsize) as *mut c_void, group_work);

        // Must not fire until our manual enter is left!
        std::thread::sleep(std::time::Duration::from_millis(15));
        assert_eq!(fn_fired.0.load(Ordering::Acquire), 0);
        assert_eq!(blk_state.0.load(Ordering::Acquire), 0);

        sync::dispatch_group_leave(g);
        assert_eq!(sync::dispatch_group_wait(g, u64::MAX), 0);
        assert_eq!(work_ran.load(Ordering::Acquire), 1);

        {
            let guard = fn_fired.1.lock().unwrap();
            let (done, _) = fn_fired.2.wait_timeout_while(guard, std::time::Duration::from_secs(2), |d| !*d).unwrap();
            assert!(*done, "dispatch_group_notify_f did not fire");
        }
        {
            let guard = blk_state.1.lock().unwrap();
            let (done, _) = blk_state.2.wait_timeout_while(guard, std::time::Duration::from_secs(2), |d| !*d).unwrap();
            assert!(*done, "dispatch_group_notify block did not fire");
        }
        assert_eq!(fn_fired.0.load(Ordering::Acquire), 1);
        assert_eq!(blk_state.0.load(Ordering::Acquire), 1);

        // 2. When pending is ALREADY 0, dispatch_group_notify_f fires immediately!
        let imm_state = Box::new((AtomicUsize::new(0), std::sync::Mutex::new(false), std::sync::Condvar::new()));
        sync::dispatch_group_notify_f(g, q, (&*imm_state as *const _) as *mut c_void, notify_fn);
        {
            let guard = imm_state.1.lock().unwrap();
            let (done, _) = imm_state.2.wait_timeout_while(guard, std::time::Duration::from_secs(2), |d| !*d).unwrap();
            assert!(*done, "immediate dispatch_group_notify_f did not fire");
        }
        assert_eq!(imm_state.0.load(Ordering::Acquire), 1);

        sync::dispatch_release(g);
        sync::dispatch_release(q);
    }

    #[test]
    fn darwin_getaddrinfo_freeaddrinfo_getnameinfo_and_socket_connect() {
        use crate::socket::{
            darwin_freeaddrinfo, darwin_gai_strerror, darwin_getaddrinfo, darwin_getnameinfo,
            DarwinAddrInfo,
        };

        assert_eq!(std::mem::size_of::<DarwinAddrInfo>(), 48);
        assert_eq!(std::mem::offset_of!(DarwinAddrInfo, ai_canonname), 0x18);
        assert_eq!(std::mem::offset_of!(DarwinAddrInfo, ai_addr), 0x20);

        let mut syms = HashMap::new();
        register_symbols(&mut syms);
        for sym in [
            "_getaddrinfo",
            "_freeaddrinfo",
            "_getnameinfo",
            "_gai_strerror",
            "_sendto",
            "_recvfrom",
            "_send",
            "_recv",
        ] {
            assert!(syms.contains_key(sym), "missing symbol {sym}");
        }

        // 1. IPv4 numeric lookup: 127.0.0.1:443
        let node4 = CString::new("127.0.0.1").unwrap();
        let serv4 = CString::new("443").unwrap();
        let hints4 = DarwinAddrInfo {
            ai_flags: 0x0004 | 0x1000, // AI_NUMERICHOST | Darwin AI_NUMERICSERV
            ai_family: 2,              // AF_INET
            ai_socktype: 1,            // SOCK_STREAM
            ai_protocol: 0,
            ai_addrlen: 0,
            ai_canonname: std::ptr::null_mut(),
            ai_addr: std::ptr::null_mut(),
            ai_next: std::ptr::null_mut(),
        };
        let mut res4: *mut DarwinAddrInfo = std::ptr::null_mut();
        assert_eq!(darwin_getaddrinfo(node4.as_ptr(), serv4.as_ptr(), &hints4, &mut res4), 0);
        assert!(!res4.is_null());
        let r4 = unsafe { &*res4 };
        assert_eq!(r4.ai_family, 2);
        assert_eq!(r4.ai_addrlen, 16);
        assert!(!r4.ai_addr.is_null());
        let sa4 = unsafe { std::slice::from_raw_parts(r4.ai_addr, 16) };
        assert_eq!(sa4[0], 16); // Darwin sa_len
        assert_eq!(sa4[1], 2);  // Darwin AF_INET
        assert_eq!(u16::from_be_bytes([sa4[2], sa4[3]]), 443);
        assert_eq!(&sa4[4..8], &[127, 0, 0, 1]);

        let mut host_buf = [0i8; 64];
        let mut serv_buf = [0i8; 16];
        assert_eq!(
            darwin_getnameinfo(
                r4.ai_addr,
                r4.ai_addrlen,
                host_buf.as_mut_ptr(),
                host_buf.len() as u32,
                serv_buf.as_mut_ptr(),
                serv_buf.len() as u32,
                0x02 | 0x08, // Darwin NI_NUMERICHOST | NI_NUMERICSERV
            ),
            0
        );
        assert_eq!(unsafe { std::ffi::CStr::from_ptr(host_buf.as_ptr()).to_str().unwrap() }, "127.0.0.1");
        assert_eq!(unsafe { std::ffi::CStr::from_ptr(serv_buf.as_ptr()).to_str().unwrap() }, "443");
        darwin_freeaddrinfo(res4);

        // 2. IPv6 numeric lookup: ::1:8443 with Darwin AF_INET6 == 30
        let node6 = CString::new("::1").unwrap();
        let serv6 = CString::new("8443").unwrap();
        let hints6 = DarwinAddrInfo {
            ai_flags: 0x0004 | 0x1000,
            ai_family: 30, // Darwin AF_INET6
            ai_socktype: 1,
            ai_protocol: 0,
            ai_addrlen: 0,
            ai_canonname: std::ptr::null_mut(),
            ai_addr: std::ptr::null_mut(),
            ai_next: std::ptr::null_mut(),
        };
        let mut res6: *mut DarwinAddrInfo = std::ptr::null_mut();
        assert_eq!(darwin_getaddrinfo(node6.as_ptr(), serv6.as_ptr(), &hints6, &mut res6), 0);
        assert!(!res6.is_null());
        let r6 = unsafe { &*res6 };
        assert_eq!(r6.ai_family, 30);
        assert_eq!(r6.ai_addrlen, 28);
        assert!(!r6.ai_addr.is_null());
        let sa6 = unsafe { std::slice::from_raw_parts(r6.ai_addr, 28) };
        assert_eq!(sa6[0], 28); // Darwin sa_len
        assert_eq!(sa6[1], 30); // Darwin AF_INET6
        assert_eq!(u16::from_be_bytes([sa6[2], sa6[3]]), 8443);
        assert_eq!(sa6[23], 1); // ::1 final byte

        assert_eq!(
            darwin_getnameinfo(
                r6.ai_addr,
                r6.ai_addrlen,
                host_buf.as_mut_ptr(),
                host_buf.len() as u32,
                serv_buf.as_mut_ptr(),
                serv_buf.len() as u32,
                0x02 | 0x08,
            ),
            0
        );
        assert_eq!(unsafe { std::ffi::CStr::from_ptr(host_buf.as_ptr()).to_str().unwrap() }, "::1");
        assert_eq!(unsafe { std::ffi::CStr::from_ptr(serv_buf.as_ptr()).to_str().unwrap() }, "8443");
        darwin_freeaddrinfo(res6);

        // 3. Darwin gai_strerror & EAI_NONAME (8)
        let bad = CString::new("not_an_ip").unwrap();
        let mut res_bad: *mut DarwinAddrInfo = std::ptr::null_mut();
        let rc_bad = darwin_getaddrinfo(bad.as_ptr(), std::ptr::null(), &hints4, &mut res_bad);
        assert_eq!(rc_bad, 8); // Darwin EAI_NONAME
        assert!(res_bad.is_null());
        let err_s = unsafe { std::ffi::CStr::from_ptr(darwin_gai_strerror(8)).to_str().unwrap() };
        assert!(err_s.contains("not known"));

        // 4. End-to-end UDP bind + sendto + recvfrom using Darwin sockaddr from darwin_getaddrinfo
        let serv0 = CString::new("0").unwrap();
        let hints_udp = DarwinAddrInfo {
            ai_flags: 0x0004 | 0x1000,
            ai_family: 2,
            ai_socktype: 2, // SOCK_DGRAM
            ai_protocol: 0,
            ai_addrlen: 0,
            ai_canonname: std::ptr::null_mut(),
            ai_addr: std::ptr::null_mut(),
            ai_next: std::ptr::null_mut(),
        };
        let mut res_udp: *mut DarwinAddrInfo = std::ptr::null_mut();
        assert_eq!(darwin_getaddrinfo(node4.as_ptr(), serv0.as_ptr(), &hints_udp, &mut res_udp), 0);
        let ru = unsafe { &*res_udp };
        let s1 = socket::darwin_socket(ru.ai_family, ru.ai_socktype, ru.ai_protocol);
        let s2 = socket::darwin_socket(ru.ai_family, ru.ai_socktype, ru.ai_protocol);
        assert!(s1 >= 0 && s2 >= 0);
        assert_eq!(socket::darwin_bind(s1, ru.ai_addr, ru.ai_addrlen), 0);
        let mut bound_sa = [0u8; 16];
        let mut bound_len = 16u32;
        assert_eq!(socket::darwin_getsockname(s1, bound_sa.as_mut_ptr(), &mut bound_len), 0);
        assert_eq!(bound_sa[0], 16);
        assert_eq!(bound_sa[1], 2);

        let payload = b"ping-darwin-net";
        assert_eq!(
            socket::darwin_sendto(s2, payload.as_ptr() as *const c_void, payload.len(), 0, bound_sa.as_ptr(), bound_len),
            payload.len() as isize
        );
        let mut rx_buf = [0u8; 32];
        let mut from_sa = [0u8; 16];
        let mut from_len = 16u32;
        assert_eq!(
            socket::darwin_recvfrom(
                s1,
                rx_buf.as_mut_ptr() as *mut c_void,
                rx_buf.len(),
                0,
                from_sa.as_mut_ptr(),
                &mut from_len,
            ),
            payload.len() as isize
        );
        assert_eq!(&rx_buf[..payload.len()], payload);
        assert_eq!(from_sa[0], 16);
        assert_eq!(from_sa[1], 2);
        unsafe {
            close(s1);
            close(s2);
        }
        darwin_freeaddrinfo(res_udp);
    }

    #[test]
    fn cf_runloop_before_after_waiting_observers_hook_and_mach_port_source() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        static HOOK_HITS: AtomicUsize = AtomicUsize::new(0);
        fn test_before_waiting_hook() {
            HOOK_HITS.fetch_add(1, Ordering::AcqRel);
        }
        runloop::register_before_waiting_hook(test_before_waiting_hook);
        // Duplicate registration must be idempotent
        runloop::register_before_waiting_hook(test_before_waiting_hook);

        // Run on a fresh worker thread so its CFRunLoop is completely isolated from other tests.
        std::thread::spawn(|| {
            let rl = runloop::cf_runloop_get_current();

            #[repr(C)]
            struct ObsCtx {
                version: isize,
                info: *mut c_void,
                retain: *const c_void,
                release: *const c_void,
                copy_desc: *const c_void,
            }
            #[repr(C)]
            struct SrcCtx0 {
                version: isize,
                info: *mut c_void,
                retain: *const c_void,
                release: *const c_void,
                copy_desc: *const c_void,
                equal: *const c_void,
                hash: *const c_void,
                schedule: *const c_void,
                cancel: *const c_void,
                perform: Option<extern "C" fn(*mut c_void)>,
            }

            struct Trace {
                events: std::sync::Mutex<Vec<(i32, usize)>>,
                deferred_src: AtomicUsize,
                deferred_fired: AtomicUsize,
                triggered_once: std::sync::atomic::AtomicBool,
            }

            extern "C" fn obs_early(_o: *mut c_void, act: usize, info: *mut c_void) {
                let tr = unsafe { &*(info as *const Trace) };
                tr.events.lock().unwrap().push((1, act));
                // First BeforeWaiting signals a v0 source to test the follow-up pass!
                if act == runloop::K_CF_RUN_LOOP_BEFORE_WAITING
                    && !tr.triggered_once.swap(true, Ordering::AcqRel)
                {
                    let sp = tr.deferred_src.load(Ordering::Acquire);
                    if sp != 0 {
                        runloop::cf_runloop_source_signal(sp as *mut c_void);
                    }
                }
            }
            extern "C" fn obs_late(_o: *mut c_void, act: usize, info: *mut c_void) {
                let tr = unsafe { &*(info as *const Trace) };
                tr.events.lock().unwrap().push((2, act));
            }
            extern "C" fn obs_oneshot(_o: *mut c_void, act: usize, info: *mut c_void) {
                let tr = unsafe { &*(info as *const Trace) };
                tr.events.lock().unwrap().push((9, act));
            }
            extern "C" fn deferred_perform(info: *mut c_void) {
                let tr = unsafe { &*(info as *const Trace) };
                tr.deferred_fired.fetch_add(1, Ordering::AcqRel);
            }

            let trace = Box::new(Trace {
                events: std::sync::Mutex::new(Vec::new()),
                deferred_src: AtomicUsize::new(0),
                deferred_fired: AtomicUsize::new(0),
                triggered_once: std::sync::atomic::AtomicBool::new(false),
            });
            let tr_ptr = (&*trace as *const Trace) as *mut c_void;

            let sctx = SrcCtx0 {
                version: 0,
                info: tr_ptr,
                retain: std::ptr::null(),
                release: std::ptr::null(),
                copy_desc: std::ptr::null(),
                equal: std::ptr::null(),
                hash: std::ptr::null(),
                schedule: std::ptr::null(),
                cancel: std::ptr::null(),
                perform: Some(deferred_perform),
            };
            let src = runloop::cf_runloop_source_create(
                std::ptr::null(),
                0,
                &sctx as *const SrcCtx0 as *const c_void,
            );
            trace.deferred_src.store(src as usize, Ordering::Release);
            runloop::cf_runloop_add_source(rl, src, std::ptr::null());

            let octx = ObsCtx {
                version: 0,
                info: tr_ptr,
                retain: std::ptr::null(),
                release: std::ptr::null(),
                copy_desc: std::ptr::null(),
            };
            let mask = runloop::K_CF_RUN_LOOP_ENTRY
                | runloop::K_CF_RUN_LOOP_BEFORE_WAITING
                | runloop::K_CF_RUN_LOOP_AFTER_WAITING;
            // Add order=+10 BEFORE order=-10 to verify ascending order sorting!
            let o_late = runloop::cf_runloop_observer_create(
                std::ptr::null(),
                mask,
                true,
                10,
                obs_late as *const c_void,
                &octx as *const ObsCtx as *const c_void,
            );
            let o_early = runloop::cf_runloop_observer_create(
                std::ptr::null(),
                mask,
                true,
                -10,
                obs_early as *const c_void,
                &octx as *const ObsCtx as *const c_void,
            );
            let o_one = runloop::cf_runloop_observer_create(
                std::ptr::null(),
                runloop::K_CF_RUN_LOOP_BEFORE_WAITING,
                false, // one-shot!
                0,
                obs_oneshot as *const c_void,
                &octx as *const ObsCtx as *const c_void,
            );
            runloop::cf_runloop_add_observer(rl, o_late, std::ptr::null());
            runloop::cf_runloop_add_observer(rl, o_early, std::ptr::null());
            runloop::cf_runloop_add_observer(rl, o_one, std::ptr::null());

            let hook_before = HOOK_HITS.load(Ordering::Acquire);
            // Pass 1: fires ENTRY, BEFORE_WAITING (which signals `src`), follow-up pass runs `src`!
            assert!(runloop::cf_runloop_pump_current(4));
            assert_eq!(trace.deferred_fired.load(Ordering::Acquire), 1);
            assert!(HOOK_HITS.load(Ordering::Acquire) > hook_before);

            // Pass 2: fires AFTER_WAITING and BEFORE_WAITING; one-shot must NOT fire again!
            runloop::cf_runloop_pump_current(4);

            let evs = trace.events.lock().unwrap().clone();
            // Verify order sorting: early (1) always fires before late (2) for ENTRY
            let idx_e1 = evs.iter().position(|&e| e == (1, runloop::K_CF_RUN_LOOP_ENTRY)).unwrap();
            let idx_e2 = evs.iter().position(|&e| e == (2, runloop::K_CF_RUN_LOOP_ENTRY)).unwrap();
            assert!(idx_e1 < idx_e2);
            // Verify BEFORE_WAITING and AFTER_WAITING both fired
            assert!(evs.iter().any(|&e| e == (1, runloop::K_CF_RUN_LOOP_BEFORE_WAITING)));
            assert!(evs.iter().any(|&e| e == (1, runloop::K_CF_RUN_LOOP_AFTER_WAITING)));
            // Verify one-shot observer fired strictly once
            assert_eq!(evs.iter().filter(|&&e| e.0 == 9).count(), 1);

            // 2. Test CFMachPortCreateRunLoopSource waking CFRunLoopRunInMode via epoll!
            static MP_MSG_ID: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(0);
            extern "C" fn mp_cb(_mp: *mut c_void, msg: *mut c_void, size: isize, info: *mut c_void) {
                if !msg.is_null() && size >= 24 {
                    let id = unsafe { *((msg as *const u8).add(20) as *const i32) };
                    MP_MSG_ID.store(id, Ordering::Release);
                }
                runloop::cf_runloop_stop(info);
            }
            let mp_ctx = ObsCtx {
                version: 0,
                info: rl,
                retain: std::ptr::null(),
                release: std::ptr::null(),
                copy_desc: std::ptr::null(),
            };
            let mut should_free = false;
            let mp = runloop::cf_mach_port_create(
                std::ptr::null(),
                mp_cb as *const c_void,
                &mp_ctx as *const ObsCtx as *const c_void,
                &mut should_free,
            );
            let port_name = runloop::cf_mach_port_get_port(mp);
            assert_eq!(
                mach_ipc::mach_port_insert_right(
                    1,
                    port_name,
                    port_name,
                    mach_ipc_broker::MACH_MSG_TYPE_MAKE_SEND,
                ),
                0
            );
            let mp_src = runloop::cf_mach_port_create_runloop_source(std::ptr::null(), mp, 0);
            runloop::cf_runloop_add_source(rl, mp_src, std::ptr::null());

            // Send a Mach message from another thread while CFRunLoopRunInMode is sleeping in epoll_wait
            let sender = std::thread::spawn(move || {
                std::thread::sleep(std::time::Duration::from_millis(15));
                let mut hdr = mach_ipc::MachMsgHeader {
                    msgh_bits: mach_ipc_broker::MACH_MSG_TYPE_COPY_SEND,
                    msgh_size: 24,
                    msgh_remote_port: port_name,
                    msgh_local_port: 0,
                    msgh_voucher_port: 0,
                    msgh_id: 4242,
                };
                assert_eq!(
                    mach_ipc::mach_msg(&mut hdr, mach_ipc_broker::MACH_SEND_MSG, 24, 0, 0, 0, 0),
                    0
                );
            });
            let rc = runloop::cf_runloop_run_in_mode(std::ptr::null(), 2.0, false);
            sender.join().unwrap();
            assert_eq!(rc, 2); // kCFRunLoopRunStopped (stopped by mp_cb)
            assert_eq!(MP_MSG_ID.load(Ordering::Acquire), 4242);

            runloop::cf_runloop_remove_source(rl, mp_src, std::ptr::null());
            runloop::cf_mach_port_invalidate(mp);
            sysctl::cf_release(mp);
            runloop::cf_runloop_remove_observer(rl, o_early, std::ptr::null());
            runloop::cf_runloop_remove_observer(rl, o_late, std::ptr::null());
            runloop::cf_runloop_remove_observer(rl, o_one, std::ptr::null());
            runloop::cf_runloop_remove_source(rl, src, std::ptr::null());
        })
        .join()
        .unwrap();
    }

    #[test]
    fn chromium_message_pump_cfrunloop_observer_stack_invariant_and_vm_kernel_page_size() {
        // 1. Verify _vm_kernel_page_size / _vm_page_mask / _vm_page_shift (Sketch.app unblocker)
        let mut syms = HashMap::new();
        register_symbols(&mut syms);
        for sym in [
            "_vm_page_size",
            "_vm_page_mask",
            "_vm_page_shift",
            "_vm_kernel_page_size",
            "_vm_kernel_page_mask",
            "_vm_kernel_page_shift",
        ] {
            assert!(syms.contains_key(sym), "missing symbol {sym}");
        }
        assert_eq!(unsafe { *(syms["_vm_kernel_page_size"] as *const usize) }, 4096);
        assert_eq!(unsafe { *(syms["_vm_page_mask"] as *const usize) }, 4095);
        assert_eq!(unsafe { *(syms["_vm_page_shift"] as *const u32) }, 12);

        // 2. Simulate Chromium MessagePumpCFRunLoopBase exact stack_ + before_wait_nesting_levels_
        //    invariants across CFRunLoopRunInMode (including PreWaitObserver scheduling a timer!)
        //    and cf_runloop_pump_current.
        std::thread::spawn(|| {
            let rl = runloop::cf_runloop_get_current();
            let custom_mode = cf_extra::new_cf_string_from_str("com.obuntu.CustomMode");

            #[repr(C)]
            struct SimpleCtx {
                version: isize,
                info: *mut c_void,
                retain: *const c_void,
                release: *const c_void,
                copy_desc: *const c_void,
            }

            struct PumpState {
                rl: *mut c_void,
                timer: *mut c_void,
                nesting_level: i32,
                stack: Vec<i32>,
                before_wait_levels: Vec<i32>,
                timer_fires: usize,
                saw_custom_mode: bool,
                schedule_in_prewait: bool,
            }

            extern "C" fn enter_exit_obs(_o: *mut c_void, act: usize, info: *mut c_void) {
                let st = unsafe { &mut *(info as *mut PumpState) };
                if act == runloop::K_CF_RUN_LOOP_ENTRY {
                    st.nesting_level += 1;
                    st.stack.push(st.nesting_level);
                } else if act == runloop::K_CF_RUN_LOOP_EXIT {
                    assert!(!st.stack.is_empty(), "CHECK(!stack_.empty()) failed on EXIT!");
                    st.stack.pop();
                    assert!(
                        st.before_wait_levels.is_empty(),
                        "CHECK(before_wait_nesting_levels_.empty()) failed on EXIT!"
                    );
                    st.nesting_level -= 1;
                }
            }

            extern "C" fn pre_wait_obs(_o: *mut c_void, _act: usize, info: *mut c_void) {
                let st = unsafe { &mut *(info as *mut PumpState) };
                assert!(!st.stack.is_empty(), "CHECK(!stack_.empty()) failed in PreWaitObserver!");
                st.stack.pop();
                st.before_wait_levels.push(st.nesting_level);
                // Reproduces exact Spotify/Teams scenario: PreWaitObserver schedules immediate delayed timer!
                if st.schedule_in_prewait {
                    st.schedule_in_prewait = false;
                    runloop::cf_runloop_timer_set_next_fire(st.timer, runloop::cf_absolute_time_now() - 1.0);
                }
            }

            extern "C" fn after_wait_obs(_o: *mut c_void, _act: usize, info: *mut c_void) {
                let st = unsafe { &mut *(info as *mut PumpState) };
                if st.before_wait_levels.last().copied() == Some(st.nesting_level) {
                    st.before_wait_levels.pop();
                    st.stack.push(st.nesting_level);
                }
            }

            extern "C" fn delayed_work_timer(_t: *mut c_void, info: *mut c_void) {
                let st = unsafe { &mut *(info as *mut PumpState) };
                // Exact Chromium CHECK at CEF 0x2adee54: 0x90(%rbx) != 0x98(%rbx)!
                assert!(!st.stack.is_empty(), "CHECK(!stack_.empty()) failed in RunDelayedWorkTimer!");
                st.timer_fires += 1;
                let cur_mode = runloop::cf_runloop_copy_current_mode(st.rl);
                if cf_extra::cf_string_to_rust(cur_mode).as_deref() == Some("com.obuntu.CustomMode") {
                    st.saw_custom_mode = true;
                }
                sysctl::cf_release(cur_mode);
            }

            let mut state = Box::new(PumpState {
                rl,
                timer: std::ptr::null_mut(),
                nesting_level: 0,
                stack: Vec::new(),
                before_wait_levels: Vec::new(),
                timer_fires: 0,
                saw_custom_mode: false,
                schedule_in_prewait: true,
            });
            let st_ptr = (&mut *state as *mut PumpState) as *mut c_void;
            let ctx = SimpleCtx {
                version: 0,
                info: st_ptr,
                retain: std::ptr::null(),
                release: std::ptr::null(),
                copy_desc: std::ptr::null(),
            };

            let tmr = runloop::cf_runloop_timer_create(
                std::ptr::null(),
                1.0e100, // kCFTimeIntervalMax (must NOT fire spuriously!)
                1.0e100,
                0,
                0,
                delayed_work_timer as *const c_void,
                &ctx as *const SimpleCtx as *const c_void,
            );
            state.timer = tmr;
            // In the app's own mode and that of its nested loops, as with common modes.
            let common = cf_extra::K_CF_RUNLOOP_COMMON_MODES.0;
            runloop::cf_runloop_add_common_mode(rl, custom_mode);
            runloop::cf_runloop_add_timer(rl, tmr, common);

            let o_ee = runloop::cf_runloop_observer_create(
                std::ptr::null(),
                runloop::K_CF_RUN_LOOP_ENTRY | runloop::K_CF_RUN_LOOP_EXIT,
                true,
                0,
                enter_exit_obs as *const c_void,
                &ctx as *const SimpleCtx as *const c_void,
            );
            let o_pw = runloop::cf_runloop_observer_create(
                std::ptr::null(),
                runloop::K_CF_RUN_LOOP_BEFORE_WAITING,
                true,
                0,
                pre_wait_obs as *const c_void,
                &ctx as *const SimpleCtx as *const c_void,
            );
            let o_aw = runloop::cf_runloop_observer_create(
                std::ptr::null(),
                runloop::K_CF_RUN_LOOP_AFTER_WAITING,
                true,
                0,
                after_wait_obs as *const c_void,
                &ctx as *const SimpleCtx as *const c_void,
            );
            runloop::cf_runloop_add_observer(rl, o_ee, common);
            runloop::cf_runloop_add_observer(rl, o_pw, common);
            runloop::cf_runloop_add_observer(rl, o_aw, common);

            // 1st & 2nd CFRunLoopRunInMode calls (just like MessagePumpNSRunLoop::DoRun!)
            let rc1 = runloop::cf_runloop_run_in_mode(custom_mode, 0.05, true);
            assert_eq!(rc1, 3); // A timer is no source, so it goes on until the time is up
            assert_eq!(state.timer_fires, 1);
            assert!(state.saw_custom_mode);
            assert!(state.stack.is_empty() && state.before_wait_levels.is_empty());

            // Non-blocking seconds == 0.0 poll must stay balanced!
            let rc2 = runloop::cf_runloop_run_in_mode(custom_mode, 0.0, false);
            assert_eq!(rc2, 3);
            assert!(state.stack.is_empty() && state.before_wait_levels.is_empty());

            // cf_runloop_pump_current cycles with PreWaitObserver scheduling a timer + EXIT at end!
            state.schedule_in_prewait = true;
            assert!(runloop::cf_runloop_pump_current(4));
            assert_eq!(state.timer_fires, 2);
            runloop::cf_runloop_pump_current(4);
            runloop::cf_runloop_notify_observers(rl, runloop::K_CF_RUN_LOOP_EXIT);
            assert!(state.stack.is_empty() && state.before_wait_levels.is_empty());
            assert_eq!(state.nesting_level, 0);

            runloop::cf_runloop_remove_observer(rl, o_ee, common);
            runloop::cf_runloop_remove_observer(rl, o_pw, common);
            runloop::cf_runloop_remove_observer(rl, o_aw, common);
            runloop::cf_runloop_remove_timer(rl, tmr, common);
            sysctl::cf_release(custom_mode);
        })
        .join()
        .unwrap();
    }

    #[test]
    fn cf_runloop_handler_observers_timers_and_main_queue_drain() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        let mut syms = HashMap::new();
        register_symbols(&mut syms);
        assert!(syms.contains_key("_CFRunLoopObserverCreateWithHandler"));
        assert!(syms.contains_key("_CFRunLoopTimerCreateWithHandler"));

        #[repr(C)]
        struct BlockDesc {
            reserved: usize,
            size: usize,
        }
        #[repr(C)]
        struct ObsHandlerBlock {
            isa: *const c_void,
            flags: i32,
            reserved: i32,
            invoke: extern "C" fn(*mut c_void, *mut c_void, usize),
            desc: *const BlockDesc,
            hits_ptr: usize,
            last_obs_ptr: usize,
            last_act_ptr: usize,
        }
        #[repr(C)]
        struct TmrHandlerBlock {
            isa: *const c_void,
            flags: i32,
            reserved: i32,
            invoke: extern "C" fn(*mut c_void, *mut c_void),
            desc: *const BlockDesc,
            hits_ptr: usize,
            last_tmr_ptr: usize,
        }
        #[repr(C)]
        struct VoidBlock {
            isa: *const c_void,
            flags: i32,
            reserved: i32,
            invoke: extern "C" fn(*mut c_void),
            desc: *const BlockDesc,
            hits_ptr: usize,
        }

        static OBS_DESC: BlockDesc = BlockDesc {
            reserved: 0,
            size: std::mem::size_of::<ObsHandlerBlock>(),
        };
        static TMR_DESC: BlockDesc = BlockDesc {
            reserved: 0,
            size: std::mem::size_of::<TmrHandlerBlock>(),
        };
        static VOID_DESC: BlockDesc = BlockDesc {
            reserved: 0,
            size: std::mem::size_of::<VoidBlock>(),
        };

        extern "C" fn obs_invoke(blk_raw: *mut c_void, obs: *mut c_void, act: usize) {
            let b = unsafe { &*(blk_raw as *const ObsHandlerBlock) };
            unsafe {
                (*(b.hits_ptr as *const AtomicUsize)).fetch_add(1, Ordering::AcqRel);
                (*(b.last_obs_ptr as *const AtomicUsize)).store(obs as usize, Ordering::Release);
                (*(b.last_act_ptr as *const AtomicUsize)).store(act, Ordering::Release);
            }
        }
        extern "C" fn tmr_invoke(blk_raw: *mut c_void, tmr: *mut c_void) {
            let b = unsafe { &*(blk_raw as *const TmrHandlerBlock) };
            unsafe {
                (*(b.hits_ptr as *const AtomicUsize)).fetch_add(1, Ordering::AcqRel);
                (*(b.last_tmr_ptr as *const AtomicUsize)).store(tmr as usize, Ordering::Release);
            }
        }
        extern "C" fn void_invoke(blk_raw: *mut c_void) {
            let b = unsafe { &*(blk_raw as *const VoidBlock) };
            unsafe {
                (*(b.hits_ptr as *const AtomicUsize)).fetch_add(1, Ordering::AcqRel);
            }
        }

        // 1. Test CFRunLoopObserverCreateWithHandler (repeating + one-shot) & CFRunLoopTimerCreateWithHandler
        //    on an isolated worker thread runloop, clobbering stack blocks after create to verify heap copy!
        std::thread::spawn(|| {
            let rl = runloop::cf_runloop_get_current();
            let rep_hits = Box::new(AtomicUsize::new(0));
            let rep_last_obs = Box::new(AtomicUsize::new(0));
            let rep_last_act = Box::new(AtomicUsize::new(0));
            let mut stack_rep_blk = ObsHandlerBlock {
                isa: std::ptr::null(),
                flags: 0,
                reserved: 0,
                invoke: obs_invoke,
                desc: &OBS_DESC,
                hits_ptr: (&*rep_hits as *const AtomicUsize) as usize,
                last_obs_ptr: (&*rep_last_obs as *const AtomicUsize) as usize,
                last_act_ptr: (&*rep_last_act as *const AtomicUsize) as usize,
            };
            let rep_obs = runloop::cf_runloop_observer_create_with_handler(
                std::ptr::null(),
                runloop::K_CF_RUN_LOOP_BEFORE_WAITING | runloop::K_CF_RUN_LOOP_AFTER_WAITING,
                1,
                0,
                &mut stack_rep_blk as *mut ObsHandlerBlock as *mut c_void,
            );
            unsafe { std::ptr::write_volatile(&mut stack_rep_blk.hits_ptr, 0); }

            let oneshot_hits = Box::new(AtomicUsize::new(0));
            let oneshot_last_obs = Box::new(AtomicUsize::new(0));
            let oneshot_last_act = Box::new(AtomicUsize::new(0));
            let mut stack_one_blk = ObsHandlerBlock {
                isa: std::ptr::null(),
                flags: 0,
                reserved: 0,
                invoke: obs_invoke,
                desc: &OBS_DESC,
                hits_ptr: (&*oneshot_hits as *const AtomicUsize) as usize,
                last_obs_ptr: (&*oneshot_last_obs as *const AtomicUsize) as usize,
                last_act_ptr: (&*oneshot_last_act as *const AtomicUsize) as usize,
            };
            let one_obs = runloop::cf_runloop_observer_create_with_handler(
                std::ptr::null(),
                runloop::K_CF_RUN_LOOP_BEFORE_WAITING,
                0,
                0,
                &mut stack_one_blk as *mut ObsHandlerBlock as *mut c_void,
            );
            unsafe { std::ptr::write_volatile(&mut stack_one_blk.hits_ptr, 0); }

            let tmr_hits = Box::new(AtomicUsize::new(0));
            let tmr_last = Box::new(AtomicUsize::new(0));
            let mut stack_tmr_blk = TmrHandlerBlock {
                isa: std::ptr::null(),
                flags: 0,
                reserved: 0,
                invoke: tmr_invoke,
                desc: &TMR_DESC,
                hits_ptr: (&*tmr_hits as *const AtomicUsize) as usize,
                last_tmr_ptr: (&*tmr_last as *const AtomicUsize) as usize,
            };
            let tmr = runloop::cf_runloop_timer_create_with_handler(
                std::ptr::null(),
                runloop::cf_absolute_time_now() - 1.0,
                0.0,
                0,
                0,
                &mut stack_tmr_blk as *mut TmrHandlerBlock as *mut c_void,
            );
            unsafe { std::ptr::write_volatile(&mut stack_tmr_blk.hits_ptr, 0); }

            runloop::cf_runloop_add_observer(rl, rep_obs, std::ptr::null());
            runloop::cf_runloop_add_observer(rl, one_obs, std::ptr::null());
            runloop::cf_runloop_add_timer(rl, tmr, std::ptr::null());

            assert!(runloop::cf_runloop_pump_current(4));
            assert_eq!(tmr_hits.load(Ordering::Acquire), 1);
            assert_eq!(tmr_last.load(Ordering::Acquire), tmr as usize);
            assert_eq!(rep_hits.load(Ordering::Acquire), 1);
            assert_eq!(rep_last_obs.load(Ordering::Acquire), rep_obs as usize);
            assert_eq!(rep_last_act.load(Ordering::Acquire), runloop::K_CF_RUN_LOOP_BEFORE_WAITING);
            assert_eq!(oneshot_hits.load(Ordering::Acquire), 1);
            assert_eq!(oneshot_last_obs.load(Ordering::Acquire), one_obs as usize);

            // Second cycle fires AFTER_WAITING + BEFORE_WAITING on rep_obs, never again on one_obs
            runloop::cf_runloop_pump_current(4);
            assert_eq!(rep_hits.load(Ordering::Acquire), 3);
            assert_eq!(oneshot_hits.load(Ordering::Acquire), 1);
            assert_eq!(tmr_hits.load(Ordering::Acquire), 1);

            runloop::cf_runloop_observer_invalidate(rep_obs);
            runloop::cf_runloop_timer_invalidate(tmr);
            runloop::cf_runloop_pump_current(4);
            assert_eq!(rep_hits.load(Ordering::Acquire), 3);

            runloop::cf_runloop_remove_observer(rl, rep_obs, std::ptr::null());
            runloop::cf_runloop_remove_observer(rl, one_obs, std::ptr::null());
            runloop::cf_runloop_remove_timer(rl, tmr, std::ptr::null());
        })
        .join()
        .unwrap();

        // 2. Verify GCD main-queue dispatch_async + dispatch_after drain cleanly on cf_runloop_get_main()
        let async_hits = Box::new(AtomicUsize::new(0));
        let mut main_blk = VoidBlock {
            isa: std::ptr::null(),
            flags: 0,
            reserved: 0,
            invoke: void_invoke,
            desc: &VOID_DESC,
            hits_ptr: (&*async_hits as *const AtomicUsize) as usize,
        };
        work_blocks::dispatch_async(
            sync::dispatch_get_main_queue(),
            &mut main_blk as *mut VoidBlock as *mut c_void,
        );
        unsafe { std::ptr::write_volatile(&mut main_blk.hits_ptr, 0); }

        let after_hits = Box::new(AtomicUsize::new(0));
        extern "C" fn after_fn(raw: *mut c_void) {
            unsafe { (*(raw as *const AtomicUsize)).fetch_add(1, Ordering::AcqRel); }
        }
        let main_q_sym = (&raw mut mach_sys::DISPATCH_MAIN_Q) as *mut c_void;
        sync::dispatch_after_f(
            sync::dispatch_time(0, 5_000_000),
            main_q_sym,
            (&*after_hits as *const AtomicUsize) as *mut c_void,
            after_fn,
        );

        let main_rl = runloop::cf_runloop_get_main();
        assert!(runloop::cf_runloop_pump_once(main_rl));
        assert_eq!(async_hits.load(Ordering::Acquire), 1);

        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while after_hits.load(Ordering::Acquire) == 0 && std::time::Instant::now() < deadline {
            runloop::cf_runloop_pump_once(main_rl);
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert_eq!(after_hits.load(Ordering::Acquire), 1);
    }

    #[test]
    fn cf_collections_retain_release_callbacks_and_scoped_iosurface_numbers() {
        use std::sync::atomic::{AtomicIsize, Ordering};

        // 1. Exact Chromium ui/gfx/mac/io_surface.cc ScopedCFTypeRef pattern:
        //    CFNumberCreate -> CFDictionarySetValue -> immediate CFRelease(num)!
        let dict = cf::cf_dict_create_mutable(
            std::ptr::null(),
            6,
            &cf_extra::K_CF_TYPE_DICT_KEY_CALLBACKS as *const _ as *const c_void,
            &cf_extra::K_CF_TYPE_DICT_VALUE_CALLBACKS as *const _ as *const c_void,
        );
        let pairs: [(&str, i32); 6] = [
            ("IOSurfaceWidth", 1280),
            ("IOSurfaceHeight", 720),
            ("IOSurfaceBytesPerElement", 4),
            ("IOSurfaceBytesPerRow", 5120),
            ("IOSurfacePixelFormat", 0x4247_5241),
            ("IOSurfaceAllocSize", 3_686_400),
        ];
        for (kname, val) in pairs {
            let key = cf_extra::new_cf_string_from_str(kname);
            let num = cf::cf_number_create(std::ptr::null(), 3 /* kCFNumberSInt32Type */, &val as *const i32 as *const c_void);
            assert_eq!(sysctl::cf_get_retain_count(num), 1);
            cf::cf_dict_set_value(dict, key, num);
            assert_eq!(sysctl::cf_get_retain_count(num), 2, "dict must retain value");
            assert_eq!(sysctl::cf_get_retain_count(key), 2, "dict must retain key");
            // Immediate ScopedCFTypeRef release! Must NOT free num or key!
            sysctl::cf_release(num);
            sysctl::cf_release(key);
        }

        // Verify all 6 entries are distinct and hold their exact integer values!
        let mut seen_ptrs = std::collections::HashSet::new();
        for (kname, expected) in pairs {
            let lookup = cf_extra::new_cf_string_from_str(kname);
            let vptr = cf::cf_dict_get_value(dict, lookup);
            sysctl::cf_release(lookup);
            assert!(!vptr.is_null(), "missing {kname}");
            assert!(seen_ptrs.insert(vptr as usize), "dangling/reused CFNumber pointer for {kname}!");
            let mut got = 0i32;
            assert!(cf::cf_number_get_value(vptr, 3, &mut got as *mut i32 as *mut c_void));
            assert_eq!(got, expected, "wrong value for {kname}");
        }

        // Replace + remove + release dict must cleanly drop everything
        let wkey = cf_extra::new_cf_string_from_str("IOSurfaceWidth");
        let new_w = 1920i32;
        let new_w_num = cf::cf_number_create(std::ptr::null(), 3, &new_w as *const i32 as *const c_void);
        cf::cf_dict_replace_value(dict, wkey, new_w_num);
        sysctl::cf_release(new_w_num);
        let mut got_w = 0i32;
        assert!(cf::cf_number_get_value(cf::cf_dict_get_value(dict, wkey), 3, &mut got_w as *mut i32 as *mut c_void));
        assert_eq!(got_w, 1920);
        sysctl::cf_release(wkey);
        sysctl::cf_release(dict);

        // 2. Verify custom retain/release balance on CFArray, CFDictionary, and CFSet
        static LIVE_REFS: AtomicIsize = AtomicIsize::new(0);
        extern "C" fn custom_retain(_a: *const c_void, v: *const c_void) -> *const c_void {
            LIVE_REFS.fetch_add(1, Ordering::AcqRel);
            v
        }
        extern "C" fn custom_release(_a: *const c_void, _v: *const c_void) {
            LIVE_REFS.fetch_sub(1, Ordering::AcqRel);
        }
        let custom_arr_cb = cf_extra::CfArrayCallBacks {
            version: 0,
            retain: Some(custom_retain),
            release: Some(custom_release),
            copy_description: None,
            equal: None,
        };
        let arr = cf::cf_array_create_mutable(std::ptr::null(), 4, &custom_arr_cb as *const _ as *const c_void);
        cf::cf_array_append_value(arr, 0x1001 as *const c_void);
        cf::cf_array_append_value(arr, 0x1002 as *const c_void);
        assert_eq!(LIVE_REFS.load(Ordering::Acquire), 2);
        cf::cf_array_set_value_at_index(arr, 0, 0x1003 as *const c_void);
        assert_eq!(LIVE_REFS.load(Ordering::Acquire), 2);
        cf::cf_array_remove_value_at_index(arr, 1);
        assert_eq!(LIVE_REFS.load(Ordering::Acquire), 1);
        sysctl::cf_release(arr);
        assert_eq!(LIVE_REFS.load(Ordering::Acquire), 0);

        let set = cf::cf_set_create_mutable(std::ptr::null(), 4, &custom_arr_cb as *const _ as *const c_void);
        cf::cf_set_add_value(set, 0x2001 as *const c_void);
        cf::cf_set_add_value(set, 0x2001 as *const c_void); // duplicate must NOT double-retain
        assert_eq!(LIVE_REFS.load(Ordering::Acquire), 1);
        sysctl::cf_release(set);
        assert_eq!(LIVE_REFS.load(Ordering::Acquire), 0);
    }

    #[test]
    fn mach_waitable_event_concurrent_signal_and_broker_fd_gc_and_shm_entries() {
        use crate::mach_ipc_broker::{
            BrokerClient, MACH_MSG_SUCCESS, MACH_MSG_TYPE_COPY_SEND, MACH_RCV_MSG, MACH_RCV_TIMEOUT,
            MACH_SEND_MSG, MACH_SEND_TIMED_OUT, MACH_SEND_TIMEOUT, MPO_INSERT_SEND_RIGHT, MPO_QLIMIT,
        };

        let tmp_dir = std::env::temp_dir().join(format!("obuntu-we-gc-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp_dir);
        let client = std::sync::Arc::new(BrokerClient::connect_at(&tmp_dir).expect("broker connect"));

        // 1. Concurrent Chromium WaitableEvent::Signal() on a qlimit=1 port constructed with
        //    MPO_QLIMIT | MPO_INSERT_SEND_RIGHT: EVERY call must return KERN_SUCCESS or MACH_SEND_TIMED_OUT!
        let port = client
            .port_construct(MPO_QLIMIT | MPO_INSERT_SEND_RIGHT | 0x21 /* STRICT|GUARD */, 1)
            .expect("port_construct");
        let mut threads = Vec::new();
        for _ in 0..4 {
            let c = std::sync::Arc::clone(&client);
            threads.push(std::thread::spawn(move || {
                for _ in 0..100 {
                    let mut msg = [0u8; 24];
                    msg[0..4].copy_from_slice(&MACH_MSG_TYPE_COPY_SEND.to_le_bytes());
                    msg[4..8].copy_from_slice(&24u32.to_le_bytes());
                    msg[8..12].copy_from_slice(&port.to_le_bytes());
                    let kr = c.mach_msg(
                        msg.as_mut_ptr(),
                        MACH_SEND_MSG | MACH_SEND_TIMEOUT,
                        24,
                        0,
                        0,
                        0,
                    );
                    assert!(
                        kr == MACH_MSG_SUCCESS || kr == MACH_SEND_TIMED_OUT,
                        "WaitableEvent::Signal unexpected kr={kr:#x}"
                    );
                }
            }));
        }
        // Drain concurrently
        let mut rx = [0u8; 64];
        let _ = client.mach_msg(rx.as_mut_ptr(), MACH_RCV_MSG | MACH_RCV_TIMEOUT, 0, 64, port, 10);
        for t in threads {
            t.join().unwrap();
        }
        assert_eq!(client.port_destruct(port, -1), 0);

        // 2. Broker FD GC stress test: exceed Linux's default 1024 FD cap by creating & destroying
        //    1200 WaitableEvent ports + 1200 mach_make_memory_entry_64 shared memory entries!
        for _ in 0..1200 {
            let p = client
                .port_construct(MPO_QLIMIT | MPO_INSERT_SEND_RIGHT, 1)
                .expect("port_construct must never exhaust FDs");
            assert_eq!(client.port_destruct(p, -1), 0);
        }
        for _ in 0..1200 {
            let mut sz = 4096u64;
            let mut handle = 0u32;
            let kr = mach_sys::mach_make_memory_entry_64_with(
                &client,
                &mut sz,
                0,
                0x020003, // MAP_MEM_NAMED_CREATE | VM_PROT_READ | VM_PROT_WRITE
                &mut handle,
                0,
            );
            assert_eq!(kr, 0, "mach_make_memory_entry_64 must never return KERN_FAILURE(5) under load");
            // Sub-entry from parent_entry with req_sz = 0 & VM_PROT_READ
            let mut ro_sz = 0u64;
            let mut ro_handle = 0u32;
            let kr2 = mach_sys::mach_make_memory_entry_64_with(
                &client,
                &mut ro_sz,
                0,
                1, // VM_PROT_READ
                &mut ro_handle,
                handle,
            );
            assert_eq!(kr2, 0);
            assert_eq!(ro_sz, 4096);
            assert_eq!(client.port_deallocate(ro_handle), 0);
            assert_eq!(client.port_deallocate(handle), 0);
        }

        let _ = std::fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn cf_locale_components_mounted_volumes_and_proxies_work() {
        // 1. CFLocaleCreateComponentsFromLocaleIdentifier / CopyPreferredLanguages
        let k_lang = cf_extra::new_cf_string_from_str("kCFLocaleLanguageCodeKey");
        let k_country = cf_extra::new_cf_string_from_str("kCFLocaleCountryCodeKey");
        let id_zh = cf_extra::new_cf_string_from_str("zh-Hant-TW");
        let comps = cf_extra::cf_locale_create_components(std::ptr::null(), id_zh);
        let k_script = cf_extra::new_cf_string_from_str("kCFLocaleScriptCodeKey");
        assert_eq!(cf_extra::cf_string_to_rust(cf::cf_dict_get_value(comps, k_lang)).as_deref(), Some("zh"));
        assert_eq!(cf_extra::cf_string_to_rust(cf::cf_dict_get_value(comps, k_script)).as_deref(), Some("Hant"));
        assert_eq!(cf_extra::cf_string_to_rust(cf::cf_dict_get_value(comps, k_country)).as_deref(), Some("TW"));
        let langs = cf_extra::cf_locale_copy_preferred_langs();
        assert!(cf::cf_array_get_count(langs) >= 1);
        for p in [k_lang, k_country, id_zh, comps, k_script, langs] {
            sysctl::cf_release(p);
        }

        // 2. CFURLEnumeratorCreateForMountedVolumes
        let en = cf_extra::cf_url_enum_create(std::ptr::null(), std::ptr::null(), 0);
        let mut vols = Vec::new();
        loop {
            let mut u = std::ptr::null_mut();
            let rc = cf_extra::cf_url_enum_next(en, &mut u, std::ptr::null_mut());
            if rc != 1 {
                assert_eq!(rc, 2);
                break;
            }
            assert!(!u.is_null());
            let p = cf_extra::cf_url_copy_file_system_path(u, 0);
            vols.push(cf_extra::cf_string_to_rust(p).unwrap_or_default());
            sysctl::cf_release(p);
            sysctl::cf_release(u);
        }
        assert!(vols.iter().any(|v| v == "/"), "mounted volumes missing /: {vols:?}");
        sysctl::cf_release(en);

        // 4. CFNetworkCopyProxiesForURL with explicit proxy settings & ExceptionsList
        let settings = cf::cf_dict_create_mutable(
            std::ptr::null(),
            0,
            cf_extra::k_cf_type_dict_key_callbacks_ptr(),
            &cf_extra::K_CF_TYPE_DICT_VALUE_CALLBACKS as *const _ as *const c_void,
        );
        let one: i32 = 1;
        let port: i32 = 8080;
        let n_one = cf::cf_number_create(std::ptr::null(), 3, &one as *const i32 as *const c_void);
        let n_port = cf::cf_number_create(std::ptr::null(), 3, &port as *const i32 as *const c_void);
        let k_en = cf_extra::new_cf_string_from_str("HTTPEnable");
        let k_pr = cf_extra::new_cf_string_from_str("HTTPProxy");
        let k_po = cf_extra::new_cf_string_from_str("HTTPPort");
        let k_ex = cf_extra::new_cf_string_from_str("ExceptionsList");
        let v_pr = cf_extra::new_cf_string_from_str("proxy.corp");
        let ex_arr = cf::cf_array_create_mutable(
            std::ptr::null(),
            0,
            &cf_extra::K_CF_TYPE_ARRAY_CALLBACKS as *const _ as *const c_void,
        );
        let pat = cf_extra::new_cf_string_from_str("*.internal.local");
        cf::cf_array_append_value(ex_arr, pat);
        cf::cf_dict_set_value(settings, k_en, n_one);
        cf::cf_dict_set_value(settings, k_pr, v_pr);
        cf::cf_dict_set_value(settings, k_po, n_port);
        cf::cf_dict_set_value(settings, k_ex, ex_arr);

        let url_ext = cf_extra::new_cf_string_from_str("http://example.com/test");
        let url_int = cf_extra::new_cf_string_from_str("http://api.internal.local/test");
        let k_type = cf_extra::new_cf_string_from_str("kCFProxyTypeKey");
        let k_host = cf_extra::new_cf_string_from_str("kCFProxyHostNameKey");
        let k_pnum = cf_extra::new_cf_string_from_str("kCFProxyPortNumberKey");

        let arr_ext = cf_extra::cf_network_copy_proxies_for_url(url_ext, settings);
        assert_eq!(cf::cf_array_get_count(arr_ext), 1);
        let d_ext = cf::cf_array_get_value_at_index(arr_ext, 0);
        assert_eq!(cf_extra::cf_string_to_rust(cf::cf_dict_get_value(d_ext, k_type)).as_deref(), Some("kCFProxyTypeHTTP"));
        assert_eq!(cf_extra::cf_string_to_rust(cf::cf_dict_get_value(d_ext, k_host)).as_deref(), Some("proxy.corp"));
        let mut got_port: i32 = 0;
        assert!(cf::cf_number_get_value(cf::cf_dict_get_value(d_ext, k_pnum), 3, &mut got_port as *mut i32 as *mut c_void));
        assert_eq!(got_port, 8080);

        let arr_int = cf_extra::cf_network_copy_proxies_for_url(url_int, settings);
        assert_eq!(cf::cf_array_get_count(arr_int), 1);
        let d_int = cf::cf_array_get_value_at_index(arr_int, 0);
        assert_eq!(cf_extra::cf_string_to_rust(cf::cf_dict_get_value(d_int, k_type)).as_deref(), Some("kCFProxyTypeNone"));

        for p in [settings, n_one, n_port, k_en, k_pr, k_po, k_ex, v_pr, ex_arr, pat, url_ext, url_int, k_type, k_host, k_pnum, arr_ext, arr_int] {
            sysctl::cf_release(p);
        }
    }
}
