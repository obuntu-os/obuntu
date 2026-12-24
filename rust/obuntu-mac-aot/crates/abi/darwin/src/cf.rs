//! Expanded CoreFoundation ABI (`CFArray`, `CFDictionary`, `CFNumber`, `CFBoolean`, `CFURL`,
//! `CFBundle`, `CFPreferences`, `CFRunLoop` backed by Linux `epoll` + `eventfd`).

use crate::sysctl::is_valid_ptr;
use std::collections::HashMap;
use std::ffi::{c_void, CStr};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};

pub(crate) const CF_EXT_MAGIC: crate::sysctl::CfMagic =
    crate::sysctl::CfMagic((&raw const crate::sysctl::CF_EXT_ISA) as *const c_void);
pub(crate) const STATIC_REFCOUNT: usize = usize::MAX / 2;

#[repr(C)]
pub(crate) struct CfExtHeader {
    pub(crate) magic: crate::sysctl::CfMagic,
    pub(crate) kind: u32,
    pub(crate) mutable: u32,
    pub(crate) refcount: AtomicUsize,
}

pub(crate) const KIND_ARRAY: u32 = 1;
pub(crate) const KIND_DICT: u32 = 2;
pub(crate) const KIND_NUMBER: u32 = 3;
pub(crate) const KIND_URL: u32 = 4;
pub(crate) const KIND_BUNDLE: u32 = 5;
pub(crate) const KIND_BOOLEAN: u32 = 7;
pub(crate) const KIND_LOCALE: u32 = 8;
pub(crate) const KIND_ERROR: u32 = 9;
pub(crate) const KIND_ALLOCATOR: u32 = 10;
pub(crate) const KIND_TIMEZONE: u32 = 11;
pub(crate) const KIND_UUID: u32 = 12;
pub(crate) const KIND_SET: u32 = 13;
pub(crate) const KIND_MACH_PORT: u32 = 14;
pub(crate) const KIND_AX_ELEMENT: u32 = 17;
pub(crate) const KIND_AX_OBSERVER: u32 = 18;
pub(crate) const KIND_AX_VALUE: u32 = 19;
pub(crate) const KIND_SC_PREFS: u32 = 20;
pub(crate) const KIND_SC_INTERFACE: u32 = 21;
pub(crate) const KIND_SC_SERVICE: u32 = 22;
pub(crate) const KIND_SC_REACHABILITY: u32 = 23;
pub(crate) const KIND_SC_DYNAMIC_STORE: u32 = 24;
pub(crate) const KIND_SC_CONNECTION: u32 = 25;
pub(crate) const KIND_CF_FD: u32 = 26;
pub(crate) const KIND_DATE: u32 = 27;
pub(crate) const KIND_CHARSET: u32 = 28;
pub(crate) const KIND_URL_ENUM: u32 = 29;

#[derive(Clone, Copy, Default)]
pub(crate) struct CfCallbacks {
    pub(crate) retain: Option<extern "C" fn(*const c_void, *const c_void) -> *const c_void>,
    pub(crate) release: Option<extern "C" fn(*const c_void, *const c_void)>,
}

impl CfCallbacks {
    pub(crate) fn from_ptr(cb_ptr: *const c_void) -> Self {
        if !is_valid_ptr(cb_ptr) {
            return Self::default();
        }
        // On 64-bit macOS, CFArrayCallBacks, CFDictionaryKeyCallBacks,
        // CFDictionaryValueCallBacks, and CFSetCallBacks all start with:
        // { version: isize (+0), retain: fn (+8), release: fn (+16) }.
        let retain = unsafe { *((cb_ptr as *const usize).add(1)) };
        let release = unsafe { *((cb_ptr as *const usize).add(2)) };
        Self {
            retain: if retain > 0x1000 { Some(unsafe { std::mem::transmute(retain) }) } else { None },
            release: if release > 0x1000 { Some(unsafe { std::mem::transmute(release) }) } else { None },
        }
    }

    #[inline]
    pub(crate) fn retain(&self, val: *const c_void) -> *const c_void {
        if let Some(f) = self.retain {
            f(std::ptr::null(), val)
        } else {
            val
        }
    }

    #[inline]
    pub(crate) fn release(&self, val: *const c_void) {
        if let Some(f) = self.release {
            f(std::ptr::null(), val);
        }
    }
}

#[repr(C)]
pub(crate) struct CfArrayObj {
    pub(crate) hdr: CfExtHeader,
    pub(crate) cb: CfCallbacks,
    pub(crate) items: Mutex<Vec<usize>>,
}

impl Drop for CfArrayObj {
    fn drop(&mut self) {
        let items = std::mem::take(self.items.get_mut().unwrap_or_else(|e| e.into_inner()));
        for v in items {
            self.cb.release(v as *const c_void);
        }
    }
}

#[derive(Clone, PartialEq, Eq, Hash)]
pub(crate) enum DictKey {
    Str(String),
    Int(i64),
    FloatBits(u64),
    Bool(bool),
    Url(String),
    Raw(usize),
}

#[repr(C)]
pub(crate) struct CfDictObj {
    pub(crate) hdr: CfExtHeader,
    pub(crate) use_cf_eq: bool,
    pub(crate) key_cb: CfCallbacks,
    pub(crate) val_cb: CfCallbacks,
    pub(crate) entries: Mutex<HashMap<DictKey, (usize, usize)>>,
}

impl Drop for CfDictObj {
    fn drop(&mut self) {
        let entries = std::mem::take(self.entries.get_mut().unwrap_or_else(|e| e.into_inner()));
        for (_, (k, v)) in entries {
            self.val_cb.release(v as *const c_void);
            self.key_cb.release(k as *const c_void);
        }
    }
}

#[repr(C)]
pub(crate) struct CfSetObj {
    pub(crate) hdr: CfExtHeader,
    pub(crate) use_cf_eq: bool,
    pub(crate) cb: CfCallbacks,
    pub(crate) entries: Mutex<HashMap<DictKey, usize>>,
}

impl Drop for CfSetObj {
    fn drop(&mut self) {
        let entries = std::mem::take(self.entries.get_mut().unwrap_or_else(|e| e.into_inner()));
        for (_, v) in entries {
            self.cb.release(v as *const c_void);
        }
    }
}

