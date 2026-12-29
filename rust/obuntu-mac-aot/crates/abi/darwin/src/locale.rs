//! Exact Darwin `<runetype.h>` `_RuneLocale` (`__DefaultRuneLocale`) and `___maskrune` ABI.
//!
//! macOS `<ctype.h>` inline macros (`isalpha`, `isdigit`, `isspace`, `isxdigit`, `tolower`, etc.)
//! read `_DefaultRuneLocale.__runetype[c]` directly at offset 64!

use std::collections::HashMap;
use std::ffi::{c_char, c_int};
use std::sync::OnceLock;

const _CTYPE_A: u32 = 0x0000_0100; // Alpha
const _CTYPE_C: u32 = 0x0000_0200; // Control
const _CTYPE_D: u32 = 0x0000_0400; // Digit
const _CTYPE_G: u32 = 0x0000_0800; // Graph
const _CTYPE_L: u32 = 0x0000_1000; // Lower
const _CTYPE_P: u32 = 0x0000_2000; // Punct
const _CTYPE_S: u32 = 0x0000_4000; // Space
const _CTYPE_U: u32 = 0x0000_8000; // Upper
const _CTYPE_X: u32 = 0x0001_0000; // Xdigit
const _CTYPE_B: u32 = 0x0002_0000; // Blank
const _CTYPE_R: u32 = 0x0004_0000; // Print
const _CTYPE_Q: u32 = 0x0020_0000; // Special

/// Exact 64-bit Darwin `_RuneLocale` layout matching macOS SDK `<runetype.h>`.
#[repr(C)]
pub struct DarwinRuneLocale {
    pub magic: [u8; 8],        // +0
    pub encoding: [u8; 32],    // +8
    pub sgetrune: usize,       // +40
    pub sputrune: usize,       // +48
    pub invalid_rune: i32,     // +56
    pub runetype: [u32; 256],  // +60 (0x3c — exact macOS SDK <runetype.h> offset!)
    pub maplower: [i32; 256],  // +1084
    pub mapupper: [i32; 256],  // +2108
    pub _pad_ext: i32,         // +3132 (8-byte align for runetype_ext)
    pub runetype_ext: [usize; 2],
    pub maplower_ext: [usize; 2],
    pub mapupper_ext: [usize; 2],
    pub variable: usize,
    pub variable_len: i32,
    pub ncharclasses: i32,
    pub charclasses: usize,
}

const fn build_default_rune_locale() -> DarwinRuneLocale {
    let mut rt = [0u32; 256];
    let mut lo = [0i32; 256];
    let mut up = [0i32; 256];
    let mut i = 0usize;
    while i < 256 {
        lo[i] = i as i32;
        up[i] = i as i32;
        let b = i as u8;
        let mut f = 0u32;
        if b <= 0x1f || b == 0x7f {
            f |= _CTYPE_C;
        }
        if b == b' ' || b == b'\t' {
            f |= _CTYPE_B;
        }
        if b == b' ' || (b >= 0x09 && b <= 0x0d) {
            f |= _CTYPE_S;
        }
        if b >= b'0' && b <= b'9' {
            f |= _CTYPE_D | _CTYPE_X | _CTYPE_G | _CTYPE_R | ((b - b'0') as u32);
        }
        if b >= b'A' && b <= b'Z' {
            f |= _CTYPE_A | _CTYPE_U | _CTYPE_G | _CTYPE_R;
            lo[i] = (b + 32) as i32;
            if b <= b'F' {
                f |= _CTYPE_X | ((b - b'A' + 10) as u32);
            }
        }
        if b >= b'a' && b <= b'z' {
            f |= _CTYPE_A | _CTYPE_L | _CTYPE_G | _CTYPE_R;
            up[i] = (b - 32) as i32;
            if b <= b'f' {
                f |= _CTYPE_X | ((b - b'a' + 10) as u32);
            }
        }
        if b == b' ' {
            f |= _CTYPE_R;
        }
        if (b >= 0x21 && b <= 0x2f)
            || (b >= 0x3a && b <= 0x40)
            || (b >= 0x5b && b <= 0x60)
            || (b >= 0x7b && b <= 0x7e)
        {
            f |= _CTYPE_P | _CTYPE_G | _CTYPE_R;
        }
        let _ = _CTYPE_Q;
        rt[i] = f;
        i += 1;
    }
    let mut enc = [0u8; 32];
    enc[0] = b'U';
    enc[1] = b'T';
    enc[2] = b'F';
    enc[3] = b'-';
    enc[4] = b'8';
    DarwinRuneLocale {
        magic: *b"RuneMagA",
        encoding: enc,
        sgetrune: 0,
        sputrune: 0,
        invalid_rune: -3,
        runetype: rt,
        maplower: lo,
        mapupper: up,
        _pad_ext: 0,
        runetype_ext: [0; 2],
        maplower_ext: [0; 2],
        mapupper_ext: [0; 2],
        variable: 0,
        variable_len: 0,
        ncharclasses: 0,
        charclasses: 0,
    }
}

const _: () = assert!(std::mem::offset_of!(DarwinRuneLocale, runetype) == 60);

pub static DEFAULT_RUNE_LOCALE: DarwinRuneLocale = build_default_rune_locale();

pub extern "C" fn darwin_maskrune(c: i32, f: usize) -> c_int {
    if (0..256).contains(&c) {
        ((DEFAULT_RUNE_LOCALE.runetype[c as usize] as usize) & f) as c_int
    } else {
        0
    }
}

pub extern "C" fn darwin_tolower(c: i32) -> i32 {
    if (0..256).contains(&c) { DEFAULT_RUNE_LOCALE.maplower[c as usize] } else { c }
}

pub extern "C" fn darwin_toupper(c: i32) -> i32 {
    if (0..256).contains(&c) { DEFAULT_RUNE_LOCALE.mapupper[c as usize] } else { c }
}

/// macOS's categories from `LC_COLLATE` (1) on: glibc's number for each, and its variable.
const CATEGORIES: [(c_int, &str); 6] = [(3, "LC_COLLATE"), (0, "LC_CTYPE"), (4, "LC_MONETARY"), (1, "LC_NUMERIC"), (2, "LC_TIME"), (5, "LC_MESSAGES")];

