//! The older `SecKeychain*` calls over the same items, and the import of the passwords this
//! crate kept in its own file before it used the Secret Service.

use crate::cf::{self, CFRef, Dict};
use crate::item::{self, INTERACTION_ALLOWED, UNCLAIMED};
use crate::object::{self, Kind};
use crate::ossl;
use crate::secret;
use crate::status;
use obuntu_abi_darwin::guest_call;
use std::ffi::c_void;
use std::sync::atomic::Ordering;
use std::sync::{Mutex, Once};

extern "C" {
    fn malloc(size: usize) -> *mut c_void;
    fn free(ptr: *mut c_void);
    fn getpid() -> i32;
}

// --- The default keychain ---

fn keychain() -> CFRef {
    let object = object::new(Kind::Keychain);
    object.put("name", cf::string("default"));
    object.0
}

pub extern "C" fn sec_keychain_get_type_id() -> usize {
    Kind::Keychain.type_id()
}

pub extern "C" fn sec_keychain_item_get_type_id() -> usize {
    Kind::KeychainItem.type_id()
}

pub extern "C" fn sec_keychain_copy_default(out: *mut CFRef) -> i32 {
    if out.is_null() {
        return status::PARAM;
    }
    unsafe { *out = keychain() };
    status::SUCCESS
}

pub extern "C" fn sec_keychain_copy_domain_default(_domain: i32, out: *mut CFRef) -> i32 {
    sec_keychain_copy_default(out)
}

pub extern "C" fn sec_keychain_copy_search_list(out: *mut CFRef) -> i32 {
    if out.is_null() {
        return status::PARAM;
    }
    unsafe { *out = cf::array_owned(vec![keychain()]) };
    status::SUCCESS
}

pub extern "C" fn sec_keychain_copy_domain_search_list(_domain: i32, out: *mut CFRef) -> i32 {
    sec_keychain_copy_search_list(out)
}

/// `kSecUnlockStateStatus` 1, `kSecReadPermStatus` 2, `kSecWritePermStatus` 4.
pub extern "C" fn sec_keychain_get_status(_keychain: CFRef, out: *mut u32) -> i32 {
    match secret::locked() {
        Ok(locked) => {
            if !out.is_null() {
                unsafe { *out = if locked { 2 } else { 1 | 2 | 4 } };
            }
            status::SUCCESS
        }
        Err(e) => e,
    }
}

/// The keyring asks for its password itself; one passed by the app is not used.
pub extern "C" fn sec_keychain_unlock(_keychain: CFRef, _length: u32, _password: *const c_void, use_password: u8) -> i32 {
    if use_password != 0 {
        return status::UNIMPLEMENTED;
    }
    if !INTERACTION_ALLOWED.load(Ordering::Relaxed) {
        return status::INTERACTION_NOT_ALLOWED;
    }
    secret::set_locked(false).err().unwrap_or(status::SUCCESS)
}

pub extern "C" fn sec_keychain_lock(_keychain: CFRef) -> i32 {
    secret::set_locked(true).err().unwrap_or(status::SUCCESS)
}

pub extern "C" fn sec_keychain_open(path_name: *const std::ffi::c_char, out: *mut CFRef) -> i32 {
    if out.is_null() {
        return status::PARAM;
    }
    let kc = object::new(Kind::Keychain);
    let name = if path_name.is_null() {
        "default".to_owned()
    } else {
        unsafe { std::ffi::CStr::from_ptr(path_name) }.to_string_lossy().into_owned()
    };
    kc.put("name", cf::string(&name));
    unsafe { *out = kc.0 };
    status::SUCCESS
}

#[allow(clippy::too_many_arguments)]
pub extern "C" fn sec_keychain_create(
    path_name: *const std::ffi::c_char,
    _password_length: u32,
    _password: *const c_void,
    _prompt_user: u8,
    _initial_access: CFRef,
    out: *mut CFRef,
) -> i32 {
    sec_keychain_open(path_name, out)
}

