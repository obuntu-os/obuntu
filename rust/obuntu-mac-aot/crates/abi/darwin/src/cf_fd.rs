//! CoreFoundation `CFFileDescriptor` (integrated with `CFRunLoop` + Linux `epoll`/`poll`),
//! `CFDate`, `CFCharacterSet`, and remaining CoreFoundation helpers & constants imported by
//! Edge WebView2 (`libEmbeddedBrowserWebView.dylib`) and Chromium (`Microsoft Edge Framework`).

use crate::cf::{
    cf_array_append_value, cf_array_create_mutable, cf_dict_create_mutable, cf_dict_set_value,
    cf_number_get_value, cf_preferences_copy_app_value, CfArrayObj, CfDictObj, CfErrorObj,
    CfExtHeader, CfUuidObj, SyncConstPtr, CF_EXT_MAGIC, KIND_ARRAY, KIND_CF_FD,
    KIND_CHARSET, KIND_DATE, KIND_DICT, KIND_ERROR, KIND_UUID, STATIC_REFCOUNT,
};
use crate::cf_extra::{
    cf_equal, cf_get_type_id, cf_string_create_with_bytes, cf_string_to_rust,
    k_cf_type_dict_key_callbacks_ptr, make_const_cfstring, new_cf_string_from_str,
    parse_xml_plist_dict, CfArrayCallBacks, CfConstString, CfDictionaryValueCallBacks, CfRange,
    CF_TYPE_ID_CF_FD, CF_TYPE_ID_CHARSET, CF_TYPE_ID_DATE, CF_TYPE_ID_NULL, CF_TYPE_ID_NUMBER,
    K_CF_ALLOCATOR_DEFAULT, K_CF_TYPE_ARRAY_CALLBACKS, K_CF_TYPE_DICT_VALUE_CALLBACKS,
};
use crate::sysctl::{
    cf_data_append_bytes, cf_data_create, cf_data_get_byte_ptr, cf_data_get_length,
    cf_string_append, cf_string_create_with_cstr, is_valid_ptr,
};
use std::collections::HashMap;
use std::ffi::{c_char, c_int, c_void};
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};

pub const K_CF_FILE_DESCRIPTOR_READ_CALLBACK: usize = 1 << 0;
pub const K_CF_FILE_DESCRIPTOR_WRITE_CALLBACK: usize = 1 << 1;

pub(crate) const POLLIN: i16 = 0x0001;
const POLLOUT: i16 = 0x0004;
const POLLERR: i16 = 0x0008;
const POLLHUP: i16 = 0x0010;

#[repr(C)]
pub(crate) struct PollFd {
    pub fd: c_int,
    pub events: i16,
    pub revents: i16,
}

extern "C" {
    fn close(fd: c_int) -> c_int;
    pub(crate) fn poll(fds: *mut PollFd, nfds: usize, timeout: c_int) -> c_int;
}

// --- CFFileDescriptor ---

#[repr(C)]
#[derive(Clone, Copy)]
pub struct CfFileDescriptorContext {
    pub version: isize,
    pub info: *mut c_void,
    pub retain: *const c_void,
    pub release: *const c_void,
    pub copy_description: *const c_void,
}

impl Default for CfFileDescriptorContext {
    fn default() -> Self {
        Self {
            version: 0,
            info: std::ptr::null_mut(),
            retain: std::ptr::null(),
            release: std::ptr::null(),
            copy_description: std::ptr::null(),
        }
    }
}

#[repr(C)]
pub(crate) struct CfFileDescriptorObj {
    pub(crate) hdr: CfExtHeader,
    pub(crate) fd: AtomicI32,
    pub(crate) close_on_invalidate: bool,
    pub(crate) callout: Option<extern "C" fn(*mut c_void, usize, *mut c_void)>,
    pub(crate) ctx: Mutex<CfFileDescriptorContext>,
    pub(crate) enabled_cbs: AtomicUsize,
    pub(crate) invalidated: AtomicBool,
    pub(crate) runloop_source: AtomicUsize,
}

impl Drop for CfFileDescriptorObj {
    fn drop(&mut self) {
        if self.close_on_invalidate {
            let fd = self.fd.swap(-1, Ordering::AcqRel);
            if fd >= 0 {
                unsafe { close(fd); }
            }
        }
    }
}

fn as_cf_fd<'a>(ptr: *const c_void) -> Option<&'a CfFileDescriptorObj> {
    if !is_valid_ptr(ptr) {
        return None;
    }
    let obj = unsafe { &*(ptr as *const CfFileDescriptorObj) };
    (obj.hdr.magic == CF_EXT_MAGIC && obj.hdr.kind == KIND_CF_FD).then_some(obj)
}

pub extern "C" fn cf_file_descriptor_create(
    _alloc: *const c_void,
    fd: c_int,
    close_on_invalidate: bool,
    callout: Option<extern "C" fn(*mut c_void, usize, *mut c_void)>,
    context: *const CfFileDescriptorContext,
) -> *mut c_void {
    if fd < 0 {
        return std::ptr::null_mut();
    }
    let ctx = if is_valid_ptr(context as *const c_void) {
        unsafe { *context }
    } else {
        CfFileDescriptorContext::default()
    };
    Box::into_raw(Box::new(CfFileDescriptorObj {
        hdr: CfExtHeader {
            magic: CF_EXT_MAGIC, mutable: 0,
            kind: KIND_CF_FD,
            refcount: AtomicUsize::new(1),
        },
        fd: AtomicI32::new(fd),
        close_on_invalidate,
        callout,
        ctx: Mutex::new(ctx),
        enabled_cbs: AtomicUsize::new(0),
        invalidated: AtomicBool::new(false),
        runloop_source: AtomicUsize::new(0),
    })) as *mut c_void
}

pub extern "C" fn cf_file_descriptor_get_native_descriptor(f: *const c_void) -> c_int {
    as_cf_fd(f)
        .filter(|o| !o.invalidated.load(Ordering::Acquire))
        .map(|o| o.fd.load(Ordering::Acquire))
        .unwrap_or(-1)
}

pub extern "C" fn cf_file_descriptor_get_context(
    f: *const c_void,
    context: *mut CfFileDescriptorContext,
) {
    if context.is_null() {
        return;
    }
    if let Some(o) = as_cf_fd(f) {
        if let Ok(c) = o.ctx.lock() {
            unsafe { *context = *c; }
        }
    }
}