/// The locale glibc has for one of macOS's names. macOS has them all; one that is not installed
/// here still has its encoding, by which text is read and written.
fn set_host_locale(category: c_int, name: &str) -> bool {
    unsafe extern "C" {
        fn setlocale(category: c_int, name: *const c_char) -> *const c_char;
    }
    let set = |n: &str| std::ffi::CString::new(n).is_ok_and(|n| unsafe { !setlocale(category, n.as_ptr()).is_null() });
    // `UTF-8` alone is a locale of macOS's, for characters.
    if name == "UTF-8" {
        return set("C.UTF-8");
    }
    let plain = |s: &str, sizes: std::ops::RangeInclusive<usize>| sizes.contains(&s.len()) && s.bytes().all(|b| b.is_ascii_alphanumeric());
    let (place, encoding) = name.split_once('.').unwrap_or((name, ""));
    let is_name = place.split_once('_').is_some_and(|(l, c)| plain(l, 2..=3) && plain(c, 2..=4));
    set(name) || is_name && set(if encoding.eq_ignore_ascii_case("UTF-8") { "C.UTF-8" } else { "C" })
}
pub extern "C" fn darwin_setlocale(category: c_int, locale: *const c_char) -> *const c_char {
    static NAMES: std::sync::Mutex<[String; 6]> = std::sync::Mutex::new([const { String::new() }; 6]);
    let which = match category {
        0 => 0..6,
        1..=6 => category as usize - 1..category as usize,
        _ => return std::ptr::null(),
    };
    let mut names = NAMES.lock().unwrap_or_else(|e| e.into_inner());
    if !locale.is_null() {
        let given = unsafe { std::ffi::CStr::from_ptr(locale) }.to_string_lossy();
        let variable = |n: &str| std::env::var(n).ok().filter(|v| !v.is_empty());
        let mut new = names.clone();
        for i in which.clone() {
            new[i] = match given.split_once('/') {
                // As the answer for all of them is written when they differ.
                Some(_) => given.split('/').nth(i).unwrap_or("C").to_owned(),
                None if given.is_empty() => variable("LC_ALL").or_else(|| variable(CATEGORIES[i].1)).or_else(|| variable("LANG")).unwrap_or_else(|| "C".into()),
                None => given.clone().into_owned(),
            };
        }
        let done = which.clone().find(|&i| !set_host_locale(CATEGORIES[i].0, &new[i]));
        if done.is_some() {
            // All of it or none.
            which.for_each(|i| {
                set_host_locale(CATEGORIES[i].0, if names[i].is_empty() { "C" } else { &names[i] });
            });
            return std::ptr::null();
        }
        *names = new;
    }
    let named = |i: usize| if names[i].is_empty() { "C" } else { names[i].as_str() };
    let answer = if which.clone().all(|i| named(i) == named(which.start)) { named(which.start).to_owned() } else { which.map(named).collect::<Vec<_>>().join("/") };
    kept_name(&answer)
}
/// The same text at the same place each time, as callers do not free it.
fn kept_name(name: &str) -> *const c_char {
    static KEPT: std::sync::Mutex<Vec<&'static std::ffi::CStr>> = std::sync::Mutex::new(Vec::new());
    let mut kept = KEPT.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(k) = kept.iter().find(|k| k.to_bytes() == name.as_bytes()) {
        return k.as_ptr();
    }
    let new: &'static std::ffi::CStr = Box::leak(std::ffi::CString::new(name).unwrap_or_default().into_boxed_c_str());
    kept.push(new);
    new.as_ptr()
}

/// Exact 64-bit Darwin & Linux glibc `struct tm` (56 bytes — identical layout on x86_64/arm64).
#[repr(C)]
#[derive(Clone, Copy)]
pub struct DarwinTm {
    pub tm_sec: c_int,
    pub tm_min: c_int,
    pub tm_hour: c_int,
    pub tm_mday: c_int,
    pub tm_mon: c_int,
    pub tm_year: c_int,
    pub tm_wday: c_int,
    pub tm_yday: c_int,
    pub tm_isdst: c_int,
    pub _pad: c_int,
    pub tm_gmtoff: isize,
    pub tm_zone: *const c_char,
}

const _: () = assert!(std::mem::size_of::<DarwinTm>() == 56);
const _: () = assert!(std::mem::offset_of!(DarwinTm, tm_gmtoff) == 40);
const _: () = assert!(std::mem::offset_of!(DarwinTm, tm_zone) == 48);

const GLIBC_LC_ALL_MASK: c_int = 0x1fbf;

/// `LC_C_LOCALE` is its address.
pub static C_LOCALE: [usize; 8] = [0; 8];

fn cached_c_locale() -> *mut c_void {
    static C_LOC: OnceLock<usize> = OnceLock::new();
    *C_LOC.get_or_init(|| {
        unsafe extern "C" {
            fn newlocale(mask: c_int, locale: *const c_char, base: *mut c_void) -> *mut c_void;
        }
        unsafe { newlocale(GLIBC_LC_ALL_MASK, b"C\0".as_ptr() as *const c_char, std::ptr::null_mut()) as usize }
    }) as *mut c_void
}

/// On Darwin (`<xlocale.h>`), `NULL` and `LC_GLOBAL_LOCALE` (`-1`) are valid `locale_t` arguments
/// meaning "use the current / C locale", whereas Linux glibc segfaults on `NULL` or `-1` in `*_l`.
#[inline]
pub fn darwin_locale_or_c(loc: *mut c_void) -> *mut c_void {
    if loc.is_null() || (loc as isize) == -1 || loc as usize == std::ptr::addr_of!(C_LOCALE) as usize {
        cached_c_locale()
    } else {
        loc
    }
}

pub extern "C" fn darwin_newlocale(darwin_mask: c_int, locale: *const c_char, base: *mut c_void) -> *mut c_void {
    unsafe extern "C" {
        fn newlocale(mask: c_int, locale: *const c_char, base: *mut c_void) -> *mut c_void;
    }
    let mut lmask: c_int = 0;
    if (darwin_mask & 0x3f) == 0x3f {
        lmask = GLIBC_LC_ALL_MASK;
    } else {
        if (darwin_mask & 1) != 0 { lmask |= 1 << 3; } // COLLATE
        if (darwin_mask & 2) != 0 { lmask |= 1 << 0; } // CTYPE
        if (darwin_mask & 4) != 0 { lmask |= 1 << 4; } // MONETARY
        if (darwin_mask & 8) != 0 { lmask |= 1 << 1; } // NUMERIC
        if (darwin_mask & 16) != 0 { lmask |= 1 << 2; } // TIME
        if (darwin_mask & 32) != 0 { lmask |= 1 << 5; } // MESSAGES
    }
    if lmask == 0 { lmask = GLIBC_LC_ALL_MASK; }
    let eff_base = if (base as isize) == -1 || (base as usize) == cached_c_locale() as usize {
        std::ptr::null_mut()
    } else {
        base
    };
    let loc = if locale.is_null() { b"C\0".as_ptr() as *const c_char } else { locale };
    let res = unsafe { newlocale(lmask, loc, eff_base) };
    if !res.is_null() { return res; }
    let fb = unsafe { newlocale(lmask, b"C.UTF-8\0".as_ptr() as *const c_char, eff_base) };
    if !fb.is_null() { return fb; }
    unsafe { newlocale(lmask, b"C\0".as_ptr() as *const c_char, eff_base) }
}