pub extern "C" fn sec_keychain_delete(keychain: CFRef) -> i32 {
    if !keychain.is_null() && !object::is(keychain, Kind::Keychain) {
        return status::PARAM;
    }
    status::SUCCESS
}

#[repr(C)]
pub struct KeychainSettings {
    version: u32,
    lock_on_sleep: u8,
    use_lock_interval: u8,
    lock_interval: u32,
}

pub extern "C" fn sec_keychain_set_settings(keychain: CFRef, settings: *const KeychainSettings) -> i32 {
    if settings.is_null() {
        return status::PARAM;
    }
    if !keychain.is_null() && object::is(keychain, Kind::Keychain) {
        let s = unsafe { &*settings };
        Dict(keychain)
            .put("lock_on_sleep", cf::boolean(s.lock_on_sleep != 0))
            .put("lock_interval", cf::number(s.lock_interval as i64));
    }
    status::SUCCESS
}

pub extern "C" fn sec_keychain_set_user_interaction_allowed(allowed: u8) -> i32 {
    INTERACTION_ALLOWED.store(allowed != 0, Ordering::Relaxed);
    status::SUCCESS
}

pub extern "C" fn sec_keychain_get_user_interaction_allowed(out: *mut u8) -> i32 {
    if out.is_null() {
        return status::PARAM;
    }
    unsafe { *out = INTERACTION_ALLOWED.load(Ordering::Relaxed) as u8 };
    status::SUCCESS
}

// --- Change callbacks ---

#[derive(Clone, Copy)]
pub enum Event {
    Added = 3,
    Updated = 5,
    Deleted = 4,
}

struct Callback {
    function: usize,
    mask: u32,
    context: usize,
}

static CALLBACKS: Mutex<Vec<Callback>> = Mutex::new(Vec::new());

/// `SecKeychainCallbackInfo`.
#[repr(C)]
struct CallbackInfo {
    version: u32,
    item: CFRef,
    keychain: CFRef,
    pid: i32,
}

/// Tells this process's callbacks about a change it made; `path` is empty when the change
/// has no single item.
pub fn notify(event: Event, path: &str) {
    let wanted: Vec<(usize, usize)> = CALLBACKS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .filter(|c| c.mask & (1 << event as u32) != 0)
        .map(|c| (c.function, c.context))
        .collect();
    if wanted.is_empty() {
        return;
    }
    let item = if path.is_empty() { std::ptr::null() } else { item::item_object(path) };
    let info = CallbackInfo { version: 1, item, keychain: keychain(), pid: unsafe { getpid() } };
    for (function, context) in wanted {
        guest_call::call_c(function, &[event as u64, &info as *const CallbackInfo as u64, context as u64]);
    }
    cf::release(info.item);
    cf::release(info.keychain);
}

pub extern "C" fn sec_keychain_add_callback(function: usize, mask: u32, context: usize) -> i32 {
    if function == 0 {
        return status::PARAM;
    }
    let mut callbacks = CALLBACKS.lock().unwrap_or_else(|e| e.into_inner());
    if callbacks.iter().any(|c| c.function == function) {
        return status::DUPLICATE_ITEM;
    }
    callbacks.push(Callback { function, mask, context });
    status::SUCCESS
}

pub extern "C" fn sec_keychain_remove_callback(function: usize) -> i32 {
    let mut callbacks = CALLBACKS.lock().unwrap_or_else(|e| e.into_inner());
    let before = callbacks.len();
    callbacks.retain(|c| c.function != function);
    if callbacks.len() < before { status::SUCCESS } else { status::PARAM }
}

// --- Passwords ---

fn bytes<'a>(data: *const u8, length: u32) -> &'a [u8] {
    if data.is_null() || length == 0 { &[] } else { unsafe { std::slice::from_raw_parts(data, length as usize) } }
}

