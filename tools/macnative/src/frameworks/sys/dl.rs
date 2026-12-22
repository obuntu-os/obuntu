//! dlopen helpers for the Ubuntu system libraries obuntu-mac forwards to (libatspi, libcups,
//! libdbus-1, libevdev, libzbar, libtesseract, libxkbcommon, ...). A missing library makes
//! `open` return `None`; callers report that as a real error, never as a fake result.

use std::ffi::{c_char, c_int, c_void, CStr, CString};

extern "C" {
    fn dlopen(filename: *const c_char, flag: c_int) -> *mut c_void;
    fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
}

const RTLD_NOW: c_int = 2;
const RTLD_GLOBAL: c_int = 0x100;

/// A loaded shared library. Never closed (the process keeps it for its whole life).
#[derive(Clone, Copy)]
pub struct Lib(*mut c_void);
unsafe impl Send for Lib {}
unsafe impl Sync for Lib {}

impl Lib {
    /// Open the first name that loads.
    pub fn open(names: &[&str]) -> Option<Lib> {
        for n in names {
            let Ok(c) = CString::new(*n) else { continue };
            let h = unsafe { dlopen(c.as_ptr(), RTLD_NOW | RTLD_GLOBAL) };
            if !h.is_null() {
                return Some(Lib(h));
            }
        }
        None
    }
    pub fn sym_ptr(&self, name: &str) -> Option<*mut c_void> {
        let c = CString::new(name).ok()?;
        let p = unsafe { dlsym(self.0, c.as_ptr()) };
        (!p.is_null()).then_some(p)
    }
    pub fn sym_cstr(&self, name: &CStr) -> Option<*mut c_void> {
        let p = unsafe { dlsym(self.0, name.as_ptr()) };
        (!p.is_null()).then_some(p)
    }
}

/// Declare a table of C functions loaded from a library:
///
/// ```ignore
/// dyn_lib! { Foo, ["libfoo.so.1"], {
///     fn foo_open(*const c_char) -> *mut c_void;
///     fn foo_close(*mut c_void);
/// } }
/// let foo = Foo::get()?;          // Option<&'static Foo>, loaded once
/// unsafe { (foo.foo_open)(name) };
/// ```
/// A symbol that is missing from the library fails the whole load (all-or-nothing), so a table
/// only lists functions that exist in every supported version of the library.
#[macro_export]
macro_rules! dyn_lib {
    ($name:ident, [$($lib:expr),+], { $(fn $f:ident($($a:ty),*) $(-> $r:ty)?;)+ }) => {
        #[allow(non_snake_case, dead_code)]
        pub struct $name {
            pub lib: $crate::frameworks::sys::dl::Lib,
            $(pub $f: unsafe extern "C" fn($($a),*) $(-> $r)?,)+
        }
        impl $name {
            pub fn get() -> Option<&'static $name> {
                static CELL: ::std::sync::OnceLock<Option<$name>> = ::std::sync::OnceLock::new();
                CELL.get_or_init(|| {
                    let lib = $crate::frameworks::sys::dl::Lib::open(&[$($lib),+])?;
                    Some($name {
                        lib,
                        $($f: unsafe {
                            ::std::mem::transmute::<*mut ::std::ffi::c_void, unsafe extern "C" fn($($a),*) $(-> $r)?>(
                                lib.sym_ptr(stringify!($f))?
                            )
                        },)+
                    })
                })
                .as_ref()
            }
        }
    };
}

/// Read a NUL-terminated C string (lossy UTF-8). NULL gives `None`.
pub unsafe fn cstr(p: *const c_char) -> Option<String> {
    if p.is_null() {
        None
    } else {
        Some(unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned())
    }
}

/// `CString` that drops interior NULs instead of failing.
pub fn cs(s: &str) -> CString {
    CString::new(s.replace('\0', "")).unwrap_or_default()
}