pub extern "C" fn darwin_freelocale(loc: *mut c_void) {
    if loc.is_null() || (loc as isize) == -1 || (loc as usize) == cached_c_locale() as usize {
        return;
    }
    unsafe extern "C" {
        fn freelocale(loc: *mut c_void);
    }
    unsafe { freelocale(loc); }
}

pub extern "C" fn darwin_duplocale(loc: *mut c_void) -> *mut c_void {
    unsafe extern "C" {
        fn duplocale(loc: *mut c_void) -> *mut c_void;
    }
    unsafe { duplocale(darwin_locale_or_c(loc)) }
}

pub extern "C" fn darwin_uselocale(loc: *mut c_void) -> *mut c_void {
    unsafe extern "C" {
        fn uselocale(loc: *mut c_void) -> *mut c_void;
    }
    unsafe { uselocale(loc) }
}

pub extern "C" fn darwin_querylocale(_mask: c_int, _loc: *mut c_void) -> *const c_char {
    b"C\0".as_ptr() as *const c_char
}

pub extern "C" fn darwin_strftime_l(
    s: *mut c_char,
    max: usize,
    fmt: *const c_char,
    tm: *const DarwinTm,
    loc: *mut c_void,
) -> usize {
    if s.is_null() || max == 0 || fmt.is_null() || tm.is_null() {
        return 0;
    }
    unsafe extern "C" {
        fn strftime_l(
            s: *mut c_char,
            max: usize,
            fmt: *const c_char,
            tm: *const DarwinTm,
            loc: *mut c_void,
        ) -> usize;
    }
    unsafe { strftime_l(s, max, fmt, tm, darwin_locale_or_c(loc)) }
}

pub extern "C" fn darwin_strptime_l(
    s: *const c_char,
    fmt: *const c_char,
    tm: *mut DarwinTm,
    _loc: *mut c_void,
) -> *mut c_char {
    if s.is_null() || fmt.is_null() || tm.is_null() {
        return std::ptr::null_mut();
    }
    unsafe extern "C" {
        fn strptime(s: *const c_char, fmt: *const c_char, tm: *mut DarwinTm) -> *mut c_char;
    }
    unsafe { strptime(s, fmt, tm) }
}

pub extern "C" fn darwin_wcsftime_l(
    wcs: *mut i32,
    max: usize,
    fmt: *const i32,
    tm: *const DarwinTm,
    loc: *mut c_void,
) -> usize {
    if wcs.is_null() || max == 0 || fmt.is_null() || tm.is_null() {
        return 0;
    }
    unsafe extern "C" {
        fn wcsftime_l(
            wcs: *mut i32,
            max: usize,
            fmt: *const i32,
            tm: *const DarwinTm,
            loc: *mut c_void,
        ) -> usize;
    }
    unsafe { wcsftime_l(wcs, max, fmt, tm, darwin_locale_or_c(loc)) }
}

pub extern "C" fn darwin_strtod_l(s: *const c_char, endp: *mut *mut c_char, loc: *mut c_void) -> f64 {
    unsafe extern "C" { fn strtod_l(s: *const c_char, endp: *mut *mut c_char, loc: *mut c_void) -> f64; }
    unsafe { strtod_l(s, endp, darwin_locale_or_c(loc)) }
}

pub extern "C" fn darwin_strtof_l(s: *const c_char, endp: *mut *mut c_char, loc: *mut c_void) -> f32 {
    unsafe extern "C" { fn strtof_l(s: *const c_char, endp: *mut *mut c_char, loc: *mut c_void) -> f32; }
    unsafe { strtof_l(s, endp, darwin_locale_or_c(loc)) }
}

pub extern "C" fn darwin_strtol_l(s: *const c_char, endp: *mut *mut c_char, base: c_int, loc: *mut c_void) -> isize {
    unsafe extern "C" { fn strtol_l(s: *const c_char, endp: *mut *mut c_char, base: c_int, loc: *mut c_void) -> isize; }
    unsafe { strtol_l(s, endp, base, darwin_locale_or_c(loc)) }
}

pub extern "C" fn darwin_strtoul_l(s: *const c_char, endp: *mut *mut c_char, base: c_int, loc: *mut c_void) -> usize {
    unsafe extern "C" { fn strtoul_l(s: *const c_char, endp: *mut *mut c_char, base: c_int, loc: *mut c_void) -> usize; }
    unsafe { strtoul_l(s, endp, base, darwin_locale_or_c(loc)) }
}

pub extern "C" fn darwin_strtoll_l(s: *const c_char, endp: *mut *mut c_char, base: c_int, loc: *mut c_void) -> i64 {
    unsafe extern "C" { fn strtoll_l(s: *const c_char, endp: *mut *mut c_char, base: c_int, loc: *mut c_void) -> i64; }
    unsafe { strtoll_l(s, endp, base, darwin_locale_or_c(loc)) }
}

pub extern "C" fn darwin_strtoull_l(s: *const c_char, endp: *mut *mut c_char, base: c_int, loc: *mut c_void) -> u64 {
    unsafe extern "C" { fn strtoull_l(s: *const c_char, endp: *mut *mut c_char, base: c_int, loc: *mut c_void) -> u64; }
    unsafe { strtoull_l(s, endp, base, darwin_locale_or_c(loc)) }
}

pub extern "C" fn darwin_strcasecmp_l(s1: *const c_char, s2: *const c_char, loc: *mut c_void) -> c_int {
    unsafe extern "C" { fn strcasecmp_l(s1: *const c_char, s2: *const c_char, loc: *mut c_void) -> c_int; }
    unsafe { strcasecmp_l(s1, s2, darwin_locale_or_c(loc)) }
}