const CALLBACKS: usize = K_CF_FILE_DESCRIPTOR_READ_CALLBACK | K_CF_FILE_DESCRIPTOR_WRITE_CALLBACK;
pub extern "C" fn cf_file_descriptor_enable_callbacks(f: *mut c_void, callback_types: usize) {
    let Some(o) = as_cf_fd(f) else { return; };
    if !o.invalidated.load(Ordering::Acquire) {
        o.enabled_cbs.fetch_or(callback_types & CALLBACKS, Ordering::AcqRel);
        crate::runloop_items::source_changed(o.runloop_source.load(Ordering::Acquire) as *mut c_void);
    }
}

pub extern "C" fn cf_file_descriptor_disable_callbacks(f: *mut c_void, callback_types: usize) {
    let Some(o) = as_cf_fd(f) else { return; };
    o.enabled_cbs.fetch_and(!(callback_types & CALLBACKS), Ordering::AcqRel);
    crate::runloop_items::source_changed(o.runloop_source.load(Ordering::Acquire) as *mut c_void);
}

pub extern "C" fn cf_file_descriptor_invalidate(f: *mut c_void) {
    let Some(o) = as_cf_fd(f) else { return; };
    if o.invalidated.swap(true, Ordering::AcqRel) {
        return;
    }
    // Its source, which goes now, may be the last to have it.
    crate::sysctl::cf_retain(f);
    o.enabled_cbs.store(0, Ordering::Release);
    let s = o.runloop_source.swap(0, Ordering::AcqRel) as *mut c_void;
    if !s.is_null() {
        crate::runloop::cf_runloop_source_invalidate(s);
        crate::sysctl::cf_release(s);
    }
    if o.close_on_invalidate {
        let fd = o.fd.swap(-1, Ordering::AcqRel);
        if fd >= 0 {
            unsafe { close(fd); }
        }
    }
    crate::sysctl::cf_release(f);
}

pub extern "C" fn cf_file_descriptor_is_valid(f: *const c_void) -> bool {
    as_cf_fd(f)
        .is_some_and(|o| !o.invalidated.load(Ordering::Acquire) && o.fd.load(Ordering::Acquire) >= 0)
}

pub extern "C" fn cf_file_descriptor_create_run_loop_source(
    _alloc: *const c_void,
    f: *mut c_void,
    order: isize,
) -> *mut c_void {
    let Some(o) = as_cf_fd(f) else { return std::ptr::null_mut(); };
    if o.invalidated.load(Ordering::Acquire) || o.fd.load(Ordering::Acquire) < 0 {
        return std::ptr::null_mut();
    }
    let had = o.runloop_source.load(Ordering::Acquire) as *mut c_void;
    let s = if had.is_null() { crate::runloop_items::source_of_file(f, order) } else { had };
    o.runloop_source.store(s as usize, Ordering::Release);
    // One use is the descriptor's, and one the caller's.
    crate::sysctl::cf_retain(s)
}

pub extern "C" fn cf_file_descriptor_get_type_id() -> usize {
    CF_TYPE_ID_CF_FD
}

/// The descriptor and what is waited for on it, if anything is.
pub(crate) fn wanted(f: *const c_void) -> Option<(c_int, i16)> {
    let o = as_cf_fd(f)?;
    let (mask, fd) = (o.enabled_cbs.load(Ordering::Acquire), o.fd.load(Ordering::Acquire));
    let bit = |m: usize, e: i16| if mask & m != 0 { e } else { 0 };
    let events = bit(K_CF_FILE_DESCRIPTOR_READ_CALLBACK, POLLIN) | bit(K_CF_FILE_DESCRIPTOR_WRITE_CALLBACK, POLLOUT);
    (fd >= 0 && events != 0).then_some((fd, events))
}

/// Non-blocking readiness check + one-shot Apple `CFFileDescriptor` callback dispatch.
pub(crate) fn poll_and_dispatch(f: *mut c_void) -> bool {
    let Some(o) = as_cf_fd(f) else { return false; };
    if o.invalidated.load(Ordering::Acquire) {
        return false;
    }
    let mask = o.enabled_cbs.load(Ordering::Acquire);
    let fd = o.fd.load(Ordering::Acquire);
    if mask == 0 || fd < 0 {
        return false;
    }
    let mut events = 0i16;
    if (mask & K_CF_FILE_DESCRIPTOR_READ_CALLBACK) != 0 {
        events |= POLLIN;
    }
    if (mask & K_CF_FILE_DESCRIPTOR_WRITE_CALLBACK) != 0 {
        events |= POLLOUT;
    }
    let mut pfd = PollFd { fd, events, revents: 0 };
    if unsafe { poll(&mut pfd, 1, 0) } <= 0 {
        return false;
    }
    let mut ready = 0usize;
    if (mask & K_CF_FILE_DESCRIPTOR_READ_CALLBACK) != 0
        && (pfd.revents & (POLLIN | POLLHUP | POLLERR)) != 0
    {
        ready |= K_CF_FILE_DESCRIPTOR_READ_CALLBACK;
    }
    if (mask & K_CF_FILE_DESCRIPTOR_WRITE_CALLBACK) != 0
        && (pfd.revents & (POLLOUT | POLLERR)) != 0
    {
        ready |= K_CF_FILE_DESCRIPTOR_WRITE_CALLBACK;
    }
    if ready == 0 {
        return false;
    }
    // Each is told of once, until it is asked for again.
    o.enabled_cbs.fetch_and(!ready, Ordering::AcqRel);
    if let Some(cb) = o.callout {
        let info = o.ctx.lock().map(|c| c.info).unwrap_or(std::ptr::null_mut());
        crate::runloop_items::callout(cb as usize, &[f as usize, ready, info as usize]);
    }
    true
}

// --- CFDate ---

#[repr(C)]
pub(crate) struct CfDateObj {
    pub(crate) hdr: CfExtHeader,
    pub(crate) abs_time: f64,
}

pub extern "C" fn cf_date_create(_alloc: *const c_void, at: f64) -> *mut c_void {
    Box::into_raw(Box::new(CfDateObj {
        hdr: CfExtHeader {
            magic: CF_EXT_MAGIC, mutable: 0,
            kind: KIND_DATE,
            refcount: AtomicUsize::new(1),
        },
        abs_time: at,
    })) as *mut c_void
}

pub extern "C" fn cf_date_get_absolute_time(date: *const c_void) -> f64 {
    if !is_valid_ptr(date) {
        return 0.0;
    }
    let d = unsafe { &*(crate::bridging::readable(date as *const c_void) as *const CfDateObj) };
    if d.hdr.magic == CF_EXT_MAGIC && d.hdr.kind == KIND_DATE {
        d.abs_time
    } else {
        0.0
    }
}

pub extern "C" fn cf_date_get_type_id() -> usize {
    CF_TYPE_ID_DATE
}

// --- CFCharacterSet ---

#[repr(C)]
pub(crate) struct CfCharSetObj {
    pub(crate) hdr: CfExtHeader,
    pub(crate) bitmap: Mutex<Box<[u8; 8192]>>,
}