#[repr(C)]
pub(crate) struct CfNumberObj {
    pub(crate) hdr: CfExtHeader,
    pub(crate) int_val: i64,
    pub(crate) float_val: f64,
    pub(crate) is_float: bool,
}

#[repr(C)]
pub(crate) struct CfUrlObj {
    pub(crate) hdr: CfExtHeader,
    pub(crate) url: String,
}

#[repr(C)]
pub(crate) struct CfBundleObj {
    pub(crate) hdr: CfExtHeader,
    pub(crate) path: String,
}

#[repr(C)]
pub(crate) struct CfBooleanObj {
    pub(crate) hdr: CfExtHeader,
    pub(crate) value: bool,
}

#[repr(C)]
pub(crate) struct CfLocaleObj {
    pub(crate) hdr: CfExtHeader,
    pub(crate) identifier: String,
}

#[repr(C)]
pub(crate) struct CfErrorObj {
    pub(crate) hdr: CfExtHeader,
    pub(crate) domain: String,
    pub(crate) domain_cf: *mut c_void,
    pub(crate) code: isize,
    pub(crate) description: String,
}

impl Drop for CfErrorObj {
    fn drop(&mut self) {
        if !self.domain_cf.is_null() {
            crate::sysctl::cf_release(self.domain_cf);
        }
    }
}

#[repr(C)]
pub(crate) struct CfUuidObj {
    pub(crate) hdr: CfExtHeader,
    pub(crate) bytes: [u8; 16],
}

#[repr(C)]
pub(crate) struct CfAllocatorObj {
    pub(crate) hdr: CfExtHeader,
    pub(crate) is_null_allocator: bool,
    /// What an app's own has: its functions, and what they are given.
    pub(crate) context: Option<[usize; 9]>,
}

#[repr(C)]
pub(crate) struct CfUrlEnumObj {
    pub(crate) hdr: CfExtHeader,
    pub(crate) paths: Mutex<(Vec<String>, usize)>,
}

/// Wrapper making static `*const c_void` pointer slots `Sync` for CoreFoundation global constants.
#[repr(transparent)]
pub struct SyncConstPtr(pub *const c_void);
unsafe impl Sync for SyncConstPtr {}

/// Backwards-compatible legacy sentinels retained alongside the full `CfBooleanObj` singletons.
pub static CF_BOOLEAN_TRUE: u64 = 0x4346_5452_5545_0001;
pub static CF_BOOLEAN_FALSE: u64 = 0x4346_4641_4c53_0000;

pub(crate) static CF_BOOLEAN_TRUE_OBJ: CfBooleanObj = CfBooleanObj {
    hdr: CfExtHeader {
        magic: CF_EXT_MAGIC, mutable: 0,
        kind: KIND_BOOLEAN,
        refcount: AtomicUsize::new(STATIC_REFCOUNT),
    },
    value: true,
};

pub(crate) static CF_BOOLEAN_FALSE_OBJ: CfBooleanObj = CfBooleanObj {
    hdr: CfExtHeader {
        magic: CF_EXT_MAGIC, mutable: 0,
        kind: KIND_BOOLEAN,
        refcount: AtomicUsize::new(STATIC_REFCOUNT),
    },
    value: false,
};

/// `kCFBooleanTrue` or `kCFBooleanFalse`.
pub fn cf_boolean(value: bool) -> *const c_void {
    (if value { &CF_BOOLEAN_TRUE_OBJ } else { &CF_BOOLEAN_FALSE_OBJ }) as *const CfBooleanObj as *const c_void
}

/// Global `const CFBooleanRef kCFBooleanTrue` / `kCFBooleanFalse` pointer slots.
pub static K_CF_BOOLEAN_TRUE: SyncConstPtr =
    SyncConstPtr(&CF_BOOLEAN_TRUE_OBJ as *const CfBooleanObj as *const c_void);
pub static K_CF_BOOLEAN_FALSE: SyncConstPtr =
    SyncConstPtr(&CF_BOOLEAN_FALSE_OBJ as *const CfBooleanObj as *const c_void);

pub(crate) fn dict_key_for(use_cf_eq: bool, key: *const c_void) -> DictKey {
    if !use_cf_eq || !is_valid_ptr(key) {
        return DictKey::Raw(key as usize);
    }
    let (given, key) = (key, crate::bridging::readable(key));
    if let Some(s) = crate::cf_extra::cf_string_to_rust(key) {
        return DictKey::Str(s);
    }
    if key == (&CF_BOOLEAN_TRUE as *const u64 as *const c_void)
        || key == (&CF_BOOLEAN_TRUE_OBJ as *const CfBooleanObj as *const c_void)
    {
        return DictKey::Bool(true);
    }
    if key == (&CF_BOOLEAN_FALSE as *const u64 as *const c_void)
        || key == (&CF_BOOLEAN_FALSE_OBJ as *const CfBooleanObj as *const c_void)
    {
        return DictKey::Bool(false);
    }
    let magic = unsafe { *(key as *const crate::sysctl::CfMagic) };
    if magic == CF_EXT_MAGIC {
        let hdr = unsafe { &*(key as *const CfExtHeader) };
        match hdr.kind {
            KIND_NUMBER => {
                let n = unsafe { &*(crate::bridging::readable(key as *const c_void) as *const CfNumberObj) };
                if n.is_float {
                    return DictKey::FloatBits(n.float_val.to_bits());
                }
                return DictKey::Int(n.int_val);
            }
            KIND_URL => {
                let u = unsafe { &*(crate::bridging::readable(key as *const c_void) as *const CfUrlObj) };
                return DictKey::Url(u.url.clone());
            }
            _ => {}
        }
    }
    DictKey::Raw(given as usize)
}

fn should_use_cf_key_eq(kcb: *const c_void) -> bool {
    if kcb.is_null() {
        return false;
    }
    if kcb == crate::cf_extra::k_cf_type_dict_key_callbacks_ptr() {
        return true;
    }
    if is_valid_ptr(kcb) {
        let cb = unsafe { &*(kcb as *const crate::cf_extra::CfDictionaryKeyCallBacks) };
        return cb.equal.is_some();
    }
    false
}

pub(crate) fn ext_retain(cf: *mut c_void) {
    let hdr = unsafe { &*(cf as *const CfExtHeader) };
    let rc = hdr.refcount.load(Ordering::Relaxed);
    if rc < STATIC_REFCOUNT / 2 {
        hdr.refcount.fetch_add(1, Ordering::Relaxed);
    }
}