pub extern "C" fn darwin_strncasecmp_l(s1: *const c_char, s2: *const c_char, n: usize, loc: *mut c_void) -> c_int {
    unsafe extern "C" { fn strncasecmp_l(s1: *const c_char, s2: *const c_char, n: usize, loc: *mut c_void) -> c_int; }
    unsafe { strncasecmp_l(s1, s2, n, darwin_locale_or_c(loc)) }
}

pub extern "C" fn darwin_strcoll_l(s1: *const c_char, s2: *const c_char, loc: *mut c_void) -> c_int {
    unsafe extern "C" { fn strcoll_l(s1: *const c_char, s2: *const c_char, loc: *mut c_void) -> c_int; }
    unsafe { strcoll_l(s1, s2, darwin_locale_or_c(loc)) }
}

pub extern "C" fn darwin_strxfrm_l(dst: *mut c_char, src: *const c_char, n: usize, loc: *mut c_void) -> usize {
    unsafe extern "C" { fn strxfrm_l(dst: *mut c_char, src: *const c_char, n: usize, loc: *mut c_void) -> usize; }
    unsafe { strxfrm_l(dst, src, n, darwin_locale_or_c(loc)) }
}

pub extern "C" fn darwin_wcscoll_l(s1: *const i32, s2: *const i32, loc: *mut c_void) -> c_int {
    unsafe extern "C" { fn wcscoll_l(s1: *const i32, s2: *const i32, loc: *mut c_void) -> c_int; }
    unsafe { wcscoll_l(s1, s2, darwin_locale_or_c(loc)) }
}

pub extern "C" fn darwin_wcsxfrm_l(dst: *mut i32, src: *const i32, n: usize, loc: *mut c_void) -> usize {
    unsafe extern "C" { fn wcsxfrm_l(dst: *mut i32, src: *const i32, n: usize, loc: *mut c_void) -> usize; }
    unsafe { wcsxfrm_l(dst, src, n, darwin_locale_or_c(loc)) }
}

pub extern "C" fn darwin_tolower_l(c: c_int, loc: *mut c_void) -> c_int {
    unsafe extern "C" { fn tolower_l(c: c_int, loc: *mut c_void) -> c_int; }
    unsafe { tolower_l(c, darwin_locale_or_c(loc)) }
}

pub extern "C" fn darwin_toupper_l(c: c_int, loc: *mut c_void) -> c_int {
    unsafe extern "C" { fn toupper_l(c: c_int, loc: *mut c_void) -> c_int; }
    unsafe { toupper_l(c, darwin_locale_or_c(loc)) }
}

pub extern "C" fn darwin_towlower_l(wc: u32, loc: *mut c_void) -> u32 {
    unsafe extern "C" { fn towlower_l(wc: u32, loc: *mut c_void) -> u32; }
    unsafe { towlower_l(wc, darwin_locale_or_c(loc)) }
}

pub extern "C" fn darwin_towupper_l(wc: u32, loc: *mut c_void) -> u32 {
    unsafe extern "C" { fn towupper_l(wc: u32, loc: *mut c_void) -> u32; }
    unsafe { towupper_l(wc, darwin_locale_or_c(loc)) }
}

macro_rules! ctype_l_wrapper {
    ($fn_name:ident, $libc_sym:ident) => {
        pub extern "C" fn $fn_name(c: c_int, loc: *mut c_void) -> c_int {
            unsafe extern "C" { fn $libc_sym(c: c_int, loc: *mut c_void) -> c_int; }
            unsafe { $libc_sym(c, darwin_locale_or_c(loc)) }
        }
    };
}

ctype_l_wrapper!(darwin_isalnum_l, isalnum_l);
ctype_l_wrapper!(darwin_isalpha_l, isalpha_l);
ctype_l_wrapper!(darwin_isblank_l, isblank_l);
ctype_l_wrapper!(darwin_iscntrl_l, iscntrl_l);
ctype_l_wrapper!(darwin_isdigit_l, isdigit_l);
ctype_l_wrapper!(darwin_isgraph_l, isgraph_l);
ctype_l_wrapper!(darwin_islower_l, islower_l);
ctype_l_wrapper!(darwin_isprint_l, isprint_l);
ctype_l_wrapper!(darwin_ispunct_l, ispunct_l);
ctype_l_wrapper!(darwin_isspace_l, isspace_l);
ctype_l_wrapper!(darwin_isupper_l, isupper_l);
ctype_l_wrapper!(darwin_isxdigit_l, isxdigit_l);

macro_rules! wctype_l_wrapper {
    ($fn_name:ident, $libc_sym:ident) => {
        pub extern "C" fn $fn_name(wc: u32, loc: *mut c_void) -> c_int {
            unsafe extern "C" { fn $libc_sym(wc: u32, loc: *mut c_void) -> c_int; }
            unsafe { $libc_sym(wc, darwin_locale_or_c(loc)) }
        }
    };
}

wctype_l_wrapper!(darwin_iswalnum_l, iswalnum_l);
wctype_l_wrapper!(darwin_iswalpha_l, iswalpha_l);
wctype_l_wrapper!(darwin_iswblank_l, iswblank_l);
wctype_l_wrapper!(darwin_iswcntrl_l, iswcntrl_l);
wctype_l_wrapper!(darwin_iswdigit_l, iswdigit_l);
wctype_l_wrapper!(darwin_iswgraph_l, iswgraph_l);
wctype_l_wrapper!(darwin_iswlower_l, iswlower_l);
wctype_l_wrapper!(darwin_iswprint_l, iswprint_l);
wctype_l_wrapper!(darwin_iswpunct_l, iswpunct_l);
wctype_l_wrapper!(darwin_iswspace_l, iswspace_l);
wctype_l_wrapper!(darwin_iswupper_l, iswupper_l);
wctype_l_wrapper!(darwin_iswxdigit_l, iswxdigit_l);

pub extern "C" fn darwin_iswctype_l(wc: u32, desc: usize, loc: *mut c_void) -> c_int {
    unsafe extern "C" { fn iswctype_l(wc: u32, desc: usize, loc: *mut c_void) -> c_int; }
    unsafe { iswctype_l(wc, desc, darwin_locale_or_c(loc)) }
}

pub extern "C" fn darwin_nl_langinfo_l(item: c_int, loc: *mut c_void) -> *const c_char {
    unsafe extern "C" { fn nl_langinfo_l(item: c_int, loc: *mut c_void) -> *const c_char; }
    unsafe { nl_langinfo_l(item, darwin_locale_or_c(loc)) }
}