fn new_charset_obj(bitmap: Box<[u8; 8192]>) -> *mut c_void {
    Box::into_raw(Box::new(CfCharSetObj {
        hdr: CfExtHeader {
            magic: CF_EXT_MAGIC, mutable: 0,
            kind: KIND_CHARSET,
            refcount: AtomicUsize::new(1),
        },
        bitmap: Mutex::new(bitmap),
    })) as *mut c_void
}

#[inline]
fn set_bmp_bit(bmp: &mut [u8; 8192], cp: u32) {
    if cp < 65536 {
        bmp[(cp >> 3) as usize] |= 1u8 << (cp & 7);
    }
}

#[inline]
fn get_bmp_bit(bmp: &[u8; 8192], cp: u32) -> bool {
    cp < 65536 && (bmp[(cp >> 3) as usize] & (1u8 << (cp & 7))) != 0
}

pub extern "C" fn cf_character_set_create_mutable(_alloc: *const c_void) -> *mut c_void {
    new_charset_obj(Box::new([0u8; 8192]))
}

pub extern "C" fn cf_character_set_get_predefined(ident: isize) -> *const c_void {
    static PREDEFINED: OnceLock<Mutex<HashMap<isize, usize>>> = OnceLock::new();
    let mut map = PREDEFINED.get_or_init(|| Mutex::new(HashMap::new())).lock().unwrap();
    if let Some(&ptr) = map.get(&ident) {
        return ptr as *const c_void;
    }
    let mut bmp = Box::new([0u8; 8192]);
    for cp in 0u32..128 {
        let ch = char::from_u32(cp).unwrap();
        let include = match ident {
            1 => ch.is_ascii_control(),                                // Control
            2 => ch == ' ' || ch == '\t',                              // Whitespace
            3 => ch.is_ascii_whitespace(),                             // WhitespaceAndNewline
            4 => ch.is_ascii_digit(),                                  // DecimalDigit
            5 => ch.is_ascii_alphabetic(),                             // Letter
            6 => ch.is_ascii_lowercase(),                              // LowercaseLetter
            7 => ch.is_ascii_uppercase(),                              // UppercaseLetter
            10 => ch.is_ascii_alphanumeric(),                          // AlphaNumeric
            11 => ch.is_ascii_punctuation(),                           // Punctuation
            15 => ch == '\n' || ch == '\r',                            // Newline
            _ => false,
        };
        if include {
            set_bmp_bit(&mut bmp, cp);
        }
    }
    let obj = Box::into_raw(Box::new(CfCharSetObj {
        hdr: CfExtHeader {
            magic: CF_EXT_MAGIC, mutable: 0,
            kind: KIND_CHARSET,
            refcount: AtomicUsize::new(STATIC_REFCOUNT),
        },
        bitmap: Mutex::new(bmp),
    })) as usize;
    map.insert(ident, obj);
    obj as *const c_void
}

pub extern "C" fn cf_character_set_add_chars_in_range(cset: *mut c_void, range: CfRange) {
    if !is_valid_ptr(cset) || range.location < 0 || range.length <= 0 {
        return;
    }
    let obj = unsafe { &*(crate::bridging::readable(cset as *const c_void) as *const CfCharSetObj) };
    if obj.hdr.magic != CF_EXT_MAGIC || obj.hdr.kind != KIND_CHARSET {
        return;
    }
    let mut bmp = obj.bitmap.lock().unwrap();
    let start = range.location as u32;
    let end = start.saturating_add(range.length as u32).min(65536);
    for cp in start..end {
        set_bmp_bit(&mut bmp, cp);
    }
}

pub extern "C" fn cf_character_set_add_chars_in_string(cset: *mut c_void, s: *const c_void) {
    if !is_valid_ptr(cset) {
        return;
    }
    let obj = unsafe { &*(crate::bridging::readable(cset as *const c_void) as *const CfCharSetObj) };
    if obj.hdr.magic != CF_EXT_MAGIC || obj.hdr.kind != KIND_CHARSET {
        return;
    }
    let Some(text) = cf_string_to_rust(s) else { return; };
    let mut bmp = obj.bitmap.lock().unwrap();
    for ch in text.chars() {
        set_bmp_bit(&mut bmp, ch as u32);
    }
}

pub extern "C" fn cf_character_set_union(dst: *mut c_void, src: *const c_void) {
    if !is_valid_ptr(dst) || !is_valid_ptr(src) {
        return;
    }
    let d = unsafe { &*(crate::bridging::readable(dst as *const c_void) as *const CfCharSetObj) };
    let s = unsafe { &*(crate::bridging::readable(src as *const c_void) as *const CfCharSetObj) };
    if d.hdr.magic != CF_EXT_MAGIC
        || d.hdr.kind != KIND_CHARSET
        || s.hdr.magic != CF_EXT_MAGIC
        || s.hdr.kind != KIND_CHARSET
    {
        return;
    }
    let src_copy = *s.bitmap.lock().unwrap().as_ref();
    let mut dst_bmp = d.bitmap.lock().unwrap();
    for i in 0..8192 {
        dst_bmp[i] |= src_copy[i];
    }
}

pub extern "C" fn cf_character_set_is_long_char_member(cset: *const c_void, ch: u32) -> bool {
    if !is_valid_ptr(cset) {
        return false;
    }
    let obj = unsafe { &*(crate::bridging::readable(cset as *const c_void) as *const CfCharSetObj) };
    if obj.hdr.magic != CF_EXT_MAGIC || obj.hdr.kind != KIND_CHARSET {
        return false;
    }
    get_bmp_bit(&obj.bitmap.lock().unwrap(), ch)
}

pub extern "C" fn cf_character_set_create_bitmap_rep(
    alloc: *const c_void,
    cset: *const c_void,
) -> *mut c_void {
    if is_valid_ptr(cset) {
        let obj = unsafe { &*(crate::bridging::readable(cset as *const c_void) as *const CfCharSetObj) };
        if obj.hdr.magic == CF_EXT_MAGIC && obj.hdr.kind == KIND_CHARSET {
            let bmp = obj.bitmap.lock().unwrap();
            return cf_data_create(alloc, bmp.as_ptr(), 8192);
        }
    }
    let zeros = [0u8; 8192];
    cf_data_create(alloc, zeros.as_ptr(), 8192)
}

// --- Collections, Allocator, Error, Bundle, UUID, String, Locale, Prefs, Plist ---

