//! IOKit (`IOHIDManager`/`IOHIDDevice`/`IOConnect`/`IOPM`), SystemConfiguration console user,
//! Accessibility (`AXUIElement`/`AXObserver`/`AXValue`), and CoreServices `FSEventStream` ABI.

use crate::cf::{
    cf_array_create_mutable, cf_dict_create_mutable, cf_dict_set_value, CfExtHeader, CF_EXT_MAGIC,
    KIND_AX_ELEMENT, KIND_AX_OBSERVER, KIND_AX_VALUE, KIND_HID_MANAGER,
};
use crate::cf_extra::{
    cf_string_to_rust, k_cf_type_dict_key_callbacks_ptr, new_cf_string_from_str, CfArrayCallBacks,
    CfDictionaryValueCallBacks, CF_TYPE_ID_AX_VALUE, K_CF_TYPE_ARRAY_CALLBACKS,
    K_CF_TYPE_DICT_VALUE_CALLBACKS,
};
use crate::sysctl::is_valid_ptr;
use std::collections::HashMap;
use std::ffi::{c_char, c_int, c_void, CStr};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

const K_IO_RETURN_SUCCESS: i32 = 0;
const K_IO_RETURN_UNSUPPORTED: i32 = -536_870_201; // 0xe00002c7

const K_AX_ERROR_SUCCESS: i32 = 0;
const K_AX_ERROR_ILLEGAL_ARGUMENT: i32 = -25201;
const K_AX_ERROR_CANNOT_COMPLETE: i32 = -25204;
const K_AX_ERROR_ATTRIBUTE_UNSUPPORTED: i32 = -25205;

const FS_EVENT_STREAM_MAGIC: u64 = 0x4653_4556_5354_5231; // "FSEVSTR1"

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

fn new_empty_cf_array() -> *mut c_void {
    cf_array_create_mutable(
        std::ptr::null(),
        0,
        &K_CF_TYPE_ARRAY_CALLBACKS as *const CfArrayCallBacks as *const c_void,
    )
}

// --- IOKit / IOHID / IOPM / SystemConfiguration ---

#[repr(C)]
pub(crate) struct CfHidManagerObj {
    pub(crate) hdr: CfExtHeader,
    pub(crate) opened: AtomicBool,
    pub(crate) matching_cb: AtomicUsize,
    pub(crate) matching_ctx: AtomicUsize,
    pub(crate) runloop: AtomicUsize,
}

fn as_hid_manager<'a>(ptr: *const c_void) -> Option<&'a CfHidManagerObj> {
    if !is_valid_ptr(ptr) {
        return None;
    }
    let obj = unsafe { &*(ptr as *const CfHidManagerObj) };
    (obj.hdr.magic == CF_EXT_MAGIC && obj.hdr.kind == KIND_HID_MANAGER).then_some(obj)
}

pub extern "C" fn io_allow_power_change(_kernel_port: u32, _notification_id: isize) -> i32 {
    K_IO_RETURN_SUCCESS
}

pub extern "C" fn io_bsd_name_matching(
    _main_port: u32,
    _options: u32,
    bsd_name: *const c_char,
) -> *mut c_void {
    let dict = new_empty_cf_dict();
    if !bsd_name.is_null() {
        let name = unsafe { CStr::from_ptr(bsd_name).to_string_lossy() };
        let k = new_cf_string_from_str("IOBSDName");
        let v = new_cf_string_from_str(&name);
        cf_dict_set_value(dict, k as *const c_void, v as *const c_void);
    }
    dict
}

pub extern "C" fn io_connect_call_struct_method(
    _connection: u32,
    _selector: u32,
    _input_struct: *const c_void,
    _input_struct_cnt: usize,
    _output_struct: *mut c_void,
    output_struct_cnt: *mut usize,
) -> i32 {
    if !output_struct_cnt.is_null() {
        unsafe { *output_struct_cnt = 0; }
    }
    K_IO_RETURN_UNSUPPORTED
}

pub extern "C" fn io_connect_call_scalar_method(
    _connection: u32,
    _selector: u32,
    _input: *const u64,
    _input_cnt: u32,
    _output: *mut u64,
    output_cnt: *mut u32,
) -> i32 {
    if !output_cnt.is_null() {
        unsafe { *output_cnt = 0; }
    }
    K_IO_RETURN_UNSUPPORTED
}

pub extern "C" fn io_hid_manager_create(_alloc: *const c_void, _options: u32) -> *mut c_void {
    Box::into_raw(Box::new(CfHidManagerObj {
        hdr: CfExtHeader {
            magic: CF_EXT_MAGIC,
            kind: KIND_HID_MANAGER,
            refcount: AtomicUsize::new(1),
        },
        opened: AtomicBool::new(false),
        matching_cb: AtomicUsize::new(0),
        matching_ctx: AtomicUsize::new(0),
        runloop: AtomicUsize::new(0),
    })) as *mut c_void
}