pub extern "C" fn darwin_localeconv_l(_loc: *mut c_void) -> *mut c_void {
    unsafe extern "C" { fn localeconv() -> *mut c_void; }
    unsafe { localeconv() }
}

pub extern "C" fn darwin_mbtowc_l(pwc: *mut i32, s: *const c_char, n: usize, _loc: *mut c_void) -> c_int {
    extern "C" { fn mbtowc(pwc: *mut i32, s: *const c_char, n: usize) -> c_int; }
    unsafe { mbtowc(pwc, s, n) }
}

pub extern "C" fn darwin_wctomb_l(s: *mut c_char, wc: i32, _loc: *mut c_void) -> c_int {
    extern "C" { fn wctomb(s: *mut c_char, wc: i32) -> c_int; }
    unsafe { wctomb(s, wc) }
}

pub extern "C" fn darwin_mbrtowc_l(pwc: *mut i32, s: *const c_char, n: usize, ps: *mut c_void, _loc: *mut c_void) -> usize {
    extern "C" { fn mbrtowc(pwc: *mut i32, s: *const c_char, n: usize, ps: *mut c_void) -> usize; }
    unsafe { mbrtowc(pwc, s, n, ps) }
}

pub extern "C" fn darwin_mbrlen_l(s: *const c_char, n: usize, ps: *mut c_void, _loc: *mut c_void) -> usize {
    extern "C" { fn mbrlen(s: *const c_char, n: usize, ps: *mut c_void) -> usize; }
    unsafe { mbrlen(s, n, ps) }
}

pub extern "C" fn darwin_wcrtomb_l(s: *mut c_char, wc: i32, ps: *mut c_void, _loc: *mut c_void) -> usize {
    extern "C" { fn wcrtomb(s: *mut c_char, wc: i32, ps: *mut c_void) -> usize; }
    unsafe { wcrtomb(s, wc, ps) }
}

pub extern "C" fn darwin_mbsrtowcs_l(dst: *mut i32, src: *mut *const c_char, len: usize, ps: *mut c_void, _loc: *mut c_void) -> usize {
    extern "C" { fn mbsrtowcs(dst: *mut i32, src: *mut *const c_char, len: usize, ps: *mut c_void) -> usize; }
    unsafe { mbsrtowcs(dst, src, len, ps) }
}

pub extern "C" fn darwin_wcsrtombs_l(dst: *mut c_char, src: *mut *const i32, len: usize, ps: *mut c_void, _loc: *mut c_void) -> usize {
    extern "C" { fn wcsrtombs(dst: *mut c_char, src: *mut *const i32, len: usize, ps: *mut c_void) -> usize; }
    unsafe { wcsrtombs(dst, src, len, ps) }
}

pub extern "C" fn darwin_mbsnrtowcs_l(dst: *mut i32, src: *mut *const c_char, nms: usize, len: usize, ps: *mut c_void, _loc: *mut c_void) -> usize {
    extern "C" { fn mbsnrtowcs(dst: *mut i32, src: *mut *const c_char, nms: usize, len: usize, ps: *mut c_void) -> usize; }
    unsafe { mbsnrtowcs(dst, src, nms, len, ps) }
}

pub extern "C" fn darwin_wcsnrtombs_l(dst: *mut c_char, src: *mut *const i32, nwc: usize, len: usize, ps: *mut c_void, _loc: *mut c_void) -> usize {
    extern "C" { fn wcsnrtombs(dst: *mut c_char, src: *mut *const i32, nwc: usize, len: usize, ps: *mut c_void) -> usize; }
    unsafe { wcsnrtombs(dst, src, nwc, len, ps) }
}

pub extern "C" fn darwin_btowc_l(c: c_int, _loc: *mut c_void) -> u32 {
    extern "C" { fn btowc(c: c_int) -> u32; }
    unsafe { btowc(c) }
}

pub extern "C" fn darwin_wctob_l(c: u32, _loc: *mut c_void) -> c_int {
    extern "C" { fn wctob(c: u32) -> c_int; }
    unsafe { wctob(c) }
}

pub extern "C" fn darwin_mb_cur_max_l(_loc: *mut c_void) -> c_int { 4 }

// --- Apple `libc++` `std::__1::ctype<char>` facet override ---
// On macOS, `ctype<char>::mask` is `uint32_t` (Darwin `_CTYPE_*` bits), whereas Linux glibc
// uses `uint16_t` with completely different bit positions! Bridging `ctype<char>` directly to
// `DEFAULT_RUNE_LOCALE.runetype` makes all macOS C++ iostream/isspace/OpenColorIO/YAML parsers
// work accurately without Linux/Darwin ctype table corruption.

use std::ffi::c_void;

extern "C" {
    fn dlopen(filename: *const c_char, flags: c_int) -> *mut c_void;
    fn dlsym(handle: *mut c_void, sym: *const c_char) -> *mut c_void;
}

extern "C" fn ctype_noop_dtor(_this: *mut c_void) {}
extern "C" fn ctype_do_toupper_c(_this: *const c_void, c: c_char) -> c_char {
    darwin_toupper(c as u8 as i32) as u8 as c_char
}
extern "C" fn ctype_do_toupper_r(_this: *const c_void, lo: *mut c_char, hi: *const c_char) -> *const c_char {
    let mut p = lo;
    while (p as *const c_char) < hi {
        unsafe {
            *p = darwin_toupper(*p as u8 as i32) as u8 as c_char;
            p = p.add(1);
        }
    }
    hi
}
extern "C" fn ctype_do_tolower_c(_this: *const c_void, c: c_char) -> c_char {
    darwin_tolower(c as u8 as i32) as u8 as c_char
}
extern "C" fn ctype_do_tolower_r(_this: *const c_void, lo: *mut c_char, hi: *const c_char) -> *const c_char {
    let mut p = lo;
    while (p as *const c_char) < hi {
        unsafe {
            *p = darwin_tolower(*p as u8 as i32) as u8 as c_char;
            p = p.add(1);
        }
    }
    hi
}
extern "C" fn ctype_do_widen_c(_this: *const c_void, c: c_char) -> c_char { c }
extern "C" fn ctype_do_widen_r(_this: *const c_void, lo: *const c_char, hi: *const c_char, to: *mut c_char) -> *const c_char {
    let n = (hi as usize).saturating_sub(lo as usize);
    if n > 0 && !to.is_null() {
        unsafe { std::ptr::copy(lo as *const u8, to as *mut u8, n); }
    }
    hi
}
extern "C" fn ctype_do_narrow_c(_this: *const c_void, c: c_char, _dfault: c_char) -> c_char { c }
extern "C" fn ctype_do_narrow_r(_this: *const c_void, lo: *const c_char, hi: *const c_char, _dfault: c_char, to: *mut c_char) -> *const c_char {
    let n = (hi as usize).saturating_sub(lo as usize);
    if n > 0 && !to.is_null() {
        unsafe { std::ptr::copy(lo as *const u8, to as *mut u8, n); }
    }
    hi
}

