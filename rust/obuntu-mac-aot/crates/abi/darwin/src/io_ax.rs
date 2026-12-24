//! IOKit (`IOConnect`/`IOPM`), SystemConfiguration console user,
//! Accessibility (`AXUIElement`/`AXObserver`/`AXValue`), and CoreServices `FSEventStream` ABI.

use crate::cf::{
    cf_dict_create_mutable, CfExtHeader, CF_EXT_MAGIC,
    KIND_AX_ELEMENT, KIND_AX_OBSERVER, KIND_AX_VALUE,
};
use crate::cf_extra::{
    k_cf_type_dict_key_callbacks_ptr, new_cf_string_from_str,
    CfDictionaryValueCallBacks, CF_TYPE_ID_AX_VALUE,
    K_CF_TYPE_DICT_VALUE_CALLBACKS,
};
use crate::sysctl::is_valid_ptr;
use std::collections::HashMap;
use std::ffi::{c_int, c_void};
use std::sync::atomic::AtomicUsize;

const K_IO_RETURN_SUCCESS: i32 = 0;

const K_AX_ERROR_SUCCESS: i32 = 0;
const K_AX_ERROR_ILLEGAL_ARGUMENT: i32 = -25201;
const K_AX_ERROR_CANNOT_COMPLETE: i32 = -25204;
const K_AX_ERROR_ATTRIBUTE_UNSUPPORTED: i32 = -25205;


extern "C" {
    fn getuid() -> u32;
    fn getgid() -> u32;
}

fn new_empty_cf_dict() -> *mut c_void {
    cf_dict_create_mutable(
        std::ptr::null(),
        0,
        k_cf_type_dict_key_callbacks_ptr(),
        &K_CF_TYPE_DICT_VALUE_CALLBACKS as *const CfDictionaryValueCallBacks as *const c_void,
    )
}

// --- IOKit / IOPM / SystemConfiguration ---


pub extern "C" fn io_pm_copy_assertions_by_process(assertions_out: *mut *mut c_void) -> i32 {
    if !assertions_out.is_null() {
        unsafe { *assertions_out = new_empty_cf_dict(); }
    }
    K_IO_RETURN_SUCCESS
}

pub extern "C" fn sc_dynamic_store_copy_console_user(
    _store: *const c_void,
    uid_out: *mut u32,
    gid_out: *mut u32,
) -> *mut c_void {
    if !uid_out.is_null() {
        unsafe { *uid_out = getuid(); }
    }
    if !gid_out.is_null() {
        unsafe { *gid_out = getgid(); }
    }
    let user = std::env::var("USER")
        .or_else(|_| std::env::var("LOGNAME"))
        .unwrap_or_else(|_| "user".to_owned());
    new_cf_string_from_str(&user)
}

// --- Accessibility (`AXUIElement` / `AXObserver` / `AXValue`) ---

#[repr(C)]
pub(crate) struct CfAxElementObj {
    pub(crate) hdr: CfExtHeader,
    pub(crate) pid: c_int,
    pub(crate) _is_system_wide: bool,
}

#[repr(C)]
pub(crate) struct CfAxObserverObj {
    pub(crate) hdr: CfExtHeader,
    pub(crate) _pid: c_int,
    pub(crate) _callback: usize,
    pub(crate) runloop_source: *mut c_void,
}

#[repr(C)]
pub(crate) struct CfAxValueObj {
    pub(crate) hdr: CfExtHeader,
    pub(crate) val_type: u32,
    pub(crate) len: usize,
    pub(crate) data: [u8; 32],
}

fn as_ax_element<'a>(ptr: *const c_void) -> Option<&'a CfAxElementObj> {
    if !is_valid_ptr(ptr) {
        return None;
    }
    let obj = unsafe { &*(ptr as *const CfAxElementObj) };
    (obj.hdr.magic == CF_EXT_MAGIC && obj.hdr.kind == KIND_AX_ELEMENT).then_some(obj)
}

impl Drop for CfAxObserverObj {
    fn drop(&mut self) {
        crate::sysctl::cf_release(self.runloop_source);
    }
}
fn as_ax_observer<'a>(ptr: *const c_void) -> Option<&'a CfAxObserverObj> {
    if !is_valid_ptr(ptr) {
        return None;
    }
    let obj = unsafe { &*(ptr as *const CfAxObserverObj) };
    (obj.hdr.magic == CF_EXT_MAGIC && obj.hdr.kind == KIND_AX_OBSERVER).then_some(obj)
}