pub extern "C" fn cf_array_create_copy(_alloc: *const c_void, arr: *const c_void) -> *mut c_void {
    let out = cf_array_create_mutable(
        std::ptr::null(),
        0,
        &K_CF_TYPE_ARRAY_CALLBACKS as *const CfArrayCallBacks as *const c_void,
    );
    if is_valid_ptr(arr) {
        let a = unsafe { &*(crate::bridging::readable(arr as *const c_void) as *const CfArrayObj) };
        if a.hdr.magic == CF_EXT_MAGIC && a.hdr.kind == KIND_ARRAY {
            let items = a.items.lock().unwrap().clone();
            for v in items {
                cf_array_append_value(out, v as *const c_void);
            }
        }
    }
    out
}

pub extern "C" fn cf_array_contains_value(
    arr: *const c_void,
    range: CfRange,
    value: *const c_void,
) -> bool {
    if !is_valid_ptr(arr) || range.location < 0 || range.length <= 0 {
        return false;
    }
    let a = unsafe { &*(crate::bridging::readable(arr as *const c_void) as *const CfArrayObj) };
    if a.hdr.magic != CF_EXT_MAGIC || a.hdr.kind != KIND_ARRAY {
        return false;
    }
    let slice: Vec<usize> = {
        let items = a.items.lock().unwrap();
        let start = (range.location as usize).min(items.len());
        let end = start.saturating_add(range.length as usize).min(items.len());
        items[start..end].to_vec()
    };
    slice.into_iter().any(|item| cf_equal(item as *const c_void, value))
}

pub extern "C" fn cf_dict_create_mutable_copy(
    _alloc: *const c_void,
    capacity: isize,
    dict: *const c_void,
) -> *mut c_void {
    let out = cf_dict_create_mutable(
        std::ptr::null(),
        capacity,
        k_cf_type_dict_key_callbacks_ptr(),
        &K_CF_TYPE_DICT_VALUE_CALLBACKS as *const CfDictionaryValueCallBacks as *const c_void,
    );
    if is_valid_ptr(dict) {
        let d = unsafe { &*(crate::bridging::readable(dict as *const c_void) as *const CfDictObj) };
        if d.hdr.magic == CF_EXT_MAGIC && d.hdr.kind == KIND_DICT {
            let entries: Vec<(usize, usize)> = d.entries.lock().unwrap().values().copied().collect();
            for (k, v) in entries {
                cf_dict_set_value(out, k as *const c_void, v as *const c_void);
            }
        }
    }
    out
}

pub extern "C" fn cf_dict_create_copy(alloc: *const c_void, dict: *const c_void) -> *mut c_void {
    cf_dict_create_mutable_copy(alloc, 0, dict)
}

pub extern "C" fn cf_error_copy_user_info(err: *const c_void) -> *mut c_void {
    if let Some(info) = crate::bridging::ask(err, "userInfo", &[]).filter(|&i| i != 0) {
        return crate::sysctl::cf_retain(info as *mut c_void);
    }
    let dict = cf_dict_create_mutable(
        std::ptr::null(),
        1,
        k_cf_type_dict_key_callbacks_ptr(),
        &K_CF_TYPE_DICT_VALUE_CALLBACKS as *const CfDictionaryValueCallBacks as *const c_void,
    );
    if is_valid_ptr(err) {
        let e = unsafe { &*(crate::bridging::readable(err as *const c_void) as *const CfErrorObj) };
        if e.hdr.magic == CF_EXT_MAGIC && e.hdr.kind == KIND_ERROR {
            let desc = new_cf_string_from_str(&e.description);
            cf_dict_set_value(dict, K_CF_ERROR_DESCRIPTION_KEY.0, desc as *const c_void);
        }
    }
    dict
}

/// Finds a function or constant as `dlsym` does for programs.
type Finder = fn(&str) -> usize;
static FINDER: OnceLock<Finder> = OnceLock::new();
pub fn set_symbol_finder(f: Finder) {
    let _ = FINDER.set(f);
}
pub extern "C" fn cf_bundle_get_function_pointer_for_name(_bundle: *const c_void, name: *const c_void) -> *mut c_void {
    let (Some(name), Some(f)) = (cf_string_to_rust(name), FINDER.get()) else { return std::ptr::null_mut() };
    f(&name) as *mut c_void
}
/// Several at once; what is not there is null.
pub extern "C" fn cf_bundle_get_function_pointers_for_names(bundle: *const c_void, names: *const c_void, out: *mut *mut c_void) {
    use crate::cf::{cf_array_get_count, cf_array_get_value_at_index};
    for i in 0..cf_array_get_count(names) {
        // SAFETY: a list of the caller's, as long as the names are.
        unsafe { *out.add(i as usize) = cf_bundle_get_function_pointer_for_name(bundle, cf_array_get_value_at_index(names, i)) };
    }
}

pub extern "C" fn cf_bundle_get_package_info(
    _bundle: *const c_void,
    package_type: *mut u32,
    package_creator: *mut u32,
) {
    if !package_type.is_null() {
        unsafe { *package_type = 0x4150_504c; } // 'APPL'
    }
    if !package_creator.is_null() {
        unsafe { *package_creator = 0x3f3f_3f3f; } // '????'
    }
}

pub extern "C" fn cf_string_create_with_bytes_nocopy(
    alloc: *const c_void,
    bytes: *const u8,
    num_bytes: isize,
    enc: u32,
    is_ext: bool,
    dealloc: *const c_void,
) -> *mut c_void {
    let s = cf_string_create_with_bytes(alloc, bytes, num_bytes, enc, is_ext);
    if !s.is_null() {
        crate::cf_extra::cf_allocator_deallocate(dealloc, bytes as *mut c_void);
    }
    s
}

pub extern "C" fn cf_string_create_with_cstr_nocopy(
    alloc: *const c_void,
    cstr: *const c_char,
    enc: u32,
    dealloc: *const c_void,
) -> *mut c_void {
    let s = cf_string_create_with_cstr(alloc, cstr, enc);
    if !s.is_null() {
        crate::cf_extra::cf_allocator_deallocate(dealloc, cstr as *mut c_void);
    }
    s
}

pub extern "C" fn cf_string_get_char_at_index(s: *const c_void, idx: isize) -> u16 {
    if idx < 0 {
        return 0;
    }
    let Some(txt) = cf_string_to_rust(s) else { return 0; };
    txt.encode_utf16().nth(idx as usize).unwrap_or(0)
}