/// A buffer the app frees with `SecKeychainItemFreeContent`.
fn give_buffer(value: &[u8], length: *mut u32, out: *mut *mut c_void) -> i32 {
    if !length.is_null() {
        unsafe { *length = value.len() as u32 };
    }
    if !out.is_null() {
        let buffer = unsafe { malloc(value.len().max(1)) };
        if buffer.is_null() {
            return status::ALLOCATE;
        }
        unsafe {
            std::ptr::copy_nonoverlapping(value.as_ptr(), buffer as *mut u8, value.len());
            *out = buffer;
        }
    }
    status::SUCCESS
}

fn generic_query(service: &[u8], account: &[u8]) -> Dict {
    let query = Dict::new();
    query.put("class", cf::string("genp"));
    if !service.is_empty() {
        query.put("svce", cf::string(&String::from_utf8_lossy(service)));
    }
    if !account.is_empty() {
        query.put("acct", cf::string(&String::from_utf8_lossy(account)));
    }
    query
}

#[allow(clippy::too_many_arguments)]
pub extern "C" fn sec_keychain_add_generic_password(
    _keychain: CFRef,
    service_length: u32,
    service: *const u8,
    account_length: u32,
    account: *const u8,
    password_length: u32,
    password: *const u8,
    item: *mut CFRef,
) -> i32 {
    let attributes = generic_query(bytes(service, service_length), bytes(account, account_length));
    attributes.put("v_Data", cf::data(bytes(password, password_length)));
    if !item.is_null() {
        attributes.put("r_Ref", cf::boolean(true));
    }
    let status = item::sec_item_add(attributes.0, item);
    cf::release(attributes.0);
    status
}

#[allow(clippy::too_many_arguments)]
pub extern "C" fn sec_keychain_find_generic_password(
    _keychain: CFRef,
    service_length: u32,
    service: *const u8,
    account_length: u32,
    account: *const u8,
    password_length: *mut u32,
    password: *mut *mut c_void,
    item: *mut CFRef,
) -> i32 {
    let query = generic_query(bytes(service, service_length), bytes(account, account_length));
    // The password is read only when asked for.
    let want_password = !password.is_null() || !password_length.is_null();
    query.put("r_Data", cf::boolean(want_password)).put("r_Ref", cf::boolean(true));
    let mut found = std::ptr::null();
    let mut status = item::sec_item_copy_matching(query.0, &mut found);
    cf::release(query.0);
    if status != status::SUCCESS {
        return status;
    }
    let reference = if want_password { cf::get(found, "v_Ref") } else { found };
    if want_password {
        let data = cf::read_data(cf::get(found, "v_Data")).unwrap_or_default();
        status = give_buffer(&data, password_length, password);
    }
    if !item.is_null() {
        unsafe { *item = cf::retain(reference) };
    }
    cf::release(found);
    status
}

pub extern "C" fn sec_keychain_item_free_content(_list: *mut c_void, data: *mut c_void) -> i32 {
    if !data.is_null() {
        unsafe { free(data) };
    }
    status::SUCCESS
}

pub extern "C" fn sec_keychain_item_delete(item: CFRef) -> i32 {
    if !object::is(item, Kind::KeychainItem) {
        return status::PARAM;
    }
    let query = Dict::new();
    query.set("v_Ref", item);
    let status = item::sec_item_delete(query.0);
    cf::release(query.0);
    status
}

pub extern "C" fn sec_keychain_item_copy_keychain(item: CFRef, out: *mut CFRef) -> i32 {
    if !object::is(item, Kind::KeychainItem) {
        return status::PARAM;
    }
    sec_keychain_copy_default(out)
}

pub extern "C" fn sec_keychain_item_copy_access(item: CFRef, out: *mut CFRef) -> i32 {
    if !object::is(item, Kind::KeychainItem) || out.is_null() {
        return status::PARAM;
    }
    let desc = cf::string("keychain item");
    let st = crate::access::sec_access_create(desc, std::ptr::null(), out);
    cf::release(desc);
    st
}