pub(crate) fn ext_release(cf: *mut c_void) {
    let hdr = unsafe { &*(cf as *const CfExtHeader) };
    let rc = hdr.refcount.load(Ordering::Relaxed);
    if rc >= STATIC_REFCOUNT / 2 {
        return;
    }
    if hdr.refcount.fetch_sub(1, Ordering::Release) == 1 {
        std::sync::atomic::fence(Ordering::Acquire);
        crate::bridging::gone(cf);
        unsafe {
            match hdr.kind {
                KIND_ARRAY => drop(Box::from_raw(cf as *mut CfArrayObj)),
                KIND_DICT => drop(Box::from_raw(cf as *mut CfDictObj)),
                KIND_NUMBER => drop(Box::from_raw(cf as *mut CfNumberObj)),
                KIND_URL => drop(Box::from_raw(cf as *mut CfUrlObj)),
                KIND_BUNDLE => drop(Box::from_raw(cf as *mut CfBundleObj)),
                KIND_ERROR => drop(Box::from_raw(cf as *mut CfErrorObj)),
                KIND_ALLOCATOR => {
                    let a = Box::from_raw(cf as *mut CfAllocatorObj);
                    crate::cf_extra::allocator_gone(&a);
                }
                KIND_UUID => drop(Box::from_raw(cf as *mut CfUuidObj)),
                KIND_SET => drop(Box::from_raw(cf as *mut CfSetObj)),
                KIND_MACH_PORT => drop(Box::from_raw(cf as *mut crate::cf_mach_port::CfMachPortObj)),
                KIND_AX_ELEMENT => drop(Box::from_raw(cf as *mut crate::io_ax::CfAxElementObj)),
                KIND_AX_OBSERVER => drop(Box::from_raw(cf as *mut crate::io_ax::CfAxObserverObj)),
                KIND_AX_VALUE => drop(Box::from_raw(cf as *mut crate::io_ax::CfAxValueObj)),
                KIND_SC_PREFS => drop(Box::from_raw(cf as *mut crate::sysconfig::CfScPrefsObj)),
                KIND_SC_INTERFACE => drop(Box::from_raw(cf as *mut crate::sysconfig::CfScInterfaceObj)),
                KIND_SC_SERVICE => drop(Box::from_raw(cf as *mut crate::sysconfig::CfScServiceObj)),
                KIND_SC_CONNECTION => drop(Box::from_raw(cf as *mut crate::sysconfig::CfScConnectionObj)),
                KIND_CF_FD => drop(Box::from_raw(cf as *mut crate::cf_fd::CfFileDescriptorObj)),
                KIND_DATE => drop(Box::from_raw(cf as *mut crate::cf_fd::CfDateObj)),
                KIND_CHARSET => drop(Box::from_raw(cf as *mut crate::cf_fd::CfCharSetObj)),
                KIND_URL_ENUM => drop(Box::from_raw(cf as *mut CfUrlEnumObj)),
                _ => {}
            }
        }
    }
}

pub(crate) fn ext_get_retain_count(cf: *const c_void) -> isize {
    let hdr = unsafe { &*(cf as *const CfExtHeader) };
    let rc = hdr.refcount.load(Ordering::Relaxed);
    if rc >= STATIC_REFCOUNT / 2 {
        isize::MAX
    } else {
        rc as isize
    }
}

pub extern "C" fn cf_boolean_get_value(b: *const c_void) -> bool {
    let b = crate::bridging::readable(b);
    if b == (&CF_BOOLEAN_TRUE_OBJ as *const CfBooleanObj as *const c_void)
        || b == (&CF_BOOLEAN_TRUE as *const u64 as *const c_void)
    {
        return true;
    }
    if is_valid_ptr(b) {
        let hdr = unsafe { &*(b as *const CfExtHeader) };
        if hdr.magic == CF_EXT_MAGIC && hdr.kind == KIND_BOOLEAN {
            return unsafe { (*(b as *const CfBooleanObj)).value };
        }
    }
    false
}

pub extern "C" fn cf_array_create(
    _alloc: *const c_void,
    values: *const *const c_void,
    count: isize,
    cb_ptr: *const c_void,
) -> *mut c_void {
    let cb = CfCallbacks::from_ptr(cb_ptr);
    let mut items = Vec::with_capacity(count.max(0) as usize);
    if !values.is_null() && count > 0 {
        for i in 0..count as usize {
            let v = unsafe { *values.add(i) };
            let rv = cb.retain(v);
            items.push(rv as usize);
        }
    }
    Box::into_raw(Box::new(CfArrayObj {
        hdr: CfExtHeader { magic: CF_EXT_MAGIC, mutable: 0, kind: KIND_ARRAY, refcount: AtomicUsize::new(1) },
        cb,
        items: Mutex::new(items),
    })) as *mut c_void
}

pub extern "C" fn cf_array_create_mutable(
    _alloc: *const c_void,
    capacity: isize,
    cb_ptr: *const c_void,
) -> *mut c_void {
    let cb = CfCallbacks::from_ptr(cb_ptr);
    let cap = capacity.max(0) as usize;
    crate::bridging::make_mutable(Box::into_raw(Box::new(CfArrayObj {
        hdr: CfExtHeader { magic: CF_EXT_MAGIC, mutable: 0, kind: KIND_ARRAY, refcount: AtomicUsize::new(1) },
        cb,
        items: Mutex::new(Vec::with_capacity(cap)),
    })) as *mut c_void)
}

pub extern "C" fn cf_array_get_count(arr: *const c_void) -> isize {
    if let Some(n) = crate::bridging::ask(arr, "count", &[]) { return n as isize; }
    if !is_valid_ptr(arr) { return 0; }
    let a = unsafe { &*(crate::bridging::readable(arr as *const c_void) as *const CfArrayObj) };
    if a.hdr.magic != CF_EXT_MAGIC || a.hdr.kind != KIND_ARRAY { return 0; }
    a.items.lock().unwrap().len() as isize
}

