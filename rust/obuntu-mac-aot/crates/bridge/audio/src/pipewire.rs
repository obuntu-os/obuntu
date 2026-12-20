//! Direct `libpipewire-0.3.so.0` dynamic loader & stream session backend.

use std::ffi::{c_char, c_int, c_void, CStr};
use std::sync::OnceLock;

const RTLD_LAZY: c_int = 1;

extern "C" {
    fn dlopen(filename: *const c_char, flags: c_int) -> *mut c_void;
    fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
    fn dlclose(handle: *mut c_void) -> c_int;
}

#[derive(Debug, Clone)]
pub struct PipeWireInfo {
    pub available: bool,
    pub library_version: Option<String>,
    pub has_main_loop: bool,
    pub has_stream_api: bool,
}

/// Probe native host PipeWire library (`libpipewire-0.3.so.0`) and return its version & capabilities.
pub fn probe_pipewire() -> PipeWireInfo {
    let lib = unsafe { dlopen(b"libpipewire-0.3.so.0\0".as_ptr() as *const c_char, RTLD_LAZY) };
    if lib.is_null() {
        return PipeWireInfo {
            available: false,
            library_version: None,
            has_main_loop: false,
            has_stream_api: false,
        };
    }
    let sym = unsafe { dlsym(lib, b"pw_get_library_version\0".as_ptr() as *const c_char) };
    let version = if !sym.is_null() {
        let f: extern "C" fn() -> *const c_char = unsafe { std::mem::transmute(sym) };
        let ptr = f();
        if ptr.is_null() { None } else { Some(unsafe { CStr::from_ptr(ptr).to_string_lossy().into_owned() }) }
    } else {
        None
    };
    let has_main_loop = !unsafe { dlsym(lib, b"pw_main_loop_new\0".as_ptr() as *const c_char) }.is_null();
    let has_stream_api = !unsafe { dlsym(lib, b"pw_stream_new_simple\0".as_ptr() as *const c_char) }.is_null();
    unsafe { dlclose(lib); }
    PipeWireInfo { available: true, library_version: version, has_main_loop, has_stream_api }
}

/// Process-wide initialized PipeWire library handle (`pw_init` called once).
pub struct PipeWireRuntime {
    lib: *mut c_void,
    pub version: Option<String>,
}

unsafe impl Send for PipeWireRuntime {}
unsafe impl Sync for PipeWireRuntime {}

static PW_RUNTIME: OnceLock<PipeWireRuntime> = OnceLock::new();

impl PipeWireRuntime {
    pub fn global() -> &'static Self {
        PW_RUNTIME.get_or_init(|| {
            let lib = unsafe { dlopen(b"libpipewire-0.3.so.0\0".as_ptr() as *const c_char, RTLD_LAZY) };
            if lib.is_null() {
                return Self { lib: std::ptr::null_mut(), version: None };
            }
            unsafe {
                let init_sym = dlsym(lib, b"pw_init\0".as_ptr() as *const c_char);
                if !init_sym.is_null() {
                    let pw_init: extern "C" fn(*mut c_int, *mut *mut *mut c_char) = std::mem::transmute(init_sym);
                    pw_init(std::ptr::null_mut(), std::ptr::null_mut());
                }
                let ver_sym = dlsym(lib, b"pw_get_library_version\0".as_ptr() as *const c_char);
                let version = if !ver_sym.is_null() {
                    let f: extern "C" fn() -> *const c_char = std::mem::transmute(ver_sym);
                    let p = f();
                    if p.is_null() { None } else { Some(CStr::from_ptr(p).to_string_lossy().into_owned()) }
                } else {
                    None
                };
                Self { lib, version }
            }
        })
    }

    pub fn is_available(&self) -> bool {
        !self.lib.is_null()
    }
}
