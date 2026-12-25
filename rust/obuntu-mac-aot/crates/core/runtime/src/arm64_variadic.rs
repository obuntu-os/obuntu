//! Apple arm64 → x86_64 SysV bridge for variadic C functions.
//!
//! Apple's arm64 ABI passes every unnamed (`...`) argument in consecutive 8-byte stack slots
//! (integers and floating point alike), and an arm64 `va_list` is a plain pointer to such slots.
//! x86_64 instead passes variadic arguments in registers. An x86_64 `va_list` whose register
//! save areas are marked exhausted (`gp_offset = 48`, `fp_offset = 304`) makes the callee read
//! every argument sequentially from `overflow_arg_area`, which is exactly the arm64 layout.
//! So variadic calls are forwarded to the `v*` variant with such a `va_list`, which handles any
//! argument count and floating-point arguments.

use obuntu_aot_arm64::Arm64Context;

#[repr(C)]
struct X64VaList {
    gp_offset: u32,
    fp_offset: u32,
    overflow_arg_area: *mut u8,
    reg_save_area: *mut u8,
}

impl X64VaList {
    fn over(args: u64) -> Self {
        X64VaList { gp_offset: 48, fp_offset: 304, overflow_arg_area: args as *mut u8, reg_save_area: std::ptr::null_mut() }
    }
}

/// `(variadic function, named argument count, matching va_list function)`.
const FORMAT_VARIADICS: &[(&str, usize, &str)] = &[
    ("_printf", 1, "_vprintf"),
    ("_fprintf", 2, "_vfprintf"),
    ("_sprintf", 2, "_vsprintf"),
    ("_snprintf", 3, "_vsnprintf"),
    ("_asprintf", 2, "_vasprintf"),
    ("_dprintf", 2, "_vdprintf"),
    ("_scanf", 1, "_vscanf"),
    ("_fscanf", 2, "_vfscanf"),
    ("_sscanf", 2, "_vsscanf"),
    ("_syslog", 2, "_vsyslog"),
    ("_wprintf", 1, "_vwprintf"),
    ("_fwprintf", 2, "_vfwprintf"),
    ("_swprintf", 3, "_vswprintf"),
    ("_wscanf", 1, "_vwscanf"),
    ("_fwscanf", 2, "_vfwscanf"),
    ("_swscanf", 2, "_vswscanf"),
    ("_warn", 1, "_vwarn"),
    ("_warnx", 1, "_vwarnx"),
    ("_err", 2, "_verr"),
    ("_errx", 2, "_verrx"),
    ("___sprintf_chk", 4, "___vsprintf_chk"),
    ("___snprintf_chk", 5, "___vsnprintf_chk"),
    ("_snprintf_l", 4, "_vsnprintf_l"),
    ("_asprintf_l", 3, "_vasprintf_l"),
    ("_asl_log", 4, "_asl_vlog"),
    ("_sqlite3_mprintf", 1, "_sqlite3_vmprintf"),
    ("_sqlite3_snprintf", 3, "_sqlite3_vsnprintf"),
    ("_sqlite3_str_appendf", 2, "_sqlite3_str_vappendf"),
    ("_NSLog", 1, "_NSLogv"),
    ("_CFStringCreateWithFormat", 3, "_CFStringCreateWithFormatAndArguments"),
    ("_CFStringAppendFormat", 3, "_CFStringAppendFormatAndArguments"),
];