#[repr(C)]
struct DarwinCtypeChar {
    vtable: *const usize,
    shared_owners: isize,
    tab: *const u32,
    del: bool,
}
unsafe impl Send for DarwinCtypeChar {}
unsafe impl Sync for DarwinCtypeChar {}

static CTYPE_CHAR_VTABLE: std::sync::OnceLock<[usize; 13]> = std::sync::OnceLock::new();
static DARWIN_CTYPE_CHAR_FACET: std::sync::OnceLock<DarwinCtypeChar> = std::sync::OnceLock::new();

pub static mut DARWIN_CTYPE_CHAR_ID: [usize; 2] = [0x4f42_4354, 0];

fn darwin_ctype_facet_ptr() -> *const c_void {
    let f = DARWIN_CTYPE_CHAR_FACET.get_or_init(|| {
        let vt = CTYPE_CHAR_VTABLE.get_or_init(|| {
            [
                0,
                0,
                ctype_noop_dtor as *const () as usize, // ~ctype() complete
                ctype_noop_dtor as *const () as usize, // ~ctype() deleting
                ctype_noop_dtor as *const () as usize, // __shared_count::__on_zero_shared()
                ctype_do_toupper_c as *const () as usize,
                ctype_do_toupper_r as *const () as usize,
                ctype_do_tolower_c as *const () as usize,
                ctype_do_tolower_r as *const () as usize,
                ctype_do_widen_c as *const () as usize,
                ctype_do_widen_r as *const () as usize,
                ctype_do_narrow_c as *const () as usize,
                ctype_do_narrow_r as *const () as usize,
            ]
        });
        DarwinCtypeChar {
            vtable: unsafe { vt.as_ptr().add(2) },
            shared_owners: 1_000_000,
            tab: DEFAULT_RUNE_LOCALE.runetype.as_ptr(),
            del: false,
        }
    });
    f as *const DarwinCtypeChar as *const c_void
}

pub extern "C" fn libcxx_ctype_char_classic_table() -> *const u32 {
    DEFAULT_RUNE_LOCALE.runetype.as_ptr()
}

fn host_libcxx_sym(name: &[u8]) -> usize {
    static LIBCXX: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    let h = *LIBCXX.get_or_init(|| unsafe { dlopen(b"libc++.so.1\0".as_ptr() as *const c_char, 0x101) as usize });
    if h == 0 { return 0; }
    unsafe { dlsym(h as *mut c_void, name.as_ptr() as *const c_char) as usize }
}

pub extern "C" fn libcxx_locale_use_facet(loc: *const c_void, id: *const c_void) -> *const c_void {
    if id == std::ptr::addr_of!(DARWIN_CTYPE_CHAR_ID) as *const c_void {
        return darwin_ctype_facet_ptr();
    }
    static HOST_USE: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    let p = *HOST_USE.get_or_init(|| host_libcxx_sym(b"_ZNKSt3__16locale9use_facetERNS0_2idE\0"));
    if p != 0 {
        let f: extern "C" fn(*const c_void, *const c_void) -> *const c_void = unsafe { std::mem::transmute(p) };
        return f(loc, id);
    }
    std::ptr::null()
}

pub extern "C" fn libcxx_locale_has_facet(loc: *const c_void, id: *const c_void) -> bool {
    if id == std::ptr::addr_of!(DARWIN_CTYPE_CHAR_ID) as *const c_void {
        return true;
    }
    static HOST_HAS: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    let p = *HOST_HAS.get_or_init(|| host_libcxx_sym(b"_ZNKSt3__16locale9has_facetERNS0_2idE\0"));
    if p != 0 {
        let f: extern "C" fn(*const c_void, *const c_void) -> bool = unsafe { std::mem::transmute(p) };
        return f(loc, id);
    }
    false
}

/// Bridge `std::__1::locale::locale(const char*)` so macOS apps requesting `"en_US.UTF-8"` on a
/// Linux host without `en_US.UTF-8` installed cleanly fall back to `"C.UTF-8"` instead of throwing.
pub extern "C" fn libcxx_locale_ctor_cstr(this: *mut c_void, name: *const c_char) {
    extern "C" {
        fn newlocale(mask: c_int, locale: *const c_char, base: *mut c_void) -> *mut c_void;
        fn freelocale(loc: *mut c_void);
    }
    let effective = if name.is_null() {
        b"C\0".as_ptr() as *const c_char
    } else {
        let probe = unsafe { newlocale(0x1fbf, name, std::ptr::null_mut()) };
        if !probe.is_null() {
            unsafe { freelocale(probe); }
            name
        } else {
            b"C.UTF-8\0".as_ptr() as *const c_char
        }
    };
    static HOST_CTOR: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    let p = *HOST_CTOR.get_or_init(|| host_libcxx_sym(b"_ZNSt3__16localeC1EPKc\0"));
    if p != 0 {
        let f: extern "C-unwind" fn(*mut c_void, *const c_char) = unsafe { std::mem::transmute(p) };
        f(this, effective);
    }
}

pub extern "C" fn darwin_vsnprintf_l(
    buf: *mut c_char,
    size: usize,
    _loc: *mut c_void,
    fmt: *const c_char,
    ap: *mut c_void,
) -> c_int {
    extern "C" {
        fn vsnprintf(s: *mut c_char, n: usize, fmt: *const c_char, ap: *mut c_void) -> c_int;
    }
    unsafe { vsnprintf(buf, size, fmt, ap) }
}

pub extern "C" fn darwin_vsscanf_l(
    s: *const c_char,
    _loc: *mut c_void,
    fmt: *const c_char,
    ap: *mut c_void,
) -> c_int {
    extern "C" {
        fn vsscanf(s: *const c_char, fmt: *const c_char, ap: *mut c_void) -> c_int;
    }
    unsafe { vsscanf(s, fmt, ap) }
}