pub extern "C" fn io_hid_manager_open(manager: *mut c_void, _options: u32) -> i32 {
    if let Some(m) = as_hid_manager(manager) {
        m.opened.store(true, Ordering::Release);
    }
    K_IO_RETURN_SUCCESS
}

pub extern "C" fn io_hid_manager_close(manager: *mut c_void, _options: u32) -> i32 {
    if let Some(m) = as_hid_manager(manager) {
        m.opened.store(false, Ordering::Release);
    }
    K_IO_RETURN_SUCCESS
}

pub extern "C" fn io_hid_manager_schedule_with_run_loop(
    manager: *mut c_void,
    run_loop: *mut c_void,
    _mode: *const c_void,
) {
    if let Some(m) = as_hid_manager(manager) {
        m.runloop.store(run_loop as usize, Ordering::Release);
    }
}

pub extern "C" fn io_hid_manager_set_device_matching(
    _manager: *mut c_void,
    _matching: *const c_void,
) {
}

pub extern "C" fn io_hid_manager_register_device_matching_callback(
    manager: *mut c_void,
    callback: *const c_void,
    context: *mut c_void,
) {
    if let Some(m) = as_hid_manager(manager) {
        m.matching_cb.store(callback as usize, Ordering::Release);
        m.matching_ctx.store(context as usize, Ordering::Release);
    }
}

pub extern "C" fn io_hid_device_open(_device: *mut c_void, _options: u32) -> i32 {
    K_IO_RETURN_SUCCESS
}

pub extern "C" fn io_hid_device_close(_device: *mut c_void, _options: u32) -> i32 {
    K_IO_RETURN_SUCCESS
}

pub extern "C" fn io_hid_device_get_property(
    _device: *const c_void,
    _key: *const c_void,
) -> *const c_void {
    std::ptr::null()
}

pub extern "C" fn io_hid_device_copy_matching_elements(
    _device: *const c_void,
    _matching: *const c_void,
    _options: u32,
) -> *mut c_void {
    new_empty_cf_array()
}

pub extern "C" fn io_hid_device_get_report(
    _device: *const c_void,
    _report_type: u32,
    _report_id: isize,
    _report: *mut u8,
    report_len: *mut isize,
) -> i32 {
    if !report_len.is_null() {
        unsafe { *report_len = 0; }
    }
    K_IO_RETURN_UNSUPPORTED
}

pub extern "C" fn io_hid_device_get_service(_device: *const c_void) -> u32 {
    0
}

pub extern "C" fn io_hid_device_register_input_report_callback(
    _device: *mut c_void,
    _report: *mut u8,
    _report_len: isize,
    _callback: *const c_void,
    _context: *mut c_void,
) {
}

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
            magic: CF_EXT_MAGIC,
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
            magic: CF_EXT_MAGIC,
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
            magic: CF_EXT_MAGIC,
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
            magic: CF_EXT_MAGIC,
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

// --- CoreServices FSEvents ---

#[repr(C)]
struct FsEventStreamContext {
    version: isize,
    info: *mut c_void,
    retain: *const c_void,
    release: *const c_void,
    copy_description: *const c_void,
}

#[repr(C)]
struct FsEventStreamObj {
    magic: u64,
    refcount: AtomicUsize,
    _callback: usize,
    _info: usize,
    _paths: Vec<String>,
    runloop: AtomicUsize,
    dispatch_queue: AtomicUsize,
    started: AtomicBool,
    invalidated: AtomicBool,
}

fn as_fsevent_stream<'a>(ptr: *const c_void) -> Option<&'a FsEventStreamObj> {
    if !is_valid_ptr(ptr) {
        return None;
    }
    let s = unsafe { &*(ptr as *const FsEventStreamObj) };
    (s.magic == FS_EVENT_STREAM_MAGIC).then_some(s)
}

pub extern "C" fn fs_event_stream_create(
    _alloc: *const c_void,
    callback: *const c_void,
    context: *const c_void,
    paths_to_watch: *const c_void,
    _since_when: u64,
    _latency: f64,
    _flags: u32,
) -> *mut c_void {
    let info = if (context as usize) > 0x1000 {
        unsafe { (*(context as *const FsEventStreamContext)).info as usize }
    } else {
        0
    };
    let mut paths = Vec::new();
    let count = crate::cf::cf_array_get_count(paths_to_watch);
    for i in 0..count {
        let item = crate::cf::cf_array_get_value_at_index(paths_to_watch, i);
        if let Some(p) = cf_string_to_rust(item) {
            paths.push(p);
        }
    }
    Box::into_raw(Box::new(FsEventStreamObj {
        magic: FS_EVENT_STREAM_MAGIC,
        refcount: AtomicUsize::new(1),
        _callback: callback as usize,
        _info: info,
        _paths: paths,
        runloop: AtomicUsize::new(0),
        dispatch_queue: AtomicUsize::new(0),
        started: AtomicBool::new(false),
        invalidated: AtomicBool::new(false),
    })) as *mut c_void
}