pub extern "C" fn cf_array_get_value_at_index(arr: *const c_void, idx: isize) -> *const c_void {
    if crate::bridging::type_id(arr) == crate::cf_extra::CF_TYPE_ID_ARRAY {
        let there = idx >= 0 && idx < cf_array_get_count(arr);
        return if there { crate::bridging::ask(arr, "objectAtIndex:", &[idx as usize]).unwrap_or(0) as *const c_void } else { std::ptr::null() };
    }
    if !is_valid_ptr(arr) || idx < 0 { return std::ptr::null(); }
    let a = unsafe { &*(crate::bridging::readable(arr as *const c_void) as *const CfArrayObj) };
    if a.hdr.magic != CF_EXT_MAGIC || a.hdr.kind != KIND_ARRAY { return std::ptr::null(); }
    a.items.lock().unwrap().get(idx as usize).copied().unwrap_or(0) as *const c_void
}

pub extern "C" fn cf_array_append_value(arr: *mut c_void, val: *const c_void) {
    if crate::bridging::told(arr, "addObject:", &[val as usize]) { return; }
    if !is_valid_ptr(arr) { return; }
    let a = unsafe { &*(crate::bridging::readable(arr as *const c_void) as *const CfArrayObj) };
    if a.hdr.magic == CF_EXT_MAGIC && a.hdr.kind == KIND_ARRAY {
        let rv = a.cb.retain(val);
        a.items.lock().unwrap().push(rv as usize);
    }
}

pub extern "C" fn cf_array_set_value_at_index(arr: *mut c_void, idx: isize, val: *const c_void) {
    if let Some(n) = crate::bridging::ask(arr, "count", &[]) {
        let i = idx.max(0) as usize;
        let _ = if i < n { crate::bridging::ask(arr, "replaceObjectAtIndex:withObject:", &[i, val as usize]) } else { crate::bridging::ask(arr, "addObject:", &[val as usize]) };
        return;
    }
    if !is_valid_ptr(arr) || idx < 0 { return; }
    let a = unsafe { &*(crate::bridging::readable(arr as *const c_void) as *const CfArrayObj) };
    if a.hdr.magic != CF_EXT_MAGIC || a.hdr.kind != KIND_ARRAY { return; }
    let rv = a.cb.retain(val);
    let old = {
        let mut items = a.items.lock().unwrap();
        let i = idx as usize;
        if i < items.len() {
            let prev = items[i];
            items[i] = rv as usize;
            Some(prev)
        } else if i == items.len() {
            items.push(rv as usize);
            None
        } else {
            Some(rv as usize) // out-of-bounds: undo retain outside lock
        }
    };
    if let Some(prev) = old {
        a.cb.release(prev as *const c_void);
    }
}

pub extern "C" fn cf_array_remove_value_at_index(arr: *mut c_void, idx: isize) {
    if crate::bridging::told(arr, "removeObjectAtIndex:", &[idx as usize]) { return; }
    if !is_valid_ptr(arr) || idx < 0 { return; }
    let a = unsafe { &*(crate::bridging::readable(arr as *const c_void) as *const CfArrayObj) };
    if a.hdr.magic != CF_EXT_MAGIC || a.hdr.kind != KIND_ARRAY { return; }
    let removed = {
        let mut items = a.items.lock().unwrap();
        let i = idx as usize;
        if i < items.len() { Some(items.remove(i)) } else { None }
    };
    if let Some(v) = removed {
        a.cb.release(v as *const c_void);
    }
}

pub extern "C" fn cf_array_remove_all_values(arr: *mut c_void) {
    if crate::bridging::told(arr, "removeAllObjects", &[]) { return; }
    if !is_valid_ptr(arr) { return; }
    let a = unsafe { &*(crate::bridging::readable(arr as *const c_void) as *const CfArrayObj) };
    if a.hdr.magic != CF_EXT_MAGIC || a.hdr.kind != KIND_ARRAY { return; }
    let old = {
        let mut items = a.items.lock().unwrap();
        std::mem::take(&mut *items)
    };
    for v in old {
        a.cb.release(v as *const c_void);
    }
}

pub extern "C" fn cf_dict_create(
    _alloc: *const c_void,
    keys: *const *const c_void,
    values: *const *const c_void,
    count: isize,
    kcb: *const c_void,
    vcb: *const c_void,
) -> *mut c_void {
    let use_cf_eq = should_use_cf_key_eq(kcb);
    let key_cb = CfCallbacks::from_ptr(kcb);
    let val_cb = CfCallbacks::from_ptr(vcb);
    let mut map = HashMap::with_capacity(count.max(0) as usize);
    if !keys.is_null() && !values.is_null() && count > 0 {
        for i in 0..count as usize {
            let k = unsafe { *keys.add(i) };
            let v = unsafe { *values.add(i) };
            let dk = dict_key_for(use_cf_eq, k);
            let rk = key_cb.retain(k);
            let rv = val_cb.retain(v);
            if let Some((old_k, old_v)) = map.insert(dk, (rk as usize, rv as usize)) {
                val_cb.release(old_v as *const c_void);
                key_cb.release(old_k as *const c_void);
            }
        }
    }
    Box::into_raw(Box::new(CfDictObj {
        hdr: CfExtHeader { magic: CF_EXT_MAGIC, mutable: 0, kind: KIND_DICT, refcount: AtomicUsize::new(1) },
        use_cf_eq,
        key_cb,
        val_cb,
        entries: Mutex::new(map),
    })) as *mut c_void
}

pub extern "C" fn cf_dict_create_mutable(
    _alloc: *const c_void,
    capacity: isize,
    kcb: *const c_void,
    vcb: *const c_void,
) -> *mut c_void {
    let use_cf_eq = should_use_cf_key_eq(kcb);
    let key_cb = CfCallbacks::from_ptr(kcb);
    let val_cb = CfCallbacks::from_ptr(vcb);
    let cap = capacity.max(0) as usize;
    crate::bridging::make_mutable(Box::into_raw(Box::new(CfDictObj {
        hdr: CfExtHeader { magic: CF_EXT_MAGIC, mutable: 0, kind: KIND_DICT, refcount: AtomicUsize::new(1) },
        use_cf_eq,
        key_cb,
        val_cb,
        entries: Mutex::new(HashMap::with_capacity(cap)),
    })) as *mut c_void)
}

pub extern "C" fn cf_dict_get_value(dict: *const c_void, key: *const c_void) -> *const c_void {
    if let Some(v) = crate::bridging::ask(dict, "objectForKey:", &[key as usize]) { return v as *const c_void; }
    if !is_valid_ptr(dict) { return std::ptr::null(); }
    let d = unsafe { &*(crate::bridging::readable(dict as *const c_void) as *const CfDictObj) };
    if d.hdr.magic != CF_EXT_MAGIC || d.hdr.kind != KIND_DICT { return std::ptr::null(); }
    let dk = dict_key_for(d.use_cf_eq, key);
    d.entries.lock().unwrap().get(&dk).map(|&(_, v)| v).unwrap_or(0) as *const c_void
}