pub extern "C" fn darwin_vasprintf_l(
    ret: *mut *mut c_char,
    _loc: *mut c_void,
    fmt: *const c_char,
    ap: *mut c_void,
) -> c_int {
    extern "C" {
        fn vasprintf(ret: *mut *mut c_char, fmt: *const c_char, ap: *mut c_void) -> c_int;
    }
    unsafe { vasprintf(ret, fmt, ap) }
}

#[cfg(target_arch = "x86_64")]
std::arch::global_asm!(
    ".globl obuntu_darwin_snprintf_l",
    "obuntu_darwin_snprintf_l:",
    // Drop arg 2 (rdx = locale_t): rdi=buf, rsi=size, rcx=fmt, r8=a0, r9=a1, [rsp+8..]=a2..
    // Maintain 16-byte stack alignment before `call snprintf` (entry rsp % 16 == 8 -> sub 40 -> rsp % 16 == 0).
    "sub rsp, 40",
    "mov rdx, rcx",
    "mov rcx, r8",
    "mov r8, r9",
    "mov r9, [rsp + 48]",
    "mov r10, [rsp + 56]",
    "mov [rsp + 0], r10",
    "mov r10, [rsp + 64]",
    "mov [rsp + 8], r10",
    "mov r10, [rsp + 72]",
    "mov [rsp + 16], r10",
    "mov r10, [rsp + 80]",
    "mov [rsp + 24], r10",
    "call snprintf@PLT",
    "add rsp, 40",
    "ret",
    ".globl obuntu_darwin_sscanf_l",
    "obuntu_darwin_sscanf_l:",
    // Drop arg 1 (rsi = locale_t): rdi=str, rdx=fmt, rcx=a0, r8=a1, r9=a2, [rsp+8..]=a3..
    "sub rsp, 40",
    "mov rsi, rdx",
    "mov rdx, rcx",
    "mov rcx, r8",
    "mov r8, r9",
    "mov r9, [rsp + 48]",
    "mov r10, [rsp + 56]",
    "mov [rsp + 0], r10",
    "mov r10, [rsp + 64]",
    "mov [rsp + 8], r10",
    "mov r10, [rsp + 72]",
    "mov [rsp + 16], r10",
    "mov r10, [rsp + 80]",
    "mov [rsp + 24], r10",
    "call sscanf@PLT",
    "add rsp, 40",
    "ret",
    ".globl obuntu_darwin_asprintf_l",
    "obuntu_darwin_asprintf_l:",
    // Drop arg 1 (rsi = locale_t): rdi=retp, rdx=fmt, rcx=a0, r8=a1, r9=a2, [rsp+8..]=a3..
    "sub rsp, 40",
    "mov rsi, rdx",
    "mov rdx, rcx",
    "mov rcx, r8",
    "mov r8, r9",
    "mov r9, [rsp + 48]",
    "mov r10, [rsp + 56]",
    "mov [rsp + 0], r10",
    "mov r10, [rsp + 64]",
    "mov [rsp + 8], r10",
    "mov r10, [rsp + 72]",
    "mov [rsp + 16], r10",
    "mov r10, [rsp + 80]",
    "mov [rsp + 24], r10",
    "call asprintf@PLT",
    "add rsp, 40",
    "ret",
);

#[cfg(target_arch = "x86_64")]
extern "C" {
    pub fn obuntu_darwin_snprintf_l();
    pub fn obuntu_darwin_sscanf_l();
    pub fn obuntu_darwin_asprintf_l();
}