pub extern "C" fn cf_string_find_with_options(
    s: *const c_void,
    to_find: *const c_void,
    range: CfRange,
    opts: usize,
    result: *mut CfRange,
) -> bool {
    if range.location < 0 || range.length < 0 {
        return false;
    }
    let Some(hay) = cf_string_to_rust(s) else { return false; };
    let Some(needle) = cf_string_to_rust(to_find) else { return false; };
    let hay_u16: Vec<u16> = hay.encode_utf16().collect();
    let start = (range.location as usize).min(hay_u16.len());
    let len = (range.length as usize).min(hay_u16.len().saturating_sub(start));
    let sub = String::from_utf16_lossy(&hay_u16[start..start + len]);
    let case_insensitive = (opts & 1) != 0;
    let backwards = (opts & 4) != 0;
    let byte_idx = if case_insensitive {
        let sl = sub.to_ascii_lowercase();
        let nl = needle.to_ascii_lowercase();
        if backwards { sl.rfind(&nl) } else { sl.find(&nl) }
    } else if backwards {
        sub.rfind(&needle)
    } else {
        sub.find(&needle)
    };
    if let Some(bi) = byte_idx {
        let u16_off = sub[..bi].encode_utf16().count();
        let u16_len = needle.encode_utf16().count();
        if !result.is_null() {
            unsafe {
                *result = CfRange {
                    location: (start + u16_off) as isize,
                    length: u16_len as isize,
                };
            }
        }
        true
    } else {
        false
    }
}

pub extern "C" fn cf_string_create_array_with_find_results(
    _alloc: *const c_void,
    s: *const c_void,
    to_find: *const c_void,
    range: CfRange,
    opts: usize,
) -> *mut c_void {
    let mut r = CfRange { location: 0, length: 0 };
    if !cf_string_find_with_options(s, to_find, range, opts, &mut r) {
        return std::ptr::null_mut();
    }
    let arr = cf_array_create_mutable(std::ptr::null(), 1, std::ptr::null());
    let boxed = Box::into_raw(Box::new(r)) as *const c_void;
    cf_array_append_value(arr, boxed);
    arr
}

pub extern "C" fn cf_string_is_hyphenation_available(_locale: *const c_void) -> bool {
    false
}

pub extern "C" fn cf_string_get_hyphenation_location(
    _s: *const c_void,
    _idx: isize,
    _limit_range: CfRange,
    _opts: usize,
    _locale: *const c_void,
    _ch: *mut u32,
) -> isize {
    -1
}

pub extern "C" fn cf_string_get_range_of_cluster(
    _s: *const c_void,
    idx: isize,
    _cluster_type: isize,
) -> CfRange {
    CfRange { location: idx.max(0), length: 1 }
}

#[allow(clippy::too_many_arguments)]
pub extern "C" fn cf_uuid_get_constant_uuid_with_bytes(
    _alloc: *const c_void,
    b0: u8, b1: u8, b2: u8, b3: u8,
    b4: u8, b5: u8, b6: u8, b7: u8,
    b8: u8, b9: u8, b10: u8, b11: u8,
    b12: u8, b13: u8, b14: u8, b15: u8,
) -> *const c_void {
    static CONST_UUIDS: OnceLock<Mutex<HashMap<[u8; 16], usize>>> = OnceLock::new();
    let bytes = [b0, b1, b2, b3, b4, b5, b6, b7, b8, b9, b10, b11, b12, b13, b14, b15];
    let mut map = CONST_UUIDS.get_or_init(|| Mutex::new(HashMap::new())).lock().unwrap();
    if let Some(&ptr) = map.get(&bytes) {
        return ptr as *const c_void;
    }
    let ptr = Box::into_raw(Box::new(CfUuidObj {
        hdr: CfExtHeader {
            magic: CF_EXT_MAGIC, mutable: 0,
            kind: KIND_UUID,
            refcount: AtomicUsize::new(STATIC_REFCOUNT),
        },
        bytes,
    })) as usize;
    map.insert(bytes, ptr);
    ptr as *const c_void
}

pub extern "C" fn cf_null_get_type_id() -> usize {
    CF_TYPE_ID_NULL
}

pub extern "C" fn cf_copy_type_id_description(type_id: usize) -> *mut c_void {
    let name = match type_id {
        7 => "CFString",
        17 => "CFSet",
        18 => "CFDictionary",
        19 => "CFArray",
        20 => "CFData",
        21 => "CFBoolean",
        22 => "CFNumber",
        29 => "CFURL",
        33 => "CFError",
        CF_TYPE_ID_CF_FD => "CFFileDescriptor",
        CF_TYPE_ID_DATE => "CFDate",
        CF_TYPE_ID_CHARSET => "CFCharacterSet",
        CF_TYPE_ID_NULL => "CFNull",
        _ => "CFType",
    };
    new_cf_string_from_str(name)
}

pub extern "C" fn cf_preferences_app_value_is_forced(
    _key: *const c_void,
    _app_id: *const c_void,
) -> bool {
    false
}

pub extern "C" fn cf_preferences_get_app_integer_value(
    key: *const c_void,
    app_id: *const c_void,
    key_exists_and_valid: *mut bool,
) -> isize {
    let val = cf_preferences_copy_app_value(key, app_id);
    if !val.is_null() && cf_get_type_id(val) == CF_TYPE_ID_NUMBER {
        let mut out = 0i64;
        if cf_number_get_value(val, 4, &mut out as *mut i64 as *mut c_void) {
            if !key_exists_and_valid.is_null() {
                unsafe { *key_exists_and_valid = true; }
            }
            return out as isize;
        }
    }
    if !key_exists_and_valid.is_null() {
        unsafe { *key_exists_and_valid = false; }
    }
    0
}

pub extern "C" fn cf_property_list_create_with_data(
    _alloc: *const c_void,
    data: *const c_void,
    _options: usize,
    format_out: *mut isize,
    error_out: *mut *mut c_void,
) -> *mut c_void {
    if !error_out.is_null() {
        unsafe { *error_out = std::ptr::null_mut(); }
    }
    let ptr = cf_data_get_byte_ptr(data);
    let len = cf_data_get_length(data);
    if ptr.is_null() || len <= 0 {
        return std::ptr::null_mut();
    }
    let bytes = unsafe { std::slice::from_raw_parts(ptr, len as usize) };
    if let Ok(xml) = std::str::from_utf8(bytes) {
        if xml.contains("<dict>") {
            if !format_out.is_null() {
                unsafe { *format_out = 100; } // kCFPropertyListXMLFormat_v1_0
            }
            return parse_xml_plist_dict(xml);
        }
    }
    std::ptr::null_mut()
}

// --- CoreFoundation & CFNetwork Data Constants ---

pub static K_CF_ABSOLUTE_TIME_INTERVAL_SINCE_1970: f64 = 978_307_200.0;