pub extern "C" fn cf_dict_get_value_if_present(
    dict: *const c_void,
    key: *const c_void,
    value_out: *mut *const c_void,
) -> bool {
    if let Some(v) = crate::bridging::ask(dict, "objectForKey:", &[key as usize]) {
        if v != 0 && !value_out.is_null() {
            unsafe { *value_out = v as *const c_void };
        }
        return v != 0;
    }
    if !is_valid_ptr(dict) {
        return false;
    }
    let d = unsafe { &*(crate::bridging::readable(dict as *const c_void) as *const CfDictObj) };
    if d.hdr.magic != CF_EXT_MAGIC || d.hdr.kind != KIND_DICT {
        return false;
    }
    let dk = dict_key_for(d.use_cf_eq, key);
    if let Some(&(_, v)) = d.entries.lock().unwrap().get(&dk) {
        if !value_out.is_null() {
            unsafe { *value_out = v as *const c_void; }
        }
        true
    } else {
        false
    }
}

pub extern "C" fn cf_dict_set_value(dict: *mut c_void, key: *const c_void, val: *const c_void) {
    if crate::bridging::told(dict, "setObject:forKey:", &[val as usize, key as usize]) { return; }
    if !is_valid_ptr(dict) { return; }
    let d = unsafe { &*(crate::bridging::readable(dict as *const c_void) as *const CfDictObj) };
    if d.hdr.magic != CF_EXT_MAGIC || d.hdr.kind != KIND_DICT { return; }
    let dk = dict_key_for(d.use_cf_eq, key);
    // Retain value BEFORE locking so self-replacement (`val == old_val`) never drops to 0.
    let rv = d.val_cb.retain(val);
    let (old_v, need_key_retain) = {
        let mut map = d.entries.lock().unwrap();
        if let Some(slot) = map.get_mut(&dk) {
            let prev_v = slot.1;
            slot.1 = rv as usize;
            (Some(prev_v), false)
        } else {
            (None, true)
        }
    };
    if need_key_retain {
        let rk = d.key_cb.retain(key);
        let replaced = {
            let mut map = d.entries.lock().unwrap();
            map.insert(dk, (rk as usize, rv as usize))
        };
        if let Some((prev_k, prev_v)) = replaced {
            d.val_cb.release(prev_v as *const c_void);
            d.key_cb.release(prev_k as *const c_void);
        }
    } else if let Some(prev_v) = old_v {
        d.val_cb.release(prev_v as *const c_void);
    }
}

pub extern "C" fn cf_dict_replace_value(dict: *mut c_void, key: *const c_void, val: *const c_void) {
    if let Some(v) = crate::bridging::ask(dict, "objectForKey:", &[key as usize]) {
        if v != 0 {
            crate::bridging::ask(dict, "setObject:forKey:", &[val as usize, key as usize]);
        }
        return;
    }
    if !is_valid_ptr(dict) { return; }
    let d = unsafe { &*(crate::bridging::readable(dict as *const c_void) as *const CfDictObj) };
    if d.hdr.magic != CF_EXT_MAGIC || d.hdr.kind != KIND_DICT { return; }
    let dk = dict_key_for(d.use_cf_eq, key);
    let rv = d.val_cb.retain(val);
    let old_or_undo = {
        let mut map = d.entries.lock().unwrap();
        if let Some(slot) = map.get_mut(&dk) {
            let prev_v = slot.1;
            slot.1 = rv as usize;
            prev_v
        } else {
            rv as usize // key absent: undo our speculative retain outside lock
        }
    };
    d.val_cb.release(old_or_undo as *const c_void);
}

pub extern "C" fn cf_dict_get_count(dict: *const c_void) -> isize {
    if let Some(n) = crate::bridging::ask(dict, "count", &[]) { return n as isize; }
    if !is_valid_ptr(dict) { return 0; }
    let d = unsafe { &*(crate::bridging::readable(dict as *const c_void) as *const CfDictObj) };
    if d.hdr.magic != CF_EXT_MAGIC || d.hdr.kind != KIND_DICT { return 0; }
    d.entries.lock().unwrap().len() as isize
}

pub extern "C" fn cf_set_create(
    _alloc: *const c_void,
    values: *const *const c_void,
    num_values: isize,
    callbacks: *const c_void,
) -> *mut c_void {
    let use_cf_eq = should_use_cf_key_eq(callbacks);
    let cb = CfCallbacks::from_ptr(callbacks);
    let mut map = HashMap::with_capacity(num_values.max(0) as usize);
    if !values.is_null() && num_values > 0 {
        for i in 0..num_values as usize {
            let v = unsafe { *values.add(i) };
            let dk = dict_key_for(use_cf_eq, v);
            if !map.contains_key(&dk) {
                let rv = cb.retain(v);
                map.insert(dk, rv as usize);
            }
        }
    }
    Box::into_raw(Box::new(CfSetObj {
        hdr: CfExtHeader { magic: CF_EXT_MAGIC, mutable: 0, kind: KIND_SET, refcount: AtomicUsize::new(1) },
        use_cf_eq,
        cb,
        entries: Mutex::new(map),
    })) as *mut c_void
}

pub extern "C" fn cf_set_create_mutable(
    _alloc: *const c_void,
    capacity: isize,
    callbacks: *const c_void,
) -> *mut c_void {
    let use_cf_eq = should_use_cf_key_eq(callbacks);
    let cb = CfCallbacks::from_ptr(callbacks);
    let cap = capacity.max(0) as usize;
    crate::bridging::make_mutable(Box::into_raw(Box::new(CfSetObj {
        hdr: CfExtHeader { magic: CF_EXT_MAGIC, mutable: 0, kind: KIND_SET, refcount: AtomicUsize::new(1) },
        use_cf_eq,
        cb,
        entries: Mutex::new(HashMap::with_capacity(cap)),
    })) as *mut c_void)
}