fn as_ax_value<'a>(ptr: *const c_void) -> Option<&'a CfAxValueObj> {
    if !is_valid_ptr(ptr) {
        return None;
    }
    let obj = unsafe { &*(ptr as *const CfAxValueObj) };
    (obj.hdr.magic == CF_EXT_MAGIC && obj.hdr.kind == KIND_AX_VALUE).then_some(obj)
}

fn ax_value_byte_len(val_type: u32) -> Option<usize> {
    match val_type {
        1 => Some(16), // kAXValueTypeCGPoint (2 x f64)
        2 => Some(16), // kAXValueTypeCGSize (2 x f64)
        3 => Some(32), // kAXValueTypeCGRect (4 x f64)
        4 => Some(16), // kAXValueTypeCFRange (2 x isize)
        5 => Some(4),  // kAXValueTypeAXError (i32)
        _ => None,
    }
}

pub extern "C" fn ax_ui_element_create_application(pid: c_int) -> *mut c_void {
    Box::into_raw(Box::new(CfAxElementObj {
        hdr: CfExtHeader {
            magic: CF_EXT_MAGIC, mutable: 0,
            kind: KIND_AX_ELEMENT,
            refcount: AtomicUsize::new(1),
        },
        pid,
        _is_system_wide: false,
    })) as *mut c_void
}

pub extern "C" fn ax_ui_element_create_system_wide() -> *mut c_void {
    Box::into_raw(Box::new(CfAxElementObj {
        hdr: CfExtHeader {
            magic: CF_EXT_MAGIC, mutable: 0,
            kind: KIND_AX_ELEMENT,
            refcount: AtomicUsize::new(1),
        },
        pid: 0,
        _is_system_wide: true,
    })) as *mut c_void
}

pub extern "C" fn ax_ui_element_copy_attribute_value(
    _element: *const c_void,
    _attribute: *const c_void,
    value_out: *mut *const c_void,
) -> i32 {
    if !value_out.is_null() {
        unsafe { *value_out = std::ptr::null(); }
    }
    K_AX_ERROR_ATTRIBUTE_UNSUPPORTED
}

pub extern "C" fn ax_ui_element_copy_parameterized_attribute_value(
    _element: *const c_void,
    _attribute: *const c_void,
    _parameter: *const c_void,
    result_out: *mut *const c_void,
) -> i32 {
    if !result_out.is_null() {
        unsafe { *result_out = std::ptr::null(); }
    }
    K_AX_ERROR_ATTRIBUTE_UNSUPPORTED
}

pub extern "C" fn ax_ui_element_copy_element_at_position(
    _application: *const c_void,
    _x: f32,
    _y: f32,
    element_out: *mut *mut c_void,
) -> i32 {
    if !element_out.is_null() {
        unsafe { *element_out = std::ptr::null_mut(); }
    }
    K_AX_ERROR_CANNOT_COMPLETE
}

pub extern "C" fn ax_ui_element_set_attribute_value(
    _element: *mut c_void,
    _attribute: *const c_void,
    _value: *const c_void,
) -> i32 {
    K_AX_ERROR_ATTRIBUTE_UNSUPPORTED
}

pub extern "C" fn ax_ui_element_get_pid(element: *const c_void, pid_out: *mut c_int) -> i32 {
    if pid_out.is_null() {
        return K_AX_ERROR_ILLEGAL_ARGUMENT;
    }
    let Some(el) = as_ax_element(element) else {
        return K_AX_ERROR_ILLEGAL_ARGUMENT;
    };
    unsafe { *pid_out = el.pid; }
    K_AX_ERROR_SUCCESS
}

pub extern "C" fn ax_observer_create(
    application: c_int,
    callback: *const c_void,
    out_observer: *mut *mut c_void,
) -> i32 {
    if out_observer.is_null() {
        return K_AX_ERROR_ILLEGAL_ARGUMENT;
    }
    let rls = crate::runloop::cf_runloop_source_create(std::ptr::null(), 0, std::ptr::null());
    let obs = Box::into_raw(Box::new(CfAxObserverObj {
        hdr: CfExtHeader {
            magic: CF_EXT_MAGIC, mutable: 0,
            kind: KIND_AX_OBSERVER,
            refcount: AtomicUsize::new(1),
        },
        _pid: application,
        _callback: callback as usize,
        runloop_source: rls,
    })) as *mut c_void;
    unsafe { *out_observer = obs; }
    K_AX_ERROR_SUCCESS
}

