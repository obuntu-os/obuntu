//! Calls into Ubuntu system libraries, loaded on first use.

use std::ffi::{c_char, c_int, c_void};

extern "C" {
    fn dlopen(filename: *const c_char, flags: c_int) -> *mut c_void;
    fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
}

const RTLD_LAZY: c_int = 1;

/// The address of `name` (NUL-terminated) in `library` (NUL-terminated).
pub fn symbol(library: &str, name: &str) -> usize {
    debug_assert!(library.ends_with('\0') && name.ends_with('\0'));
    let handle = unsafe { dlopen(library.as_ptr() as *const c_char, RTLD_LAZY) };
    let address = if handle.is_null() { std::ptr::null_mut() } else { unsafe { dlsym(handle, name.as_ptr() as *const c_char) } };
    assert!(!address.is_null(), "{} is missing from {}", name.trim_end_matches('\0'), library.trim_end_matches('\0'));
    address as usize
}

/// Declares functions of one library; each is looked up the first time it is called.
macro_rules! dynlib {
    ($library:literal; $($(#[$meta:meta])* $vis:vis fn $name:ident($($arg:ident: $ty:ty),* $(,)?) $(-> $ret:ty)?;)*) => {
        $(
            $(#[$meta])*
            #[allow(non_snake_case, clippy::too_many_arguments)]
            $vis unsafe fn $name($($arg: $ty),*) $(-> $ret)? {
                static ADDRESS: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
                let address = *ADDRESS.get_or_init(|| $crate::ffi::symbol(concat!($library, "\0"), concat!(stringify!($name), "\0")));
                let function: unsafe extern "C" fn($($ty),*) $(-> $ret)? = unsafe { std::mem::transmute(address) };
                unsafe { function($($arg),*) }
            }
        )*
    };
}
pub(crate) use dynlib;
