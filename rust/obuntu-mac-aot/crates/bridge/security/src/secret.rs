//! The Secret Service (GNOME Keyring, KWallet) through `libsecret-1`.

use crate::ffi::dynlib;
use crate::status;
use std::ffi::{c_char, c_int, c_void, CStr, CString};
use std::sync::{Mutex, MutexGuard, Once};

type P = *mut c_void;

#[repr(C)]
struct GError {
    domain: u32,
    code: c_int,
    message: *const c_char,
}

#[repr(C)]
struct GList {
    data: P,
    next: *mut GList,
    prev: *mut GList,
}

/// `GHashTableIter`: opaque, but its size is part of GLib's ABI.
#[repr(C)]
struct HashIter {
    space: [usize; 8],
}

dynlib! { "libglib-2.0.so.0";
    fn g_hash_table_new_full(hash: P, equal: P, free_key: P, free_value: P) -> P;
    fn g_hash_table_insert(table: P, key: *const c_char, value: *const c_char) -> c_int;
    fn g_hash_table_unref(table: P);
    fn g_hash_table_iter_init(iter: *mut HashIter, table: P);
    fn g_hash_table_iter_next(iter: *mut HashIter, key: *mut *const c_char, value: *mut *const c_char) -> c_int;
    fn g_list_prepend(list: *mut GList, data: P) -> *mut GList;
    fn g_list_free(list: *mut GList);
    fn g_error_free(error: *mut GError);
}

dynlib! { "libgobject-2.0.so.0";
    fn g_object_unref(object: P);
}

dynlib! { "libgio-2.0.so.0";
    fn g_dbus_proxy_get_object_path(proxy: P) -> *const c_char;
    fn g_quark_to_string(quark: u32) -> *const c_char;
}

dynlib! { "libsecret-1.so.0";
    fn secret_service_get_sync(flags: c_int, cancellable: P, error: *mut *mut GError) -> P;
    fn secret_service_search_sync(service: P, schema: P, attributes: P, flags: c_int, cancellable: P, error: *mut *mut GError) -> *mut GList;
    fn secret_service_unlock_sync(service: P, objects: *mut GList, cancellable: P, unlocked: *mut *mut GList, error: *mut *mut GError) -> c_int;
    fn secret_service_lock_sync(service: P, objects: *mut GList, cancellable: P, locked: *mut *mut GList, error: *mut *mut GError) -> c_int;
    fn secret_collection_for_alias_sync(service: P, alias: *const c_char, flags: c_int, cancellable: P, error: *mut *mut GError) -> P;
    fn secret_collection_get_locked(collection: P) -> c_int;
    fn secret_item_create_sync(collection: P, schema: P, attributes: P, label: *const c_char, value: P, flags: c_int, cancellable: P, error: *mut *mut GError) -> P;
    fn secret_item_new_for_dbus_path_sync(service: P, path: *const c_char, flags: c_int, cancellable: P, error: *mut *mut GError) -> P;
    fn secret_item_get_attributes(item: P) -> P;
    fn secret_item_get_locked(item: P) -> c_int;
    fn secret_item_load_secret_sync(item: P, cancellable: P, error: *mut *mut GError) -> c_int;
    fn secret_item_get_secret(item: P) -> P;
    fn secret_item_set_secret_sync(item: P, value: P, cancellable: P, error: *mut *mut GError) -> c_int;
    fn secret_item_set_attributes_sync(item: P, schema: P, attributes: P, cancellable: P, error: *mut *mut GError) -> c_int;
    fn secret_item_set_label_sync(item: P, label: *const c_char, cancellable: P, error: *mut *mut GError) -> c_int;
    fn secret_item_delete_sync(item: P, cancellable: P, error: *mut *mut GError) -> c_int;
    fn secret_value_new(secret: *const u8, length: isize, content_type: *const c_char) -> P;
    fn secret_value_get(value: P, length: *mut usize) -> *const u8;
    fn secret_value_unref(value: P);
}

const SERVICE_OPEN_SESSION: c_int = 1 << 1;
const SEARCH_ALL: c_int = 1 << 1;
const SEARCH_UNLOCK: c_int = 1 << 2;