pub extern "C" fn ax_observer_get_run_loop_source(observer: *const c_void) -> *mut c_void {
    as_ax_observer(observer)
        .map(|o| o.runloop_source)
        .unwrap_or(std::ptr::null_mut())
}

pub extern "C" fn ax_observer_add_notification(
    observer: *mut c_void,
    _element: *const c_void,
    _notification: *const c_void,
    _refcon: *mut c_void,
) -> i32 {
    if as_ax_observer(observer).is_some() {
        K_AX_ERROR_SUCCESS
    } else {
        K_AX_ERROR_ILLEGAL_ARGUMENT
    }
}

pub extern "C" fn ax_observer_remove_notification(
    observer: *mut c_void,
    _element: *const c_void,
    _notification: *const c_void,
) -> i32 {
    if as_ax_observer(observer).is_some() {
        K_AX_ERROR_SUCCESS
    } else {
        K_AX_ERROR_ILLEGAL_ARGUMENT
    }
}

pub extern "C" fn ax_value_create(val_type: u32, value_ptr: *const c_void) -> *mut c_void {
    if value_ptr.is_null() {
        return std::ptr::null_mut();
    }
    let Some(len) = ax_value_byte_len(val_type) else {
        return std::ptr::null_mut();
    };
    let mut data = [0u8; 32];
    unsafe {
        std::ptr::copy_nonoverlapping(value_ptr as *const u8, data.as_mut_ptr(), len);
    }
    Box::into_raw(Box::new(CfAxValueObj {
        hdr: CfExtHeader {
            magic: CF_EXT_MAGIC, mutable: 0,
            kind: KIND_AX_VALUE,
            refcount: AtomicUsize::new(1),
        },
        val_type,
        len,
        data,
    })) as *mut c_void
}

pub extern "C" fn ax_value_get_type(value: *const c_void) -> u32 {
    as_ax_value(value).map(|v| v.val_type).unwrap_or(0)
}

pub extern "C" fn ax_value_get_type_id() -> usize {
    CF_TYPE_ID_AX_VALUE
}

pub extern "C" fn ax_value_get_value(
    value: *const c_void,
    val_type: u32,
    value_ptr: *mut c_void,
) -> bool {
    if value_ptr.is_null() {
        return false;
    }
    let Some(v) = as_ax_value(value) else {
        return false;
    };
    if v.val_type != val_type {
        return false;
    }
    unsafe {
        std::ptr::copy_nonoverlapping(v.data.as_ptr(), value_ptr as *mut u8, v.len);
    }
    true
}

pub fn register_io_ax_symbols(syms: &mut HashMap<&'static str, usize>) {
    // IOKit / IOPM / SystemConfiguration
    syms.insert("_IOPMCopyAssertionsByProcess", io_pm_copy_assertions_by_process as *const () as usize);
    syms.insert("_SCDynamicStoreCopyConsoleUser", sc_dynamic_store_copy_console_user as *const () as usize);

    // Accessibility
    syms.insert("_AXUIElementCreateApplication", ax_ui_element_create_application as *const () as usize);
    syms.insert("_AXUIElementCreateSystemWide", ax_ui_element_create_system_wide as *const () as usize);
    syms.insert("_AXUIElementCopyAttributeValue", ax_ui_element_copy_attribute_value as *const () as usize);
    syms.insert("_AXUIElementCopyParameterizedAttributeValue", ax_ui_element_copy_parameterized_attribute_value as *const () as usize);
    syms.insert("_AXUIElementCopyElementAtPosition", ax_ui_element_copy_element_at_position as *const () as usize);
    syms.insert("_AXUIElementSetAttributeValue", ax_ui_element_set_attribute_value as *const () as usize);
    syms.insert("_AXUIElementGetPid", ax_ui_element_get_pid as *const () as usize);
    syms.insert("_AXObserverCreate", ax_observer_create as *const () as usize);
    syms.insert("_AXObserverGetRunLoopSource", ax_observer_get_run_loop_source as *const () as usize);
    syms.insert("_AXObserverAddNotification", ax_observer_add_notification as *const () as usize);
    syms.insert("_AXObserverRemoveNotification", ax_observer_remove_notification as *const () as usize);
    syms.insert("_AXValueCreate", ax_value_create as *const () as usize);
    syms.insert("_AXValueGetType", ax_value_get_type as *const () as usize);
    syms.insert("_AXValueGetTypeID", ax_value_get_type_id as *const () as usize);
    syms.insert("_AXValueGetValue", ax_value_get_value as *const () as usize);

}