pub extern "C" fn cf_set_add_value(set: *mut c_void, val: *const c_void) {
    if crate::bridging::told(set, "addObject:", &[val as usize]) { return; }
    if !is_valid_ptr(set) { return; }
    let s = unsafe { &*(crate::bridging::readable(set as *const c_void) as *const CfSetObj) };
    if s.hdr.magic != CF_EXT_MAGIC || s.hdr.kind != KIND_SET { return; }
    let dk = dict_key_for(s.use_cf_eq, val);
    if s.entries.lock().unwrap().contains_key(&dk) {
        return;
    }
    let rv = s.cb.retain(val);
    let inserted = {
        let mut map = s.entries.lock().unwrap();
        if map.contains_key(&dk) {
            false
        } else {
            map.insert(dk, rv as usize);
            true
        }
    };
    if !inserted {
        s.cb.release(rv);
    }
}

pub extern "C" fn cf_set_remove_value(set: *mut c_void, val: *const c_void) {
    if crate::bridging::told(set, "removeObject:", &[val as usize]) { return; }
    if !is_valid_ptr(set) { return; }
    let s = unsafe { &*(crate::bridging::readable(set as *const c_void) as *const CfSetObj) };
    if s.hdr.magic != CF_EXT_MAGIC || s.hdr.kind != KIND_SET { return; }
    let dk = dict_key_for(s.use_cf_eq, val);
    let removed = s.entries.lock().unwrap().remove(&dk);
    if let Some(v) = removed {
        s.cb.release(v as *const c_void);
    }
}

pub extern "C" fn cf_set_remove_all_values(set: *mut c_void) {
    if crate::bridging::told(set, "removeAllObjects", &[]) { return; }
    if !is_valid_ptr(set) { return; }
    let s = unsafe { &*(crate::bridging::readable(set as *const c_void) as *const CfSetObj) };
    if s.hdr.magic != CF_EXT_MAGIC || s.hdr.kind != KIND_SET { return; }
    let old = {
        let mut map = s.entries.lock().unwrap();
        std::mem::take(&mut *map)
    };
    for (_, v) in old {
        s.cb.release(v as *const c_void);
    }
}

pub extern "C" fn cf_set_get_count(set: *const c_void) -> isize {
    if let Some(n) = crate::bridging::ask(set, "count", &[]) { return n as isize; }
    if !is_valid_ptr(set) { return 0; }
    let s = unsafe { &*(crate::bridging::readable(set as *const c_void) as *const CfSetObj) };
    if s.hdr.magic != CF_EXT_MAGIC || s.hdr.kind != KIND_SET { return 0; }
    s.entries.lock().unwrap().len() as isize
}

pub extern "C" fn cf_set_get_values(set: *const c_void, values: *mut *const c_void) {
    if !is_valid_ptr(set) || values.is_null() { return; }
    let s = unsafe { &*(crate::bridging::readable(set as *const c_void) as *const CfSetObj) };
    if s.hdr.magic != CF_EXT_MAGIC || s.hdr.kind != KIND_SET { return; }
    let map = s.entries.lock().unwrap();
    for (i, &v) in map.values().enumerate() {
        unsafe { *values.add(i) = v as *const c_void; }
    }
}

pub extern "C" fn cf_set_contains_value(set: *const c_void, val: *const c_void) -> bool {
    if let Some(b) = crate::bridging::ask(set, "containsObject:", &[val as usize]) { return b & 0xff != 0; }
    if !is_valid_ptr(set) { return false; }
    let s = unsafe { &*(crate::bridging::readable(set as *const c_void) as *const CfSetObj) };
    if s.hdr.magic != CF_EXT_MAGIC || s.hdr.kind != KIND_SET { return false; }
    let dk = dict_key_for(s.use_cf_eq, val);
    s.entries.lock().unwrap().contains_key(&dk)
}

pub extern "C" fn cf_number_create(_alloc: *const c_void, num_type: isize, val_ptr: *const c_void) -> *mut c_void {
    let (int_val, float_val, is_float) = if val_ptr.is_null() {
        (0, 0.0, false)
    } else {
        unsafe {
            match num_type {
                1 | 7 => (*(val_ptr as *const i8) as i64, *(val_ptr as *const i8) as f64, false),
                2 | 8 => (*(val_ptr as *const i16) as i64, *(val_ptr as *const i16) as f64, false),
                3 | 9 => (*(val_ptr as *const i32) as i64, *(val_ptr as *const i32) as f64, false),
                4 | 10 | 11 | 14 | 15 => (*(val_ptr as *const i64), *(val_ptr as *const i64) as f64, false),
                5 | 12 => { let f = *(val_ptr as *const f32) as f64; (f as i64, f, true) }
                6 | 13 | 16 => { let f = *(val_ptr as *const f64); (f as i64, f, true) }
                _ => (*(val_ptr as *const i64), *(val_ptr as *const i64) as f64, false),
            }
        }
    };
    Box::into_raw(Box::new(CfNumberObj {
        hdr: CfExtHeader { magic: CF_EXT_MAGIC, mutable: 0, kind: KIND_NUMBER, refcount: AtomicUsize::new(1) },
        int_val,
        float_val,
        is_float,
    })) as *mut c_void
}

pub extern "C" fn cf_number_get_value(num: *const c_void, num_type: isize, out: *mut c_void) -> bool {
    if !is_valid_ptr(num) || out.is_null() { return false; }
    let n = unsafe { &*(crate::bridging::readable(num as *const c_void) as *const CfNumberObj) };
    if n.hdr.magic != CF_EXT_MAGIC || n.hdr.kind != KIND_NUMBER { return false; }
    unsafe {
        match num_type {
            1 | 7 => *(out as *mut i8) = n.int_val as i8,
            2 | 8 => *(out as *mut i16) = n.int_val as i16,
            3 | 9 => *(out as *mut i32) = n.int_val as i32,
            5 | 12 => *(out as *mut f32) = n.float_val as f32,
            6 | 13 | 16 => *(out as *mut f64) = n.float_val,
            _ => *(out as *mut i64) = n.int_val,
        }
    }
    true
}

pub extern "C" fn cf_number_is_float_type(num: *const c_void) -> bool {
    if !is_valid_ptr(num) { return false; }
    let n = unsafe { &*(crate::bridging::readable(num as *const c_void) as *const CfNumberObj) };
    if n.hdr.magic != CF_EXT_MAGIC || n.hdr.kind != KIND_NUMBER { return false; }
    n.is_float
}