/// `(va_list function, index of its va_list argument)`.
const VA_LIST_FUNCTIONS: &[(&str, usize)] = &[
    ("_vprintf", 1),
    ("_vfprintf", 2),
    ("_vsprintf", 2),
    ("_vsnprintf", 3),
    ("_vasprintf", 2),
    ("_vdprintf", 2),
    ("_vscanf", 1),
    ("_vfscanf", 2),
    ("_vsscanf", 2),
    ("_vsyslog", 2),
    ("_vwprintf", 1),
    ("_vfwprintf", 2),
    ("_vswprintf", 3),
    ("_vwscanf", 1),
    ("_vfwscanf", 2),
    ("_vswscanf", 2),
    ("_vwarn", 1),
    ("_vwarnx", 1),
    ("_verr", 2),
    ("_verrx", 2),
    ("___vsprintf_chk", 4),
    ("___vsnprintf_chk", 5),
    ("_vsnprintf_l", 4),
    ("_vasprintf_l", 3),
    ("_asl_vlog", 4),
    ("_sqlite3_vmprintf", 1),
    ("_sqlite3_vsnprintf", 3),
    ("_sqlite3_str_vappendf", 2),
    ("_NSLogv", 1),
    ("_CFStringCreateWithFormatAndArguments", 3),
    ("_CFStringAppendFormatAndArguments", 3),
];

/// `(function, named argument count, variadic integer arguments it reads)`.
const SCALAR_VARIADICS: &[(&str, usize, usize)] = &[
    ("_open", 2, 1),
    ("_openat", 3, 1),
    ("_open_dprotected_np", 4, 1),
    ("_fcntl", 2, 1),
    ("_ioctl", 2, 1),
    ("_sem_open", 2, 2),
    ("_shm_open", 2, 1),
    ("_syscall", 1, 5),
    ("_semctl", 3, 1),
    ("_curl_easy_setopt", 2, 1),
    ("_curl_easy_getinfo", 2, 1),
    ("_curl_multi_setopt", 2, 1),
    ("_curl_share_setopt", 2, 1),
    ("_sqlite3_config", 1, 3),
    ("_sqlite3_db_config", 2, 3),
];

fn call6(fn_addr: usize, a: [u64; 6]) -> u64 {
    let f: extern "C" fn(u64, u64, u64, u64, u64, u64) -> u64 = unsafe { std::mem::transmute(fn_addr) };
    f(a[0], a[1], a[2], a[3], a[4], a[5])
}

fn named_args(c: &Arm64Context, n: usize) -> [u64; 6] {
    let mut a = [0u64; 6];
    a[..n].copy_from_slice(&c.x[..n]);
    a
}