static STR_ERR_DESC_KEY: CfConstString = make_const_cfstring(b"NSDescription\0");
static STR_BUNDLE_EXEC_KEY: CfConstString = make_const_cfstring(b"CFBundleExecutable\0");
static STR_PREFS_ANY_USER: CfConstString = make_const_cfstring(b"kCFPreferencesAnyUser\0");
static STR_PREFS_CUR_APP: CfConstString = make_const_cfstring(b"kCFPreferencesCurrentApplication\0");
static STR_URL_LOC_NAME: CfConstString = make_const_cfstring(b"NSURLLocalizedNameKey\0");

static STR_PROXY_TYPE_KEY: CfConstString = make_const_cfstring(b"kCFProxyTypeKey\0");
static STR_PROXY_TYPE_NONE: CfConstString = make_const_cfstring(b"kCFProxyTypeNone\0");
static STR_PROXY_TYPE_HTTP: CfConstString = make_const_cfstring(b"kCFProxyTypeHTTP\0");
static STR_PROXY_TYPE_HTTPS: CfConstString = make_const_cfstring(b"kCFProxyTypeHTTPS\0");
static STR_PROXY_TYPE_SOCKS: CfConstString = make_const_cfstring(b"kCFProxyTypeSOCKS\0");
static STR_PROXY_TYPE_PAC_URL: CfConstString = make_const_cfstring(b"kCFProxyTypeAutoConfigurationURL\0");
static STR_PROXY_TYPE_PAC_JS: CfConstString = make_const_cfstring(b"kCFProxyTypeAutoConfigurationJavaScript\0");
static STR_PROXY_HOST_KEY: CfConstString = make_const_cfstring(b"kCFProxyHostNameKey\0");
static STR_PROXY_PORT_KEY: CfConstString = make_const_cfstring(b"kCFProxyPortNumberKey\0");

pub static K_CF_ERROR_DESCRIPTION_KEY: SyncConstPtr = SyncConstPtr(&STR_ERR_DESC_KEY as *const _ as *const c_void);
pub static K_CF_BUNDLE_EXECUTABLE_KEY: SyncConstPtr = SyncConstPtr(&STR_BUNDLE_EXEC_KEY as *const _ as *const c_void);
pub static K_CF_PREFS_ANY_USER: SyncConstPtr = SyncConstPtr(&STR_PREFS_ANY_USER as *const _ as *const c_void);
pub static K_CF_PREFS_CUR_APP: SyncConstPtr = SyncConstPtr(&STR_PREFS_CUR_APP as *const _ as *const c_void);
pub static K_CF_URL_LOC_NAME: SyncConstPtr = SyncConstPtr(&STR_URL_LOC_NAME as *const _ as *const c_void);

pub static K_CF_PROXY_TYPE_KEY: SyncConstPtr = SyncConstPtr(&STR_PROXY_TYPE_KEY as *const _ as *const c_void);
pub static K_CF_PROXY_TYPE_NONE: SyncConstPtr = SyncConstPtr(&STR_PROXY_TYPE_NONE as *const _ as *const c_void);
pub static K_CF_PROXY_TYPE_HTTP: SyncConstPtr = SyncConstPtr(&STR_PROXY_TYPE_HTTP as *const _ as *const c_void);
pub static K_CF_PROXY_TYPE_HTTPS: SyncConstPtr = SyncConstPtr(&STR_PROXY_TYPE_HTTPS as *const _ as *const c_void);
pub static K_CF_PROXY_TYPE_SOCKS: SyncConstPtr = SyncConstPtr(&STR_PROXY_TYPE_SOCKS as *const _ as *const c_void);
pub static K_CF_PROXY_TYPE_PAC_URL: SyncConstPtr = SyncConstPtr(&STR_PROXY_TYPE_PAC_URL as *const _ as *const c_void);
pub static K_CF_PROXY_TYPE_PAC_JS: SyncConstPtr = SyncConstPtr(&STR_PROXY_TYPE_PAC_JS as *const _ as *const c_void);
pub static K_CF_PROXY_HOST_KEY: SyncConstPtr = SyncConstPtr(&STR_PROXY_HOST_KEY as *const _ as *const c_void);
pub static K_CF_PROXY_PORT_KEY: SyncConstPtr = SyncConstPtr(&STR_PROXY_PORT_KEY as *const _ as *const c_void);

