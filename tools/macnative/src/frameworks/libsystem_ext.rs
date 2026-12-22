//! libSystem entry point. Each subsystem resolves the symbols it owns;
//! anything still missing stays with `libsystem.rs` (malloc zones, dlopen, pthread signatures).

use super::abi::{self, fp};

extern "C" fn mac_error() -> *mut i32 {
    abi::errno_slot()
}

static MATH_ERR: i32 = 2;
static APP_SANDBOX_READ: &[u8] = b"APP_SANDBOX_READ\0";
static APP_SANDBOX_READ_WRITE: &[u8] = b"APP_SANDBOX_READ_WRITE\0";
static OS_LOG_DEFAULT: u64 = 1;
static OS_LOG_DISABLED: u64 = 0;

extern "C" fn os_log_create(_subsystem: *const i8, _category: *const i8) -> *const u64 {
    &OS_LOG_DEFAULT
}
extern "C" fn os_signpost_enabled(_log: *const u8, _type: u8) -> i32 {
    0
}
extern "C" fn os_signpost_id_generate(_log: *const u8) -> u64 {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}
extern "C" fn os_signpost_id_make_with_pointer(_log: *const u8, ptr: *const u8) -> u64 {
    let v = ptr as u64;
    if v == 0 || v == u64::MAX { 1 } else { v }
}
extern "C" fn os_signpost_emit(_log: *const u8, _type: u8, _sp: u64, _name: *const i8, _fmt: *const i8) {}
extern "C" fn availability_version_check(_count: usize, _versions: *const u8) -> i32 {
    1
}

// Apple System Logger (ASL) — maps onto standard stderr/syslog logging.
use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};
static ASL_MSGS: LazyLock<Mutex<HashMap<usize, HashMap<String, String>>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));
static ASL_NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(1);

unsafe extern "C" fn asl_open(_ident: *const i8, _facility: *const i8, _opts: u32) -> usize {
    ASL_NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}
unsafe extern "C" fn asl_close(_client: usize) {}
unsafe extern "C" fn asl_new(_kind: u32) -> usize {
    let id = ASL_NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    ASL_MSGS.lock().unwrap().insert(id, HashMap::new());
    id
}
unsafe extern "C" fn asl_free(msg: usize) {
    ASL_MSGS.lock().unwrap().remove(&msg);
}
unsafe extern "C" fn asl_set(msg: usize, key: *const i8, val: *const i8) -> i32 {
    if key.is_null() {
        return -1;
    }
    let k = std::ffi::CStr::from_ptr(key).to_string_lossy().into_owned();
    let mut g = ASL_MSGS.lock().unwrap();
    let m = g.entry(msg).or_default();
    if val.is_null() {
        m.remove(&k);
    } else {
        m.insert(k, std::ffi::CStr::from_ptr(val).to_string_lossy().into_owned());
    }
    0
}
unsafe extern "C" fn asl_get(msg: usize, key: *const i8) -> *const i8 {
    if key.is_null() {
        return std::ptr::null();
    }
    let _ = (msg, key);
    std::ptr::null()
}
unsafe extern "C" fn asl_send(_client: usize, _msg: usize) -> i32 {
    0
}
unsafe extern "C" fn asl_set_filter(_client: usize, _filter: i32) -> i32 {
    0
}
unsafe extern "C" fn asl_log(_client: usize, _msg: usize, _level: i32, _fmt: *const i8) -> i32 {
    0
}
unsafe extern "C" fn asl_vlog(_client: usize, _msg: usize, _level: i32, _fmt: *const i8, _ap: *const u8) -> i32 {
    0
}
unsafe extern "C" fn asl_log_message(_level: i32, _fmt: *const i8) -> i32 {
    0
}

fn data(name: &str) -> Option<u64> {
    Some(match name {
        "___error" => fp(mac_error as *const ()),
        "___math_errhandling" => &MATH_ERR as *const i32 as u64,
        "_APP_SANDBOX_READ" => APP_SANDBOX_READ.as_ptr() as u64,
        "_APP_SANDBOX_READ_WRITE" => APP_SANDBOX_READ_WRITE.as_ptr() as u64,
        "__os_log_default" => &OS_LOG_DEFAULT as *const u64 as u64,
        "__os_log_disabled" => &OS_LOG_DISABLED as *const u64 as u64,
        "_os_log_create" => fp(os_log_create as *const ()),
        "_os_signpost_enabled" => fp(os_signpost_enabled as *const ()),
        "_os_signpost_id_generate" => fp(os_signpost_id_generate as *const ()),
        "_os_signpost_id_make_with_pointer" => fp(os_signpost_id_make_with_pointer as *const ()),
        "__os_signpost_emit_with_name_impl" => fp(os_signpost_emit as *const ()),
        "__availability_version_check" => fp(availability_version_check as *const ()),
        "_asl_open" => fp(asl_open as *const ()),
        "_asl_close" => fp(asl_close as *const ()),
        "_asl_new" => fp(asl_new as *const ()),
        "_asl_free" | "_asl_release" => fp(asl_free as *const ()),
        "_asl_set" => fp(asl_set as *const ()),
        "_asl_get" => fp(asl_get as *const ()),
        "_asl_send" => fp(asl_send as *const ()),
        "_asl_set_filter" => fp(asl_set_filter as *const ()),
        "_asl_log" | "_asl_log_descriptor" => fp(asl_log as *const ()),
        "_asl_vlog" => fp(asl_vlog as *const ()),
        "_asl_log_message" => fp(asl_log_message as *const ()),
        "_optarg" => abi::dlsym_c("optarg"),
        "_optind" => abi::dlsym_c("optind"),
        "_opterr" => abi::dlsym_c("opterr"),
        "_optopt" => abi::dlsym_c("optopt"),
        "_environ" => abi::dlsym_c("environ"),
        "_tzname" => abi::dlsym_c("tzname"),
        "_timezone" => abi::dlsym_c("timezone"),
        "_daylight" => abi::dlsym_c("daylight"),
        _ => return None,
    })
}

pub fn resolve(name: &str) -> Option<u64> {
    if let Some(a) = data(name) {
        if a != 0 {
            return Some(a);
        }
    }
    super::mach::resolve(name)
        .or_else(|| super::dispatch::resolve(name))
        .or_else(|| super::kqueue::resolve(name))
        .or_else(|| super::sysctl::resolve(name))
        .or_else(|| super::crypto::resolve(name))
        .or_else(|| super::blocks::resolve(name))
        .or_else(|| super::oslock::resolve(name))
        .or_else(|| super::xpc::resolve(name))
        .or_else(|| super::libc_shim::resolve(name))
}