pub extern "C" fn fs_event_stream_schedule_with_run_loop(
    stream: *mut c_void,
    run_loop: *mut c_void,
    _mode: *const c_void,
) {
    if let Some(s) = as_fsevent_stream(stream) {
        s.runloop.store(run_loop as usize, Ordering::Release);
    }
}

pub extern "C" fn fs_event_stream_set_dispatch_queue(stream: *mut c_void, queue: *mut c_void) {
    if let Some(s) = as_fsevent_stream(stream) {
        s.dispatch_queue.store(queue as usize, Ordering::Release);
    }
}

pub extern "C" fn fs_event_stream_start(stream: *mut c_void) -> bool {
    let Some(s) = as_fsevent_stream(stream) else {
        return false;
    };
    if s.invalidated.load(Ordering::Acquire) {
        return false;
    }
    s.started.store(true, Ordering::Release);
    true
}

pub extern "C" fn fs_event_stream_stop(stream: *mut c_void) {
    if let Some(s) = as_fsevent_stream(stream) {
        s.started.store(false, Ordering::Release);
    }
}

pub extern "C" fn fs_event_stream_invalidate(stream: *mut c_void) {
    if let Some(s) = as_fsevent_stream(stream) {
        s.invalidated.store(true, Ordering::Release);
        s.started.store(false, Ordering::Release);
    }
}

pub extern "C" fn fs_event_stream_retain(stream: *mut c_void) {
    if let Some(s) = as_fsevent_stream(stream) {
        s.refcount.fetch_add(1, Ordering::Relaxed);
    }
}

pub extern "C" fn fs_event_stream_release(stream: *mut c_void) {
    let Some(s) = as_fsevent_stream(stream) else {
        return;
    };
    if s.refcount.fetch_sub(1, Ordering::Release) == 1 {
        std::sync::atomic::fence(Ordering::Acquire);
        unsafe { drop(Box::from_raw(stream as *mut FsEventStreamObj)); }
    }
}

pub extern "C" fn fs_event_stream_flush_sync(_stream: *mut c_void) {}

pub fn register_io_ax_symbols(syms: &mut HashMap<&'static str, usize>) {
    // IOKit / IOHID / IOPM / SystemConfiguration
    syms.insert("_IOAllowPowerChange", io_allow_power_change as *const () as usize);
    syms.insert("_IOBSDNameMatching", io_bsd_name_matching as *const () as usize);
    syms.insert("_IOConnectCallStructMethod", io_connect_call_struct_method as *const () as usize);
    syms.insert("_IOConnectCallScalarMethod", io_connect_call_scalar_method as *const () as usize);
    syms.insert("_IOHIDManagerCreate", io_hid_manager_create as *const () as usize);
    syms.insert("_IOHIDManagerOpen", io_hid_manager_open as *const () as usize);
    syms.insert("_IOHIDManagerClose", io_hid_manager_close as *const () as usize);
    syms.insert("_IOHIDManagerScheduleWithRunLoop", io_hid_manager_schedule_with_run_loop as *const () as usize);
    syms.insert("_IOHIDManagerSetDeviceMatching", io_hid_manager_set_device_matching as *const () as usize);
    syms.insert("_IOHIDManagerRegisterDeviceMatchingCallback", io_hid_manager_register_device_matching_callback as *const () as usize);
    syms.insert("_IOHIDDeviceOpen", io_hid_device_open as *const () as usize);
    syms.insert("_IOHIDDeviceClose", io_hid_device_close as *const () as usize);
    syms.insert("_IOHIDDeviceGetProperty", io_hid_device_get_property as *const () as usize);
    syms.insert("_IOHIDDeviceCopyMatchingElements", io_hid_device_copy_matching_elements as *const () as usize);
    syms.insert("_IOHIDDeviceGetReport", io_hid_device_get_report as *const () as usize);
    syms.insert("_IOHIDDeviceGetService", io_hid_device_get_service as *const () as usize);
    syms.insert("_IOHIDDeviceRegisterInputReportCallback", io_hid_device_register_input_report_callback as *const () as usize);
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

    // FSEvents
    syms.insert("_FSEventStreamCreate", fs_event_stream_create as *const () as usize);
    syms.insert("_FSEventStreamScheduleWithRunLoop", fs_event_stream_schedule_with_run_loop as *const () as usize);
    syms.insert("_FSEventStreamSetDispatchQueue", fs_event_stream_set_dispatch_queue as *const () as usize);
    syms.insert("_FSEventStreamStart", fs_event_stream_start as *const () as usize);
    syms.insert("_FSEventStreamStop", fs_event_stream_stop as *const () as usize);
    syms.insert("_FSEventStreamInvalidate", fs_event_stream_invalidate as *const () as usize);
    syms.insert("_FSEventStreamRetain", fs_event_stream_retain as *const () as usize);
    syms.insert("_FSEventStreamRelease", fs_event_stream_release as *const () as usize);
    syms.insert("_FSEventStreamFlushSync", fs_event_stream_flush_sync as *const () as usize);
}