pub extern "C" fn cf_url_create_from_fs_rep(_alloc: *const c_void, buf: *const u8, len: isize, _is_dir: bool) -> *mut c_void {
    let s = if buf.is_null() || len <= 0 {
        String::new()
    } else {
        String::from_utf8_lossy(unsafe { std::slice::from_raw_parts(buf, len as usize) }).into_owned()
    };
    Box::into_raw(Box::new(CfUrlObj {
        hdr: CfExtHeader { magic: CF_EXT_MAGIC, mutable: 0, kind: KIND_URL, refcount: AtomicUsize::new(1) },
        url: s,
    })) as *mut c_void
}

static NSURL_PATH_HOOK: OnceLock<fn(*const c_void) -> Option<String>> = OnceLock::new();

pub fn register_nsurl_path_hook(f: fn(*const c_void) -> Option<String>) {
    let _ = NSURL_PATH_HOOK.set(f);
}

pub(crate) fn extract_url_path(url: *const c_void) -> Option<String> {
    if !is_valid_ptr(url) { return None; }
    let first = unsafe { *(url as *const crate::sysctl::CfMagic) };
    if first == CF_EXT_MAGIC {
        let u = unsafe { &*(crate::bridging::readable(url as *const c_void) as *const CfUrlObj) };
        if u.hdr.kind == KIND_URL {
            return Some(u.url.clone());
        }
    }
    NSURL_PATH_HOOK.get().and_then(|f| f(url))
}

pub extern "C" fn cf_url_get_fs_rep(url: *const c_void, _resolve: bool, buf: *mut u8, max_len: isize) -> bool {
    if !is_valid_ptr(url) || buf.is_null() || max_len <= 0 { return false; }
    let Some(path) = extract_url_path(url) else { return false; };
    let bytes = path.as_bytes();
    let n = bytes.len().min((max_len as usize).saturating_sub(1));
    unsafe {
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), buf, n);
        *buf.add(n) = 0;
    }
    true
}

static MAIN_BUNDLE: OnceLock<usize> = OnceLock::new();
static CF_MAIN_EXEC_PATH: OnceLock<Mutex<String>> = OnceLock::new();

/// Inform CoreFoundation's `CFBundleGetMainBundle()` of the active Mach-O executable path
/// so `CFBundleCopyBundleURL` / `CFBundleCopyResourcesDirectoryURL` / `CFBundleGetInfoDictionary`
/// resolve the guest `.app` bundle instead of the host CLI wrapper.
pub fn set_cf_main_bundle_executable(exec_path: &std::path::Path) {
    let s = exec_path.to_string_lossy().into_owned();
    *CF_MAIN_EXEC_PATH.get_or_init(|| Mutex::new(String::new())).lock().unwrap() = s;
}

pub extern "C" fn cf_bundle_get_main_bundle() -> *mut c_void {
    *MAIN_BUNDLE.get_or_init(|| {
        let exe = CF_MAIN_EXEC_PATH
            .get()
            .and_then(|m| m.lock().ok())
            .map(|s| s.clone())
            .filter(|s| !s.is_empty())
            .or_else(|| std::env::current_exe().ok().map(|p| p.to_string_lossy().into_owned()))
            .unwrap_or_default();
        let exe_p = std::path::Path::new(&exe);
        let bundle_dir = exe_p
            .parent()
            .and_then(|macos| {
                if macos.file_name().and_then(|s| s.to_str()) == Some("MacOS") {
                    macos.parent().and_then(|c| c.parent())
                } else {
                    Some(macos)
                }
            })
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or(exe);
        Box::into_raw(Box::new(CfBundleObj {
            hdr: CfExtHeader {
                magic: CF_EXT_MAGIC, mutable: 0,
                kind: KIND_BUNDLE,
                refcount: AtomicUsize::new(STATIC_REFCOUNT),
            },
            path: bundle_dir,
        })) as usize
    }) as *mut c_void
}

pub extern "C" fn cf_bundle_copy_bundle_url(bundle: *const c_void) -> *mut c_void {
    let path = if !is_valid_ptr(bundle) {
        String::new()
    } else {
        let b = unsafe { &*(bundle as *const CfBundleObj) };
        if b.hdr.magic == CF_EXT_MAGIC && b.hdr.kind == KIND_BUNDLE { b.path.clone() } else { String::new() }
    };
    Box::into_raw(Box::new(CfUrlObj {
        hdr: CfExtHeader { magic: CF_EXT_MAGIC, mutable: 0, kind: KIND_URL, refcount: AtomicUsize::new(1) },
        url: path,
    })) as *mut c_void
}

static PREFS_STORE: OnceLock<Mutex<HashMap<String, usize>>> = OnceLock::new();

pub extern "C" fn cf_preferences_copy_app_value(key: *const c_void, _app_id: *const c_void) -> *const c_void {
    let kptr = crate::sysctl::cf_string_get_cstr_ptr(key, 0);
    if kptr.is_null() { return std::ptr::null(); }
    let k = unsafe { CStr::from_ptr(kptr).to_string_lossy().into_owned() };
    PREFS_STORE
        .get_or_init(|| Mutex::new(HashMap::new()))
        .lock()
        .unwrap()
        .get(&k)
        .copied()
        .unwrap_or(0) as *const c_void
}

pub extern "C" fn cf_preferences_set_app_value(key: *const c_void, val: *const c_void, _app_id: *const c_void) {
    let kptr = crate::sysctl::cf_string_get_cstr_ptr(key, 0);
    if kptr.is_null() { return; }
    let k = unsafe { CStr::from_ptr(kptr).to_string_lossy().into_owned() };
    let mut map = PREFS_STORE.get_or_init(|| Mutex::new(HashMap::new())).lock().unwrap();
    if val.is_null() {
        map.remove(&k);
    } else {
        map.insert(k, val as usize);
    }
}

pub extern "C" fn cf_preferences_get_app_boolean_value(
    key: *const c_void,
    app_id: *const c_void,
    key_exists_and_valid: *mut bool,
) -> bool {
    let val = cf_preferences_copy_app_value(key, app_id);
    if !val.is_null() && crate::cf_extra::cf_get_type_id(val) == crate::cf_extra::CF_TYPE_ID_BOOLEAN {
        if !key_exists_and_valid.is_null() {
            unsafe { *key_exists_and_valid = true; }
        }
        return cf_boolean_get_value(val);
    }
    if !key_exists_and_valid.is_null() {
        unsafe { *key_exists_and_valid = false; }
    }
    false
}