#[allow(clippy::too_many_arguments)]
pub extern "C" fn sec_keychain_find_internet_password(
    _keychain_or_array: CFRef,
    server_len: u32,
    server: *const u8,
    domain_len: u32,
    domain: *const u8,
    account_len: u32,
    account: *const u8,
    path_len: u32,
    path: *const u8,
    port: u16,
    protocol: u32,
    auth_type: u32,
    password_length: *mut u32,
    password: *mut *mut c_void,
    item: *mut CFRef,
) -> i32 {
    let query = Dict::new();
    query.put("class", cf::string("inet"));
    let srv = bytes(server, server_len);
    if !srv.is_empty() {
        query.put("srvr", cf::string(&String::from_utf8_lossy(srv)));
    }
    let dom = bytes(domain, domain_len);
    if !dom.is_empty() {
        query.put("sdmn", cf::string(&String::from_utf8_lossy(dom)));
    }
    let acct = bytes(account, account_len);
    if !acct.is_empty() {
        query.put("acct", cf::string(&String::from_utf8_lossy(acct)));
    }
    let pth = bytes(path, path_len);
    if !pth.is_empty() {
        query.put("path", cf::string(&String::from_utf8_lossy(pth)));
    }
    if port != 0 {
        query.put("port", cf::number(port as i64));
    }
    if protocol != 0 {
        query.put("ptcl", cf::string(&String::from_utf8_lossy(&protocol.to_be_bytes())));
    }
    if auth_type != 0 {
        query.put("atyp", cf::string(&String::from_utf8_lossy(&auth_type.to_be_bytes())));
    }
    let want_password = !password.is_null() || !password_length.is_null();
    query.put("r_Data", cf::boolean(want_password)).put("r_Ref", cf::boolean(true));
    let mut found = std::ptr::null();
    let mut status = item::sec_item_copy_matching(query.0, &mut found);
    cf::release(query.0);
    if status != status::SUCCESS {
        return status;
    }
    let reference = if want_password { cf::get(found, "v_Ref") } else { found };
    if want_password {
        let data = cf::read_data(cf::get(found, "v_Data")).unwrap_or_default();
        status = give_buffer(&data, password_length, password);
    }
    if !item.is_null() {
        unsafe { *item = cf::retain(reference) };
    }
    cf::release(found);
    status
}

#[repr(C)]
pub struct Attribute {
    tag: u32,
    length: u32,
    data: *mut c_void,
}

#[repr(C)]
pub struct AttributeList {
    count: u32,
    attributes: *mut Attribute,
}

fn attribute_slice<'a>(list: *const AttributeList) -> &'a mut [Attribute] {
    match unsafe { list.as_ref() } {
        Some(list) if !list.attributes.is_null() => unsafe { std::slice::from_raw_parts_mut(list.attributes, list.count as usize) },
        _ => &mut [],
    }
}

/// Classic attribute tags are four-character codes, the same as the `kSecAttr*` values.
/// The label tag of the classic API, 7, means `labl`.
fn tag_name(tag: u32) -> String {
    if tag == 7 {
        return "labl".into();
    }
    String::from_utf8_lossy(&tag.to_be_bytes()).into_owned()
}

fn item_query(item: CFRef) -> Dict {
    let query = Dict::new();
    query.set("v_Ref", item);
    query
}