pub fn register_cf_fd_symbols(syms: &mut HashMap<&'static str, usize>) {
    // CFFileDescriptor
    syms.insert("_CFFileDescriptorCreate", cf_file_descriptor_create as *const () as usize);
    syms.insert("_CFFileDescriptorGetNativeDescriptor", cf_file_descriptor_get_native_descriptor as *const () as usize);
    syms.insert("_CFFileDescriptorGetContext", cf_file_descriptor_get_context as *const () as usize);
    syms.insert("_CFFileDescriptorEnableCallBacks", cf_file_descriptor_enable_callbacks as *const () as usize);
    syms.insert("_CFFileDescriptorDisableCallBacks", cf_file_descriptor_disable_callbacks as *const () as usize);
    syms.insert("_CFFileDescriptorInvalidate", cf_file_descriptor_invalidate as *const () as usize);
    syms.insert("_CFFileDescriptorIsValid", cf_file_descriptor_is_valid as *const () as usize);
    syms.insert("_CFFileDescriptorCreateRunLoopSource", cf_file_descriptor_create_run_loop_source as *const () as usize);
    syms.insert("_CFFileDescriptorGetTypeID", cf_file_descriptor_get_type_id as *const () as usize);

    // CFDate
    syms.insert("_CFDateCreate", cf_date_create as *const () as usize);
    syms.insert("_CFDateGetAbsoluteTime", cf_date_get_absolute_time as *const () as usize);
    syms.insert("_CFDateGetTypeID", cf_date_get_type_id as *const () as usize);

    // CFCharacterSet
    syms.insert("_CFCharacterSetCreateMutable", cf_character_set_create_mutable as *const () as usize);
    syms.insert("_CFCharacterSetGetPredefined", cf_character_set_get_predefined as *const () as usize);
    syms.insert("_CFCharacterSetAddCharactersInRange", cf_character_set_add_chars_in_range as *const () as usize);
    syms.insert("_CFCharacterSetAddCharactersInString", cf_character_set_add_chars_in_string as *const () as usize);
    syms.insert("_CFCharacterSetUnion", cf_character_set_union as *const () as usize);
    syms.insert("_CFCharacterSetIsLongCharacterMember", cf_character_set_is_long_char_member as *const () as usize);
    syms.insert("_CFCharacterSetCreateBitmapRepresentation", cf_character_set_create_bitmap_rep as *const () as usize);

    // Allocators, collections, data, error, bundle, string, uuid, locale, prefs, plist
    syms.insert("_kCFAllocatorSystemDefault", (&K_CF_ALLOCATOR_DEFAULT as *const SyncConstPtr) as usize);
    syms.insert("_kCFAllocatorMalloc", (&K_CF_ALLOCATOR_DEFAULT as *const SyncConstPtr) as usize);
    syms.insert("_kCFAllocatorMallocZone", (&K_CF_ALLOCATOR_DEFAULT as *const SyncConstPtr) as usize);
    syms.insert("_CFArrayCreateCopy", cf_array_create_copy as *const () as usize);
    syms.insert("_CFArrayContainsValue", cf_array_contains_value as *const () as usize);
    syms.insert("_CFDictionaryCreateCopy", cf_dict_create_copy as *const () as usize);
    syms.insert("_CFDictionaryCreateMutableCopy", cf_dict_create_mutable_copy as *const () as usize);
    syms.insert("_CFDataAppendBytes", cf_data_append_bytes as *const () as usize);
    syms.insert("_CFErrorCopyUserInfo", cf_error_copy_user_info as *const () as usize);
    syms.insert("_CFBundleGetFunctionPointerForName", cf_bundle_get_function_pointer_for_name as *const () as usize);
    syms.insert("_CFBundleGetDataPointerForName", cf_bundle_get_function_pointer_for_name as *const () as usize);
    syms.insert("_CFBundleGetFunctionPointersForNames", cf_bundle_get_function_pointers_for_names as *const () as usize);
    syms.insert("_CFBundleGetDataPointersForNames", cf_bundle_get_function_pointers_for_names as *const () as usize);
    syms.insert("_CFBundleGetPackageInfo", cf_bundle_get_package_info as *const () as usize);
    syms.insert("_CFStringCreateWithBytesNoCopy", cf_string_create_with_bytes_nocopy as *const () as usize);
    syms.insert("_CFStringCreateWithCStringNoCopy", cf_string_create_with_cstr_nocopy as *const () as usize);
    syms.insert("_CFStringAppend", cf_string_append as *const () as usize);
    syms.insert("_CFStringGetCharacterAtIndex", cf_string_get_char_at_index as *const () as usize);
    syms.insert("_CFStringFindWithOptions", cf_string_find_with_options as *const () as usize);
    syms.insert("_CFStringCreateArrayWithFindResults", cf_string_create_array_with_find_results as *const () as usize);
    syms.insert("_CFStringIsHyphenationAvailableForLocale", cf_string_is_hyphenation_available as *const () as usize);
    syms.insert("_CFStringGetHyphenationLocationBeforeIndex", cf_string_get_hyphenation_location as *const () as usize);
    syms.insert("_CFStringGetRangeOfCharacterClusterAtIndex", cf_string_get_range_of_cluster as *const () as usize);
    syms.insert("_CFUUIDGetConstantUUIDWithBytes", cf_uuid_get_constant_uuid_with_bytes as *const () as usize);
    syms.insert("_CFNullGetTypeID", cf_null_get_type_id as *const () as usize);
    syms.insert("_CFCopyTypeIDDescription", cf_copy_type_id_description as *const () as usize);
    syms.insert("_CFPreferencesAppValueIsForced", cf_preferences_app_value_is_forced as *const () as usize);
    syms.insert("_CFPreferencesGetAppIntegerValue", cf_preferences_get_app_integer_value as *const () as usize);
    syms.insert("_CFPropertyListCreateWithData", cf_property_list_create_with_data as *const () as usize);

    // Constants
    syms.insert("_kCFAbsoluteTimeIntervalSince1970", (&K_CF_ABSOLUTE_TIME_INTERVAL_SINCE_1970 as *const f64) as usize);
    syms.insert("_kCFErrorDescriptionKey", (&K_CF_ERROR_DESCRIPTION_KEY as *const SyncConstPtr) as usize);
    syms.insert("_kCFBundleExecutableKey", (&K_CF_BUNDLE_EXECUTABLE_KEY as *const SyncConstPtr) as usize);
    syms.insert("_kCFPreferencesAnyUser", (&K_CF_PREFS_ANY_USER as *const SyncConstPtr) as usize);
    syms.insert("_kCFPreferencesCurrentApplication", (&K_CF_PREFS_CUR_APP as *const SyncConstPtr) as usize);
    syms.insert("_kCFURLLocalizedNameKey", (&K_CF_URL_LOC_NAME as *const SyncConstPtr) as usize);
    syms.insert("_kCFProxyTypeKey", (&K_CF_PROXY_TYPE_KEY as *const SyncConstPtr) as usize);
    syms.insert("_kCFProxyTypeNone", (&K_CF_PROXY_TYPE_NONE as *const SyncConstPtr) as usize);
    syms.insert("_kCFProxyTypeHTTP", (&K_CF_PROXY_TYPE_HTTP as *const SyncConstPtr) as usize);
    syms.insert("_kCFProxyTypeHTTPS", (&K_CF_PROXY_TYPE_HTTPS as *const SyncConstPtr) as usize);
    syms.insert("_kCFProxyTypeSOCKS", (&K_CF_PROXY_TYPE_SOCKS as *const SyncConstPtr) as usize);
    syms.insert("_kCFProxyTypeAutoConfigurationURL", (&K_CF_PROXY_TYPE_PAC_URL as *const SyncConstPtr) as usize);
    syms.insert("_kCFProxyTypeAutoConfigurationJavaScript", (&K_CF_PROXY_TYPE_PAC_JS as *const SyncConstPtr) as usize);
    syms.insert("_kCFProxyHostNameKey", (&K_CF_PROXY_HOST_KEY as *const SyncConstPtr) as usize);
    syms.insert("_kCFProxyPortNumberKey", (&K_CF_PROXY_PORT_KEY as *const SyncConstPtr) as usize);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sysctl::cf_release;

    extern "C" {
        fn pipe(fds: *mut c_int) -> c_int;
        fn write(fd: c_int, buf: *const c_void, count: usize) -> isize;
    }

    #[test]
    fn cf_file_descriptor_delivers_real_pipe_read_callback_via_runloop() {
        let mut fds = [-1 as c_int; 2];
        assert_eq!(unsafe { pipe(fds.as_mut_ptr()) }, 0);
        let (rfd, wfd) = (fds[0], fds[1]);

        let fired = AtomicUsize::new(0);
        extern "C" fn on_fd_ready(_f: *mut c_void, cb_types: usize, info: *mut c_void) {
            let cell = unsafe { &*(info as *const AtomicUsize) };
            cell.fetch_or(cb_types, Ordering::SeqCst);
        }
        let ctx = CfFileDescriptorContext {
            version: 0,
            info: &fired as *const AtomicUsize as *mut c_void,
            retain: std::ptr::null(),
            release: std::ptr::null(),
            copy_description: std::ptr::null(),
        };
        let cffd = cf_file_descriptor_create(std::ptr::null(), rfd, true, Some(on_fd_ready), &ctx);
        assert!(!cffd.is_null());
        assert_eq!(cf_get_type_id(cffd), cf_file_descriptor_get_type_id());
        assert_eq!(cf_file_descriptor_get_native_descriptor(cffd), rfd);
        assert!(cf_file_descriptor_is_valid(cffd));

        let mut got_ctx = CfFileDescriptorContext::default();
        cf_file_descriptor_get_context(cffd, &mut got_ctx);
        assert_eq!(got_ctx.info, ctx.info);

        let rls = cf_file_descriptor_create_run_loop_source(std::ptr::null(), cffd, 0);
        assert!(!rls.is_null());
        let rl = crate::runloop::cf_runloop_get_current();
        crate::runloop::cf_runloop_add_source(rl, rls, crate::cf_extra::K_CF_RUNLOOP_DEFAULT_MODE.0);
        cf_file_descriptor_enable_callbacks(cffd, K_CF_FILE_DESCRIPTOR_READ_CALLBACK);

        // Write a byte to the pipe and run the CFRunLoop once
        let byte = b'X';
        assert_eq!(unsafe { write(wfd, &byte as *const u8 as *const c_void, 1) }, 1);
        let rc = crate::runloop::cf_runloop_run_in_mode(crate::cf_extra::K_CF_RUNLOOP_DEFAULT_MODE.0, 0.25, true);
        assert_eq!(rc, 4); // kCFRunLoopRunHandledSource
        assert_eq!(fired.load(Ordering::SeqCst), K_CF_FILE_DESCRIPTOR_READ_CALLBACK);

        // One-shot semantics: callback stays disabled until re-enabled
        fired.store(0, Ordering::SeqCst);
        assert!(!crate::runloop::cf_runloop_pump_once(rl));
        assert_eq!(fired.load(Ordering::SeqCst), 0);

        // Disable, remove, invalidate (closes rfd automatically)
        cf_file_descriptor_disable_callbacks(cffd, K_CF_FILE_DESCRIPTOR_READ_CALLBACK);
        crate::runloop::cf_runloop_remove_source(rl, rls, crate::cf_extra::K_CF_RUNLOOP_DEFAULT_MODE.0);
        cf_file_descriptor_invalidate(cffd);
        assert!(!cf_file_descriptor_is_valid(cffd));
        assert_eq!(cf_file_descriptor_get_native_descriptor(cffd), -1);
        cf_release(cffd);
        unsafe { close(wfd); }
    }

    #[test]
    fn webview2_cf_helpers_and_all_symbols_work() {
        // CFDate
        let dt = cf_date_create(std::ptr::null(), 12345.5);
        assert_eq!(cf_get_type_id(dt), cf_date_get_type_id());
        assert!((cf_date_get_absolute_time(dt) - 12345.5).abs() < 1e-9);
        cf_release(dt);

        // CFDataAppendBytes
        let md = crate::sysctl::cf_data_create_mutable(std::ptr::null(), 4);
        cf_data_append_bytes(md, b"Edge".as_ptr(), 4);
        cf_data_append_bytes(md, b"WV2".as_ptr(), 3);
        assert_eq!(cf_data_get_length(md), 7);
        cf_release(md);

        // CFStringFindWithOptions & CFStringGetCharacterAtIndex
        let hay = new_cf_string_from_str("Hello EdgeWebView2");
        let needle = new_cf_string_from_str("edge");
        let mut found = CfRange { location: -1, length: 0 };
        assert!(cf_string_find_with_options(hay, needle, CfRange { location: 0, length: 18 }, 1, &mut found));
        assert_eq!((found.location, found.length), (6, 4));
        assert_eq!(cf_string_get_char_at_index(hay, 6), b'E' as u16);
        cf_release(hay);
        cf_release(needle);

        // CFCharacterSet + bitmap representation
        let cs = cf_character_set_create_mutable(std::ptr::null());
        cf_character_set_add_chars_in_range(cs, CfRange { location: b'A' as isize, length: 3 });
        assert!(cf_character_set_is_long_char_member(cs, b'B' as u32));
        assert!(!cf_character_set_is_long_char_member(cs, b'Z' as u32));
        let bmp = cf_character_set_create_bitmap_rep(std::ptr::null(), cs);
        assert_eq!(cf_data_get_length(bmp), 8192);
        cf_release(bmp);
        cf_release(cs);

        // CFUUIDGetConstantUUIDWithBytes returns stable pointer
        let u1 = cf_uuid_get_constant_uuid_with_bytes(std::ptr::null(), 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16);
        let u2 = cf_uuid_get_constant_uuid_with_bytes(std::ptr::null(), 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16);
        assert_eq!(u1, u2);

        // Verify all 29+ WebView2 & Edge Framework CF symbols are registered
        let mut syms = HashMap::new();
        crate::register_symbols(&mut syms);
        let required = [
            "_CFFileDescriptorCreate",
            "_CFFileDescriptorGetNativeDescriptor",
            "_CFFileDescriptorGetContext",
            "_CFFileDescriptorEnableCallBacks",
            "_CFFileDescriptorDisableCallBacks",
            "_CFFileDescriptorInvalidate",
            "_CFFileDescriptorIsValid",
            "_CFFileDescriptorCreateRunLoopSource",
            "_CFFileDescriptorGetTypeID",
            "_CFArrayCreateCopy",
            "_CFArrayContainsValue",
            "_CFBundleGetPackageInfo",
            "_CFCharacterSetCreateBitmapRepresentation",
            "_CFCharacterSetCreateMutable",
            "_CFCharacterSetGetPredefined",
            "_CFDataAppendBytes",
            "_CFDateGetAbsoluteTime",
            "_CFDateGetTypeID",
            "_CFDictionaryCreateCopy",
            "_CFDictionaryCreateMutableCopy",
            "_CFErrorCopyUserInfo",
            "_CFRunLoopTimerSetTolerance",
            "_CFStringCreateWithBytesNoCopy",
            "_CFStringFindWithOptions",
            "_CFStringGetCharacterAtIndex",
            "_CFUUIDGetConstantUUIDWithBytes",
            "_kCFAbsoluteTimeIntervalSince1970",
            "_kCFAllocatorSystemDefault",
            "_kCFErrorDescriptionKey",
            "_kCFProxyHostNameKey",
            "_kCFProxyPortNumberKey",
            "_kCFProxyTypeHTTP",
            "_kCFProxyTypeHTTPS",
            "_kCFProxyTypeKey",
            "_kCFProxyTypeNone",
            "_kCFProxyTypeSOCKS",
        ];
        for name in required {
            assert_ne!(syms.get(name).copied().unwrap_or(0), 0, "missing CF symbol: {name}");
        }
    }
}