pub extern "C" fn cf_preferences_copy_value(
    key: *const c_void,
    app_id: *const c_void,
    _user_name: *const c_void,
    _host_name: *const c_void,
) -> *const c_void {
    cf_preferences_copy_app_value(key, app_id)
}

pub extern "C" fn cf_preferences_set_value(
    key: *const c_void,
    val: *const c_void,
    app_id: *const c_void,
    _user_name: *const c_void,
    _host_name: *const c_void,
) {
    cf_preferences_set_app_value(key, val, app_id);
}

pub extern "C" fn cf_preferences_synchronize(
    _app_id: *const c_void,
    _user_name: *const c_void,
    _host_name: *const c_void,
) -> bool {
    true
}

pub extern "C" fn cf_preferences_app_synchronize(_app_id: *const c_void) -> bool {
    true
}

pub extern "C" fn cf_preferences_copy_key_list(
    _app_id: *const c_void,
    _user_name: *const c_void,
    _host_name: *const c_void,
) -> *mut c_void {
    cf_array_create_mutable(std::ptr::null(), 0, std::ptr::null())
}

pub extern "C" fn cf_preferences_copy_multiple(
    _keys: *const c_void,
    _app_id: *const c_void,
    _user_name: *const c_void,
    _host_name: *const c_void,
) -> *mut c_void {
    cf_dict_create_mutable(std::ptr::null(), 0, std::ptr::null(), std::ptr::null())
}

pub fn register_cf_symbols(syms: &mut HashMap<&'static str, usize>) {
    syms.insert("_kCFBooleanTrue", (&K_CF_BOOLEAN_TRUE as *const SyncConstPtr) as usize);
    syms.insert("_kCFBooleanFalse", (&K_CF_BOOLEAN_FALSE as *const SyncConstPtr) as usize);
    syms.insert("___kCFBooleanTrue", (&CF_BOOLEAN_TRUE_OBJ as *const CfBooleanObj) as usize);
    syms.insert("___kCFBooleanFalse", (&CF_BOOLEAN_FALSE_OBJ as *const CfBooleanObj) as usize);
    syms.insert("_CFBooleanGetValue", cf_boolean_get_value as *const () as usize);
    syms.insert("_CFArrayCreate", cf_array_create as *const () as usize);
    syms.insert("_CFArrayCreateMutable", cf_array_create_mutable as *const () as usize);
    syms.insert("_CFArrayGetCount", cf_array_get_count as *const () as usize);
    syms.insert("_CFArrayGetValueAtIndex", cf_array_get_value_at_index as *const () as usize);
    syms.insert("_CFArrayAppendValue", cf_array_append_value as *const () as usize);
    syms.insert("_CFArraySetValueAtIndex", cf_array_set_value_at_index as *const () as usize);
    syms.insert("_CFArrayRemoveValueAtIndex", cf_array_remove_value_at_index as *const () as usize);
    syms.insert("_CFArrayRemoveAllValues", cf_array_remove_all_values as *const () as usize);
    syms.insert("_CFDictionaryCreate", cf_dict_create as *const () as usize);
    syms.insert("_CFDictionaryCreateMutable", cf_dict_create_mutable as *const () as usize);
    syms.insert("_CFDictionaryGetValue", cf_dict_get_value as *const () as usize);
    syms.insert("_CFDictionaryGetValueIfPresent", cf_dict_get_value_if_present as *const () as usize);
    syms.insert("_CFDictionarySetValue", cf_dict_set_value as *const () as usize);
    syms.insert("_CFDictionaryReplaceValue", cf_dict_replace_value as *const () as usize);
    syms.insert("_CFDictionaryGetCount", cf_dict_get_count as *const () as usize);
    syms.insert("_CFSetCreate", cf_set_create as *const () as usize);
    syms.insert("_CFSetCreateMutable", cf_set_create_mutable as *const () as usize);
    syms.insert("_CFSetAddValue", cf_set_add_value as *const () as usize);
    syms.insert("_CFSetRemoveValue", cf_set_remove_value as *const () as usize);
    syms.insert("_CFSetRemoveAllValues", cf_set_remove_all_values as *const () as usize);
    syms.insert("_CFSetGetCount", cf_set_get_count as *const () as usize);
    syms.insert("_CFSetGetValues", cf_set_get_values as *const () as usize);
    syms.insert("_CFSetContainsValue", cf_set_contains_value as *const () as usize);
    syms.insert("_CFNumberCreate", cf_number_create as *const () as usize);
    syms.insert("_CFNumberGetValue", cf_number_get_value as *const () as usize);
    syms.insert("_CFNumberIsFloatType", cf_number_is_float_type as *const () as usize);
    syms.insert("_CFURLCreateFromFileSystemRepresentation", cf_url_create_from_fs_rep as *const () as usize);
    syms.insert("_CFURLGetFileSystemRepresentation", cf_url_get_fs_rep as *const () as usize);
    syms.insert("_CFBundleGetMainBundle", cf_bundle_get_main_bundle as *const () as usize);
    syms.insert("_CFBundleCopyBundleURL", cf_bundle_copy_bundle_url as *const () as usize);
    syms.insert("_CFPreferencesCopyAppValue", cf_preferences_copy_app_value as *const () as usize);
    syms.insert("_CFPreferencesSetAppValue", cf_preferences_set_app_value as *const () as usize);
    syms.insert("_CFPreferencesGetAppBooleanValue", cf_preferences_get_app_boolean_value as *const () as usize);
    syms.insert("_CFPreferencesCopyValue", cf_preferences_copy_value as *const () as usize);
    syms.insert("_CFPreferencesSetValue", cf_preferences_set_value as *const () as usize);
    syms.insert("_CFPreferencesSynchronize", cf_preferences_synchronize as *const () as usize);
    syms.insert("_CFPreferencesAppSynchronize", cf_preferences_app_synchronize as *const () as usize);
    syms.insert("_CFPreferencesCopyKeyList", cf_preferences_copy_key_list as *const () as usize);
    syms.insert("_CFPreferencesCopyMultiple", cf_preferences_copy_multiple as *const () as usize);

    crate::cf_extra::register_cf_extra_symbols(syms);
    crate::runloop::register_runloop_symbols(syms);
}