pub fn register_locale_symbols(syms: &mut HashMap<&'static str, usize>) {
    syms.insert("_newlocale", darwin_newlocale as *const () as usize);
    syms.insert("_freelocale", darwin_freelocale as *const () as usize);
    syms.insert("_duplocale", darwin_duplocale as *const () as usize);
    syms.insert("_uselocale", darwin_uselocale as *const () as usize);
    syms.insert("_querylocale", darwin_querylocale as *const () as usize);
    syms.insert("_strftime_l", darwin_strftime_l as *const () as usize);
    syms.insert("_strptime_l", darwin_strptime_l as *const () as usize);
    syms.insert("_wcsftime_l", darwin_wcsftime_l as *const () as usize);
    syms.insert("_strtod_l", darwin_strtod_l as *const () as usize);
    syms.insert("_strtof_l", darwin_strtof_l as *const () as usize);
    syms.insert("_strtol_l", darwin_strtol_l as *const () as usize);
    syms.insert("_strtoul_l", darwin_strtoul_l as *const () as usize);
    syms.insert("_strtoll_l", darwin_strtoll_l as *const () as usize);
    syms.insert("_strtoull_l", darwin_strtoull_l as *const () as usize);
    syms.insert("_strcasecmp_l", darwin_strcasecmp_l as *const () as usize);
    syms.insert("_strncasecmp_l", darwin_strncasecmp_l as *const () as usize);
    syms.insert("_strcoll_l", darwin_strcoll_l as *const () as usize);
    syms.insert("_strxfrm_l", darwin_strxfrm_l as *const () as usize);
    syms.insert("_wcscoll_l", darwin_wcscoll_l as *const () as usize);
    syms.insert("_wcsxfrm_l", darwin_wcsxfrm_l as *const () as usize);
    syms.insert("_tolower_l", darwin_tolower_l as *const () as usize);
    syms.insert("_toupper_l", darwin_toupper_l as *const () as usize);
    syms.insert("_towlower_l", darwin_towlower_l as *const () as usize);
    syms.insert("_towupper_l", darwin_towupper_l as *const () as usize);
    syms.insert("_isalnum_l", darwin_isalnum_l as *const () as usize);
    syms.insert("_isalpha_l", darwin_isalpha_l as *const () as usize);
    syms.insert("_isblank_l", darwin_isblank_l as *const () as usize);
    syms.insert("_iscntrl_l", darwin_iscntrl_l as *const () as usize);
    syms.insert("_isdigit_l", darwin_isdigit_l as *const () as usize);
    syms.insert("_isgraph_l", darwin_isgraph_l as *const () as usize);
    syms.insert("_islower_l", darwin_islower_l as *const () as usize);
    syms.insert("_isprint_l", darwin_isprint_l as *const () as usize);
    syms.insert("_ispunct_l", darwin_ispunct_l as *const () as usize);
    syms.insert("_isspace_l", darwin_isspace_l as *const () as usize);
    syms.insert("_isupper_l", darwin_isupper_l as *const () as usize);
    syms.insert("_isxdigit_l", darwin_isxdigit_l as *const () as usize);
    syms.insert("_iswalnum_l", darwin_iswalnum_l as *const () as usize);
    syms.insert("_iswalpha_l", darwin_iswalpha_l as *const () as usize);
    syms.insert("_iswblank_l", darwin_iswblank_l as *const () as usize);
    syms.insert("_iswcntrl_l", darwin_iswcntrl_l as *const () as usize);
    syms.insert("_iswdigit_l", darwin_iswdigit_l as *const () as usize);
    syms.insert("_iswgraph_l", darwin_iswgraph_l as *const () as usize);
    syms.insert("_iswlower_l", darwin_iswlower_l as *const () as usize);
    syms.insert("_iswprint_l", darwin_iswprint_l as *const () as usize);
    syms.insert("_iswpunct_l", darwin_iswpunct_l as *const () as usize);
    syms.insert("_iswspace_l", darwin_iswspace_l as *const () as usize);
    syms.insert("_iswupper_l", darwin_iswupper_l as *const () as usize);
    syms.insert("_iswxdigit_l", darwin_iswxdigit_l as *const () as usize);
    syms.insert("_iswctype_l", darwin_iswctype_l as *const () as usize);
    syms.insert("_nl_langinfo_l", darwin_nl_langinfo_l as *const () as usize);
    syms.insert("_localeconv_l", darwin_localeconv_l as *const () as usize);
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_locale_is_set_and_told_as_on_a_mac() {
        let told = |c: c_int, l: *const c_char| unsafe { let p = super::darwin_setlocale(c, l); (!p.is_null()).then(|| std::ffi::CStr::from_ptr(p).to_str().unwrap()) };
        let codeset = || { unsafe extern "C" { fn nl_langinfo(i: c_int) -> *mut c_char; } unsafe { std::ffi::CStr::from_ptr(nl_langinfo(14)) }.to_str().unwrap() };
        assert_eq!(told(0, std::ptr::null()), Some("C"));
        assert_eq!(told(2, c"en_US.UTF-8".as_ptr()), Some("en_US.UTF-8"));
        assert_eq!(codeset(), "UTF-8");
        assert_eq!(told(0, std::ptr::null()), Some("C/en_US.UTF-8/C/C/C/C"));
        assert_eq!(told(2, c"no such place".as_ptr()), None);
        assert_eq!(told(2, std::ptr::null()), Some("en_US.UTF-8"));
        assert_eq!(told(0, c"C".as_ptr()), Some("C"));
        assert_ne!(codeset(), "UTF-8");
    }

    use super::*;
    use std::ffi::CStr;

    #[test]
    fn darwin_xlocale_null_and_global_locale_never_crash() {
        let mut syms = HashMap::new();
        crate::register_symbols(&mut syms);
        for sym in [
            "_strftime_l", "_strptime_l", "_wcsftime_l",
            "_strtol_l", "_strtoll_l", "_strtoul_l", "_strtoull_l",
            "_strtod_l", "_strtof_l",
            "_strcasecmp_l", "_strncasecmp_l", "_strcoll_l", "_strxfrm_l",
            "_tolower_l", "_toupper_l", "_freelocale", "_duplocale", "_uselocale",
            "_newlocale", "_querylocale",
        ] {
            assert!(syms.contains_key(sym), "missing symbol {sym}");
        }

        let tm = DarwinTm {
            tm_sec: 40,
            tm_min: 52,
            tm_hour: 18,
            tm_mday: 18,
            tm_mon: 11, // December (0-based)
            tm_year: 126, // 2026
            tm_wday: 5,
            tm_yday: 351,
            tm_isdst: 0,
            _pad: 0,
            tm_gmtoff: 0,
            tm_zone: b"UTC\0".as_ptr() as *const c_char,
        };
        let fmt = b"%Y-%m-%dT%H:%M:%SZ\0".as_ptr() as *const c_char;
        let null_loc = std::ptr::null_mut();
        let global_loc = (-1isize) as *mut c_void;

        for loc in [null_loc, global_loc] {
            let mut buf = [0i8; 64];
            let n = darwin_strftime_l(buf.as_mut_ptr(), buf.len(), fmt, &tm, loc);
            assert_eq!(n, 20);
            let out = unsafe { CStr::from_ptr(buf.as_ptr()).to_str().unwrap() };
            assert_eq!(out, "2026-12-18T18:52:40Z");

            // Also verify wcsftime_l, strtol_l, strtod_l, strcasecmp_l, tolower_l, toupper_l, isalpha_l
            let wfmt: [i32; 3] = [b'%' as i32, b'Y' as i32, 0];
            let mut wbuf = [0i32; 16];
            assert_eq!(darwin_wcsftime_l(wbuf.as_mut_ptr(), wbuf.len(), wfmt.as_ptr(), &tm, loc), 4);
            assert_eq!(&wbuf[..4], &[b'2' as i32, b'0' as i32, b'2' as i32, b'6' as i32]);

            assert_eq!(darwin_strtol_l(b"1234\0".as_ptr() as *const c_char, std::ptr::null_mut(), 10, loc), 1234);
            assert!((darwin_strtod_l(b"3.5\0".as_ptr() as *const c_char, std::ptr::null_mut(), loc) - 3.5).abs() < 1e-9);
            assert_eq!(
                darwin_strcasecmp_l(
                    b"OneAuth\0".as_ptr() as *const c_char,
                    b"oneauth\0".as_ptr() as *const c_char,
                    loc
                ),
                0
            );
            assert_eq!(darwin_tolower_l(b'Z' as c_int, loc), b'z' as c_int);
            assert_eq!(darwin_toupper_l(b'a' as c_int, loc), b'A' as c_int);
            assert_ne!(darwin_isalpha_l(b'Q' as c_int, loc), 0);

            // freelocale on NULL / -1 / cached C locale must be a safe no-op
            darwin_freelocale(loc);
        }
        darwin_freelocale(cached_c_locale());

        // duplocale + freelocale round-trip on NULL locale
        let dup = darwin_duplocale(null_loc);
        assert!(!dup.is_null());
        let mut buf2 = [0i8; 64];
        assert_eq!(darwin_strftime_l(buf2.as_mut_ptr(), buf2.len(), fmt, &tm, dup), 20);
        darwin_freelocale(dup);
    }
}