pub extern "C" fn sec_keychain_item_copy_content(
    item: CFRef,
    item_class: *mut u32,
    list: *mut AttributeList,
    length: *mut u32,
    data: *mut *mut c_void,
) -> i32 {
    if !object::is(item, Kind::KeychainItem) {
        return status::PARAM;
    }
    let query = item_query(item);
    let want_data = !data.is_null() || !length.is_null();
    query.put("r_Attributes", cf::boolean(true)).put("r_Data", cf::boolean(want_data));
    let mut found = std::ptr::null();
    let mut status = item::sec_item_copy_matching(query.0, &mut found);
    cf::release(query.0);
    if status != status::SUCCESS {
        return status;
    }
    if !item_class.is_null() {
        let class = cf::read_string(cf::get(found, "class")).unwrap_or_default();
        let code = <[u8; 4]>::try_from(class.as_bytes()).map(u32::from_be_bytes).unwrap_or(0);
        unsafe { *item_class = code };
    }
    for attribute in attribute_slice(list) {
        let value = cf::get(found, &tag_name(attribute.tag));
        let value = cf::read_string(value)
            .map(String::into_bytes)
            .or_else(|| cf::read_data(value))
            .or_else(|| cf::read_number(value).map(|n| (n as u32).to_ne_bytes().to_vec()))
            .unwrap_or_default();
        let buffer = unsafe { malloc(value.len().max(1)) };
        if buffer.is_null() {
            status = status::ALLOCATE;
            break;
        }
        unsafe { std::ptr::copy_nonoverlapping(value.as_ptr(), buffer as *mut u8, value.len()) };
        attribute.data = buffer;
        attribute.length = value.len() as u32;
    }
    if status == status::SUCCESS && want_data {
        let value = cf::read_data(cf::get(found, "v_Data")).unwrap_or_default();
        status = give_buffer(&value, length, data);
    }
    cf::release(found);
    status
}

/// Frees what `SecKeychainItemCopyContent` allocated, including each attribute.
pub extern "C" fn sec_keychain_item_free_attributes_and_data(list: *mut AttributeList, data: *mut c_void) -> i32 {
    for attribute in attribute_slice(list) {
        unsafe { free(attribute.data) };
        attribute.data = std::ptr::null_mut();
    }
    sec_keychain_item_free_content(std::ptr::null_mut(), data)
}

/// `SecKeychainItemModifyContent` and `SecKeychainItemModifyAttributesAndData`.
pub extern "C" fn sec_keychain_item_modify(item: CFRef, list: *const AttributeList, length: u32, data: *const u8) -> i32 {
    if !object::is(item, Kind::KeychainItem) {
        return status::PARAM;
    }
    let changes = Dict::new();
    for attribute in attribute_slice(list) {
        let value = bytes(attribute.data as *const u8, attribute.length);
        changes.put(&tag_name(attribute.tag), cf::string(&String::from_utf8_lossy(value)));
    }
    if !data.is_null() {
        changes.put("v_Data", cf::data(bytes(data, length)));
    }
    let query = item_query(item);
    let status = item::sec_item_update(query.0, changes.0);
    cf::release(query.0);
    cf::release(changes.0);
    status
}

#[allow(clippy::too_many_arguments)]
pub extern "C" fn sec_keychain_item_create_from_content(
    class: u32,
    list: *const AttributeList,
    length: u32,
    data: *const u8,
    _keychain: CFRef,
    _access: CFRef,
    item: *mut CFRef,
) -> i32 {
    let attributes = Dict::new();
    attributes.put("class", cf::string(&String::from_utf8_lossy(&class.to_be_bytes())));
    for attribute in attribute_slice(list) {
        let value = bytes(attribute.data as *const u8, attribute.length);
        attributes.put(&tag_name(attribute.tag), cf::string(&String::from_utf8_lossy(value)));
    }
    attributes.put("v_Data", cf::data(bytes(data, length)));
    if !item.is_null() {
        attributes.put("r_Ref", cf::boolean(true));
    }
    let status = item::sec_item_add(attributes.0, item);
    cf::release(attributes.0);
    status
}

// --- The store used before the Secret Service ---

const OLD_MAGIC: &[u8] = b"OKC1";

