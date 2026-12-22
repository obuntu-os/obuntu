//! dlopen helpers for the optional system libraries (PipeWire, libavcodec, libva, libdbus, ...).
//! Everything is looked up at run time, so obuntu-mac starts without them.

use std::ffi::{c_char, c_void, CString};

extern "C" {
    fn dlopen(name: *const c_char, flags: i32) -> *mut c_void;
    fn dlsym(h: *mut c_void, name: *const c_char) -> *mut c_void;
}
const RTLD_NOW: i32 = 2;
const RTLD_GLOBAL: i32 = 0x100;

#[derive(Clone, Copy)]
pub struct Lib(pub *mut c_void);
unsafe impl Send for Lib {}
unsafe impl Sync for Lib {}

impl Lib {
    /// Open the first library name that loads.
    pub fn open(names: &[&str]) -> Option<Lib> {
        for n in names {
            let c = CString::new(*n).ok()?;
            let h = unsafe { dlopen(c.as_ptr(), RTLD_NOW) };
            if !h.is_null() {
                return Some(Lib(h));
            }
        }
        None
    }
    pub fn open_global(names: &[&str]) -> Option<Lib> {
        for n in names {
            let c = CString::new(*n).ok()?;
            let h = unsafe { dlopen(c.as_ptr(), RTLD_NOW | RTLD_GLOBAL) };
            if !h.is_null() {
                return Some(Lib(h));
            }
        }
        None
    }
    pub fn sym(&self, name: &str) -> *mut c_void {
        let Ok(c) = CString::new(name) else { return std::ptr::null_mut() };
        unsafe { dlsym(self.0, c.as_ptr()) }
    }
}

/// Declare a table of C functions resolved from a library.
/// `dl_api! { pub struct Api { fn name(args) -> ret; ... } }` gives `Api::load(&Lib) -> Option<Api>`;
/// every function must exist.  Use `opt` entries for ones that may be missing.
#[macro_export]
macro_rules! dl_api {
    ($(#[$m:meta])* $vis:vis struct $name:ident {
        $( fn $f:ident($($an:ident : $at:ty),* $(,)?) $(-> $ret:ty)? ; )*
    }) => {
        $(#[$m])*
        #[derive(Clone, Copy)]
        #[allow(non_snake_case, dead_code)]
        $vis struct $name {
            $( pub $f: unsafe extern "C" fn($($an: $at),*) $(-> $ret)?, )*
        }
        #[allow(dead_code)]
        impl $name {
            pub fn load(lib: &$crate::frameworks::audio::dl::Lib) -> Option<$name> {
                Some($name {
                    $( $f: {
                        let p = lib.sym(stringify!($f));
                        if p.is_null() { return None; }
                        unsafe { std::mem::transmute::<*mut std::ffi::c_void, unsafe extern "C" fn($($at),*) $(-> $ret)?>(p) }
                    }, )*
                })
            }
        }
    };
}