/// Set while tests run: they may only reach the throwaway keyring the test harness starts.
#[cfg(test)]
pub static TEST_BUS_READY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn glib_symbol(name: &str) -> P {
    crate::ffi::symbol("libglib-2.0.so.0\0", name) as P
}

/// An `OSStatus` for a failed call, freeing the error.
fn failure(error: *mut GError) -> i32 {
    if error.is_null() {
        return status::NOT_AVAILABLE;
    }
    let (domain, code, message) = unsafe {
        let e = &*error;
        let name = g_quark_to_string(e.domain);
        let domain = if name.is_null() { String::new() } else { CStr::from_ptr(name).to_string_lossy().into_owned() };
        let message = if e.message.is_null() { String::new() } else { CStr::from_ptr(e.message).to_string_lossy().into_owned() };
        (domain, e.code, message)
    };
    unsafe { g_error_free(error) };
    static REPORTED: Once = Once::new();
    REPORTED.call_once(|| eprintln!("obuntu-mac keychain: {message}"));
    // SECRET_ERROR_IS_LOCKED, G_IO_ERROR_CANCELLED.
    if domain.contains("secret") && code == 2 {
        status::INTERACTION_NOT_ALLOWED
    } else if domain.contains("g-io") && code == 19 {
        status::USER_CANCELED
    } else {
        status::NOT_AVAILABLE
    }
}

/// A GHashTable of string attributes; the strings live as long as it does.
struct Table {
    table: P,
    _strings: Vec<CString>,
}

impl Table {
    fn new(attributes: &[(String, String)]) -> Table {
        let table = unsafe { g_hash_table_new_full(glib_symbol("g_str_hash\0"), glib_symbol("g_str_equal\0"), std::ptr::null_mut(), std::ptr::null_mut()) };
        let mut strings = Vec::with_capacity(attributes.len() * 2);
        for (k, v) in attributes {
            let k = CString::new(k.replace('\0', "")).expect("NULs removed");
            let v = CString::new(v.replace('\0', "")).expect("NULs removed");
            unsafe { g_hash_table_insert(table, k.as_ptr(), v.as_ptr()) };
            // Moving a CString does not move the bytes the table points at.
            strings.push(k);
            strings.push(v);
        }
        Table { table, _strings: strings }
    }
}

impl Drop for Table {
    fn drop(&mut self) {
        unsafe { g_hash_table_unref(self.table) };
    }
}

struct Object(P);
impl Drop for Object {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { g_object_unref(self.0) };
        }
    }
}

struct Value(P);
impl Value {
    fn new(secret: &[u8]) -> Value {
        Value(unsafe { secret_value_new(secret.as_ptr(), secret.len() as isize, c"application/octet-stream".as_ptr()) })
    }
}
impl Drop for Value {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { secret_value_unref(self.0) };
        }
    }
}

/// Serialises calls to libsecret and holds the one Secret Service (0 until connected).
/// Items keep using the service that found them, so it is never released.
static SERVICE: Mutex<usize> = Mutex::new(0);

fn serial() -> MutexGuard<'static, usize> {
    SERVICE.lock().unwrap_or_else(|e| e.into_inner())
}

/// The session's Secret Service, with the lock that must be held while using it.
fn service() -> Result<(MutexGuard<'static, usize>, P), i32> {
    #[cfg(test)]
    assert!(TEST_BUS_READY.load(std::sync::atomic::Ordering::SeqCst), "a test reached the real keyring");
    let mut held = serial();
    if *held == 0 {
        let mut error = std::ptr::null_mut();
        let service = unsafe { secret_service_get_sync(SERVICE_OPEN_SESSION, std::ptr::null_mut(), &mut error) };
        if service.is_null() {
            return Err(failure(error));
        }
        *held = service as usize;
    }
    let service = *held as P;
    Ok((held, service))
}

pub struct Item(Object);

impl Item {
    pub fn path(&self) -> String {
        let p = unsafe { g_dbus_proxy_get_object_path((self.0).0) };
        if p.is_null() { String::new() } else { unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned() }
    }

    pub fn locked(&self) -> bool {
        let _serial = serial();
        unsafe { secret_item_get_locked((self.0).0) != 0 }
    }

