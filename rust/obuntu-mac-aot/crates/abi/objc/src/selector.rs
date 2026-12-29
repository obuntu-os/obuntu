//! Objective-C selector interning (`SEL` = canonical NUL-terminated static C-string pointer).

use obuntu_abi_darwin::fast::{HashMap, HashSet};
use std::ffi::{c_char, CStr, CString};
use std::sync::{Mutex, OnceLock};

struct SelTable {
    map: HashMap<String, usize>,
    ptrs: HashSet<usize>,
}

static SEL_TABLE: OnceLock<Mutex<SelTable>> = OnceLock::new();

fn table() -> &'static Mutex<SelTable> {
    SEL_TABLE.get_or_init(|| {
        Mutex::new(SelTable {
            map: HashMap::with_capacity_and_hasher(512, Default::default()),
            ptrs: HashSet::with_capacity_and_hasher(512, Default::default()),
        })
    })
}

/// Intern a selector name and return its unique canonical `SEL` pointer.
pub fn intern_sel(name: &str) -> *const c_char {
    let mut guard = table().lock().unwrap();
    if let Some(&ptr) = guard.map.get(name) {
        return ptr as *const c_char;
    }
    let cstr = CString::new(name).unwrap_or_else(|_| CString::new("").unwrap());
    let ptr = cstr.into_raw() as usize;
    guard.map.insert(name.to_owned(), ptr);
    guard.ptrs.insert(ptr);
    ptr as *const c_char
}

/// Check if a raw pointer is already a canonical interned `SEL`.
pub fn is_known_sel(ptr: usize) -> bool {
    if ptr == 0 {
        return false;
    }
    table().lock().unwrap().ptrs.contains(&ptr)
}

pub extern "C" fn sel_registerName(name: *const c_char) -> *const c_char {
    if name.is_null() {
        return std::ptr::null();
    }
    let s = unsafe { CStr::from_ptr(name).to_string_lossy() };
    intern_sel(&s)
}

pub extern "C" fn sel_getName(sel: *const c_char) -> *const c_char {
    if sel.is_null() {
        b"<null selector>\0".as_ptr() as *const c_char
    } else {
        sel
    }
}

pub extern "C-unwind" fn sel_isEqual(lhs: *const c_char, rhs: *const c_char) -> bool {
    if lhs == rhs {
        return true;
    }
    if lhs.is_null() || rhs.is_null() {
        return false;
    }
    unsafe { CStr::from_ptr(lhs) == CStr::from_ptr(rhs) }
}