/// `(service, account, password)` records of the old encrypted file: magic, 12-byte nonce,
/// 16-byte tag, then AES-256-GCM under a key derived from the home directory.
fn read_old_store(file: &[u8], home: &str) -> Option<Vec<(String, String, Vec<u8>)>> {
    let body = file.strip_prefix(OLD_MAGIC)?;
    let (nonce, body) = body.split_at_checked(12)?;
    let (tag, sealed) = body.split_at_checked(16)?;
    let key = ossl::sha256(format!("obuntu-mac-aot-keychain-v1:{home}").as_bytes());
    let plain = open_gcm(&key, nonce, sealed, tag)?;
    let mut at = 0;
    let take = |at: &mut usize, n: usize| {
        let part = plain.get(*at..at.checked_add(n)?)?;
        *at += n;
        Some(part)
    };
    let number = |at: &mut usize| Some(u32::from_le_bytes(take(at, 4)?.try_into().ok()?) as usize);
    let count = number(&mut at)?;
    let mut out = Vec::new();
    for _ in 0..count {
        let n = number(&mut at)?;
        let service = String::from_utf8_lossy(take(&mut at, n)?).into_owned();
        let n = number(&mut at)?;
        let account = String::from_utf8_lossy(take(&mut at, n)?).into_owned();
        let n = number(&mut at)?;
        out.push((service, account, take(&mut at, n)?.to_vec()));
    }
    Some(out)
}

/// AES-256-GCM with a 12-byte nonce, checking the tag.
fn open_gcm(key: &[u8; 32], nonce: &[u8], sealed: &[u8], tag: &[u8]) -> Option<Vec<u8>> {
    const SET_TAG: i32 = 0x11;
    unsafe {
        let ctx = ossl::Owned::new(ossl::EVP_CIPHER_CTX_new(), ossl::EVP_CIPHER_CTX_free)?;
        let mut out = vec![0; sealed.len() + 16];
        let (mut n, mut last) = (0, 0);
        let ok = ossl::EVP_CipherInit_ex(ctx.ptr, ossl::EVP_aes_256_gcm(), std::ptr::null_mut(), key.as_ptr(), nonce.as_ptr(), 0) == 1
            && ossl::EVP_CipherUpdate(ctx.ptr, out.as_mut_ptr(), &mut n, sealed.as_ptr(), sealed.len() as i32) == 1
            && ossl::EVP_CIPHER_CTX_ctrl(ctx.ptr, SET_TAG, 16, tag.as_ptr() as *mut c_void) == 1
            && ossl::EVP_CipherFinal_ex(ctx.ptr, out.as_mut_ptr().add(n as usize), &mut last) == 1;
        ok.then(|| {
            out.truncate((n + last) as usize);
            out
        })
    }
}

/// Copies passwords from the old file into the Secret Service, once. The file itself is left
/// for older builds that still read it; a marker beside it records that everything was saved,
/// so that a password later deleted does not come back.
pub fn import_old_store() {
    static ONCE: Once = Once::new();
    // A test must not look at the real home directory.
    #[cfg(test)]
    if !secret::TEST_BUS_READY.load(Ordering::SeqCst) {
        return;
    }
    ONCE.call_once(|| {
        let Some(home) = std::env::var_os("HOME") else { return };
        let home = home.to_string_lossy().into_owned();
        let path = std::path::Path::new(&home).join(".local/share/obuntu-mac-aot/keychain.enc");
        import_file(&path, &home);
    });
}

pub(crate) fn import_file(path: &std::path::Path, home: &str) {
    let marker = path.with_extension("enc.imported");
    if marker.exists() {
        return;
    }
    let Ok(file) = std::fs::read(path) else { return };
    let Some(records) = read_old_store(&file, home) else {
        eprintln!("obuntu-mac keychain: {} could not be read and was left alone", path.display());
        return;
    };
    for (service, account, password) in records {
        let attributes = vec![
            ("obuntu.app".to_owned(), UNCLAIMED.to_owned()),
            ("obuntu.class".to_owned(), "genp".to_owned()),
            ("a.svce".to_owned(), format!("s:{service}")),
            ("a.acct".to_owned(), format!("s:{account}")),
            ("a.sync".to_owned(), "b:0".to_owned()),
        ];
        let saved = match secret::search(&attributes, true) {
            Ok(found) if !found.is_empty() => Ok(()),
            Ok(_) => secret::create(&service, &attributes, &password, true).map(drop),
            Err(e) => Err(e),
        };
        if saved.is_err() {
            return;
        }
    }
    if std::fs::write(&marker, b"").is_err() {
        eprintln!("obuntu-mac keychain: {} was imported but that could not be recorded", path.display());
    }
}