    pub fn attributes(&self) -> Vec<(String, String)> {
        let _serial = serial();
        let table = unsafe { secret_item_get_attributes((self.0).0) };
        if table.is_null() {
            return Vec::new();
        }
        let mut out = Vec::new();
        let mut iter = HashIter { space: [0; 8] };
        let (mut k, mut v) = (std::ptr::null(), std::ptr::null());
        unsafe {
            g_hash_table_iter_init(&mut iter, table);
            while g_hash_table_iter_next(&mut iter, &mut k, &mut v) != 0 {
                out.push((CStr::from_ptr(k).to_string_lossy().into_owned(), CStr::from_ptr(v).to_string_lossy().into_owned()));
            }
            g_hash_table_unref(table);
        }
        out
    }

    pub fn secret(&self) -> Result<Vec<u8>, i32> {
        if self.locked() {
            return Err(status::INTERACTION_NOT_ALLOWED);
        }
        let _serial = serial();
        let mut error = std::ptr::null_mut();
        if unsafe { secret_item_load_secret_sync((self.0).0, std::ptr::null_mut(), &mut error) } == 0 {
            return Err(failure(error));
        }
        let value = Value(unsafe { secret_item_get_secret((self.0).0) });
        if value.0.is_null() {
            return Err(status::NOT_AVAILABLE);
        }
        let mut n = 0;
        let bytes = unsafe { secret_value_get(value.0, &mut n) };
        Ok(if bytes.is_null() || n == 0 { Vec::new() } else { unsafe { std::slice::from_raw_parts(bytes, n) }.to_vec() })
    }

    pub fn set_secret(&self, secret: &[u8]) -> Result<(), i32> {
        let _serial = serial();
        let value = Value::new(secret);
        let mut error = std::ptr::null_mut();
        let ok = unsafe { secret_item_set_secret_sync((self.0).0, value.0, std::ptr::null_mut(), &mut error) };
        if ok == 0 { Err(failure(error)) } else { Ok(()) }
    }

    pub fn set_attributes(&self, attributes: &[(String, String)], label: &str) -> Result<(), i32> {
        let _serial = serial();
        let table = Table::new(attributes);
        let mut error = std::ptr::null_mut();
        if unsafe { secret_item_set_attributes_sync((self.0).0, std::ptr::null_mut(), table.table, std::ptr::null_mut(), &mut error) } == 0 {
            return Err(failure(error));
        }
        let label = CString::new(label.replace('\0', "")).expect("NULs removed");
        if unsafe { secret_item_set_label_sync((self.0).0, label.as_ptr(), std::ptr::null_mut(), &mut error) } == 0 {
            return Err(failure(error));
        }
        Ok(())
    }

    pub fn delete(&self) -> Result<(), i32> {
        let _serial = serial();
        let mut error = std::ptr::null_mut();
        let ok = unsafe { secret_item_delete_sync((self.0).0, std::ptr::null_mut(), &mut error) };
        if ok == 0 { Err(failure(error)) } else { Ok(()) }
    }
}

/// Items whose attributes include all of `attributes`. With `unlock` the service may ask
/// the user to unlock the keyring.
pub fn search(attributes: &[(String, String)], unlock: bool) -> Result<Vec<Item>, i32> {
    // The whole search fails if a matching item is deleted while it runs; try again.
    let mut result = search_once(attributes, unlock);
    for _ in 0..3 {
        if !matches!(result, Err(status::NOT_AVAILABLE)) {
            break;
        }
        result = search_once(attributes, unlock);
    }
    result
}

fn search_once(attributes: &[(String, String)], unlock: bool) -> Result<Vec<Item>, i32> {
    let (_serial, service) = service()?;
    let table = Table::new(attributes);
    let mut error = std::ptr::null_mut();
    let flags = SEARCH_ALL | if unlock { SEARCH_UNLOCK } else { 0 };
    let list = unsafe { secret_service_search_sync(service, std::ptr::null_mut(), table.table, flags, std::ptr::null_mut(), &mut error) };
    let mut items = Vec::new();
    let mut node = list;
    while !node.is_null() {
        items.push(Item(Object(unsafe { (*node).data })));
        node = unsafe { (*node).next };
    }
    if !list.is_null() {
        unsafe { g_list_free(list) };
    }
    if !error.is_null() {
        return Err(failure(error));
    }
    Ok(items)
}