/// Handles `symbol` if it is a variadic or `va_list` function; returns `false` otherwise.
pub fn bridge(c: &mut Arm64Context, fn_addr: usize, symbol: &str) -> bool {
    let base_sym = symbol.split('$').next().unwrap_or(symbol);
    let sp = c.x[31];
    if let Some(&(_, named, v_name)) = FORMAT_VARIADICS.iter().find(|(n, _, _)| *n == base_sym) {
        let Some(v_fn) = crate::abi_host::resolve_symbol(v_name) else { return false };
        let mut va = X64VaList::over(sp);
        let mut a = named_args(c, named);
        a[named] = &mut va as *mut X64VaList as u64;
        c.x[0] = call6(v_fn, a);
        return true;
    }
    if let Some(&(_, idx)) = VA_LIST_FUNCTIONS.iter().find(|(n, _)| *n == base_sym) {
        let mut va = X64VaList::over(c.x[idx]);
        let mut a = named_args(c, idx);
        a[idx] = &mut va as *mut X64VaList as u64;
        c.x[0] = call6(fn_addr, a);
        return true;
    }
    if let Some(&(_, named, extra)) = SCALAR_VARIADICS.iter().find(|(n, _, _)| *n == base_sym) {
        let mut a = named_args(c, named);
        let slots = sp as *const u64;
        for i in 0..extra.min(6 - named) {
            a[named + i] = if slots.is_null() { 0 } else { unsafe { *slots.add(i) } };
        }
        c.x[0] = call6(fn_addr, a);
        return true;
    }
    // A list of texts that ends with none.
    if let Some(list) = match base_sym {
        "_execl" => Some("_execv"),
        "_execlp" => Some("_execvp"),
        _ => None,
    } {
        let Some(f) = crate::abi_host::resolve_symbol(list) else { return false };
        let mut all = vec![c.x[1]];
        // SAFETY: the program ends its list, as the function asks.
        while all[all.len() - 1] != 0 {
            all.push(unsafe { *(sp as *const u64).add(all.len() - 1) });
        }
        c.x[0] = call6(f, [c.x[0], all.as_ptr() as u64, 0, 0, 0, 0]);
        return true;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_list_of_arguments_is_told_by_its_end() {
        // Told by a program that is not there, as one that is would take this one's place.
        let args = [c"b".as_ptr() as u64, 0, 7];
        let mut c = Arm64Context::default();
        (c.x[0], c.x[1], c.x[31]) = (c"/nowhere/at/all".as_ptr() as u64, c"a".as_ptr() as u64, args.as_ptr() as u64);
        assert!(bridge(&mut c, 1, "_execl"));
        assert_eq!(c.x[0] as i32, -1);
    }

    #[test]
    fn snprintf_reads_integer_and_double_arguments_from_the_arm64_stack() {
        let mut out = [0u8; 64];
        // Apple arm64 `snprintf(buf, n, fmt, ...)`: variadics in consecutive stack slots.
        let stack: [u64; 4] = [42, 2.5f64.to_bits(), 7, (-3.25f64).to_bits()];
        let mut c = Arm64Context::default();
        c.x[0] = out.as_mut_ptr() as u64;
        c.x[1] = out.len() as u64;
        c.x[2] = c"%d %.2f %ld %.2f".as_ptr() as u64;
        c.x[31] = stack.as_ptr() as u64;
        extern "C" {
            fn snprintf(buf: *mut u8, n: usize, fmt: *const i8, ...) -> i32;
        }
        assert!(bridge(&mut c, snprintf as *const () as usize, "_snprintf"));
        let s = std::ffi::CStr::from_bytes_until_nul(&out).unwrap().to_str().unwrap();
        assert_eq!(s, "42 2.50 7 -3.25");
        assert_eq!(c.x[0] as i32, s.len() as i32);
    }

    #[test]
    fn va_list_functions_accept_an_arm64_va_list() {
        extern "C" {
            fn vsnprintf(buf: *mut u8, n: usize, fmt: *const i8, ap: *mut u8) -> i32;
        }
        let mut out = [0u8; 32];
        let slots: [u64; 2] = [1.5f64.to_bits(), 9];
        let mut c = Arm64Context::default();
        c.x[0] = out.as_mut_ptr() as u64;
        c.x[1] = out.len() as u64;
        c.x[2] = c"%.1f/%u".as_ptr() as u64;
        c.x[3] = slots.as_ptr() as u64; // arm64 va_list: pointer to the slots
        assert!(bridge(&mut c, vsnprintf as *const () as usize, "_vsnprintf"));
        assert_eq!(std::ffi::CStr::from_bytes_until_nul(&out).unwrap().to_str().unwrap(), "1.5/9");
    }

    #[test]
    fn scalar_variadics_take_their_extra_argument_from_the_stack() {
        extern "C" fn probe(a: u64, b: u64, c: u64, _d: u64, _e: u64, _f: u64) -> u64 {
            a * 100 + b * 10 + c
        }
        let stack: [u64; 1] = [7];
        let mut c = Arm64Context::default();
        c.x[0] = 1;
        c.x[1] = 2;
        c.x[2] = 99; // must be ignored: ioctl's third argument is variadic on Apple arm64
        c.x[31] = stack.as_ptr() as u64;
        assert!(bridge(&mut c, probe as *const () as usize, "_ioctl"));
        assert_eq!(c.x[0], 127);
        // Darwin versioned suffixes ($NOCANCEL, $UNIX2003, etc.) must match the base variadic!
        c.x[0] = 3;
        c.x[1] = 4;
        c.x[2] = 0;
        assert!(bridge(&mut c, probe as *const () as usize, "_open$NOCANCEL"));
        assert_eq!(c.x[0], 347);
        assert!(!bridge(&mut c, probe as *const () as usize, "_write"));
    }
}