/// The item at a D-Bus object path, as a persistent reference names it.
pub fn item_at(path: &str) -> Result<Item, i32> {
    if !path.starts_with("/org/freedesktop/secrets/") {
        return Err(status::ITEM_NOT_FOUND);
    }
    let (_serial, service) = service()?;
    let path = CString::new(path).map_err(|_| status::PARAM)?;
    let mut error = std::ptr::null_mut();
    let item = unsafe { secret_item_new_for_dbus_path_sync(service, path.as_ptr(), 0, std::ptr::null_mut(), &mut error) };
    if item.is_null() {
        if !error.is_null() {
            unsafe { g_error_free(error) };
        }
        return Err(status::ITEM_NOT_FOUND);
    }
    Ok(Item(Object(item)))
}

/// The default keyring, or the session's temporary one when there is none.
fn collection(service: P) -> Result<Object, i32> {
    for alias in [c"default", c"session"] {
        let mut error = std::ptr::null_mut();
        let collection = unsafe { secret_collection_for_alias_sync(service, alias.as_ptr(), 0, std::ptr::null_mut(), &mut error) };
        if !collection.is_null() {
            return Ok(Object(collection));
        }
        if !error.is_null() {
            return Err(failure(error));
        }
    }
    Err(status::NO_SUCH_KEYCHAIN)
}

pub fn locked() -> Result<bool, i32> {
    let (_serial, service) = service()?;
    let collection = collection(service)?;
    Ok(unsafe { secret_collection_get_locked(collection.0) } != 0)
}

/// Locks or unlocks a collection; unlocking may ask the user for its password.
fn change_lock(service: P, collection: &Object, lock: bool) -> Result<(), i32> {
    let list = unsafe { g_list_prepend(std::ptr::null_mut(), collection.0) };
    let mut done = std::ptr::null_mut();
    let mut error = std::ptr::null_mut();
    let count = unsafe {
        if lock {
            secret_service_lock_sync(service, list, std::ptr::null_mut(), &mut done, &mut error)
        } else {
            secret_service_unlock_sync(service, list, std::ptr::null_mut(), &mut done, &mut error)
        }
    };
    unsafe { g_list_free(list) };
    let mut node = done;
    while !node.is_null() {
        unsafe {
            g_object_unref((*node).data);
            node = (*node).next;
        }
    }
    if !done.is_null() {
        unsafe { g_list_free(done) };
    }
    if !error.is_null() {
        return Err(failure(error));
    }
    if count < 1 { Err(status::USER_CANCELED) } else { Ok(()) }
}

/// Locks or unlocks the default keyring.
pub fn set_locked(lock: bool) -> Result<(), i32> {
    let (_serial, service) = service()?;
    change_lock(service, &collection(service)?, lock)
}

/// Adds an item to the default keyring.
pub fn create(label: &str, attributes: &[(String, String)], secret: &[u8], unlock: bool) -> Result<Item, i32> {
    let (_serial, service) = service()?;
    let collection = collection(service)?;
    if unsafe { secret_collection_get_locked(collection.0) } != 0 {
        if !unlock {
            return Err(status::INTERACTION_NOT_ALLOWED);
        }
        change_lock(service, &collection, false)?;
    }
    let table = Table::new(attributes);
    let value = Value::new(secret);
    let label = CString::new(label.replace('\0', "")).expect("NULs removed");
    let mut error = std::ptr::null_mut();
    let item = unsafe {
        secret_item_create_sync(collection.0, std::ptr::null_mut(), table.table, label.as_ptr(), value.0, 0, std::ptr::null_mut(), &mut error)
    };
    if item.is_null() {
        return Err(failure(error));
    }
    Ok(Item(Object(item)))
}

/// Whether libsecret is installed.
pub fn available() -> bool {
    extern "C" {
        fn dlopen(filename: *const c_char, flags: c_int) -> *mut c_void;
    }
    !unsafe { dlopen(c"libsecret-1.so.0".as_ptr(), 1) }.is_null()
}
